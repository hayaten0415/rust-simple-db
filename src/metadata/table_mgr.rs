use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::sync::Arc;

use crate::query::{Scan, UpdateScan};
use crate::record::{FieldType, Layout, Schema, TableScan};
use crate::tx::Transaction;

/// 表やフィールドの名前の最大の長さ(UTF-8のバイト数)。
pub const MAX_NAME: usize = 16;

const TBLCAT: &str = "tblcat";
const FLDCAT: &str = "fldcat";

const TYPE_INTEGER: i32 = 4;
const TYPE_VARCHAR: i32 = 12;

/// カタログの表が入るファイルの番号。ほかの表には渡さないので、ロールバックの後も
/// 同じ表のものであり続ける。だからマネージャーは、これをトランザクションをまたいで持てる。
const TBLCAT_FILE: usize = 0;
const FLDCAT_FILE: usize = 1;
pub(super) const VIEWCAT_FILE: usize = 2;
pub(super) const IDXCAT_FILE: usize = 3;
const FIRST_USER_FILE: usize = 4;

/// ここまでに使ったファイルの番号を、ブロックの数で覚えるファイル。中身は使わない。
const FILE_IDS: &str = "fileids";

/// 表のレイアウトと、レコードが入っているファイル。
///
/// ファイルの名前は、表の名前からは作らない。表の名前がファイルシステムに届くと、
/// 一時ファイルとして消される名前や、ディレクトリの外を指す名前を、利用者が付けられる。
#[derive(Clone)]
pub(super) struct StoredTable {
    layout: Arc<Layout>,
    file: String,
}

impl StoredTable {
    fn new(layout: Layout, file_id: usize) -> Self {
        Self {
            layout: Arc::new(layout),
            file: format!("tbl{file_id}"),
        }
    }

    pub(super) fn open<'a>(&self, tx: &'a Transaction) -> io::Result<TableScan<'a>> {
        TableScan::new(tx, &self.file, Arc::clone(&self.layout))
    }
}

/// あるトランザクションがカタログから読んだ、表を開くのに要るもの。
///
/// 読んだトランザクションが終わると使えない。そのトランザクションがロールバックされると、
/// ここに書かれた表は、カタログに無いかもしれないため。
///
/// ```
/// # use std::sync::Arc;
/// # use rust_simple_db::{buffer::BufferMgr, file::FileMgr, log::LogMgr};
/// # use rust_simple_db::metadata::TableMgr;
/// # use rust_simple_db::tx::{LockTable, Transaction};
/// # let dir = tempfile::TempDir::new().unwrap();
/// # let fm = Arc::new(FileMgr::new(&dir.path().join("db"), 400).unwrap());
/// # let lm = Arc::new(LogMgr::new(Arc::clone(&fm), "simpledb.log").unwrap());
/// # let bm = Arc::new(BufferMgr::new(Arc::clone(&fm), Arc::clone(&lm), 8));
/// # let tx = Transaction::new(fm, lm, bm, Arc::new(LockTable::new())).unwrap();
/// let tm = TableMgr::new(&tx).unwrap();
/// let table = tm.get_table_info("tblcat", &tx).unwrap().unwrap();
/// let scan = table.open().unwrap();
/// drop(scan);
/// tx.rollback().unwrap();
/// ```
///
/// ```compile_fail
/// # use std::sync::Arc;
/// # use rust_simple_db::{buffer::BufferMgr, file::FileMgr, log::LogMgr};
/// # use rust_simple_db::metadata::TableMgr;
/// # use rust_simple_db::tx::{LockTable, Transaction};
/// # let dir = tempfile::TempDir::new().unwrap();
/// # let fm = Arc::new(FileMgr::new(&dir.path().join("db"), 400).unwrap());
/// # let lm = Arc::new(LogMgr::new(Arc::clone(&fm), "simpledb.log").unwrap());
/// # let bm = Arc::new(BufferMgr::new(Arc::clone(&fm), Arc::clone(&lm), 8));
/// # let tx = Transaction::new(fm, lm, bm, Arc::new(LockTable::new())).unwrap();
/// let tm = TableMgr::new(&tx).unwrap();
/// let table = tm.get_table_info("tblcat", &tx).unwrap().unwrap();
/// tx.rollback().unwrap();
/// let scan = table.open().unwrap();
/// ```
#[derive(Clone)]
pub struct TableInfo<'a> {
    tx: &'a Transaction,
    table: StoredTable,
}

