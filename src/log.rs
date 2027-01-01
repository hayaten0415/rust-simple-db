//! ログファイルの最後のブロックを1ページだけメモリに持ち、レコードを追記する。
//! ディスクに書くのは、ページが満杯になったときと、`flush` を求められたときだけ。
//!
//! ページの配置: 先頭4バイトの boundary が最新のレコードの位置を指し、
//! レコードは右端から左へ詰める。boundary から右へ読むと新しい順になる。

use std::io;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::file::{BlockId, FileMgr, Page};

const INT_BYTES: usize = 4;

pub struct LogMgr {
    fm: Arc<FileMgr>,
    logfile: String,
    state: Mutex<State>,
}

struct State {
    logpage: Page,
    current_blk: BlockId,
    /// 起動のたびに 0 から数え直す。
    latest_lsn: i32,
    last_saved_lsn: i32,
}

impl LogMgr {
    pub fn new(fm: Arc<FileMgr>, logfile: impl Into<String>) -> io::Result<Self> {
        let logfile = logfile.into();
        let mut logpage = Page::new(fm.block_size());
        let blocks = fm.length(&logfile)?;
        let current_blk = if blocks == 0 {
            append_new_block(&fm, &logfile, &mut logpage)?
        } else {
            let blk = BlockId::new(logfile.as_str(), blocks - 1);
            fm.read(&blk, &mut logpage)?;
            blk
        };
        Ok(Self {
            fm,
            logfile,
            state: Mutex::new(State {
                logpage,
                current_blk,
                latest_lsn: 0,
                last_saved_lsn: 0,
            }),
        })
    }

    /// ディスクに届くことは保証しない。
    ///
    /// 1ページに収まらないレコードは、何も変更せずに `InvalidInput` で拒否する。
    pub fn append(&self, rec: &[u8]) -> io::Result<i32> {
        let blocksize = self.fm.block_size();
        let bytes_needed = rec.len() + INT_BYTES;
        if bytes_needed > blocksize - INT_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "log record of {} bytes does not fit in a {blocksize}-byte block",
                    rec.len()
                ),
            ));
        }

        let mut state = self.lock_state();
        let mut boundary = state.boundary();
        if boundary < bytes_needed + INT_BYTES {
            self.flush_page(&mut state)?;
            state.current_blk = append_new_block(&self.fm, &self.logfile, &mut state.logpage)?;
            boundary = state.boundary();
        }
        let recpos = boundary - bytes_needed;
        state.logpage.set_bytes(recpos, rec);
        state.logpage.set_int(0, recpos as i32);
        state.latest_lsn += 1;
        Ok(state.latest_lsn)
    }

    /// `lsn` までのレコードがディスク上にあることを保証する。
    pub fn flush(&self, lsn: i32) -> io::Result<()> {
        let mut state = self.lock_state();
        if lsn > state.last_saved_lsn {
            self.flush_page(&mut state)?;
        }
        Ok(())
    }

    pub fn iterator(&self) -> io::Result<LogIterator> {
        let mut state = self.lock_state();
        self.flush_page(&mut state)?;
        LogIterator::new(Arc::clone(&self.fm), state.current_blk.clone())
    }

    fn flush_page(&self, state: &mut State) -> io::Result<()> {
        self.fm.write(&state.current_blk, &state.logpage)?;
        state.last_saved_lsn = state.latest_lsn;
        Ok(())
    }

    fn lock_state(&self) -> MutexGuard<'_, State> {
        // 状態の更新は boundary の書き換えが最後なので、途中で panic しても
        // ページは更新前の状態として読める。poison は無視してよい。
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl State {
    fn boundary(&self) -> usize {
        self.logpage.get_int(0) as usize
    }
}

/// ゼロのブロックを足してから boundary を書くと、その間で止まったときに
/// boundary が 0 の読めないブロックが残る。初期化済みの内容を1回で書く。
/// ログファイルを伸ばすのはログマネージャだけであることに頼っている。
// 書き込みが成功するまで、`logpage` には触れない。先に空に戻すと、失敗したときに、
// 空のページが前のブロックのものとして残り、次の書き出しが前のレコードを上書きする。
fn append_new_block(fm: &FileMgr, logfile: &str, logpage: &mut Page) -> io::Result<BlockId> {
    let blk = BlockId::new(logfile, fm.length(logfile)?);
    let mut empty = Page::new(fm.block_size());
    empty.set_int(0, fm.block_size() as i32);
    fm.write(&blk, &empty)?;
    *logpage = empty;
    Ok(blk)
}

pub struct LogIterator {
    fm: Arc<FileMgr>,
    blk: BlockId,
    page: Page,
    current_pos: usize,
}

impl LogIterator {
    fn new(fm: Arc<FileMgr>, blk: BlockId) -> io::Result<Self> {
        let page = Page::new(fm.block_size());
        let mut iter = Self {
            fm,
            blk,
            page,
            current_pos: 0,
        };
        iter.move_to_current_block()?;
        Ok(iter)
    }

    fn move_to_current_block(&mut self) -> io::Result<()> {
        self.fm.read(&self.blk, &mut self.page)?;
        self.current_pos = self.page.get_int(0) as usize;
        Ok(())
    }
}

impl Iterator for LogIterator {
    type Item = io::Result<Vec<u8>>;

    fn next(&mut self) -> Option<Self::Item> {
        while self.current_pos == self.fm.block_size() {
            if self.blk.number() == 0 {
                return None;
            }
            self.blk = BlockId::new(self.blk.file_name(), self.blk.number() - 1);
            if let Err(e) = self.move_to_current_block() {
                return Some(Err(e));
            }
        }
        let rec = self.page.get_bytes(self.current_pos).to_vec();
        self.current_pos += INT_BYTES + rec.len();
        Some(Ok(rec))
    }
}
