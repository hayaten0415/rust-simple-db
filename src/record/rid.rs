use std::fmt;

/// ファイルの中でレコードを指す。レコードは動かないので、消されるまで変わらない。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rid {
    blknum: i32,
    slot: usize,
}

impl Rid {
    pub fn new(blknum: i32, slot: usize) -> Self {
        Self { blknum, slot }
    }

    pub fn block_number(&self) -> i32 {
        self.blknum
    }

    pub fn slot(&self) -> usize {
        self.slot
    }
}

impl fmt::Display for Rid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}, {}]", self.blknum, self.slot)
    }
}
