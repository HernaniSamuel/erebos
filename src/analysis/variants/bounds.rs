//! The bounds the proof of a loop variant keeps for some values, what a branch
//! tells of them, and the rules that show a variant to decrease (ADR 0155,
//! "Bounds" and "The rules").

use std::collections::BTreeMap;

use super::value::{Atom, Cmp, Val, mask};

/// A lower and an upper bound for some known values. A value with none has
/// the bounds of its width, and a constant is its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Bounds(BTreeMap<Val, (u64, u64)>);

impl Bounds {
    pub(super) fn lo(&self, value: &Val) -> u64 {
        self.of(value).0
    }

    pub(super) fn hi(&self, value: &Val) -> u64 {
        self.of(value).1
    }

    fn of(&self, value: &Val) -> (u64, u64) {
        match value.as_constant() {
            Some(constant) => (constant, constant),
            None => self
                .0
                .get(value)
                .copied()
                .unwrap_or((0, mask(value.bits()))),
        }
    }

    /// Forgets the bounds of the values that mention an atom `value` does not.
    pub(super) fn keep_only_of(&mut self, value: &Val) {
        self.0.retain(|key, _| key.mentions_only(value));
    }

    /// Narrows what is known of `value` to `lo..=hi` more: false when nothing
    /// is left, so that the path that told it cannot be. A value that
    /// mentions an atom that `within` does not is not kept: once the variant is
    /// known, only the bounds of what it is made of matter.
    fn narrow(&mut self, value: &Val, lo: u64, hi: u64, within: Option<&Val>) -> bool {
        let (old_lo, old_hi) = self.of(value);
        let (lo, hi) = (lo.max(old_lo), hi.min(old_hi));
        if lo > hi {
            return false;
        }
        if value.as_constant().is_some()
            || within.is_some_and(|within| !value.mentions_only(within))
        {
            return true;
        }
        if (lo, hi) != (0, mask(value.bits())) {
            self.0.insert(value.clone(), (lo, hi));
        }
        true
    }

    /// What `a op b`, which holds if `holds` and otherwise does not, tells of
    /// the values (ADR 0155's table): false when it cannot be, with the bounds
    /// known, so that the branch is not followed.
    ///
    /// ```text
    /// a < b    a <= hi(b) - 1;  b >= lo(a) + 1;  1 <= b - a <= hi(b)
    /// a <= b   a <= hi(b);      b >= lo(a);      b - a <= hi(b)
    /// a != b   b - a >= 1;      a - b >= 1
    /// a == b   nothing
    /// ```
    ///
    /// Where the comparison does not hold, its opposite does: `a < b` is
    /// `b <= a`, `a <= b` is `b < a`, `a == b` is `a != b`.
    pub(super) fn assume(
        &mut self,
        cmp: Cmp,
        a: &Val,
        b: &Val,
        holds: bool,
        within: Option<&Val>,
    ) -> bool {
        match (cmp, holds) {
            (Cmp::Lt, true) => self.below(a, b, true, within),
            (Cmp::Le, true) => self.below(a, b, false, within),
            (Cmp::Lt, false) => self.below(b, a, false, within),
            (Cmp::Le, false) => self.below(b, a, true, within),
            (Cmp::Ne, true) | (Cmp::Eq, false) => self.apart(a, b, within),
            (Cmp::Eq, true) | (Cmp::Ne, false) => true,
        }
    }

    /// `a < b` (`strict`) or `a <= b`.
    fn below(&mut self, a: &Val, b: &Val, strict: bool, within: Option<&Val>) -> bool {
        let (lo_a, hi_b) = (self.lo(a), self.hi(b));
        let step = u64::from(strict);
        let (Some(hi_a), Some(lo_b)) = (hi_b.checked_sub(step), lo_a.checked_add(step)) else {
            return false;
        };
        let Some(difference) = b.sub(a) else {
            return false;
        };
        self.narrow(a, 0, hi_a, within)
            && self.narrow(b, lo_b, mask(b.bits()), within)
            && self.narrow(&difference, step, hi_b, within)
    }

