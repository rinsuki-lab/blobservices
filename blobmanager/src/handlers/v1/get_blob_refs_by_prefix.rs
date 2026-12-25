use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse as _, Response},
};
use blobservices_core::{extractors::ResponseFormat, proto};
use sqlx::types::Json;

use crate::{state::AppState, utils::query_blobs};

pub async fn get_blob_refs_by_prefix(
    State(state): State<AppState>,
    Path((namespace, prefix)): Path<(String, String)>,
    response_format: ResponseFormat,
) -> Result<Response, Response> {
    let rows = sqlx::query!(
        r#"
        SELECT blob_references.namespace, blob_references.key, blob_reference_revisions.blob_id,
            blob_reference_revisions.attributes AS "attributes: Json<proto::Struct>",
            blob_reference_revisions.metadata AS "metadata: Json<proto::Struct>"
        FROM blob_references
        INNER JOIN blob_reference_revisions
            ON blob_reference_revisions.id = blob_references.current_revision_id
        WHERE namespace = $1 AND starts_with(key, $2)
        ORDER BY key ASC
        "#,
        namespace,
        prefix
    )
    .fetch_all(&state.db_pool)
    .await
    .map_err(|e| {
        tracing::error!(err=?e, "FAILED_TO_QUERY_REFS_BY_PREFIX");
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    })?;

    let ids = rows.iter().map(|row| row.blob_id).collect();
    let blobs = query_blobs(&state.db_pool, &ids).await?;
    let refs = rows
        .into_iter()
        .map(|row| proto::manager::GetMultipleBlobRefResponseItem {
            namespace: row.namespace,
            key: row.key,
            blob: blobs[&row.blob_id].clone(),
            attributes: row.attributes.map(Json::into_inner),
            metadata: row.metadata.map(Json::into_inner),
        })
        .collect();

    let res = proto::manager::GetBlobRefsByPrefixResponse {
        refs,
        next_page_token: None,
    };
    Ok(response_format.message_to_response(res))
}
