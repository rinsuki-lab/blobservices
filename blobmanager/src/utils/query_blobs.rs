use std::collections::{HashMap, HashSet};

use axum::{
    http::StatusCode,
    response::{IntoResponse as _, Response},
};
use blobservices_core::proto;
use sqlx::{PgPool, postgres::PgBindIterExt};
use uuid::Uuid;

pub async fn query_blobs(
    db_pool: &PgPool,
    ids: &HashSet<Uuid>,
) -> Result<HashMap<Uuid, proto::manager::BlobInfo>, Response> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }

    let rows = sqlx::query!(
        "SELECT * FROM blobs WHERE id = ANY($1)",
        ids.iter().bind_iter() as _
    )
    .map(|row| {
        let blob_info = proto::manager::BlobInfo {
            id: row.id.as_bytes().to_vec(),
            size: row.size as u64,
            hashes: proto::core::BlobHashes {
                crc32: row.cs_crc32.map(|hash| hash as u32),
                crc32c: row.cs_crc32c.map(|hash| hash as u32),
                xxh64: row.cs_xxh64.map(|hash| hash as u64),
                md5: row.cs_md5,
                sha1: row.cs_sha1,
                sha256: row.cs_sha256,
                sha256_dropbox: row.cs_sha256_dropbox,
                sha512: row.cs_sha512,
                sha3_256: row.cs_sha3_256,
                sha3_512: row.cs_sha3_512,
                blake2sp: row.cs_blake2sp,
            },
        };
        (row.id, blob_info)
    })
    .fetch_all(db_pool)
    .await
    .map_err(|e| {
        tracing::error!(err=?e, "FAILED_TO_QUERY_BLOBS");
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    })?;

    if rows.len() != ids.len() {
        tracing::error!(expected = ids.len(), found = rows.len(), "MISSING_BLOBS");
        return Err(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    Ok(rows.into_iter().collect())
}
