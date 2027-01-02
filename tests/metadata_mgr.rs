use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::FileMgr;
use rust_simple_db::log::LogMgr;
use rust_simple_db::metadata::MetadataMgr;
use rust_simple_db::query::Scan;
use rust_simple_db::record::{Layout, Schema};
use rust_simple_db::tx::{LockTable, Transaction};
use tempfile::TempDir;

const BLOCK_SIZE: usize = 400;
const POOL_SIZE: usize = 8;
const SHORT_WAIT: Duration = Duration::from_millis(50);

struct TestDb {
    _dir: TempDir,
    path: PathBuf,
    pool_size: usize,
    fm: Arc<FileMgr>,
    lm: Arc<LogMgr>,
    bm: Arc<BufferMgr>,
    locks: Arc<LockTable>,
}

impl TestDb {
    fn new() -> Self {
        Self::with_pool_size(POOL_SIZE)
    }

    /// バッファやロックが足りないときは、待たずにすぐ失敗する。
    fn with_pool_size(pool_size: usize) -> Self {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("db");
        let (fm, lm, bm) = open(&path, pool_size);
        Self {
            _dir: dir,
            path,
            pool_size,
            fm,
            lm,
            bm,
            locks: Arc::new(LockTable::with_max_wait(SHORT_WAIT)),
        }
    }

    fn begin(&self) -> Transaction {
        self.try_begin().unwrap()
    }

    fn try_begin(&self) -> io::Result<Transaction> {
        Transaction::new(
            Arc::clone(&self.fm),
            Arc::clone(&self.lm),
            Arc::clone(&self.bm),
            Arc::clone(&self.locks),
        )
    }

    /// メモリ上のログとバッファを捨て、ディスクだけを引き継いで起動し直し、リカバリする。
    fn crash_restart_and_recover(&mut self) {
        (self.fm, self.lm, self.bm) = open(&self.path, self.pool_size);
        self.locks = Arc::new(LockTable::with_max_wait(SHORT_WAIT));
        self.begin().recover().unwrap();
    }
}

fn open(path: &PathBuf, pool_size: usize) -> (Arc<FileMgr>, Arc<LogMgr>, Arc<BufferMgr>) {
    let fm = Arc::new(FileMgr::new(path, BLOCK_SIZE).unwrap());
    let lm = Arc::new(LogMgr::new(Arc::clone(&fm), "simpledb.log").unwrap());
    let bm = Arc::new(BufferMgr::with_max_wait(
        Arc::clone(&fm),
        Arc::clone(&lm),
        pool_size,
        SHORT_WAIT,
    ));
    (fm, lm, bm)
}

fn student() -> Schema {
    let mut schema = Schema::new();
    schema.add_int_field("sid");
    schema.add_string_field("sname", 10);
    schema
}

const VIEW_DEF: &str = "select sname from student where sid = 1";
/// `tblcat`、`fldcat`、`viewcat`、`idxcat` の4つ。
const CATALOG_TABLES: usize = 4;

fn rows(mdm: &MetadataMgr, tblname: &str, tx: &Transaction) -> usize {
    let table = mdm.get_table_info(tblname, tx).unwrap().unwrap();
    let mut scan = table.open().unwrap();
    let mut rows = 0;
    while scan.next().unwrap() {
        rows += 1;
    }
    rows
}

#[test]
fn every_kind_of_metadata_can_be_stored_and_read_back_through_the_one_manager() {
    let db = TestDb::new();
    let tx = db.begin();
    let mdm = MetadataMgr::new(&tx).unwrap();

    mdm.create_table("student", &student(), &tx).unwrap();
    mdm.create_view("first", VIEW_DEF, &tx).unwrap();
    mdm.create_index("sididx", "student", "sid", &tx).unwrap();

    let table = mdm.get_table_info("student", &tx).unwrap().unwrap();
    assert_eq!(
        table.layout().slot_size(),
        Layout::new(student()).slot_size()
    );
    assert_eq!(
        mdm.get_view_def("first", &tx).unwrap().as_deref(),
        Some(VIEW_DEF)
    );
    let indexes = mdm.get_index_info("student", &tx).unwrap();
    assert_eq!(indexes["sid"].index_name(), "sididx");
    let si = mdm.get_stat_info("student", &table).unwrap();
    assert_eq!(si.records_output(), 0);
}

