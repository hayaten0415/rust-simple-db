use std::io;
use std::sync::Arc;

use crate::file::BlockId;
use crate::record::{Layout, RecordPage, Rid};
use crate::tx::Transaction;

/// 表のファイル全体を、レコードの並びとして見せる。使う側はブロックを意識しない。
pub struct TableScan<'a> {
    tx: &'a Transaction,
    layout: Arc<Layout>,
    filename: String,
    page: Option<RecordPage<'a>>,
    slot: Option<usize>,
}

impl<'a> TableScan<'a> {
    /// 表のファイルが空なら、最初のブロックを足す。
    pub fn new(tx: &'a Transaction, tblname: &str, layout: Arc<Layout>) -> io::Result<Self> {
        if layout.slot_size() > tx.block_size() {
            // スロットが1つも入らない表では、挿入が空きを探してブロックを足し続ける。
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "a record of {} bytes does not fit in a block of {} bytes",
                    layout.slot_size(),
                    tx.block_size()
                ),
            ));
        }
        let mut scan = Self {
            tx,
            layout,
            filename: format!("{tblname}.tbl"),
            page: None,
            slot: None,
        };
        if tx.size(&scan.filename)? == 0 {
            scan.move_to_new_block()?;
        } else {
            scan.move_to_block(0)?;
        }
        Ok(scan)
    }

    pub fn before_first(&mut self) -> io::Result<()> {
        self.move_to_block(0)
    }

    /// 次のレコードへ進む。レコードの無いブロックは飛ばす。最後まで無ければ `false`。
    /// 進むたびにディスクを読んで失敗しうるので、`Iterator` にはしていない。
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> io::Result<bool> {
        loop {
            self.slot = self.page().next_after(self.slot)?;
            if self.slot.is_some() {
                return Ok(true);
            }
            if self.at_last_block()? {
                return Ok(false);
            }
            self.move_to_block(self.page().block().number() + 1)?;
        }
    }

    pub fn get_int(&self, fldname: &str) -> io::Result<i32> {
        self.page().get_int(self.current_slot(), fldname)
    }

    pub fn get_string(&self, fldname: &str) -> io::Result<String> {
        self.page().get_string(self.current_slot(), fldname)
    }

    pub fn set_int(&self, fldname: &str, val: i32) -> io::Result<()> {
        self.page().set_int(self.current_slot(), fldname, val)
    }

    pub fn set_string(&self, fldname: &str, val: &str) -> io::Result<()> {
        self.page().set_string(self.current_slot(), fldname, val)
    }

    pub fn has_field(&self, fldname: &str) -> bool {
        self.layout.schema().has_field(fldname)
    }

    /// 今の位置より後ろで最初の空きスロットにレコードを作り、そこへ移る。
    /// 最後のブロックまで空きが無ければ、ブロックを足す。
    pub fn insert(&mut self) -> io::Result<()> {
        loop {
            self.slot = self.page().insert_after(self.slot)?;
            if self.slot.is_some() {
                return Ok(());
            }
            if self.at_last_block()? {
                self.move_to_new_block()?;
            } else {
                self.move_to_block(self.page().block().number() + 1)?;
            }
        }
    }

    pub fn delete(&self) -> io::Result<()> {
        self.page().delete(self.current_slot())
    }

    pub fn move_to_rid(&mut self, rid: Rid) -> io::Result<()> {
        self.move_to_block(rid.block_number())?;
        self.slot = Some(rid.slot());
        Ok(())
    }

    pub fn rid(&self) -> Rid {
        Rid::new(self.page().block().number(), self.current_slot())
    }

    /// 今のブロックのピンを外してから、次のブロックをピンする。逆の順にすると、
    /// 走査1つがバッファを2つ要る瞬間ができる。
    fn move_to_block(&mut self, blknum: i32) -> io::Result<()> {
        self.page = None;
        self.slot = None;
        let blk = BlockId::new(self.filename.as_str(), blknum);
        self.page = Some(RecordPage::new(self.tx, blk, Arc::clone(&self.layout))?);
        Ok(())
    }

    fn move_to_new_block(&mut self) -> io::Result<()> {
        self.page = None;
        self.slot = None;
        let blk = self.tx.append(&self.filename)?;
        let page = RecordPage::new(self.tx, blk, Arc::clone(&self.layout))?;
        page.format()?;
        self.page = Some(page);
        Ok(())
    }

    fn at_last_block(&self) -> io::Result<bool> {
        Ok(self.page().block().number() == self.tx.size(&self.filename)? - 1)
    }

    fn page(&self) -> &RecordPage<'a> {
        self.page
            .as_ref()
            .expect("the scan lost its block when an earlier move failed")
    }

    fn current_slot(&self) -> usize {
        self.slot.expect("the scan has no current record")
    }
}
