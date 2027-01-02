use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::FileMgr;
use rust_simple_db::log::LogMgr;
use rust_simple_db::query::{Scan, UpdateScan};
use rust_simple_db::record::{Layout, Rid, Schema, TableScan};
use rust_simple_db::tx::{LockTable, Transaction};
use tempfile::TempDir;

const BLOCK_SIZE: usize = 400;
const TABLE: &str = "T";
const FILE: &str = "T.tbl";
/// 印4 + 整数4 + 文字列(4 + 9) = 21バイト。1ブロックに19個入る。
const PER_BLOCK: usize = 19;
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
        Self::with_pool_size(8)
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

    /// コミット済みのレコードを、走査の順に全部読む。
    fn records(&self) -> Vec<(i32, String)> {
        let tx = self.begin();
        let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
        let found = remaining(&mut scan);
        drop(scan);
        tx.commit().unwrap();
        found
    }

    fn commit_records(&self, values: impl IntoIterator<Item = i32>) {
        let tx = self.begin();
        let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
        insert_all(&mut scan, values).unwrap();
        drop(scan);
        tx.commit().unwrap();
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

/// 整数 `A` と、最大9バイトの文字列 `B`。
fn layout() -> Arc<Layout> {
    let mut sch = Schema::new();
    sch.add_int_field("A");
    sch.add_string_field("B", 9);
    Arc::new(Layout::new(sch))
}

fn rec(n: i32) -> (i32, String) {
    (n, format!("rec{n}"))
}

fn recs(values: impl IntoIterator<Item = i32>) -> Vec<(i32, String)> {
    values.into_iter().map(rec).collect()
}

fn insert_all(scan: &mut TableScan, values: impl IntoIterator<Item = i32>) -> io::Result<()> {
    for n in values {
        scan.insert()?;
        scan.set_int("A", n)?;
        scan.set_string("B", &rec(n).1)?;
    }
    Ok(())
}

/// 今の位置より後ろのレコードを、最後まで読む。
fn remaining(scan: &mut TableScan) -> Vec<(i32, String)> {
    let mut found = Vec::new();
    while scan.next().unwrap() {
        found.push((scan.get_int("A").unwrap(), scan.get_string("B").unwrap()));
    }
    found
}

fn delete_where(scan: &mut TableScan, doomed: impl Fn(i32) -> bool) {
    scan.before_first().unwrap();
    while scan.next().unwrap() {
        if doomed(scan.get_int("A").unwrap()) {
            scan.delete().unwrap();
        }
    }
}

#[test]
fn a_new_table_has_one_block_and_no_records() {
    let db = TestDb::new();
    let tx = db.begin();

    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();

    assert!(!scan.next().unwrap());
    assert_eq!(tx.size(FILE).unwrap(), 1);
}

#[test]
fn records_are_inserted_across_as_many_blocks_as_they_need() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();

    insert_all(&mut scan, 0..50).unwrap();

    assert_eq!(tx.size(FILE).unwrap(), 3);
    scan.before_first().unwrap();
    assert_eq!(remaining(&mut scan), recs(0..50));
}

#[test]
fn opening_an_existing_table_starts_before_its_first_record() {
    let db = TestDb::new();
    db.commit_records(0..50);

    assert_eq!(db.records(), recs(0..50));
}

#[test]
fn a_deleted_record_is_not_returned_by_a_scan() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
    insert_all(&mut scan, 0..50).unwrap();

    delete_where(&mut scan, |a| a % 2 == 0);

    scan.before_first().unwrap();
    assert_eq!(remaining(&mut scan), recs((0..50).filter(|a| a % 2 == 1)));
}

/// 4ブロックのうち、先頭と、間の2ブロックを空にする。
#[test]
fn a_scan_continues_past_blocks_that_hold_no_records() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
    let per_block = PER_BLOCK as i32;
    insert_all(&mut scan, 0..4 * per_block).unwrap();
    assert_eq!(tx.size(FILE).unwrap(), 4);

    delete_where(&mut scan, |a| a < 3 * per_block && a != per_block - 1);

    scan.before_first().unwrap();
    let mut expected = vec![per_block - 1];
    expected.extend(3 * per_block..4 * per_block);
    assert_eq!(remaining(&mut scan), recs(expected));
}

