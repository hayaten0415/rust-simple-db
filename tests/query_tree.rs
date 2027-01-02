use std::cell::Cell;
use std::io;
use std::sync::Arc;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::FileMgr;
use rust_simple_db::log::LogMgr;
use rust_simple_db::query::{
    Constant, Expression, Predicate, ProductScan, ProjectScan, Scan, SelectScan, Term, UpdateScan,
};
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

/// 整数のフィールドだけを持つ表を作り、`rows` を入れて、先頭に戻す。
fn table<'a>(tx: &'a Transaction, name: &str, fields: &[&str], rows: &[Vec<i32>]) -> TableScan<'a> {
    let mut schema = Schema::new();
    for field in fields {
        schema.add_int_field(field);
    }
    let mut table = TableScan::new(tx, name, Arc::new(Layout::new(schema))).unwrap();
    for row in rows {
        table.insert().unwrap();
        for (field, val) in fields.iter().zip(row) {
            table.set_int(field, *val).unwrap();
        }
    }
    table.before_first().unwrap();
    table
}

fn same(lhs: &str, rhs: &str) -> Predicate {
    Predicate::new(vec![Term::new(
        Expression::Field(lhs.to_string()),
        Expression::Field(rhs.to_string()),
    )])
}

fn is(fldname: &str, val: i32) -> Predicate {
    Predicate::new(vec![Term::new(
        Expression::Field(fldname.to_string()),
        Expression::Constant(Constant::Int(val)),
    )])
}

fn read(scan: &mut impl Scan, fields: &[&str]) -> Vec<Vec<i32>> {
    let mut found = Vec::new();
    scan.before_first().unwrap();
    while scan.next().unwrap() {
        found.push(fields.iter().map(|f| scan.get_int(f).unwrap()).collect());
    }
    found
}

/// 下のスキャンが何回進められ、何回先頭に戻されたかを数える。
struct Counting<'c, S> {
    scan: S,
    nexts: &'c Cell<usize>,
    rewinds: &'c Cell<usize>,
}

impl<S: Scan> Scan for Counting<'_, S> {
    fn before_first(&mut self) -> io::Result<()> {
        self.rewinds.set(self.rewinds.get() + 1);
        self.scan.before_first()
    }

    fn next(&mut self) -> io::Result<bool> {
        self.nexts.set(self.nexts.get() + 1);
        self.scan.next()
    }

    fn get_int(&self, fldname: &str) -> io::Result<i32> {
        self.scan.get_int(fldname)
    }

    fn get_string(&self, fldname: &str) -> io::Result<String> {
        self.scan.get_string(fldname)
    }

    fn get_val(&self, fldname: &str) -> io::Result<Constant> {
        self.scan.get_val(fldname)
    }

    fn has_field(&self, fldname: &str) -> bool {
        self.scan.has_field(fldname)
    }
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    /// 0件から5件。値を3通りに絞って、一致する組と空の結果の両方が出るようにする。
    fn rows(&mut self) -> Vec<Vec<i32>> {
        (0..self.below(6))
            .map(|_| vec![self.below(100) as i32, self.below(3) as i32])
            .collect()
    }
}

/// 3つの演算を重ねた木の結果が、二重のループで作った見本と一致する。
/// 空の表や、一致する組が無い場合は、人が選ぶ例では抜けやすい。
#[test]
fn a_tree_of_project_select_and_product_gives_what_nested_loops_give() {
    for seed in 1..=40 {
        let mut rng = Rng(seed);
        let (left, right) = (rng.rows(), rng.rows());
        let mut expected = Vec::new();
        for l in &left {
            for r in &right {
                if l[1] == r[1] {
                    expected.push(vec![l[0], r[0]]);
                }
            }
        }

        let db = TestDb::new();
        let tx = db.begin();
        let product = ProductScan::new(
            table(&tx, "l", &["a", "k"], &left),
            table(&tx, "r", &["b", "j"], &right),
        );
        let selected = SelectScan::new(product, same("k", "j"));
        let mut tree = ProjectScan::new(selected, vec!["a".to_string(), "b".to_string()]);

        let context = format!("seed {seed}, left {left:?}, right {right:?}");
        assert_eq!(read(&mut tree, &["a", "b"]), expected, "{context}");
        assert!(!tree.next().unwrap(), "{context}");
        assert_eq!(read(&mut tree, &["a", "b"]), expected, "again, {context}");
    }
}

