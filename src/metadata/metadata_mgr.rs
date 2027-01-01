use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::sync::Arc;

use crate::metadata::{IndexInfo, IndexMgr, StatInfo, StatMgr, TableInfo, TableMgr, ViewMgr};
use crate::record::Schema;
use crate::tx::Transaction;

/// 4種類のメタデータの窓口。上の層は、これだけを使う。
pub struct MetadataMgr {
    tbl_mgr: Arc<TableMgr>,
    view_mgr: ViewMgr,
    stat_mgr: Arc<StatMgr>,
    idx_mgr: IndexMgr,
}

impl MetadataMgr {
    /// カタログがまだ無ければ作る。呼ぶ側は、復旧を済ませてから呼び、戻ったらコミットする。
    pub fn new(tx: &Transaction) -> io::Result<Self> {
        let tbl_mgr = Arc::new(TableMgr::new(tx)?);
        let view_mgr = ViewMgr::new(&tbl_mgr, tx)?;
        let stat_mgr = Arc::new(StatMgr::new(Arc::clone(&tbl_mgr), tx)?);
        let idx_mgr = IndexMgr::new(Arc::clone(&tbl_mgr), Arc::clone(&stat_mgr), tx)?;
        Ok(Self {
            tbl_mgr,
            view_mgr,
            stat_mgr,
            idx_mgr,
        })
    }

    pub fn create_table(&self, tblname: &str, schema: &Schema, tx: &Transaction) -> io::Result<()> {
        // 問い合わせに出てくる名前は、表とビューのどちらかに決まらなければならない。
        if self.view_mgr.get_view_def(tblname, tx)?.is_some() {
            return Err(taken(format!("a view named {tblname} already exists")));
        }
        self.tbl_mgr.create_table(tblname, schema, tx)
    }

    pub fn get_table_info(&self, tblname: &str, tx: &Transaction) -> io::Result<Option<TableInfo>> {
        self.tbl_mgr.get_table_info(tblname, tx)
    }

    pub fn create_view(&self, viewname: &str, viewdef: &str, tx: &Transaction) -> io::Result<()> {
        if self.tbl_mgr.get_table_info(viewname, tx)?.is_some() {
            return Err(taken(format!("a table named {viewname} already exists")));
        }
        self.view_mgr.create_view(viewname, viewdef, tx)
    }

    pub fn get_view_def(&self, viewname: &str, tx: &Transaction) -> io::Result<Option<String>> {
        self.view_mgr.get_view_def(viewname, tx)
    }

    pub fn create_index(
        &self,
        idxname: &str,
        tblname: &str,
        fldname: &str,
        tx: &Transaction,
    ) -> io::Result<()> {
        self.idx_mgr.create_index(idxname, tblname, fldname, tx)
    }

    pub fn get_index_info(
        &self,
        tblname: &str,
        tx: &Transaction,
    ) -> io::Result<HashMap<String, IndexInfo>> {
        self.idx_mgr.get_index_info(tblname, tx)
    }

    pub fn get_stat_info(
        &self,
        tblname: &str,
        table: &TableInfo,
        tx: &Transaction,
    ) -> io::Result<StatInfo> {
        self.stat_mgr.get_stat_info(tblname, table, tx)
    }
}

fn taken(detail: String) -> io::Error {
    io::Error::new(ErrorKind::AlreadyExists, detail)
}
