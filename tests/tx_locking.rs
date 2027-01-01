use std::io::{self, ErrorKind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::{BlockId, FileMgr, Page};
use rust_simple_db::log::LogMgr;
use rust_simple_db::tx::{LockTable, Transaction};
use tempfile::TempDir;

const BLOCK_SIZE: usize = 400;
const LOG_FILE: &str = "simpledb.log";
const POOL_SIZE: usize = 8;
const OFFSET: usize = 80;
const OLD: i32 = 1;
const NEW: i32 = 2;
const SHORT_WAIT: Duration = Duration::from_millis(50);
const LONG_WAIT: Duration = Duration::from_secs(10);
/// 待っているスレッドが、確実に待ち始めるまでの時間。
const SETTLE: Duration = Duration::from_millis(100);

struct TestDb {
    _dir: TempDir,
    fm: Arc<FileMgr>,
    lm: Arc<LogMgr>,
    bm: Arc<BufferMgr>,
    locks: Arc<LockTable>,
}

impl TestDb {
    /// 2つのブロックに `OLD` がコミットされた状態のデータベース。
    fn with_old_values(max_lock_wait: Duration) -> Self {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("db");
        let fm = Arc::new(FileMgr::new(&path, BLOCK_SIZE).unwrap());
        let lm = Arc::new(LogMgr::new(Arc::clone(&fm), LOG_FILE).unwrap());
        let bm = Arc::new(BufferMgr::new(Arc::clone(&fm), Arc::clone(&lm), POOL_SIZE));
        let db = Self {
            _dir: dir,
            fm,
            lm,
            bm,
            locks: Arc::new(LockTable::with_max_wait(max_lock_wait)),
        };
        let mut tx = db.begin();
        for blk in [blk_a(), blk_b()] {
            tx.pin(&blk).unwrap();
            tx.set_int(&blk, OFFSET, OLD, true).unwrap();
        }
        tx.commit().unwrap();
        db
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

    /// `blk_a` と `blk_b` を固定済みのトランザクション。
    fn begin_pinned(&self) -> Transaction {
        let mut tx = self.begin();
        tx.pin(&blk_a()).unwrap();
        tx.pin(&blk_b()).unwrap();
        tx
    }

    fn values_on_disk(&self) -> (i32, i32) {
        let mut p = Page::new(BLOCK_SIZE);
        self.fm.read(&blk_a(), &mut p).unwrap();
        let a = p.get_int(OFFSET);
        self.fm.read(&blk_b(), &mut p).unwrap();
        (a, p.get_int(OFFSET))
    }

    fn log_record_count(&self) -> usize {
        self.lm.iterator().unwrap().count()
    }
}

fn blk_a() -> BlockId {
    BlockId::new("testfile", 1)
}

fn blk_b() -> BlockId {
    BlockId::new("testfile", 2)
}

fn timed_out<T>(result: io::Result<T>) -> bool {
    matches!(result, Err(e) if e.kind() == ErrorKind::TimedOut)
}

#[test]
fn two_transactions_can_read_the_same_block() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx1 = db.begin_pinned();
    let mut tx2 = db.begin_pinned();

    assert_eq!(tx1.get_int(&blk_a(), OFFSET).unwrap(), OLD);
    assert_eq!(tx2.get_int(&blk_a(), OFFSET).unwrap(), OLD);
}

#[test]
fn an_uncommitted_change_cannot_be_read_by_another_transaction() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx1 = db.begin_pinned();
    let mut tx2 = db.begin_pinned();
    tx1.set_int(&blk_a(), OFFSET, NEW, true).unwrap();

    assert!(timed_out(tx2.get_int(&blk_a(), OFFSET)));
}

#[test]
fn a_block_read_by_another_transaction_cannot_be_changed() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx1 = db.begin_pinned();
    let mut tx2 = db.begin_pinned();
    tx1.get_int(&blk_a(), OFFSET).unwrap();

    assert!(timed_out(tx2.set_int(&blk_a(), OFFSET, NEW, true)));
}

#[test]
fn a_change_that_could_not_get_its_lock_changes_nothing_and_logs_nothing() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx1 = db.begin_pinned();
    let mut tx2 = db.begin_pinned();
    tx1.get_int(&blk_a(), OFFSET).unwrap();
    let records_before = db.log_record_count();

    assert!(timed_out(tx2.set_int(&blk_a(), OFFSET, NEW, true)));

    assert_eq!(tx1.get_int(&blk_a(), OFFSET).unwrap(), OLD);
    assert_eq!(db.log_record_count(), records_before);
}

