use std::ops::Range;

use futures_core::stream::BoxStream;

use super::{TransformCreationError, TransformError};

pub trait TransformerBase {
    type Config;

    fn new(
        config: &Self::Config,
        src_size: u64,
        dst_size: u64,
    ) -> Result<Self, TransformCreationError>
    where
        Self: std::marker::Sized;

    fn straight(&self) -> Box<dyn TransformBuilder>;
    fn reversed(&self) -> Result<Box<dyn TransformBuilder>, TransformCreationError>;
}

pub type TransformStream = BoxStream<'static, Result<bytes::Bytes, TransformError>>;

pub trait TransformBuilder {
    /// 変換後に欲しい範囲を指定し、変換前に入れるべき範囲を返す
    fn set_dst_range(&mut self, range: Range<u64>) -> Result<Range<u64>, TransformCreationError>;
    fn build(self: Box<Self>, upstream: TransformStream) -> TransformStream;
}
