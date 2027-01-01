use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use crate::buffer::{Buffer, BufferMgr};
use crate::file::{BlockId, FileMgr};
use crate::log::LogMgr;
use crate::tx::{ConcurrencyMgr, LockTable, LogRecord};

static NEXT_TX_NUM: AtomicI32 = AtomicI32::new(1);

pub struct Transaction {
    fm: Arc<FileMgr>,
    lm: Arc<LogMgr>,
    bm: Arc<BufferMgr>,
    txnum: i32,
    locks: RefCell<ConcurrencyMgr>,
    pinned: RefCell<HashMap<BlockId, Pinned>>,
}

/// ファイルの長さを守るロックの対象。実在しないブロック番号を使い、
/// 「長さを読む」と「ブロックを足す」がブロックのロックと同じ仕組みで排他される。
fn end_of_file(filename: &str) -> BlockId {
    BlockId::new(filename, -1)
}

struct Pinned {
    buf: Arc<Mutex<Buffer>>,
    pins: u32,
}

impl Transaction {
    pub fn new(
        fm: Arc<FileMgr>,
        lm: Arc<LogMgr>,
        bm: Arc<BufferMgr>,
        lock_table: Arc<LockTable>,
    ) -> io::Result<Self> {
        let txnum = NEXT_TX_NUM.fetch_add(1, Ordering::Relaxed);
        lm.append(&LogRecord::Start { txnum }.to_bytes())?;
        Ok(Self {
            fm,
            lm,
            bm,
            txnum,
            locks: RefCell::new(ConcurrencyMgr::new(lock_table)),
            pinned: RefCell::new(HashMap::new()),
        })
    }

    pub fn pin(&self, blk: &BlockId) -> io::Result<()> {
        let buf = self.bm.pin(blk)?;
        self.pinned
            .borrow_mut()
            .entry(blk.clone())
            .or_insert(Pinned { buf, pins: 0 })
            .pins += 1;
        Ok(())
    }

    pub fn unpin(&self, blk: &BlockId) {
        let mut all_pinned = self.pinned.borrow_mut();
        let Some(pinned) = all_pinned.get_mut(blk) else {
            panic!("{blk} is not pinned by this transaction");
        };
        self.bm.unpin(&pinned.buf);
        pinned.pins -= 1;
        if pinned.pins == 0 {
            all_pinned.remove(blk);
        }
    }

    pub fn get_int(&self, blk: &BlockId, offset: usize) -> io::Result<i32> {
        self.locks.borrow_mut().s_lock(blk)?;
        let buf = self.buffer(blk);
        let buffer = buf.lock().unwrap();
        Ok(buffer.contents().get_int(offset))
    }

    pub fn set_int(
        &self,
        blk: &BlockId,
        offset: usize,
        val: i32,
        ok_to_log: bool,
    ) -> io::Result<()> {
        self.locks.borrow_mut().x_lock(blk)?;
        let buf = self.buffer(blk);
        let mut buffer = buf.lock().unwrap();
        let mut lsn = -1;
        if ok_to_log {
            let rec = LogRecord::SetInt {
                txnum: self.txnum,
                blk: blk.clone(),
                offset,
                old_val: buffer.contents().get_int(offset),
            };
            lsn = self.lm.append(&rec.to_bytes())?;
        }
        buffer.contents_mut().set_int(offset, val);
        buffer.set_modified(self.txnum, lsn);
        Ok(())
    }

    pub fn get_string(&self, blk: &BlockId, offset: usize) -> io::Result<String> {
        self.locks.borrow_mut().s_lock(blk)?;
        let buf = self.buffer(blk);
        let buffer = buf.lock().unwrap();
        Ok(buffer.contents().get_string(offset))
    }

    pub fn set_string(
        &self,
        blk: &BlockId,
        offset: usize,
        val: &str,
        ok_to_log: bool,
    ) -> io::Result<()> {
        self.locks.borrow_mut().x_lock(blk)?;
        let buf = self.buffer(blk);
        let mut buffer = buf.lock().unwrap();
        let mut lsn = -1;
        if ok_to_log {
            let rec = LogRecord::SetString {
                txnum: self.txnum,
                blk: blk.clone(),
                offset,
                old_val: buffer.contents().get_string(offset),
            };
            lsn = self.lm.append(&rec.to_bytes())?;
        }
        buffer.contents_mut().set_string(offset, val);
        buffer.set_modified(self.txnum, lsn);
        Ok(())
    }

    pub fn size(&self, filename: &str) -> io::Result<i32> {
        self.locks.borrow_mut().s_lock(&end_of_file(filename))?;
        self.fm.length(filename)
    }

