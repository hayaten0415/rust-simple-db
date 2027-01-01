use std::io::ErrorKind;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::FileMgr;
use rust_simple_db::log::LogMgr;
use rust_simple_db::metadata::{StatInfo, StatMgr, TableInfo, TableMgr};
use rust_simple_db::record::Schema;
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
    /// バッファやロックが足りないときは、待たずにすぐ失敗する。
    fn new() -> Self {
        Self::with_lock_wait(SHORT_WAIT)
    }

    fn with_lock_wait(lock_wait: Duration) -> Self {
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
            locks: Arc::new(LockTable::with_max_wait(lock_wait)),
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

    /// カタログと空の表 `T`、`U` を作り、コミットする。
    fn commit_empty_tables(&self) -> Arc<TableMgr> {
        let tx = self.begin();
        let tm = Arc::new(TableMgr::new(&tx).unwrap());
        tm.create_table("T", &schema(), &tx).unwrap();
        tm.create_table("U", &schema(), &tx).unwrap();
        tx.commit().unwrap();
        tm
    }
}

/// 整数 `A` と、最大9バイトの文字列 `B`。スロットは21バイトで、1ブロックに19個入る。
fn schema() -> Schema {
    let mut schema = Schema::new();
    schema.add_int_field("A");
    schema.add_string_field("B", 9);
    schema
}

const PER_BLOCK: usize = 19;
/// 本と同じく、この回数を超えた呼び出しで全表を計算し直す。
const REFRESH_INTERVAL: usize = 100;

/// カタログから表を引く。読むだけなので、呼んだトランザクションには共有ロックしか残らない。
fn table(tx: &Transaction, tblname: &str) -> TableInfo {
    let tm = TableMgr::new(tx).unwrap();
    tm.get_table_info(tblname, tx).unwrap().unwrap()
}

fn insert(tx: &Transaction, tblname: &str, count: usize) {
    let mut scan = table(tx, tblname).open(tx).unwrap();
    for n in 0..count {
        scan.insert().unwrap();
        scan.set_int("A", n as i32).unwrap();
    }
}

fn stats(sm: &StatMgr, tblname: &str, tx: &Transaction) -> StatInfo {
    sm.get_stat_info(tblname, &table(tx, tblname), tx).unwrap()
}

fn records(sm: &StatMgr, tblname: &str, tx: &Transaction) -> usize {
    stats(sm, tblname, tx).records_output()
}

#[test]
fn the_statistics_of_a_table_count_its_records_and_blocks() {
    let db = TestDb::new();
    let tm = db.commit_empty_tables();
    let tx = db.begin();
    insert(&tx, "T", 2 * PER_BLOCK + 12);
    let sm = StatMgr::new(tm, &tx).unwrap();

    let si = stats(&sm, "T", &tx);

    assert_eq!(si.records_output(), 50);
    assert_eq!(si.blocks_accessed(), 3);
}

#[test]
fn the_number_of_distinct_values_is_guessed_as_one_plus_a_third_of_the_records() {
    let db = TestDb::new();
    let tm = db.commit_empty_tables();
    let tx = db.begin();
    insert(&tx, "T", 50);
    let sm = StatMgr::new(tm, &tx).unwrap();

    assert_eq!(stats(&sm, "T", &tx).distinct_values("A"), 17);
    assert_eq!(stats(&sm, "U", &tx).distinct_values("A"), 1);
}

#[test]
fn an_empty_table_has_no_records_and_the_one_block_it_was_given() {
    let db = TestDb::new();
    let tm = db.commit_empty_tables();
    let tx = db.begin();
    let sm = StatMgr::new(tm, &tx).unwrap();

    let si = stats(&sm, "T", &tx);

    assert_eq!(si.records_output(), 0);
    assert_eq!(si.blocks_accessed(), 1);
}

#[test]
fn a_block_whose_records_were_all_deleted_is_still_counted() {
    let db = TestDb::new();
    let tm = db.commit_empty_tables();
    let tx = db.begin();
    insert(&tx, "T", 2 * PER_BLOCK + 1);
    let mut scan = table(&tx, "T").open(&tx).unwrap();
    while scan.next().unwrap() {
        if scan.rid().block_number() == 2 {
            scan.delete().unwrap();
        }
    }
    drop(scan);
    let sm = StatMgr::new(tm, &tx).unwrap();

    let si = stats(&sm, "T", &tx);

    assert_eq!(si.records_output(), 2 * PER_BLOCK);
    assert_eq!(si.blocks_accessed(), 3);
}

#[test]
fn every_table_is_measured_when_the_manager_starts() {
    let db = TestDb::new();
    let tm = db.commit_empty_tables();
    let tx = db.begin();
    insert(&tx, "T", 5);
    let sm = StatMgr::new(tm, &tx).unwrap();
    insert(&tx, "T", 3);

    // 起動時の値を返す。ここで初めて数えたなら8になる。
    assert_eq!(records(&sm, "T", &tx), 5);
}

