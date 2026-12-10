//! The values the proof of a loop variant knows (ADR 0155, "Values"): sums of
//! constants, of what a local held where a path started and of the length of a
//! slice, modulo `2^w`; and the `bool`s that compare two of them.

use std::collections::BTreeMap;

use crate::mir::BinOp;

/// The bits of an integer of `bits` bits.
pub(super) fn mask(bits: u32) -> u64 {
    if bits >= 64 {
        u64::MAX
    } else {
        (1 << bits) - 1
    }
}

/// What a value is made of besides constants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Atom {
    /// `x₀`: what the local with this number held where the path started.
    Start(u32),
    /// The length of the slice in the local with this number, which no block
    /// of the loop writes.
    Len(u32),
}

/// A value of an unsigned integer type of `bits` bits: a constant plus
/// multiples of atoms, all modulo `2^bits`. Two values are **the same** when
/// these are the same, which is what makes them the same number whatever the
/// atoms stand for. A coefficient of 0 is not kept, so that the same value has
/// one form.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Val {
    bits: u32,
    constant: u64,
    terms: BTreeMap<Atom, u64>,
}

impl Val {
    pub(super) fn constant(bits: u32, value: u64) -> Val {
        Val {
            bits,
            constant: value & mask(bits),
            terms: BTreeMap::new(),
        }
    }

    pub(super) fn atom(bits: u32, atom: Atom) -> Val {
        Val {
            bits,
            constant: 0,
            terms: BTreeMap::from([(atom, 1)]),
        }
    }

    pub(super) fn bits(&self) -> u32 {
        self.bits
    }

    /// The value, when it has no atom.
    pub(super) fn as_constant(&self) -> Option<u64> {
        self.terms.is_empty().then_some(self.constant)
    }

    /// `self + other`, which wraps (ADR 0007); none for two widths.
    pub(super) fn add(&self, other: &Val) -> Option<Val> {
        self.combine(other, u64::wrapping_add)
    }

    /// `self - other`, which wraps (ADR 0007); none for two widths.
    pub(super) fn sub(&self, other: &Val) -> Option<Val> {
        self.combine(other, u64::wrapping_sub)
    }

    fn combine(&self, other: &Val, op: fn(u64, u64) -> u64) -> Option<Val> {
        if self.bits != other.bits {
            return None;
        }
        let m = mask(self.bits);
        let mut terms = self.terms.clone();
        for (&atom, &coefficient) in &other.terms {
            let own = terms.get(&atom).copied().unwrap_or(0);
            terms.insert(atom, op(own, coefficient) & m);
        }
        // `a - b` negates the atoms only `b` has: they were 0 in `self`.
        terms.retain(|_, coefficient| *coefficient != 0);
        Some(Val {
            bits: self.bits,
            constant: op(self.constant, other.constant) & m,
            terms,
        })
    }

    /// Whether every atom of the value is one of `other`'s.
    pub(super) fn mentions_only(&self, other: &Val) -> bool {
        self.terms.keys().all(|atom| other.terms.contains_key(atom))
    }
}

/// How two values compare. `a > b` is `b < a` and `a >= b` is `b <= a`, so
/// that a comparison has one form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Cmp {
    Lt,
    Le,
    Eq,
    Ne,
}

/// The value of a `bool` the proof knows: a constant, or a comparison of two
/// known values.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Truth {
    Const(bool),
    Cmp(Cmp, Val, Val),
}

