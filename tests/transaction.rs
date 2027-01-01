use std::path::PathBuf;
use std::sync::Arc;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::{BlockId, FileMgr, Page};
use rust_simple_db::log::LogMgr;
use rust_simple_db::tx::{LockTable, LogRecord, Transaction};
use tempfile::TempDir;

const BLOCK_SIZE: usize = 400;
const LOG_FILE: &str = "simpledb.log";
const POOL_SIZE: usize = 8;

struct TestDb {
    _dir: TempDir,
    path: PathBuf,
    fm: Arc<FileMgr>,
    lm: Arc<LogMgr>,
    bm: Arc<BufferMgr>,
    locks: Arc<LockTable>,
}

impl TestDb {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("db");
        let fm = Arc::new(FileMgr::new(&path, BLOCK_SIZE).unwrap());
        let lm = Arc::new(LogMgr::new(Arc::clone(&fm), LOG_FILE).unwrap());
        let bm = Arc::new(BufferMgr::new(Arc::clone(&fm), Arc::clone(&lm), POOL_SIZE));
        Self {
            _dir: dir,
            path,
            fm,
            lm,
            bm,
            locks: Arc::new(LockTable::new()),
        }
    }

    /// プロセスの異常終了と再起動を模す。メモリ上のログとバッファは失われ、ディスクだけが残る。
    fn crash_and_restart(&mut self) {
        self.fm = Arc::new(FileMgr::new(&self.path, BLOCK_SIZE).unwrap());
        self.lm = Arc::new(LogMgr::new(Arc::clone(&self.fm), LOG_FILE).unwrap());
        self.bm = Arc::new(BufferMgr::new(
            Arc::clone(&self.fm),
            Arc::clone(&self.lm),
            POOL_SIZE,
        ));
        self.locks = Arc::new(LockTable::new());
    }

    fn recover(&self) {
        self.begin().recover().unwrap();
    }

    /// プールを別のブロックで埋めて、固定されていないバッファをすべてディスクへ書き出させる。
    fn evict_unpinned_buffers(&self) {
        let mut tx = self.begin();
        for n in 10..10 + POOL_SIZE as i32 {
            tx.pin(&BlockId::new("testfile", n)).unwrap();
        }
        tx.commit().unwrap();
    }

    fn begin(&self) -> Transaction {
        Transaction::new(
            Arc::clone(&self.fm),
            Arc::clone(&self.lm),
            Arc::clone(&self.bm),
            Arc::clone(&self.locks),
        )
        .unwrap()
    }

    fn int_on_disk(&self, blk: &BlockId, offset: usize) -> i32 {
        let mut p = Page::new(BLOCK_SIZE);
        self.fm.read(blk, &mut p).unwrap();
        p.get_int(offset)
    }

    fn string_on_disk(&self, blk: &BlockId, offset: usize) -> String {
        let mut p = Page::new(BLOCK_SIZE);
        self.fm.read(blk, &mut p).unwrap();
        p.get_string(offset)
    }

    /// ディスク上のログを、古い順に読む。
    fn log_on_disk(&self) -> Vec<LogRecord> {
        let fm = Arc::new(FileMgr::new(&self.path, BLOCK_SIZE).unwrap());
        let lm = LogMgr::new(fm, LOG_FILE).unwrap();
        let mut recs: Vec<LogRecord> = lm
            .iterator()
            .unwrap()
            .map(|bytes| LogRecord::from_bytes(&bytes.unwrap()).unwrap())
            .collect();
        recs.reverse();
        recs
    }
}

fn blk() -> BlockId {
    BlockId::new("testfile", 1)
}

/// 同時に動く2つのトランザクションは、同じブロックを変更できない。
fn other_blk() -> BlockId {
    BlockId::new("testfile", 2)
}

#[test]
fn a_committed_value_is_seen_by_a_later_transaction() {
    let db = TestDb::new();
    let mut tx1 = db.begin();
    tx1.pin(&blk()).unwrap();
    tx1.set_int(&blk(), 80, 123, true).unwrap();
    tx1.commit().unwrap();

    let mut tx2 = db.begin();
    tx2.pin(&blk()).unwrap();

    assert_eq!(tx2.get_int(&blk(), 80).unwrap(), 123);
}

