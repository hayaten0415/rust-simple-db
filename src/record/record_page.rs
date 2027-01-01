use std::io;
use std::sync::Arc;

use crate::file::BlockId;
use crate::record::{FieldType, Layout};
use crate::tx::Transaction;

const EMPTY: i32 = 0;
const USED: i32 = 1;

/// 1つのブロックを、同じ大きさのスロットの並びとして見せる。
/// 作るとブロックをピンし、捨てるとピンを外す。
pub struct RecordPage<'a> {
    tx: &'a Transaction,
    blk: BlockId,
    layout: Arc<Layout>,
}

impl<'a> RecordPage<'a> {
    pub fn new(tx: &'a Transaction, blk: BlockId, layout: Arc<Layout>) -> io::Result<Self> {
        tx.pin(&blk)?;
        Ok(Self { tx, blk, layout })
    }

    pub fn block(&self) -> &BlockId {
        &self.blk
    }

    pub fn get_int(&self, slot: usize, fldname: &str) -> io::Result<i32> {
        self.expect_integer(fldname);
        self.tx.get_int(&self.blk, self.field_pos(slot, fldname))
    }

    pub fn get_string(&self, slot: usize, fldname: &str) -> io::Result<String> {
        self.max_length(fldname);
        self.tx.get_string(&self.blk, self.field_pos(slot, fldname))
    }

    pub fn set_int(&self, slot: usize, fldname: &str, val: i32) -> io::Result<()> {
        self.expect_integer(fldname);
        self.tx
            .set_int(&self.blk, self.field_pos(slot, fldname), val, true)
    }

    /// フィールドの最大長より長い文字列は、何も変えずに `InvalidInput` を返す。
    /// そのまま書くと、隣のフィールドや次のスロットを上書きする。
    pub fn set_string(&self, slot: usize, fldname: &str, val: &str) -> io::Result<()> {
        let max = self.max_length(fldname);
        if val.len() > max {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "a string of {} bytes does not fit in field {fldname} of {max} bytes",
                    val.len()
                ),
            ));
        }
        self.tx
            .set_string(&self.blk, self.field_pos(slot, fldname), val, true)
    }

    /// 足したばかりのブロックに使う。ログに書かないので、ロールバックしても元に戻らない。
    pub fn format(&self) -> io::Result<()> {
        let schema = self.layout.schema();
        for slot in 0..self.slots() {
            self.tx
                .set_int(&self.blk, self.slot_pos(slot), EMPTY, false)?;
            for fldname in schema.fields() {
                let pos = self.field_pos(slot, fldname);
                match schema.field_type(fldname) {
                    FieldType::Integer => self.tx.set_int(&self.blk, pos, 0, false)?,
                    FieldType::Varchar(_) => self.tx.set_string(&self.blk, pos, "", false)?,
                }
            }
        }
        Ok(())
    }

    /// 印を空きにするだけで、値は残す。ロールバックは印を戻せばレコードを取り戻せる。
    pub fn delete(&self, slot: usize) -> io::Result<()> {
        self.set_flag(slot, EMPTY)
    }

    /// `slot` より後ろの、最初の使用中のスロット。`None` を渡すと先頭から探す。
    pub fn next_after(&self, slot: Option<usize>) -> io::Result<Option<usize>> {
        self.search_after(slot, USED)
    }

    /// `slot` より後ろの、最初の空きスロットを使用中にして返す。
    pub fn insert_after(&self, slot: Option<usize>) -> io::Result<Option<usize>> {
        let found = self.search_after(slot, EMPTY)?;
        if let Some(slot) = found {
            self.set_flag(slot, USED)?;
        }
        Ok(found)
    }

    fn set_flag(&self, slot: usize, flag: i32) -> io::Result<()> {
        self.tx.set_int(&self.blk, self.slot_pos(slot), flag, true)
    }

    fn search_after(&self, slot: Option<usize>, flag: i32) -> io::Result<Option<usize>> {
        let first = slot.map_or(0, |slot| slot + 1);
        for slot in first..self.slots() {
            if self.tx.get_int(&self.blk, self.slot_pos(slot))? == flag {
                return Ok(Some(slot));
            }
        }
        Ok(None)
    }

    /// ブロックに丸ごと収まるスロットの数。余ったバイトは使わない。
    fn slots(&self) -> usize {
        self.tx.block_size() / self.layout.slot_size()
    }

    fn slot_pos(&self, slot: usize) -> usize {
        assert!(
            slot < self.slots(),
            "slot {slot} is outside the block, which holds {} slots",
            self.slots()
        );
        slot * self.layout.slot_size()
    }

    fn field_pos(&self, slot: usize, fldname: &str) -> usize {
        self.slot_pos(slot) + self.layout.offset(fldname)
    }

    fn expect_integer(&self, fldname: &str) {
        assert!(
            self.layout.schema().field_type(fldname) == FieldType::Integer,
            "field {fldname} is not an integer"
        );
    }

    fn max_length(&self, fldname: &str) -> usize {
        match self.layout.schema().field_type(fldname) {
            FieldType::Varchar(max) => max,
            FieldType::Integer => panic!("field {fldname} is not a string"),
        }
    }
}

impl Drop for RecordPage<'_> {
    fn drop(&mut self) {
        self.tx.unpin(&self.blk);
    }
}
