use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::FileMgr;
use rust_simple_db::log::LogMgr;
use rust_simple_db::metadata::{IndexMgr, MAX_NAME, StatMgr, TableMgr};
use rust_simple_db::record::{FieldType, Schema, TableScan};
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

    /// カタログと、表 `student`、`dept` を作り、コミットする。
    fn commit_tables(&self) -> Mgrs {
        let tx = self.begin();
        let mgrs = open_catalog(&tx);
        mgrs.tm.create_table("student", &student(), &tx).unwrap();
        mgrs.tm.create_table("dept", &dept(), &tx).unwrap();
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

struct Mgrs {
    tm: Arc<TableMgr>,
    im: IndexMgr,
}

fn open_catalog(tx: &Transaction) -> Mgrs {
    let tm = Arc::new(TableMgr::new(tx).unwrap());
    let sm = Arc::new(StatMgr::new(Arc::clone(&tm), tx).unwrap());
    let im = IndexMgr::new(Arc::clone(&tm), sm, tx).unwrap();
    Mgrs { tm, im }
}

fn student() -> Schema {
    let mut schema = Schema::new();
    schema.add_int_field("sid");
    schema.add_string_field("sname", 10);
    schema.add_int_field("majorid");
    schema
}

fn dept() -> Schema {
    let mut schema = Schema::new();
    schema.add_int_field("did");
    schema.add_string_field("dname", 8);
    schema
}

fn idxcat_rows(tm: &TableMgr, tx: &Transaction) -> usize {
    let layout = Arc::new(tm.get_layout("idxcat", tx).unwrap().unwrap());
    let mut scan = TableScan::new(tx, "idxcat", layout).unwrap();
    let mut rows = 0;
    while scan.next().unwrap() {
        rows += 1;
    }
    rows
}

fn indexed_fields(im: &IndexMgr, tblname: &str, tx: &Transaction) -> Vec<(String, String)> {
    let mut found: Vec<_> = im
        .get_index_info(tblname, tx)
        .unwrap()
        .into_iter()
        .map(|(fldname, info)| {
            assert_eq!(info.field_name(), fldname);
            (fldname, info.index_name().to_string())
        })
        .collect();
    found.sort();
    found
}

fn pair(fldname: &str, idxname: &str) -> (String, String) {
    (fldname.to_string(), idxname.to_string())
}

#[test]
fn the_indexes_of_a_table_are_found_by_the_field_they_are_on() {
    let db = TestDb::new();
    let tx = db.begin();
    let Mgrs { im, .. } = db.commit_tables();

    im.create_index("sididx", "student", "sid", &tx).unwrap();
    im.create_index("snameidx", "student", "sname", &tx)
        .unwrap();
    im.create_index("dididx", "dept", "did", &tx).unwrap();

    assert_eq!(
        indexed_fields(&im, "student", &tx),
        [pair("sid", "sididx"), pair("sname", "snameidx")]
    );
    assert_eq!(indexed_fields(&im, "dept", &tx), [pair("did", "dididx")]);
}

#[test]
fn a_table_without_indexes_and_a_table_that_does_not_exist_have_none() {
    let db = TestDb::new();
    let tx = db.begin();
    let Mgrs { im, .. } = db.commit_tables();
    im.create_index("sididx", "student", "sid", &tx).unwrap();

    assert!(im.get_index_info("dept", &tx).unwrap().is_empty());
    assert!(im.get_index_info("nosuch", &tx).unwrap().is_empty());
}

#[test]
fn an_index_record_holds_a_record_location_and_a_value_of_the_indexed_type() {
    let db = TestDb::new();
    let tx = db.begin();
    let Mgrs { im, .. } = db.commit_tables();
    im.create_index("sididx", "student", "sid", &tx).unwrap();
    im.create_index("snameidx", "student", "sname", &tx)
        .unwrap();

    let indexes = im.get_index_info("student", &tx).unwrap();

    let on_int = indexes["sid"].index_layout();
    assert_eq!(on_int.schema().fields(), ["block", "id", "dataval"]);
    assert_eq!(on_int.schema().field_type("block"), FieldType::Integer);
    assert_eq!(on_int.schema().field_type("id"), FieldType::Integer);
    assert_eq!(on_int.schema().field_type("dataval"), FieldType::Integer);
    let on_string = indexes["sname"].index_layout();
    assert_eq!(
        on_string.schema().field_type("dataval"),
        FieldType::Varchar(10)
    );
}

#[test]
fn the_estimates_of_an_index_come_from_the_statistics_of_its_table() {
    let db = TestDb::new();
    let tx = db.begin();
    let Mgrs { tm, .. } = db.commit_tables();
    let layout = Arc::new(tm.get_layout("dept", &tx).unwrap().unwrap());
    let mut scan = TableScan::new(&tx, "dept", layout).unwrap();
    for _ in 0..30 {
        scan.insert().unwrap();
    }
    drop(scan);
    // 統計は起動時に数えるので、レコードを入れた後で開く。
    let Mgrs { im, .. } = open_catalog(&tx);
    im.create_index("dididx", "dept", "did", &tx).unwrap();

    let indexes = im.get_index_info("dept", &tx).unwrap();
    let info = &indexes["did"];

    // 表は R = 30、V = 1 + 30 / 3 = 11。
    assert_eq!(info.records_output(), 2);
    assert_eq!(info.distinct_values("did"), 1);
    assert_eq!(info.distinct_values("dname"), 11);
}

#[test]
fn an_index_on_a_missing_table_or_field_is_rejected_and_changes_nothing() {
    let db = TestDb::new();
    let tx = db.begin();
    let Mgrs { tm, im } = db.commit_tables();

    let no_table = im.create_index("i", "nosuch", "sid", &tx);
    let no_field = im.create_index("i", "student", "did", &tx);

    assert_eq!(no_table.unwrap_err().kind(), ErrorKind::NotFound);
    assert_eq!(no_field.unwrap_err().kind(), ErrorKind::NotFound);
    assert_eq!(idxcat_rows(&tm, &tx), 0);
}

#[test]
fn an_index_whose_name_is_taken_is_rejected_and_changes_nothing() {
    let db = TestDb::new();
    let tx = db.begin();
    let Mgrs { tm, im } = db.commit_tables();
    im.create_index("idx", "student", "sid", &tx).unwrap();

    let err = im.create_index("idx", "dept", "did", &tx).unwrap_err();

    assert_eq!(err.kind(), ErrorKind::AlreadyExists);
    assert_eq!(idxcat_rows(&tm, &tx), 1);
    assert!(im.get_index_info("dept", &tx).unwrap().is_empty());
}

#[test]
fn a_second_index_on_the_same_field_is_rejected_and_changes_nothing() {
    let db = TestDb::new();
    let tx = db.begin();
    let Mgrs { tm, im } = db.commit_tables();
    im.create_index("first", "student", "sid", &tx).unwrap();

    let err = im
        .create_index("second", "student", "sid", &tx)
        .unwrap_err();

    assert_eq!(err.kind(), ErrorKind::AlreadyExists);
    assert_eq!(idxcat_rows(&tm, &tx), 1);
    assert_eq!(indexed_fields(&im, "student", &tx), [pair("sid", "first")]);
}

#[test]
fn the_same_field_name_in_another_table_can_have_its_own_index() {
    let db = TestDb::new();
    let tx = db.begin();
    let Mgrs { tm, im } = db.commit_tables();
    let mut schema = Schema::new();
    schema.add_int_field("sid");
    tm.create_table("enroll", &schema, &tx).unwrap();
    im.create_index("studentsid", "student", "sid", &tx)
        .unwrap();

    im.create_index("enrollsid", "enroll", "sid", &tx).unwrap();

    assert_eq!(
        indexed_fields(&im, "enroll", &tx),
        [pair("sid", "enrollsid")]
    );
    assert_eq!(
        indexed_fields(&im, "student", &tx),
        [pair("sid", "studentsid")]
    );
}

#[test]
fn an_index_name_longer_than_the_maximum_is_rejected_and_changes_nothing() {
    let db = TestDb::new();
    let tx = db.begin();
    let Mgrs { tm, im } = db.commit_tables();

    let exact = im.create_index(&"i".repeat(MAX_NAME), "student", "sid", &tx);
    let long = im.create_index(&"j".repeat(MAX_NAME + 1), "student", "sname", &tx);

    exact.unwrap();
    assert_eq!(long.unwrap_err().kind(), ErrorKind::InvalidInput);
    assert_eq!(idxcat_rows(&tm, &tx), 1);
}

#[test]
fn an_index_whose_creation_was_rolled_back_does_not_exist() {
    let db = TestDb::new();
    let Mgrs { tm, im } = db.commit_tables();
    let tx = db.begin();
    im.create_index("sididx", "student", "sid", &tx).unwrap();
    tx.rollback().unwrap();

    let tx = db.begin();
    assert!(im.get_index_info("student", &tx).unwrap().is_empty());
    assert_eq!(idxcat_rows(&tm, &tx), 0);
}

#[test]
fn a_committed_index_is_still_there_after_a_restart() {
    let mut db = TestDb::new();
    let Mgrs { im, .. } = db.commit_tables();
    let tx = db.begin();
    im.create_index("sididx", "student", "sid", &tx).unwrap();
    tx.commit().unwrap();

    db.crash_restart_and_recover();

    let tx = db.begin();
    let Mgrs { tm, im } = open_catalog(&tx);
    assert_eq!(indexed_fields(&im, "student", &tx), [pair("sid", "sididx")]);
    assert_eq!(idxcat_rows(&tm, &tx), 1);
}

#[test]
fn no_method_leaves_a_block_pinned() {
    let db = TestDb::new();
    let tx = db.begin();
    let free = tx.available_buffs();

    let Mgrs { tm, im } = open_catalog(&tx);
    tm.create_table("student", &student(), &tx).unwrap();
    assert_eq!(tx.available_buffs(), free, "after new");
    im.create_index("sididx", "student", "sid", &tx).unwrap();
    assert_eq!(tx.available_buffs(), free, "after create_index");
    im.get_index_info("student", &tx).unwrap();
    assert_eq!(tx.available_buffs(), free, "after get_index_info");
    im.create_index("sididx", "student", "sname", &tx)
        .unwrap_err();
    assert_eq!(tx.available_buffs(), free, "after a rejected create_index");
}
