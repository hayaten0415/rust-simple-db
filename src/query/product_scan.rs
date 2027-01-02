use std::io;

use crate::query::{Constant, Scan};

/// 左のスキャンが今どこにいるか。
enum Left {
    BeforeFirst,
    OnRecord,
    /// 組み合わせを出し尽くした。`before_first` まで、ここにとどまる。
    Done,
}

/// 左のレコードと右のレコードの、すべての組み合わせを見せる。
///
/// 左の1件ごとに、右を最初から読み直す。同じ名前のフィールドが両方にあれば、左を読む。
pub struct ProductScan<L, R> {
    left: L,
    right: R,
    state: Left,
}

impl<L: Scan, R: Scan> ProductScan<L, R> {
    pub fn new(left: L, right: R) -> Self {
        Self {
            left,
            right,
            state: Left::BeforeFirst,
        }
    }

    /// 左を1件進め、右をその最初のレコードに置く。どちらかが尽きていれば `false`。
    fn next_left(&mut self) -> io::Result<bool> {
        if self.left.next()? {
            self.right.before_first()?;
            if self.right.next()? {
                self.state = Left::OnRecord;
                return Ok(true);
            }
        }
        self.state = Left::Done;
        Ok(false)
    }
}

impl<L: Scan, R: Scan> Scan for ProductScan<L, R> {
    fn before_first(&mut self) -> io::Result<()> {
        self.left.before_first()?;
        self.state = Left::BeforeFirst;
        Ok(())
    }

    fn next(&mut self) -> io::Result<bool> {
        match self.state {
            Left::Done => Ok(false),
            Left::BeforeFirst => self.next_left(),
            Left::OnRecord => Ok(self.right.next()? || self.next_left()?),
        }
    }

    fn get_int(&self, fldname: &str) -> io::Result<i32> {
        if self.left.has_field(fldname) {
            self.left.get_int(fldname)
        } else {
            self.right.get_int(fldname)
        }
    }

    fn get_string(&self, fldname: &str) -> io::Result<String> {
        if self.left.has_field(fldname) {
            self.left.get_string(fldname)
        } else {
            self.right.get_string(fldname)
        }
    }

    fn get_val(&self, fldname: &str) -> io::Result<Constant> {
        if self.left.has_field(fldname) {
            self.left.get_val(fldname)
        } else {
            self.right.get_val(fldname)
        }
    }

    fn has_field(&self, fldname: &str) -> bool {
        self.left.has_field(fldname) || self.right.has_field(fldname)
    }
}
