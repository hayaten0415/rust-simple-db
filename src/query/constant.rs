/// フィールドに入る値。型の違う値どうしは、等しくならない。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Constant {
    Int(i32),
    Str(String),
}
