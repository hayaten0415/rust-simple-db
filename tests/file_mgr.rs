//! ここで確かめられる永続性は「開き直しても読める」ことまでで、OSのページキャッシュに
//! 残っているだけのデータでも通る。電源喪失に対する契約(`sync_data` の呼び出し)は
//! このテストでは検証できない。

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use rust_simple_db::file::{BlockId, FileMgr, Page};
use tempfile::TempDir;

const BLOCK_SIZE: usize = 400;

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

    fn open(&self) -> FileMgr {
        FileMgr::new(&self.path, BLOCK_SIZE).unwrap()
    }
}

fn page_filled_with(byte: u8) -> Page {
    Page::from_bytes(vec![byte; BLOCK_SIZE])
}

fn zero_page() -> Page {
    Page::new(BLOCK_SIZE)
}

fn read_block(fm: &FileMgr, filename: &str, blknum: i32) -> Page {
    let mut p = page_filled_with(0xDD); // 読み込みがページ全体を上書きすることも確かめる
    fm.read(&BlockId::new(filename, blknum), &mut p).unwrap();
    p
}

fn write_block(fm: &FileMgr, filename: &str, blknum: i32, p: &Page) {
    fm.write(&BlockId::new(filename, blknum), p).unwrap();
}

#[test]
fn a_written_block_reads_back_unchanged() {
    let db = TestDb::new();
    let fm = db.open();
    let mut p = zero_page();
    p.set_string(88, "abcdefghijklm");
    p.set_int(88 + Page::max_length(13), 345);

    write_block(&fm, "testfile", 2, &p);

    assert_eq!(read_block(&fm, "testfile", 2), p);
}

#[test]
fn writing_a_block_leaves_its_neighbours_unchanged() {
    let db = TestDb::new();
    let fm = db.open();
    for n in 0..3 {
        write_block(&fm, "f", n, &page_filled_with(n as u8 + 1));
    }

    write_block(&fm, "f", 1, &page_filled_with(0xEE));

    assert_eq!(read_block(&fm, "f", 0), page_filled_with(1));
    assert_eq!(read_block(&fm, "f", 2), page_filled_with(3));
}

#[test]
fn block_n_occupies_bytes_n_times_block_size_onward_in_the_file() {
    let db = TestDb::new();
    let fm = db.open();

    write_block(&fm, "f", 1, &page_filled_with(9));

    let mut expected = vec![0; BLOCK_SIZE];
    expected.extend(vec![9; BLOCK_SIZE]);
    assert_eq!(std::fs::read(db.path.join("f")).unwrap(), expected);
}

#[test]
fn the_same_block_number_in_two_files_holds_separate_data() {
    let db = TestDb::new();
    let fm = db.open();

    write_block(&fm, "a", 0, &page_filled_with(1));
    write_block(&fm, "b", 0, &page_filled_with(2));

    assert_eq!(read_block(&fm, "a", 0), page_filled_with(1));
    assert_eq!(read_block(&fm, "b", 0), page_filled_with(2));
}

#[test]
fn a_file_that_was_never_written_has_no_blocks() {
    let db = TestDb::new();
    let fm = db.open();

    assert_eq!(fm.length("f").unwrap(), 0);
}

/// 本書が "rws" でファイルを開くことから来る副作用。意図した仕様というより、引き継いだ挙動。
#[test]
fn asking_for_the_length_of_a_missing_file_creates_it_empty() {
    let db = TestDb::new();
    let fm = db.open();

    fm.length("f").unwrap();

    assert_eq!(std::fs::metadata(db.path.join("f")).unwrap().len(), 0);
}

#[test]
fn length_counts_whole_blocks() {
    let db = TestDb::new();
    let fm = db.open();

    write_block(&fm, "f", 2, &page_filled_with(9));

    assert_eq!(fm.length("f").unwrap(), 3);
}

#[test]
fn append_returns_the_block_just_past_the_end() {
    let db = TestDb::new();
    let fm = db.open();
    write_block(&fm, "f", 1, &page_filled_with(9)); // ブロック 0 と 1 が存在する

    let blk = fm.append("f").unwrap();

    assert_eq!(blk, BlockId::new("f", 2));
}

#[test]
fn append_grows_the_file_by_one_block() {
    let db = TestDb::new();
    let fm = db.open();
    write_block(&fm, "f", 1, &page_filled_with(9));

    fm.append("f").unwrap();

    assert_eq!(fm.length("f").unwrap(), 3);
}

#[test]
fn append_leaves_existing_blocks_unchanged() {
    let db = TestDb::new();
    let fm = db.open();
    write_block(&fm, "f", 0, &page_filled_with(7));

    fm.append("f").unwrap();

    assert_eq!(read_block(&fm, "f", 0), page_filled_with(7));
}

