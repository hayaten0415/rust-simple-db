use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::FileMgr;
use rust_simple_db::log::LogMgr;
use rust_simple_db::metadata::{MAX_NAME, TableMgr};
use rust_simple_db::query::{Scan, UpdateScan};
use rust_simple_db::record::{Layout, Schema};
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

    /// カタログを作り、渡された表も作って、コミットする。
    fn commit_tables(&self, tables: &[(&str, Schema)]) -> TableMgr {
        let tx = self.begin();
        let tm = TableMgr::new(&tx).unwrap();
        for (tblname, schema) in tables {
            tm.create_table(tblname, schema, &tx).unwrap();
        }
        tx.commit().unwrap();
        tm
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
        let table = tm.get_table_info(tblname, tx).unwrap().unwrap();
        let mut scan = table.open().unwrap();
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

    let layout = tm
        .get_table_info("student", &tx)
        .unwrap()
        .unwrap()
        .layout()
        .clone();
    assert_same_layout(&layout, &Layout::new(student()));
}

#[test]
fn creating_another_table_leaves_the_layout_of_an_existing_table_unchanged() {
    let db = TestDb::new();
    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    tm.create_table("student", &student(), &tx).unwrap();

    tm.create_table("dept", &dept(), &tx).unwrap();

    let layout = tm
        .get_table_info("student", &tx)
        .unwrap()
        .unwrap()
        .layout()
        .clone();
    assert_same_layout(&layout, &Layout::new(student()));
    let layout = tm
        .get_table_info("dept", &tx)
        .unwrap()
        .unwrap()
        .layout()
        .clone();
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
    tblcat.add_int_field("fileid");
    let layout = tm
        .get_table_info("tblcat", &tx)
        .unwrap()
        .unwrap()
        .layout()
        .clone();
    assert_same_layout(&layout, &Layout::new(tblcat));

    let mut fldcat = Schema::new();
    fldcat.add_string_field("tblname", MAX_NAME);
    fldcat.add_string_field("fldname", MAX_NAME);
    fldcat.add_int_field("type");
    fldcat.add_int_field("length");
    fldcat.add_int_field("offset");
    let layout = tm
        .get_table_info("fldcat", &tx)
        .unwrap()
        .unwrap()
        .layout()
        .clone();
    assert_same_layout(&layout, &Layout::new(fldcat));
}

