use std::{
    io::{Error, ErrorKind},
    ops::Range,
};

use aes::{
    Aes128, Aes192, Aes256,
    cipher::{BlockCipherDecrypt, BlockModeDecrypt, KeySizeUser},
};
use async_fn_stream::try_fn_stream;
use bytes::Bytes;
use cbc::cipher::KeyIvInit;
use crypto_common::{Block, KeyInit};
use tokio::io::AsyncReadExt;
use tokio_util::io::StreamReader;

use crate::{
    proto::transform::aes_cbc_padding::Padding,
    transformers::{
        AesCbc, TransformCreationError,
        aes_cbc::AesKey,
        traits::{TransformBuilder, TransformRange, TransformStream},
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

// TODO: replace with trait aliases, https://github.com/rust-lang/rust/issues/41517
pub trait LikelyAes:
    BlockCipherDecrypt<BlockSize = <aes::Aes128 as crypto_common::BlockSizeUser>::BlockSize>
    + KeyInit
    + Send
    + 'static
{
}
impl<T> LikelyAes for T where
    T: BlockCipherDecrypt<BlockSize = <aes::Aes128 as crypto_common::BlockSizeUser>::BlockSize>
        + KeyInit
        + Send
        + 'static
{
}

impl<Aes: LikelyAes> DecAesCbcBuilder<Aes> {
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

impl<Aes: LikelyAes> TransformBuilder for DecAesCbcBuilder<Aes> {
    fn set_dst_range(
        &mut self,
        range: Range<u64>,
    ) -> Result<TransformRange, TransformCreationError> {
        if range.end > self.dst_size || range.start > range.end {
            return Err(TransformCreationError::WrongDstRange);
        }

        let src_range = if self.iv_prepended {
            // iv_prepended の場合、encrypted = decrypted + 16 になるが、結局 IV を前ブロックから読まないといけないので、代わりに end が1ブロック後になる
            range.start & !15..(range.end + 16 + 15) & !15
        } else {
            // iv_prepended でない場合、encrypted = decrypted になるが、最初のブロックでない場合は前ブロックからIVを読まないといけないので、1ブロック前から読み始める必要がある
            // (最初のブロックの場合は事前に提供されたIVを読む)
            range.start.saturating_sub(16) & !15..(range.end + 15) & !15
        };
        // TODO: 最後のブロックが丸ごとpaddingになる場合、最終byteまで取得している場合はそのverifyを行うようにする

        let dst_range = range.start & !15..self.dst_size.min((range.end + 15) & !15);
        self.decrypt_range = dst_range.clone();

        Ok(TransformRange {
            src_range,
            dst_range,
        })
    }

    fn build(self: Box<Self>, upstream: TransformStream) -> TransformStream {
        Box::pin(try_fn_stream(|emitter| async move {
            let mut reader = StreamReader::new(upstream);
            let mut iv = [0u8; 16];
            if !self.iv_prepended && self.decrypt_range.start < 16 {
                iv.copy_from_slice(self.expected_iv.as_ref().unwrap());
            } else {
                reader.read_exact(&mut iv).await?;
                if self.decrypt_range.start < 16
                    && let Some(expected_iv) = self.expected_iv
                    && expected_iv != iv
                {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        "received IV didn't match with expected_iv",
                    ));
                }
            }
            let mut decryptor = cbc::Decryptor::<Aes>::new(&self.key, &iv.into());

            let final_block = self.dst_size.saturating_sub(16);
            let end = self.decrypt_range.end;

            for i in self.decrypt_range.step_by(16) {
                let mut block: Block<Aes> = [0; 16].into();
                reader.read_exact(&mut block).await?;
                decryptor.decrypt_block(&mut block);
                let block = Bytes::from_owner(block);
                if i >= final_block {
                    // TODO: verify padding
                    emitter.emit(block.slice(0..(end - i) as usize)).await;
                } else {
                    emitter.emit(block).await;
                }
            }

            Ok(())
        }))
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use futures::stream;
    use proptest::strategy::Strategy;
    use tokio::io::AsyncReadExt;
    use tokio_util::io::StreamReader;

    use crate::{
        proto::transform::TransformAesCbcParameters,
        transformers::{AesCbc, TransformerBase},
    };

    const KEY: [u8; 16] = [0x51; 16];
    const DECRYPTED: &[u8; 20] = b"Hello, BlobServices!";
    const ENCRYPTED: [u8; 48] = hex_literal::hex!(
        "41414141414141414141414141414141" // IV
        "726F91857B72355726A988BE7A3F6B31"
        "A9467170965D385517BD223EEBAC871A"
    );

    fn make_aescbc() -> AesCbc {
        AesCbc::new(
            &TransformAesCbcParameters {
                iv: Some(ENCRYPTED[0..16].to_vec()),
                iv_prepended: Some(true),
                key: Some(KEY.to_vec()),
                padding: Some(crate::proto::transform::AesCbcPadding {
                    padding: Some(crate::proto::transform::aes_cbc_padding::Padding::Pkcs7(
                        crate::proto::transform::Void {},
                    )),
                }),
            },
            ENCRYPTED.len() as u64,
            DECRYPTED.len() as u64,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn simple() {
        let aescbc = make_aescbc();
        let mut decaescbc = aescbc.straight();
        let request_range = 0..DECRYPTED.len() as u64;
        let ranges = decaescbc.set_dst_range(request_range).unwrap();
        let encrypted = Bytes::from_static(
            &ENCRYPTED[ranges.src_range.start as usize..ranges.src_range.end as usize],
        );
        let decaescbc = decaescbc.build(Box::pin(stream::iter([Ok(encrypted)])));
        let mut reader = StreamReader::new(decaescbc);
        let mut buf = vec![0u8; (ranges.dst_range.end - ranges.dst_range.start) as usize];
        reader.read_exact(&mut buf).await.unwrap();
        assert_eq!(buf, DECRYPTED);
        assert_eq!(
            reader.read(&mut [0; 1]).await.unwrap(),
            0,
            "stream too long"
        );
    }

    #[tokio::test]
    async fn partial() {
        let aescbc = make_aescbc();
        let mut decaescbc = aescbc.straight();
        let request_range = 16..DECRYPTED.len() as u64;
        let ranges = decaescbc.set_dst_range(request_range.clone()).unwrap();
        assert_eq!(ranges.src_range.start, 16);
        let encrypted = Bytes::from_static(
            &ENCRYPTED[ranges.src_range.start as usize..ranges.src_range.end as usize],
        );
        let decaescbc = decaescbc.build(Box::pin(stream::iter([Ok(encrypted)])));
        let mut reader = StreamReader::new(decaescbc);
        let mut buf = vec![0u8; (ranges.dst_range.end - ranges.dst_range.start) as usize];
        reader.read_exact(&mut buf).await.unwrap();
        assert_eq!(
            reader.read(&mut [0; 1]).await.unwrap(),
            0,
            "stream too long"
        );
        assert_eq!(
            buf,
            &DECRYPTED[ranges.dst_range.start as usize..ranges.dst_range.end as usize]
        );
    }

    #[test]
    fn random() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();

        let range_strategy = (0..DECRYPTED.len() as u64)
            .prop_flat_map(|start| (start..DECRYPTED.len() as u64).prop_map(move |end| start..end));

        proptest::proptest!(|(request_range in range_strategy)| {
            let aescbc = make_aescbc();
            let mut decaescbc = aescbc.straight();
            let ranges = decaescbc.set_dst_range(request_range.clone()).unwrap();

            proptest::prop_assert!(ranges.dst_range.start <= request_range.start);
            proptest::prop_assert!(ranges.dst_range.end >= request_range.end);

            let encrypted = Bytes::from_static(
                &ENCRYPTED[ranges.src_range.start as usize..ranges.src_range.end as usize],
            );
            let decaescbc = decaescbc.build(Box::pin(stream::iter([Ok(encrypted)])));
            let mut reader = StreamReader::new(decaescbc);
            let mut buf = vec![0u8; (ranges.dst_range.end - ranges.dst_range.start) as usize];
            rt.block_on(reader.read_exact(&mut buf)).unwrap();
            proptest::prop_assert_eq!(rt.block_on(reader.read(&mut [0; 1])).unwrap(), 0, "stream too long");
            proptest::prop_assert_eq!(
                &buf,
                &DECRYPTED[ranges.dst_range.start as usize..ranges.dst_range.end as usize]
            );
        });
    }
}