#[test]
fn a_block_past_the_end_reads_as_zeros() {
    let db = TestDb::new();
    let fm = db.open();

    assert_eq!(read_block(&fm, "f", 5), zero_page());
}

#[test]
fn reading_past_the_end_does_not_grow_the_file() {
    let db = TestDb::new();
    let fm = db.open();

    read_block(&fm, "f", 5);

    assert_eq!(fm.length("f").unwrap(), 0);
}

#[test]
fn blocks_skipped_by_a_write_past_the_end_read_as_zeros() {
    let db = TestDb::new();
    let fm = db.open();

    write_block(&fm, "f", 2, &page_filled_with(9));

    assert_eq!(read_block(&fm, "f", 0), zero_page());
    assert_eq!(read_block(&fm, "f", 1), zero_page());
}

/// ブロック1個と、その後ろに 0x55 が10バイトだけ続くファイルを置く。
fn db_with_a_trailing_partial_block() -> TestDb {
    let db = TestDb::new();
    std::fs::create_dir(&db.path).unwrap();
    std::fs::write(db.path.join("f"), vec![0x55; BLOCK_SIZE + 10]).unwrap();
    db
}

#[test]
fn a_trailing_partial_block_is_not_counted() {
    let db = db_with_a_trailing_partial_block();
    let fm = db.open();

    assert_eq!(fm.length("f").unwrap(), 1);
}

#[test]
fn a_trailing_partial_block_reads_with_its_missing_part_as_zeros() {
    let db = db_with_a_trailing_partial_block();
    let fm = db.open();
    let mut expected = vec![0; BLOCK_SIZE];
    expected[..10].fill(0x55);

    assert_eq!(read_block(&fm, "f", 1), Page::from_bytes(expected));
}

#[test]
fn append_replaces_a_trailing_partial_block_with_a_zeroed_block() {
    let db = db_with_a_trailing_partial_block();
    let fm = db.open();

    let blk = fm.append("f").unwrap();

    assert_eq!(blk, BlockId::new("f", 1));
    assert_eq!(read_block(&fm, "f", 1), zero_page());
}

#[test]
fn a_directory_that_did_not_exist_is_reported_as_new() {
    let db = TestDb::new();

    assert!(db.open().is_new());
}

#[test]
fn a_directory_that_already_existed_is_not_reported_as_new() {
    let db = TestDb::new();
    drop(db.open());

    assert!(!db.open().is_new());
}

#[test]
fn blocks_written_before_reopening_are_still_there() {
    let db = TestDb::new();
    {
        let fm = db.open();
        write_block(&fm, "f", 3, &page_filled_with(0xAB));
    }

    let fm = db.open();

    assert_eq!(fm.length("f").unwrap(), 4);
    assert_eq!(read_block(&fm, "f", 3), page_filled_with(0xAB));
}

#[test]
fn files_whose_names_start_with_temp_are_deleted_on_startup() {
    let db = TestDb::new();
    drop(db.open().append("temp1").unwrap());

    db.open();

    assert!(!db.path.join("temp1").exists());
}

#[test]
fn other_files_are_kept_on_startup() {
    let db = TestDb::new();
    {
        let fm = db.open();
        fm.append("student.tbl").unwrap();
        fm.append("attempt").unwrap(); // "temp" を含むが、先頭ではない
    }

    db.open();

    assert!(db.path.join("student.tbl").exists());
    assert!(db.path.join("attempt").exists());
}

#[test]
fn reading_a_negative_block_number_is_rejected() {
    let db = TestDb::new();
    let fm = db.open();

    let err = fm
        .read(&BlockId::new("f", -1), &mut zero_page())
        .unwrap_err();

    assert_eq!(err.kind(), ErrorKind::InvalidInput);
}

#[test]
fn writing_a_negative_block_number_is_rejected() {
    let db = TestDb::new();
    let fm = db.open();

    let err = fm.write(&BlockId::new("f", -1), &zero_page()).unwrap_err();

    assert_eq!(err.kind(), ErrorKind::InvalidInput);
}

#[test]
#[should_panic(expected = "page size must equal the block size")]
fn writing_a_page_that_is_not_block_sized_panics() {
    let db = TestDb::new();
    let fm = db.open();

    let _ = fm.write(&BlockId::new("f", 0), &Page::new(BLOCK_SIZE - 1));
}

#[test]
#[should_panic(expected = "page size must equal the block size")]
fn reading_into_a_page_that_is_not_block_sized_panics() {
    let db = TestDb::new();
    let fm = db.open();

    let _ = fm.read(&BlockId::new("f", 0), &mut Page::new(BLOCK_SIZE + 1));
}

