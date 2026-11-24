# 0140. Paths through a call that gives a type

- Status: Accepted
- Date: 2026-11-23
- Amends: 0130 (paths through type values: a call before `::`, and type
  positions), 0125 (the forms of a type position), 0044 and 0045 (the variants
  of `Option` and `Result` have a path; how the variants of made enums are
  shown)

## Context

ADR 0130 lets a path go through a constant or a `comptime` parameter of type
`type`: `ByteRing::new(0)`, `T::new()`, `M::V`. It leaves calls written on a
type expression, `Ring(u8, 8)::new()`, to M6.3, with `Option(u32)::None`, and
says why struct literals are hard there: `Ring(u8, 8) { .. }` after a call
clashes with `if f(x) { .. }`. Today `::` after a call is
`parser::unexpected-token`.

ADR 0130 gave such paths in expressions only. In a type position, `S::Err()`
works for a declared type `S` that has a type function `Err`, and through a
constant or a parameter it does not: `x: P::First()` is `resolve::not-an-enum`,
and `x: T::First()` is `resolve::unknown-path`.

The variants of a made enum are shown as `Slot(u8)::Free`, in the witnesses of
`ty::non-exhaustive-match` too, whose help then says to add the arm
`Slot(u8)::Free => ...`, which does not parse.

## Decision

### In expressions

```
call_path = call { "::" ident "(" args ")" } "::" ident [ "(" args ")" ]
call      = path "(" args ")"
```

A call of a path, followed by `::` and a name, names something of the type the
call gives: `Ring(u8, 8)::new(0)` calls its function `new`, `Option(u32)::None`
and `Option(u32)::Some(3)` are its variants. A call in the middle gives the
type the next name is looked up in, `Pair(u8, u16)::First()::max()`.

- **What comes before `::` is a type position** (ADR 0125): it is read, checked
  and evaluated exactly as the same text is in `let x: Ring(u8, 8)`. So its
  value is required at compile time and may name constants and `comptime`
  parameters, and no variable: `ty::not-comptime` in the arguments of a type
  function, and `resolve::unknown-type` in those of `Option` and `Result`,
  which are read as types, as in `let a: Option(t)`; a call of a function that
  does not return `type`, of a variant or of a built-in such as `len` has the
  error it has there (`ty::not-a-type`, ...). It needs no `comptime`, and is not
  `ty::type-at-run-time`.
- **What comes after is ADR 0130's path through a type value**, resolved in type
  checking, in each instance, with its rules, codes and visibility:
  `ty::unknown-method`, `ty::unknown-variant`, `ty::wrong-payload-count`,
  `ty::private-method`, `ty::private-variant`.
- The text before `::` is a path and its arguments, or such a call followed by
  others. A method call (`x.f()::g`), a parenthesized expression, `.V(..)`, an
  index or any other expression before `::` stays
  `parser::unexpected-token`.
- The declared return type of the function called need not be *written* `type`,
  unlike the type of a constant a path goes through (ADR 0137): the syntax says
  that a type is meant, so lowering decides nothing.
- **There is no struct literal after a call**: `Ring(u8, 8) { .. }` stays what it
  is (a parser error or, in `if f(x) { .. }`, the condition and its block). A
  constant of type `type`, or a function of the type such as `new`, is the way.

### In type positions

```
type_call = path "(" args ")" { "::" ident "(" args ")" }
```

- A type position takes a call of a type function **of a type that a call
  gives**, `Pair(u8, u16)::First()`, and of a type that **a constant or a
  `comptime` parameter written `type`** denotes (ADR 0137), `P::First()`,
  `T::First()`, and, in the functions of a made type (their signatures and
  bodies), of `Self`, `Self::First()`. They are resolved
  as in an expression, in each instance, and the value must be a type, else
  `ty::not-a-type`.
- A name without arguments after `::` is no type: after a call it is
  `parser::unexpected-token`, since a type has no types in it but those its
  functions give; `P::X` keeps the error it has.
- It is a call, so it needs computing in ADR 0136's sense, and the call written
  in it is a call edge as any in a type position (ADR 0126, 0129, 0136).
- **In the members of a made type** `Self` still names only the type
  (`resolve::unknown-self` before `::`, ADR 0130). A path to a function of the
  type itself by another way, as `W(T)::First()` in a field of `W`, and one
  through a constant that denotes the struct whose field it is, needs the
  members of a type whose members are being computed: `ty::cycle`, as a length
  that calls a function through such a constant is today. `D::First()` in a
  field of the declared struct `D` names the function without looking at `D`,
  and stays what it is: accepted, unless `First` itself needs `D`'s members
  (`ty::cycle`).
- The same form is accepted where a type is written as an expression and read as
  one (`Option(Pair(u8, u16)::First())`, ADR 0125).

### In patterns

Nothing changes: `::` after a call is no pattern, and a path through a constant
or a parameter is not resolved (ADR 0130). `.V` names the variant at every
position, since its type is known.

### The variants of `Option` and `Result`

They have a path now, with the type's arguments, in expressions:
`Option(u32)::None`. `.None` stays the usual spelling, where a type is expected.
`Option::None`, without arguments, stays `resolve::not-an-enum`, and its help
shows both spellings.

