use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::sync::Arc;

use crate::metadata::table_mgr::check_name;
use crate::metadata::{MAX_NAME, StatInfo, StatMgr, TableMgr};
use crate::record::{Layout, Schema, TableScan};
use crate::tx::Transaction;

const IDXCAT: &str = "idxcat";

/// 1つのインデックスについて、プランナーが知りたいことを持つ。
pub struct IndexInfo {
    idxname: String,
    fldname: String,
    idx_layout: Layout,
    si: StatInfo,
}

impl IndexInfo {
    fn new(idxname: String, fldname: String, tbl_schema: &Schema, si: StatInfo) -> Self {
        // インデックスのレコードは、検索する値と、その値を持つレコードの場所の組になる。
        let mut schema = Schema::new();
        schema.add_int_field("block");
        schema.add_int_field("id");
        schema.add_field("dataval", tbl_schema.field_type(&fldname));
        Self {
            idxname,
            fldname,
            idx_layout: Layout::new(schema),
            si,
        }
    }

    pub fn index_name(&self) -> &str {
        &self.idxname
    }

    pub fn field_name(&self) -> &str {
        &self.fldname
    }

    pub fn index_layout(&self) -> &Layout {
        &self.idx_layout
    }

    /// 1つの値で検索したときに、一致するレコードの数の見積もり。
    pub fn records_output(&self) -> usize {
        self.si.records_output() / self.si.distinct_values(&self.fldname)
    }

    /// 検索の結果に現れる、異なる値の数の見積もり。検索に使ったフィールドは、1つの値しか持たない。
    pub fn distinct_values(&self, fldname: &str) -> usize {
        if fldname == self.fldname {
            1
        } else {
            self.si.distinct_values(fldname)
        }
    }
}

/// インデックスの名前と、それが張られた表とフィールドを、カタログの表 `idxcat` に保存する。
pub struct IndexMgr {
    layout: Arc<Layout>,
    tbl_mgr: Arc<TableMgr>,
    stat_mgr: Arc<StatMgr>,
}

impl IndexMgr {
    /// `idxcat` がまだ無ければ作る。
    pub fn new(
        tbl_mgr: Arc<TableMgr>,
        stat_mgr: Arc<StatMgr>,
        tx: &Transaction,
    ) -> io::Result<Self> {
        let layout = match tbl_mgr.get_layout(IDXCAT, tx)? {
            Some(layout) => layout,
            None => {
                let mut schema = Schema::new();
                schema.add_string_field("indexname", MAX_NAME);
                schema.add_string_field("tablename", MAX_NAME);
                schema.add_string_field("fieldname", MAX_NAME);
                tbl_mgr.create_table(IDXCAT, &schema, tx)?;
                Layout::new(schema)
            }
        };
        Ok(Self {
            layout: Arc::new(layout),
            tbl_mgr,
            stat_mgr,
        })
    }

    /// 受け付けられない入力なら、カタログに何も書かずにエラーを返す。
    pub fn create_index(
        &self,
        idxname: &str,
        tblname: &str,
        fldname: &str,
        tx: &Transaction,
    ) -> io::Result<()> {
        check_name(idxname)?;
        let Some(tbl_layout) = self.tbl_mgr.get_layout(tblname, tx)? else {
            return Err(not_found(format!("table {tblname} does not exist")));
        };
        if !tbl_layout.schema().has_field(fldname) {
            return Err(not_found(format!(
                "table {tblname} has no field named {fldname}"
            )));
        }
        for (other_idx, other_tbl, other_fld) in self.entries(tx)? {
            if other_idx == idxname {
                return Err(exists(format!("index {idxname} already exists")));
            }
            // 1つのフィールドに2つあると、フィールド名で引く対応表から片方が見えなくなる。
            if other_tbl == tblname && other_fld == fldname {
                return Err(exists(format!(
                    "field {fldname} of table {tblname} already has index {other_idx}"
                )));
            }
        }

        let mut icat = TableScan::new(tx, IDXCAT, Arc::clone(&self.layout))?;
        icat.insert()?;
        icat.set_string("indexname", idxname)?;
        icat.set_string("tablename", tblname)?;
        icat.set_string("fieldname", fldname)
    }

    /// その表のインデックスを、フィールド名から引ける形で返す。無ければ空になる。
    pub fn get_index_info(
        &self,
        tblname: &str,
        tx: &Transaction,
    ) -> io::Result<HashMap<String, IndexInfo>> {
        let mut result = HashMap::new();
        let on_table: Vec<_> = self
            .entries(tx)?
            .into_iter()
            .filter(|(_, other_tbl, _)| other_tbl == tblname)
            .collect();
        if on_table.is_empty() {
            return Ok(result);
        }
        let Some(tbl_layout) = self.tbl_mgr.get_layout(tblname, tx)? else {
            return Ok(result);
        };
        let tbl_layout = Arc::new(tbl_layout);
        let si = self
            .stat_mgr
            .get_stat_info(tblname, Arc::clone(&tbl_layout), tx)?;
        for (idxname, _, fldname) in on_table {
            let info = IndexInfo::new(idxname, fldname.clone(), tbl_layout.schema(), si);
            result.insert(fldname, info);
        }
        Ok(result)
    }

    /// `idxcat` の全部の行を、(インデックス, 表, フィールド) の組で返す。
    fn entries(&self, tx: &Transaction) -> io::Result<Vec<(String, String, String)>> {
        let mut entries = Vec::new();
        let mut icat = TableScan::new(tx, IDXCAT, Arc::clone(&self.layout))?;
        while icat.next()? {
            entries.push((
                icat.get_string("indexname")?,
                icat.get_string("tablename")?,
                icat.get_string("fieldname")?,
            ));
        }
        Ok(entries)
    }
}

fn not_found(detail: String) -> io::Error {
    io::Error::new(ErrorKind::NotFound, detail)
}

fn exists(detail: String) -> io::Error {
    io::Error::new(ErrorKind::AlreadyExists, detail)
}
