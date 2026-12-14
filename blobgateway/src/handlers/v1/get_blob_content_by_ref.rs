mod read_candidates;

use std::{io, num::NonZeroU64, ops::Range};

use axum::{
    body::Body,
    extract::{Path, State},
    response::{IntoResponse, Response},
};
use blobservices_core::{
    parsers::{http_content_range::ContentRange, http_range::BytesRange},
    proto,
};
use futures::{StreamExt, TryStreamExt, stream};
use hyper::{HeaderMap, header};
use reqwest::StatusCode;

use self::read_candidates::{ByteStream, ReadCandidate, find_read_candidates};
use crate::{NamespaceAndKey, state::AppState};

fn matches_content_range(headers: &HeaderMap, expected: &ContentRange) -> bool {
    headers
        .get(header::CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| ContentRange::parse(value).ok())
        .is_some_and(|(_, actual)| actual == *expected)
}

async fn get_current_blob_info_by_ref(
    state: &AppState,
    nk: &NamespaceAndKey,
) -> Result<proto::manager::GetBlobRefResponse, Response> {
    state
        .manager_client
        .get_blob_ref(&nk.namespace, &nk.key)
        .await
        .map_err(|e| match e {
            blobmanager_client::Error::Status(status) => status.into_response(),
            e => {
                tracing::error!(err=?e, "FAILED_TO_GET_REF_INFO");
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        })
}

fn blob_etag(blob: &proto::manager::BlobInfo) -> Option<String> {
    blob.hashes
        .md5
        .as_ref()
        .map(|x| format!("\"{}\"", hex::encode(x)))
}

fn build_response(size: u64, etag: Option<String>) -> axum::http::response::Builder {
    let mut res = Response::builder()
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, size);
    if let Some(etag) = etag {
        res = res.header(header::ETAG, etag);
    }
    res
}

fn requested_range(headers: &HeaderMap, etag: Option<&str>) -> Option<BytesRange> {
    let mut ranges = headers.get_all(header::RANGE).iter();
    let value = ranges.next()?.to_str().ok()?;
    // Only a single byte range is supported, including across header lines.
    if ranges.next().is_some() {
        return None;
    }
    // We have no Last-Modified, so only an exact strong ETag can match.
    let mut validators = headers.get_all(header::IF_RANGE).iter();
    if let Some(validator) = validators.next()
        && (validators.next().is_some() || validator != etag?)
    {
        return None;
    }
    BytesRange::parse(value).ok().map(|(_, range)| range)
}

pub async fn head_blob_content_by_ref(
    State(state): State<AppState>,
    Path(nk): Path<NamespaceAndKey>,
) -> Result<Response, Response> {
    let info = get_current_blob_info_by_ref(&state, &nk).await?;
    let res = build_response(info.blob.size, blob_etag(&info.blob));
    Ok(res
        .body("".into())
        .expect("should not fail to build empty body"))
}

/// Forward a window of the input, including when its boundaries split a chunk.
fn stream_window(input: ByteStream, range: Range<u64>) -> ByteStream {
    let remaining = range.end - range.start;
    stream::try_unfold(
        (input, range.start, remaining),
        |(mut input, mut skip, remaining)| async move {
            if remaining == 0 {
                return Ok(None);
            }
            loop {
                let chunk = input
                    .try_next()
                    .await?
                    .ok_or(io::ErrorKind::UnexpectedEof)?;
                let len = chunk.len() as u64;
                if skip >= len {
                    skip -= len;
                    continue;
                }
                let take = remaining.min(len - skip);
                let chunk = chunk.slice(skip as usize..(skip + take) as usize);
                return Ok(Some((chunk, (input, 0, remaining - take))));
            }
        },
    )
    .boxed()
}

async fn read_candidate_body(
    candidate: &ReadCandidate<'_>,
    response: reqwest::Response,
    blob_size: u64,
) -> io::Result<Body> {
    let stored_bytes = candidate
        .range
        .as_ref()
        .map_or(blob_size, ContentRange::size);
    let input = response.bytes_stream().map_err(io::Error::other).boxed();
    let mut output = stream_window(input, 0..stored_bytes);
    for step in &candidate.transforms {
        let transformed = (step.build)(output)
            .map_err(|err| io::Error::other(format!("failed to build transform: {err:?}")))?;
        output = stream_window(transformed, step.keep.clone());
    }

    // Commit to this candidate only after the final stream produces data.
    let first = output
        .try_next()
        .await?
        .ok_or(io::ErrorKind::UnexpectedEof)?;
    Ok(Body::from_stream(
        stream::once(async { Ok(first) }).chain(output),
    ))
}

pub async fn get_blob_content_by_ref(
    State(state): State<AppState>,
    Path(nk): Path<NamespaceAndKey>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let info = get_current_blob_info_by_ref(&state, &nk).await?;
    let size = info.blob.size;
    let etag = blob_etag(&info.blob);
    let (response, range) = if let Some(requested) = requested_range(&headers, etag.as_deref()) {
        let Some(range) = NonZeroU64::new(size).and_then(|size| requested.normalize(size)) else {
            return Err(build_response(0, etag)
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .body(Body::empty())
                .unwrap());
        };
        let response = build_response(range.size(), etag)
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, range.to_string());
        (response, Some(range))
    } else {
        (build_response(size, etag), None)
    };

    if size == 0 {
        // 何もないならそのまま返してしまえばいいじゃない
        return Ok(response
            .body("".into())
            .expect("should not fail to build empty body"));
    }

    for candidate in find_read_candidates(&info, &state.config, range.as_ref()) {
        let location = candidate.location;
        let mut url = candidate.config.url.clone();
        url.path_segments_mut()
            .unwrap()
            .push("v1")
            .push("simple")
            .push(&location.address);
        let mut request = state.client.get(url);
        if let Some(range) = &candidate.range {
            request = request.header(
                header::RANGE,
                format!("bytes={}-{}", range.start, range.end),
            );
        }
        let res = request.send().await;
        let res = match res {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(err=?e, storage=location.storage, "FAILED_TO_GET_BLOB_FROM_STORAGE_RES");
                continue;
            }
        };
        if !res.status().is_success()
            || (candidate.range.is_some() && res.status() != StatusCode::PARTIAL_CONTENT)
        {
            tracing::warn!(
                status = res.status().as_u16(),
                storage = location.storage,
                "FAILED_TO_GET_BLOB_FROM_STORAGE_HTTPERR"
            );
            continue;
        }
        if let Some(expected) = &candidate.range
            && !matches_content_range(res.headers(), expected)
        {
            tracing::warn!(
                storage = location.storage,
                expected = %expected,
                actual = ?res.headers().get(header::CONTENT_RANGE),
                "FAILED_TO_GET_BLOB_FROM_STORAGE_CONTENT_RANGE"
            );
            continue;
        }
        match read_candidate_body(&candidate, res, info.blob.size).await {
            Ok(body) => return Ok(response.body(body).expect("FAILED_TO_BUILD_RES")),
            Err(err) => {
                tracing::warn!(?err, storage = location.storage, "FAILED_TO_READ_BLOB_BODY");
            }
        }
    }

    let blob_id = uuid::Uuid::from_slice(&info.blob.id).unwrap();
    tracing::info!(blob_id=%blob_id, "FAILED_TO_GET_BLOB_NO_READABLE_PROVIDER");
    Err(StatusCode::SERVICE_UNAVAILABLE.into_response())
}