#[test]
fn a_committed_value_is_on_disk() {
    let db = TestDb::new();
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_int(&blk(), 80, 123, true).unwrap();

    tx.commit().unwrap();

    assert_eq!(db.int_on_disk(&blk(), 80), 123);
}

#[test]
fn commit_puts_the_start_update_and_commit_records_on_disk_in_order() {
    let db = TestDb::new();
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_int(&blk(), 80, 123, true).unwrap();

    tx.commit().unwrap();

    let log = db.log_on_disk();
    let [
        LogRecord::Start { txnum: started },
        LogRecord::SetInt {
            txnum: updated,
            blk: logged_blk,
            offset: 80,
            old_val: 0,
        },
        LogRecord::Commit { txnum: committed },
    ] = &log[..]
    else {
        panic!("unexpected log: {log:?}");
    };
    assert_eq!(logged_blk, &blk());
    assert!(started == updated && updated == committed);
}

fn commit_value(db: &TestDb, offset: usize, val: i32) {
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_int(&blk(), offset, val, true).unwrap();
    tx.commit().unwrap();
}

fn committed_value(db: &TestDb, offset: usize) -> i32 {
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    let val = tx.get_int(&blk(), offset).unwrap();
    tx.commit().unwrap();
    val
}

#[test]
fn rollback_restores_the_value_from_before_the_transaction() {
    let db = TestDb::new();
    commit_value(&db, 80, 1);
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_int(&blk(), 80, 2, true).unwrap();
    tx.set_int(&blk(), 80, 3, true).unwrap();

    tx.rollback().unwrap();

    assert_eq!(committed_value(&db, 80), 1);
}

#[test]
fn rollback_leaves_the_changes_of_other_transactions() {
    let db = TestDb::new();
    let mut tx1 = db.begin();
    let mut tx2 = db.begin();
    tx1.pin(&blk()).unwrap();
    tx2.pin(&other_blk()).unwrap();
    tx1.set_int(&blk(), 80, 111, true).unwrap();
    tx2.set_int(&other_blk(), 80, 222, true).unwrap();

    tx1.rollback().unwrap();
    tx2.commit().unwrap();

    assert_eq!(db.int_on_disk(&blk(), 80), 0);
    assert_eq!(db.int_on_disk(&other_blk(), 80), 222);
}

#[test]
fn rollback_puts_the_restored_value_and_a_rollback_record_on_disk() {
    let db = TestDb::new();
    commit_value(&db, 80, 1);
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_int(&blk(), 80, 2, true).unwrap();

    tx.rollback().unwrap();

    assert_eq!(db.int_on_disk(&blk(), 80), 1);
    assert!(matches!(
        db.log_on_disk().last(),
        Some(LogRecord::Rollback { .. })
    ));
}

#[test]
fn a_change_made_without_logging_writes_no_update_record() {
    let db = TestDb::new();
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_int(&blk(), 80, 123, false).unwrap();

    tx.commit().unwrap();

    let log = db.log_on_disk();
    assert!(
        matches!(
            &log[..],
            [LogRecord::Start { .. }, LogRecord::Commit { .. }]
        ),
        "unexpected log: {log:?}"
    );
}

#[test]
fn commit_releases_every_buffer_the_transaction_pinned() {
    let db = TestDb::new();
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.pin(&blk()).unwrap();
    tx.pin(&BlockId::new("testfile", 2)).unwrap();

    tx.commit().unwrap();

    assert_eq!(db.bm.available(), POOL_SIZE);
}

#[test]
fn rollback_releases_every_buffer_the_transaction_pinned() {
    let db = TestDb::new();
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_int(&blk(), 80, 2, true).unwrap();

    tx.rollback().unwrap();

    assert_eq!(db.bm.available(), POOL_SIZE);
}

#[test]
fn rollback_undoes_changes_made_before_another_transaction_started() {
    let db = TestDb::new();
    let mut tx1 = db.begin();
    tx1.pin(&blk()).unwrap();
    tx1.set_int(&blk(), 80, 111, true).unwrap();
    let tx2 = db.begin();

    tx1.rollback().unwrap();
    tx2.commit().unwrap();

    assert_eq!(committed_value(&db, 80), 0);
}