### How variants are shown

A variant of an enum **made by a function** is shown as `.V`, as those of
`Option` and `Result` are (ADR 0044), **where a diagnostic shows what to write**:
the witnesses and the help of `ty::non-exhaustive-match`, the `match` that the
help of a rejected cast suggests, and the examples of variants in the help of
`ty::unknown-variant` and `ty::untyped-variant`. No path names such a variant in
a pattern, and `.V` can be written wherever the pattern goes.

Where a diagnostic or a dump **identifies** a variant, nothing changes:
`Slot(u8)::Used` in a message or a label about it (`ty::wrong-payload-count`,
what a failed value is of), in the name of an instance, in the notes of a chain,
in symbols and in `--emit` dumps. Variants of declared enums stay `E::V`
everywhere, and those of `Option` and `Result` `.V`. The help of
`ty::wrong-payload-count` for a *pattern* is the one place where an identifying
diagnostic also shows what to write: its message and labels keep `Slot(u8)::V`,
and its examples are `.V(_)` and `.V`, which the user can paste. The help for
an expression keeps `Slot(u8)::V(...)`, which parses (step 7).

### In the compiler

- The syntax tree gains a call path in expressions and in types. HIR lowers what
  comes before `::` with the code of type positions, and the rest to the path
  through a type value that ADR 0130 added.
- A path through a constant or parameter in a type position becomes a
  compile-time body of its own, as a call there does (ADR 0125).
- Nothing after HIR is new.

### Diagnostic codes

No new code. `resolve::not-an-enum`, `resolve::unknown-path` and
`resolve::unknown-self` lose the type positions above; the last one keeps the
members of a made type.

### Conformance tests

- **ui (parser):** each form, with trailing commas, nested as an argument, as an
  operand (`Ring(u8, 8)::new(0).count() + 1`), in a condition
  (`if Flag(u8)::on() { }`), after `&`, `-` and `*`, two and three levels, and in
  every type position; rejected: after a method call, after parentheses, after
  an index, in a pattern, a literal after it, a name without arguments in a type.
- **ui (resolve):** an unknown path before the call, an unknown name after it in
  a function nobody calls (accepted, as any path through a type value), the help
  of `Option::None`; a path through a constant whose type is computed, in a type
  position (the help of ADR 0137).
- **ui (typeck):** a function, a variant with and without values and a type
  function of a made struct, a made enum, `Option` and `Result`, and of a
  declared type that a type function returns; generic arguments of the function
  itself (`Ring(u8, 8)::get(3)`); in a generic function, with arguments that
  name its parameters; each code above, with the instance's chain; a variable in
  the arguments of a type function (`ty::not-comptime`), and `Option(t)::None`
  with a variable (`resolve::unknown-type`, as in a type position); a call that
  gives `u8`, with `::f()`; a call of a function that returns `u32`; `P::First()`, `T::First()` and `Pair(..)::First()` as the type
  of a parameter, a return, a `let`, a field of another type, a length's
  `size_of` and a `comptime` parameter, and `Self::First()` in the signature and
  the body of a function of a made type; one that returns a value of type `u32`
  (`ty::not-a-type`); one that fails, reported once with its chain; the members:
  `Self::First()` (`resolve::unknown-self`), `W(T)::First()` in a field of `W`
  and a path through a constant to the struct itself (`ty::cycle`), `D::First()`
  in `D`, accepted, and with a `First` that asks `size_of(D)` (`ty::cycle`); a
  function's return type naming itself (`ty::cycle`).
- **ui (typeck):** the witnesses and the help of a `match` on a made enum, with
  `.V`, and nested; a message about a variant and a chain with an instance whose
  argument is one, as before; `ty::wrong-payload-count` for a pattern, with
  `Slot(u8)::V` in the message and `.V` in the help.
- **ui (mir):** a call through such a path gives the MIR of the same call
  through a constant.
- **e2e:** the program of the step calls `Sensor(..)::new(..)` and
  `Option(u32)::None` so, on both targets at both levels.

## Consequences

- A made type is used without naming a constant for it first, and a variant of
  `Option` or of a made enum can be written where no type is expected.
- A generic type can say what types it works with, as a function returning
  `type`, and generic code can name them in signatures: `r: Result(u8,
  B::Error())`.
- The witnesses of a `match` on a made enum can be pasted into the program.
- One more form before `::`, whose arguments are read as types: `f(x)::g()` with
  `f` an ordinary function is an error that says so, not a method call.

## Alternatives considered

- **Patterns too** (`Option(u32)::Some(let x: u32)`) — needs patterns resolved
  in type checking, for a longer spelling of `.Some`.
- **Expressions only**, types through a constant — the forms through a constant
  and a parameter do not exist in type positions either, so a signature that
  depends on a type function of `T` could not be written at all.
- **Any expression of type `type` before `::`** (`(*const u8)::f`, `t::f` with a
  variable) — built-in types have no functions, and a variable's type is known
  only while its body runs.
- **A struct literal after the call, in parentheses** (`(Ring(u8, 8)) { .. }`)
  — a rule for a form a constant or `Self { .. }` already gives.
- **Keeping `Slot(u8)::Free` in diagnostics** — a path the reader cannot write
  in a pattern.
