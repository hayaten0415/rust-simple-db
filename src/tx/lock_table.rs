use std::collections::HashMap;
use std::io;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::file::BlockId;

const DEFAULT_MAX_WAIT: Duration = Duration::from_secs(10);

enum Lock {
    Shared(u32),
    Exclusive,
}

/// 誰がロックを持っているかは覚えない。持っているロックだけを解除するのは、呼ぶ側の責任である。
pub struct LockTable {
    locks: Mutex<HashMap<BlockId, Lock>>,
    released: Condvar,
    max_wait: Duration,
}

impl LockTable {
    pub fn new() -> Self {
        Self::with_max_wait(DEFAULT_MAX_WAIT)
    }

    pub fn with_max_wait(max_wait: Duration) -> Self {
        Self {
            locks: Mutex::new(HashMap::new()),
            released: Condvar::new(),
            max_wait,
        }
    }

    pub fn s_lock(&self, blk: &BlockId) -> io::Result<()> {
        let mut locks = self.wait_while(|locks| matches!(locks.get(blk), Some(Lock::Exclusive)))?;
        let sharers = match locks.get(blk) {
            Some(Lock::Shared(n)) => *n,
            _ => 0,
        };
        locks.insert(blk.clone(), Lock::Shared(sharers + 1));
        Ok(())
    }

    /// 呼ぶ側は、先にこのブロックの共有ロックを取っていなければならない。
    /// その1つだけが残るまで待ち、それを排他ロックに置き換える。
    pub fn x_lock(&self, blk: &BlockId) -> io::Result<()> {
        let mut locks =
            self.wait_while(|locks| matches!(locks.get(blk), Some(Lock::Shared(n)) if *n > 1))?;
        locks.insert(blk.clone(), Lock::Exclusive);
        Ok(())
    }

    pub fn unlock(&self, blk: &BlockId) {
        let mut locks = self.lock_table();
        match locks.get(blk) {
            Some(Lock::Shared(n)) if *n > 1 => {
                let remaining = n - 1;
                locks.insert(blk.clone(), Lock::Shared(remaining));
            }
            Some(_) => {
                locks.remove(blk);
            }
            None => panic!("unlock of a block that is not locked"),
        }
        // 共有ロックが1つに減っただけでも、排他ロックへの昇格を待つスレッドは進める。
        self.released.notify_all();
    }

    fn wait_while(
        &self,
        conflicts: impl Fn(&HashMap<BlockId, Lock>) -> bool,
    ) -> io::Result<MutexGuard<'_, HashMap<BlockId, Lock>>> {
        let deadline = Instant::now() + self.max_wait;
        let mut locks = self.lock_table();
        while conflicts(&locks) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "timed out waiting for a lock",
                ));
            }
            locks = self
                .released
                .wait_timeout(locks, remaining)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        Ok(locks)
    }

    fn lock_table(&self) -> MutexGuard<'_, HashMap<BlockId, Lock>> {
        self.locks.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Default for LockTable {
    fn default() -> Self {
        Self::new()
    }
}
