use std::ops::Range;

use futures_core::stream::BoxStream;

use super::TransformCreationError;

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

pub type TransformStream = BoxStream<'static, std::io::Result<bytes::Bytes>>;

pub struct TransformRange {
    pub src_range: Range<u64>,
    pub dst_range: Range<u64>,
}

pub trait TransformBuilder {
    /// 変換後に欲しい範囲を指定し、変換前に入れるべき範囲と変換後に帰ってくる範囲を返す
    /// リザルトの dst_range は入力の前後を含む可能性があり、その場合は差分を捨てないと意図した結果にならないので注意！
    /// (シーク不可能な transform の余分な部分を将来的にキャッシュできるようにするための仕組み)
    fn set_dst_range(
        &mut self,
        range: Range<u64>,
    ) -> Result<TransformRange, TransformCreationError>;
    fn build(self: Box<Self>, upstream: TransformStream) -> TransformStream;
}