#[test]
fn a_scan_of_a_table_whose_blocks_are_all_empty_finds_nothing() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
    insert_all(&mut scan, 0..50).unwrap();

    delete_where(&mut scan, |_| true);

    scan.before_first().unwrap();
    assert!(!scan.next().unwrap());
    assert!(!scan.next().unwrap());
}

/// 走査の前と後を同じ状態で表すと、終わった後の `next` が最後のブロックの先頭へ戻る。
#[test]
fn a_finished_scan_stays_finished() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
    insert_all(&mut scan, 0..50).unwrap();
    scan.before_first().unwrap();
    assert_eq!(remaining(&mut scan).len(), 50);

    assert!(!scan.next().unwrap());
    assert!(!scan.next().unwrap());
}

#[test]
fn a_finished_scan_can_be_restarted() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
    insert_all(&mut scan, 0..50).unwrap();
    scan.before_first().unwrap();
    remaining(&mut scan);

    scan.before_first().unwrap();

    assert_eq!(remaining(&mut scan), recs(0..50));
}

#[test]
#[should_panic(expected = "no current record")]
fn reading_after_the_last_record_panics() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
    insert_all(&mut scan, 0..3).unwrap();
    scan.before_first().unwrap();
    remaining(&mut scan);

    let _ = scan.get_int("A");
}

/// 走査を終えた位置からの挿入は、最後のブロックの空きを使う。空きがあるのにブロックを足さない。
#[test]
fn inserting_after_a_finished_scan_uses_free_slots_in_the_last_block() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
    insert_all(&mut scan, 0..50).unwrap();
    delete_where(&mut scan, |a| a == 40);
    assert!(!scan.next().unwrap());

    insert_all(&mut scan, [100]).unwrap();

    assert_eq!(scan.get_int("A").unwrap(), 100);
    assert_eq!(tx.size(FILE).unwrap(), 3);
    scan.before_first().unwrap();
    let mut expected: Vec<i32> = (0..50).collect();
    expected[40] = 100;
    assert_eq!(remaining(&mut scan), recs(expected));
}

#[test]
fn inserting_from_the_start_reuses_the_slots_of_deleted_records() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
    insert_all(&mut scan, 0..50).unwrap();
    delete_where(&mut scan, |a| a == 3 || a == 30);

    scan.before_first().unwrap();
    insert_all(&mut scan, [100, 101]).unwrap();

    assert_eq!(tx.size(FILE).unwrap(), 3);
    scan.before_first().unwrap();
    let mut expected: Vec<i32> = (0..50).collect();
    expected[3] = 100;
    expected[30] = 101;
    assert_eq!(remaining(&mut scan), recs(expected));
}

#[test]
fn a_block_is_added_only_when_every_block_is_full() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
    let per_block = PER_BLOCK as i32;

    insert_all(&mut scan, 0..2 * per_block).unwrap();
    assert_eq!(tx.size(FILE).unwrap(), 2);
    insert_all(&mut scan, [999]).unwrap();

    assert_eq!(tx.size(FILE).unwrap(), 3);
}

#[test]
fn the_current_record_can_be_updated_in_place() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
    insert_all(&mut scan, 0..50).unwrap();

    scan.before_first().unwrap();
    while scan.next().unwrap() {
        let a = scan.get_int("A").unwrap();
        if a >= 40 {
            scan.set_int("A", -a).unwrap();
            scan.set_string("B", "changed").unwrap();
        }
    }

    scan.before_first().unwrap();
    let mut expected = recs(0..40);
    expected.extend((40..50).map(|a| (-a, "changed".to_string())));
    assert_eq!(remaining(&mut scan), expected);
}

#[test]
fn every_record_has_its_own_rid_and_can_be_revisited_by_it() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
    insert_all(&mut scan, 0..50).unwrap();
    scan.before_first().unwrap();
    let mut rids = Vec::new();
    while scan.next().unwrap() {
        rids.push((scan.rid(), scan.get_int("A").unwrap()));
    }
    assert_eq!(rids[0].0, Rid::new(0, 0));
    assert_eq!(rids[PER_BLOCK].0, Rid::new(1, 0));
    assert_eq!(rids[49].0, Rid::new(2, 49 - 2 * PER_BLOCK));

    for (rid, a) in rids.iter().rev() {
        scan.move_to_rid(*rid).unwrap();
        assert_eq!(scan.get_int("A").unwrap(), *a);
        assert_eq!(scan.rid(), *rid);
    }
}

