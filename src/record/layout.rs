use std::collections::HashMap;

use crate::file::Page;
use crate::record::{FieldType, Schema};

const INT_BYTES: usize = 4;
/// スロットの先頭に置く、空きか使用中かの印。
const FLAG_BYTES: usize = INT_BYTES;

/// スロットの中で、各フィールドがどこにあるかを持つ。
pub struct Layout {
    schema: Schema,
    offsets: HashMap<String, usize>,
    slot_size: usize,
}

impl Layout {
    pub fn new(schema: Schema) -> Self {
        let mut offsets = HashMap::new();
        let mut pos = FLAG_BYTES;
        for fldname in schema.fields() {
            offsets.insert(fldname.clone(), pos);
            pos += match schema.field_type(fldname) {
                FieldType::Integer => INT_BYTES,
                FieldType::Varchar(length) => Page::max_length(length),
            };
        }
        Self {
            schema,
            offsets,
            slot_size: pos,
        }
    }

    /// 表を作ったときに計算した値を、保存先から読み戻して使う。
    pub fn from_stored(schema: Schema, offsets: HashMap<String, usize>, slot_size: usize) -> Self {
        Self {
            schema,
            offsets,
            slot_size,
        }
    }

    pub fn schema(&self) -> &Schema {
        &self.schema
    }

    pub fn offset(&self, fldname: &str) -> usize {
        match self.offsets.get(fldname) {
            Some(offset) => *offset,
            None => panic!("the layout has no field named {fldname}"),
        }
    }

    pub fn slot_size(&self) -> usize {
        self.slot_size
    }
}