    /// `a != b`: both differences are at least 1.
    fn apart(&mut self, a: &Val, b: &Val, within: Option<&Val>) -> bool {
        let (Some(forward), Some(backward)) = (b.sub(a), a.sub(b)) else {
            return false;
        };
        self.narrow(&forward, 1, mask(a.bits()), within)
            && self.narrow(&backward, 1, mask(a.bits()), within)
    }
}

/// Whether the rules D1 to D6 show `next`, the variant of the second
/// iteration, to be below `first`, the variant of the first, with these bounds.
pub(super) fn decreases(bounds: &Bounds, first: &Val, next: &Val) -> bool {
    // D1: whatever `next` is, it is below every value `first` can be.
    if bounds.hi(next) < bounds.lo(first) {
        return true;
    }
    d2(bounds, first, next) || quotient(bounds, first, next) || remainder(first, next)
}

/// D2: `next` is `first - c`. If `first >= c`, it does not wrap. If not, it
/// wraps to at least `lo(first) - c + 2^w`, which `hi(next)` is below.
fn d2(bounds: &Bounds, first: &Val, next: &Val) -> bool {
    let Some(c) = first
        .sub(next)
        .and_then(|difference| difference.as_constant())
    else {
        return false;
    };
    if c == 0 {
        return false;
    }
    let wrapped_least = (1u128 << first.bits()) + u128::from(bounds.lo(first)) - u128::from(c);
    bounds.lo(first) >= c || u128::from(bounds.hi(next)) < wrapped_least
}

/// The divisor `k` of `atom`, when it is `first / k` with `k >= 2`.
fn divisor_of(first: &Val, atom: &Atom) -> Option<u64> {
    match atom {
        Atom::Div(dividend, k) if **dividend == *first && *k >= 2 => Some(*k),
        _ => None,
    }
}

/// D3 to D5, with `q` for `first / k` and `k >= 2`:
///
/// - D3: `next` is `q`, and `lo(first) >= 1`, so that `q <= first / 2 < first`;
/// - D4: `next` is `first - q - 1`, and `lo(first) >= 1`: `q + 1 <= first / 2 +
///   1 <= first`, so the subtraction does not wrap and takes at least 1;
/// - D5: `next` is `first - q`, and `lo(first) >= k`: `1 <= q <= first`.
fn quotient(bounds: &Bounds, first: &Val, next: &Val) -> bool {
    let lo = bounds.lo(first);
    if let Some((0, atom)) = next.constant_and_atom()
        && divisor_of(first, atom).is_some()
    {
        return lo >= 1;
    }
    let Some((constant @ (0 | 1), atom)) = first
        .sub(next)
        .as_ref()
        .and_then(Val::constant_and_atom)
        .map(|(constant, atom)| (constant, atom.clone()))
    else {
        return false;
    };
    match (constant, divisor_of(first, &atom)) {
        (1, Some(_)) => lo >= 1,
        (0, Some(k)) => lo >= k,
        _ => false,
    }
}

/// D6: `next` is `a % first`: the remainder was computed, so `first` is not
/// 0 (ADR 0007), and a remainder is below its divisor.
fn remainder(first: &Val, next: &Val) -> bool {
    matches!(
        next.constant_and_atom(),
        Some((0, Atom::Rem(_, divisor))) if **divisor == *first
    )
}

#[cfg(test)]
mod tests {
    use super::super::value::Atom;
    use super::*;

    const WIDTHS: [u32; 4] = [8, 32, 64, 16];

    fn constant(bits: u32, value: u64) -> Val {
        Val::constant(bits, value)
    }

    fn x(bits: u32, local: u32) -> Val {
        Val::atom(bits, Atom::Start(local))
    }

    /// The bounds after `a op b` holds (or not), and whether it can.
    fn assumed(bounds: &Bounds, cmp: Cmp, a: &Val, b: &Val, holds: bool) -> Option<Bounds> {
        let mut next = bounds.clone();
        next.assume(cmp, a, b, holds, None).then_some(next)
    }