#[test]
fn a_scan_moved_to_a_rid_continues_from_there() {
    let db = TestDb::new();
    let tx = db.begin();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
    insert_all(&mut scan, 0..50).unwrap();

    scan.move_to_rid(Rid::new(1, PER_BLOCK - 1)).unwrap();

    assert_eq!(remaining(&mut scan), recs(2 * PER_BLOCK as i32..50));
}

#[test]
fn a_scan_knows_the_fields_of_its_table() {
    let db = TestDb::new();
    let tx = db.begin();
    let scan = TableScan::new(&tx, TABLE, layout()).unwrap();

    assert!(scan.has_field("A"));
    assert!(!scan.has_field("C"));
}

#[test]
#[should_panic(expected = "no current record")]
fn reading_before_the_first_record_panics() {
    let db = TestDb::new();
    let tx = db.begin();
    let scan = TableScan::new(&tx, TABLE, layout()).unwrap();

    let _ = scan.get_int("A");
}

/// 1レコードがブロックに入らない表では、空きスロットが永久に見つからず、
/// 挿入のたびにファイルが伸び続ける。
#[test]
fn a_table_whose_records_do_not_fit_in_a_block_is_refused_before_it_is_created() {
    let mut sch = Schema::new();
    sch.add_string_field("big", BLOCK_SIZE);
    let db = TestDb::new();
    let tx = db.begin();

    let err = TableScan::new(&tx, TABLE, Arc::new(Layout::new(sch)))
        .err()
        .unwrap();

    assert_eq!(err.kind(), ErrorKind::InvalidInput);
    assert_eq!(tx.size(FILE).unwrap(), 0);
}

#[test]
fn rollback_undoes_the_inserts_deletes_and_updates_of_a_scan() {
    let db = TestDb::new();
    db.commit_records(0..5);
    let tx = db.begin();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
    insert_all(&mut scan, 100..150).unwrap();
    delete_where(&mut scan, |a| a == 2 || a == 120);
    scan.before_first().unwrap();
    scan.next().unwrap();
    scan.set_int("A", -1).unwrap();
    scan.set_string("B", "changed").unwrap();
    scan.before_first().unwrap();
    insert_all(&mut scan, [777]).unwrap();
    drop(scan);

    tx.rollback().unwrap();

    assert_eq!(db.records(), recs(0..5));
}

#[test]
fn a_scan_keeps_exactly_one_block_pinned_wherever_it_moves() {
    let db = TestDb::new();
    let tx = db.begin();
    let free = tx.available_buffs();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
    assert_eq!(tx.available_buffs(), free - 1);

    insert_all(&mut scan, 0..50).unwrap();
    assert_eq!(tx.available_buffs(), free - 1);
    scan.before_first().unwrap();
    assert_eq!(tx.available_buffs(), free - 1);
    remaining(&mut scan);
    assert_eq!(tx.available_buffs(), free - 1);
    scan.move_to_rid(Rid::new(1, 0)).unwrap();
    assert_eq!(tx.available_buffs(), free - 1);
    scan.move_to_rid(Rid::new(1, 5)).unwrap();
    assert_eq!(tx.available_buffs(), free - 1);

    drop(scan);
    assert_eq!(tx.available_buffs(), free);
}

/// 次のブロックをピンする前に、今のブロックのピンを外していなければ、バッファが足りない。
#[test]
fn a_scan_moves_between_blocks_with_a_single_buffer() {
    let db = TestDb::with_pool_size(1);
    let tx = db.begin();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();

    insert_all(&mut scan, 0..50).unwrap();
    scan.before_first().unwrap();

    assert_eq!(remaining(&mut scan), recs(0..50));
}

#[test]
fn two_scans_of_one_transaction_can_be_open_at_once() {
    let db = TestDb::new();
    db.commit_records(0..3);
    let tx = db.begin();
    let mut outer = TableScan::new(&tx, TABLE, layout()).unwrap();
    let mut inner = TableScan::new(&tx, TABLE, layout()).unwrap();
    let mut pairs = 0;

    while outer.next().unwrap() {
        inner.before_first().unwrap();
        pairs += remaining(&mut inner).len();
    }

    assert_eq!(pairs, 9);
}