#[test]
fn a_product_scan_reads_its_right_side_once_for_each_left_record() {
    let db = TestDb::new();
    let tx = db.begin();
    let (nexts, rewinds) = (Cell::new(0), Cell::new(0));
    let right = Counting {
        scan: table(&tx, "r", &["b"], &[vec![7], vec![8]]),
        nexts: &nexts,
        rewinds: &rewinds,
    };
    let left = table(&tx, "l", &["a"], &[vec![1], vec![2], vec![3]]);
    let mut pairs = ProductScan::new(left, right);

    assert_eq!(read(&mut pairs, &["a", "b"]).len(), 6);

    assert_eq!(rewinds.get(), 3);
    assert_eq!(nexts.get(), 3 * (2 + 1));
}

#[test]
fn a_select_scan_reads_the_scan_below_it_only_as_far_as_it_was_asked() {
    let db = TestDb::new();
    let tx = db.begin();
    let (nexts, rewinds) = (Cell::new(0), Cell::new(0));
    let below = Counting {
        scan: table(&tx, "t", &["a"], &[vec![5], vec![6], vec![5], vec![5]]),
        nexts: &nexts,
        rewinds: &rewinds,
    };
    let mut sixes = SelectScan::new(below, is("a", 6));

    sixes.before_first().unwrap();
    assert!(sixes.next().unwrap());
    assert_eq!(nexts.get(), 2);

    assert!(!sixes.next().unwrap());
    assert_eq!(nexts.get(), 5);
}

#[test]
fn a_product_scan_with_an_empty_right_side_stops_after_one_left_record() {
    let db = TestDb::new();
    let tx = db.begin();
    let (nexts, rewinds) = (Cell::new(0), Cell::new(0));
    let left = Counting {
        scan: table(&tx, "l", &["a"], &[vec![1], vec![2], vec![3]]),
        nexts: &nexts,
        rewinds: &rewinds,
    };
    let mut pairs = ProductScan::new(left, table(&tx, "r", &["b"], &[]));

    pairs.before_first().unwrap();
    assert!(!pairs.next().unwrap());
    assert!(!pairs.next().unwrap());

    assert_eq!(nexts.get(), 1);
}

/// 結合の典型的な形。どちらの表も複数のブロックにまたがる。
#[test]
fn a_join_over_tables_spanning_several_blocks_pins_one_buffer_per_table_and_frees_them() {
    let left: Vec<Vec<i32>> = (0..70).map(|i| vec![i, i % 7]).collect();
    let right: Vec<Vec<i32>> = (0..70).map(|i| vec![1000 + i, i % 5]).collect();
    let mut expected = Vec::new();
    for l in &left {
        for r in &right {
            if l[1] == r[1] {
                expected.push(vec![l[0], r[0]]);
            }
        }
    }
    let db = TestDb::new();
    let tx = db.begin();
    let (left, right) = (
        table(&tx, "l", &["a", "k"], &left),
        table(&tx, "r", &["b", "j"], &right),
    );
    assert!(left.block_count().unwrap() > 1);
    assert!(right.block_count().unwrap() > 1);
    let product = ProductScan::new(left, right);
    let selected = SelectScan::new(product, same("k", "j"));
    let mut join = ProjectScan::new(selected, vec!["a".to_string(), "b".to_string()]);

    assert_eq!(read(&mut join, &["a", "b"]), expected);
    assert_eq!(read(&mut join, &["a", "b"]), expected);
    assert_eq!(db.bm.available(), 8 - 2);

    drop(join);
    assert_eq!(db.bm.available(), 8);
}