impl Truth {
    /// The `bool` that the comparison `op` of `a` and `b` gives, or none when
    /// `op` is no comparison or the values have two widths. A comparison whose
    /// answer the values settle is a constant: two constants, a value with
    /// itself, and `==` and `!=` of two values that differ by a constant.
    pub(super) fn compare(op: BinOp, a: Val, b: Val) -> Option<Truth> {
        if a.bits != b.bits {
            return None;
        }
        let (cmp, a, b) = match op {
            BinOp::Lt => (Cmp::Lt, a, b),
            BinOp::Le => (Cmp::Le, a, b),
            BinOp::Gt => (Cmp::Lt, b, a),
            BinOp::Ge => (Cmp::Le, b, a),
            BinOp::Eq => (Cmp::Eq, a, b),
            BinOp::Ne => (Cmp::Ne, a, b),
            _ => return None,
        };
        if let (Some(x), Some(y)) = (a.as_constant(), b.as_constant()) {
            return Some(Truth::Const(match cmp {
                Cmp::Lt => x < y,
                Cmp::Le => x <= y,
                Cmp::Eq => x == y,
                Cmp::Ne => x != y,
            }));
        }
        let apart = a.sub(&b)?.as_constant().map(|difference| difference != 0);
        match (cmp, apart) {
            (Cmp::Lt, _) if a == b => Some(Truth::Const(false)),
            (Cmp::Le, _) if a == b => Some(Truth::Const(true)),
            (Cmp::Eq, Some(apart)) => Some(Truth::Const(!apart)),
            (Cmp::Ne, Some(apart)) => Some(Truth::Const(apart)),
            _ => Some(Truth::Cmp(cmp, a, b)),
        }
    }

    /// `!self`: `!(a < b)` is `b <= a`, `!(a <= b)` is `b < a`.
    pub(super) fn not(self) -> Truth {
        match self {
            Truth::Const(value) => Truth::Const(!value),
            Truth::Cmp(Cmp::Lt, a, b) => Truth::Cmp(Cmp::Le, b, a),
            Truth::Cmp(Cmp::Le, a, b) => Truth::Cmp(Cmp::Lt, b, a),
            Truth::Cmp(Cmp::Eq, a, b) => Truth::Cmp(Cmp::Ne, a, b),
            Truth::Cmp(Cmp::Ne, a, b) => Truth::Cmp(Cmp::Eq, a, b),
        }
    }
}

