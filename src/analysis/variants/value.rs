//! The values the proof of a loop variant knows (ADR 0155, "Values"): sums of
//! constants, of what a local held where a path started, of the length of a
//! slice, and of quotients and remainders, modulo `2^w`; and the `bool`s that
//! compare two of them.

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

/// The most nodes an atom of a quotient or a remainder may have (the atoms of
/// the value it is made of included). A value is a tree, and a chain of `%`
/// that feed on each other doubles it with every statement; past this size the
/// result is not a value, so that the time of the proof does not depend on how
/// long a function's statements are. A sum is not capped: it only gathers atoms
/// that are already capped, and a cap that dropped a difference would drop a
/// branch that the bounds need (`Bounds::below`).
const MAX_ATOM_SIZE: usize = 64;

/// What a value is made of besides constants.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Atom {
    /// `x₀`: what the local with this number held where the path started.
    Start(u32),
    /// The length of the slice in the local with this number, which no block
    /// of the loop writes.
    Len(u32),
    /// `a / k`, for a value `a` and a constant `k` of at least 2: the integer
    /// quotient of the number that `a` is, which a sum cannot say.
    Div(Box<Val>, u64),
    /// `a % b`, for two values: computed, so that `b` is not 0 (ADR 0007).
    Rem(Box<Val>, Box<Val>),
}

impl Atom {
    /// The number of nodes of the atom: itself and what it is made of.
    fn size(&self) -> usize {
        match self {
            Atom::Start(_) | Atom::Len(_) => 1,
            Atom::Div(a, _) => 1 + a.size(),
            Atom::Rem(a, b) => 1 + a.size() + b.size(),
        }
    }

