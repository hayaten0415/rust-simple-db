use std::io;

use crate::query::Constant;
use crate::record::Rid;

/// 問い合わせの結果を、レコードの並びとして読む。表も、演算の結果も、同じやり方で読める。
///
/// 値を読むメソッドは、`next` が `true` を返した後にだけ呼べる。
/// 渡せるフィールド名は、`has_field` が `true` を返すものだけ。どちらも、破るとpanicする。
///
/// メソッドが `Err` を返したスキャンは、捨てる。位置が途中まで進んでいることがあり、
/// 続けて読むとレコードを飛ばしうる。
pub trait Scan {
    fn before_first(&mut self) -> io::Result<()>;
    fn next(&mut self) -> io::Result<bool>;
    fn get_int(&self, fldname: &str) -> io::Result<i32>;
    fn get_string(&self, fldname: &str) -> io::Result<String>;
    fn get_val(&self, fldname: &str) -> io::Result<Constant>;
    fn has_field(&self, fldname: &str) -> bool;
}

/// 今のレコードが、表に保存された1つのレコードに対応しているスキャン。
/// 更新は、そのレコードへの更新になる。
pub trait UpdateScan: Scan {
    fn set_int(&mut self, fldname: &str, val: i32) -> io::Result<()>;
    fn set_string(&mut self, fldname: &str, val: &str) -> io::Result<()>;
    /// フィールドの型と違う値は、何も書かずに `InvalidInput` で断る。
    fn set_val(&mut self, fldname: &str, val: &Constant) -> io::Result<()>;
    fn insert(&mut self) -> io::Result<()>;
    fn delete(&mut self) -> io::Result<()>;
    fn rid(&self) -> Rid;
    fn move_to_rid(&mut self, rid: Rid) -> io::Result<()>;
}

/// 箱に入れたスキャンも、スキャンとして使える。型が実行時に決まる木を組むのに使う。
impl<S: Scan + ?Sized> Scan for Box<S> {
    fn before_first(&mut self) -> io::Result<()> {
        (**self).before_first()
    }

    fn next(&mut self) -> io::Result<bool> {
        (**self).next()
    }

    fn get_int(&self, fldname: &str) -> io::Result<i32> {
        (**self).get_int(fldname)
    }

    fn get_string(&self, fldname: &str) -> io::Result<String> {
        (**self).get_string(fldname)
    }

    fn get_val(&self, fldname: &str) -> io::Result<Constant> {
        (**self).get_val(fldname)
    }

    fn has_field(&self, fldname: &str) -> bool {
        (**self).has_field(fldname)
    }
}

impl<S: UpdateScan + ?Sized> UpdateScan for Box<S> {
    fn set_int(&mut self, fldname: &str, val: i32) -> io::Result<()> {
        (**self).set_int(fldname, val)
    }

    fn set_string(&mut self, fldname: &str, val: &str) -> io::Result<()> {
        (**self).set_string(fldname, val)
    }

    fn set_val(&mut self, fldname: &str, val: &Constant) -> io::Result<()> {
        (**self).set_val(fldname, val)
    }

    fn insert(&mut self) -> io::Result<()> {
        (**self).insert()
    }

    fn delete(&mut self) -> io::Result<()> {
        (**self).delete()
    }

    fn rid(&self) -> Rid {
        (**self).rid()
    }

    fn move_to_rid(&mut self, rid: Rid) -> io::Result<()> {
        (**self).move_to_rid(rid)
    }
}
