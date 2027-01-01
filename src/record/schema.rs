use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldType {
    Integer,
    /// 文字列の最大の長さ(UTF-8のバイト数)を持つ。
    Varchar(usize),
}

/// 表を作る人が決める情報だけを持つ。バイト数や位置は `Layout` が決める。
#[derive(Debug, Clone, Default)]
pub struct Schema {
    fields: Vec<String>,
    types: HashMap<String, FieldType>,
}

impl Schema {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_field(&mut self, fldname: &str, fldtype: FieldType) {
        assert!(
            !self.has_field(fldname),
            "the schema already has a field named {fldname}"
        );
        self.fields.push(fldname.to_string());
        self.types.insert(fldname.to_string(), fldtype);
    }

    pub fn add_int_field(&mut self, fldname: &str) {
        self.add_field(fldname, FieldType::Integer);
    }

    pub fn add_string_field(&mut self, fldname: &str, length: usize) {
        self.add_field(fldname, FieldType::Varchar(length));
    }

    pub fn add(&mut self, fldname: &str, other: &Schema) {
        self.add_field(fldname, other.field_type(fldname));
    }

    pub fn add_all(&mut self, other: &Schema) {
        for fldname in other.fields() {
            self.add(fldname, other);
        }
    }

    pub fn fields(&self) -> &[String] {
        &self.fields
    }

    pub fn has_field(&self, fldname: &str) -> bool {
        self.types.contains_key(fldname)
    }

    pub fn field_type(&self, fldname: &str) -> FieldType {
        match self.types.get(fldname) {
            Some(fldtype) => *fldtype,
            None => panic!("the schema has no field named {fldname}"),
        }
    }
}
