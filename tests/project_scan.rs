use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::FileMgr;
use rust_simple_db::log::LogMgr;
use rust_simple_db::query::{Constant, ProjectScan, Scan, UpdateScan};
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

fn students<'a>(tx: &'a Transaction) -> TableScan<'a> {
    let mut table = TableScan::new(tx, "student", student_layout()).unwrap();
    insert(&mut table, 1, "joe");
    insert(&mut table, 2, "amy");
    table
}

fn fields(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

#[test]
fn a_project_scan_gives_every_record_with_only_the_listed_fields() {
    let db = TestDb::new();
    let tx = db.begin();

    let mut names = ProjectScan::new(students(&tx), fields(&["sname"]));

    assert_eq!(
        rows(&mut names, &["sname"]),
        [[string("joe")], [string("amy")]]
    );
    assert!(names.has_field("sname"));
    assert!(!names.has_field("sid"));
}

#[test]
fn a_project_scan_has_no_field_that_the_scan_below_it_lacks() {
    let db = TestDb::new();
    let tx = db.begin();

    let scan = ProjectScan::new(students(&tx), fields(&["sname", "major"]));

    assert!(!scan.has_field("major"));
}

#[test]
fn the_typed_getters_of_a_project_scan_read_the_listed_fields() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut scan = ProjectScan::new(students(&tx), fields(&["sid", "sname"]));
    scan.before_first().unwrap();
    assert!(scan.next().unwrap());

    assert_eq!(scan.get_int("sid").unwrap(), 1);
    assert_eq!(scan.get_string("sname").unwrap(), "joe");
}

#[test]
fn reading_a_field_that_a_project_scan_dropped_panics_like_an_unknown_field() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut names = ProjectScan::new(students(&tx), fields(&["sname"]));
    names.before_first().unwrap();
    assert!(names.next().unwrap());
    let names = AssertUnwindSafe(names);

    assert!(catch_unwind(|| names.get_val("sid")).is_err());
    assert!(catch_unwind(|| names.get_int("sid")).is_err());
    assert!(catch_unwind(|| names.get_string("sname")).is_ok());
}

#[test]
fn reading_a_dropped_string_field_panics_too() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut ids = ProjectScan::new(students(&tx), fields(&["sid"]));
    ids.before_first().unwrap();
    assert!(ids.next().unwrap());
    let ids = AssertUnwindSafe(ids);

    assert!(catch_unwind(|| ids.get_string("sname")).is_err());
    assert!(catch_unwind(|| ids.get_int("sid")).is_ok());
}
