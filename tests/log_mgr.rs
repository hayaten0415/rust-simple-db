//! 「ディスク上にある」は、ログマネージャを捨てて開き直しても読めることで確かめる。
//! これはプロセスの異常終了に相当する。電源喪失は検証できない。

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use rust_simple_db::file::{BlockId, FileMgr, Page};
use rust_simple_db::log::LogMgr;
use tempfile::TempDir;

const BLOCK_SIZE: usize = 400;
const LOG_FILE: &str = "simpledb.log";

/// 先頭4バイトの boundary を除いた残りに、長さ4バイト付きでちょうど4件入る大きさ。
const QUARTER: usize = (BLOCK_SIZE - 4) / 4 - 4;
/// 1ページに収まる最大のレコード長(boundary 4バイト + 長さ 4バイトを除く)。
const MAX_RECORD: usize = BLOCK_SIZE - 8;

struct TestDb {
    _dir: TempDir,
    path: PathBuf,
}

impl TestDb {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("db");
        Self { _dir: dir, path }
    }

    fn file_mgr(&self) -> Arc<FileMgr> {
        Arc::new(FileMgr::new(&self.path, BLOCK_SIZE).unwrap())
    }

    fn open(&self) -> LogMgr {
        LogMgr::new(self.file_mgr(), LOG_FILE).unwrap()
    }

    fn records_on_disk(&self) -> Vec<Vec<u8>> {
        all_records(&self.open())
    }

    fn log_blocks(&self) -> i32 {
        self.file_mgr().length(LOG_FILE).unwrap()
    }

    fn read_log_block(&self, blknum: i32) -> Page {
        let mut p = Page::new(BLOCK_SIZE);
        self.file_mgr()
            .read(&BlockId::new(LOG_FILE, blknum), &mut p)
            .unwrap();
        p
    }
}

fn all_records(lm: &LogMgr) -> Vec<Vec<u8>> {
    lm.iterator().unwrap().map(|rec| rec.unwrap()).collect()
}

fn rec(tag: u8) -> Vec<u8> {
    vec![tag; QUARTER]
}

#[test]
fn the_first_record_gets_lsn_1() {
    let db = TestDb::new();
    let lm = db.open();

    assert_eq!(lm.append(&rec(1)).unwrap(), 1);
}

#[test]
fn each_append_returns_the_next_lsn() {
    let db = TestDb::new();
    let lm = db.open();

    let lsns: Vec<i32> = (0..10).map(|n| lm.append(&rec(n)).unwrap()).collect();

    assert_eq!(lsns, (1..=10).collect::<Vec<i32>>());
}

#[test]
fn a_new_log_has_no_records() {
    let db = TestDb::new();
    let lm = db.open();

    assert_eq!(all_records(&lm), Vec::<Vec<u8>>::new());
}

#[test]
fn records_are_read_back_newest_first() {
    let db = TestDb::new();
    let lm = db.open();
    lm.append(b"first").unwrap();
    lm.append(b"second").unwrap();
    lm.append(b"third").unwrap();

    assert_eq!(
        all_records(&lm),
        [b"third".to_vec(), b"second".to_vec(), b"first".to_vec()]
    );
}

#[test]
fn records_spread_over_several_blocks_are_read_back_newest_first() {
    let db = TestDb::new();
    let lm = db.open();
    for n in 1..=10 {
        lm.append(&rec(n)).unwrap(); // 4件で1ブロックが埋まるので、3ブロックにまたがる
    }

    let expected: Vec<Vec<u8>> = (1..=10).rev().map(rec).collect();
    assert_eq!(all_records(&lm), expected);
}

#[test]
fn a_zero_length_record_is_read_back_as_empty() {
    let db = TestDb::new();
    let lm = db.open();
    lm.append(b"before").unwrap();
    lm.append(b"").unwrap();
    lm.append(b"after").unwrap();

    assert_eq!(
        all_records(&lm),
        [b"after".to_vec(), b"".to_vec(), b"before".to_vec()]
    );
}

#[test]
fn a_flushed_record_is_on_disk() {
    let db = TestDb::new();
    let lm = db.open();
    let lsn = lm.append(b"kept").unwrap();

    lm.flush(lsn).unwrap();

    assert_eq!(db.records_on_disk(), [b"kept".to_vec()]);
}