#[test]
fn a_table_that_was_never_created_has_no_layout() {
    let db = TestDb::new();
    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    tm.create_table("student", &student(), &tx).unwrap();

    assert!(tm.get_table_info("dept", &tx).unwrap().is_none());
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
    let layout = tm
        .get_table_info("student", &tx)
        .unwrap()
        .unwrap()
        .layout()
        .clone();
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

    let layout = tm
        .get_table_info(&name, &tx)
        .unwrap()
        .unwrap()
        .layout()
        .clone();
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
    assert!(tm.get_table_info("t", &tx).unwrap().is_none());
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

    assert!(tm.get_table_info("wide", &tx).unwrap().is_some());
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

#[test]
fn a_committed_table_keeps_its_layout_across_a_restart() {
    let mut db = TestDb::new();
    db.commit_tables(&[("student", student())]);

    db.crash_restart_and_recover();

    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    let layout = tm
        .get_table_info("student", &tx)
        .unwrap()
        .unwrap()
        .layout()
        .clone();
    assert_same_layout(&layout, &Layout::new(student()));
}

#[test]
fn a_table_whose_creation_was_rolled_back_does_not_exist() {
    let db = TestDb::new();
    let tm = db.commit_tables(&[("dept", dept())]);
    let tx = db.begin();
    let before = catalog_rows(&tm, &tx);
    tx.commit().unwrap();

    let tx = db.begin();
    tm.create_table("student", &student(), &tx).unwrap();
    tx.rollback().unwrap();

    let tx = db.begin();
    assert!(tm.get_table_info("student", &tx).unwrap().is_none());
    assert_eq!(catalog_rows(&tm, &tx), before);
    let layout = tm
        .get_table_info("dept", &tx)
        .unwrap()
        .unwrap()
        .layout()
        .clone();
    assert_same_layout(&layout, &Layout::new(dept()));
}

/// 表の作成をコミットする途中の、どの書き込みで落ちても、リカバリ後のカタログには
/// その表が完全にあるか、まったく無いかのどちらかになる。
#[test]
fn a_crash_at_any_point_leaves_a_created_table_complete_or_absent() {
    const MAX_WRITES: usize = 100;
    let mut seen_absent = false;
    for writes_before_crash in 0..MAX_WRITES {
        let mut db = TestDb::with_pool_size(2);
        let tm = db.commit_tables(&[("dept", dept())]);
        let tx = db.begin();
        let before = catalog_rows(&tm, &tx);
        tx.commit().unwrap();
        db.fm.fail_after_writes(writes_before_crash);

        let committed = create_and_commit(&db, &tm, "student", &student()).is_ok();
        db.crash_restart_and_recover();

        let tx = db.begin();
        let tm = TableMgr::new(&tx).unwrap();
        let layout = tm
            .get_table_info("dept", &tx)
            .unwrap()
            .unwrap()
            .layout()
            .clone();
        assert_same_layout(&layout, &Layout::new(dept()));
        let found = tm.get_table_info("student", &tx).unwrap();
        if committed {
            assert_same_layout(found.unwrap().layout(), &Layout::new(student()));
            assert!(seen_absent, "no crash point was before the commit");
            return;
        }
        assert!(
            found.is_none(),
            "crash after {writes_before_crash} writes left a table that was not committed"
        );
        assert_eq!(
            catalog_rows(&tm, &tx),
            before,
            "crash after {writes_before_crash} writes left part of a table"
        );
        seen_absent = true;
    }
    panic!("the creation never succeeded");
}

fn create_and_commit(db: &TestDb, tm: &TableMgr, tblname: &str, schema: &Schema) -> io::Result<()> {
    let tx = db.try_begin()?;
    tm.create_table(tblname, schema, &tx)?;
    tx.commit()
}

#[test]
fn no_method_leaves_a_block_pinned() {
    let db = TestDb::new();
    let tx = db.begin();
    let free = tx.available_buffs();

    let tm = TableMgr::new(&tx).unwrap();
    assert_eq!(tx.available_buffs(), free, "after new");
    tm.create_table("student", &student(), &tx).unwrap();
    assert_eq!(tx.available_buffs(), free, "after create_table");
    tm.get_table_info("student", &tx).unwrap().unwrap();
    assert_eq!(tx.available_buffs(), free, "after get_layout");
    assert!(tm.get_table_info("dept", &tx).unwrap().is_none());
    assert_eq!(
        tx.available_buffs(),
        free,
        "after get_layout of a missing table"
    );
    tm.create_table("student", &dept(), &tx).unwrap_err();
    assert_eq!(tx.available_buffs(), free, "after a rejected create_table");
}

/// バッファが1つしか無いと、別のブロックを読み込むたびに、書きかけのブロックを書き出す。
/// その書き込みを、1回目から順に失敗させる。どこで失敗しても、ピンは残らず、
/// ロールバックすれば表は無かったことになる。
#[test]
fn a_create_table_that_failed_partway_leaves_no_block_pinned_and_can_be_rolled_back() {
    let mut stopped_partway = false;
    for successful_writes in 0.. {
        let db = TestDb::with_pool_size(1);
        let tm = db.commit_tables(&[("dept", dept())]);
        let tx = db.begin();
        let before = catalog_rows(&tm, &tx);
        let free = tx.available_buffs();
        db.fm.fail_after_writes(successful_writes);

        if tm.create_table("student", &student(), &tx).is_ok() {
            break;
        }

        assert_eq!(tx.available_buffs(), free, "{successful_writes} writes");
        db.fm.fail_after_writes(usize::MAX);
        // カタログを壊れた途中の状態で読むと、エラーになることもある。
        stopped_partway |= matches!(tm.get_table_info("student", &tx), Ok(Some(_)) | Err(_));
        tx.rollback().unwrap();
        let tx = db.begin();
        assert!(
            tm.get_table_info("student", &tx).unwrap().is_none(),
            "{successful_writes} writes"
        );
        assert_eq!(catalog_rows(&tm, &tx), before, "{successful_writes} writes");
    }
    assert!(
        stopped_partway,
        "no failure point left the catalog half written"
    );
}

/// 作成をまだコミットしていない表は、ほかのトランザクションから読めない。
/// 読めると、後でロールバックされる表のレイアウトを使ってしまう。
#[test]
fn a_table_being_created_cannot_be_looked_up_by_another_transaction() {
    let db = TestDb::new();
    let tm = db.commit_tables(&[]);
    let creator = db.begin();
    tm.create_table("student", &student(), &creator).unwrap();
    let other = db.begin();

    let err = tm.get_table_info("student", &other).err().unwrap();

    assert_eq!(err.kind(), ErrorKind::TimedOut);
}

/// 2つのトランザクションが、どちらも「その名前は空いている」と確かめた後では、
/// 両方が作ることはできない。確かめるときの共有ロックが、相手の挿入を止める。
#[test]
fn two_transactions_that_both_saw_a_name_free_cannot_both_create_it() {
    let db = TestDb::new();
    let tm = db.commit_tables(&[]);
    let first = db.begin();
    let second = db.begin();
    assert!(tm.get_table_info("student", &first).unwrap().is_none());
    assert!(tm.get_table_info("student", &second).unwrap().is_none());

    let err = tm.create_table("student", &student(), &first).unwrap_err();

    assert_eq!(err.kind(), ErrorKind::TimedOut);
    first.rollback().unwrap();
    tm.create_table("student", &dept(), &second).unwrap();
    second.commit().unwrap();
    let tx = db.begin();
    let layout = tm
        .get_table_info("student", &tx)
        .unwrap()
        .unwrap()
        .layout()
        .clone();
    assert_same_layout(&layout, &Layout::new(dept()));
}

/// カタログだけがあるときの、`tblcat` と `fldcat` の行の数。
const EMPTY_CATALOG: (usize, usize) = (2, 8);

#[test]
fn opening_an_existing_catalog_does_not_create_it_again() {
    let mut db = TestDb::new();
    db.commit_tables(&[]);

    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    assert_eq!(catalog_rows(&tm, &tx), EMPTY_CATALOG);
    tx.commit().unwrap();

    db.crash_restart_and_recover();
    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    assert_eq!(catalog_rows(&tm, &tx), EMPTY_CATALOG);
}

/// 取り消された後も、カタログのファイルと空のブロックは残る。
#[test]
fn a_catalog_whose_creation_was_rolled_back_is_created_by_the_next_start() {
    let db = TestDb::new();
    let tx = db.begin();
    TableMgr::new(&tx).unwrap();
    tx.rollback().unwrap();
    assert!(db.fm.length("tbl0.tbl").unwrap() > 0);

    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();

    assert_eq!(catalog_rows(&tm, &tx), EMPTY_CATALOG);
    tm.create_table("student", &student(), &tx).unwrap();
    let layout = tm
        .get_table_info("student", &tx)
        .unwrap()
        .unwrap()
        .layout()
        .clone();
    assert_same_layout(&layout, &Layout::new(student()));
}

/// 最初の起動でカタログを作っている途中の、どの書き込みで落ちても、
/// 次の起動でカタログがちょうど1組そろう。
#[test]
fn a_crash_at_any_point_of_the_first_start_is_repaired_by_the_next_start() {
    const MAX_WRITES: usize = 100;
    let mut seen_crash = false;
    for writes_before_crash in 0..MAX_WRITES {
        let mut db = TestDb::with_pool_size(2);
        db.fm.fail_after_writes(writes_before_crash);

        let committed = start(&db).is_ok();
        db.crash_restart_and_recover();

        let tx = db.begin();
        let tm = TableMgr::new(&tx).unwrap();
        assert_eq!(
            catalog_rows(&tm, &tx),
            EMPTY_CATALOG,
            "crash after {writes_before_crash} writes"
        );
        tm.create_table("student", &student(), &tx).unwrap();
        let layout = tm
            .get_table_info("student", &tx)
            .unwrap()
            .unwrap()
            .layout()
            .clone();
        assert_same_layout(&layout, &Layout::new(student()));
        tx.commit().unwrap();
        if committed {
            assert!(seen_crash, "no crash point was before the commit");
            return;
        }
        seen_crash = true;
    }
    panic!("the first start never succeeded");
}

fn start(db: &TestDb) -> io::Result<()> {
    let tx = db.try_begin()?;
    TableMgr::new(&tx)?;
    tx.commit()
}

fn insert_ints(tx: &Transaction, tm: &TableMgr, tblname: &str, values: &[i32]) {
    let table = tm.get_table_info(tblname, tx).unwrap().unwrap();
    let mut scan = table.open().unwrap();
    for value in values {
        scan.insert().unwrap();
        scan.set_int("did", *value).unwrap();
    }
}

fn ints(tx: &Transaction, tm: &TableMgr, tblname: &str) -> Vec<i32> {
    let table = tm.get_table_info(tblname, tx).unwrap().unwrap();
    let mut scan = table.open().unwrap();
    let mut found = Vec::new();
    while scan.next().unwrap() {
        found.push(scan.get_int("did").unwrap());
    }
    found
}

/// ファイルの名前が `temp` で始まると、起動のたびに一時ファイルとして消される。
/// 表の名前が、そのままファイルの名前になってはいけない。
#[test]
fn a_table_whose_name_starts_with_temp_keeps_its_records_across_a_restart() {
    let mut db = TestDb::new();
    let tm = db.commit_tables(&[("temperature", dept())]);
    let tx = db.begin();
    insert_ints(&tx, &tm, "temperature", &[1, 2, 3]);
    tx.commit().unwrap();

    db.crash_restart_and_recover();

    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    assert_eq!(ints(&tx, &tm, "temperature"), [1, 2, 3]);
}

#[test]
fn a_table_whose_name_looks_like_a_path_stays_inside_the_database_directory() {
    let db = TestDb::new();
    let tm = db.commit_tables(&[("../escape", dept())]);
    let tx = db.begin();

    insert_ints(&tx, &tm, "../escape", &[7]);

    assert_eq!(ints(&tx, &tm, "../escape"), [7]);
    let outside = db.path.parent().unwrap().join("escape.tbl");
    assert!(!outside.exists(), "created {}", outside.display());
}

fn data_files(db: &TestDb) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(&db.path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".tbl"))
        .collect();
    names.sort();
    names
}

