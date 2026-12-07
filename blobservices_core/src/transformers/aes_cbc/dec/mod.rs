use std::ops::Range;

use aes::{Aes128, Aes192, Aes256, cipher::KeySizeUser};
use tokio_util::io::StreamReader;

use crate::{
    proto::transform::aes_cbc_padding::Padding,
    transformers::{
        AesCbc, TransformCreationError,
        aes_cbc::{AesKey, block_buffer::BlockBuffer},
        traits::{TransformBuilder, TransformStream},
    },
};

pub struct DecAesCbcBuilder<AesDecrypter>
where
    AesDecrypter: aes::cipher::BlockCipherDecrypt + KeySizeUser,
{
    key: crypto_common::Key<AesDecrypter>,
    expected_iv: Option<super::AesCbcIv>,
    iv_prepended: bool,
    padding: Padding,

    src_size: u64,
    dst_size: u64,

    decrypt_range: Range<u64>,
}

pub fn new_boxed_decaescbc(aes_cbc: &AesCbc) -> Box<dyn TransformBuilder> {
    match &aes_cbc.key {
        AesKey::Aes128(key) => Box::new(DecAesCbcBuilder::<Aes128>::new(key, aes_cbc)),
        AesKey::Aes192(key) => Box::new(DecAesCbcBuilder::<Aes192>::new(key, aes_cbc)),
        AesKey::Aes256(key) => Box::new(DecAesCbcBuilder::<Aes256>::new(key, aes_cbc)),
    }
}

impl<Aes: aes::cipher::BlockCipherDecrypt + KeySizeUser> DecAesCbcBuilder<Aes> {
    fn new(key: &crypto_common::Key<Aes>, aes_cbc: &AesCbc) -> DecAesCbcBuilder<Aes> {
        DecAesCbcBuilder {
            key: key.clone(),
            expected_iv: aes_cbc.iv,
            iv_prepended: aes_cbc.iv_prepended,
            padding: aes_cbc.padding.clone(),

            src_size: aes_cbc.src_size,
            dst_size: aes_cbc.dst_size,

            decrypt_range: 0..aes_cbc.dst_size,
        }
    }
}

impl<Aes: aes::cipher::BlockCipherDecrypt + KeySizeUser> TransformBuilder
    for DecAesCbcBuilder<Aes>
{
    fn set_dst_range(&mut self, range: Range<u64>) -> Result<Range<u64>, TransformCreationError> {
        if range.end > self.dst_size || range.start > range.end {
            return Err(TransformCreationError::WrongDstRange);
        }

        self.decrypt_range = range.clone();

        if self.iv_prepended {
            // iv_prepended の場合、encrypted = decrypted + 16 になるが、結局 IV を前ブロックから読まないといけないので、代わりに end が1ブロック後になる
            Ok(range.start & !15..(range.end + 16 + 15) & !15)
        } else {
            // iv_prepended でない場合、encrypted = decrypted になるが、最初のブロックでない場合は前ブロックからIVを読まないといけないので、1ブロック前から読み始める必要がある
            // (最初のブロックの場合は事前に提供されたIVを読む)
            Ok(range.start.saturating_sub_signed(16) & !15..(range.end + 15) & !15)
        }
    }

    fn build(self: Box<Self>, upstream: TransformStream) -> TransformStream {
        let reader = StreamReader::new(upstream);
        todo!()
    }
}