#[test]
fn flushing_a_record_puts_every_earlier_record_on_disk() {
    let db = TestDb::new();
    let lm = db.open();
    lm.append(b"one").unwrap();
    lm.append(b"two").unwrap();
    let lsn = lm.append(b"three").unwrap();

    lm.flush(lsn).unwrap();

    assert_eq!(
        db.records_on_disk(),
        [b"three".to_vec(), b"two".to_vec(), b"one".to_vec()]
    );
}

#[test]
fn appending_to_a_page_with_room_does_not_write_to_disk() {
    let db = TestDb::new();
    let lm = db.open();

    lm.append(b"only in memory").unwrap();

    assert_eq!(db.records_on_disk(), Vec::<Vec<u8>>::new());
}

#[test]
fn records_in_a_page_that_filled_up_are_on_disk_without_a_flush() {
    let db = TestDb::new();
    let lm = db.open();
    for n in 1..=4 {
        lm.append(&rec(n)).unwrap();
    }

    lm.append(&rec(5)).unwrap(); // 5件目は収まらず、最初のページが書き出される

    let expected: Vec<Vec<u8>> = (1..=4).rev().map(rec).collect();
    assert_eq!(db.records_on_disk(), expected);
}

#[test]
fn creating_an_iterator_puts_all_records_on_disk() {
    let db = TestDb::new();
    let lm = db.open();
    lm.append(b"pending").unwrap();

    lm.iterator().unwrap();

    assert_eq!(db.records_on_disk(), [b"pending".to_vec()]);
}

/// ログマネージャの知らないところでブロックを書き換えておき、上書きされないことで確かめる。
#[test]
fn flushing_a_record_that_is_already_on_disk_does_not_write_again() {
    let db = TestDb::new();
    let lm = db.open();
    let lsn = lm.append(b"saved").unwrap();
    lm.flush(lsn).unwrap();
    let marker = Page::from_bytes(vec![0xEE; BLOCK_SIZE]);
    db.file_mgr()
        .write(&BlockId::new(LOG_FILE, 0), &marker)
        .unwrap();

    lm.flush(lsn).unwrap();

    assert_eq!(db.read_log_block(0), marker);
}

#[test]
fn records_appended_after_reopening_follow_the_earlier_ones() {
    let db = TestDb::new();
    {
        let lm = db.open();
        let lsn = lm.append(b"before restart").unwrap();
        lm.flush(lsn).unwrap();
    }

    let lm = db.open();
    lm.append(b"after restart").unwrap();

    assert_eq!(
        all_records(&lm),
        [b"after restart".to_vec(), b"before restart".to_vec()]
    );
}

#[test]
fn reopening_a_log_of_several_blocks_continues_from_its_last_block() {
    let db = TestDb::new();
    {
        let lm = db.open();
        for n in 1..=6 {
            lm.append(&rec(n)).unwrap(); // 2ブロック目の途中まで
        }
        lm.flush(6).unwrap();
    }

    let lm = db.open();
    lm.append(&rec(7)).unwrap();

    let expected: Vec<Vec<u8>> = (1..=7).rev().map(rec).collect();
    assert_eq!(all_records(&lm), expected);
    assert_eq!(db.log_blocks(), 2);
}

#[test]
fn reopening_does_not_add_a_block() {
    let db = TestDb::new();
    drop(db.open());

    drop(db.open());

    assert_eq!(db.log_blocks(), 1);
}

#[test]
fn a_new_log_is_one_block_whose_boundary_is_the_block_size() {
    let db = TestDb::new();

    drop(db.open());

    assert_eq!(db.log_blocks(), 1);
    assert_eq!(db.read_log_block(0).get_int(0), BLOCK_SIZE as i32);
}

#[test]
fn records_are_packed_from_the_end_of_the_block_toward_the_boundary() {
    let db = TestDb::new();
    let lm = db.open();
    lm.append(b"abc").unwrap();
    let lsn = lm.append(b"de").unwrap();
    lm.flush(lsn).unwrap();

    let block = db.read_log_block(0);

    let first = BLOCK_SIZE - (4 + 3);
    let second = first - (4 + 2);
    assert_eq!(block.get_int(0), second as i32);
    assert_eq!(block.get_bytes(second), b"de");
    assert_eq!(block.get_bytes(first), b"abc");
}