#[test]
fn every_table_gets_a_file_of_its_own_named_by_a_number() {
    let db = TestDb::new();
    let tm = db.commit_tables(&[("dept", dept()), ("Dept", dept())]);
    let tx = db.begin();

    insert_ints(&tx, &tm, "dept", &[1]);
    insert_ints(&tx, &tm, "Dept", &[2, 3]);

    assert_eq!(ints(&tx, &tm, "dept"), [1]);
    assert_eq!(ints(&tx, &tm, "Dept"), [2, 3]);
    // tblcat、fldcat、dept、Dept の順。
    assert_eq!(
        data_files(&db),
        ["tbl0.tbl", "tbl1.tbl", "tbl4.tbl", "tbl5.tbl"]
    );
}

#[test]
fn a_file_number_used_by_a_rolled_back_table_is_never_given_to_another_table() {
    let db = TestDb::new();
    let tm = db.commit_tables(&[]);
    let tx = db.begin();
    tm.create_table("first", &dept(), &tx).unwrap();
    insert_ints(&tx, &tm, "first", &[1, 2, 3]);
    tx.rollback().unwrap();

    let tx = db.begin();
    tm.create_table("second", &dept(), &tx).unwrap();
    insert_ints(&tx, &tm, "second", &[4]);

    assert_eq!(ints(&tx, &tm, "second"), [4]);
    // tbl4 は first が使った。
    assert_eq!(
        data_files(&db),
        ["tbl0.tbl", "tbl1.tbl", "tbl4.tbl", "tbl5.tbl"]
    );
}

