use std::sync::Arc;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::FileMgr;
use rust_simple_db::log::LogMgr;
use rust_simple_db::query::{Constant, Expression, Predicate, Scan, Term, UpdateScan};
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

fn layout() -> Arc<Layout> {
    let mut schema = Schema::new();
    schema.add_int_field("a");
    schema.add_int_field("b");
    schema.add_string_field("name", 10);
    Arc::new(Layout::new(schema))
}

fn field(name: &str) -> Expression {
    Expression::Field(name.to_string())
}

fn int(n: i32) -> Expression {
    Expression::Constant(Constant::Int(n))
}

fn string(s: &str) -> Expression {
    Expression::Constant(Constant::Str(s.to_string()))
}

/// 表に3件を入れ、述語を満たすレコードの `name` を並べる。
fn names_satisfying(pred: &Predicate) -> Vec<String> {
    let db = TestDb::new();
    let tx = db.begin();
    let mut scan = TableScan::new(&tx, "t", layout()).unwrap();
    for (a, b, name) in [(1, 1, "same"), (1, 2, "differ"), (2, 2, "two")] {
        scan.insert().unwrap();
        scan.set_int("a", a).unwrap();
        scan.set_int("b", b).unwrap();
        scan.set_string("name", name).unwrap();
    }

    let mut names = Vec::new();
    scan.before_first().unwrap();
    while scan.next().unwrap() {
        if pred.is_satisfied(&scan).unwrap() {
            names.push(scan.get_string("name").unwrap());
        }
    }
    names
}

#[test]
fn a_term_with_a_constant_is_satisfied_by_the_records_holding_that_value() {
    let by_int = Predicate::new(vec![Term::new(field("a"), int(1))]);
    assert_eq!(names_satisfying(&by_int), ["same", "differ"]);

    let by_string = Predicate::new(vec![Term::new(string("two"), field("name"))]);
    assert_eq!(names_satisfying(&by_string), ["two"]);
}

#[test]
fn a_term_with_two_fields_compares_them_within_each_record() {
    let pred = Predicate::new(vec![Term::new(field("a"), field("b"))]);

    assert_eq!(names_satisfying(&pred), ["same", "two"]);
}

#[test]
fn a_predicate_is_satisfied_only_when_every_term_is() {
    let pred = Predicate::new(vec![
        Term::new(field("a"), int(1)),
        Term::new(field("b"), int(2)),
    ]);

    assert_eq!(names_satisfying(&pred), ["differ"]);
}

#[test]
fn a_predicate_without_terms_is_satisfied_by_every_record() {
    let pred = Predicate::new(Vec::new());

    assert_eq!(names_satisfying(&pred), ["same", "differ", "two"]);
}
