use std::io;

use crate::query::{Constant, Scan};

/// 下のスキャンのレコードを、挙げたフィールドだけにして見せる。重複は除かない。
///
/// 更新はできない。
pub struct ProjectScan<S> {
    scan: S,
    fields: Vec<String>,
}

impl<S: Scan> ProjectScan<S> {
    pub fn new(scan: S, fields: Vec<String>) -> Self {
        Self { scan, fields }
    }

    fn check(&self, fldname: &str) {
        assert!(
            self.has_field(fldname),
            "the scan has no field named {fldname}"
        );
    }
}

impl<S: Scan> Scan for ProjectScan<S> {
    fn before_first(&mut self) -> io::Result<()> {
        self.scan.before_first()
    }

    fn next(&mut self) -> io::Result<bool> {
        self.scan.next()
    }

    fn get_int(&self, fldname: &str) -> io::Result<i32> {
        self.check(fldname);
        self.scan.get_int(fldname)
    }

    fn get_string(&self, fldname: &str) -> io::Result<String> {
        self.check(fldname);
        self.scan.get_string(fldname)
    }

    fn get_val(&self, fldname: &str) -> io::Result<Constant> {
        self.check(fldname);
        self.scan.get_val(fldname)
    }

    fn has_field(&self, fldname: &str) -> bool {
        self.fields.iter().any(|field| field == fldname) && self.scan.has_field(fldname)
    }
}