#[test]
fn file_numbers_continue_after_a_restart() {
    let mut db = TestDb::new();
    let tm = db.commit_tables(&[("a", dept())]);
    let tx = db.begin();
    insert_ints(&tx, &tm, "a", &[1]);
    tx.commit().unwrap();
    db.crash_restart_and_recover();

    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    tm.create_table("b", &dept(), &tx).unwrap();
    insert_ints(&tx, &tm, "b", &[2]);

    assert_eq!(ints(&tx, &tm, "a"), [1]);
    assert_eq!(ints(&tx, &tm, "b"), [2]);
}

/// カタログの作成を取り消した後も同じ TableMgr を使うと、カタログの行が無いまま表を作れる。
/// そのときも、カタログ自身のファイルは渡さない。
#[test]
fn a_table_never_gets_the_file_of_the_catalog() {
    let db = TestDb::new();
    let tx = db.begin();
    let tm = TableMgr::new(&tx).unwrap();
    tx.rollback().unwrap();

    let tx = db.begin();
    tm.create_table("a", &dept(), &tx).unwrap();
    insert_ints(&tx, &tm, "a", &[1]);

    assert_eq!(data_files(&db), ["tbl0.tbl", "tbl1.tbl", "tbl4.tbl"]);
}

/// 同時に作ろうとした2つのトランザクションが、同じファイルの番号を取ることは無い。
#[test]
fn two_transactions_creating_different_tables_cannot_both_take_the_next_file_number() {
    let db = TestDb::new();
    let tm = db.commit_tables(&[]);
    let first = db.begin();
    let second = db.begin();
    tm.create_table("a", &dept(), &first).unwrap();

    let err = tm.create_table("b", &dept(), &second).unwrap_err();

    assert_eq!(err.kind(), ErrorKind::TimedOut);
}

