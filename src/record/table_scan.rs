use std::io;
use std::sync::Arc;

use crate::file::BlockId;
use crate::query::{Constant, Scan, UpdateScan};
use crate::record::{FieldType, Layout, RecordPage, Rid};
use crate::tx::Transaction;

/// 走査の前と後を区別する。同じ状態で表すと、終わった後の `next` が最後のブロックの
/// 先頭から読み直す。
#[derive(Clone, Copy)]
enum Cursor {
    /// 今のブロックの最初のスロットの手前。
    BeforeFirst,
    At(usize),
    /// 最後のブロックの最後のレコードより後ろ。別の場所へ移るまで、ここにとどまる。
    AfterLast,
}

/// 表のファイル全体を、レコードの並びとして見せる。使う側はブロックを意識しない。
pub struct TableScan<'a> {
    tx: &'a Transaction,
    layout: Arc<Layout>,
    filename: String,
    page: Option<RecordPage<'a>>,
    cursor: Cursor,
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
            cursor: Cursor::BeforeFirst,
        };
        if tx.size(&scan.filename)? == 0 {
            scan.move_to_new_block()?;
        } else {
            scan.move_to_block(0)?;
        }
        Ok(scan)
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// 今のブロックのピンを外してから、次のブロックをピンする。逆の順にすると、
    /// 走査1つがバッファを2つ要る瞬間ができる。
    fn move_to_block(&mut self, blknum: i32) -> io::Result<()> {
        self.page = None;
        self.cursor = Cursor::BeforeFirst;
        let blk = BlockId::new(self.filename.as_str(), blknum);
        self.page = Some(RecordPage::new(self.tx, blk, Arc::clone(&self.layout))?);
        Ok(())
    }

    fn move_to_new_block(&mut self) -> io::Result<()> {
        self.page = None;
        self.cursor = Cursor::BeforeFirst;
        let blk = self.tx.append(&self.filename)?;
        let page = RecordPage::new(self.tx, blk, Arc::clone(&self.layout))?;
        page.format()?;
        self.page = Some(page);
        Ok(())
    }

    /// 表のファイルにあるブロックの数。レコードが無いブロックも数える。
    pub fn block_count(&self) -> io::Result<usize> {
        let blocks = self.tx.size(&self.filename)?;
        Ok(usize::try_from(blocks).expect("a file never has a negative number of blocks"))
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
        match self.cursor {
            Cursor::At(slot) => slot,
            Cursor::BeforeFirst | Cursor::AfterLast => panic!("the scan has no current record"),
        }
    }
}

impl Scan for TableScan<'_> {
    fn before_first(&mut self) -> io::Result<()> {
        self.move_to_block(0)
    }

    /// 次のレコードへ進む。レコードの無いブロックは飛ばす。最後まで無ければ `false`。
    /// 進むたびにディスクを読んで失敗しうるので、`Iterator` にはしていない。
    fn next(&mut self) -> io::Result<bool> {
        let mut after = match self.cursor {
            Cursor::BeforeFirst => None,
            Cursor::At(slot) => Some(slot),
            Cursor::AfterLast => return Ok(false),
        };
        loop {
            if let Some(slot) = self.page().next_after(after)? {
                self.cursor = Cursor::At(slot);
                return Ok(true);
            }
            if self.at_last_block()? {
                self.cursor = Cursor::AfterLast;
                return Ok(false);
            }
            after = None;
            self.move_to_block(self.page().block().number() + 1)?;
        }
    }

    fn get_int(&self, fldname: &str) -> io::Result<i32> {
        self.page().get_int(self.current_slot(), fldname)
    }

    fn get_string(&self, fldname: &str) -> io::Result<String> {
        self.page().get_string(self.current_slot(), fldname)
    }

    fn get_val(&self, fldname: &str) -> io::Result<Constant> {
        match self.layout.schema().field_type(fldname) {
            FieldType::Integer => Ok(Constant::Int(self.get_int(fldname)?)),
            FieldType::Varchar(_) => Ok(Constant::Str(self.get_string(fldname)?)),
        }
    }

    fn has_field(&self, fldname: &str) -> bool {
        self.layout.schema().has_field(fldname)
    }
}

impl UpdateScan for TableScan<'_> {
    fn set_int(&mut self, fldname: &str, val: i32) -> io::Result<()> {
        self.page().set_int(self.current_slot(), fldname, val)
    }

    fn set_string(&mut self, fldname: &str, val: &str) -> io::Result<()> {
        self.page().set_string(self.current_slot(), fldname, val)
    }

    fn set_val(&mut self, fldname: &str, val: &Constant) -> io::Result<()> {
        match (self.layout.schema().field_type(fldname), val) {
            (FieldType::Integer, Constant::Int(n)) => self.set_int(fldname, *n),
            (FieldType::Varchar(_), Constant::Str(s)) => self.set_string(fldname, s),
            (fldtype, _) => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{val:?} cannot be stored in field {fldname} of type {fldtype:?}"),
            )),
        }
    }

    /// 今の位置より後ろで最初の空きスロットにレコードを作り、そこへ移る。
    /// 最後のブロックまで空きが無ければ、ブロックを足す。
    /// 走査を終えた位置からは、最後のブロック全体を探す。
    fn insert(&mut self) -> io::Result<()> {
        let mut after = match self.cursor {
            Cursor::At(slot) => Some(slot),
            Cursor::BeforeFirst | Cursor::AfterLast => None,
        };
        loop {
            if let Some(slot) = self.page().insert_after(after)? {
                self.cursor = Cursor::At(slot);
                return Ok(());
            }
            after = None;
            if self.at_last_block()? {
                self.move_to_new_block()?;
            } else {
                self.move_to_block(self.page().block().number() + 1)?;
            }
        }
    }

    fn delete(&mut self) -> io::Result<()> {
        self.page().delete(self.current_slot())
    }

    fn rid(&self) -> Rid {
        Rid::new(self.page().block().number(), self.current_slot())
    }

    fn move_to_rid(&mut self, rid: Rid) -> io::Result<()> {
        self.move_to_block(rid.block_number())?;
        self.cursor = Cursor::At(rid.slot());
        Ok(())
    }
}
