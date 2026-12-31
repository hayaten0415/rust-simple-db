# Architecture

全体のアーキテクチャとコンポーネント間の依存関係を記録する。

> 根拠の範囲: 現時点で本文を確認したのは目次(pp. ix–xii)、1.3–1.5節(pp. 8–12)、Chapter 3(pp. 49–78)のみ。
> それ以外の章の記述は「目次の節タイトル」と「Chapter 3内の前方参照」からの推定であり、各章のStep 1で本文を確認して更新する。

## 全体像

SimpleDBはエンジン(データを保持する部分)とクライアント(UI)を分離し、組み込み接続とサーバ接続の両方を持つ(1.3–1.4節, pp. 8–11)。エンジンが扱うデータベースは同時に1つ(p. 11)。

下位から上位への積み上げ(章 = 層):

```
 Ch11  Client interface (embedded / server)
 Ch10  Planner            ── Ch15 Query optimization
 Ch9   Parser
 Ch8   Query processing (scans, predicates) ── Ch12 Index / Ch13 Sort・Materialize / Ch14 Multibuffer
 Ch7   Metadata (table / view / stat / index catalog)
 Ch6   Record (record page, table scan)
 Ch5   Transaction (recovery + concurrency)
 Ch4   Log manager / Buffer manager
 Ch3   File manager (BlockId, Page, FileMgr)
 ────  OS file system
```

## コンポーネント間の依存関係

確認済み(Chapter 3本文より):

- File managerはOSファイルをブロック単位でのみ読み書きする唯一の層(3.4節 p. 65, 3.5節 pp. 66–71)。
- Buffer manager(Ch4)とLog manager(Ch4)は、どちらも `Page` を介してFile managerを使う。本書では `Page` のコンストラクタが用途別に2つある(p. 67, p. 71)。
- File managerの書き込みが「いつディスクに到達するか」をエンジンが把握できることが、Chapter 5のリカバリの前提になる(p. 71)。
- Chapter 13のmaterializeが作る一時ファイルは、File managerの起動時に削除される(p. 71)。

推定(目次より、未確認):

- Ch5 TransactionはCh4のLog/Bufferの上に、Recovery(5.3)とConcurrency(5.4)を載せる。
- Ch6以降はTransaction経由でのみブロックにアクセスする。

## 本書の設計との相違点

個別の判断は `decisions/` に記録する。現時点ではなし(Chapter 3は設計議論中)。
