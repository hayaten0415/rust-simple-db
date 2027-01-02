use std::io;

use crate::query::{Constant, Scan};

/// 値を1つ与えるもの。定数はそのまま、フィールドは今のレコードから読む。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expression {
    Constant(Constant),
    Field(String),
}

impl Expression {
    pub fn evaluate<S: Scan + ?Sized>(&self, scan: &S) -> io::Result<Constant> {
        match self {
            Expression::Constant(val) => Ok(val.clone()),
            Expression::Field(fldname) => scan.get_val(fldname),
        }
    }
}

/// 2つの式が等しい、という条件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    lhs: Expression,
    rhs: Expression,
}

impl Term {
    pub fn new(lhs: Expression, rhs: Expression) -> Self {
        Self { lhs, rhs }
    }

    pub fn is_satisfied<S: Scan + ?Sized>(&self, scan: &S) -> io::Result<bool> {
        Ok(self.lhs.evaluate(scan)? == self.rhs.evaluate(scan)?)
    }
}

/// すべての項が成り立つ、という条件。項が無ければ、どのレコードも満たす。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Predicate {
    terms: Vec<Term>,
}

impl Predicate {
    pub fn new(terms: Vec<Term>) -> Self {
        Self { terms }
    }

    pub fn is_satisfied<S: Scan + ?Sized>(&self, scan: &S) -> io::Result<bool> {
        for term in &self.terms {
            if !term.is_satisfied(scan)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
