use std::sync::Arc;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::FileMgr;
use rust_simple_db::log::LogMgr;
use rust_simple_db::query::{Constant, ProductScan, Scan, UpdateScan};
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

fn int(n: i32) -> Constant {
    Constant::Int(n)
}

fn rows(scan: &mut impl Scan, fields: &[&str]) -> Vec<Vec<Constant>> {
    let mut found = Vec::new();
    scan.before_first().unwrap();
    while scan.next().unwrap() {
        found.push(fields.iter().map(|f| scan.get_val(f).unwrap()).collect());
    }
    found
}

/// 整数のフィールド `fldname` を1つ持つ表を作り、`vals` を入れる。
fn numbers<'a>(tx: &'a Transaction, fldname: &str, vals: &[i32]) -> TableScan<'a> {
    let mut schema = Schema::new();
    schema.add_int_field(fldname);
    let mut table = TableScan::new(tx, fldname, Arc::new(Layout::new(schema))).unwrap();
    for val in vals {
        table.insert().unwrap();
        table.set_int(fldname, *val).unwrap();
    }
    table.before_first().unwrap();
    table
}

#[test]
fn a_product_scan_gives_every_pair_of_a_left_record_and_a_right_record() {
    let db = TestDb::new();
    let tx = db.begin();

    let mut pairs = ProductScan::new(numbers(&tx, "a", &[1, 2]), numbers(&tx, "b", &[7, 8, 9]));

    assert_eq!(
        rows(&mut pairs, &["a", "b"]),
        [
            [int(1), int(7)],
            [int(1), int(8)],
            [int(1), int(9)],
            [int(2), int(7)],
            [int(2), int(8)],
            [int(2), int(9)],
        ]
    );
}

#[test]
fn a_product_scan_with_an_empty_left_side_has_no_records() {
    let db = TestDb::new();
    let tx = db.begin();

    let mut pairs = ProductScan::new(numbers(&tx, "a", &[]), numbers(&tx, "b", &[7, 8]));

    pairs.before_first().unwrap();
    assert!(!pairs.next().unwrap());
    assert!(!pairs.next().unwrap());
}

#[test]
fn a_product_scan_with_an_empty_right_side_has_no_records() {
    let db = TestDb::new();
    let tx = db.begin();

    let mut pairs = ProductScan::new(numbers(&tx, "a", &[1, 2]), numbers(&tx, "b", &[]));

    pairs.before_first().unwrap();
    assert!(!pairs.next().unwrap());
}

#[test]
fn a_product_scan_that_reached_its_end_stays_at_the_end() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut pairs = ProductScan::new(numbers(&tx, "a", &[1]), numbers(&tx, "b", &[7]));
    pairs.before_first().unwrap();
    assert!(pairs.next().unwrap());
    assert!(!pairs.next().unwrap());

    assert!(!pairs.next().unwrap());
}

#[test]
fn a_product_scan_moved_before_first_gives_the_same_pairs_again() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut pairs = ProductScan::new(numbers(&tx, "a", &[1, 2]), numbers(&tx, "b", &[7, 8]));

    let first = rows(&mut pairs, &["a", "b"]);
    let second = rows(&mut pairs, &["a", "b"]);

    assert_eq!(first.len(), 4);
    assert_eq!(second, first);
}

#[test]
fn a_product_scan_has_the_fields_of_both_sides_and_reads_each_from_its_side() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut pairs = ProductScan::new(numbers(&tx, "a", &[1]), numbers(&tx, "b", &[7]));
    pairs.before_first().unwrap();
    assert!(pairs.next().unwrap());

    assert!(pairs.has_field("a"));
    assert!(pairs.has_field("b"));
    assert!(!pairs.has_field("c"));
    assert_eq!(pairs.get_int("a").unwrap(), 1);
    assert_eq!(pairs.get_int("b").unwrap(), 7);
}