    #[test]
    fn a_value_with_no_bound_has_those_of_its_width() {
        let bounds = Bounds::default();
        for bits in WIDTHS {
            assert_eq!(bounds.lo(&x(bits, 1)), 0);
            assert_eq!(bounds.hi(&x(bits, 1)), mask(bits));
            assert_eq!(bounds.lo(&constant(bits, 7)), 7);
            assert_eq!(bounds.hi(&constant(bits, 7)), 7);
        }
    }

    #[test]
    fn less_than_bounds_both_values_and_their_difference() {
        for bits in WIDTHS {
            let (a, b) = (x(bits, 1), x(bits, 2));
            let max = mask(bits);
            // With nothing known: `a <= max - 1`, `b >= 1`, `1 <= b - a <= max`.
            let bounds = assumed(&Bounds::default(), Cmp::Lt, &a, &b, true).unwrap();
            assert_eq!((bounds.lo(&a), bounds.hi(&a)), (0, max - 1));
            assert_eq!((bounds.lo(&b), bounds.hi(&b)), (1, max));
            let difference = b.sub(&a).unwrap();
            assert_eq!((bounds.lo(&difference), bounds.hi(&difference)), (1, max));
            // With `b <= 10` and `a >= 3` known: `a <= 9`, `b >= 4`,
            // `1 <= b - a <= 10`.
            let mut known = Bounds::default();
            assert!(known.assume(Cmp::Le, &b, &constant(bits, 10), true, None));
            assert!(known.assume(Cmp::Le, &constant(bits, 3), &a, true, None));
            let bounds = assumed(&known, Cmp::Lt, &a, &b, true).unwrap();
            assert_eq!((bounds.lo(&a), bounds.hi(&a)), (3, 9));
            assert_eq!((bounds.lo(&b), bounds.hi(&b)), (4, 10));
            assert_eq!((bounds.lo(&difference), bounds.hi(&difference)), (1, 10));
        }
    }

    #[test]
    fn less_than_is_impossible_at_the_ends() {
        for bits in WIDTHS {
            let max = mask(bits);
            let a = x(bits, 1);
            // `a < b` with `b` at most 0, and with `a` at least `2^w - 1`.
            assert!(assumed(&Bounds::default(), Cmp::Lt, &a, &constant(bits, 0), true).is_none());
            assert!(assumed(&Bounds::default(), Cmp::Lt, &constant(bits, max), &a, true).is_none());
            let mut small = Bounds::default();
            assert!(small.assume(Cmp::Le, &a, &constant(bits, 0), true, None));
            assert!(assumed(&small, Cmp::Lt, &x(bits, 2), &a, true).is_none());
            // One step away from the ends they can.
            assert!(assumed(&Bounds::default(), Cmp::Lt, &a, &constant(bits, 1), true).is_some());
            assert!(
                assumed(
                    &Bounds::default(),
                    Cmp::Lt,
                    &constant(bits, max - 1),
                    &a,
                    true
                )
                .is_some()
            );
        }
    }

    #[test]
    fn at_most_bounds_both_values_and_their_difference() {
        for bits in WIDTHS {
            let (a, b) = (x(bits, 1), x(bits, 2));
            let max = mask(bits);
            let mut known = Bounds::default();
            assert!(known.assume(Cmp::Le, &b, &constant(bits, 10), true, None));
            assert!(known.assume(Cmp::Le, &constant(bits, 3), &a, true, None));
            let bounds = assumed(&known, Cmp::Le, &a, &b, true).unwrap();
            assert_eq!((bounds.lo(&a), bounds.hi(&a)), (3, 10));
            assert_eq!((bounds.lo(&b), bounds.hi(&b)), (3, 10));
            let difference = b.sub(&a).unwrap();
            assert_eq!((bounds.lo(&difference), bounds.hi(&difference)), (0, 10));
            // `a <= b` with `b` at most 0 forces `a` to 0; with `a` at least
            // `2^w - 1`, `b` to `2^w - 1`.
            let bounds =
                assumed(&Bounds::default(), Cmp::Le, &a, &constant(bits, 0), true).unwrap();
            assert_eq!((bounds.lo(&a), bounds.hi(&a)), (0, 0));
            let bounds =
                assumed(&Bounds::default(), Cmp::Le, &constant(bits, max), &a, true).unwrap();
            assert_eq!((bounds.lo(&a), bounds.hi(&a)), (max, max));
            // `a <= b` with `a` at least 1 and `b` at most 0 cannot be.
            let mut one = Bounds::default();
            assert!(one.assume(Cmp::Le, &constant(bits, 1), &a, true, None));
            assert!(assumed(&one, Cmp::Le, &a, &constant(bits, 0), true).is_none());
        }
    }

