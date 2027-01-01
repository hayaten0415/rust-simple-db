use std::io::ErrorKind;
use std::sync::Arc;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::{BlockId, FileMgr};
use rust_simple_db::log::LogMgr;
use rust_simple_db::record::{Layout, RecordPage, Schema};
use rust_simple_db::tx::{LockTable, Transaction};
use tempfile::TempDir;

const BLOCK_SIZE: usize = 400;
const POOL_SIZE: usize = 8;
const FILE: &str = "testfile";
const MAX_B: usize = 9;
/// 印4 + 整数4 + 文字列(4 + 9)。1ブロックに19個入り、1バイト余る。
const SLOT_SIZE: usize = 21;
const SLOTS: usize = BLOCK_SIZE / SLOT_SIZE;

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
        let bm = Arc::new(BufferMgr::new(Arc::clone(&fm), Arc::clone(&lm), POOL_SIZE));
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

    fn log_record_count(&self) -> usize {
        self.lm.iterator().unwrap().count()
    }
}

/// 整数 `A` と、最大9バイトの文字列 `B`。
fn layout() -> Arc<Layout> {
    let mut sch = Schema::new();
    sch.add_int_field("A");
    sch.add_string_field("B", MAX_B);
    let layout = Layout::new(sch);
    assert_eq!(layout.slot_size(), SLOT_SIZE);
    Arc::new(layout)
}

/// 新しいブロックを足して初期化した、空のページ。
fn new_page<'a>(tx: &'a Transaction, layout: &Arc<Layout>) -> RecordPage<'a> {
    let blk = tx.append(FILE).unwrap();
    let page = RecordPage::new(tx, blk, Arc::clone(layout)).unwrap();
    page.format().unwrap();
    page
}

fn insert(page: &RecordPage, a: i32, b: &str) -> usize {
    let slot = page.insert_after(None).unwrap().expect("the page is full");
    page.set_int(slot, "A", a).unwrap();
    page.set_string(slot, "B", b).unwrap();
    slot
}

fn used_slots(page: &RecordPage) -> Vec<usize> {
    let mut slots = Vec::new();
    let mut slot = page.next_after(None).unwrap();
    while let Some(s) = slot {
        slots.push(s);
        slot = page.next_after(Some(s)).unwrap();
    }
    slots
}

fn record(page: &RecordPage, slot: usize) -> (i32, String) {
    (
        page.get_int(slot, "A").unwrap(),
        page.get_string(slot, "B").unwrap(),
    )
}

/// ページを開き直して、使用中のレコードを全部読む。
fn records_in(db: &TestDb, blk: &BlockId) -> Vec<(usize, i32, String)> {
    let tx = db.begin();
    let page = RecordPage::new(&tx, blk.clone(), layout()).unwrap();
    let found = used_slots(&page)
        .into_iter()
        .map(|slot| {
            let (a, b) = record(&page, slot);
            (slot, a, b)
        })
        .collect();
    drop(page);
    tx.commit().unwrap();
    found
}

#[test]
fn a_formatted_page_has_no_records() {
    let db = TestDb::new();
    let tx = db.begin();

    let page = new_page(&tx, &layout());

    assert_eq!(used_slots(&page), []);
}

#[test]
fn values_written_to_a_record_are_read_back() {
    let db = TestDb::new();
    let tx = db.begin();
    let page = new_page(&tx, &layout());

    let slot = insert(&page, 42, "hello");

    assert_eq!(record(&page, slot), (42, "hello".to_string()));
}

#[test]
fn inserting_uses_the_first_empty_slot_after_the_given_one() {
    let db = TestDb::new();
    let tx = db.begin();
    let page = new_page(&tx, &layout());

    assert_eq!(page.insert_after(None).unwrap(), Some(0));
    assert_eq!(page.insert_after(None).unwrap(), Some(1));
    assert_eq!(page.insert_after(Some(4)).unwrap(), Some(5));

    assert_eq!(used_slots(&page), [0, 1, 5]);
}

/// どのスロットも最大長の文字列で埋めてから全部読み直す。位置の計算が1バイトでも
/// ずれていれば、隣のスロットかフィールドの値が変わる。
#[test]
fn filling_every_slot_to_its_maximum_leaves_every_other_slot_intact() {
    let db = TestDb::new();
    let tx = db.begin();
    let page = new_page(&tx, &layout());
    let b_of = |slot: usize| format!("{slot:0width$}", width = MAX_B);

    for slot in 0..SLOTS {
        assert_eq!(page.insert_after(None).unwrap(), Some(slot));
    }
    for slot in (0..SLOTS).rev() {
        page.set_string(slot, "B", &b_of(slot)).unwrap();
        page.set_int(slot, "A", -(slot as i32) - 1).unwrap();
    }

    for slot in 0..SLOTS {
        assert_eq!(record(&page, slot), (-(slot as i32) - 1, b_of(slot)));
    }
    assert_eq!(used_slots(&page), (0..SLOTS).collect::<Vec<_>>());
}

