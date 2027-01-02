use std::io;

use crate::query::{Constant, Predicate, Scan, UpdateScan};
use crate::record::Rid;

/// 下のスキャンのレコードのうち、述語を満たすものだけを見せる。
///
/// 下のスキャンが更新できるときは、`SelectScan` 越しに更新できる。
///
/// ```
/// use rust_simple_db::query::{Predicate, SelectScan, UpdateScan};
/// use rust_simple_db::record::TableScan;
///
/// fn rename(table: TableScan<'_>) -> std::io::Result<()> {
///     let mut selected = SelectScan::new(table, Predicate::default());
///     selected.set_string("sname", "x")
/// }
/// ```
///
/// 更新できないスキャンの上では、更新するメソッドが無い。
///
/// ```compile_fail,E0599
/// use rust_simple_db::query::{Predicate, ProjectScan, SelectScan, UpdateScan};
/// use rust_simple_db::record::TableScan;
///
/// fn rename(table: TableScan<'_>) -> std::io::Result<()> {
///     let projected = ProjectScan::new(table, vec!["sname".to_string()]);
///     let mut selected = SelectScan::new(projected, Predicate::default());
///     selected.set_string("sname", "x")
/// }
/// ```
pub struct SelectScan<S> {
    scan: S,
    pred: Predicate,
}

impl<S: Scan> SelectScan<S> {
    pub fn new(scan: S, pred: Predicate) -> Self {
        Self { scan, pred }
    }
}

impl<S: Scan> Scan for SelectScan<S> {
    fn before_first(&mut self) -> io::Result<()> {
        self.scan.before_first()
    }

    fn next(&mut self) -> io::Result<bool> {
        while self.scan.next()? {
            if self.pred.is_satisfied(&self.scan)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn get_int(&self, fldname: &str) -> io::Result<i32> {
        self.scan.get_int(fldname)
    }

    fn get_string(&self, fldname: &str) -> io::Result<String> {
        self.scan.get_string(fldname)
    }

    fn get_val(&self, fldname: &str) -> io::Result<Constant> {
        self.scan.get_val(fldname)
    }

    fn has_field(&self, fldname: &str) -> bool {
        self.scan.has_field(fldname)
    }
}

/// 下のスキャンが更新できるときだけ、更新できる。更新は、下のレコードにそのまま届く。
///
/// `insert` したレコードが述語を満たすかは調べない。
impl<S: UpdateScan> UpdateScan for SelectScan<S> {
    fn set_int(&mut self, fldname: &str, val: i32) -> io::Result<()> {
        self.scan.set_int(fldname, val)
    }

    fn set_string(&mut self, fldname: &str, val: &str) -> io::Result<()> {
        self.scan.set_string(fldname, val)
    }

    fn set_val(&mut self, fldname: &str, val: &Constant) -> io::Result<()> {
        self.scan.set_val(fldname, val)
    }

    fn insert(&mut self) -> io::Result<()> {
        self.scan.insert()
    }

    fn delete(&mut self) -> io::Result<()> {
        self.scan.delete()
    }

    fn rid(&self) -> Rid {
        self.scan.rid()
    }

    fn move_to_rid(&mut self, rid: Rid) -> io::Result<()> {
        self.scan.move_to_rid(rid)
    }
}
