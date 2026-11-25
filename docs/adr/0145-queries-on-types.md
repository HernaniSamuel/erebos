# 0145. Queries on types

- Status: Accepted
- Date: 2026-11-24
- Amends: 0049 (eight built-in names no item may take)

## Context

ADR 0124 gives M6.4b "the queries on types such a condition needs
(`is_integer(T)`, `is_copy(T)`, ...)" and leaves which ones exist and what they
answer. `is_copy(t)` exists (ADR 0131): a built-in function of an expression of
type `type`, whose call is a compile-time expression. ADR 0131 says that M6.4's
queries take the same form. Comparing two types exists as well (ADR 0125), so a
query is needed only for a **kind** of type, which no comparison states.

## Decision

Eight built-in functions, each taking one expression of type `type` and giving
a `bool`:

| Query | True for |
|---|---|
| `is_integer(t)` | the ten integer types: `u8`, `u16`, `u32`, `u64`, `usize` and their signed ones |
| `is_signed(t)` | the signed integer types: `i8`, `i16`, `i32`, `i64`, `isize` |
| `is_pointer(t)` | a raw pointer, `*const` or `*mut`, volatile or not, to a slice type included |
| `is_reference(t)` | a reference, `&` or `&mut`, volatile or not, to a slice type included |
| `is_array(t)` | `[T; N]` |
| `is_slice(t)` | a pointer or a reference to a slice type: `*const [T]`, `&mut [T]`, ... |
| `is_struct(t)` | a struct, declared or made, of `core` too; not a bit-field struct, not a peripheral type |
| `is_enum(t)` | an enum, with payloads or without, declared or made, `Option(T)` and `Result(T, E)` included |

- The answer is that of the type the argument denotes, through aliases and
  computed types. For every other type it is `false`: `bool`, `()`, `!`,
  `type`, `[T]` by itself, a bit-field struct, a peripheral type. Those that
  are one type are asked with `==` (`T == bool`).
- `is_slice` is true together with `is_pointer` or `is_reference`, since a
  slice in Erebos is the pointer or the reference (ADR 0031, 0108). The other
  kinds exclude each other, except that `is_signed` implies `is_integer`.
- A query asks only what a type is. It needs no layout, no members of a made
  type and no `#[copy]` condition, so it is never part of a cycle and does not
  fail because the type reaches a failed value.
- An argument that is `{error}` makes the call fail without a report, as
  `is_copy` does (ADR 0131).
- Where a call may be written is ADR 0131's rule for `is_copy`: in a body
  compiled for the target, in a place required at compile time, or it is
  `ty::type-at-run-time`. The condition of an `if comptime` is one (ADR 0143).
  An argument that is not of type `type` is `ty::mismatched-types`; another
  number of arguments is `ty::wrong-arg-count`.
- Each name is built in, as `is_copy` is: an item with it is
  `resolve::reserved-name` (ADR 0049), a variable may have it, and a call of it
  is always the built-in.

In the compiler, `is_copy` and the eight are one form in HIR and one operation
in MIR, with the query as a part of it, so a validator rule, an evaluator case
and a dump exist once. Nothing in code generation. Dumps print the query's
name as written: `is_integer` in `--emit=typeck`, `is_integer(_1)` in
`--emit=mir`, as they print `is_copy` today.

### Diagnostic codes

No new code.

### Conformance tests

- **ui (resolve):** an item with each name; a variable with one.
- **ui (typeck):** each query on each kind of type of the language, in a
  `comptime` block of `assert`s: the ten integers, `bool`, `()`, `!`, `type`,
  the four raw pointers, the four references, pointers and references to
  slices, `[T]`, an array, one of length 0, a struct, a `#[packed]` one, one of `core`, a made
  one, a bit-field struct, an enum with and without payloads, a made enum,
  `Option(u8)`, `Result(u8, !)` and a peripheral type; through an alias (of a type, and of `type`), a
  computed type and a `comptime` parameter; a struct with a failed length
  (answered) and a failed type (silent); a made type whose members ask a query
  of the type itself (no cycle); a query outside a place required at compile
  time (`ty::type-at-run-time`); `is_integer(5)`; no argument and two.
- **ui (mir):** the operation in a type function, and the constant where the
  type is known.
- **unit:** the validator rule, with each query.
- **e2e:** the program of the step uses each query.

## Consequences

- Conditions of `if comptime` and of `#[copy(..)]` can ask for a kind of type.
- Nine names are taken from programs with `is_copy`; none in the repository uses
  them.
- No query gives a part of a type (an element, a pointee, a length): generic
  code over arrays takes them as `comptime` parameters. M6.5 needs queries on
  fields and functions, and may add those with them.

## Alternatives considered

- **Queries that decompose a type** (`element(T)`, `pointee(T)`,
  `array_len(T)`) — needed to print any array from its type alone; more names
  and more errors, and nothing of this step needs them.
- **One query `type_kind(T)` giving an enum of `core`** — one name, but longer
  at every use, and each new kind of type changes the enum.
- **Functions of `core`**, not built-in names — no name taken, but `is_copy` is
  built in (ADR 0131), and a `use` would be needed for what a condition reads
  most.
- **`is_slice` true for `[T]`** — the type no value has; `is_slice(T)` for a
  parameter `v: T` would then always be false.
- **`is_struct` true for a bit-field struct** — it is a scalar (ADR 0059), and
  code over the fields of a struct would meet it.
- **`is_bool`, `is_never`, `is_unit`** — one type each, which `==` asks.
