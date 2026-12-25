use std::collections::HashSet;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse as _, Response},
};
use blobservices_core::{extractors::ResponseFormat, proto};
use sqlx::{postgres::PgBindIterExt, types::Json};

use crate::{NamespaceAndKey, state::AppState, utils::query_blobs};

pub async fn get_blob_ref(
    State(state): State<AppState>,
    Path(nk): Path<NamespaceAndKey>,
    response_format: ResponseFormat,
) -> Result<Response, Response> {
    let res = sqlx::query!(
        r#"
        SELECT blob_reference_revisions.blob_id,
            blob_reference_revisions.attributes AS "attributes: Json<proto::Struct>",
            blob_reference_revisions.metadata AS "metadata: Json<proto::Struct>"
        FROM blob_references
        INNER JOIN blob_reference_revisions
            ON blob_reference_revisions.id = blob_references.current_revision_id
        WHERE namespace = $1 AND key = $2
        LIMIT 1
        "#,
        nk.namespace,
        nk.key
    )
    .fetch_one(&state.db_pool)
    .await
    .map_err(|e| match e {
        sqlx::Error::RowNotFound => StatusCode::NOT_FOUND.into_response(),
        _ => {
            tracing::error!(err=?e, "FAILED_TO_QUERY_REF");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    })?;

    let mut finder = BlobSourceFinder::new(&state.db_pool, res.blob_id);
    finder.resolve_blob().await?;
    let mut blobs = query_blobs(&state.db_pool, &finder.known_blobs).await?;
    let blob = blobs.remove(&res.blob_id).expect("main blob was requested");

    let res = proto::manager::GetBlobRefResponse {
        locations: finder.find_locations().await?,
        related_blobs: blobs.into_values().collect(),
        operations: finder.operations,
        blob,
        attributes: res.attributes.map(Json::into_inner),
        metadata: res.metadata.map(Json::into_inner),
    };

    Ok(response_format.message_to_response(res))
}

struct BlobSourceFinder<'a> {
    db_pool: &'a sqlx::PgPool,
    known_blobs: HashSet<uuid::Uuid>,
    operations: Vec<proto::manager::BlobOperation>,
}

impl<'a> BlobSourceFinder<'a> {
    fn new(db_pool: &'a sqlx::PgPool, blob_id: uuid::Uuid) -> Self {
        Self {
            db_pool,
            known_blobs: HashSet::from([blob_id]),
            operations: Vec::new(),
        }
    }

    async fn find_locations(&self) -> Result<Vec<proto::manager::BlobLocation>, Response> {
        let res = sqlx::query!(
            "SELECT * FROM blob_locations WHERE blob_id = ANY($1) ORDER BY blob_id ASC",
            self.known_blobs.iter().bind_iter() as _
        )
        .fetch_all(self.db_pool)
        .await
        .map_err(|e| {
            tracing::error!(err=?e, "FAILED_TO_QUERY_LOCATIONS");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        })?
        .into_iter()
        .map(|l| proto::manager::BlobLocation {
            blob_id: l.blob_id.into(),
            address: l.address,
            storage: l.storage_id,
        })
        .collect();
        Ok(res)
    }

    async fn find_slices_superset(
        &mut self,
        pending: &HashSet<uuid::Uuid>,
    ) -> Result<HashSet<uuid::Uuid>, Response> {
        let res = sqlx::query!(
            "
            SELECT
                src_blob_id, dst_blob_id, start
            FROM blob_slices
            WHERE dst_blob_id = ANY($1)
            ",
            pending.iter().bind_iter() as _
        )
        .fetch_all(self.db_pool)
        .await
        .map_err(|e| {
            tracing::error!(err=?e, "FAILED_TO_QUERY_SLICES");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        })?
        .into_iter()
        .map(|l| {
            (
                l.src_blob_id,
                proto::manager::BlobOperation {
                    src_blob_id: l.src_blob_id.into(),
                    dst_blob_id: l.dst_blob_id.into(),
                    operation: Some(proto::manager::blob_operation::Operation::Slice(
                        proto::manager::BlobSourceSlice {
                            src_start: Some(l.start as u64),
                            dst_start: None,
                            size: None,
                        },
                    )),
                },
            )
        });

        let mut new_ids = HashSet::new();
        for r in res {
            new_ids.insert(r.0);
            self.operations.push(r.1);
        }

        Ok(new_ids)
    }

    async fn find_transforms(
        &mut self,
        pending: &HashSet<uuid::Uuid>,
    ) -> Result<HashSet<uuid::Uuid>, Response> {
        let rows = sqlx::query!(
            r#"
            SELECT
                src_blob_id AS "src_blob_id!", dst_blob_id AS "dst_blob_id!",
                blob_transforms.transform_type AS "transform_type!", is_reversible AS "is_reversible!",
                (
                    COALESCE(blob_transform_shared_parameters.parameters, '{}'::jsonb)
                    || COALESCE(blob_transforms.parameters, '{}'::jsonb)
                ) AS "parameters!"
            FROM blob_transforms
            LEFT JOIN blob_transform_shared_parameters ON blob_transform_shared_parameters.id = shared_parameter_id
            WHERE dst_blob_id = ANY($1) OR (is_reversible AND src_blob_id = ANY($1))
            "#,
            pending.iter().bind_iter() as _
        )
        .fetch_all(self.db_pool)
        .await
        .map_err(|e| {
            tracing::error!(err=?e, "FAILED_TO_QUERY_TRANSFORMS");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        })?;

        let mut new_ids = HashSet::new();
        for row in rows {
            let tag = proto::transform::TransformParametersTag::try_from(row.transform_type)
                .map_err(|e| {
                    tracing::error!(err=?e, "FAILED_TO_DECODE_TRANSFORM_TYPE");
                    StatusCode::INTERNAL_SERVER_ERROR.into_response()
                })?;
            let transform = proto::transform::TransformParameters::try_from((tag, row.parameters))
                .map_err(|e| {
                    tracing::error!(err=?e, "FAILED_TO_DECODE_TRANSFORM_PARAMETERS");
                    StatusCode::INTERNAL_SERVER_ERROR.into_response()
                })?;

            for (src, dst, is_reverse) in [
                (row.src_blob_id, row.dst_blob_id, false),
                (row.dst_blob_id, row.src_blob_id, true),
            ] {
                if !pending.contains(&dst) || (is_reverse && !row.is_reversible) {
                    continue;
                }
                new_ids.insert(src);
                self.operations.push(proto::manager::BlobOperation {
                    src_blob_id: src.into(),
                    dst_blob_id: dst.into(),
                    operation: Some(proto::manager::blob_operation::Operation::Transform(
                        proto::manager::BlobSourceTransform {
                            transform: transform.clone(),
                            is_reverse,
                        },
                    )),
                });
            }
        }

        Ok(new_ids)
    }

    async fn resolve_blob(&mut self) -> Result<(), Response> {
        let mut pending = self.known_blobs.clone();
        while !pending.is_empty() {
            let mut new_ids = self.find_slices_superset(&pending).await?;
            new_ids.extend(self.find_transforms(&pending).await?);
            // TODO: find subsets

            // Resolve each blob once, while retaining every operation leading to it.
            new_ids.retain(|id| self.known_blobs.insert(*id));
            pending = new_ids;
        }

        Ok(())
    }
}
