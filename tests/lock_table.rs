use std::io::ErrorKind;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rust_simple_db::file::BlockId;
use rust_simple_db::tx::LockTable;

const SHORT_WAIT: Duration = Duration::from_millis(50);
const LONG_WAIT: Duration = Duration::from_secs(10);
/// 待っているスレッドが、確実に待ち始めるまでの時間。
const SETTLE: Duration = Duration::from_millis(100);
/// `LONG_WAIT` の時間切れではなく、通知で起きたと言える上限。
const PROMPT: Duration = Duration::from_secs(5);

fn blk(blknum: i32) -> BlockId {
    BlockId::new("testfile", blknum)
}

fn timed_out(result: std::io::Result<()>) -> bool {
    matches!(result, Err(e) if e.kind() == ErrorKind::TimedOut)
}

/// `wait_for_lock` が、`release` を呼ぶまで待ち、呼んだらすぐに進むことを確かめる。
fn assert_waits_until(
    wait_for_lock: impl FnOnce() -> std::io::Result<()> + Send,
    release: impl FnOnce(),
) {
    let acquired = AtomicBool::new(false);
    thread::scope(|s| {
        let waiter = s.spawn(|| {
            let result = wait_for_lock();
            acquired.store(true, Ordering::SeqCst);
            result
        });
        thread::sleep(SETTLE);
        assert!(!acquired.load(Ordering::SeqCst), "did not wait");
        let released_at = Instant::now();
        release();
        waiter.join().unwrap().unwrap();
        assert!(released_at.elapsed() < PROMPT, "was not woken up");
    });
}

#[test]
fn a_block_can_be_share_locked_many_times() {
    let locks = LockTable::with_max_wait(SHORT_WAIT);

    locks.s_lock(&blk(1)).unwrap();
    locks.s_lock(&blk(1)).unwrap();
}

#[test]
fn a_share_lock_times_out_while_the_block_is_exclusively_locked() {
    let locks = LockTable::with_max_wait(SHORT_WAIT);
    locks.s_lock(&blk(1)).unwrap();
    locks.x_lock(&blk(1)).unwrap();

    assert!(timed_out(locks.s_lock(&blk(1))));
}

#[test]
fn an_upgrade_times_out_while_another_share_lock_is_held() {
    let locks = LockTable::with_max_wait(SHORT_WAIT);
    locks.s_lock(&blk(1)).unwrap();
    locks.s_lock(&blk(1)).unwrap();

    assert!(timed_out(locks.x_lock(&blk(1))));
}

#[test]
fn an_upgrade_that_timed_out_leaves_the_share_locks_in_place() {
    let locks = LockTable::with_max_wait(SHORT_WAIT);
    locks.s_lock(&blk(1)).unwrap();
    locks.s_lock(&blk(1)).unwrap();
    assert!(timed_out(locks.x_lock(&blk(1))));

    locks.s_lock(&blk(1)).unwrap();
    locks.unlock(&blk(1));
    locks.unlock(&blk(1));
    locks.x_lock(&blk(1)).unwrap();
}

#[test]
fn locks_on_different_blocks_do_not_conflict() {
    let locks = LockTable::with_max_wait(SHORT_WAIT);
    locks.s_lock(&blk(1)).unwrap();
    locks.x_lock(&blk(1)).unwrap();

    locks.s_lock(&blk(2)).unwrap();
    locks.x_lock(&blk(2)).unwrap();
}

#[test]
fn a_waiting_share_lock_is_granted_when_the_exclusive_lock_is_released() {
    let locks = LockTable::with_max_wait(LONG_WAIT);
    locks.s_lock(&blk(1)).unwrap();
    locks.x_lock(&blk(1)).unwrap();

    assert_waits_until(|| locks.s_lock(&blk(1)), || locks.unlock(&blk(1)));
}

#[test]
fn a_waiting_upgrade_is_granted_when_the_other_share_lock_is_released() {
    let locks = LockTable::with_max_wait(LONG_WAIT);
    locks.s_lock(&blk(1)).unwrap();
    locks.s_lock(&blk(1)).unwrap();

    assert_waits_until(|| locks.x_lock(&blk(1)), || locks.unlock(&blk(1)));
}

#[test]
fn an_exclusive_lock_is_gone_after_one_unlock() {
    let locks = LockTable::with_max_wait(SHORT_WAIT);
    locks.s_lock(&blk(1)).unwrap();
    locks.x_lock(&blk(1)).unwrap();

    locks.unlock(&blk(1));

    locks.s_lock(&blk(1)).unwrap();
}

#[test]
#[should_panic(expected = "not locked")]
fn unlocking_a_block_that_is_not_locked_panics() {
    let locks = LockTable::with_max_wait(SHORT_WAIT);

    locks.unlock(&blk(1));
}

#[test]
fn every_waiting_share_lock_is_granted_when_the_exclusive_lock_is_released() {
    let locks = LockTable::with_max_wait(LONG_WAIT);
    locks.s_lock(&blk(1)).unwrap();
    locks.x_lock(&blk(1)).unwrap();

    thread::scope(|s| {
        let waiters = [
            s.spawn(|| locks.s_lock(&blk(1))),
            s.spawn(|| locks.s_lock(&blk(1))),
        ];
        thread::sleep(SETTLE);
        let released_at = Instant::now();
        locks.unlock(&blk(1));
        for waiter in waiters {
            waiter.join().unwrap().unwrap();
        }
        assert!(released_at.elapsed() < PROMPT, "a waiter was not woken up");
    });
}