    #[test]
    fn different_values_have_differences_of_at_least_one() {
        for bits in WIDTHS {
            let (a, b) = (x(bits, 1), x(bits, 2));
            let bounds = assumed(&Bounds::default(), Cmp::Ne, &a, &b, true).unwrap();
            for difference in [b.sub(&a).unwrap(), a.sub(&b).unwrap()] {
                assert_eq!(bounds.lo(&difference), 1);
                assert_eq!(bounds.hi(&difference), mask(bits));
            }
            // Nothing is learned of `a` and `b` themselves.
            assert_eq!(bounds.lo(&a), 0);
            assert_eq!(bounds.hi(&b), mask(bits));
            // A value is not different from itself, nor a constant from
            // itself.
            assert!(assumed(&Bounds::default(), Cmp::Ne, &a, &a, true).is_none());
            let three = constant(bits, 3);
            assert!(assumed(&Bounds::default(), Cmp::Ne, &three, &three, true).is_none());
            assert!(
                assumed(
                    &Bounds::default(),
                    Cmp::Ne,
                    &three,
                    &constant(bits, 4),
                    true
                )
                .is_some()
            );
        }
    }

    #[test]
    fn equal_values_tell_nothing_and_the_opposites_swap() {
        let (a, b) = (x(32, 1), x(32, 2));
        let empty = Bounds::default();
        assert_eq!(assumed(&empty, Cmp::Eq, &a, &b, true), Some(empty.clone()));
        assert_eq!(assumed(&empty, Cmp::Ne, &a, &b, false), Some(empty.clone()));
        // `a < b` false is `b <= a`; `a <= b` false is `b < a`; `a == b` false is
        // `a != b`.
        assert_eq!(
            assumed(&empty, Cmp::Lt, &a, &b, false),
            assumed(&empty, Cmp::Le, &b, &a, true)
        );
        assert_eq!(
            assumed(&empty, Cmp::Le, &a, &b, false),
            assumed(&empty, Cmp::Lt, &b, &a, true)
        );
        assert_eq!(
            assumed(&empty, Cmp::Eq, &a, &b, false),
            assumed(&empty, Cmp::Ne, &a, &b, true)
        );
        // `a == b` false of two equal constants cannot be.
        let three = constant(32, 3);
        assert!(assumed(&empty, Cmp::Eq, &three, &three, false).is_none());
        assert!(assumed(&empty, Cmp::Lt, &three, &three, true).is_none());
        assert!(assumed(&empty, Cmp::Le, &three, &three, true).is_some());
    }

