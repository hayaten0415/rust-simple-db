//! ロックを取る順序は「プール → バッファ」だけ。バッファのロックを持ったまま
//! `BufferMgr` を呼ぶと、この順序が逆になりデッドロックする。

use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::file::{BlockId, FileMgr, Page};
use crate::log::LogMgr;

const DEFAULT_MAX_WAIT: Duration = Duration::from_secs(10);

pub struct Buffer {
    fm: Arc<FileMgr>,
    lm: Arc<LogMgr>,
    contents: Page,
    /// `Some` の間、`contents` はそのブロックの最新の内容である。
    blk: Option<BlockId>,
    pins: u32,
    /// 未書き出しの変更をしたトランザクション。
    modified_by: Option<i32>,
    /// 未書き出しの変更に対応する最新のログレコード。
    lsn: Option<i32>,
}

impl Buffer {
    fn new(fm: Arc<FileMgr>, lm: Arc<LogMgr>) -> Self {
        let contents = Page::new(fm.block_size());
        Self {
            fm,
            lm,
            contents,
            blk: None,
            pins: 0,
            modified_by: None,
            lsn: None,
        }
    }

    pub fn contents(&self) -> &Page {
        &self.contents
    }

    pub fn contents_mut(&mut self) -> &mut Page {
        &mut self.contents
    }

    pub fn block(&self) -> Option<&BlockId> {
        self.blk.as_ref()
    }

    /// ページを変更したら呼ぶ。呼ばなかった変更はディスクに書かれない。
    /// ログレコードを作らない変更では、`lsn` に負の値を渡す。
    pub fn set_modified(&mut self, txnum: i32, lsn: i32) {
        self.modified_by = Some(txnum);
        if lsn >= 0 {
            self.lsn = Some(lsn);
        }
    }

    fn is_pinned(&self) -> bool {
        self.pins > 0
    }

    fn assign_to_block(&mut self, blk: &BlockId) -> io::Result<()> {
        self.flush()?;
        // 読み込みが途中で失敗すると、ページは古いブロックの内容でも新しいブロックの内容でもなくなる。
        self.blk = None;
        self.fm.read(blk, &mut self.contents)?;
        self.blk = Some(blk.clone());
        self.pins = 0;
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.modified_by.is_none() {
            return Ok(());
        }
        let blk = self.blk.as_ref().expect("a modified buffer has a block");
        // 変更を元に戻すためのログが、変更そのものより先にディスクに無ければならない。
        if let Some(lsn) = self.lsn {
            self.lm.flush(lsn)?;
        }
        self.fm.write(blk, &self.contents)?;
        self.modified_by = None;
        self.lsn = None;
        Ok(())
    }
}

pub struct BufferMgr {
    pool: Vec<Arc<Mutex<Buffer>>>,
    /// `pin` / `unpin` / `flush_all` はこのロックを持ったまま動く。
    num_available: Mutex<usize>,
    buffer_freed: Condvar,
    max_wait: Duration,
}

impl BufferMgr {
    pub fn new(fm: Arc<FileMgr>, lm: Arc<LogMgr>, numbuffs: usize) -> Self {
        Self::with_max_wait(fm, lm, numbuffs, DEFAULT_MAX_WAIT)
    }

    pub fn with_max_wait(
        fm: Arc<FileMgr>,
        lm: Arc<LogMgr>,
        numbuffs: usize,
        max_wait: Duration,
    ) -> Self {
        let pool = (0..numbuffs)
            .map(|_| Arc::new(Mutex::new(Buffer::new(Arc::clone(&fm), Arc::clone(&lm)))))
            .collect();
        Self {
            pool,
            num_available: Mutex::new(numbuffs),
            buffer_freed: Condvar::new(),
            max_wait,
        }
    }

    pub fn available(&self) -> usize {
        *self.lock_pool()
    }

    /// 空きが `max_wait` の間できなければ `TimedOut` を返す。デッドロックかどうかは区別しない。
    pub fn pin(&self, blk: &BlockId) -> io::Result<Arc<Mutex<Buffer>>> {
        let deadline = Instant::now() + self.max_wait;
        let mut available = self.lock_pool();
        loop {
            if let Some(buf) = self.try_to_pin(&mut available, blk)? {
                return Ok(buf);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("no buffer became available for {blk}"),
                ));
            }
            available = self
                .buffer_freed
                .wait_timeout(available, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
    }

    pub fn unpin(&self, buf: &Arc<Mutex<Buffer>>) {
        let mut available = self.lock_pool();
        let mut buffer = lock(buf);
        assert!(buffer.is_pinned(), "unpin of a buffer that is not pinned");
        buffer.pins -= 1;
        if !buffer.is_pinned() {
            *available += 1;
            // 待っているスレッドは別々のブロックを求めているので、全員に確かめさせる。
            self.buffer_freed.notify_all();
        }
    }

    pub fn flush_all(&self, txnum: i32) -> io::Result<()> {
        let _pool = self.lock_pool();
        for buf in &self.pool {
            let mut buffer = lock(buf);
            if buffer.modified_by == Some(txnum) {
                buffer.flush()?;
            }
        }
        Ok(())
    }

    fn try_to_pin(
        &self,
        available: &mut usize,
        blk: &BlockId,
    ) -> io::Result<Option<Arc<Mutex<Buffer>>>> {
        let buf = match self.find_existing_buffer(blk) {
            Some(buf) => buf,
            None => {
                let Some(buf) = self.choose_unpinned_buffer() else {
                    return Ok(None);
                };
                lock(buf).assign_to_block(blk)?;
                buf
            }
        };
        let mut buffer = lock(buf);
        if !buffer.is_pinned() {
            *available -= 1;
        }
        buffer.pins += 1;
        Ok(Some(Arc::clone(buf)))
    }

    fn find_existing_buffer(&self, blk: &BlockId) -> Option<&Arc<Mutex<Buffer>>> {
        self.pool.iter().find(|buf| lock(buf).block() == Some(blk))
    }

    fn choose_unpinned_buffer(&self) -> Option<&Arc<Mutex<Buffer>>> {
        self.pool.iter().find(|buf| !lock(buf).is_pinned())
    }

    fn lock_pool(&self) -> MutexGuard<'_, usize> {
        self.num_available
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// ページを書き換えている途中で利用者が panic しても、バッファの管理情報は壊れていない。
fn lock(buf: &Mutex<Buffer>) -> MutexGuard<'_, Buffer> {
    buf.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
