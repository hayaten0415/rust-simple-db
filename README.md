# rust-simple-db

Edward Sciore著『Database Design and Implementation, Second Edition』のSimpleDBをベースに、教育用RDBMSをRustでゼロから実装するプロジェクト。

目的はRDBMSの完成ではなく、内部構造・設計原理・不変条件・障害時の挙動・トレードオフの理解である。

## 出典と位置づけ

設計は Edward Sciore, *Database Design and Implementation, Second Edition* (Springer, 2020) と、同書が題材にする SimpleDB に基づく。

このリポジトリは、同書を読みながら学習目的で独自にRustで実装したものである。著者および出版社とは関係がなく、SimpleDBのJavaコードや同書の本文・図は含まない。

## 実行方法

```sh
cargo build
cargo test
```

Rust stable(edition 2024)を使用する。

## 書籍PDFについて

一次資料のPDFは各自で用意し、次のパスに配置する。

```
docs/reference/Database Design and Implementation 2nd Edition.pdf
```

PDFは `.gitignore` で除外しており、リポジトリには含めない。

## 全体構成

```
.
├── CLAUDE.md          # 学習・実装の進め方(Claude Code向けの指示)
├── README.md
├── LEARNING.md        # 学習の現在地・設計判断・不変条件の記録
├── Cargo.toml
├── docs/
│   ├── roadmap.md     # 章ごとの実装計画と進捗
│   ├── architecture.md# 全体アーキテクチャと依存関係
│   ├── decisions/     # 設計判断の記録
│   └── reference/     # 書籍PDF(Git管理外)
├── src/
└── tests/
```

## 進捗

[LEARNING.md](LEARNING.md) と [docs/roadmap.md](docs/roadmap.md) を参照。
