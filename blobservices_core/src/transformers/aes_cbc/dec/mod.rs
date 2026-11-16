use std::ops::Range;

use aes::{Aes128, Aes192, Aes256, cipher::KeySizeUser};

use crate::{
    proto::transform::aes_cbc_padding::Padding,
    transformers::{
        AesCbc,
        aes_cbc::{AesKey, block_buffer::BlockBuffer},
        traits::{Transformer, TransformerCreateParameters},
    },
};

pub struct DecAesCbc<AesDecrypter>
where
    AesDecrypter: aes::cipher::BlockCipherDecrypt + KeySizeUser,
{
    state: DecAesCbcState<AesDecrypter>,
    decrypt_range: Range<u64>,

    padding: Padding,
}

enum DecAesCbcState<AesDecrypter>
where
    AesDecrypter: aes::cipher::BlockCipherDecrypt + KeySizeUser,
{
    ReceivingIv {
        key: crypto_common::Key<AesDecrypter>,
        expected_iv: Option<super::AesCbcIv>,
        received_iv: ([u8; 16], usize),
    },
    ReceivingBlock {
        // TODO
        aes: cbc::Decryptor<AesDecrypter>,
        block_buffer: BlockBuffer,
        filled: usize,
    },
}

pub fn new_boxed_decaescbc(
    aes_cbc: &AesCbc,
    parameters: TransformerCreateParameters,
) -> (Range<u64>, Box<dyn Transformer>) {
    (
        if aes_cbc.iv_prepended {
            // iv_prepended の場合、encrypted = decrypted + 16 になるが、結局 IV を前ブロックから読まないといけないので、代わりに end が1ブロック後になる
            parameters.dst_range.start & 15..(parameters.dst_range.end + 16 + 15) & 15
        } else {
            // iv_prepended でない場合、encrypted = decrypted になるが、最初のブロックでない場合は前ブロックからIVを読まないといけないので、1ブロック前から読み始める必要がある
            // (最初のブロックの場合は事前に提供されたIVを読む)
            parameters.dst_range.start.saturating_sub_signed(16) & 15
                ..(parameters.dst_range.end + 15) & 15
        },
        match &aes_cbc.key {
            AesKey::Aes128(key) => Box::new(DecAesCbc::<Aes128>::new(key, aes_cbc, parameters)),
            AesKey::Aes192(key) => Box::new(DecAesCbc::<Aes192>::new(key, aes_cbc, parameters)),
            AesKey::Aes256(key) => Box::new(DecAesCbc::<Aes256>::new(key, aes_cbc, parameters)),
        },
    )
}

impl<Aes: aes::cipher::BlockCipherDecrypt + KeySizeUser> DecAesCbc<Aes> {
    fn new(
        key: &crypto_common::Key<Aes>,
        aes_cbc: &AesCbc,
        parameters: TransformerCreateParameters,
    ) -> DecAesCbc<Aes> {
        DecAesCbc {
            state: DecAesCbcState::ReceivingIv {
                key: key.clone(),
                expected_iv: aes_cbc.iv,
                received_iv: if aes_cbc.iv_prepended {
                    ([0; _], 0)
                } else {
                    let expected_iv = aes_cbc.iv.unwrap();
                    (expected_iv.into(), expected_iv.len())
                },
            },
            decrypt_range: parameters.dst_range,
            padding: aes_cbc.padding.clone(),
        }
    }
}

impl<Aes: aes::cipher::BlockCipherDecrypt + KeySizeUser> Transformer for DecAesCbc<Aes> {
    fn push(&mut self, src: &[u8]) -> &[u8] {
        todo!()
    }

    fn finish(self) -> Vec<u8> {
        todo!()
    }
}
