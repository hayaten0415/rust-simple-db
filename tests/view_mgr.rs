use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::FileMgr;
use rust_simple_db::log::LogMgr;
use rust_simple_db::metadata::{MAX_NAME, MAX_VIEWDEF, TableMgr, ViewMgr};
use rust_simple_db::query::{Scan, UpdateScan};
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

    /// カタログを作り、コミットする。
    fn commit_catalog(&self) -> (TableMgr, ViewMgr) {
        let tx = self.begin();
        let mgrs = open_catalog(&tx);
        tx.commit().unwrap();
        mgrs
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

fn open_catalog(tx: &Transaction) -> (TableMgr, ViewMgr) {
    let tm = TableMgr::new(tx).unwrap();
    let vm = ViewMgr::new(&tm, tx).unwrap();
    (tm, vm)
}

fn viewcat_rows(tm: &TableMgr, tx: &Transaction) -> usize {
    let table = tm.get_table_info("viewcat", tx).unwrap().unwrap();
    let mut scan = table.open().unwrap();
    let mut rows = 0;
    while scan.next().unwrap() {
        rows += 1;
    }
    rows
}

const BY_MAJOR: &str = "select sname from student where majorid = 10";
const BY_YEAR: &str = "select sname from student where gradyear = 2027";

#[test]
fn each_view_returns_the_definition_it_was_created_with() {
    let db = TestDb::new();
    let tx = db.begin();
    let (_tm, vm) = open_catalog(&tx);

    vm.create_view("bymajor", BY_MAJOR, &tx).unwrap();
    vm.create_view("byyear", BY_YEAR, &tx).unwrap();

    assert_eq!(
        vm.get_view_def("bymajor", &tx).unwrap().as_deref(),
        Some(BY_MAJOR)
    );
    assert_eq!(
        vm.get_view_def("byyear", &tx).unwrap().as_deref(),
        Some(BY_YEAR)
    );
}

#[test]
fn a_view_that_was_never_created_has_no_definition() {
    let db = TestDb::new();
    let tx = db.begin();
    let (_tm, vm) = open_catalog(&tx);
    vm.create_view("bymajor", BY_MAJOR, &tx).unwrap();

    assert_eq!(vm.get_view_def("byyear", &tx).unwrap(), None);
}

#[test]
fn creating_a_view_whose_name_is_taken_fails_and_keeps_the_old_definition() {
    let db = TestDb::new();
    let tx = db.begin();
    let (tm, vm) = open_catalog(&tx);
    vm.create_view("bymajor", BY_MAJOR, &tx).unwrap();

    let err = vm.create_view("bymajor", BY_YEAR, &tx).unwrap_err();

    assert_eq!(err.kind(), ErrorKind::AlreadyExists);
    assert_eq!(viewcat_rows(&tm, &tx), 1);
    assert_eq!(
        vm.get_view_def("bymajor", &tx).unwrap().as_deref(),
        Some(BY_MAJOR)
    );
}

#[test]
fn a_name_and_a_definition_of_exactly_the_maximum_length_are_accepted() {
    let db = TestDb::new();
    let tx = db.begin();
    let (_tm, vm) = open_catalog(&tx);
    let name = "v".repeat(MAX_NAME);
    let def = "d".repeat(MAX_VIEWDEF);

    vm.create_view(&name, &def, &tx).unwrap();

    assert_eq!(vm.get_view_def(&name, &tx).unwrap(), Some(def));
}

#[test]
fn a_name_or_a_definition_longer_than_the_maximum_is_rejected_and_changes_nothing() {
    let db = TestDb::new();
    let tx = db.begin();
    let (tm, vm) = open_catalog(&tx);

    let long_name = vm.create_view(&"v".repeat(MAX_NAME + 1), BY_MAJOR, &tx);
    let long_def = vm.create_view("v", &"d".repeat(MAX_VIEWDEF + 1), &tx);

    assert_eq!(long_name.unwrap_err().kind(), ErrorKind::InvalidInput);
    assert_eq!(long_def.unwrap_err().kind(), ErrorKind::InvalidInput);
    assert_eq!(viewcat_rows(&tm, &tx), 0);
    assert_eq!(vm.get_view_def("v", &tx).unwrap(), None);
}

#[test]
fn a_view_whose_creation_was_rolled_back_does_not_exist() {
    let db = TestDb::new();
    let (tm, vm) = db.commit_catalog();
    let tx = db.begin();
    vm.create_view("bymajor", BY_MAJOR, &tx).unwrap();
    tx.rollback().unwrap();

    let tx = db.begin();
    assert_eq!(vm.get_view_def("bymajor", &tx).unwrap(), None);
    assert_eq!(viewcat_rows(&tm, &tx), 0);
}

#[test]
fn a_committed_view_is_still_there_after_a_restart() {
    let mut db = TestDb::new();
    let (_tm, vm) = db.commit_catalog();
    let tx = db.begin();
    vm.create_view("bymajor", BY_MAJOR, &tx).unwrap();
    tx.commit().unwrap();

    db.crash_restart_and_recover();

    let tx = db.begin();
    let (tm, vm) = open_catalog(&tx);
    assert_eq!(
        vm.get_view_def("bymajor", &tx).unwrap().as_deref(),
        Some(BY_MAJOR)
    );
    assert_eq!(viewcat_rows(&tm, &tx), 1);
}

#[test]
fn no_method_leaves_a_block_pinned() {
    let db = TestDb::new();
    let tx = db.begin();
    let free = tx.available_buffs();

    let (_tm, vm) = open_catalog(&tx);
    assert_eq!(tx.available_buffs(), free, "after new");
    vm.create_view("bymajor", BY_MAJOR, &tx).unwrap();
    assert_eq!(tx.available_buffs(), free, "after create_view");
    vm.get_view_def("bymajor", &tx).unwrap().unwrap();
    assert_eq!(tx.available_buffs(), free, "after get_view_def");
    vm.create_view("bymajor", BY_YEAR, &tx).unwrap_err();
    assert_eq!(tx.available_buffs(), free, "after a rejected create_view");
}

/// viewcat のレコードは128バイトある。
#[test]
fn a_catalog_whose_records_do_not_fit_a_block_is_rejected_before_anything_is_written() {
    let dir = TempDir::new().unwrap();
    let fm = Arc::new(FileMgr::new(dir.path().join("db"), 100).unwrap());
    let lm = Arc::new(LogMgr::new(Arc::clone(&fm), "simpledb.log").unwrap());
    let bm = Arc::new(BufferMgr::new(Arc::clone(&fm), Arc::clone(&lm), POOL_SIZE));
    let tx = Transaction::new(fm, lm, bm, Arc::new(LockTable::new())).unwrap();
    let tm = TableMgr::new(&tx).unwrap();

    let err = ViewMgr::new(&tm, &tx).err().unwrap();

    assert_eq!(err.kind(), ErrorKind::InvalidInput);
    assert!(tm.get_table_info("viewcat", &tx).unwrap().is_none());
}

/// ViewMgr は viewcat のファイルとレイアウトを、カタログを読まずに決める。カタログの記録と
/// 食い違ったまま進むと、別の表のファイルを読み書きしたり、レコードの境界を取り違えたりする。
#[test]
fn a_catalog_that_records_viewcat_differently_from_this_version_is_rejected() {
    for (field, value) in [("fileid", 7), ("slotsize", 127)] {
        let db = TestDb::new();
        let (tm, _) = db.commit_catalog();
        let tx = db.begin();
        let tblcat = tm.get_table_info("tblcat", &tx).unwrap().unwrap();
        let mut tcat = tblcat.open().unwrap();
        while tcat.next().unwrap() {
            if tcat.get_string("tblname").unwrap() == "viewcat" {
                tcat.set_int(field, value).unwrap();
            }
        }
        drop(tcat);

        let err = ViewMgr::new(&tm, &tx).err().unwrap();

        assert_eq!(err.kind(), ErrorKind::InvalidData, "{field}");
    }
}
