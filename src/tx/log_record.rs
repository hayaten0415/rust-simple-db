use std::io;

use crate::file::{BlockId, Page};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogRecord {
    Checkpoint,
    Start {
        txnum: i32,
    },
    Commit {
        txnum: i32,
    },
    Rollback {
        txnum: i32,
    },
    SetInt {
        txnum: i32,
        blk: BlockId,
        offset: usize,
        old_val: i32,
    },
    SetString {
        txnum: i32,
        blk: BlockId,
        offset: usize,
        old_val: String,
    },
}

const CHECKPOINT: i32 = 0;
const START: i32 = 1;
const COMMIT: i32 = 2;
const ROLLBACK: i32 = 3;
const SET_INT: i32 = 4;
const SET_STRING: i32 = 5;

const INT_BYTES: usize = 4;

impl LogRecord {
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            LogRecord::Checkpoint => encode(CHECKPOINT, None, &[]),
            LogRecord::Start { txnum } => encode(START, Some(*txnum), &[]),
            LogRecord::Commit { txnum } => encode(COMMIT, Some(*txnum), &[]),
            LogRecord::Rollback { txnum } => encode(ROLLBACK, Some(*txnum), &[]),
            LogRecord::SetInt {
                txnum,
                blk,
                offset,
                old_val,
            } => encode(
                SET_INT,
                Some(*txnum),
                &[
                    Field::Str(blk.file_name()),
                    Field::Int(blk.number()),
                    Field::Int(*offset as i32),
                    Field::Int(*old_val),
                ],
            ),
            LogRecord::SetString {
                txnum,
                blk,
                offset,
                old_val,
            } => encode(
                SET_STRING,
                Some(*txnum),
                &[
                    Field::Str(blk.file_name()),
                    Field::Int(blk.number()),
                    Field::Int(*offset as i32),
                    Field::Str(old_val),
                ],
            ),
        }
    }

    pub fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        let p = Page::from_bytes(bytes.to_vec());
        let op = p.get_int(0);
        if op == CHECKPOINT {
            return Ok(LogRecord::Checkpoint);
        }
        let txnum = p.get_int(INT_BYTES);
        match op {
            START => Ok(LogRecord::Start { txnum }),
            COMMIT => Ok(LogRecord::Commit { txnum }),
            ROLLBACK => Ok(LogRecord::Rollback { txnum }),
            SET_INT | SET_STRING => {
                let fpos = 2 * INT_BYTES;
                let filename = p.get_string(fpos);
                let bpos = fpos + Page::max_length(filename.len());
                let blk = BlockId::new(filename, p.get_int(bpos));
                let opos = bpos + INT_BYTES;
                let offset = p.get_int(opos) as usize;
                let vpos = opos + INT_BYTES;
                Ok(if op == SET_INT {
                    LogRecord::SetInt {
                        txnum,
                        blk,
                        offset,
                        old_val: p.get_int(vpos),
                    }
                } else {
                    LogRecord::SetString {
                        txnum,
                        blk,
                        offset,
                        old_val: p.get_string(vpos),
                    }
                })
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown log record kind {op}"),
            )),
        }
    }
}

enum Field<'a> {
    Int(i32),
    Str(&'a str),
}

impl Field<'_> {
    fn len(&self) -> usize {
        match self {
            Field::Int(_) => INT_BYTES,
            Field::Str(s) => Page::max_length(s.len()),
        }
    }
}

fn encode(op: i32, txnum: Option<i32>, fields: &[Field]) -> Vec<u8> {
    let header = if txnum.is_some() { 2 } else { 1 } * INT_BYTES;
    let len = header + fields.iter().map(Field::len).sum::<usize>();
    let mut p = Page::new(len);
    p.set_int(0, op);
    if let Some(txnum) = txnum {
        p.set_int(INT_BYTES, txnum);
    }
    let mut pos = header;
    for field in fields {
        match field {
            Field::Int(n) => p.set_int(pos, *n),
            Field::Str(s) => p.set_string(pos, s),
        }
        pos += field.len();
    }
    p.contents().to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every_kind() -> Vec<LogRecord> {
        let blk = BlockId::new("testfile", 3);
        vec![
            LogRecord::Checkpoint,
            LogRecord::Start { txnum: 7 },
            LogRecord::Commit { txnum: 7 },
            LogRecord::Rollback { txnum: 7 },
            LogRecord::SetInt {
                txnum: 7,
                blk: blk.clone(),
                offset: 80,
                old_val: -5,
            },
            LogRecord::SetString {
                txnum: 7,
                blk,
                offset: 40,
                old_val: "one".to_string(),
            },
        ]
    }

    #[test]
    fn a_record_decodes_to_what_was_encoded() {
        for rec in every_kind() {
            assert_eq!(LogRecord::from_bytes(&rec.to_bytes()).unwrap(), rec);
        }
    }

    #[test]
    fn a_set_string_record_lays_out_its_values_in_a_fixed_order() {
        let rec = LogRecord::SetString {
            txnum: 7,
            blk: BlockId::new("testfile", 3),
            offset: 40,
            old_val: "one".to_string(),
        };

        let p = Page::from_bytes(rec.to_bytes());

        let after_filename = 8 + Page::max_length("testfile".len());
        assert_eq!(p.get_int(0), 5);
        assert_eq!(p.get_int(4), 7);
        assert_eq!(p.get_string(8), "testfile");
        assert_eq!(p.get_int(after_filename), 3);
        assert_eq!(p.get_int(after_filename + 4), 40);
        assert_eq!(p.get_string(after_filename + 8), "one");
        assert_eq!(p.len(), after_filename + 8 + Page::max_length("one".len()));
    }

    #[test]
    fn bytes_with_an_unknown_kind_are_rejected() {
        let mut p = Page::new(8);
        p.set_int(0, 99);

        let err = LogRecord::from_bytes(p.contents()).unwrap_err();

        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}
