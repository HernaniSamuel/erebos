# 0151. One report past a signature, and type values that hold a reference

- Status: Accepted
- Date: 2026-12-02
- Amends: 0142 (which instances past the depth are reported when the chain
  goes through a signature past the limit), 0105, 0132 and 0101 (a type that
  comes as a value is checked where something needs its layout)

## Context

**A recursion from signature to signature.** ADR 0142 reports an instance
still held at the end if no instance before it on its chain is reported, and
never reports a signature (ADR 0136), "so an instance made by a signature
past the limit is the one reported". A recursion that goes from signature to
signature breaks the premise that one mistake makes one chain: each
signature makes an instance at the depth of the next signature (ADR 0136), so
the instances it makes are on no chain of one another, and each is reported.
Two programs in `docs/open-findings.md` gave 191 `ty::instantiation-depth`
for one mistake, one through a query on a function
(`fn_return(Ring(N + 1), get)`), one through the type of a `comptime`
parameter that calls the function again. ADR 0142 rejected "reporting every
instance past the depth" for this very count.

**A type that comes as a value.** ADR 0105 lists where a reference type may
not be written, ADR 0101 forbids an array of linear elements, and ADR 0132
checks both on each instance's types too, keeping `Option(&T)` and
`size_of(&T)` "rejected as written". A type also comes as a value: the
argument of a `comptime T: type` parameter, the value of a `const` of type
`type`, the argument of a query. There the compiler did not check it:
`is_copy(Option(&u8))` is accepted and tested (`typeck_option_result_copy`),
`const T: type = [&u8; 2];` and `id([&u8; 2])` were accepted, and where an
instance then needed a layout of it (`size_of(T)`), the body was left out
with no report and the compiler panicked. No ADR says which of the two
readings holds: rejected where written, or a value until a layout is needed.

## Decision

### Past the depth (amends 0142)

The chain of an instance and its `from`, the node one edge before it on the
chain, are ADR 0126's: the shortest path, ties broken by call site. A
signature is **past the limit** when its own depth (ADR 0136: one level, like
an instance) is over 64.

- The instances still held at the end that have no reported instance before
  them on their chain are of two kinds. Those whose chain has **no signature
  past the limit** are reported, as ADR 0142 says.
- Those whose chain has one are grouped by the **first** such signature, the
  one nearest the root: a group is taken for one mistake.
  - If a reported instance of the first kind has the same `from` as the
    group's signature, the group is taken for the same mistake seen from that
    node, and nothing more is reported for it.
  - Otherwise **one** instance of the group is reported: the shallowest, then
    the one whose call sites come first, then the one whose name comes first.
- Which instances these are does not depend on the order in which the
  compiler meets them: depth, chain, call sites and names do not (ADR 0126).
- ADR 0142's sentence "an instance made by a signature past the limit is the
  one reported" holds for the representative of a group, not for every
  instance a signature past the limit makes.

### Type values (amends 0105, 0132 and 0101)

- A type that comes as a value is **never checked on its own**: not where it
  is written as the argument of a `comptime` parameter of type `type`, the
  value of a `const` of type `type`, or the argument of a query, nor where a
  type function returns it. `[&u8; 2]`, `*const &u8`, `Option(&u8)` and
  `[L; 2]` of a linear `L` are valid values, and a query that needs no layout
  answers about them (`is_copy(Option(&u8))`). ADR 0105's list keeps "a type
  argument" only for a type written where a layout is needed (below).
- **What is checked is a use that needs a layout**, in each instance: a `let`,
  a field, a parameter, an element, `size_of(T)`, also inside a `comptime`
  argument (`{ size_of(T) }`) or with the result of a type function
  (`let x: w(&u8)` with `fn w(comptime T: type) -> type { [T; 2] }`). There
  the type is `ty::reference-position` or `ty::linear-array` at the type
  written with the parameter, with the instance's chain, by ADR 0132's check
  on each instance's types. A reference is reported once per instance, as
  ADR 0132's are; a linear array once per type, as ADR 0101's are.
- A type written directly where a layout is needed stays rejected where it is
  written: `size_of(&u8)`, `size_of([&u8; 2])`, `size_of(Option(&u8))`. This
  is what ADR 0132's "rejected as written" keeps.

### Conformance tests

- **ui (typeck):** the two programs of the finding give one
  `ty::instantiation-depth` each (`typeck_depth_signature_query`,
  `typeck_depth_signature_param`); in `typeck_comptime_param_depth`,
  `long_mark(64)`, made by the signature that `long_ring(64)` makes, is no
  longer reported next to `long_ring(64)`. The report does not depend on the
  order of the roots: `typeck_depth_signature_order_a_first` and
  `typeck_depth_signature_order_b_first` add a second constant whose `Ring(32)`
  is the middle of the chain, in both orders, and report the same `Ring(96)`
  with the same chain. Among instances of a group as deep as each other the
  call sites choose: in `typeck_depth_signature_tie`, `Zed(1)` and `Alpha(1)`
  are made by the same signature and `Zed(1)`, called first, is the one
  reported. Two separate mistakes under one first signature past the limit give
  one report: `typeck_depth_signature_two_mistakes`.
- **ui (typeck/mir):** `fn of(comptime T: type) -> usize { size_of(T) }` called
  as `of([&u8; 2])`, `of(*const &u8)`, `of(Option(&u8))` is
  `ty::reference-position` in the instance, and `of([L; 2])` is
  `ty::linear-array` once; `const ALIAS: type = [&u8; 2];` and `id(ALIAS)`,
  which use no layout, are accepted (`typeck_made_type_reference`,
  `typeck_made_type_linear_array`); `is_copy(Option(&u8))` is accepted
  (`typeck_option_result_copy`).

## Consequences

- A recursion through signatures gives one report instead of 191.
- Some separate mistakes give one report, the second showing when the first is
  fixed: two whose chains go through the same first signature past the limit,
  and a body whose `comptime` parameter types hold two endless calls, one that
  makes a held instance and one that makes a signature past the limit. ADR
  0142 traded completeness for one report per mistake already; this extends
  the same trade to cases where the compiler cannot tell the mistakes apart.
- The compiler no longer panics on a type value holding a reference or a
  linear array; such a value costs nothing until a layout of it is needed.
- `docs/reference.md` ("Instances past the depth", "Where a reference may be",
  linear arrays) states both rules.

## Alternatives considered

- **Report every instance of a signature past the limit**, as ADR 0142 read
  literally: 191 reports for one mistake, what ADR 0142 rejected.
- **One report per signature past the limit, without grouping by the first**:
  each signature of the recursion is past the limit, so this is the 191 again.
- **Skip the "same `from`" rule** and report one instance per group always:
  the body with two endless calls would give two reports, but so would one
  recursion that runs through both an instance and a signature, as
  `long_ring` does.
- **Reject a reference or a linear array in a type value where it is written**
  (the argument, the `const`): no instance would need the check, but
  `is_copy(Option(&u8))`, which is tested, and type values that only a query
  reads become errors, and the check moves from types to values.
