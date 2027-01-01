use std::collections::HashMap;
use std::io;
use std::sync::Arc;

use crate::file::BlockId;
use crate::tx::LockTable;

#[derive(Clone, Copy, PartialEq)]
enum Held {
    Shared,
    Exclusive,
}

/// 1つのトランザクションが持っているロックを覚える。
/// `LockTable` は全トランザクションで共有し、これはトランザクションごとに作る。
pub struct ConcurrencyMgr {
    table: Arc<LockTable>,
    held: HashMap<BlockId, Held>,
}

impl ConcurrencyMgr {
    pub fn new(table: Arc<LockTable>) -> Self {
        Self {
            table,
            held: HashMap::new(),
        }
    }

    pub fn s_lock(&mut self, blk: &BlockId) -> io::Result<()> {
        if !self.held.contains_key(blk) {
            self.table.s_lock(blk)?;
            self.held.insert(blk.clone(), Held::Shared);
        }
        Ok(())
    }

    pub fn x_lock(&mut self, blk: &BlockId) -> io::Result<()> {
        if self.held.get(blk) != Some(&Held::Exclusive) {
            self.s_lock(blk)?;
            self.table.x_lock(blk)?;
            self.held.insert(blk.clone(), Held::Exclusive);
        }
        Ok(())
    }

    pub fn release(&mut self) {
        for (blk, _) in self.held.drain() {
            self.table.unlock(&blk);
        }
    }
}
