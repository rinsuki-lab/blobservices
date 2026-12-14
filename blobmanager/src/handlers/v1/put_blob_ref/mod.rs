mod from_blob_slice;
mod from_blob_transform;
mod from_other_ref;
mod shared;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use blobservices_core::proto;
use sqlx::types::Json;
use uuid::Uuid;

use shared::{insert_new_blob, insert_new_location};

use crate::{NamespaceAndKey, extractors::RequestMessage, state::AppState};

fn non_empty_map(value: proto::Struct) -> Option<Json<proto::Struct>> {
    (!value.fields.is_empty()).then_some(Json(value))
}

pub async fn put_blob_ref(
    State(state): State<AppState>,
    Path(nk): Path<NamespaceAndKey>,
    RequestMessage(body): RequestMessage<proto::manager::PutBlobRefRequest>,
) -> Result<Response, Response> {
    let mut tx = state.db_pool.begin().await.map_err(|e| {
        tracing::error!(err = ?e, "FAILED_TO_BEGIN_TX");
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    })?;

    let blob_id = make_blob_from_content(&mut tx, body.content).await?;

    tx.commit().await.map_err(|e| {
        tracing::error!(err=?e, "FAILED_TO_COMMIT_BLOB_TX");
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    })?;

    let mut tx = state.db_pool.begin().await.map_err(|e| {
        tracing::error!(err = ?e, "FAILED_TO_BEGIN_TX");
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    })?;

    let new_reference_id = Uuid::now_v7();
    let revision_id = Uuid::now_v7();

    let reference = sqlx::query!(
        r#"
        INSERT INTO blob_references (id, namespace, key, current_revision_id)
        VALUES ($1, $2, $3, $4)
        ON CONFLICT (namespace, key) DO UPDATE
        SET current_revision_id = EXCLUDED.current_revision_id
        RETURNING id, OLD.current_revision_id AS "previous_revision_id?"
        "#,
        new_reference_id,
        nk.namespace,
        nk.key,
        revision_id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        tracing::error!(err = ?e, "FAILED_TO_UPSERT_BLOB_REF");
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    })?;

    // 省略による引き継ぎと、空 map によるクリアを区別するため、指定の有無も渡す。
    sqlx::query!(
        r#"
        INSERT INTO blob_reference_revisions (id, reference_id, blob_id, attributes, metadata)
        SELECT $1, $2, $3,
            CASE WHEN $4 THEN $5 ELSE prev.attributes END,
            CASE WHEN $6 THEN $7 ELSE prev.metadata END
        FROM (VALUES ($8::uuid)) AS ref(previous_revision_id)
        LEFT JOIN blob_reference_revisions AS prev ON prev.id = ref.previous_revision_id
        "#,
        revision_id,
        reference.id,
        blob_id,
        body.attributes.is_some(),
        body.attributes.and_then(non_empty_map) as _,
        body.metadata.is_some(),
        body.metadata.and_then(non_empty_map) as _,
        reference.previous_revision_id,
    )
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        tracing::error!(err = ?e, "FAILED_TO_INSERT_BLOB_REF_REVISION");
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    })?;

    tx.commit().await.map_err(|e| {
        tracing::error!(err = ?e, "FAILED_TO_COMMIT");
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    })?;

    Ok(StatusCode::CREATED.into_response())
}

async fn make_blob_from_content(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    content: Option<proto::manager::put_blob_ref_request::Content>,
) -> Result<Uuid, Response> {
    let content = content.ok_or_else(|| {
        tracing::info!("MISSING_CONTENT");
        StatusCode::BAD_REQUEST.into_response()
    })?;
    Ok(match content {
        proto::manager::put_blob_ref_request::Content::UnsafeSetBlobId(recipe) => {
            recipe.blob_id.try_into().unwrap()
        }
        proto::manager::put_blob_ref_request::Content::UnsafeNewBlob(recipe) => {
            // TODO: 既にlocationが使われているかを確認し、使われていたらそのlocationが使われているblobと{size,hashes}が被るかを確認する
            let blob_id = insert_new_blob(tx, recipe.size, recipe.hashes).await?;
            insert_new_location(tx, blob_id, &recipe.storage, &recipe.address).await?;
            blob_id
        }
        proto::manager::put_blob_ref_request::Content::FromBlobSlice(recipe) => {
            from_blob_slice::from_blob_slice(tx, *recipe).await?
        }
        proto::manager::put_blob_ref_request::Content::FromBlobTransform(recipe) => {
            from_blob_transform::from_blob_transform(tx, *recipe).await?
        }
        proto::manager::put_blob_ref_request::Content::FromBlobConcat(_recipe) => {
            // TODO: 実装
            return Err(StatusCode::NOT_IMPLEMENTED.into_response());
        }
        proto::manager::put_blob_ref_request::Content::FromOtherRef(recipe) => {
            from_other_ref::from_other_ref(tx, recipe).await?
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_empty_root_maps_become_null() {
        assert_eq!(non_empty_map(proto::Struct::default()), None);

        let nested: proto::Struct = serde_json::from_str(r#"{"nested":{}}"#).unwrap();
        assert_eq!(non_empty_map(nested.clone()), Some(Json(nested)));
    }
}
