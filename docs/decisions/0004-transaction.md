# 0004: Transactionは本書の設計に従い、レコードをenumにし、ロックの表を引数で渡す

- 対象: Chapter 5 — 5.3 Recovery Management(pp. 110–123)、5.4 Concurrency Management(pp. 123–145)、5.5 Implementing SimpleDB Transactions(pp. 145–147)
- 状態: 採用

取り消しだけのリカバリ、コミット時の書き出し、起動時だけのチェックポイント、ブロック単位のロック、時間切れによるデッドロックの解消、終端を表すブロック -1 は本書どおり。

## 本書から離れた箇所

| 項目 | 本書 | 実装 | 理由 |
|---|---|---|---|
| ログレコード | インターフェース `LogRecord` と6つのクラス。各クラスが `undo(tx)` を持つ | `enum LogRecord`。取り消しは `Transaction::undo` の `match` | 種類が閉じているので、enumなら漏れをコンパイラが見つける |
| `RecoveryMgr` と `BufferList` | 別クラス | `Transaction` の中に持つ | `RecoveryMgr` は `Transaction` を呼び返す。Rustでは互いに参照する2つの構造体になる |
| トランザクションの終了 | `commit()` の後も同じオブジェクトを使える | `commit(self)` / `rollback(self)` / `recover(self)` が所有権を取る | 終わったトランザクションを使う誤りをコンパイルエラーにする |
| `recover` | ロックとピンを残す。呼んだ側が続けて `commit()` する | `recover` がロックとピンを手放す | 上の行の結果、後から `commit` を呼べない |
| ロックの表 | `ConcurrencyMgr` の `static` フィールド | `Transaction::new` に `Arc<LockTable>` を渡す | テストは1プロセスで並列に走り、同じブロック名を使う |
| ロックの状態 | 整数(-1 が排他) | `enum Lock { Shared(u32), Exclusive }` | 番兵の値を型で表す |
| `unlock` の通知 | 共有ロックが0になったときだけ | 毎回 | 本書のままだと、共有ロックが2から1に減っても昇格待ちが起きず、時間切れまで待つ |
| 時間切れ | `LockAbortException` | `io::ErrorKind::TimedOut` | 0003と同じ |

## 新しく頼っている前提

- 時間切れを受け取った側が `rollback` を呼ぶ。`Transaction` を捨てるだけでは、ロックもピンも残る。
- `recover` は、ほかのトランザクションが始まる前に呼ぶ。
- 障害注入のために `FileMgr::fail_after_writes` を足した。テスト専用である。

## 採らなかった案

- `Drop` でロールバックする: 捨て忘れは防げるが、`drop` はエラーを返せず、コミットが途中で失敗したトランザクションの扱いも決められない。
