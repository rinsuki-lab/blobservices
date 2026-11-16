use std::ops::Range;

use crate::transformers::TransformCreationError;

pub trait TransformerBase {
    type Config;

    fn new(
        config: &Self::Config,
        src_size: u64,
        dst_size: u64,
    ) -> Result<Self, TransformCreationError>
    where
        Self: std::marker::Sized;

    fn straight(
        &self,
        parameters: TransformerCreateParameters,
    ) -> (Range<u64>, Box<dyn Transformer>);
    fn reversed(
        &self,
        parameters: TransformerCreateParameters,
    ) -> Result<(Range<u64>, Box<dyn Transformer>), TransformCreationError>;
}

pub struct TransformerCreateParameters {
    // 出力後に欲しいバイト範囲
    pub dst_range: Range<u64>,
}

pub trait Transformer {
    fn push(&mut self, src: &[u8]) -> &[u8];
    fn finish(self) -> Vec<u8>;
}
