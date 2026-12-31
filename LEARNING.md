# LEARNING

## 現在地

- Chapter 3(File manager)は実装・検証済み。
- Chapter 4(Memory Management)に着手。ログマネージャ(4.3節)を先に、バッファマネージャ(4.5節)を後に進める。現在はログマネージャの Step 2(設計の壁打ち)。

## 実装済み

- Chapter 3: `src/file/` — `BlockId`、`Page`、`FileMgr`

## 設計判断

- 全体方針: 本書の設計をまず実装する。離れるのはJavaからRustへの移し替えで選択を迫られる箇所だけ。
- [0001: File manager](docs/decisions/0001-file-manager.md)(本書との相違点もここ)

## 不変条件

- 読み書きは常にブロック境界から、ちょうど1ブロック分だけ行う。
- `write` / `append` が戻った時点で、データはストレージに同期済みである。
- `append` は同じブロック番号を2回返さない。
- まだ書かれていないブロックはゼロに見える。
- OSのファイルに触れるのは `FileMgr` だけである。

## 未検証

- 電源喪失に対する永続化の契約。`sync_data` を消してもテストは通る。電源喪失を模した偽ディスクが必要で、Chapter 5のクラッシュテストで作る。

## Chapter 4 以降に持ち越す知見

- 本書の `LogMgr.flush` は synchronized でなく、`LogIterator` はロックの外で読む(Fig. 4.6 p. 86, Fig. 4.7 p. 87)。ロールバックは稼働中にイテレータを使う(Fig. 5.16)。`LogMgr` のロックの範囲はChapter 4の設計で最初に決める。
- 存在しないブロックを `pin` するのは本書のテストプログラムだけ。`TableScan` は必ず `append` してから使う(Fig. 6.19)。
- `Transaction.size` / `append` は `FileMgr` を直接呼び、ブロック番号 -1 のダミーブロックをロックして排他する(Fig. 5.29)。

## 実装していない改良案

- 新規ファイル作成時の親ディレクトリfsync
- sync失敗後に `FileMgr` を使用不能にする
- ディスク由来の不正な長さ・オフセットをエラーにする(現状はpanic)
- pread/pwriteによるロックの縮小

## PDFの読み方

- この環境ではReadツールでPDFを開けない。`uv run --no-project --with pypdf` でテキスト抽出して読む。
- PDFのページ番号と書籍のページ番号の差は章ごとに違う。引用は各ページ末尾のフッターの番号で行う。
