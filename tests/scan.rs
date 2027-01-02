use std::io::ErrorKind;
use std::sync::Arc;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::FileMgr;
use rust_simple_db::log::LogMgr;
use rust_simple_db::query::{Constant, Scan, UpdateScan};
use rust_simple_db::record::{Layout, Schema, TableScan};
use rust_simple_db::tx::{LockTable, Transaction};
use tempfile::TempDir;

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
        let fm = Arc::new(FileMgr::new(dir.path().join("db"), 400).unwrap());
        let lm = Arc::new(LogMgr::new(Arc::clone(&fm), "simpledb.log").unwrap());
        let bm = Arc::new(BufferMgr::new(Arc::clone(&fm), Arc::clone(&lm), 8));
        Self {
            _dir: dir,
            fm,
            lm,
            bm,
            locks: Arc::new(LockTable::new()),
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

fn student_layout() -> Arc<Layout> {
    let mut schema = Schema::new();
    schema.add_int_field("sid");
    schema.add_string_field("sname", 10);
    Arc::new(Layout::new(schema))
}

fn int(n: i32) -> Constant {
    Constant::Int(n)
}

fn string(s: &str) -> Constant {
    Constant::Str(s.to_string())
}

/// どのスキャンにも使える。相手が表なのか、演算の結果なのかを知らない。
fn rows(scan: &mut impl Scan, fields: &[&str]) -> Vec<Vec<Constant>> {
    let mut found = Vec::new();
    scan.before_first().unwrap();
    while scan.next().unwrap() {
        found.push(fields.iter().map(|f| scan.get_val(f).unwrap()).collect());
    }
    found
}

fn insert(scan: &mut impl UpdateScan, sid: i32, sname: &str) {
    scan.insert().unwrap();
    scan.set_val("sid", &int(sid)).unwrap();
    scan.set_val("sname", &string(sname)).unwrap();
}

#[test]
fn a_table_read_as_a_scan_gives_each_field_as_a_constant_of_its_type() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut table = TableScan::new(&tx, "student", student_layout()).unwrap();
    table.insert().unwrap();
    table.set_int("sid", 1).unwrap();
    table.set_string("sname", "joe").unwrap();

    assert_eq!(
        rows(&mut table, &["sid", "sname"]),
        [[int(1), string("joe")]]
    );
}

#[test]
fn a_value_set_as_a_constant_is_read_back_by_the_typed_getters() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut table = TableScan::new(&tx, "student", student_layout()).unwrap();

    insert(&mut table, 2, "amy");

    assert_eq!(table.get_int("sid").unwrap(), 2);
    assert_eq!(table.get_string("sname").unwrap(), "amy");
}

#[test]
fn a_constant_of_the_wrong_type_is_rejected_and_the_field_keeps_its_value() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut table = TableScan::new(&tx, "student", student_layout()).unwrap();
    insert(&mut table, 3, "max");

    let int_err = UpdateScan::set_val(&mut table, "sid", &string("x")).unwrap_err();
    let str_err = UpdateScan::set_val(&mut table, "sname", &int(9)).unwrap_err();

    assert_eq!(int_err.kind(), ErrorKind::InvalidInput);
    assert_eq!(str_err.kind(), ErrorKind::InvalidInput);
    assert_eq!(
        rows(&mut table, &["sid", "sname"]),
        [[int(3), string("max")]]
    );
}

#[test]
fn constants_of_different_types_are_never_equal() {
    assert_ne!(int(1), string("1"));
    assert_eq!(int(1), int(1));
    assert_eq!(string("a"), string("a"));
}