#[test]
fn a_transaction_can_change_a_block_it_has_read() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx = db.begin_pinned();
    tx.get_int(&blk_a(), OFFSET).unwrap();

    tx.set_int(&blk_a(), OFFSET, NEW, true).unwrap();

    assert_eq!(tx.get_int(&blk_a(), OFFSET).unwrap(), NEW);
}

#[test]
fn a_block_read_by_two_transactions_can_be_changed_by_neither() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx1 = db.begin_pinned();
    let mut tx2 = db.begin_pinned();
    tx1.get_int(&blk_a(), OFFSET).unwrap();
    tx2.get_int(&blk_a(), OFFSET).unwrap();

    assert!(timed_out(tx1.set_int(&blk_a(), OFFSET, NEW, true)));
    assert!(timed_out(tx2.set_int(&blk_a(), OFFSET, NEW, true)));
}

#[test]
fn commit_releases_the_locks() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx1 = db.begin_pinned();
    let mut tx2 = db.begin_pinned();
    tx1.set_int(&blk_a(), OFFSET, NEW, true).unwrap();
    tx1.get_int(&blk_b(), OFFSET).unwrap();

    tx1.commit().unwrap();

    tx2.set_int(&blk_a(), OFFSET, NEW, true).unwrap();
    tx2.set_int(&blk_b(), OFFSET, NEW, true).unwrap();
}

#[test]
fn rollback_releases_the_locks() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx1 = db.begin_pinned();
    let mut tx2 = db.begin_pinned();
    tx1.set_int(&blk_a(), OFFSET, NEW, true).unwrap();
    tx1.get_int(&blk_b(), OFFSET).unwrap();

    tx1.rollback().unwrap();

    tx2.set_int(&blk_a(), OFFSET, NEW, true).unwrap();
    tx2.set_int(&blk_b(), OFFSET, NEW, true).unwrap();
}

#[test]
fn recovery_releases_the_locks() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut unfinished = db.begin_pinned();
    unfinished.set_int(&blk_a(), OFFSET, NEW, true).unwrap();
    // 起動し直した後と同じく、ロックの表だけを空にする。
    let db = TestDb {
        locks: Arc::new(LockTable::with_max_wait(SHORT_WAIT)),
        ..db
    };

    db.begin().recover().unwrap();

    let mut tx = db.begin_pinned();
    assert_eq!(tx.get_int(&blk_a(), OFFSET).unwrap(), OLD);
}

/// 待っていた読み手が見る値を返す。`finish` は、書き手のトランザクションを終わらせる。
fn value_seen_by_a_reader_waiting_for(finish: impl FnOnce(Transaction) -> io::Result<()>) -> i32 {
    let db = TestDb::with_old_values(LONG_WAIT);
    let mut writer = db.begin_pinned();
    let mut reader = db.begin_pinned();
    writer.set_int(&blk_a(), OFFSET, NEW, true).unwrap();
    let read = AtomicBool::new(false);

    thread::scope(|s| {
        let waiting = s.spawn(|| {
            let value = reader.get_int(&blk_a(), OFFSET);
            read.store(true, Ordering::SeqCst);
            value
        });
        thread::sleep(SETTLE);
        assert!(!read.load(Ordering::SeqCst), "the reader did not wait");
        finish(writer).unwrap();
        waiting.join().unwrap().unwrap()
    })
}

#[test]
fn a_reader_that_waited_for_a_commit_sees_the_committed_value() {
    assert_eq!(value_seen_by_a_reader_waiting_for(Transaction::commit), NEW);
}

#[test]
fn a_reader_that_waited_for_a_rollback_sees_the_old_value() {
    assert_eq!(
        value_seen_by_a_reader_waiting_for(Transaction::rollback),
        OLD
    );
}

#[test]
fn a_deadlock_ends_when_one_transaction_times_out_and_rolls_back() {
    const WAIT: Duration = Duration::from_millis(500);
    const TX1_VALUE: i32 = 10;
    const TX2_VALUE: i32 = 20;
    let db = TestDb::with_old_values(WAIT);
    let mut tx1 = db.begin_pinned();
    let mut tx2 = db.begin_pinned();
    tx1.set_int(&blk_a(), OFFSET, TX1_VALUE, true).unwrap();
    tx2.set_int(&blk_b(), OFFSET, TX2_VALUE, true).unwrap();

    thread::scope(|s| {
        // tx1 が先に待ち始めるので、先に時間切れになる。
        let first = s.spawn(move || {
            let blocked = tx1.set_int(&blk_b(), OFFSET, TX1_VALUE, true);
            tx1.rollback().unwrap();
            blocked
        });
        thread::sleep(SETTLE);
        tx2.set_int(&blk_a(), OFFSET, TX2_VALUE, true).unwrap();
        tx2.commit().unwrap();

        assert!(timed_out(first.join().unwrap()));
    });

    assert_eq!(db.values_on_disk(), (TX2_VALUE, TX2_VALUE));
}

