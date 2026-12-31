# LEARNING

コンテキストが切り替わっても、このファイルから学習を再開できるようにする。

## 現在地

- 章・節: Chapter 3 — Disk and File Management(3.5 The SimpleDB File Manager, pp. 66–73)
- フェーズ: Step 2 設計の壁打ち中(コード未着手)
- 済み: 目次、1.3–1.5節、Chapter 3の読解。全体像は `docs/architecture.md`、計画は `docs/roadmap.md`。

## 次のアクション

1. 合意済みのChapter 3の設計を `docs/decisions/` に記録する。方針は「本書に従う。離れるのはJavaからRustへの移し替えで選択を迫られる箇所だけ」。
   - 永続化: 書き込みのたびに `sync_data`(本書の "rws" 相当)。
   - 並行制御: `FileMgr` 全体を1つのMutexで守る(本書の synchronized 相当)。
   - Pageの範囲外アクセス: panic。
   - 文字列: `max_length(n) = 4 + n`(バイト長)。
   - ブロック番号: `i32`。
   - I/Oエラー: `Result`。
   - EOF超えの読み込み: ゼロ埋めして成功(本書の挙動は偶然の産物でそのまま移せないため)。
   - 障害注入の差し替え点: 作らない。
2. Step 3(実装)に進む。

### 実装せず差分候補として残すもの(Step 5で扱う)

- 新規ファイル作成時の親ディレクトリfsync
- sync失敗後に `FileMgr` を使用不能にすること
- ディスク由来の不正な長さ・オフセットをエラーとして扱うこと
- pread/pwriteによるロックの縮小
- 電源喪失をモデル化した偽ディスクによる検証。これが無い間、永続化の契約はテストで未検証(`sync_data` を消してもテストは通る)。Ch5のクラッシュテストで必要になった時点で作る。

## Chapter 4を先読みして分かったこと(Ch3の論点2・4の判断材料)

Ch4は 4.1–4.5節(pp. 79–100)を読解済み。Ch4自体のStep 1はまだ行っていない。

- データファイルへのI/Oは、すべて `BufferMgr` の synchronized メソッドの内側で起きる(Fig. 4.13 p. 97, Fig. 4.14 pp. 99–100)。1ブロックは高々1バッファにしか載らない(`findExistingBuffer`)。同一ブロックの読み書きの重なりは `BufferMgr` が防いでいる。
- ログファイルは別。`LogMgr.append` は synchronized だが `flush` はそうでない(Fig. 4.6 p. 86)。`LogIterator` は `LogMgr` のロックの外で `fm.read` する(Fig. 4.7 p. 87)。現在のログブロックについては、読み書きの重なりを防いでいるのは `FileMgr` のロックだけ(コードからの読み取り)。
- 本書の `BufferTest` は、存在しないブロックを読んでゼロが返ることに依存している(Fig. 4.11, p. 94)。

## Chapter 5・6を拾い読みして分かったこと(同上)

該当箇所だけ確認した(5.2節、5.3.1節、Fig. 5.16、5.4.5節、Fig. 5.29、Fig. 6.19)。章全体のStep 1はまだ行っていない。

- `doRollback` は稼働中に `lm.iterator()` を使う(Fig. 5.16, pp. 124–125)。他トランザクションのログ追記と並行しうるので、現在のログブロックの読み書きの重なりは実際に起こる。
- `Transaction.size` / `append` は `BufferMgr` を通さず `fm.length` / `fm.append` を直接呼ぶ。排他はブロック番号 -1 のダミーブロック(EOFマーカー)への slock / xlock で行う(5.4.5節 p. 135, Fig. 5.29 pp. 146–147)。ブロック番号の型を符号なしにする場合、EOFマーカーは別の表現が要る。
- appendはログに記録されず、ロールバックしても取り消されない(5.3.1節 p. 111)。
- 存在しないブロックを `pin` するのは `BufferTest` / `BufferMgrTest` / `TxTest` といったテストプログラムだけ。`TableScan` は必ず `tx.append` してから使い、`tx.size` で末尾を判定する(Fig. 6.19, pp. 182–183)。

## PDFの読み方

- PDFページ番号と書籍ページ番号の差は一定でない(Chapter 1で14、Chapter 3–4で13、Chapter 5で12、Chapter 6で11)。引用するページ番号は各ページ末尾のフッターで確認する。
- この環境には poppler が無く Read ツールでPDFを開けない。`uv run --no-project --with pypdf` でテキスト抽出して読む(抽出結果はリポジトリ外の一時領域に置く)。

## 実装済みコンポーネント

なし

## 主要な設計判断とその理由

なし(詳細は `docs/decisions/` に記録する)

## 不変条件

なし

## 確認済みの障害シナリオ

なし

## 本書と実装の相違点

なし

## 残っている学習課題

なし