#[test]
fn a_table_created_after_the_manager_started_is_measured_when_first_asked() {
    let db = TestDb::new();
    let tm = db.commit_empty_tables();
    let tx = db.begin();
    let sm = StatMgr::new(Arc::clone(&tm), &tx).unwrap();
    tm.create_table("V", &schema(), &tx).unwrap();
    insert(&tx, "V", 7);

    assert_eq!(records(&sm, "V", &tx), 7);
}

#[test]
fn a_table_measured_when_first_asked_is_not_measured_at_the_next_call() {
    let db = TestDb::new();
    let tm = db.commit_empty_tables();
    let tx = db.begin();
    let sm = StatMgr::new(Arc::clone(&tm), &tx).unwrap();
    tm.create_table("V", &schema(), &tx).unwrap();
    insert(&tx, "V", 7);
    records(&sm, "V", &tx);
    insert(&tx, "V", 2);

    assert_eq!(records(&sm, "V", &tx), 7);
}

#[test]
fn statistics_stay_as_measured_until_the_call_after_the_hundredth() {
    let db = TestDb::new();
    let tm = db.commit_empty_tables();
    let tx = db.begin();
    insert(&tx, "T", 5);
    let sm = StatMgr::new(tm, &tx).unwrap();
    insert(&tx, "T", 3);

    for call in 1..=REFRESH_INTERVAL {
        assert_eq!(records(&sm, "T", &tx), 5, "call {call}");
    }
    assert_eq!(records(&sm, "T", &tx), 8);
}

#[test]
fn the_count_of_calls_starts_again_after_the_statistics_were_measured_again() {
    let db = TestDb::new();
    let tm = db.commit_empty_tables();
    let tx = db.begin();
    let sm = StatMgr::new(tm, &tx).unwrap();
    for _ in 0..=REFRESH_INTERVAL {
        records(&sm, "T", &tx);
    }
    insert(&tx, "T", 3);

    // 数え直した呼び出しそのものは、次の100回に入らない。
    for call in 1..=REFRESH_INTERVAL {
        assert_eq!(records(&sm, "T", &tx), 0, "call {call}");
    }
    assert_eq!(records(&sm, "T", &tx), 3);
}

#[test]
fn calls_for_any_table_count_and_every_table_is_measured_again() {
    let db = TestDb::new();
    let tm = db.commit_empty_tables();
    let tx = db.begin();
    let sm = StatMgr::new(tm, &tx).unwrap();
    insert(&tx, "T", 3);
    insert(&tx, "U", 4);

    for _ in 0..REFRESH_INTERVAL {
        records(&sm, "T", &tx);
    }
    assert_eq!(records(&sm, "U", &tx), 4);
    assert_eq!(records(&sm, "T", &tx), 3);
}

#[test]
fn no_method_leaves_a_block_pinned() {
    let db = TestDb::new();
    let tm = db.commit_empty_tables();
    let tx = db.begin();
    insert(&tx, "T", 50);
    let free = tx.available_buffs();

    let sm = StatMgr::new(Arc::clone(&tm), &tx).unwrap();
    assert_eq!(tx.available_buffs(), free, "after new");
    tm.create_table("V", &schema(), &tx).unwrap();
    stats(&sm, "V", &tx);
    assert_eq!(tx.available_buffs(), free, "after measuring one table");
    for _ in 0..REFRESH_INTERVAL {
        stats(&sm, "T", &tx);
    }
    assert_eq!(
        tx.available_buffs(),
        free,
        "after measuring every table again"
    );
}

/// 統計を読むだけのトランザクションが、表全体に共有ロックをかける。
/// 本の設計のままで、直していない。
#[test]
fn measuring_a_table_keeps_writers_out_until_the_measuring_transaction_ends() {
    let db = TestDb::new();
    let tm = db.commit_empty_tables();
    let setup = db.begin();
    let sm = StatMgr::new(Arc::clone(&tm), &setup).unwrap();
    tm.create_table("V", &schema(), &setup).unwrap();
    insert(&setup, "V", 1);
    setup.commit().unwrap();
    let planner = db.begin();
    assert_eq!(records(&sm, "V", &planner), 1);
    let writer = db.begin();

    let mut scan = table(&writer, "V").open(&writer).unwrap();
    assert_eq!(scan.insert().unwrap_err().kind(), ErrorKind::TimedOut);
    drop(scan);
    writer.rollback().unwrap();

    planner.commit().unwrap();
    let writer = db.begin();
    insert(&writer, "V", 1);
}