#[test]
fn rollback_writes_no_update_record_for_what_it_undoes() {
    let db = TestDb::new();
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_int(&blk(), 80, 2, true).unwrap();
    tx.set_string(&blk(), 200, "changed", true).unwrap();

    tx.rollback().unwrap();

    let log = db.log_on_disk();
    assert!(
        matches!(
            &log[..],
            [
                LogRecord::Start { .. },
                LogRecord::SetInt { .. },
                LogRecord::SetString { .. },
                LogRecord::Rollback { .. }
            ]
        ),
        "unexpected log: {log:?}"
    );
}

/// 未コミットの変更は、バッファが足りなくなればコミットを待たずにディスクへ書かれる。
#[test]
fn rollback_restores_a_value_that_had_already_reached_disk() {
    let db = TestDb::new();
    commit_value(&db, 80, 1);
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_int(&blk(), 80, 2, true).unwrap();
    tx.unpin(&blk());
    let mut other = db.begin();
    for n in 10..10 + POOL_SIZE as i32 {
        other.pin(&BlockId::new("testfile", n)).unwrap();
    }
    other.commit().unwrap();
    assert_eq!(db.int_on_disk(&blk(), 80), 2);

    tx.rollback().unwrap();

    assert_eq!(db.int_on_disk(&blk(), 80), 1);
}

/// 未コミットの変更をディスクに届かせたまま、終わらせずに放置する。
fn leave_unfinished_change_on_disk(db: &TestDb, offset: usize, val: i32) {
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_int(&blk(), offset, val, true).unwrap();
    tx.unpin(&blk());
    db.evict_unpinned_buffers();
    assert_eq!(db.int_on_disk(&blk(), offset), val);
}

#[test]
fn recovery_undoes_the_changes_of_a_transaction_that_never_finished() {
    let mut db = TestDb::new();
    commit_value(&db, 80, 1);
    leave_unfinished_change_on_disk(&db, 80, 2);
    db.crash_and_restart();

    db.recover();

    assert_eq!(db.int_on_disk(&blk(), 80), 1);
}

#[test]
fn recovery_keeps_the_changes_of_a_committed_transaction() {
    let mut db = TestDb::new();
    commit_value(&db, 80, 1);
    commit_value(&db, 80, 2);
    db.crash_and_restart();

    db.recover();

    assert_eq!(db.int_on_disk(&blk(), 80), 2);
}

/// ロールバック済みの更新をもう一度戻すと、その後にコミットされた値を壊す。
#[test]
fn recovery_does_not_undo_a_rolled_back_transaction_again() {
    let mut db = TestDb::new();
    commit_value(&db, 80, 1);
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_int(&blk(), 80, 2, true).unwrap();
    tx.rollback().unwrap();
    commit_value(&db, 80, 3);
    db.crash_and_restart();

    db.recover();

    assert_eq!(db.int_on_disk(&blk(), 80), 3);
}

#[test]
fn recovery_undoes_an_unfinished_transaction_that_started_before_a_committed_one() {
    let mut db = TestDb::new();
    leave_unfinished_change_on_disk(&db, 80, 2);
    let mut tx = db.begin();
    tx.pin(&other_blk()).unwrap();
    tx.set_int(&other_blk(), 80, 5, true).unwrap();
    tx.commit().unwrap();
    db.crash_and_restart();

    db.recover();

    assert_eq!(db.int_on_disk(&blk(), 80), 0);
    assert_eq!(db.int_on_disk(&other_blk(), 80), 5);
}

/// 前回のリカバリより古いレコードを読むと、そこで戻した更新をもう一度戻してしまう。
/// ログに書かない変更を挟んで、戻し直しが起きれば値が変わるようにしている。
#[test]
fn recovery_does_not_read_past_the_checkpoint_of_the_previous_recovery() {
    let mut db = TestDb::new();
    commit_value(&db, 80, 1);
    leave_unfinished_change_on_disk(&db, 80, 2);
    db.crash_and_restart();
    db.recover();
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_int(&blk(), 80, 9, false).unwrap();
    tx.commit().unwrap();
    db.crash_and_restart();

    db.recover();

    assert_eq!(db.int_on_disk(&blk(), 80), 9);
}

