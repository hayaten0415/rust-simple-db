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

/// カタログの表そのものが入るファイルの番号。カタログを読む前に分かっている必要がある。
const TBLCAT_FILE: usize = 0;
const FLDCAT_FILE: usize = 1;
const FIRST_USER_FILE: usize = 2;

/// ここまでに使ったファイルの番号を、ブロックの数で覚えるファイル。中身は使わない。
const FILE_IDS: &str = "fileids";

/// 表を開くのに要るもの。レイアウトと、レコードが入っているファイル。
///
/// ファイルの名前は、表の名前からは作らない。表の名前がファイルシステムに届くと、
/// 一時ファイルとして消される名前や、ディレクトリの外を指す名前を、利用者が付けられる。
#[derive(Clone)]
pub struct TableInfo {
    layout: Arc<Layout>,
    file: String,
}

impl TableInfo {
    fn new(layout: Layout, file_id: usize) -> Self {
        Self {
            layout: Arc::new(layout),
            file: format!("tbl{file_id}"),
        }
    }

    pub fn layout(&self) -> &Arc<Layout> {
        &self.layout
    }

    pub fn open<'a>(&self, tx: &'a Transaction) -> io::Result<TableScan<'a>> {
        TableScan::new(tx, &self.file, Arc::clone(&self.layout))
    }
}

/// 表のレイアウトとファイルの番号を、カタログの表 `tblcat` と `fldcat` に保存し、読み戻す。
pub struct TableMgr {
    // カタログを読むにはカタログの表を開けなければならないので、この2つだけはコードで決める。
    tcat: TableInfo,
    fcat: TableInfo,
}

impl TableMgr {
    /// カタログがまだ無ければ作る。
    pub fn new(tx: &Transaction) -> io::Result<Self> {
        let mut tcat_schema = Schema::new();
        tcat_schema.add_string_field("tblname", MAX_NAME);
        tcat_schema.add_int_field("slotsize");
        tcat_schema.add_int_field("fileid");

        let mut fcat_schema = Schema::new();
        fcat_schema.add_string_field("tblname", MAX_NAME);
        fcat_schema.add_string_field("fldname", MAX_NAME);
        fcat_schema.add_int_field("type");
        fcat_schema.add_int_field("length");
        fcat_schema.add_int_field("offset");

        let tm = Self {
            tcat: TableInfo::new(Layout::new(tcat_schema.clone()), TBLCAT_FILE),
            fcat: TableInfo::new(Layout::new(fcat_schema.clone()), FLDCAT_FILE),
        };
        // ファイルの有無では判定しない。作成の途中でクラッシュすると、
        // 復旧が行を取り消した後も、ファイルと空のブロックは残るため。
        if tm.lookup(TBLCAT, tx)?.is_none() {
            tm.insert_table(TBLCAT, &tcat_schema, TBLCAT_FILE, tx)?;
            tm.insert_table(FLDCAT, &fcat_schema, FLDCAT_FILE, tx)?;
        }
        Ok(tm)
    }

    /// 受け付けられない入力なら、カタログに何も書かずにエラーを返す。
    pub fn create_table(&self, tblname: &str, schema: &Schema, tx: &Transaction) -> io::Result<()> {
        check_name(tblname)?;
        for fldname in schema.fields() {
            check_name(fldname)?;
        }
        let slot_size = Layout::new(schema.clone()).slot_size();
        if slot_size > tx.block_size() {
            return Err(invalid(format!(
                "a record of table {tblname} needs {slot_size} bytes, but a block has {}",
                tx.block_size()
            )));
        }
        // 見つからなかった走査は、tblcat の全部のブロックに共有ロックを残す。
        // 同時に作ろうとした2つのトランザクションは、同じ名前を取れない。
        if self.lookup(tblname, tx)?.is_some() {
            return Err(io::Error::new(
                ErrorKind::AlreadyExists,
                format!("table {tblname} already exists"),
            ));
        }
        let file_id = new_file_id(tx)?;
        self.insert_table(tblname, schema, file_id, tx)
    }

    fn insert_table(
        &self,
        tblname: &str,
        schema: &Schema,
        file_id: usize,
        tx: &Transaction,
    ) -> io::Result<()> {
        let layout = Layout::new(schema.clone());
        // 保存できない値は、行を入れる前に見つける。
        let slot_size = to_stored(layout.slot_size())?;
        let file_id = to_stored(file_id)?;

        let mut tcat = self.tcat.open(tx)?;
        tcat.insert()?;
        tcat.set_string("tblname", tblname)?;
        tcat.set_int("slotsize", slot_size)?;
        tcat.set_int("fileid", file_id)?;
        drop(tcat);

        let mut fcat = self.fcat.open(tx)?;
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
    pub fn get_table_info(&self, tblname: &str, tx: &Transaction) -> io::Result<Option<TableInfo>> {
        let Some((slot_size, file_id)) = self.lookup(tblname, tx)? else {
            return Ok(None);
        };

        let mut schema = Schema::new();
        let mut offsets = HashMap::new();
        let mut fcat = self.fcat.open(tx)?;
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
        let layout = Layout::from_stored(schema, offsets, slot_size);
        Ok(Some(TableInfo::new(layout, file_id)))
    }

    /// カタログの表も含む。
    pub(super) fn table_names(&self, tx: &Transaction) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        let mut tcat = self.tcat.open(tx)?;
        while tcat.next()? {
            names.push(tcat.get_string("tblname")?);
        }
        Ok(names)
    }

    /// その表の、スロットの大きさとファイルの番号。
    fn lookup(&self, tblname: &str, tx: &Transaction) -> io::Result<Option<(usize, usize)>> {
        let mut tcat = self.tcat.open(tx)?;
        while tcat.next()? {
            if tcat.get_string("tblname")? == tblname {
                return Ok(Some((
                    from_stored(tcat.get_int("slotsize")?)?,
                    from_stored(tcat.get_int("fileid")?)?,
                )));
            }
        }
        Ok(None)
    }
}

/// まだどの表にも使われたことのない番号を返す。
///
/// 番号をカタログから求めると、ロールバックされた表の番号が空き、次の表が同じファイルを使う。
/// ロールバックはファイルの中身を全部は消さないので、残ったバイトが次の表のレコードに見える。
/// ブロックの追加はロールバックで戻らないので、ブロックの数で数えれば、番号は二度と出ない。
fn new_file_id(tx: &Transaction) -> io::Result<usize> {
    let used = from_stored(tx.append(FILE_IDS)?.number())?;
    Ok(FIRST_USER_FILE + used)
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