/// 100回を超えた呼び出しに当たったトランザクションは、聞いていない表にまで
/// 共有ロックをかける。本の設計のままで、直していない。
#[test]
fn the_call_that_measures_everything_again_keeps_writers_out_of_every_table() {
    let db = TestDb::new();
    let tm = db.commit_empty_tables();
    let setup = db.begin();
    let sm = StatMgr::new(tm, &setup).unwrap();
    setup.commit().unwrap();
    let planner = db.begin();
    for _ in 0..=REFRESH_INTERVAL {
        records(&sm, "T", &planner);
    }
    let writer = db.begin();

    let mut scan = table(&writer, "U").open(&writer).unwrap();
    assert_eq!(scan.insert().unwrap_err().kind(), ErrorKind::TimedOut);
}

#[test]
fn measuring_everything_again_that_failed_leaves_the_statistics_as_they_were() {
    let db = TestDb::new();
    let tm = db.commit_empty_tables();
    let setup = db.begin();
    let sm = StatMgr::new(tm, &setup).unwrap();
    insert(&setup, "U", 4);
    setup.commit().unwrap();
    let writer = db.begin();
    insert(&writer, "T", 1);
    let planner = db.begin();
    for _ in 0..REFRESH_INTERVAL {
        assert_eq!(records(&sm, "U", &planner), 0);
    }

    // T を数えようとして、書いているトランザクションのロックを待ち、時間切れになる。
    let err = sm
        .get_stat_info("U", &table(&planner, "U"), &planner)
        .unwrap_err();

    assert_eq!(err.kind(), ErrorKind::TimedOut);
    planner.rollback().unwrap();
    let planner = db.begin();
    assert_eq!(records(&sm, "U", &planner), 0);
}

const LONG_WAIT: Duration = Duration::from_secs(2);
/// 相手のスレッドが、ロックを待つところまで進むのを待つ時間。
const SETTLE: Duration = Duration::from_millis(300);

/// あるトランザクションが表を数える途中でロックを待っていても、
/// ほかのトランザクションは、すでに分かっている統計をすぐに受け取れる。
#[test]
fn a_transaction_waiting_for_a_lock_while_measuring_does_not_hold_up_the_others() {
    let db = TestDb::with_lock_wait(LONG_WAIT);
    let tm = db.commit_empty_tables();
    let setup = db.begin();
    let sm = StatMgr::new(Arc::clone(&tm), &setup).unwrap();
    tm.create_table("V", &schema(), &setup).unwrap();
    setup.commit().unwrap();
    let writer = db.begin();
    insert(&writer, "V", 1);

    thread::scope(|threads| {
        let waiting = threads.spawn(|| {
            let tx = db.begin();
            let result = sm.get_stat_info("V", &table(&tx, "V"), &tx);
            tx.rollback().unwrap();
            result
        });
        thread::sleep(SETTLE);
        let tx = db.begin();

        let started = Instant::now();
        assert_eq!(records(&sm, "T", &tx), 0);
        let waited = started.elapsed();

        assert!(waited < LONG_WAIT / 2, "waited {waited:?}");
        let err = waiting.join().unwrap().unwrap_err();
        assert_eq!(err.kind(), ErrorKind::TimedOut);
    });
}

/// 全部を数え直している間も、ほかのトランザクションは前の統計を受け取る。
/// 数え直しが終わるまで、統計は変わらない。
#[test]
fn while_everything_is_measured_again_the_others_get_the_statistics_from_before() {
    let db = TestDb::with_lock_wait(LONG_WAIT);
    let tm = db.commit_empty_tables();
    let setup = db.begin();
    let sm = StatMgr::new(Arc::clone(&tm), &setup).unwrap();
    tm.create_table("V", &schema(), &setup).unwrap();
    tm.create_table("W", &schema(), &setup).unwrap();
    assert_eq!(records(&sm, "W", &setup), 0);
    insert(&setup, "W", 4);
    setup.commit().unwrap();
    let writer = db.begin();
    insert(&writer, "V", 1);

    thread::scope(|threads| {
        // 数え直しは T、U、V、W の順に進み、V でロックを待つ。
        let measuring = threads.spawn(|| {
            let tx = db.begin();
            let mut result = Ok(());
            for _ in 0..REFRESH_INTERVAL {
                result = sm.get_stat_info("T", &table(&tx, "T"), &tx).map(drop);
            }
            tx.rollback().unwrap();
            result
        });
        thread::sleep(SETTLE);
        let tx = db.begin();

        let started = Instant::now();
        let found = records(&sm, "W", &tx);
        let waited = started.elapsed();

        assert!(waited < LONG_WAIT / 2, "waited {waited:?}");
        assert_eq!(found, 0);
        let err = measuring.join().unwrap().unwrap_err();
        assert_eq!(err.kind(), ErrorKind::TimedOut);
    });
}
