use std::sync::Arc;
use std::time::Duration;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::FileMgr;
use rust_simple_db::log::LogMgr;
use rust_simple_db::metadata::{MAX_NAME, TableMgr};
use rust_simple_db::record::{Layout, Schema};
use rust_simple_db::tx::{LockTable, Transaction};
use tempfile::TempDir;

const BLOCK_SIZE: usize = 400;
const POOL_SIZE: usize = 8;
const SHORT_WAIT: Duration = Duration::from_millis(50);

struct TestDb {
    _dir: TempDir,
    fm: Arc<FileMgr>,
    lm: Arc<LogMgr>,
    bm: Arc<BufferMgr>,
    locks: Arc<LockTable>,
}

impl TestDb {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let fm = Arc::new(FileMgr::new(dir.path().join("db"), BLOCK_SIZE).unwrap());
        let lm = Arc::new(LogMgr::new(Arc::clone(&fm), "simpledb.log").unwrap());
        let bm = Arc::new(BufferMgr::with_max_wait(
            Arc::clone(&fm),
            Arc::clone(&lm),
            POOL_SIZE,
            SHORT_WAIT,
        ));
        Self {
            _dir: dir,
            fm,
            lm,
            bm,
            locks: Arc::new(LockTable::with_max_wait(SHORT_WAIT)),
        }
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
}

fn student() -> Schema {
    let mut schema = Schema::new();
    schema.add_int_field("sid");
    schema.add_string_field("sname", 10);
    schema.add_int_field("majorid");
    schema.add_int_field("gradyear");
    schema
}

fn dept() -> Schema {
    let mut schema = Schema::new();
    schema.add_string_field("dname", 8);
    schema.add_int_field("did");
    schema
}

#[track_caller]
fn assert_same_layout(actual: &Layout, expected: &Layout) {
    assert_eq!(actual.schema().fields(), expected.schema().fields());
    assert_eq!(actual.slot_size(), expected.slot_size());
    for fldname in expected.schema().fields() {
        assert_eq!(
            actual.schema().field_type(fldname),
            expected.schema().field_type(fldname),
            "type of {fldname}"
        );
        assert_eq!(
            actual.offset(fldname),
            expected.offset(fldname),
            "offset of {fldname}"
        );
    }
}

#[test]
fn a_created_table_has_the_layout_computed_from_its_schema() {
    let db = TestDb::new();
    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();

    tm.create_table("student", &student(), &tx).unwrap();

    let layout = tm.get_layout("student", &tx).unwrap().unwrap();
    assert_same_layout(&layout, &Layout::new(student()));
}

#[test]
fn creating_another_table_leaves_the_layout_of_an_existing_table_unchanged() {
    let db = TestDb::new();
    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    tm.create_table("student", &student(), &tx).unwrap();

    tm.create_table("dept", &dept(), &tx).unwrap();

    let layout = tm.get_layout("student", &tx).unwrap().unwrap();
    assert_same_layout(&layout, &Layout::new(student()));
    let layout = tm.get_layout("dept", &tx).unwrap().unwrap();
    assert_same_layout(&layout, &Layout::new(dept()));
}

#[test]
fn the_catalog_tables_describe_themselves() {
    let db = TestDb::new();
    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();

    let mut tblcat = Schema::new();
    tblcat.add_string_field("tblname", MAX_NAME);
    tblcat.add_int_field("slotsize");
    let layout = tm.get_layout("tblcat", &tx).unwrap().unwrap();
    assert_same_layout(&layout, &Layout::new(tblcat));

    let mut fldcat = Schema::new();
    fldcat.add_string_field("tblname", MAX_NAME);
    fldcat.add_string_field("fldname", MAX_NAME);
    fldcat.add_int_field("type");
    fldcat.add_int_field("length");
    fldcat.add_int_field("offset");
    let layout = tm.get_layout("fldcat", &tx).unwrap().unwrap();
    assert_same_layout(&layout, &Layout::new(fldcat));
}