/// ブロックを足す書き込みが失敗した後、走査はどのブロックもピンしていない。
#[test]
fn a_scan_whose_move_to_a_new_block_failed_holds_no_pin_and_can_be_rolled_back() {
    let db = TestDb::new();
    db.commit_records(0..PER_BLOCK as i32);
    let tx = db.begin();
    let free = tx.available_buffs();
    let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
    db.fm.fail_after_writes(0);

    assert!(insert_all(&mut scan, [100]).is_err());

    assert_eq!(tx.available_buffs(), free);
    drop(scan);
    assert_eq!(tx.available_buffs(), free);
    db.fm.fail_after_writes(usize::MAX);
    tx.rollback().unwrap();
    assert_eq!(db.records(), recs(0..PER_BLOCK as i32));
}

/// 表を最後まで読んだトランザクションがいる間は、ほかのトランザクションがその表に
/// レコードを足せない。足せると、読み直したときに前には無かったレコードが現れる。
#[test]
fn a_table_scanned_to_its_end_cannot_grow_until_the_reader_finishes() {
    let db = TestDb::new();
    db.commit_records(0..PER_BLOCK as i32);
    let reader = db.begin();
    let mut reading = TableScan::new(&reader, TABLE, layout()).unwrap();
    assert_eq!(remaining(&mut reading).len(), PER_BLOCK);
    let writer = db.begin();
    let mut writing = TableScan::new(&writer, TABLE, layout()).unwrap();

    let err = insert_all(&mut writing, [100]).unwrap_err();

    assert_eq!(err.kind(), ErrorKind::TimedOut);
    drop(writing);
    writer.rollback().unwrap();
    reading.before_first().unwrap();
    assert_eq!(remaining(&mut reading), recs(0..PER_BLOCK as i32));
}

/// 複数ブロックにわたる挿入をコミットする途中の、どの書き込みで落ちても、
/// リカバリ後のレコードは挿入前のままか、全部入っているかのどちらかになる。
#[test]
fn a_crash_at_any_point_leaves_all_of_a_committed_insert_or_none_of_it() {
    const MAX_WRITES: usize = 200;
    let mut seen_none = false;
    for writes_before_crash in 0..MAX_WRITES {
        let mut db = TestDb::with_pool_size(2);
        db.commit_records(0..5);
        db.fm.fail_after_writes(writes_before_crash);

        let committed = insert_and_commit(&db, 100..150).is_ok();
        db.crash_restart_and_recover();

        let found = db.records();
        if committed {
            let mut expected = recs(0..5);
            expected.extend(recs(100..150));
            assert_eq!(found, expected, "commit returned, then lost records");
            assert!(seen_none, "no crash point was before the commit");
            return;
        }
        assert_eq!(
            found,
            recs(0..5),
            "crash after {writes_before_crash} writes left part of an insert"
        );
        seen_none = true;
    }
    panic!("the insert never succeeded");
}

fn insert_and_commit(db: &TestDb, values: impl IntoIterator<Item = i32>) -> io::Result<()> {
    let tx = db.try_begin()?;
    let mut scan = TableScan::new(&tx, TABLE, layout())?;
    insert_all(&mut scan, values)?;
    drop(scan);
    tx.commit()
}

/// `TableScan` と同じ操作を受け付ける、メモリ上の見本。スロットを1本の配列で持つ。
#[derive(Clone)]
struct Model {
    slots: Vec<Option<(i32, String)>>,
    pos: Pos,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Pos {
    /// この番号のスロットから探し始める。
    Before(usize),
    At(usize),
    After,
}

impl Model {
    fn new() -> Self {
        Self {
            slots: vec![None; PER_BLOCK],
            pos: Pos::Before(0),
        }
    }

    fn next(&mut self) -> bool {
        let start = match self.pos {
            Pos::Before(i) => i,
            Pos::At(i) => i + 1,
            Pos::After => return false,
        };
        match (start..self.slots.len()).find(|&i| self.slots[i].is_some()) {
            Some(i) => {
                self.pos = Pos::At(i);
                true
            }
            None => {
                self.pos = Pos::After;
                false
            }
        }
    }

    fn insert(&mut self, rec: (i32, String)) {
        let start = match self.pos {
            Pos::Before(i) => i,
            Pos::At(i) => i + 1,
            Pos::After => self.slots.len() - PER_BLOCK,
        };
        let free = (start..self.slots.len()).find(|&i| self.slots[i].is_none());
        let i = free.unwrap_or_else(|| {
            self.slots.extend(vec![None; PER_BLOCK]);
            self.slots.len() - PER_BLOCK
        });
        self.slots[i] = Some(rec);
        self.pos = Pos::At(i);
    }

