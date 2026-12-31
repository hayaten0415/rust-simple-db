use std::fmt;

/// ファイル名と論理ブロック番号の組で、ディスク上のブロック1個を指す(本書 Fig. 3.13)。
///
/// ブロック番号が `i32` なのは本書の `int` に合わせたもの。ログレコードにはブロック番号が
/// `Page::set_int` で書かれ、Chapter 5ではファイル末尾を表すダミーブロックに -1 を使う。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BlockId {
    filename: String,
    blknum: i32,
}

impl BlockId {
    pub fn new(filename: impl Into<String>, blknum: i32) -> Self {
        Self {
            filename: filename.into(),
            blknum,
        }
    }

    pub fn file_name(&self) -> &str {
        &self.filename
    }

    pub fn number(&self) -> i32 {
        self.blknum
    }
}

impl fmt::Display for BlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[file {}, block {}]", self.filename, self.blknum)
    }
}
