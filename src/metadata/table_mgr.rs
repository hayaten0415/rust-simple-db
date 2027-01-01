use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::sync::Arc;

use crate::record::{FieldType, Layout, Schema, TableScan};
use crate::tx::Transaction;

/// 表やフィールドの名前の最大の長さ(UTF-8のバイト数)。
pub const MAX_NAME: usize = 16;

const TBLCAT: &str = "tblcat";
const FLDCAT: &str = "fldcat";

const TYPE_INTEGER: i32 = 4;
const TYPE_VARCHAR: i32 = 12;

/// 表のレイアウトを、カタログの表 `tblcat` と `fldcat` に保存し、読み戻す。
pub struct TableMgr {
    // カタログを読むにはカタログのレイアウトが要るので、この2つだけはコードで決める。
    tcat_layout: Arc<Layout>,
    fcat_layout: Arc<Layout>,
}

impl TableMgr {
    /// カタログがまだ無ければ作る。
    pub fn new(tx: &Transaction) -> io::Result<Self> {
        let mut tcat_schema = Schema::new();
        tcat_schema.add_string_field("tblname", MAX_NAME);
        tcat_schema.add_int_field("slotsize");

        let mut fcat_schema = Schema::new();
        fcat_schema.add_string_field("tblname", MAX_NAME);
        fcat_schema.add_string_field("fldname", MAX_NAME);
        fcat_schema.add_int_field("type");
        fcat_schema.add_int_field("length");
        fcat_schema.add_int_field("offset");

        let tm = Self {
            tcat_layout: Arc::new(Layout::new(tcat_schema.clone())),
            fcat_layout: Arc::new(Layout::new(fcat_schema.clone())),
        };
        // ファイルの有無では判定しない。作成の途中でクラッシュすると、
        // 復旧が行を取り消した後も、ファイルと空のブロックは残るため。
        if tm.slot_size_of(TBLCAT, tx)?.is_none() {
            tm.create_table(TBLCAT, &tcat_schema, tx)?;
            tm.create_table(FLDCAT, &fcat_schema, tx)?;
        }
        Ok(tm)
    }

    /// 受け付けられない入力なら、カタログに何も書かずにエラーを返す。
    pub fn create_table(&self, tblname: &str, schema: &Schema, tx: &Transaction) -> io::Result<()> {
        let layout = Layout::new(schema.clone());
        check_name(tblname)?;
        for fldname in schema.fields() {
            check_name(fldname)?;
        }
        if layout.slot_size() > tx.block_size() {
            return Err(invalid(format!(
                "a record of table {tblname} needs {} bytes, but a block has {}",
                layout.slot_size(),
                tx.block_size()
            )));
        }
        if self.slot_size_of(tblname, tx)?.is_some() {
            return Err(io::Error::new(
                ErrorKind::AlreadyExists,
                format!("table {tblname} already exists"),
            ));
        }

        let mut tcat = TableScan::new(tx, TBLCAT, Arc::clone(&self.tcat_layout))?;
        tcat.insert()?;
        tcat.set_string("tblname", tblname)?;
        tcat.set_int("slotsize", to_stored(layout.slot_size())?)?;
        drop(tcat);

        let mut fcat = TableScan::new(tx, FLDCAT, Arc::clone(&self.fcat_layout))?;
        for fldname in schema.fields() {
            let (type_code, length) = match schema.field_type(fldname) {
                FieldType::Integer => (TYPE_INTEGER, 0),
                FieldType::Varchar(length) => (TYPE_VARCHAR, length),
            };
            fcat.insert()?;
            fcat.set_string("tblname", tblname)?;
            fcat.set_string("fldname", fldname)?;
            fcat.set_int("type", type_code)?;
            fcat.set_int("length", to_stored(length)?)?;
            fcat.set_int("offset", to_stored(layout.offset(fldname))?)?;
        }
        Ok(())
    }

    /// その名前の表が無ければ `None` を返す。
    pub fn get_layout(&self, tblname: &str, tx: &Transaction) -> io::Result<Option<Layout>> {
        let Some(slot_size) = self.slot_size_of(tblname, tx)? else {
            return Ok(None);
        };

        let mut schema = Schema::new();
        let mut offsets = HashMap::new();
        let mut fcat = TableScan::new(tx, FLDCAT, Arc::clone(&self.fcat_layout))?;
        while fcat.next()? {
            if fcat.get_string("tblname")? != tblname {
                continue;
            }
            let fldname = fcat.get_string("fldname")?;
            let fldtype = match fcat.get_int("type")? {
                TYPE_INTEGER => FieldType::Integer,
                TYPE_VARCHAR => FieldType::Varchar(from_stored(fcat.get_int("length")?)?),
                other => return Err(corrupt(format!("unknown field type {other}"))),
            };
            schema.add_field(&fldname, fldtype);
            offsets.insert(fldname, from_stored(fcat.get_int("offset")?)?);
        }
        Ok(Some(Layout::from_stored(schema, offsets, slot_size)))
    }

    /// カタログの表も含む。
    pub(super) fn table_names(&self, tx: &Transaction) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        let mut tcat = TableScan::new(tx, TBLCAT, Arc::clone(&self.tcat_layout))?;
        while tcat.next()? {
            names.push(tcat.get_string("tblname")?);
        }
        Ok(names)
    }

    fn slot_size_of(&self, tblname: &str, tx: &Transaction) -> io::Result<Option<usize>> {
        let mut tcat = TableScan::new(tx, TBLCAT, Arc::clone(&self.tcat_layout))?;
        while tcat.next()? {
            if tcat.get_string("tblname")? == tblname {
                return Ok(Some(from_stored(tcat.get_int("slotsize")?)?));
            }
        }
        Ok(None)
    }
}

pub(super) fn check_name(name: &str) -> io::Result<()> {
    if name.len() > MAX_NAME {
        return Err(invalid(format!(
            "the name {name} is longer than {MAX_NAME} bytes"
        )));
    }
    Ok(())
}

fn to_stored(value: usize) -> io::Result<i32> {
    i32::try_from(value).map_err(|_| invalid(format!("{value} does not fit")))
}

fn from_stored(value: i32) -> io::Result<usize> {
    usize::try_from(value).map_err(|_| corrupt(format!("negative size {value}")))
}

pub(super) fn invalid(detail: String) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, detail)
}

fn corrupt(detail: String) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, format!("catalog: {detail}"))
}
