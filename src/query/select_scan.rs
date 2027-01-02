use std::io;

use crate::query::{Constant, Predicate, Scan};

/// 下のスキャンのレコードのうち、述語を満たすものだけを見せる。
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
