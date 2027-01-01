use std::io::ErrorKind;
use std::sync::Arc;
use std::time::Duration;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::FileMgr;
use rust_simple_db::log::LogMgr;
use rust_simple_db::metadata::{MAX_NAME, TableMgr};
use rust_simple_db::record::{Layout, Schema, TableScan};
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

/// `tblcat` と `fldcat` の行の数。
fn catalog_rows(tm: &TableMgr, tx: &Transaction) -> (usize, usize) {
    let count = |tblname: &str| {
        let layout = Arc::new(tm.get_layout(tblname, tx).unwrap().unwrap());
        let mut scan = TableScan::new(tx, tblname, layout).unwrap();
        let mut rows = 0;
        while scan.next().unwrap() {
            rows += 1;
        }
        rows
    };
    (count("tblcat"), count("fldcat"))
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

#[test]
fn a_table_that_was_never_created_has_no_layout() {
    let db = TestDb::new();
    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    tm.create_table("student", &student(), &tx).unwrap();

    assert!(tm.get_layout("dept", &tx).unwrap().is_none());
}

#[test]
fn creating_a_table_whose_name_is_taken_fails_and_changes_nothing() {
    let db = TestDb::new();
    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    tm.create_table("student", &student(), &tx).unwrap();
    let before = catalog_rows(&tm, &tx);

    let err = tm.create_table("student", &dept(), &tx).unwrap_err();

    assert_eq!(err.kind(), ErrorKind::AlreadyExists);
    assert_eq!(catalog_rows(&tm, &tx), before);
    let layout = tm.get_layout("student", &tx).unwrap().unwrap();
    assert_same_layout(&layout, &Layout::new(student()));
}

#[test]
fn a_catalog_table_cannot_be_created_again() {
    let db = TestDb::new();
    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();

    let err = tm.create_table("fldcat", &dept(), &tx).unwrap_err();

    assert_eq!(err.kind(), ErrorKind::AlreadyExists);
}

#[test]
fn names_of_exactly_the_maximum_length_are_accepted() {
    let db = TestDb::new();
    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    let name = "n".repeat(MAX_NAME);
    let mut schema = Schema::new();
    schema.add_int_field(&name);

    tm.create_table(&name, &schema, &tx).unwrap();

    let layout = tm.get_layout(&name, &tx).unwrap().unwrap();
    assert_same_layout(&layout, &Layout::new(schema));
}

#[test]
fn a_table_name_longer_than_the_maximum_is_rejected_and_changes_nothing() {
    let db = TestDb::new();
    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    let before = catalog_rows(&tm, &tx);
    let name = "n".repeat(MAX_NAME + 1);

    let err = tm.create_table(&name, &student(), &tx).unwrap_err();

    assert_eq!(err.kind(), ErrorKind::InvalidInput);
    assert_eq!(catalog_rows(&tm, &tx), before);
}

#[test]
fn a_field_name_longer_than_the_maximum_is_rejected_and_changes_nothing() {
    let db = TestDb::new();
    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    let before = catalog_rows(&tm, &tx);
    let mut schema = Schema::new();
    schema.add_int_field("ok");
    schema.add_int_field(&"f".repeat(MAX_NAME + 1));

    let err = tm.create_table("t", &schema, &tx).unwrap_err();

    assert_eq!(err.kind(), ErrorKind::InvalidInput);
    assert_eq!(catalog_rows(&tm, &tx), before);
    assert!(tm.get_layout("t", &tx).unwrap().is_none());
}

#[test]
fn the_length_of_a_name_is_counted_in_bytes() {
    let db = TestDb::new();
    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    // 6文字だが、UTF-8では18バイトになる。
    let name = "学生の一覧表";
    assert!(name.chars().count() <= MAX_NAME && name.len() > MAX_NAME);
    let before = catalog_rows(&tm, &tx);

    let err = tm.create_table(name, &student(), &tx).unwrap_err();

    assert_eq!(err.kind(), ErrorKind::InvalidInput);
    assert_eq!(catalog_rows(&tm, &tx), before);
}

/// 印4 + 文字列(4 + length) がスロットの大きさになる。
fn one_string_field(length: usize) -> Schema {
    let mut schema = Schema::new();
    schema.add_string_field("s", length);
    schema
}

#[test]
fn a_record_that_exactly_fills_a_block_is_accepted() {
    let db = TestDb::new();
    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    let schema = one_string_field(BLOCK_SIZE - 8);
    assert_eq!(Layout::new(schema.clone()).slot_size(), BLOCK_SIZE);

    tm.create_table("wide", &schema, &tx).unwrap();

    assert!(tm.get_layout("wide", &tx).unwrap().is_some());
}

#[test]
fn a_record_larger_than_a_block_is_rejected_and_changes_nothing() {
    let db = TestDb::new();
    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    let before = catalog_rows(&tm, &tx);

    let err = tm
        .create_table("wide", &one_string_field(BLOCK_SIZE - 7), &tx)
        .unwrap_err();

    assert_eq!(err.kind(), ErrorKind::InvalidInput);
    assert_eq!(catalog_rows(&tm, &tx), before);
}
