//! 「ディスク上にある」は、バッファマネージャを通さずにファイルを直接読んで確かめる。
//! ログをデータより先に書く順序は、2つの書き込みの間で止める手段が無いので検証できない。

use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Arc, Barrier, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rust_simple_db::buffer::{Buffer, BufferMgr};
use rust_simple_db::file::{BlockId, FileMgr, Page};
use rust_simple_db::log::LogMgr;
use tempfile::TempDir;

const BLOCK_SIZE: usize = 400;
const LOG_FILE: &str = "simpledb.log";
const DATA_FILE: &str = "testfile";
const POOL_SIZE: usize = 3;
const SHORT_WAIT: Duration = Duration::from_millis(50);
const LONG_WAIT: Duration = Duration::from_secs(10);
/// 起こされて進んだのか、時間切れまで寝ていたのかを見分ける境目。
const PROMPT: Duration = Duration::from_secs(5);

struct TestDb {
    _dir: TempDir,
    path: PathBuf,
    fm: Arc<FileMgr>,
    lm: Arc<LogMgr>,
}

impl TestDb {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("db");
        let fm = Arc::new(FileMgr::new(&path, BLOCK_SIZE).unwrap());
        let lm = Arc::new(LogMgr::new(Arc::clone(&fm), LOG_FILE).unwrap());
        Self {
            _dir: dir,
            path,
            fm,
            lm,
        }
    }

    fn buffer_mgr(&self, max_wait: Duration) -> BufferMgr {
        BufferMgr::with_max_wait(
            Arc::clone(&self.fm),
            Arc::clone(&self.lm),
            POOL_SIZE,
            max_wait,
        )
    }

    fn write_to_disk(&self, blknum: i32, value: i32) {
        let mut p = Page::new(BLOCK_SIZE);
        p.set_int(0, value);
        self.fm.write(&blk(blknum), &p).unwrap();
    }

    fn value_on_disk(&self, blknum: i32) -> i32 {
        let mut p = Page::new(BLOCK_SIZE);
        self.fm.read(&blk(blknum), &mut p).unwrap();
        p.get_int(0)
    }

    fn log_records_on_disk(&self) -> Vec<Vec<u8>> {
        let fm = Arc::new(FileMgr::new(&self.path, BLOCK_SIZE).unwrap());
        let lm = LogMgr::new(fm, LOG_FILE).unwrap();
        lm.iterator().unwrap().map(|rec| rec.unwrap()).collect()
    }
}

fn blk(blknum: i32) -> BlockId {
    BlockId::new(DATA_FILE, blknum)
}

fn value_in(buf: &Arc<Mutex<Buffer>>) -> i32 {
    buf.lock().unwrap().contents().get_int(0)
}

/// 変更したことをバッファマネージャに伝えずに、ページだけを書き換える。
fn set_value_without_telling(buf: &Arc<Mutex<Buffer>>, value: i32) {
    buf.lock().unwrap().contents_mut().set_int(0, value);
}

fn modify(buf: &Arc<Mutex<Buffer>>, value: i32, txnum: i32, lsn: i32) {
    let mut guard = buf.lock().unwrap();
    guard.contents_mut().set_int(0, value);
    guard.set_modified(txnum, lsn);
}

/// プールを1周させて、固定されていないバッファをすべて別のブロックに使い回させる。
fn force_replacement_of_unpinned_buffers(bm: &BufferMgr) {
    let others: Vec<_> = (100..100 + bm.available() as i32)
        .map(|n| bm.pin(&blk(n)).unwrap())
        .collect();
    for buf in &others {
        bm.unpin(buf);
    }
}

#[test]
fn a_pinned_buffer_holds_the_contents_of_its_block() {
    let db = TestDb::new();
    db.write_to_disk(1, 111);
    let bm = db.buffer_mgr(SHORT_WAIT);

    let buf = bm.pin(&blk(1)).unwrap();

    assert_eq!(value_in(&buf), 111);
    assert_eq!(buf.lock().unwrap().block(), Some(&blk(1)));
}

#[test]
fn every_buffer_is_available_at_first() {
    let db = TestDb::new();
    let bm = db.buffer_mgr(SHORT_WAIT);

    assert_eq!(bm.available(), POOL_SIZE);
}

#[test]
fn pinning_a_block_uses_up_one_buffer() {
    let db = TestDb::new();
    let bm = db.buffer_mgr(SHORT_WAIT);

    bm.pin(&blk(1)).unwrap();

    assert_eq!(bm.available(), POOL_SIZE - 1);
}

#[test]
fn pinning_the_same_block_again_returns_the_same_buffer() {
    let db = TestDb::new();
    let bm = db.buffer_mgr(SHORT_WAIT);
    let first = bm.pin(&blk(1)).unwrap();

    let second = bm.pin(&blk(1)).unwrap();

    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(bm.available(), POOL_SIZE - 1);
}

