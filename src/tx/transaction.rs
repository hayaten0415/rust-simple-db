use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use crate::buffer::{Buffer, BufferMgr};
use crate::file::{BlockId, FileMgr};
use crate::log::LogMgr;
use crate::tx::LogRecord;

static NEXT_TX_NUM: AtomicI32 = AtomicI32::new(1);

pub struct Transaction {
    lm: Arc<LogMgr>,
    bm: Arc<BufferMgr>,
    txnum: i32,
    pinned: HashMap<BlockId, Pinned>,
}

struct Pinned {
    buf: Arc<Mutex<Buffer>>,
    pins: u32,
}

impl Transaction {
    pub fn new(_fm: Arc<FileMgr>, lm: Arc<LogMgr>, bm: Arc<BufferMgr>) -> io::Result<Self> {
        let txnum = NEXT_TX_NUM.fetch_add(1, Ordering::Relaxed);
        lm.append(&LogRecord::Start { txnum }.to_bytes())?;
        Ok(Self {
            lm,
            bm,
            txnum,
            pinned: HashMap::new(),
        })
    }

    pub fn pin(&mut self, blk: &BlockId) -> io::Result<()> {
        let buf = self.bm.pin(blk)?;
        self.pinned
            .entry(blk.clone())
            .or_insert(Pinned { buf, pins: 0 })
            .pins += 1;
        Ok(())
    }

    pub fn get_int(&mut self, blk: &BlockId, offset: usize) -> io::Result<i32> {
        let buffer = self.buffer(blk).lock().unwrap();
        Ok(buffer.contents().get_int(offset))
    }

    pub fn set_int(
        &mut self,
        blk: &BlockId,
        offset: usize,
        val: i32,
        ok_to_log: bool,
    ) -> io::Result<()> {
        let mut buffer = self.buffer(blk).lock().unwrap();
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

    /// 戻った時点で、このトランザクションの変更はすべてディスク上にある。
    pub fn commit(mut self) -> io::Result<()> {
        // コミット済みの変更を必ずディスクに置くことで、リカバリでやり直す必要をなくす。
        // コミットレコードはその後に書く。
        self.bm.flush_all(self.txnum)?;
        let lsn = self
            .lm
            .append(&LogRecord::Commit { txnum: self.txnum }.to_bytes())?;
        self.lm.flush(lsn)?;
        self.unpin_all();
        Ok(())
    }

    fn buffer(&self, blk: &BlockId) -> &Mutex<Buffer> {
        match self.pinned.get(blk) {
            Some(pinned) => &pinned.buf,
            None => panic!("{blk} is not pinned by this transaction"),
        }
    }

    fn unpin_all(&mut self) {
        for (_, pinned) in self.pinned.drain() {
            for _ in 0..pinned.pins {
                self.bm.unpin(&pinned.buf);
            }
        }
    }
}