    #[test]
    fn a_bound_on_a_value_the_variant_does_not_mention_is_not_kept() {
        let (n, i, k) = (x(32, 1), x(32, 2), x(32, 3));
        let variant = n.sub(&i).unwrap();
        let mut bounds = Bounds::default();
        // `i < n` is `1 <= n - i`: kept. `k < 5` is about `k` alone, which
        // the variant does not mention, and `i < n` also bounds `i` and `n`,
        // which it does.
        assert!(bounds.assume(Cmp::Lt, &i, &n, true, Some(&variant)));
        assert_eq!(bounds.lo(&variant), 1);
        assert!(bounds.assume(Cmp::Lt, &k, &constant(32, 5), true, Some(&variant)));
        assert_eq!(bounds.hi(&k), u64::from(u32::MAX));
        assert_eq!(bounds.hi(&i), u64::from(u32::MAX) - 1);
        // But what cannot be is found whatever the value mentions: `k < 0`.
        assert!(!bounds.assume(Cmp::Lt, &k, &constant(32, 0), true, Some(&variant)));
        // `keep_only_of` forgets what a value mentions and `variant` does not.
        let mut bounds = Bounds::default();
        assert!(bounds.assume(Cmp::Lt, &k, &constant(32, 5), true, None));
        assert!(bounds.assume(Cmp::Lt, &i, &n, true, None));
        assert_eq!(bounds.hi(&k), 4);
        bounds.keep_only_of(&variant);
        assert_eq!(bounds.hi(&k), u64::from(u32::MAX));
        assert_eq!(bounds.lo(&variant), 1);
    }

    #[test]
    fn a_variant_whose_bounds_are_apart_is_shown_by_d1() {
        for bits in WIDTHS {
            let (first, next) = (x(bits, 1), x(bits, 2));
            // `hi(next) < lo(first)`: 4 < 5 holds, 5 < 5 does not.
            let mut bounds = Bounds::default();
            assert!(bounds.assume(Cmp::Le, &constant(bits, 5), &first, true, None));
            assert!(bounds.assume(Cmp::Le, &next, &constant(bits, 4), true, None));
            assert!(decreases(&bounds, &first, &next));
            let mut bounds = Bounds::default();
            assert!(bounds.assume(Cmp::Le, &constant(bits, 5), &first, true, None));
            assert!(bounds.assume(Cmp::Le, &next, &constant(bits, 5), true, None));
            assert!(!decreases(&bounds, &first, &next));
            // With nothing known, none applies.
            assert!(!decreases(&Bounds::default(), &first, &next));
        }
    }

    #[test]
    fn d2_needs_the_variant_to_be_at_least_the_step_or_the_next_below_the_wrap() {
        for bits in WIDTHS {
            let max = mask(bits);
            let first = x(bits, 1);
            for c in [1, 2, 4, 10] {
                let next = first.sub(&constant(bits, c)).unwrap();
                // First condition, at its edge: `lo(first) >= c`.
                let mut at_least = Bounds::default();
                assert!(at_least.assume(Cmp::Le, &constant(bits, c), &first, true, None));
                assert!(decreases(&at_least, &first, &next), "c = {c}, w = {bits}");
                let mut below = Bounds::default();
                assert!(below.assume(Cmp::Le, &constant(bits, c - 1), &first, true, None));
                assert!(!decreases(&below, &first, &next), "c = {c}, w = {bits}");
                // Second condition, at its edge: `hi(next) < 2^w - c +
                // lo(first)`, with `lo(first)` 0 here.
                let edge = max - c;
                let mut under = Bounds::default();
                assert!(under.assume(Cmp::Le, &next, &constant(bits, edge), true, None));
                assert!(decreases(&under, &first, &next), "c = {c}, w = {bits}");
                let mut over = Bounds::default();
                assert!(over.assume(Cmp::Le, &next, &constant(bits, edge + 1), true, None));
                assert!(!decreases(&over, &first, &next), "c = {c}, w = {bits}");
                // The second condition with a larger `lo(first)`: one below
                // `c`, the bound of `next` may be one more.
                let mut both = Bounds::default();
                assert!(both.assume(Cmp::Le, &constant(bits, c - 1), &first, true, None));
                assert!(both.assume(Cmp::Le, &next, &constant(bits, edge + c - 1), true, None));
                assert!(decreases(&both, &first, &next), "c = {c}, w = {bits}");
                let mut both = Bounds::default();
                assert!(both.assume(Cmp::Le, &constant(bits, c - 1), &first, true, None));
                assert!(both.assume(Cmp::Le, &next, &constant(bits, edge + c), true, None));
                assert!(!decreases(&both, &first, &next), "c = {c}, w = {bits}");
            }
        }
    }