#[test]
fn a_buffer_becomes_available_when_its_last_pin_is_released() {
    let db = TestDb::new();
    let bm = db.buffer_mgr(SHORT_WAIT);
    let buf = bm.pin(&blk(1)).unwrap();
    bm.pin(&blk(1)).unwrap();

    bm.unpin(&buf);
    assert_eq!(bm.available(), POOL_SIZE - 1);

    bm.unpin(&buf);
    assert_eq!(bm.available(), POOL_SIZE);
}

#[test]
#[should_panic(expected = "not pinned")]
fn unpinning_a_buffer_that_is_not_pinned_panics() {
    let db = TestDb::new();
    let bm = db.buffer_mgr(SHORT_WAIT);
    let buf = bm.pin(&blk(1)).unwrap();
    bm.unpin(&buf);

    bm.unpin(&buf);
}

#[test]
fn a_pinned_buffer_is_never_given_to_another_block() {
    let db = TestDb::new();
    let bm = db.buffer_mgr(SHORT_WAIT);
    let kept: Vec<_> = (1..POOL_SIZE as i32)
        .map(|n| bm.pin(&blk(n)).unwrap())
        .collect();

    for n in 10..20 {
        let other = bm.pin(&blk(n)).unwrap();
        bm.unpin(&other);
    }

    for (n, buf) in (1..).zip(&kept) {
        assert_eq!(buf.lock().unwrap().block(), Some(&blk(n)));
    }
}

/// ディスクを裏で書き換えておき、その値が見えないことで、読み直していないことを確かめる。
#[test]
fn repinning_a_block_still_in_its_buffer_does_not_read_the_disk() {
    let db = TestDb::new();
    db.write_to_disk(1, 111);
    let bm = db.buffer_mgr(SHORT_WAIT);
    let buf = bm.pin(&blk(1)).unwrap();
    bm.unpin(&buf);
    db.write_to_disk(1, 999);

    let again = bm.pin(&blk(1)).unwrap();

    assert_eq!(value_in(&again), 111);
}

#[test]
fn a_modified_buffer_is_written_to_disk_before_it_is_given_to_another_block() {
    let db = TestDb::new();
    let bm = db.buffer_mgr(SHORT_WAIT);
    let buf = bm.pin(&blk(1)).unwrap();
    modify(&buf, 222, 1, 0);
    bm.unpin(&buf);

    force_replacement_of_unpinned_buffers(&bm);

    assert_eq!(db.value_on_disk(1), 222);
}

#[test]
fn unpinning_a_modified_buffer_does_not_write_it_to_disk() {
    let db = TestDb::new();
    db.write_to_disk(1, 111);
    let bm = db.buffer_mgr(SHORT_WAIT);
    let buf = bm.pin(&blk(1)).unwrap();
    modify(&buf, 222, 1, 0);

    bm.unpin(&buf);

    assert_eq!(db.value_on_disk(1), 111);
}

#[test]
fn a_change_the_buffer_manager_was_not_told_about_is_lost_on_replacement() {
    let db = TestDb::new();
    db.write_to_disk(1, 111);
    let bm = db.buffer_mgr(SHORT_WAIT);
    let buf = bm.pin(&blk(1)).unwrap();
    set_value_without_telling(&buf, 222);
    bm.unpin(&buf);

    force_replacement_of_unpinned_buffers(&bm);

    assert_eq!(db.value_on_disk(1), 111);
}

#[test]
fn flush_all_writes_the_buffers_modified_by_that_transaction() {
    let db = TestDb::new();
    let bm = db.buffer_mgr(SHORT_WAIT);
    let buf = bm.pin(&blk(1)).unwrap();
    modify(&buf, 222, 7, 0);

    bm.flush_all(7).unwrap();

    assert_eq!(db.value_on_disk(1), 222);
}

#[test]
fn flush_all_leaves_buffers_modified_by_other_transactions_unwritten() {
    let db = TestDb::new();
    db.write_to_disk(1, 111);
    let bm = db.buffer_mgr(SHORT_WAIT);
    let buf = bm.pin(&blk(1)).unwrap();
    modify(&buf, 222, 7, 0);

    bm.flush_all(8).unwrap();

    assert_eq!(db.value_on_disk(1), 111);
}

#[test]
fn a_flushed_buffer_is_not_written_again_until_it_is_modified_again() {
    let db = TestDb::new();
    let bm = db.buffer_mgr(SHORT_WAIT);
    let buf = bm.pin(&blk(1)).unwrap();
    modify(&buf, 222, 7, 0);
    bm.flush_all(7).unwrap();
    db.write_to_disk(1, 999);

    bm.flush_all(7).unwrap();

    assert_eq!(db.value_on_disk(1), 999);
}

