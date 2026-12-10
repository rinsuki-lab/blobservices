FROM rust:1.100.1-trixie as build

WORKDIR /blobservices

RUN \
    --mount=type=tmpfs,target=/var/cache/apt \
    --mount=type=tmpfs,target=/var/lib/apt \
    apt-get update && apt-get install -y protobuf-compiler

RUN \
    --mount=type=bind,src=blobgateway,dst=blobgateway \
    --mount=type=bind,src=blobmanager,dst=blobmanager \
    --mount=type=bind,src=blobmanager_client,dst=blobmanager_client \
    --mount=type=bind,src=blobservices_core,dst=blobservices_core \
    --mount=type=bind,src=blobstore_core,dst=blobstore_core \
    --mount=type=bind,src=blobstore_local,dst=blobstore_local \
    --mount=type=bind,src=blobstore_s3,dst=blobstore_s3 \
    --mount=type=bind,src=Cargo.toml,dst=Cargo.toml \
    --mount=type=bind,src=Cargo.lock,dst=Cargo.lock \
    --mount=type=bind,src=.sqlx,dst=.sqlx \
    --mount=type=tmpfs,target=/usr/local/cargo/registry \
    --mount=type=tmpfs,target=target/release/build \
    cargo build --release

FROM gcr.io/distroless/cc-debian13:nonroot
WORKDIR /blobservices
COPY --from=build /blobservices/target/release/blob* ./
