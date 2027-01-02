use std::io::{self, ErrorKind};

use crate::metadata::table_mgr::{StoredTable, VIEWCAT_FILE, check_name, invalid};
use crate::metadata::{MAX_NAME, TableMgr};
use crate::query::{Scan, UpdateScan};
use crate::record::Schema;
use crate::tx::Transaction;

/// ビューの定義の最大の長さ(UTF-8のバイト数)。
pub const MAX_VIEWDEF: usize = 100;

const VIEWCAT: &str = "viewcat";

/// ビューの定義を、カタログの表 `viewcat` に保存し、読み戻す。
pub struct ViewMgr {
    vcat: StoredTable,
}

impl ViewMgr {
    /// `viewcat` がまだ無ければ作る。
    pub fn new(tbl_mgr: &TableMgr, tx: &Transaction) -> io::Result<Self> {
        let mut schema = Schema::new();
        schema.add_string_field("viewname", MAX_NAME);
        schema.add_string_field("viewdef", MAX_VIEWDEF);
        let vcat = tbl_mgr.catalog_table(VIEWCAT, schema, VIEWCAT_FILE, tx)?;
        Ok(Self { vcat })
    }

    /// 受け付けられない入力なら、カタログに何も書かずにエラーを返す。
    pub fn create_view(&self, viewname: &str, viewdef: &str, tx: &Transaction) -> io::Result<()> {
        check_name(viewname)?;
        if viewdef.len() > MAX_VIEWDEF {
            return Err(invalid(format!(
                "the definition of view {viewname} is longer than {MAX_VIEWDEF} bytes"
            )));
        }
        if self.get_view_def(viewname, tx)?.is_some() {
            return Err(io::Error::new(
                ErrorKind::AlreadyExists,
                format!("view {viewname} already exists"),
            ));
        }

        let mut vcat = self.vcat.open(tx)?;
        vcat.insert()?;
        vcat.set_string("viewname", viewname)?;
        vcat.set_string("viewdef", viewdef)
    }

    /// その名前のビューが無ければ `None` を返す。
    pub fn get_view_def(&self, viewname: &str, tx: &Transaction) -> io::Result<Option<String>> {
        let mut vcat = self.vcat.open(tx)?;
        while vcat.next()? {
            if vcat.get_string("viewname")? == viewname {
                return Ok(Some(vcat.get_string("viewdef")?));
            }
        }
        Ok(None)
    }
}
