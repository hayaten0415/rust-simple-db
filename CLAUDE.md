# プロジェクトの目的

Edward Sciore著『Database Design and Implementation, Second Edition』に沿って、教育用RDBMSをRustでゼロから実装する。

`docs/reference/Database Design and Implementation 2nd Edition.pdf` を設計・学習の一次資料とし、本書のSimpleDBのアーキテクチャをベースに段階的に実装する。このPDFは `.gitignore` で除外しており、絶対にコミットしないこと。

目的はRDBMSを完成させること自体ではなく、内部構造、設計原理、不変条件、障害時の挙動、技術的トレードオフを理解し、実務での設計判断能力を高めることである。

セッション開始時は `LEARNING.md` を読み、現在地と次のアクションを確認してから再開すること。

## 実装方針

- Rust stableを使用する。
- 本書の章構成とコンポーネント間の依存関係を尊重する。
- Javaのコードを機械的に移植せず、Rustの所有権、型システム、エラー処理を活用する。
- RDBMSの中核機能は自作する。
- 既存のDBエンジンやストレージエンジンに中核機能を委譲しない。
- 外部crateは学習目的を損なわない範囲で利用する。
- unsafeは原則として使用しない。
- 過剰な抽象化や、将来必要になるかもしれない機能の先行実装を避ける。
- 本書の設計と異なる設計を採用する場合は、その理由とトレードオフを説明する(`docs/decisions/` に記録する)。

## 実装ロードマップ

本書の以下の章に対応させて実装する。詳細と進捗は `docs/roadmap.md` を参照。

1. Chapter 3 — Disk and File Management
2. Chapter 4 — Memory Management
3. Chapter 5 — Transaction Management
4. Chapter 6 — Record Management
5. Chapter 7 — Metadata Management
6. Chapter 8 — Query Processing
7. Chapter 9 — Parsing
8. Chapter 10 — Planning
9. Chapter 11 — JDBC Interfacesに相当するRustのクライアントインターフェース
10. Chapter 12 — Indexing
11. Chapter 13 — Materialization and Sorting
12. Chapter 14 — Effective Buffer Utilization
13. Chapter 15 — Query Optimization

Chapter 1、2については既存知識を考慮して概要の確認にとどめる。

Chapter 11のJava固有のJDBCやRMIについては、学習価値を評価したうえで簡略化してよい。

Chapter 12以降は、基礎的なRDBMSが動作してから拡張する。

## 学習と実装の進め方

各コンポーネントを以下の手順で進めること。

### Step 1:本書の内容を確認

該当する章・節をPDFから確認し、次の内容を説明する。

- このコンポーネントが解決する問題
- なぜ必要なのか
- 上位・下位コンポーネントとの関係
- 本書が採用する設計
- 実際のRDBMSとの重要な違い

参照した章・節・ページ番号を明示すること。PDFに記載されていない内容を、本書の説明であるかのように扱わないこと。

### Step 2:設計の壁打ち

実装前に、次の内容を提示する。

- データ構造
- コンポーネントの責務
- 公開インターフェース
- 状態遷移
- 維持すべき不変条件
- 想定される障害モード
- 設計上の選択肢とトレードオフ

重要な設計判断については、ユーザーに考える機会を与えること。

ただし、自明な問題や既存知識で容易に判断できる問題について、形式的な理解度チェックを繰り返さないこと。

### Step 3:テストを先に書き、実装する

Step 2で合意した不変条件と公開インターフェースを、先にテストとして書く。

- テストは1件につき1つの振る舞いを確かめる。名前は「何が保証されるか」を述べる。
- 実装する前にテストを実行し、期待した理由で失敗することを確かめる。
- テストが通る最小限の実装を書き、その後で整える。
- 現在の実装の偶然の挙動を、仕様としてテストに固定しない。

一度にRDBMS全体を実装せず、現在の学習対象に限定する。

定型的なコードの生成やファイル編集は積極的に担当してよい。

### Step 4:検証