    #[test]
    fn d2_needs_a_step_that_is_not_zero_and_a_constant() {
        let (n, i) = (x(32, 1), x(32, 2));
        let first = n.sub(&i).unwrap();
        let mut bounds = Bounds::default();
        assert!(bounds.assume(Cmp::Lt, &i, &n, true, None));
        // No step: the same value.
        assert!(!decreases(&bounds, &first, &first));
        // A step that is a value, not a constant.
        let other = n.sub(&x(32, 3)).unwrap();
        assert!(!decreases(&bounds, &first, &other));
        // A step of `-1`: the value goes up.
        let up = first.add(&constant(32, 1)).unwrap();
        assert!(!decreases(&bounds, &first, &up));
        // A step of 1 under `i < n`: `n - i >= 1`.
        let down = first.sub(&constant(32, 1)).unwrap();
        assert!(decreases(&bounds, &first, &down));
    }

    /// The bounds with `first` at least `lo`.
    fn at_least(bits: u32, first: &Val, lo: u64) -> Bounds {
        let mut bounds = Bounds::default();
        assert!(bounds.assume(Cmp::Le, &constant(bits, lo), first, true, None));
        bounds
    }

    #[test]
    fn d3_needs_a_variant_of_at_least_one() {
        for bits in WIDTHS {
            let first = x(bits, 1);
            for k in [2, 3, 10, 255] {
                let next = first.div(k).unwrap();
                assert!(
                    decreases(&at_least(bits, &first, 1), &first, &next),
                    "k = {k}"
                );
                assert!(
                    decreases(&at_least(bits, &first, 2), &first, &next),
                    "k = {k}"
                );
                assert!(!decreases(&Bounds::default(), &first, &next), "k = {k}");
                // The quotient of another value, or twice the quotient, is not
                // below `first` because of this rule.
                let other = x(bits, 2).div(k).unwrap();
                assert!(!decreases(&at_least(bits, &first, 1), &first, &other));
                let twice = next.add(&next).unwrap();
                assert!(!decreases(&at_least(bits, &first, 1), &first, &twice));
            }
        }
    }

    #[test]
    fn d3_holds_for_every_value_it_applies_to_and_fails_for_zero() {
        // At `u8`, with every divisor: `v / k < v` for `v >= 1`; 0 is its own
        // quotient.
        for k in 2..=255u32 {
            assert!((1..=255u32).all(|v| v / k < v), "k = {k}");
            assert_eq!(std::hint::black_box(0u32) / k, 0);
        }
    }

    #[test]
    fn d4_needs_a_variant_of_at_least_one() {
        for bits in WIDTHS {
            let first = x(bits, 1);
            for k in [2, 3, 10, 255] {
                let q = first.div(k).unwrap();
                let next = first.sub(&q).unwrap().sub(&constant(bits, 1)).unwrap();
                assert!(
                    decreases(&at_least(bits, &first, 1), &first, &next),
                    "k = {k}"
                );
                assert!(!decreases(&Bounds::default(), &first, &next), "k = {k}");
                // `first - q` and `first - q - 2` are not it, at the least of 1.
                for taken in [0, 2] {
                    let other = first.sub(&q).unwrap().sub(&constant(bits, taken)).unwrap();
                    assert!(
                        !decreases(&at_least(bits, &first, 1), &first, &other),
                        "k = {k}, taken {taken}"
                    );
                }
            }
        }
        // At `u8`, with every dividend and divisor: `v - v / k - 1` does not wrap
        // and is below `v` for `v >= 1`; for 0 it wraps.
        for k in 2..=255u32 {
            assert!(
                (1..=255u32).all(|v| v.checked_sub(v / k + 1).is_some()),
                "k = {k}"
            );
        }
    }