#[test]
fn writing_a_modified_buffer_puts_its_log_record_on_disk() {
    let db = TestDb::new();
    let bm = db.buffer_mgr(SHORT_WAIT);
    let buf = bm.pin(&blk(1)).unwrap();
    let lsn = db.lm.append(b"change to block 1").unwrap();
    modify(&buf, 222, 7, lsn);

    bm.flush_all(7).unwrap();

    assert_eq!(db.log_records_on_disk(), [b"change to block 1".to_vec()]);
}

/// ログに書かない変更(負のLSN)が、先に記録したLSNを消さないこと。
#[test]
fn a_modification_without_a_log_record_keeps_the_earlier_lsn() {
    let db = TestDb::new();
    let bm = db.buffer_mgr(SHORT_WAIT);
    let buf = bm.pin(&blk(1)).unwrap();
    let lsn = db.lm.append(b"logged change").unwrap();
    modify(&buf, 222, 7, lsn);
    modify(&buf, 333, 7, -1);

    bm.flush_all(7).unwrap();

    assert_eq!(db.log_records_on_disk(), [b"logged change".to_vec()]);
}

#[test]
fn pin_fails_with_timed_out_when_every_buffer_stays_pinned() {
    let db = TestDb::new();
    let bm = db.buffer_mgr(SHORT_WAIT);
    for n in 0..POOL_SIZE as i32 {
        bm.pin(&blk(n)).unwrap();
    }

    let err = bm.pin(&blk(99)).err().unwrap();

    assert_eq!(err.kind(), ErrorKind::TimedOut);
}

#[test]
fn a_pin_that_timed_out_uses_up_no_buffer() {
    let db = TestDb::new();
    let bm = db.buffer_mgr(SHORT_WAIT);
    let bufs: Vec<_> = (0..POOL_SIZE as i32)
        .map(|n| bm.pin(&blk(n)).unwrap())
        .collect();
    assert!(bm.pin(&blk(99)).is_err());

    bm.unpin(&bufs[0]);

    assert_eq!(bm.available(), 1);
}

#[test]
fn a_block_already_in_a_buffer_can_be_pinned_when_no_buffer_is_available() {
    let db = TestDb::new();
    let bm = db.buffer_mgr(SHORT_WAIT);
    for n in 0..POOL_SIZE as i32 {
        bm.pin(&blk(n)).unwrap();
    }

    assert!(bm.pin(&blk(0)).is_ok());
}

#[test]
fn a_waiting_pin_succeeds_once_another_thread_unpins_a_buffer() {
    let db = TestDb::new();
    let bm = Arc::new(db.buffer_mgr(LONG_WAIT));
    let bufs: Vec<_> = (0..POOL_SIZE as i32)
        .map(|n| bm.pin(&blk(n)).unwrap())
        .collect();
    let waiter = {
        let bm = Arc::clone(&bm);
        thread::spawn(move || bm.pin(&blk(99)).map(|buf| value_in(&buf)))
    };
    thread::sleep(SHORT_WAIT);

    let unpinned_at = Instant::now();
    bm.unpin(&bufs[0]);

    assert!(waiter.join().unwrap().is_ok());
    assert!(unpinned_at.elapsed() < PROMPT);
}

#[test]
fn two_threads_waiting_for_the_same_block_share_the_one_buffer_that_is_freed() {
    let db = TestDb::new();
    let bm = Arc::new(db.buffer_mgr(LONG_WAIT));
    let bufs: Vec<_> = (0..POOL_SIZE as i32)
        .map(|n| bm.pin(&blk(n)).unwrap())
        .collect();
    let waiters: Vec<_> = (0..2)
        .map(|_| {
            let bm = Arc::clone(&bm);
            thread::spawn(move || bm.pin(&blk(99)).unwrap())
        })
        .collect();
    thread::sleep(SHORT_WAIT);

    let unpinned_at = Instant::now();
    bm.unpin(&bufs[0]);

    let got: Vec<_> = waiters.into_iter().map(|w| w.join().unwrap()).collect();
    assert!(Arc::ptr_eq(&got[0], &got[1]));
    assert!(unpinned_at.elapsed() < PROMPT);
}

#[test]
fn threads_pinning_the_same_block_at_once_all_get_the_same_buffer() {
    const THREADS: usize = 8;
    let db = TestDb::new();
    let bm = Arc::new(db.buffer_mgr(LONG_WAIT));
    let start = Arc::new(Barrier::new(THREADS));

    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let bm = Arc::clone(&bm);
            let start = Arc::clone(&start);
            thread::spawn(move || {
                start.wait();
                bm.pin(&blk(1)).unwrap()
            })
        })
        .collect();
    let got: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();

    assert!(got.iter().all(|buf| Arc::ptr_eq(buf, &got[0])));
    assert_eq!(bm.available(), POOL_SIZE - 1);
}
