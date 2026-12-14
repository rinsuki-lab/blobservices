use std::{
    collections::{HashMap, HashSet},
    io,
    ops::Range,
    sync::Arc,
};

use axum::body::Bytes;
use blobservices_core::{
    parsers::http_content_range::ContentRange,
    proto::manager::{
        BlobInfo, BlobLocation, BlobSourceTransform, GetBlobRefResponse, blob_operation::Operation,
    },
    transformers::{TransformCreationError, TransformerBase, make_transformer_from_proto},
};
use futures::stream::BoxStream;

use crate::config::{Config, StoreServerConfig};

pub(super) type ByteStream = BoxStream<'static, io::Result<Bytes>>;
type BuildTransform =
    dyn Fn(ByteStream) -> Result<ByteStream, TransformCreationError> + Send + Sync;

#[derive(Clone)]
pub(super) struct TransformStep {
    /// Byte offsets relative to the first byte emitted by this transformer.
    pub keep: Range<u64>,
    pub build: Arc<BuildTransform>,
}

fn plan_transform(
    operation: &BlobSourceTransform,
    source_size: u64,
    destination_size: u64,
    requested: Range<u64>,
) -> Option<(Range<u64>, TransformStep)> {
    let reverse = operation.is_reverse;
    // The manager swaps the edge endpoints for reverse operations. The factory
    // takes the sizes in the original transform's direction.
    let (src, dst) = if reverse {
        (destination_size, source_size)
    } else {
        (source_size, destination_size)
    };
    let transform = operation.transform.transform.as_ref()?;
    let base = make_transformer_from_proto(transform, src, dst).ok()?;
    let new_builder = move || {
        if reverse {
            base.reversed()
        } else {
            Ok(base.straight())
        }
    };
    let ranges = new_builder().ok()?.set_dst_range(requested.clone()).ok()?;
    let keep = requested.start - ranges.dst_range.start..requested.end - ranges.dst_range.start;
    // Only the configuration crosses the HTTP await. Build a fresh stream for each attempt.
    let build = Arc::new(move |input| {
        let mut builder = new_builder()?;
        builder.set_dst_range(requested.clone())?;
        Ok(builder.build(input))
    });
    Some((ranges.src_range, TransformStep { keep, build }))
}

pub(super) struct ReadCandidate<'a> {
    pub location: &'a BlobLocation,
    pub config: &'a StoreServerConfig,
    pub range: Option<ContentRange>,
    /// Ordered from the stored bytes towards the requested blob.
    pub transforms: Vec<TransformStep>,
}

enum Visit<'a> {
    Enter {
        blob: &'a BlobInfo,
        requested: Range<u64>,
        transform: Option<TransformStep>,
    },
    Leave {
        id: &'a [u8],
        transform_count: usize,
    },
}

pub(super) fn find_read_candidates<'a>(
    info: &'a GetBlobRefResponse,
    config: &'a Config,
    client_range: Option<&ContentRange>,
) -> Vec<ReadCandidate<'a>> {
    let blobs: HashMap<_, _> = std::iter::once(&info.blob)
        .chain(&info.related_blobs)
        .map(|blob| (blob.id.as_slice(), blob))
        .collect();
    let mut locations = HashMap::<_, Vec<_>>::new();
    for location in &info.locations {
        if let Some(store) = config.stores.get(&location.storage)
            && store.can_read
        {
            locations
                .entry(location.blob_id.as_slice())
                .or_default()
                .push((location, store));
        }
    }
    let mut operations = HashMap::<_, Vec<_>>::new();
    for operation in &info.operations {
        operations
            .entry(operation.dst_blob_id.as_slice())
            .or_default()
            .push(operation);
    }

    let mut pending = vec![Visit::Enter {
        blob: &info.blob,
        requested: client_range.map_or(0..info.blob.size, |range| range.start..range.end + 1),
        transform: None,
    }];
    let mut path = HashSet::new();
    let mut transforms = Vec::new();
    let mut candidates = Vec::new();
    while let Some(visit) = pending.pop() {
        let (blob, requested, transform) = match visit {
            Visit::Enter {
                blob,
                requested,
                transform,
            } => (blob, requested, transform),
            Visit::Leave {
                id,
                transform_count,
            } => {
                path.remove(id);
                transforms.truncate(transform_count);
                continue;
            }
        };
        let id = blob.id.as_slice();
        if !path.insert(id) {
            continue;
        }
        pending.push(Visit::Leave {
            id,
            transform_count: transforms.len(),
        });
        if let Some(step) = transform {
            transforms.push(step);
        }
        for &(location, config) in locations.get(id).into_iter().flatten() {
            candidates.push(ReadCandidate {
                location,
                config,
                range: (client_range.is_some() || id != info.blob.id).then(|| ContentRange {
                    start: requested.start,
                    end: requested.end - 1,
                    entire_size: blob.size,
                }),
                transforms: transforms.iter().rev().cloned().collect(),
            });
        }
        for edge in operations.get(id).into_iter().flatten() {
            let source = blobs[edge.src_blob_id.as_slice()];
            let (requested, transform) = match &edge.operation {
                Some(Operation::Slice(slice)) => {
                    let offset = slice.dst_start();
                    if requested.start < offset
                        || requested.end - offset > slice.size.unwrap_or(blob.size)
                    {
                        continue;
                    }
                    let start = slice.src_start() + (requested.start - offset);
                    (start..start + (requested.end - requested.start), None)
                }
                Some(Operation::Transform(operation)) => {
                    let Some((range, step)) =
                        plan_transform(operation, source.size, blob.size, requested.clone())
                    else {
                        continue;
                    };
                    (range, Some(step))
                }
                None => continue,
            };
            pending.push(Visit::Enter {
                blob: source,
                requested,
                transform,
            });
        }
    }
    candidates.sort_unstable_by_key(|candidate| {
        (
            candidate.config.priority,
            candidate
                .range
                .as_ref()
                .map_or(info.blob.size, ContentRange::size),
            candidate.transforms.len(),
        )
    });
    candidates
}