    #[test]
    fn d5_needs_a_variant_of_at_least_the_divisor() {
        for bits in WIDTHS {
            let first = x(bits, 1);
            for k in [2, 3, 10, 255] {
                let q = first.div(k).unwrap();
                let next = first.sub(&q).unwrap();
                assert!(
                    decreases(&at_least(bits, &first, k), &first, &next),
                    "k = {k}"
                );
                if k < mask(bits) {
                    assert!(
                        decreases(&at_least(bits, &first, k + 1), &first, &next),
                        "k = {k}"
                    );
                }
                assert!(
                    !decreases(&at_least(bits, &first, k - 1), &first, &next),
                    "k = {k}"
                );
                assert!(!decreases(&Bounds::default(), &first, &next), "k = {k}");
                // `first - q` of another quotient is not it.
                let other = first.sub(&x(bits, 2).div(k).unwrap()).unwrap();
                assert!(!decreases(&at_least(bits, &first, k), &first, &other));
            }
        }
        // At `u8`: `v - v / k` is below `v` for `v >= k`, and is `v` below `k`.
        for k in 2..=255u32 {
            assert!((k..=255u32).all(|v| v - v / k < v), "k = {k}");
            assert!((0..k).all(|v| v - v / k == v), "k = {k}");
        }
    }

    #[test]
    fn the_quotient_rules_need_a_quotient_of_the_first_variant() {
        // `first` is `n - i`, a sum: the quotient of `n - i` is D3's, and one
        // of `n` is not.
        for bits in WIDTHS {
            let (n, i) = (x(bits, 1), x(bits, 2));
            let first = n.sub(&i).unwrap();
            let mut bounds = Bounds::default();
            assert!(bounds.assume(Cmp::Lt, &i, &n, true, None));
            assert!(decreases(&bounds, &first, &first.div(2).unwrap()));
            assert!(!decreases(&bounds, &first, &n.div(2).unwrap()));
            // `mid - i` with `mid = i + (n - i) / 2` is `(n - i) / 2`.
            let mid = i.add(&first.div(2).unwrap()).unwrap();
            assert!(decreases(&bounds, &first, &mid.sub(&i).unwrap()));
            // `n - mid` is `first - first / 2`, which needs `first >= 2`.
            assert!(!decreases(&bounds, &first, &n.sub(&mid).unwrap()));
            assert!(bounds.assume(Cmp::Lt, &constant(bits, 1), &first, true, None));
            assert!(decreases(&bounds, &first, &n.sub(&mid).unwrap()));
            // `n - mid - 1` is D4's.
            let after = n.sub(&mid).unwrap().sub(&constant(bits, 1)).unwrap();
            assert!(decreases(&bounds, &first, &after));
        }
    }

    #[test]
    fn d6_shows_a_remainder_by_the_variant_with_no_bound() {
        for bits in WIDTHS {
            let (first, a) = (x(bits, 1), x(bits, 2));
            let next = a.rem(&first).unwrap();
            assert!(decreases(&Bounds::default(), &first, &next));
            // The remainder by `a`, by a sum, and by another value: not.
            assert!(!decreases(
                &Bounds::default(),
                &first,
                &first.rem(&a).unwrap()
            ));
            assert!(!decreases(
                &Bounds::default(),
                &first,
                &a.rem(&x(bits, 3)).unwrap()
            ));
            assert!(!decreases(
                &Bounds::default(),
                &first,
                &a.rem(&first.add(&constant(bits, 1)).unwrap()).unwrap()
            ));
            // The remainder plus one, or twice it, is not the remainder.
            assert!(!decreases(
                &Bounds::default(),
                &first,
                &next.add(&constant(bits, 1)).unwrap()
            ));
            assert!(!decreases(
                &Bounds::default(),
                &first,
                &next.add(&next).unwrap()
            ));
            // A dividend that is a sum is still a remainder of `first`.
            let sum = a.add(&constant(bits, 1)).unwrap();
            assert!(decreases(
                &Bounds::default(),
                &first,
                &sum.rem(&first).unwrap()
            ));
        }
    }
}
