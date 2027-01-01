use std::io::ErrorKind;
use std::sync::Arc;
use std::time::Duration;

use rust_simple_db::file::BlockId;
use rust_simple_db::tx::{ConcurrencyMgr, LockTable};

const SHORT_WAIT: Duration = Duration::from_millis(50);

fn blk(blknum: i32) -> BlockId {
    BlockId::new("testfile", blknum)
}

fn two_transactions() -> (ConcurrencyMgr, ConcurrencyMgr) {
    let table = Arc::new(LockTable::with_max_wait(SHORT_WAIT));
    (
        ConcurrencyMgr::new(Arc::clone(&table)),
        ConcurrencyMgr::new(table),
    )
}

fn timed_out(result: std::io::Result<()>) -> bool {
    matches!(result, Err(e) if e.kind() == ErrorKind::TimedOut)
}

#[test]
fn two_transactions_can_share_lock_the_same_block() {
    let (mut tx1, mut tx2) = two_transactions();

    tx1.s_lock(&blk(1)).unwrap();
    tx2.s_lock(&blk(1)).unwrap();
}

#[test]
fn an_exclusive_lock_keeps_other_transactions_out() {
    let (mut tx1, mut tx2) = two_transactions();
    tx1.x_lock(&blk(1)).unwrap();

    assert!(timed_out(tx2.s_lock(&blk(1))));
    assert!(timed_out(tx2.x_lock(&blk(1))));
}

#[test]
fn a_transaction_can_upgrade_its_own_share_lock() {
    let (mut tx1, mut tx2) = two_transactions();
    tx1.s_lock(&blk(1)).unwrap();
    tx1.s_lock(&blk(1)).unwrap();

    tx1.x_lock(&blk(1)).unwrap();

    assert!(timed_out(tx2.s_lock(&blk(1))));
}

#[test]
fn a_transaction_is_not_blocked_by_its_own_exclusive_lock() {
    let (mut tx1, _tx2) = two_transactions();
    tx1.x_lock(&blk(1)).unwrap();

    tx1.s_lock(&blk(1)).unwrap();
    tx1.x_lock(&blk(1)).unwrap();
}

#[test]
fn an_upgrade_times_out_while_another_transaction_holds_a_share_lock() {
    let (mut tx1, mut tx2) = two_transactions();
    tx1.s_lock(&blk(1)).unwrap();
    tx2.s_lock(&blk(1)).unwrap();

    assert!(timed_out(tx1.x_lock(&blk(1))));
}

#[test]
fn release_gives_up_every_lock_of_the_transaction() {
    let (mut tx1, mut tx2) = two_transactions();
    tx1.s_lock(&blk(1)).unwrap();
    tx1.s_lock(&blk(1)).unwrap();
    tx1.x_lock(&blk(2)).unwrap();

    tx1.release();

    tx2.x_lock(&blk(1)).unwrap();
    tx2.x_lock(&blk(2)).unwrap();
}

#[test]
fn release_leaves_the_locks_of_other_transactions_in_place() {
    let (mut tx1, mut tx2) = two_transactions();
    tx1.s_lock(&blk(1)).unwrap();
    tx2.s_lock(&blk(1)).unwrap();

    tx1.release();

    assert!(timed_out(tx1.x_lock(&blk(1))));
}

#[test]
fn a_lock_that_timed_out_is_not_released_later() {
    let (mut tx1, mut tx2) = two_transactions();
    tx1.x_lock(&blk(1)).unwrap();
    assert!(timed_out(tx2.s_lock(&blk(1))));

    tx2.release();

    assert!(timed_out(tx2.s_lock(&blk(1))));
}

#[test]
fn an_upgrade_that_timed_out_keeps_the_share_lock_until_release() {
    let (mut tx1, mut tx2) = two_transactions();
    tx1.s_lock(&blk(1)).unwrap();
    tx2.s_lock(&blk(1)).unwrap();
    assert!(timed_out(tx1.x_lock(&blk(1))));
    assert!(timed_out(tx2.x_lock(&blk(1))));

    tx1.release();

    tx2.x_lock(&blk(1)).unwrap();
}

#[test]
fn an_upgrade_that_timed_out_is_not_treated_as_granted() {
    let (mut tx1, mut tx2) = two_transactions();
    tx1.s_lock(&blk(1)).unwrap();
    tx2.s_lock(&blk(1)).unwrap();
    assert!(timed_out(tx1.x_lock(&blk(1))));

    assert!(timed_out(tx1.x_lock(&blk(1))));
}