/// コミットが失敗した時点では、変更がコミットされたかどうかは決まっていない。
/// そこでロックを手放していると、ほかのトランザクションが未コミットの値を読める。
#[test]
fn a_commit_that_failed_at_any_point_has_not_released_its_locks() {
    const MAX_WRITES: usize = 50;
    for writes_before_failure in 0..MAX_WRITES {
        let db = TestDb::with_old_values(SHORT_WAIT);
        let mut writer = db.begin_pinned();
        let mut reader = db.begin_pinned();
        writer.set_int(&blk_a(), OFFSET, NEW, true).unwrap();
        db.fm.fail_after_writes(writes_before_failure);

        if writer.commit().is_ok() {
            assert!(writes_before_failure > 0, "the commit wrote nothing");
            return;
        }

        assert!(
            timed_out(reader.get_int(&blk_a(), OFFSET)),
            "a commit that failed after {writes_before_failure} writes released its locks"
        );
    }
    panic!("the commit still failed after {MAX_WRITES} writes");
}

#[test]
fn an_uncommitted_string_cannot_be_read_by_another_transaction() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx1 = db.begin_pinned();
    let mut tx2 = db.begin_pinned();
    tx1.set_string(&blk_a(), 200, "uncommitted", true).unwrap();

    assert!(timed_out(tx2.get_string(&blk_a(), 200)));
}

#[test]
fn a_block_whose_string_was_read_by_another_transaction_cannot_be_changed() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx1 = db.begin_pinned();
    let mut tx2 = db.begin_pinned();
    tx1.get_string(&blk_a(), 200).unwrap();
    let records_before = db.log_record_count();

    assert!(timed_out(tx2.set_string(&blk_a(), 200, "blocked", true)));

    assert_eq!(tx1.get_string(&blk_a(), 200).unwrap(), "");
    assert_eq!(db.log_record_count(), records_before);
}

const FILE: &str = "testfile";

#[test]
fn size_is_the_number_of_blocks_and_append_adds_one() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx = db.begin();
    let size = tx.size(FILE).unwrap();

    let appended = tx.append(FILE).unwrap();

    assert_eq!(appended, BlockId::new(FILE, size));
    assert_eq!(tx.size(FILE).unwrap(), size + 1);
}

#[test]
fn two_transactions_can_read_the_size_of_the_same_file() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx1 = db.begin();
    let mut tx2 = db.begin();

    assert_eq!(tx1.size(FILE).unwrap(), tx2.size(FILE).unwrap());
}

/// サイズを読んだトランザクションが終わるまで、ファイルは伸びない。
/// 伸びると、同じトランザクションがもう一度走査したときに、前には無かったレコードが現れる。
#[test]
fn a_file_whose_size_was_read_by_another_transaction_cannot_grow() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx1 = db.begin();
    let mut tx2 = db.begin();
    let size = tx1.size(FILE).unwrap();

    assert!(timed_out(tx2.append(FILE)));

    assert_eq!(tx1.size(FILE).unwrap(), size);
}

#[test]
fn the_size_of_a_file_being_appended_to_cannot_be_read_by_another_transaction() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx1 = db.begin();
    let mut tx2 = db.begin();
    tx1.append(FILE).unwrap();

    assert!(timed_out(tx2.size(FILE)));
    assert!(timed_out(tx2.append(FILE)));
}

#[test]
fn the_end_of_one_file_is_locked_separately_from_other_files_and_from_blocks() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx1 = db.begin_pinned();
    let mut tx2 = db.begin_pinned();
    tx1.append(FILE).unwrap();

    tx2.append("otherfile").unwrap();
    tx2.set_int(&blk_a(), OFFSET, NEW, true).unwrap();
}

#[test]
fn commit_lets_other_transactions_append_again() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx1 = db.begin();
    let mut tx2 = db.begin();
    let first = tx1.append(FILE).unwrap();

    tx1.commit().unwrap();

    let second = tx2.append(FILE).unwrap();
    assert_eq!(second.number(), first.number() + 1);
}

#[test]
fn a_transaction_reports_the_block_size_and_the_free_buffers() {
    let db = TestDb::with_old_values(SHORT_WAIT);
    let mut tx = db.begin();
    assert_eq!(tx.block_size(), BLOCK_SIZE);
    assert_eq!(tx.available_buffs(), POOL_SIZE);

    tx.pin(&blk_a()).unwrap();

    assert_eq!(tx.available_buffs(), POOL_SIZE - 1);
}