    /// Calls `f` with each `x₀` and each length that the atom is made of.
    fn for_each_leaf(&self, f: &mut impl FnMut(&Atom)) {
        match self {
            Atom::Start(_) | Atom::Len(_) => f(self),
            Atom::Div(a, _) => a.for_each_leaf(f),
            Atom::Rem(a, b) => {
                a.for_each_leaf(f);
                b.for_each_leaf(f);
            }
        }
    }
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
        for (atom, &coefficient) in &other.terms {
            let own = terms.get(atom).copied().unwrap_or(0);
            terms.insert(atom.clone(), op(own, coefficient) & m);
        }
        // `a - b` negates the atoms only `b` has: they were 0 in `self`.
        terms.retain(|_, coefficient| *coefficient != 0);
        Some(Val {
            bits: self.bits,
            constant: op(self.constant, other.constant) & m,
            terms,
        })
    }

    /// The number of nodes of the value: its atoms, and what they are made of.
    fn size(&self) -> usize {
        self.terms.keys().map(Atom::size).sum()
    }

    /// `self / k`, the integer quotient, for a constant `k`: none for 0 and
    /// where the atom would pass `MAX_ATOM_SIZE`. A quotient by 1 is the value,
    /// and one of a constant is a constant; the others are the atom `Div`, so
    /// that two quotients are the same exactly when the dividend and the
    /// divisor are.
    pub(super) fn div(&self, k: u64) -> Option<Val> {
        if k == 0 || k > mask(self.bits) {
            return None;
        }
        if k == 1 {
            return Some(self.clone());
        }
        if let Some(constant) = self.as_constant() {
            return Some(Val::constant(self.bits, constant / k));
        }
        if 1 + self.size() > MAX_ATOM_SIZE {
            return None;
        }
        Some(Val::atom(self.bits, Atom::Div(Box::new(self.clone()), k)))
    }

    /// `self % other`, the remainder: none for two widths, and for a divisor
    /// that is the constant 0, and where the atom would pass `MAX_ATOM_SIZE`.
    /// A remainder by 1 is 0, and one of two constants a constant; the others
    /// are the atom `Rem`.
    pub(super) fn rem(&self, other: &Val) -> Option<Val> {
        if self.bits != other.bits || other.as_constant() == Some(0) {
            return None;
        }
        if let Some(divisor) = other.as_constant() {
            if divisor == 1 {
                return Some(Val::constant(self.bits, 0));
            }
            if let Some(constant) = self.as_constant() {
                return Some(Val::constant(self.bits, constant % divisor));
            }
        }
        if 1 + self.size() + other.size() > MAX_ATOM_SIZE {
            return None;
        }
        Some(Val::atom(
            self.bits,
            Atom::Rem(Box::new(self.clone()), Box::new(other.clone())),
        ))
    }

    /// Calls `f` with each `x₀` and each length that the value is made of,
    /// also inside quotients and remainders.
    fn for_each_leaf(&self, f: &mut impl FnMut(&Atom)) {
        for atom in self.terms.keys() {
            atom.for_each_leaf(f);
        }
    }

    /// Whether every `x₀` and every length that the value is made of is also
    /// one of `other`'s: a quotient mentions what its dividend does.
    pub(super) fn mentions_only(&self, other: &Val) -> bool {
        let mut only = true;
        self.for_each_leaf(&mut |atom| only &= other.has_leaf(atom));
        only
    }

    /// Whether the `x₀` or the length `leaf` is among what the value is made of.
    fn has_leaf(&self, leaf: &Atom) -> bool {
        self.terms.keys().any(|atom| match atom {
            Atom::Start(_) | Atom::Len(_) => atom == leaf,
            Atom::Div(a, _) => a.has_leaf(leaf),
            Atom::Rem(a, b) => a.has_leaf(leaf) || b.has_leaf(leaf),
        })
    }

    /// The value, when it is a constant and one atom with a coefficient of 1:
    /// `constant + atom`.
    pub(super) fn constant_and_atom(&self) -> Option<(u64, &Atom)> {
        let mut terms = self.terms.iter();
        match (terms.next(), terms.next()) {
            (Some((atom, 1)), None) => Some((self.constant, atom)),
            _ => None,
        }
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

    #[test]
    fn a_quotient_is_the_same_when_dividend_and_divisor_are() {
        for bits in [8, 16, 32, 64] {
            let n = x(bits, 1);
            let half = n.div(2).unwrap();
            assert_eq!(half, n.div(2).unwrap());
            assert_ne!(half, n.div(3).unwrap());
            assert_ne!(half, x(bits, 2).div(2).unwrap());
            assert_eq!(half.as_constant(), None);
            // `n / 2 + n / 2 - n / 2` is `n / 2`: the sums are those of atoms.
            assert_eq!(half.add(&half).unwrap().sub(&half).unwrap(), half);
            // The dividend may itself be a sum: `(n + 1) / 2` is not
            // `n / 2 + 1`.
            let next = n.add(&constant(bits, 1)).unwrap().div(2).unwrap();
            assert_ne!(next, half.add(&constant(bits, 1)).unwrap());
            assert_eq!(next, n.add(&constant(bits, 1)).unwrap().div(2).unwrap());
        }
    }

    #[test]
    fn a_quotient_of_constants_or_by_one_is_folded() {
        for bits in [8, 16, 32, 64] {
            let max = mask(bits);
            assert_eq!(constant(bits, 7).div(2), Some(constant(bits, 3)));
            assert_eq!(constant(bits, max).div(max), Some(constant(bits, 1)));
            assert_eq!(constant(bits, max).div(2), Some(constant(bits, max / 2)));
            assert_eq!(x(bits, 1).div(1), Some(x(bits, 1)));
            // By 0, and by what the width does not hold, there is no value.
            assert_eq!(x(bits, 1).div(0), None);
            assert_eq!(constant(bits, 7).div(0), None);
            if bits < 64 {
                assert_eq!(x(bits, 1).div(max + 1), None);
            }
            assert!(x(bits, 1).div(max).is_some());
        }
    }

    #[test]
    fn a_remainder_is_the_same_when_both_operands_are() {
        for bits in [8, 16, 32, 64] {
            let (a, b) = (x(bits, 1), x(bits, 2));
            let rem = a.rem(&b).unwrap();
            assert_eq!(rem, a.rem(&b).unwrap());
            assert_ne!(rem, b.rem(&a).unwrap());
            assert_ne!(rem, a.rem(&x(bits, 3)).unwrap());
            assert_eq!(rem.as_constant(), None);
            assert_eq!(rem.sub(&rem).unwrap().as_constant(), Some(0));
            // Two widths make no value.
            assert_eq!(a.rem(&x(if bits == 8 { 16 } else { 8 }, 2)), None);
        }
    }

    #[test]
    fn a_remainder_by_a_constant_or_of_constants_is_folded() {
        for bits in [8, 64] {
            let max = mask(bits);
            assert_eq!(
                constant(bits, 7).rem(&constant(bits, 4)),
                Some(constant(bits, 3))
            );
            assert_eq!(
                constant(bits, max).rem(&constant(bits, max)),
                Some(constant(bits, 0))
            );
            // By 1 it is 0, whatever the dividend is.
            assert_eq!(x(bits, 1).rem(&constant(bits, 1)), Some(constant(bits, 0)));
            // By 0 there is none; by another constant, an atom.
            assert_eq!(x(bits, 1).rem(&constant(bits, 0)), None);
            assert_eq!(constant(bits, 5).rem(&constant(bits, 0)), None);
            assert_eq!(
                x(bits, 1).rem(&constant(bits, 2)).unwrap().as_constant(),
                None
            );
            assert_eq!(
                constant(bits, 5).rem(&x(bits, 2)).unwrap().as_constant(),
                None
            );
        }
    }

    #[test]
    fn a_quotient_and_a_remainder_mention_what_their_operands_do() {
        let (n, i, k) = (x(32, 1), x(32, 2), x(32, 3));
        let variant = n.sub(&i).unwrap();
        let half = variant.div(2).unwrap();
        assert!(half.mentions_only(&variant));
        assert!(half.add(&constant(32, 1)).unwrap().mentions_only(&variant));
        assert!(!variant.mentions_only(&n.div(2).unwrap()));
        assert!(!k.div(2).unwrap().mentions_only(&variant));
        let rem = n.rem(&i).unwrap();
        assert!(rem.mentions_only(&variant));
        assert!(!rem.mentions_only(&n));
        assert!(!n.rem(&k).unwrap().mentions_only(&variant));
        // A quotient of nothing but constants mentions nothing.
        assert!(constant(32, 7).mentions_only(&half));
        // What it is made of is what counts, not the quotient itself: `n - i`
        // mentions `n` and `i`, which `n / 2 + i` has.
        assert!(variant.mentions_only(&half.add(&i).unwrap().add(&n).unwrap()));
    }

    #[test]
    fn a_value_that_is_a_constant_and_one_atom_says_which() {
        let n = x(32, 1);
        assert_eq!(n.constant_and_atom(), Some((0, &Atom::Start(1))));
        assert_eq!(
            n.add(&constant(32, 1)).unwrap().constant_and_atom(),
            Some((1, &Atom::Start(1)))
        );
        // Two atoms, a coefficient of 2, and none are not.
        assert_eq!(n.sub(&x(32, 2)).unwrap().constant_and_atom(), None);
        assert_eq!(n.add(&n).unwrap().constant_and_atom(), None);
        assert_eq!(constant(32, 3).constant_and_atom(), None);
    }

    #[test]
    fn a_chain_of_remainders_stops_growing_at_the_cap() {
        // `a = a % b; b = b % a` feeds each remainder with the one before, so
        // that without a cap the value doubles with every statement.
        let (mut a, mut b) = (x(32, 1), x(32, 2));
        let mut largest = 0;
        for _ in 0..2000 {
            let next_a = a.rem(&b);
            let Some(next_a) = next_a else { break };
            a = next_a;
            largest = largest.max(a.size());
            let Some(next_b) = b.rem(&a) else { break };
            b = next_b;
            largest = largest.max(b.size());
        }
        assert!(largest <= MAX_ATOM_SIZE, "{largest}");
        // The chain did end at the cap, well before 2000 statements.
        assert!(a.rem(&b).is_none() || b.rem(&a).is_none());
        // The same for quotients of quotients.
        let mut n = x(32, 1);
        for _ in 0..2 * MAX_ATOM_SIZE {
            match n.div(2) {
                Some(next) => n = next,
                None => break,
            }
        }
        assert_eq!(n.div(2), None);
        assert!(n.size() <= MAX_ATOM_SIZE);
    }

    #[test]
    fn an_atom_of_the_largest_size_is_a_value_and_one_more_is_not() {
        // `Div` of a value of size `MAX_ATOM_SIZE - 1` has size
        // `MAX_ATOM_SIZE`; `Rem` of `x` (1) and a value of `MAX_ATOM_SIZE - 2`
        // too.
        let mut n = x(32, 1);
        while n.size() < MAX_ATOM_SIZE - 1 {
            n = n.div(2).unwrap();
        }
        assert_eq!(n.size(), MAX_ATOM_SIZE - 1);
        let top = n.div(2).unwrap();
        assert_eq!(top.size(), MAX_ATOM_SIZE);
        assert_eq!(top.div(2), None);
        let smaller = {
            let mut m = x(32, 2);
            while m.size() < MAX_ATOM_SIZE - 2 {
                m = m.div(2).unwrap();
            }
            m
        };
        assert_eq!(x(32, 1).rem(&smaller).unwrap().size(), MAX_ATOM_SIZE);
        assert_eq!(x(32, 1).rem(&top), None);
    }
}