    fn current(&self) -> Option<usize> {
        match self.pos {
            Pos::At(i) => Some(i),
            _ => None,
        }
    }

    fn records(&self) -> Vec<(i32, String)> {
        self.slots.iter().flatten().cloned().collect()
    }

    fn used(&self) -> Vec<usize> {
        (0..self.slots.len())
            .filter(|&i| self.slots[i].is_some())
            .collect()
    }

    /// ロールバックはレコードを戻すが、足したブロックは残す。
    fn rolled_back_to(&self, committed: &Model) -> Model {
        let mut slots = committed.slots.clone();
        slots.resize(self.slots.len(), None);
        Model {
            slots,
            pos: Pos::Before(0),
        }
    }
}

fn rid_of(i: usize) -> Rid {
    Rid::new((i / PER_BLOCK) as i32, i % PER_BLOCK)
}

/// 種から決まる数列。外部のcrateを足さずに、失敗を同じ種で再現できる。
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// 乱数で選んだ操作を、本物と見本の両方に行い、戻り値と位置が毎回一致することを確かめる。
/// 人が思いつく順番だけを試すテストでは、「終わった走査をもう一度進める」のような
/// 順番が抜ける。
#[test]
fn a_scan_behaves_like_a_simple_in_memory_model_for_any_sequence_of_operations() {
    for seed in 1..=6 {
        let mut rng = Rng(seed);
        let db = TestDb::new();
        let mut committed = Model::new();
        let mut history = Vec::new();

        for _ in 0..6 {
            let tx = db.begin();
            let mut scan = TableScan::new(&tx, TABLE, layout()).unwrap();
            let mut model = Model {
                pos: Pos::Before(0),
                ..committed.clone()
            };
            history.push("begin".to_string());

            for _ in 0..80 {
                let op = rng.below(10);
                let at = model.current();
                let context = |history: &[String]| format!("seed {seed}, operations {history:?}");
                match (op, at) {
                    (0..=2, _) => {
                        history.push("next".to_string());
                        assert_eq!(scan.next().unwrap(), model.next(), "{}", context(&history));
                    }
                    (3..=4, _) => {
                        let n = rng.below(1000) as i32;
                        history.push(format!("insert {n}"));
                        insert_all(&mut scan, [n]).unwrap();
                        model.insert(rec(n));
                    }
                    (5, Some(i)) if model.slots[i].is_some() => {
                        history.push("delete".to_string());
                        scan.delete().unwrap();
                        model.slots[i] = None;
                    }
                    (6, Some(i)) if model.slots[i].is_some() => {
                        let n = rng.below(1000) as i32;
                        history.push(format!("update {n}"));
                        scan.set_int("A", n).unwrap();
                        scan.set_string("B", &rec(n).1).unwrap();
                        model.slots[i] = Some(rec(n));
                    }
                    (7, _) => {
                        history.push("before_first".to_string());
                        scan.before_first().unwrap();
                        model.pos = Pos::Before(0);
                    }
                    (8, _) if !model.used().is_empty() => {
                        let used = model.used();
                        let i = used[rng.below(used.len())];
                        history.push(format!("move_to_rid {i}"));
                        scan.move_to_rid(rid_of(i)).unwrap();
                        model.pos = Pos::At(i);
                    }
                    _ => continue,
                }
                if let Some(i) = model.current() {
                    assert_eq!(scan.rid(), rid_of(i), "{}", context(&history));
                    if let Some(expected) = &model.slots[i] {
                        let found = (scan.get_int("A").unwrap(), scan.get_string("B").unwrap());
                        assert_eq!(&found, expected, "{}", context(&history));
                    }
                }
                assert_eq!(
                    tx.size(FILE).unwrap() as usize * PER_BLOCK,
                    model.slots.len(),
                    "{}",
                    context(&history)
                );
            }

            drop(scan);
            if rng.below(3) == 0 {
                history.push("rollback".to_string());
                tx.rollback().unwrap();
                committed = model.rolled_back_to(&committed);
            } else {
                history.push("commit".to_string());
                tx.commit().unwrap();
                committed = model;
            }
            assert_eq!(
                db.records(),
                committed.records(),
                "seed {seed}, operations {history:?}"
            );
        }
    }
}
