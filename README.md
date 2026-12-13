# blobservices

貧者のためのS3

## 構成図

```mermaid
flowchart LR
    Client_A((Client))
    Client_B((Client))

    subgraph Region A
        subgraph blobgateway_A[blobgateway]
            blobgateway_A1[blobgateway]
        end
        subgraph blobstore_A1[blobstore]
            blobstore_local_A1[blobstore_local]
        end
        subgraph blobstore_A2[blobstore]
            blobstore_local_A2[blobstore_local]
        end
    end
    subgraph Region B
        subgraph blobgateway_B[blobgateway]
            blobgateway_B1[blobgateway]
        end
        subgraph blobstore_B1[blobstore]
            blobstore_local_B1[blobstore_local]
        end
        subgraph blobstore_B2[blobstore]
            blobstore_s3_B1[blobstore_s3]
        end
    end
    subgraph Region C
        blobmanager
        Postgres
    end
    subgraph AWS
        CloudFront
        S3
    end

    Client_A --> blobgateway_A1
    Client_B --> blobgateway_B1
    blobgateway_A1 --> blobstore_local_A1
    blobgateway_A1 --> blobstore_local_A2
    blobgateway_A1 --> blobstore_local_B1
    blobgateway_A1 --> blobstore_s3_B1
    blobgateway_B1 --> blobstore_local_A1
    blobgateway_B1 --> blobstore_local_A2
    blobgateway_B1 --> blobstore_local_B1
    blobgateway_B1 --> blobstore_s3_B1
    blobgateway_A1 --> blobmanager
    blobgateway_B1 --> blobmanager
    CloudFront --> S3
    blobstore_s3_B1 --> S3
    blobstore_s3_B1 --> CloudFront
    blobmanager --> Postgres
```

## コンポーネント

### blobmanager

blob のメタ情報 (サイズ、チェックサム、どのstoreにどのblobがあるかなど) を(PostgreSQLに)保持・提供している。
blob のデータ本体には関わらない (ので帯域がそんなに太くないサーバーに置いても大丈夫)。

`blobmanager migrate` でバイナリに埋め込まれた未適用のマイグレーションを実行し、サーバーを起動せずに終了する。
接続先は通常起動と同じく `BLOBMANAGER_DATABASE_URL` (未設定なら `DATABASE_URL`) で指定する。

### blobstore_*

blob のデータ本体を保持している (逆にメタデータなどは保存していない)。
実装さえすればランダムアクセス可能なほとんどすべてのストレージに対応可能。

現在は以下の実装がある。
* `blobstore_local`: ローカルファイルシステム用
* `blobstore_s3`: Amazon S3 用 (WIP)
  * 互換サーバーでも動くはずだが、`Expect: 100-continue` の対応が必須なので注意

#### blobstore_core

`blobstore_*` のサーバー実装を提供してくれる。

`blobstore_*` 側で `trait blobstore_core::BlobProvider` を実装し、 `blobstore_core::run(provider)` に渡すと HTTP サーバーが立つ。

### blobgateway

blobmanager からメタ情報を、 blobstore からデータを取得し、クライアントに提供する。
クライアントは blobgateway としか通信しない。