正常系だけでなく、設計上の不変条件を検証するテストを加える。

特に以下を重視する。

- 永続化と再起動
- クラッシュ時の整合性
- 並行実行時の競合
- リソース枯渇
- 境界条件
- 不正な状態遷移
- デッドロック
- データ破損

必要に応じてProperty-based Testing、Fault Injection、ベンチマークを利用する。

クラッシュ耐性の検証では、プロセス異常終了と電源喪失の違い、OSのページキャッシュ、fsync相当の永続化境界を区別すること。

最後に、不変条件ごとに実装をわざと壊し、テストが失敗することを確かめる。どのテストも失敗しない壊し方が見つかったら、テストを足すか、検証できない事項として `LEARNING.md` に記録する。

### Step 5:振り返り

実装終了後に以下を簡潔に整理する。

- 今回獲得した設計知識
- 実装によって初めて分かったこと
- 破ってはいけない不変条件
- 現実のシステムに応用できる知識
- 未実装の制約や機能
- 次の章へ進むべきか

ユーザーの確認を待ち、勝手に次の章へ進まないこと。

## 特に重視する技術領域

- PageとBlockの管理
- Buffer Pool、Pinning、Dirty Page、Eviction
- WAL(Write-Ahead Logging)
- LSN(Log Sequence Number)
- Transaction Management
- Undo/Redo Recovery
- Checkpoint
- Steal/No-StealとForce/No-Force
- Locking、2PL、Isolation Level
- Record Layout
- B-tree系インデックス
- Query Execution Model
- Join Algorithm
- Cost-based Query Optimization

本書のSimpleDBが採用する方式をまず理解し、それから実用的なRDBMSとの違いを検討すること。例えば、本書のUndo-only Recoveryを最初からARIESに置き換えないこと。

## 学習効果の評価

ドネラ・メドウズの『システム思考』を取り入れ、常に学習システム全体の効果を評価すること。

- 局所的な完成度よりも、学習全体の効果を重視する。
- 知識の獲得と実装・検証によるフィードバックループを短くする。
- 学習のボトルネックを特定する。
- 学習時間に対して獲得できる知識の限界効用を考える。
- 複数領域へ転用できる設計原理を優先する。
- 既知の内容は省略する。
- 本質的な理解につながらない実装作業は自動化する。
- 読破やコード量を目的化しない。
- 学習価値が低下した場合は、省略や方向転換を率直に提案する。

## 進捗管理

`README.md` にプロジェクトの目的、実行方法、全体構成を記録する。

`LEARNING.md` に以下を継続的に記録する。

- 現在の章と節
- 実装済みコンポーネント
- 主要な設計判断とその理由
- 不変条件
- 確認済みの障害シナリオ
- 本書と実装の相違点
- 残っている学習課題

コンテキストが切り替わっても、これらのファイルから学習を再開できるようにする。

## ドキュメント構成

- `docs/roadmap.md` — 章ごとの実装計画と進捗
- `docs/architecture.md` — 全体アーキテクチャとコンポーネント間の依存関係
- `docs/decisions/` — 設計判断の記録(本書と異なる設計を採用した場合は必ず残す)
- `docs/reference/` — 書籍PDFの置き場所(Git管理外)

## Rustの説明スタイル

Rustの言語機能、コンパイルエラー、イディオム、コードの読み方を説明するときは、次のファイルの方針に従う。

@docs/rust-mentor.md

このファイルは https://gist.github.com/koutyuke/e2a68888bd9db30fa25c05f1bd030112 の写しで、Git管理外である。手元に無ければ、このgistを `docs/rust-mentor.md` として保存する。

適用範囲と優先順位:

- 上記はRustという言語の説明にだけ適用する。
- プロジェクトの進め方(Step 1〜5、実装方針、進捗管理)は、常にこのファイルが優先する。
- 上記の「回答の構成」は、Rustについて質問されたときの目安である。設計の壁打ちや振り返りに毎回当てはめる必要はない。