/// ロールバックは、文字列の長さを0に戻すが、本体のバイトは消さない。
/// 列の並びが違う表が同じファイルを使うと、そのバイトが使用中の印や値の位置に重なる。
#[test]
fn bytes_left_by_a_rolled_back_table_never_become_records_of_a_later_table() {
    let db = TestDb::new();
    let tm = db.commit_tables(&[]);
    let tx = db.begin();
    let mut first = Schema::new();
    first.add_string_field("s", 8);
    tm.create_table("first", &first, &tx).unwrap();
    let table = tm.get_table_info("first", &tx).unwrap().unwrap();
    let mut scan = table.open().unwrap();
    scan.insert().unwrap();
    // 8バイトで、整数の 1 と 42 が並んだ形になる。
    scan.set_string("s", "\0\0\0\u{1}\0\0\0*").unwrap();
    drop(scan);
    tx.rollback().unwrap();

    let tx = db.begin();
    let mut second = Schema::new();
    second.add_int_field("n");
    tm.create_table("second", &second, &tx).unwrap();
    let table = tm.get_table_info("second", &tx).unwrap().unwrap();
    let mut scan = table.open().unwrap();

    let mut found = Vec::new();
    while scan.next().unwrap() {
        found.push(scan.get_int("n").unwrap());
    }
    assert_eq!(found, [] as [i32; 0]);
}
