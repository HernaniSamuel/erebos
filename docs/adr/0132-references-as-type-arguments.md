# 0132. References as type arguments

- Status: Accepted; amended by 0136 (positions checked on the types of `comptime` parameters too), 0151 (a type that comes as a value is checked only where a layout of it is needed)
- Date: 2026-11-18
- Amends: 0105 (a reference type may be the argument of a `comptime`
  parameter of type `type`; the positions of "Where a reference may be" are
  checked on the types of each instance)

## Context

ADR 0105, "Where a reference may be", lists the positions a reference type may
not be written in, among them "a type argument (`Option(&T)`, `size_of(&T)`,
a `comptime T: type` argument)", each `ty::reference-position`. ADR 0127,
accepted later for M6.1, uses `first(&u8, r)` as its example, a reference as
the argument of `comptime P: type`, and the compiler of M6.1 accepts it; the
e2e program of M6.1 calls it so. The two ADRs disagree, and the roadmap leaves
the choice to M6.2.

The compiler checks the positions on the types as written, in HIR. A type
written with a `comptime` parameter (`let mut m: T`, `[T; 2]`, a field `x: T`
of a made type, ADR 0129) is a computed type there, so with `T = &u8` an
instance gets no `ty::reference-position` for it: a `let mut` of a reference,
an array of references, a field holding a reference, which ADR 0094 rules out,
are accepted or fail later without a diagnostic.

## Decision

- **A reference type may be the argument of a `comptime` parameter of type
  `type`**: `first(&u8, r)` is valid. ADR 0105's list loses "a `comptime T:
  type` argument"; `Option(&T)` and `size_of(&T)` stay rejected as written.
- **The positions are checked on each instance's types.** Every type written
  with a `comptime` parameter, in a signature, a body or the members of a made
  type, is checked against ADR 0105's positions with the parameters
  substituted, in each instance: with `T = &u8`, `let mut m: T`, `[T; 2]`,
  `*const T`, `Option(T)`, `size_of(T)`, a `mut` parameter `x: T`, a field or
  payload `x: T` and `&[T]` are each `ty::reference-position`, at the type
  written with `T`, with the label of its position and the instance's chain
  (ADR 0126). A parameter `x: T` and a `let m: T` stay valid: those are the
  positions a reference may have.
- **A return type is ADR 0118's.** `-> T` with `T = &u8` returns a reference,
  which ADR 0118 allows at the top of a return type under its rules, checked on
  each instance's signature (ADR 0126): `fn id(comptime T: type, x: T) -> T`
  called as `id(&u8, r)` is valid, and an instance that breaks ADR 0118's rules
  (two reference parameters, for one) is `ty::reference-return`, with its
  chain. A reference below the top (`-> Option(T)`, `-> [T; 2]`) is
  `ty::reference-position`, as ADR 0118 says for written types.
- A reference passed down to another `comptime T: type` is an argument like the
  first one, valid; the instance it makes is checked as above, so
  `max(T, a, b)` with `T = &u8`, which takes two references and returns one, is
  `ty::reference-return` in `max(&u8)`, not at the argument.
- The rules on expressions of reference type (ADR 0105, 0118) already see each
  instance's types and do not change.

## Consequences

- A generic function may take values by reference when given a reference type,
  as ADR 0127's example does, and every place where a reference would be stored
  is rejected in the instance that would store it: `Ring(&u8, 4)` (ADR 0129) is
  `ty::reference-position` at its field `slots: [T; N]`.
- The check that HIR does on written types gains a second pass on computed
  types per instance, for one code.

## Alternatives considered

- **Reject a reference as a `comptime` type argument**, as ADR 0105 says — the
  positions inside instances could then never hold a reference and need no
  check, but ADR 0127's example and the M6.1 e2e program change, and generic
  code could not borrow through a type parameter.
- **Accept it and leave the positions to the later checks** — an instance would
  then build a field or a `let mut` of a reference type that ADR 0094 rules
  out, with no diagnostic.