    /// 追加したブロックは、ロールバックしても残る。
    pub fn append(&self, filename: &str) -> io::Result<BlockId> {
        self.locks.borrow_mut().x_lock(&end_of_file(filename))?;
        self.fm.append(filename)
    }

    pub fn block_size(&self) -> usize {
        self.fm.block_size()
    }

    pub fn available_buffs(&self) -> usize {
        self.bm.available()
    }

    /// 戻った時点で、このトランザクションの変更はすべてディスク上にある。
    pub fn commit(self) -> io::Result<()> {
        // コミット済みの変更を必ずディスクに置くことで、リカバリでやり直す必要をなくす。
        // コミットレコードはその後に書く。
        self.bm.flush_all(self.txnum)?;
        let lsn = self
            .lm
            .append(&LogRecord::Commit { txnum: self.txnum }.to_bytes())?;
        self.lm.flush(lsn)?;
        self.locks.borrow_mut().release();
        self.unpin_all();
        Ok(())
    }

    /// 戻った時点で、このトランザクションの変更はすべて元に戻り、その結果はディスク上にある。
    pub fn rollback(self) -> io::Result<()> {
        self.undo_own_updates()?;
        self.bm.flush_all(self.txnum)?;
        let lsn = self
            .lm
            .append(&LogRecord::Rollback { txnum: self.txnum }.to_bytes())?;
        self.lm.flush(lsn)?;
        self.locks.borrow_mut().release();
        self.unpin_all();
        Ok(())
    }

    /// 同じ場所を何度も書き換えていても、新しい順に戻すので、最後に残るのは最初の値になる。
    fn undo_own_updates(&self) -> io::Result<()> {
        for bytes in self.lm.iterator()? {
            let rec = LogRecord::from_bytes(&bytes?)?;
            match rec {
                LogRecord::Start { txnum } if txnum == self.txnum => break,
                LogRecord::SetInt { txnum, .. } | LogRecord::SetString { txnum, .. }
                    if txnum == self.txnum =>
                {
                    self.undo(&rec)?
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// 起動時に、ほかのトランザクションが始まる前に呼ぶ。終わっていないトランザクションの
    /// 変更をすべて元に戻し、次回のリカバリがここより古いログを読まずに済む印を書く。
    pub fn recover(self) -> io::Result<()> {
        self.undo_unfinished_transactions()?;
        self.bm.flush_all(self.txnum)?;
        let lsn = self.lm.append(&LogRecord::Checkpoint.to_bytes())?;
        self.lm.flush(lsn)?;
        self.locks.borrow_mut().release();
        self.unpin_all();
        Ok(())
    }

    /// 新しい順に読むので、更新レコードを見た時点で、そのトランザクションが終わったかどうかは
    /// 既に分かっている。
    fn undo_unfinished_transactions(&self) -> io::Result<()> {
        let mut finished = HashSet::new();
        for bytes in self.lm.iterator()? {
            let rec = LogRecord::from_bytes(&bytes?)?;
            match rec {
                LogRecord::Checkpoint => break,
                LogRecord::Commit { txnum } | LogRecord::Rollback { txnum } => {
                    finished.insert(txnum);
                }
                LogRecord::SetInt { txnum, .. } | LogRecord::SetString { txnum, .. }
                    if !finished.contains(&txnum) =>
                {
                    self.undo(&rec)?
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// 更新レコードが覚えている古い値を書き戻す。更新レコード以外では何もしない。
    fn undo(&self, rec: &LogRecord) -> io::Result<()> {
        // 元に戻す操作をログに書くと、それをさらに元に戻すことになる。
        const NO_LOG: bool = false;
        match rec {
            LogRecord::SetInt {
                blk,
                offset,
                old_val,
                ..
            } => {
                self.pin(blk)?;
                self.set_int(blk, *offset, *old_val, NO_LOG)?;
                self.unpin(blk);
            }
            LogRecord::SetString {
                blk,
                offset,
                old_val,
                ..
            } => {
                self.pin(blk)?;
                self.set_string(blk, *offset, old_val, NO_LOG)?;
                self.unpin(blk);
            }
            _ => {}
        }
        Ok(())
    }

    fn buffer(&self, blk: &BlockId) -> Arc<Mutex<Buffer>> {
        match self.pinned.borrow().get(blk) {
            Some(pinned) => Arc::clone(&pinned.buf),
            None => panic!("{blk} is not pinned by this transaction"),
        }
    }

    fn unpin_all(&self) {
        for (_, pinned) in self.pinned.borrow_mut().drain() {
            for _ in 0..pinned.pins {
                self.bm.unpin(&pinned.buf);
            }
        }
    }
}