#[test]
fn a_regular_file_cannot_be_opened_as_a_database_directory() {
    let db = TestDb::new();
    std::fs::write(&db.path, b"x").unwrap();

    let err = FileMgr::new(&db.path, BLOCK_SIZE).err().unwrap();

    assert_eq!(err.kind(), ErrorKind::NotADirectory);
}

#[test]
fn concurrent_appends_never_return_the_same_block_twice() {
    const THREADS: usize = 4;
    const PER_THREAD: usize = 25;
    let db = TestDb::new();
    let fm = Arc::new(db.open());

    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let fm = Arc::clone(&fm);
            thread::spawn(move || {
                (0..PER_THREAD)
                    .map(|_| fm.append("f").unwrap().number())
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let returned: Vec<i32> = handles
        .into_iter()
        .flat_map(|h| h.join().unwrap())
        .collect();

    let distinct: HashSet<i32> = returned.iter().copied().collect();
    assert_eq!(distinct.len(), returned.len());
}

#[test]
fn concurrent_writers_to_different_blocks_each_read_back_their_own_data() {
    const THREADS: u8 = 4;
    const ROUNDS: u8 = 20;
    let db = TestDb::new();
    let fm = Arc::new(db.open());

    let handles: Vec<_> = (0..THREADS)
        .map(|t| {
            let fm = Arc::clone(&fm);
            thread::spawn(move || {
                (0..ROUNDS).all(|round| {
                    let p = page_filled_with(t * ROUNDS + round);
                    write_block(&fm, "f", i32::from(t), &p);
                    read_block(&fm, "f", i32::from(t)) == p
                })
            })
        })
        .collect();

    for h in handles {
        assert!(h.join().unwrap());
    }
}

#[test]
fn writes_succeed_until_the_injected_limit_and_fail_from_then_on() {
    let db = TestDb::new();
    let fm = db.open();
    fm.fail_after_writes(2);

    let results: Vec<bool> = (0..4)
        .map(|n| {
            fm.write(&BlockId::new("testfile", n), &page_filled_with(1))
                .is_ok()
        })
        .collect();

    assert_eq!(results, [true, true, false, false]);
}

#[test]
fn a_write_that_fails_by_injection_leaves_the_disk_unchanged() {
    let db = TestDb::new();
    let fm = db.open();
    write_block(&fm, "testfile", 0, &page_filled_with(1));
    fm.fail_after_writes(0);

    let _ = fm.write(&BlockId::new("testfile", 0), &page_filled_with(2));

    assert_eq!(read_block(&db.open(), "testfile", 0), page_filled_with(1));
}

#[test]
fn an_append_that_fails_by_injection_does_not_grow_the_file() {
    let db = TestDb::new();
    let fm = db.open();
    fm.append("testfile").unwrap();
    fm.fail_after_writes(0);

    assert!(fm.append("testfile").is_err());

    assert_eq!(db.open().length("testfile").unwrap(), 1);
}

#[test]
fn appends_count_toward_the_injected_limit() {
    let db = TestDb::new();
    let fm = db.open();
    fm.fail_after_writes(1);
    fm.append("testfile").unwrap();

    assert!(
        fm.write(&BlockId::new("testfile", 0), &page_filled_with(1))
            .is_err()
    );
}

#[test]
fn reads_still_work_after_writes_start_failing() {
    let db = TestDb::new();
    let fm = db.open();
    write_block(&fm, "testfile", 0, &page_filled_with(1));
    fm.fail_after_writes(0);

    assert_eq!(read_block(&fm, "testfile", 0), page_filled_with(1));
}

/// ファイルの名前は、上の層が決める。データベースのディレクトリの外や、その中の
/// サブディレクトリを指す名前が届いたら、どのファイルにも触れずに断る。
#[test]
fn a_file_name_that_is_not_a_plain_name_is_rejected_without_touching_any_file() {
    let db = TestDb::new();
    let fm = db.open();

    for name in [
        "../escape",
        "sub/file",
        "/tmp/absolute",
        "..",
        ".",
        "",
        "file/",
    ] {
        let blk = BlockId::new(name, 0);
        let results = [
            fm.length(name).map(drop),
            fm.append(name).map(drop),
            fm.write(&blk, &zero_page()),
            fm.read(&blk, &mut zero_page()),
        ];
        for result in results {
            assert_eq!(
                result.unwrap_err().kind(),
                ErrorKind::InvalidInput,
                "{name:?}"
            );
        }
    }

    assert_eq!(std::fs::read_dir(&db.path).unwrap().count(), 0);
    assert_eq!(
        std::fs::read_dir(db.path.parent().unwrap())
            .unwrap()
            .count(),
        1
    );
}
