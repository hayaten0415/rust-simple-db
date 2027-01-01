//! 書き込みの「間」でプロセスが止まる場合を、止める位置を全部試して確かめる。
//! 1回の書き込みが途中で切れる場合は模していない。

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use rust_simple_db::buffer::BufferMgr;
use rust_simple_db::file::{BlockId, FileMgr, Page};
use rust_simple_db::log::LogMgr;
use rust_simple_db::tx::{LockTable, Transaction};
use tempfile::TempDir;

const BLOCK_SIZE: usize = 400;
const LOG_FILE: &str = "simpledb.log";
const POOL_SIZE: usize = 8;
const STRING_OFFSET: usize = 200;
const OLD_STRING: &str = "old";
const NEW_STRING: &str = "a new string, longer than the old one";
const OFFSET: usize = 80;
const OLD: i32 = 1;
const NEW: i32 = 2;
/// どの筋書きも、これより少ない書き込みで終わる。終わらなければ、止める位置の数え方が壊れている。
const MAX_WRITES: usize = 200;

struct TestDb {
    _dir: TempDir,
    path: PathBuf,
    fm: Arc<FileMgr>,
    lm: Arc<LogMgr>,
    bm: Arc<BufferMgr>,
    locks: Arc<LockTable>,
}

impl TestDb {
    /// 2つのブロックに `OLD` がコミットされた状態のデータベース。
    fn with_old_values() -> Self {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("db");
        let (fm, lm, bm) = open(&path);
        let db = Self {
            _dir: dir,
            path,
            fm,
            lm,
            bm,
            locks: Arc::new(LockTable::new()),
        };
        let mut tx = db.begin().unwrap();
        for blk in [blk_a(), blk_b()] {
            tx.pin(&blk).unwrap();
            tx.set_int(&blk, OFFSET, OLD, true).unwrap();
        }
        tx.commit().unwrap();
        db
    }

    fn begin(&self) -> io::Result<Transaction> {
        Transaction::new(
            Arc::clone(&self.fm),
            Arc::clone(&self.lm),
            Arc::clone(&self.bm),
            Arc::clone(&self.locks),
        )
    }

    fn crash_restart_and_recover(&mut self) {
        self.crash_and_restart();
        self.recover().unwrap();
    }

    /// メモリ上のログとバッファを捨て、ディスクだけを引き継いで起動し直す。リカバリはまだしない。
    fn crash_and_restart(&mut self) {
        (self.fm, self.lm, self.bm) = open(&self.path);
        self.locks = Arc::new(LockTable::new());
    }

    fn recover(&self) -> io::Result<()> {
        self.begin()?.recover()
    }

    fn values_on_disk(&self) -> (i32, i32) {
        let read = |blk: &BlockId| {
            let mut p = Page::new(BLOCK_SIZE);
            self.fm.read(blk, &mut p).unwrap();
            p.get_int(OFFSET)
        };
        (read(&blk_a()), read(&blk_b()))
    }
}

fn open(path: &PathBuf) -> (Arc<FileMgr>, Arc<LogMgr>, Arc<BufferMgr>) {
    let fm = Arc::new(FileMgr::new(path, BLOCK_SIZE).unwrap());
    let lm = Arc::new(LogMgr::new(Arc::clone(&fm), LOG_FILE).unwrap());
    let bm = Arc::new(BufferMgr::new(Arc::clone(&fm), Arc::clone(&lm), POOL_SIZE));
    (fm, lm, bm)
}

fn blk_a() -> BlockId {
    BlockId::new("testfile", 1)
}

fn blk_b() -> BlockId {
    BlockId::new("testfile", 2)
}

/// 2つのブロックを何度も書き換えてから `NEW` にしてコミットする。
/// 書き換えの回数は、ログが複数のブロックにまたがるように決めている。
fn update_both_blocks_and_commit(db: &TestDb) -> io::Result<()> {
    let mut tx = db.begin()?;
    tx.pin(&blk_a())?;
    tx.pin(&blk_b())?;
    for n in 100..130 {
        tx.set_int(&blk_a(), OFFSET, n, true)?;
        tx.set_int(&blk_b(), OFFSET, n, true)?;
    }
    tx.set_int(&blk_a(), OFFSET, NEW, true)?;
    tx.set_int(&blk_b(), OFFSET, NEW, true)?;
    tx.commit()
}

/// `change` の変更をコミットしないまま、その値がディスクへ書き出される状況を作る。
fn change_without_committing_and_get_evicted(
    db: &TestDb,
    change: impl FnOnce(&mut Transaction) -> io::Result<()>,
) -> io::Result<()> {
    let mut tx = db.begin()?;
    change(&mut tx)?;
    let mut other = db.begin()?;
    for n in 10..10 + POOL_SIZE as i32 {
        other.pin(&BlockId::new("testfile", n))?;
    }
    other.commit()
}

fn change_an_int(tx: &mut Transaction) -> io::Result<()> {
    tx.pin(&blk_a())?;
    tx.set_int(&blk_a(), OFFSET, NEW, true)?;
    tx.unpin(&blk_a());
    Ok(())
}

fn change_a_string(tx: &mut Transaction) -> io::Result<()> {
    tx.pin(&blk_b())?;
    tx.set_string(&blk_b(), STRING_OFFSET, NEW_STRING, true)?;
    tx.unpin(&blk_b());
    Ok(())
}