impl<'a> TableInfo<'a> {
    pub fn layout(&self) -> &Arc<Layout> {
        &self.table.layout
    }

    pub fn open(&self) -> io::Result<TableScan<'a>> {
        self.table.open(self.tx)
    }

    pub(super) fn tx(&self) -> &'a Transaction {
        self.tx
    }
}

/// 表のレイアウトとファイルの番号を、カタログの表 `tblcat` と `fldcat` に保存し、読み戻す。
pub struct TableMgr {
    // カタログを読むにはカタログの表を開けなければならないので、この2つだけはコードで決める。
    tcat: StoredTable,
    fcat: StoredTable,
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
            tcat: StoredTable::new(Layout::new(tcat_schema.clone()), TBLCAT_FILE),
            fcat: StoredTable::new(Layout::new(fcat_schema.clone()), FLDCAT_FILE),
        };
        // ファイルの有無では判定しない。作成の途中でクラッシュすると、
        // 復旧が行を取り消した後も、ファイルと空のブロックは残るため。
        if tm.lookup(TBLCAT, tx)?.is_none() {
            tm.insert_table(TBLCAT, &tcat_schema, TBLCAT_FILE, tx)?;
            tm.insert_table(FLDCAT, &fcat_schema, FLDCAT_FILE, tx)?;
        }
        Ok(tm)
    }

    /// カタログの表を、決まった番号のファイルに用意する。すでにあれば、何も書かない。
    ///
    /// 呼ぶ側は、返した情報をカタログを読まずに使い続ける。だから、カタログの記録が
    /// それと食い違っていたら、別の表のファイルを開く前に、ここで止める。
    pub(super) fn catalog_table(
        &self,
        name: &str,
        schema: Schema,
        file_id: usize,
        tx: &Transaction,
    ) -> io::Result<StoredTable> {
        let layout = Layout::new(schema.clone());
        check_fits_block(name, &layout, tx)?;
        match self.lookup(name, tx)? {
            None => self.insert_table(name, &schema, file_id, tx)?,
            Some(stored) if stored != (layout.slot_size(), file_id) => {
                return Err(corrupt(format!(
                    "the table {name} is recorded with slot size {} in file {}, \
                     but this version keeps it with slot size {} in file {file_id}",
                    stored.0,
                    stored.1,
                    layout.slot_size()
                )));
            }
            Some(_) => {}
        }
        Ok(StoredTable::new(layout, file_id))
    }

    /// 受け付けられない入力なら、カタログに何も書かずにエラーを返す。
    pub fn create_table(&self, tblname: &str, schema: &Schema, tx: &Transaction) -> io::Result<()> {
        check_name(tblname)?;
        for fldname in schema.fields() {
            check_name(fldname)?;
        }
        check_fits_block(tblname, &Layout::new(schema.clone()), tx)?;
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
    pub fn get_table_info<'a>(
        &self,
        tblname: &str,
        tx: &'a Transaction,
    ) -> io::Result<Option<TableInfo<'a>>> {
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
        Ok(Some(TableInfo {
            tx,
            table: StoredTable::new(layout, file_id),
        }))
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

fn check_fits_block(tblname: &str, layout: &Layout, tx: &Transaction) -> io::Result<()> {
    let slot_size = layout.slot_size();
    if slot_size > tx.block_size() {
        return Err(invalid(format!(
            "a record of table {tblname} needs {slot_size} bytes, but a block has {}",
            tx.block_size()
        )));
    }
    Ok(())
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