#[test]
fn a_full_page_accepts_no_more_records() {
    let db = TestDb::new();
    let tx = db.begin();
    let page = new_page(&tx, &layout());
    for _ in 0..SLOTS {
        page.insert_after(None).unwrap().unwrap();
    }

    assert_eq!(page.insert_after(None).unwrap(), None);
    assert_eq!(page.next_after(Some(SLOTS - 1)).unwrap(), None);
}

/// スロットがブロックをちょうど割り切る配置。最後のスロットはブロックの最後のバイトで終わる。
#[test]
fn the_last_slot_can_end_exactly_at_the_end_of_the_block() {
    let mut sch = Schema::new();
    sch.add_int_field("A");
    let layout = Arc::new(Layout::new(sch));
    assert_eq!(BLOCK_SIZE % layout.slot_size(), 0);
    let last = BLOCK_SIZE / layout.slot_size() - 1;
    let db = TestDb::new();
    let tx = db.begin();
    let page = new_page(&tx, &layout);

    assert_eq!(page.insert_after(Some(last - 1)).unwrap(), Some(last));
    page.set_int(last, "A", i32::MIN).unwrap();

    assert_eq!(page.get_int(last, "A").unwrap(), i32::MIN);
    assert_eq!(page.insert_after(Some(last)).unwrap(), None);
}

#[test]
fn a_page_whose_layout_is_larger_than_a_block_has_no_slots() {
    let mut sch = Schema::new();
    sch.add_string_field("big", BLOCK_SIZE);
    let layout = Arc::new(Layout::new(sch));
    let db = TestDb::new();
    let tx = db.begin();
    let page = new_page(&tx, &layout);

    assert_eq!(page.insert_after(None).unwrap(), None);
    assert_eq!(page.next_after(None).unwrap(), None);
}

#[test]
#[should_panic(expected = "outside the block")]
fn using_a_slot_past_the_end_of_the_block_panics() {
    let db = TestDb::new();
    let tx = db.begin();
    let page = new_page(&tx, &layout());

    let _ = page.get_int(SLOTS, "A");
}

#[test]
fn a_string_of_exactly_the_maximum_length_is_stored() {
    let db = TestDb::new();
    let tx = db.begin();
    let page = new_page(&tx, &layout());
    let slot = insert(&page, 1, "");

    page.set_string(slot, "B", "123456789").unwrap();

    assert_eq!(record(&page, slot), (1, "123456789".to_string()));
}

/// 長すぎる文字列をそのまま書くと、次のスロットの印と値を上書きする。
#[test]
fn a_string_longer_than_the_field_is_rejected_and_changes_nothing() {
    let db = TestDb::new();
    let tx = db.begin();
    let page = new_page(&tx, &layout());
    let slot = insert(&page, 1, "before");
    let next = insert(&page, 2, "neighbour");
    let logged = db.log_record_count();

    let err = page.set_string(slot, "B", "1234567890").unwrap_err();

    assert_eq!(err.kind(), ErrorKind::InvalidInput);
    assert_eq!(record(&page, slot), (1, "before".to_string()));
    assert_eq!(record(&page, next), (2, "neighbour".to_string()));
    assert_eq!(used_slots(&page), [slot, next]);
    assert_eq!(db.log_record_count(), logged);
}

/// 長さはバイト数で数える。3バイトの文字が4つで12バイトになり、9バイトの欄に入らない。
#[test]
fn the_length_limit_counts_bytes_not_characters() {
    let db = TestDb::new();
    let tx = db.begin();
    let page = new_page(&tx, &layout());
    let slot = insert(&page, 1, "");

    page.set_string(slot, "B", "あいう").unwrap();
    let err = page.set_string(slot, "B", "あいうえ").unwrap_err();

    assert_eq!(err.kind(), ErrorKind::InvalidInput);
    assert_eq!(page.get_string(slot, "B").unwrap(), "あいう");
}

#[test]
#[should_panic(expected = "is not an integer")]
fn writing_an_integer_to_a_string_field_panics() {
    let db = TestDb::new();
    let tx = db.begin();
    let page = new_page(&tx, &layout());
    let slot = insert(&page, 1, "b");

    let _ = page.set_int(slot, "B", 7);
}

#[test]
fn a_deleted_record_is_skipped_and_its_slot_is_reused() {
    let db = TestDb::new();
    let tx = db.begin();
    let page = new_page(&tx, &layout());
    for n in 0..3 {
        insert(&page, n, "x");
    }

    page.delete(1).unwrap();

    assert_eq!(used_slots(&page), [0, 2]);
    assert_eq!(page.insert_after(None).unwrap(), Some(1));
}