#[test]
fn a_table_cannot_take_the_name_of_a_view() {
    let db = TestDb::new();
    let tx = db.begin();
    let mdm = MetadataMgr::new(&tx).unwrap();
    mdm.create_view("first", VIEW_DEF, &tx).unwrap();

    let err = mdm.create_table("first", &student(), &tx).unwrap_err();

    assert_eq!(err.kind(), ErrorKind::AlreadyExists);
    assert!(mdm.get_table_info("first", &tx).unwrap().is_none());
    assert_eq!(rows(&mdm, "tblcat", &tx), CATALOG_TABLES);
}

#[test]
fn a_view_cannot_take_the_name_of_a_table() {
    let db = TestDb::new();
    let tx = db.begin();
    let mdm = MetadataMgr::new(&tx).unwrap();
    mdm.create_table("student", &student(), &tx).unwrap();

    let err = mdm.create_view("student", VIEW_DEF, &tx).unwrap_err();

    assert_eq!(err.kind(), ErrorKind::AlreadyExists);
    assert_eq!(mdm.get_view_def("student", &tx).unwrap(), None);
    assert_eq!(rows(&mdm, "viewcat", &tx), 0);
}

#[test]
fn starting_again_keeps_the_metadata_and_creates_no_second_catalog() {
    let mut db = TestDb::new();
    let tx = db.begin();
    let mdm = MetadataMgr::new(&tx).unwrap();
    mdm.create_table("student", &student(), &tx).unwrap();
    mdm.create_view("first", VIEW_DEF, &tx).unwrap();
    mdm.create_index("sididx", "student", "sid", &tx).unwrap();
    tx.commit().unwrap();

    db.crash_restart_and_recover();

    let tx = db.begin();
    let mdm = MetadataMgr::new(&tx).unwrap();
    assert_eq!(rows(&mdm, "tblcat", &tx), CATALOG_TABLES + 1);
    assert!(mdm.get_table_info("student", &tx).unwrap().is_some());
    assert_eq!(
        mdm.get_view_def("first", &tx).unwrap().as_deref(),
        Some(VIEW_DEF)
    );
    assert!(
        mdm.get_index_info("student", &tx)
            .unwrap()
            .contains_key("sid")
    );
}

/// 最初の起動の途中で落ちても、次の起動でカタログの表が4つそろう。
/// 1回の起動し直しが遅いので、落とす位置は4つおきに試す。全部の位置は、
/// `TableMgr` のテストが試している。
#[test]
fn a_crash_at_any_point_of_the_first_start_is_repaired_by_the_next_start() {
    const MAX_WRITES: usize = 100;
    let mut seen_crash = false;
    for writes_before_crash in (0..MAX_WRITES).step_by(4) {
        let mut db = TestDb::new();
        db.fm.fail_after_writes(writes_before_crash);

        let committed = start(&db).is_ok();
        db.crash_restart_and_recover();

        let tx = db.begin();
        let mdm = MetadataMgr::new(&tx).unwrap();
        assert_eq!(
            rows(&mdm, "tblcat", &tx),
            CATALOG_TABLES,
            "crash after {writes_before_crash} writes"
        );
        assert_eq!(rows(&mdm, "viewcat", &tx), 0);
        assert_eq!(rows(&mdm, "idxcat", &tx), 0);
        if committed {
            assert!(seen_crash, "no crash point was before the commit");
            return;
        }
        seen_crash = true;
    }
    panic!("the first start never succeeded");
}

fn start(db: &TestDb) -> io::Result<()> {
    let tx = db.try_begin()?;
    MetadataMgr::new(&tx)?;
    tx.commit()
}