#[test]
fn recovery_releases_every_buffer_it_used() {
    let mut db = TestDb::new();
    leave_unfinished_change_on_disk(&db, 80, 2);
    db.crash_and_restart();

    db.recover();

    assert_eq!(db.bm.available(), POOL_SIZE);
}

#[test]
fn recovery_ends_the_log_on_disk_with_a_checkpoint_record() {
    let mut db = TestDb::new();
    leave_unfinished_change_on_disk(&db, 80, 2);
    db.crash_and_restart();

    db.recover();

    assert_eq!(db.log_on_disk().last(), Some(&LogRecord::Checkpoint));
}

fn commit_string(db: &TestDb, offset: usize, val: &str) {
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_string(&blk(), offset, val, true).unwrap();
    tx.commit().unwrap();
}

#[test]
fn a_committed_string_is_seen_by_a_later_transaction() {
    let db = TestDb::new();
    commit_string(&db, 200, "committed");

    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();

    assert_eq!(tx.get_string(&blk(), 200).unwrap(), "committed");
}

#[test]
fn a_string_change_logs_the_old_string() {
    let db = TestDb::new();
    commit_string(&db, 200, "old");
    commit_string(&db, 200, "new");

    let log = db.log_on_disk();
    let Some(LogRecord::SetString {
        blk: logged_blk,
        offset,
        old_val,
        ..
    }) = log.iter().rev().nth(1)
    else {
        panic!("unexpected log: {log:?}");
    };
    assert_eq!(
        (logged_blk, *offset, old_val.as_str()),
        (&blk(), 200, "old")
    );
}

#[test]
fn a_string_changed_without_logging_writes_no_update_record() {
    let db = TestDb::new();
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_string(&blk(), 200, "unlogged", false).unwrap();

    tx.commit().unwrap();

    let log = db.log_on_disk();
    assert!(
        matches!(
            &log[..],
            [LogRecord::Start { .. }, LogRecord::Commit { .. }]
        ),
        "unexpected log: {log:?}"
    );
    assert_eq!(db.string_on_disk(&blk(), 200), "unlogged");
}

/// 元の文字列より短い文字列と長い文字列の両方で上書きしてから戻す。
#[test]
fn rollback_restores_the_string_from_before_the_transaction() {
    let db = TestDb::new();
    commit_string(&db, 200, "original");
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_string(&blk(), 200, "x", true).unwrap();
    tx.set_string(&blk(), 200, "much longer than the original", true)
        .unwrap();

    tx.rollback().unwrap();

    assert_eq!(db.string_on_disk(&blk(), 200), "original");
}

#[test]
fn rollback_restores_both_ints_and_strings() {
    let db = TestDb::new();
    commit_value(&db, 80, 1);
    commit_string(&db, 200, "original");
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_int(&blk(), 80, 2, true).unwrap();
    tx.set_string(&blk(), 200, "changed", true).unwrap();

    tx.rollback().unwrap();

    assert_eq!(db.int_on_disk(&blk(), 80), 1);
    assert_eq!(db.string_on_disk(&blk(), 200), "original");
}

#[test]
fn recovery_undoes_the_string_changes_of_a_transaction_that_never_finished() {
    let mut db = TestDb::new();
    commit_string(&db, 200, "original");
    let mut tx = db.begin();
    tx.pin(&blk()).unwrap();
    tx.set_string(&blk(), 200, "x", true).unwrap();
    tx.set_string(&blk(), 200, "never committed", true).unwrap();
    tx.unpin(&blk());
    db.evict_unpinned_buffers();
    assert_eq!(db.string_on_disk(&blk(), 200), "never committed");
    db.crash_and_restart();

    db.recover();

    assert_eq!(db.string_on_disk(&blk(), 200), "original");
}

#[test]
fn recovery_leaves_the_string_changes_of_a_committed_transaction() {
    let mut db = TestDb::new();
    commit_string(&db, 200, "original");
    commit_string(&db, 200, "committed");
    db.crash_and_restart();

    db.recover();

    assert_eq!(db.string_on_disk(&blk(), 200), "committed");
}