#[test]
fn a_record_that_would_overlap_the_boundary_field_goes_to_the_next_block() {
    let db = TestDb::new();
    let lm = db.open();
    let large = vec![1; MAX_RECORD - 6]; // boundary の後ろに6バイトだけ残す
    let small = vec![2; 4]; // 長さ込みで8バイト。残りの6バイトには収まらない
    lm.append(&large).unwrap();

    lm.append(&small).unwrap();

    assert_eq!(all_records(&lm), [small, large]);
    assert_eq!(db.log_blocks(), 2);
}

#[test]
fn a_record_that_exactly_fills_a_page_is_accepted() {
    let db = TestDb::new();
    let lm = db.open();
    let biggest = vec![7; MAX_RECORD];

    lm.append(&biggest).unwrap();

    assert_eq!(all_records(&lm), [biggest]);
}

#[test]
fn a_record_one_byte_too_large_for_a_page_is_rejected() {
    let db = TestDb::new();
    let lm = db.open();

    let err = lm.append(&vec![7; MAX_RECORD + 1]).unwrap_err();

    assert_eq!(err.kind(), ErrorKind::InvalidInput);
}

#[test]
fn a_rejected_record_does_not_use_up_an_lsn() {
    let db = TestDb::new();
    let lm = db.open();
    lm.append(b"one").unwrap();
    lm.append(&vec![7; MAX_RECORD + 1]).unwrap_err();

    assert_eq!(lm.append(b"two").unwrap(), 2);
}

#[test]
fn a_rejected_record_leaves_the_log_as_it_was() {
    let db = TestDb::new();
    let lm = db.open();
    lm.append(b"one").unwrap();

    lm.append(&vec![7; MAX_RECORD + 1]).unwrap_err();

    assert_eq!(all_records(&lm), [b"one".to_vec()]);
    assert_eq!(db.log_blocks(), 1);
}

#[test]
fn concurrent_appends_each_get_a_distinct_lsn() {
    const THREADS: u8 = 4;
    const PER_THREAD: u8 = 25;
    let db = TestDb::new();
    let lm = Arc::new(db.open());

    let handles: Vec<_> = (0..THREADS)
        .map(|t| {
            let lm = Arc::clone(&lm);
            thread::spawn(move || {
                (0..PER_THREAD)
                    .map(|n| lm.append(&[t, n]).unwrap())
                    .collect::<Vec<i32>>()
            })
        })
        .collect();
    let lsns: Vec<i32> = handles
        .into_iter()
        .flat_map(|h| h.join().unwrap())
        .collect();

    let distinct: HashSet<i32> = lsns.iter().copied().collect();
    let total = i32::from(THREADS) * i32::from(PER_THREAD);
    assert_eq!(distinct, (1..=total).collect());
}

#[test]
fn concurrent_appends_lose_no_record_and_keep_each_threads_order() {
    const THREADS: u8 = 4;
    const PER_THREAD: u8 = 25;
    let db = TestDb::new();
    let lm = Arc::new(db.open());

    let handles: Vec<_> = (0..THREADS)
        .map(|t| {
            let lm = Arc::clone(&lm);
            thread::spawn(move || {
                for n in 0..PER_THREAD {
                    lm.append(&[t, n]).unwrap();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }

    let mut oldest_first = all_records(&lm);
    oldest_first.reverse();
    for t in 0..THREADS {
        let from_this_thread: Vec<u8> = oldest_first
            .iter()
            .filter(|rec| rec[0] == t)
            .map(|rec| rec[1])
            .collect();
        assert_eq!(from_this_thread, (0..PER_THREAD).collect::<Vec<u8>>());
    }
}

/// ページが埋まると、今のページを書き出してから、新しいブロックを書く。
/// 2つ目の書き込みが失敗したとき、メモリ上のページだけが空に戻っていると、
/// 次の書き出しが、書き出し済みのレコードを上書きする。
#[test]
fn a_failed_move_to_a_new_block_loses_no_record() {
    let db = TestDb::new();
    let fm = db.file_mgr();
    let lm = LogMgr::new(Arc::clone(&fm), LOG_FILE).unwrap();
    for tag in 1..=4 {
        lm.append(&rec(tag)).unwrap();
    }
    fm.fail_after_writes(1);

    lm.append(&rec(5)).unwrap_err();

    fm.fail_after_writes(usize::MAX);
    lm.append(&rec(6)).unwrap();
    assert_eq!(all_records(&lm), [rec(6), rec(4), rec(3), rec(2), rec(1)]);
}
