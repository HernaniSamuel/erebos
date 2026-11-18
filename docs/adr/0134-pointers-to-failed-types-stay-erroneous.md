# 0134. Pointers to types that reach a failed value stay erroneous

- Status: Accepted
- Date: 2026-11-18

It settles the question ADR 0048 and 0124 left to M6.2 by keeping ADR 0048's
rule, so it amends no ADR.

## Context

ADR 0048 makes a type that reaches a failed value (an array length or a
struct's `#[align(N)]` reported in error) count as erroneous, and "reaches"
looks through pointers, references and slices: `*const Broken` is erroneous,
`size_of(*const Broken)` has no value, and code mentioning it is not built into
MIR. Its consequences note that this makes a false `ty::cycle`: a length of `S`
computed by a function that only takes a `*const S` needs to know whether code
mentioning `*const S` is compiled, which needs the lengths of `S`. ADR 0048
and ADR 0124 leave to M6.2 whether a pointer to such a type should stay usable
where its pointee is not reached, since `comptime` functions over
self-referential types could make the cycle common.

## Decision

**ADR 0048 stays as written**: a pointer, a reference or a slice pointer to a
type that reaches a failed value reaches it too. The false `ty::cycle` stays,
and is the documented behaviour.

Reasons:

- The types of M6.2 do not meet it in their ordinary forms. A made type's
  lengths are computed from its `comptime` arguments (ADR 0129); a
  self-referential one names itself through `*const Self` in a field, which
  needs no function over the pointer; and whether a type is copy reads its
  `#[copy]` condition only, never whether the type reaches a failed value
  (ADR 0131), so `#[copy(is_copy(T))]` with a `T` that points back at the type
  is no cycle. The cycle needs a member (a length, an alignment, a `#[copy]`
  condition) computed by a function that takes a pointer to the type it
  belongs to, as `#[copy(f(0 as *const Self))]`.
- Changing it means deciding, for every operation, whether it reaches the
  pointee: a dereference, a field or index through the pointer, pointer
  arithmetic, `slice(..)`, a method call by value, `size_of` of the pointee.
  Each is a place where a missing case lets code with no layout reach MIR,
  which is the panic ADR 0048 was written to remove.
- ADR 0034 makes `*const !` erroneous by the same whole-type rule; changing one
  and not the other gives two answers to one situation.

The question is reopened when a program needs the cycle broken, with that
program as its test.

## Consequences

- No change to the compiler; ADR 0048's `ty::cycle` example gets the ui test it
  lists as "to add", now with a made type beside it, so that the behaviour is
  pinned.
- A program that computes a length from a function over a pointer to the same
  type must restructure it (compute the length from something else).

## Alternatives considered

- **A pointer reaches its pointee only where it is followed** (ADR 0048's
  rejected alternative) — removes the false cycle and lets code that only
  passes pointers be checked further, as C and Rust do, but needs the list of
  operations above to be complete, and a second rule beside ADR 0034's.
