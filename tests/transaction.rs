use std::path::PathBuf;
use std::sync::Arc;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::{BlockId, FileMgr, Page};
use rust_simple_db::log::LogMgr;
use rust_simple_db::tx::{LogRecord, Transaction};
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
        }
    }

    fn begin(&self) -> Transaction {
        Transaction::new(
            Arc::clone(&self.fm),
            Arc::clone(&self.lm),
            Arc::clone(&self.bm),
        )
        .unwrap()
    }

    fn int_on_disk(&self, blk: &BlockId, offset: usize) -> i32 {
        let mut p = Page::new(BLOCK_SIZE);
        self.fm.read(blk, &mut p).unwrap();
        p.get_int(offset)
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