/// What the proof knows of a local at a point of a path.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Slot {
    Int(Val),
    Bool(Truth),
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn constant(bits: u32, value: u64) -> Val {
        Val::constant(bits, value)
    }

    fn x(bits: u32, local: u32) -> Val {
        Val::atom(bits, Atom::Start(local))
    }

    #[test]
    fn a_constant_is_taken_modulo_the_width() {
        assert_eq!(constant(8, 256), constant(8, 0));
        assert_eq!(constant(8, 300), constant(8, 44));
        assert_ne!(constant(64, 256), constant(64, 0));
        assert_eq!(constant(64, u64::MAX).as_constant(), Some(u64::MAX));
    }

    #[test]
    fn values_are_the_same_modulo_two_to_the_width() {
        // `x + 255` and `x - 1` are one value at `u8`, and two at `u64`.
        let wrapped = x(8, 1).add(&constant(8, 255)).unwrap();
        let minus_one = x(8, 1).sub(&constant(8, 1)).unwrap();
        assert_eq!(wrapped, minus_one);
        let wide = x(64, 1).add(&constant(64, 255)).unwrap();
        let wide_minus_one = x(64, 1).sub(&constant(64, 1)).unwrap();
        assert_ne!(wide, wide_minus_one);
        // `x + (2^64 - 1)` is `x - 1` at `u64`.
        let all_ones = x(64, 1).add(&constant(64, u64::MAX)).unwrap();
        assert_eq!(all_ones, wide_minus_one);
    }

    #[test]
    fn a_sum_that_cancels_is_a_constant() {
        let n = x(32, 1);
        let i = x(32, 2);
        let difference = n.sub(&i).unwrap();
        // `(n - i) + i - n` is 0, `(n - i) - (n - i)` too.
        let back = difference.add(&i).unwrap().sub(&n).unwrap();
        assert_eq!(back.as_constant(), Some(0));
        assert_eq!(difference.sub(&difference).unwrap().as_constant(), Some(0));
        // `(n - (i + 4)) - (n - i)` is `-4`, which is `2^32 - 4`.
        let later = n.sub(&i.add(&constant(32, 4)).unwrap()).unwrap();
        assert_eq!(
            later.sub(&difference).unwrap().as_constant(),
            Some((1 << 32) - 4)
        );
    }

    #[test]
    fn a_wrap_of_a_coefficient_removes_the_atom() {
        // At `u8`, `x + x + ... + x`, 256 times, is 0.
        let mut sum = constant(8, 0);
        for _ in 0..256 {
            sum = sum.add(&x(8, 1)).unwrap();
        }
        assert_eq!(sum, constant(8, 0));
        assert_eq!(sum.as_constant(), Some(0));
    }

    #[test]
    fn two_widths_make_no_value() {
        assert_eq!(x(8, 1).add(&x(16, 1)), None);
        assert_eq!(constant(32, 1).sub(&constant(64, 1)), None);
    }

    #[test]
    fn a_length_is_not_a_start_value() {
        let start = Val::atom(32, Atom::Start(1));
        let length = Val::atom(32, Atom::Len(1));
        assert_ne!(start, length);
        assert_eq!(start.sub(&length).unwrap().as_constant(), None);
    }

    #[test]
    fn a_value_mentions_only_the_atoms_of_another() {
        let n = x(32, 1);
        let i = x(32, 2);
        let difference = n.sub(&i).unwrap();
        assert!(difference.mentions_only(&difference));
        assert!(n.mentions_only(&difference));
        assert!(constant(32, 7).mentions_only(&n));
        assert!(!difference.mentions_only(&n));
        assert!(!x(32, 3).mentions_only(&difference));
    }

    #[test]
    fn comparisons_have_one_form() {
        let a = x(32, 1);
        let b = x(32, 2);
        let lt = Truth::compare(BinOp::Lt, a.clone(), b.clone());
        assert_eq!(lt, Truth::compare(BinOp::Gt, b.clone(), a.clone()));
        let le = Truth::compare(BinOp::Le, a.clone(), b.clone());
        assert_eq!(le, Truth::compare(BinOp::Ge, b.clone(), a.clone()));
        assert_eq!(
            lt.clone().unwrap().not(),
            Truth::compare(BinOp::Ge, a.clone(), b.clone()).unwrap()
        );
        assert_eq!(
            le.unwrap().not(),
            Truth::compare(BinOp::Gt, a.clone(), b.clone()).unwrap()
        );
        assert_eq!(
            Truth::compare(BinOp::Eq, a.clone(), b.clone())
                .unwrap()
                .not(),
            Truth::compare(BinOp::Ne, a, b).unwrap()
        );
        assert_eq!(Truth::compare(BinOp::Add, x(32, 1), x(32, 2)), None);
        assert_eq!(Truth::compare(BinOp::Lt, x(32, 1), x(8, 2)), None);
    }

    #[test]
    fn a_comparison_the_values_settle_is_a_constant() {
        let n = x(8, 1);
        let truth = |op, a: &Val, b: &Val| Truth::compare(op, a.clone(), b.clone()).unwrap();
        // Two constants.
        assert_eq!(
            truth(BinOp::Lt, &constant(8, 3), &constant(8, 4)),
            Truth::Const(true)
        );
        assert_eq!(
            truth(BinOp::Ge, &constant(8, 3), &constant(8, 4)),
            Truth::Const(false)
        );
        // A value and itself.
        assert_eq!(truth(BinOp::Lt, &n, &n), Truth::Const(false));
        assert_eq!(truth(BinOp::Le, &n, &n), Truth::Const(true));
        assert_eq!(truth(BinOp::Eq, &n, &n), Truth::Const(true));
        assert_eq!(truth(BinOp::Ne, &n, &n), Truth::Const(false));
        // Two values that differ by a constant are equal or never equal, but
        // `<` of them depends on the wrap.
        let next = n.add(&constant(8, 1)).unwrap();
        assert_eq!(truth(BinOp::Eq, &n, &next), Truth::Const(false));
        assert_eq!(truth(BinOp::Ne, &n, &next), Truth::Const(true));
        assert!(matches!(truth(BinOp::Lt, &n, &next), Truth::Cmp(..)));
        let same = n.add(&constant(8, 256)).unwrap();
        assert_eq!(truth(BinOp::Eq, &n, &same), Truth::Const(true));
    }
}
