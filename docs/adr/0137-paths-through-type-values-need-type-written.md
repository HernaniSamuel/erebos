# 0137. Paths through type values need `type` written

- Status: Accepted
- Date: 2026-11-23
- Amends: 0130 (which constants and `comptime` parameters a path may go through)

## Context

ADR 0130 lets a path go through a constant or a `comptime` parameter "of type
`type`": `ByteRing::new(0)`, `T::new()`, `T { .. }`. HIR lowering decides that a
name is one, before any type is computed, so it can only see the type as it is
written. ADR 0125 lets the declared type be computed: with `const A: type =
type;`, both `const C: A = Point;` and `fn f(comptime T: A)` (ADR 0136) are of
type `type`, and lowering does not know it. Today `C::new()` is
`resolve::not-an-enum` and `T::new()` is `resolve::unknown-path`, while `C` and
`T` are types wherever a type is written, which type checking resolves.

## Decision

A path goes through a constant or a `comptime` parameter only if its declared
type is **written** `type`. Through one whose declared type is computed, even if
it is computed to be `type`, a path and a struct literal have the errors they
have through a constant or a parameter of any other type
(`resolve::not-an-enum` and `resolve::unknown-type` for a constant,
`resolve::unknown-path` and `resolve::unknown-type` for a parameter). When the
declared type needs computing (ADR 0136), the error has a help that claims
nothing of what it is, which lowering does not know: "its type is computed, and a
path goes through a constant or a `comptime` parameter only if its type is
written `type`". Everything else about a constant or parameter whose type is
computed to be `type` is as for one written `type`: it names a type in a type
position, and takes and compares types.

This is the rule ADR 0126 has for a type function (its *declared* return type is
`type`) and ADR 0129 for the function that makes a type, whose return type is
read as written.

### Conformance tests

- **ui (resolve):** a call, a variant and a struct literal through a constant
  and through a `comptime` parameter of type `A`, each with the help; the same
  through a constant and a parameter of type `u32`, without it.
- **ui (typeck):** the same constant and parameter as types in type positions,
  accepted.

## Consequences

- Only the help is new: the compiler rejects these paths already, for constants
  and for parameters.
- An alias of `type` is of little use. A program that meets the rule writes
  `type`.
- Lowering keeps reporting names that are not found; allowing more paths later
  breaks no program.

## Alternatives considered

- **Leaving every path through a constant or a parameter to type checking** —
  accepts these, but moves the errors of names from resolution, where they are
  reported in functions that no call names too, to instances.
- **Rejecting a `comptime` parameter whose type is computed to be `type`** — one
  more rule, and different from that of constants, which accept it.