#[test]
fn formatting_writes_no_log_records() {
    let db = TestDb::new();
    let tx = db.begin();
    let blk = tx.append(FILE).unwrap();
    let page = RecordPage::new(&tx, blk, layout()).unwrap();
    let logged = db.log_record_count();

    page.format().unwrap();

    assert_eq!(db.log_record_count(), logged);
}

#[test]
fn formatting_clears_whatever_the_block_held() {
    let db = TestDb::new();
    let tx = db.begin();
    let page = new_page(&tx, &layout());
    for n in 0..SLOTS {
        insert(&page, n as i32 + 1, "garbage");
    }

    page.format().unwrap();

    assert_eq!(used_slots(&page), []);
    for slot in 0..SLOTS {
        assert_eq!(record(&page, slot), (0, String::new()));
    }
}

/// 戻した後に残るレコードを、ページを開き直して確かめる。
fn committed_page_with_one_record(db: &TestDb) -> BlockId {
    let tx = db.begin();
    let page = new_page(&tx, &layout());
    insert(&page, 1, "committed");
    let blk = page.block().clone();
    drop(page);
    tx.commit().unwrap();
    blk
}

#[test]
fn rollback_removes_an_inserted_record() {
    let db = TestDb::new();
    let blk = committed_page_with_one_record(&db);
    let tx = db.begin();
    let page = RecordPage::new(&tx, blk.clone(), layout()).unwrap();
    insert(&page, 2, "inserted");
    drop(page);

    tx.rollback().unwrap();

    assert_eq!(records_in(&db, &blk), [(0, 1, "committed".to_string())]);
}

#[test]
fn rollback_brings_back_a_deleted_record_with_its_values() {
    let db = TestDb::new();
    let blk = committed_page_with_one_record(&db);
    let tx = db.begin();
    let page = RecordPage::new(&tx, blk.clone(), layout()).unwrap();
    page.delete(0).unwrap();
    drop(page);

    tx.rollback().unwrap();

    assert_eq!(records_in(&db, &blk), [(0, 1, "committed".to_string())]);
}

#[test]
fn rollback_restores_the_values_of_an_updated_record() {
    let db = TestDb::new();
    let blk = committed_page_with_one_record(&db);
    let tx = db.begin();
    let page = RecordPage::new(&tx, blk.clone(), layout()).unwrap();
    page.set_int(0, "A", 99).unwrap();
    page.set_string(0, "B", "updated").unwrap();
    drop(page);

    tx.rollback().unwrap();

    assert_eq!(records_in(&db, &blk), [(0, 1, "committed".to_string())]);
}

/// 削除したスロットに別のレコードを入れてから戻す。印と値の両方が、元の順番どおりに戻る。
#[test]
fn rollback_undoes_a_delete_followed_by_a_reuse_of_the_slot() {
    let db = TestDb::new();
    let blk = committed_page_with_one_record(&db);
    let tx = db.begin();
    let page = RecordPage::new(&tx, blk.clone(), layout()).unwrap();
    page.delete(0).unwrap();
    assert_eq!(insert(&page, 7, "reused"), 0);
    drop(page);

    tx.rollback().unwrap();

    assert_eq!(records_in(&db, &blk), [(0, 1, "committed".to_string())]);
}

#[test]
fn a_page_pins_its_block_until_it_is_dropped() {
    let db = TestDb::new();
    let tx = db.begin();
    let blk = tx.append(FILE).unwrap();
    let free = tx.available_buffs();

    let page = RecordPage::new(&tx, blk, layout()).unwrap();
    assert_eq!(tx.available_buffs(), free - 1);
    drop(page);

    assert_eq!(tx.available_buffs(), free);
}

#[test]
fn two_pages_on_one_block_keep_it_pinned_until_both_are_dropped() {
    let db = TestDb::new();
    let tx = db.begin();
    let blk = tx.append(FILE).unwrap();
    let free = tx.available_buffs();
    let first = RecordPage::new(&tx, blk.clone(), layout()).unwrap();
    let second = RecordPage::new(&tx, blk, layout()).unwrap();

    drop(first);
    assert_eq!(tx.available_buffs(), free - 1);
    second.format().unwrap();
    drop(second);

    assert_eq!(tx.available_buffs(), free);
}

#[test]
fn a_page_that_could_not_pin_its_block_leaves_no_pin_behind() {
    let db = TestDb::new();
    let tx = db.begin();
    let blk = tx.append(FILE).unwrap();
    let free = tx.available_buffs();
    let unreadable = BlockId::new("nonexistent/dir/file", 0);

    assert!(RecordPage::new(&tx, unreadable, layout()).is_err());

    assert_eq!(tx.available_buffs(), free);
    drop(RecordPage::new(&tx, blk, layout()).unwrap());
    assert_eq!(tx.available_buffs(), free);
}
