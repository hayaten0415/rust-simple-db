use std::sync::Arc;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::FileMgr;
use rust_simple_db::log::LogMgr;
use rust_simple_db::query::{Constant, Expression, Predicate, Scan, SelectScan, Term, UpdateScan};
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

fn equals(fldname: &str, val: Constant) -> Predicate {
    Predicate::new(vec![Term::new(
        Expression::Field(fldname.to_string()),
        Expression::Constant(val),
    )])
}

fn students<'a>(tx: &'a Transaction) -> TableScan<'a> {
    let mut table = TableScan::new(tx, "student", student_layout()).unwrap();
    for (sid, sname) in [(1, "joe"), (2, "amy"), (3, "joe"), (4, "max")] {
        insert(&mut table, sid, sname);
    }
    table
}

#[test]
fn a_select_scan_gives_only_the_records_that_satisfy_its_predicate() {
    let db = TestDb::new();
    let tx = db.begin();

    let mut joes = SelectScan::new(students(&tx), equals("sname", string("joe")));

    assert_eq!(rows(&mut joes, &["sid"]), [[int(1)], [int(3)]]);
    assert!(joes.has_field("sname"));
    assert!(!joes.has_field("major"));
}

#[test]
fn a_select_scan_moved_before_first_gives_the_same_records_again() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut joes = SelectScan::new(students(&tx), equals("sname", string("joe")));

    let first = rows(&mut joes, &["sid"]);
    let second = rows(&mut joes, &["sid"]);

    assert_eq!(first, [[int(1)], [int(3)]]);
    assert_eq!(second, first);
}

#[test]
fn a_select_scan_over_a_select_scan_applies_both_predicates() {
    let db = TestDb::new();
    let tx = db.begin();
    let joes = SelectScan::new(students(&tx), equals("sname", string("joe")));

    let mut third_joe = SelectScan::new(joes, equals("sid", int(3)));

    assert_eq!(
        rows(&mut third_joe, &["sid", "sname"]),
        [[int(3), string("joe")]]
    );
}

#[test]
fn a_select_scan_that_nothing_satisfies_is_empty() {
    let db = TestDb::new();
    let tx = db.begin();

    let mut nobody = SelectScan::new(students(&tx), equals("sname", string("bob")));

    assert!(rows(&mut nobody, &["sid"]).is_empty());
}

/// 表を開き直して、保存されている中身を読む。
fn stored(tx: &Transaction) -> Vec<Vec<Constant>> {
    let mut table = TableScan::new(tx, "student", student_layout()).unwrap();
    rows(&mut table, &["sid", "sname"])
}

#[test]
fn a_value_set_through_a_select_scan_changes_only_the_selected_records() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut joes = SelectScan::new(students(&tx), equals("sname", string("joe")));

    joes.before_first().unwrap();
    while joes.next().unwrap() {
        let sid = joes.get_int("sid").unwrap();
        joes.set_int("sid", sid + 10).unwrap();
        joes.set_string("sname", "joseph").unwrap();
    }

    assert_eq!(
        stored(&tx),
        [
            [int(11), string("joseph")],
            [int(2), string("amy")],
            [int(13), string("joseph")],
            [int(4), string("max")],
        ]
    );
}

#[test]
fn a_delete_through_a_select_scan_removes_only_the_selected_records() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut joes = SelectScan::new(students(&tx), equals("sname", string("joe")));

    joes.before_first().unwrap();
    while joes.next().unwrap() {
        joes.delete().unwrap();
    }

    assert_eq!(
        stored(&tx),
        [[int(2), string("amy")], [int(4), string("max")]]
    );
}

#[test]
fn a_select_scan_returns_to_a_record_by_its_rid() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut joes = SelectScan::new(students(&tx), equals("sname", string("joe")));
    joes.before_first().unwrap();
    assert!(joes.next().unwrap());
    let first = joes.rid();
    assert!(joes.next().unwrap());

    joes.move_to_rid(first).unwrap();

    assert_eq!(joes.get_int("sid").unwrap(), 1);
    assert!(joes.next().unwrap());
    assert_eq!(joes.get_int("sid").unwrap(), 3);
}

#[test]
fn a_record_inserted_through_a_select_scan_is_stored_in_the_table() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut joes = SelectScan::new(students(&tx), equals("sname", string("joe")));

    insert(&mut joes, 5, "joe");

    assert_eq!(
        stored(&tx),
        [
            [int(1), string("joe")],
            [int(2), string("amy")],
            [int(3), string("joe")],
            [int(4), string("max")],
            [int(5), string("joe")],
        ]
    );
    assert_eq!(rows(&mut joes, &["sid"]), [[int(1)], [int(3)], [int(5)]]);
}

#[test]
fn a_tree_whose_shape_is_chosen_at_run_time_is_read_like_any_other_scan() {
    for (filtered, expected) in [(true, 2), (false, 4)] {
        let db = TestDb::new();
        let tx = db.begin();
        let table = students(&tx);
        let tree: Box<dyn Scan + '_> = if filtered {
            Box::new(SelectScan::new(table, equals("sname", string("joe"))))
        } else {
            Box::new(table)
        };
        let mut top = SelectScan::new(tree, Predicate::default());

        assert_eq!(rows(&mut top, &["sid"]).len(), expected);
        top.before_first().unwrap();
        assert!(top.next().unwrap());
        assert_eq!(top.get_int("sid").unwrap(), 1);
        assert_eq!(top.get_string("sname").unwrap(), "joe");
        assert!(top.has_field("sid"));
        assert!(!top.has_field("major"));
    }
}

#[test]
fn a_boxed_updatable_scan_under_a_select_scan_is_still_updatable() {
    let db = TestDb::new();
    let tx = db.begin();
    let boxed: Box<dyn UpdateScan + '_> = Box::new(students(&tx));
    let mut maxes = SelectScan::new(boxed, equals("sname", string("max")));

    maxes.before_first().unwrap();
    assert!(maxes.next().unwrap());
    let rid = maxes.rid();
    maxes.set_int("sid", 40).unwrap();
    maxes.set_string("sname", "maxine").unwrap();
    maxes.insert().unwrap();
    maxes.set_val("sid", &int(5)).unwrap();
    maxes.set_val("sname", &string("max")).unwrap();
    maxes.move_to_rid(rid).unwrap();
    assert_eq!(maxes.get_int("sid").unwrap(), 40);
    assert_eq!(maxes.get_string("sname").unwrap(), "maxine");
    maxes.delete().unwrap();

    assert_eq!(
        stored(&tx),
        [
            [int(1), string("joe")],
            [int(2), string("amy")],
            [int(3), string("joe")],
            [int(5), string("max")],
        ]
    );
}
