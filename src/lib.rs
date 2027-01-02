//! Sciore著『Database Design and Implementation, 2nd Edition』のSimpleDBをベースにした教育用RDBMS。
//!
//! モジュールは本書の章に対応させて段階的に追加する。現在の進捗は `LEARNING.md` を参照。

pub mod buffer;
pub mod file;
pub mod log;
pub mod metadata;
pub mod query;
pub mod record;
pub mod tx;