#[test]
fn a_crash_at_any_point_of_a_commit_leaves_all_of_its_changes_or_none() {
    let mut seen_none = false;
    for writes_before_crash in 0..MAX_WRITES {
        let mut db = TestDb::with_old_values();
        db.fm.fail_after_writes(writes_before_crash);

        let committed = update_both_blocks_and_commit(&db).is_ok();
        db.crash_restart_and_recover();

        let on_disk = db.values_on_disk();
        assert!(
            on_disk == (OLD, OLD) || on_disk == (NEW, NEW),
            "crash after {writes_before_crash} writes left {on_disk:?}"
        );
        if committed {
            assert_eq!(
                on_disk,
                (NEW, NEW),
                "commit returned, then a crash after {writes_before_crash} writes lost it"
            );
            assert!(seen_none, "no crash point was before the commit");
            return;
        }
        seen_none |= on_disk == (OLD, OLD);
    }
    panic!("the commit never succeeded");
}

fn assert_no_crash_point_leaves(change: fn(&mut Transaction) -> io::Result<()>) {
    for writes_before_crash in 0..MAX_WRITES {
        let mut db = TestDb::with_old_values();
        db.fm.fail_after_writes(writes_before_crash);

        let finished = change_without_committing_and_get_evicted(&db, change).is_ok();
        db.crash_restart_and_recover();

        assert_eq!(
            int_and_string_on_disk(&db),
            (OLD, String::new()),
            "crash after {writes_before_crash} writes left an uncommitted change"
        );
        if finished {
            return;
        }
    }
    panic!("the scenario never finished");
}

#[test]
fn a_crash_at_any_point_never_leaves_an_uncommitted_int() {
    assert_no_crash_point_leaves(change_an_int);
}

#[test]
fn a_crash_at_any_point_never_leaves_an_uncommitted_string() {
    assert_no_crash_point_leaves(change_a_string);
}

/// リカバリが戻すべき変更(2つのブロックの未コミットの `NEW`)をディスクに残す。
fn leave_uncommitted_changes_on_disk(db: &TestDb) {
    let mut tx = db.begin().unwrap();
    for blk in [blk_a(), blk_b()] {
        tx.pin(&blk).unwrap();
        tx.set_int(&blk, OFFSET, NEW + 100, true).unwrap();
        tx.set_int(&blk, OFFSET, NEW, true).unwrap();
        tx.unpin(&blk);
    }
    let mut other = db.begin().unwrap();
    for n in 10..10 + POOL_SIZE as i32 {
        other.pin(&BlockId::new("testfile", n)).unwrap();
    }
    other.commit().unwrap();
    assert_eq!(db.values_on_disk(), (NEW, NEW));
}

#[test]
fn recovery_interrupted_by_a_crash_at_any_point_can_be_run_again() {
    let mut interrupted = false;
    for writes_before_crash in 0..MAX_WRITES {
        let mut db = TestDb::with_old_values();
        leave_uncommitted_changes_on_disk(&db);
        db.crash_and_restart();
        db.fm.fail_after_writes(writes_before_crash);

        let first_recovery_finished = db.recover().is_ok();
        db.crash_restart_and_recover();

        assert_eq!(
            db.values_on_disk(),
            (OLD, OLD),
            "a crash after {writes_before_crash} writes of recovery was not repaired by a second recovery"
        );
        if first_recovery_finished {
            assert!(interrupted, "no crash point was inside the recovery");
            return;
        }
        interrupted = true;
    }
    panic!("the recovery never finished");
}

fn int_and_string_on_disk(db: &TestDb) -> (i32, String) {
    let mut p = Page::new(BLOCK_SIZE);
    db.fm.read(&blk_b(), &mut p).unwrap();
    (db.values_on_disk().0, p.get_string(STRING_OFFSET))
}

fn update_an_int_and_a_string_and_commit(db: &TestDb) -> io::Result<()> {
    let mut tx = db.begin()?;
    tx.pin(&blk_a())?;
    tx.pin(&blk_b())?;
    for n in 100..130 {
        tx.set_int(&blk_a(), OFFSET, n, true)?;
        tx.set_string(&blk_b(), STRING_OFFSET, &format!("intermediate {n}"), true)?;
    }
    tx.set_int(&blk_a(), OFFSET, NEW, true)?;
    tx.set_string(&blk_b(), STRING_OFFSET, NEW_STRING, true)?;
    tx.commit()
}

#[test]
fn a_crash_at_any_point_of_a_commit_leaves_its_int_and_string_changes_or_neither() {
    let old = (OLD, OLD_STRING.to_string());
    let new = (NEW, NEW_STRING.to_string());
    let mut seen_none = false;
    for writes_before_crash in 0..MAX_WRITES {
        let mut db = TestDb::with_old_values();
        let mut tx = db.begin().unwrap();
        tx.pin(&blk_b()).unwrap();
        tx.set_string(&blk_b(), STRING_OFFSET, OLD_STRING, true)
            .unwrap();
        tx.commit().unwrap();
        db.fm.fail_after_writes(writes_before_crash);

        let committed = update_an_int_and_a_string_and_commit(&db).is_ok();
        db.crash_restart_and_recover();

        let on_disk = int_and_string_on_disk(&db);
        assert!(
            on_disk == old || on_disk == new,
            "crash after {writes_before_crash} writes left {on_disk:?}"
        );
        if committed {
            assert_eq!(
                on_disk, new,
                "commit returned, then a crash after {writes_before_crash} writes lost it"
            );
            assert!(seen_none, "no crash point was before the commit");
            return;
        }
        seen_none |= on_disk == old;
    }
    panic!("the commit never succeeded");
}
