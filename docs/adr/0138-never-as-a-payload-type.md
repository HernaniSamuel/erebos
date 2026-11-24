# 0138. `!` as a payload type: variants without a value

- Status: Accepted
- Date: 2026-11-23
- Amends: 0034 and 0039 (`!` is a payload type), 0036 (the tag of a variant
  without a value is a value that is no variant), 0040 (patterns, exhaustiveness
  and dead arms with such variants, where it restates 0037), 0042 (no chain for
  an alternative that matches no value), 0045 (`!` is a type argument of
  `Option` and `Result`), 0046 (`?` on them), 0131 (`is_copy(!)` is true)

## Context

Generic code chooses an error type later: a driver over a bus returns
`Result(u8, E)`, and a bus that cannot fail has no error to give. ADR 0124
decides that `!` becomes a valid type argument in M6.3, so that such a driver
has an instance `Result(u8, !)`: "a variant whose payload is `!` has no value,
so a `match` need not cover it and `?` never takes it; `!` stays no type of
memory everywhere else". It leaves to M6.3 the coverage of `match`, `?` and the
layout.

What rules it out today: ADR 0039 makes `!` no payload type, because a payload
is memory, and a tag read from memory may name the variant; its payload would
then be a `!` read from memory, which ADR 0034 excludes. ADR 0045 makes `!` no
type argument for the same reason. The rule is applied to types written and to
types computed alike: `Slot(!)` of a made enum `Used(T)` is
`ty::never-in-memory` in its instance. `!` is already a valid argument of an
ordinary `comptime T: type` parameter; an instance reports it wherever it uses
`T` for memory or for a parameter (`ty::never-in-memory`, `ty::param-type`).

`is_copy(!)` is `false` (ADR 0131). A condition `#[copy(is_copy(T) &&
is_copy(E))]` would then make `Result(u32, !)` non-copy, unlike
`Result(u32, u8)`.

## Decision

### The rule

**`!` may be the type of a payload value**, in any enum: declared or made by a
function, written `!` or computed to be it. It stays no type of memory in every
other position of ADR 0034. In particular `!` is an argument of `Option` and
`Result`: `Result(u32, !)`, `Option(!)`, `Result(!, E)`.

A variant with a payload value whose type is `!` is a **variant without a
value**: no expression of type `!` finishes, so none can be built. Only `!`
itself counts. A variant holding an enum all of whose variants are without a
value is an ordinary variant.

Building one is written as any variant is: `.Err(die())`, `.Err(e)` with
`e: !`. It is checked as ADR 0039 says, and at run time its value never
finishes, so nothing is built.

### Memory whose tag names one

The tag of a variant without a value is **a value that is no variant** (ADR
0036): only memory written by other means can hold it, and nothing reads the
payload it would have. So no `!` is ever read from memory, as ADR 0034
requires, and the program stays defined: copying such bytes is fine, and a
`match` or a `?` treats the tag as it treats any other that is no variant.

### Patterns

A pattern may name a variant without a value, and gives its payload values
patterns as for any variant: at a position of type `!`, `_` and `let e: !` are
accepted, and a literal, a variant or a constant is the error it is at a
position of struct type (ADR 0040: `ty::mismatched-types`, or
`ty::constant-pattern-type`).

An alternative of an arm that names a variant without a value, at any depth,
**matches no value**. So does one with a nested or-pattern none of whose
alternatives is left when those that match no value are taken away; a nested
or-pattern with some left means those.

- **Exhaustiveness** (ADR 0040): the values of an enum at any position are its
  variants that have a value. `match r { .Ok(let v: u32) => v }` is exhaustive
  for `Result(u32, !)`, `match o { .None => 0 }` for `Option(!)`, and `match r
  { }` for `Result(!, !)`. No witness names a variant without a value.
- **Dead arms:** an alternative that matches no value covers nothing, and is
  never `ty::unreachable-pattern` itself: `.Err(let e: E) => ..` in a generic
  function is accepted in the instance with `E = !`, and so is `.Err(_)` written
  twice or after `_` there. Every other alternative is judged as if those were
  not written; a `_` after `.Ok(_)` and `.Err(_)` is not dead, since the tag of
  `Err` is a value that is no variant.
- **Which arm runs:** a tag that is no variant goes to the first catch-all arm
  or calls the panic function (ADR 0036, 0040), the tag of a variant without a
  value included, also when an arm names that variant.
- **The arms that never run:** an arm all of whose alternatives match no value
  is **type checked** like any other and is **no code**: it is not built into
  MIR, as code after an expression of type `!` is not. So ADR 0032 does not
  check it, its moves, borrows and linear values are not followed, and its calls
  are in neither graph of ADR 0120 and 0123, whose rules do not change: both are
  read from MIR. A call in it still names its instance, which is checked and
  compiled as ADR 0126 says. An `unsafe` block in it is used by what it holds,
  as any (ADR 0119, 0127).
- **The type of the `match`** comes from its arms, as ever, those that never run
  included: `match r { .Ok(_) => 1 }` on `Result(!, !)` has the type of `1`.
  Without arms it is `!`. When no arm can run, control does not continue after
  the `match`, whatever its type, and the code after it is not built into MIR,
  as after a `match` whose arms all diverge.

### `?`

The rules of types of ADR 0046 do not change: the function returns the same
kind, with the same `E`, also when `E` is `!`. Neither success nor failure is
taken when its variant has no value:

- on `Result(T, !)`, `e?` gives the value of `Ok`, and any other tag calls the
  panic function;
- on `Result(!, E)` and `Option(!)`, `e?` has type `!`: it returns the failure,
  or calls the panic function. `serve()?;` as the last statement of a function
  is a server that only an error ends.

### Layout and calls

A payload value of type `!` takes no bytes and has alignment 1, as a zero-sized
one does; the other values of its variant keep theirs. Nothing else changes:

| Type | Size | Alignment | Payload at |
|------|------|-----------|------------|
| `Result(u32, !)` | 8 | 4 | `Ok` 4 |
| `Result(u8, !)` | 2 | 1 | `Ok` 1 |
| `Result(!, u32)` | 8 | 4 | `Err` 4 |
| `Option(!)`, `Result(!, !)` | 1 | 1 | none |

The C twin of a variant without a value has the members of its other payload
values and none for `!`. The type crosses calls as any enum with payloads of
its size does (ADR 0025, 0075).

An enum with a variant without a value is an enum **with payloads**: the
variants keep their declared values, and the tag its type.

### `is_copy(!)`

`is_copy(!)` is **true**: `!` has no value to duplicate. So `Result(u32, !)` is
copy under `#[copy(is_copy(T) && is_copy(E))]`, and so is any made type that
asks `is_copy(T)` with `T = !`. `!` is not linear. The answers for a peripheral
type and for `[T]` stay `false`. The compiler's own check of copy, which ADR 0131
keeps apart from the built-in's answers, counts `!` as copy already, so
`ty::copy-field-not-copy` never names a payload of type `!`.

### What does not change

- A parameter whose type is computed to be `!` is `ty::param-type` in its
  instance: `fn log(comptime E: type, e: E)` has no instance with `E = !`.
  Generic code passes an error on with `?`, `return .Err(e)` or a payload of
  its own enum, which all accept `!`; code that must call `log` waits for
  `if comptime` (M6.4), whose condition can be `E == (!)` (ADR 0125).
- `match` on a value of type `!` is `ty::match-type` (ADR 0040).
- Fields, elements, pointees, statics, constants, layout queries and casts
  reject `!` (ADR 0034), in made types too.

### In the compiler

Type checking and MIR building ask the same question of a variant, whether one
of its payload types, normalized, is `!`. MIR has enums whose payload types
include `!`, but no place of type `!` is read or written (rule T3, ADR 0095,
unchanged): the code that would do it is not built. A `match` none of whose arms
can run has no join block, as today when every arm diverges. Code generation
tells LLVM nothing about tags, as before (ADR 0036).

### Diagnostic codes

No new code. `ty::never-in-memory` loses the positions "payload type" and
"type argument"; `ty::non-exhaustive-match` and `ty::unreachable-pattern`
follow the rules above.

### Conformance tests

- **ui (typeck), accepted:** `!` as a payload of a declared enum, alone and
  beside another value, of a made enum, and as each argument of `Option` and
  `Result`, written, through a constant, through a `comptime` parameter and from
  a variable of a type function; the layouts of the table in a `comptime` block;
  `match` without the arm, with it, with it twice, after `_`, inside
  `Option(Result(u32, !))`, in a nested or-pattern, with a `_` arm after both
  variants; `match r { }` on `Result(!, !)`, where a `u32` is expected, and a
  `match` on it with one arm of type `u32` and code after it; a generic function
  whose `match` has both arms, with `E = !` and with `E = u8`; `?` on `Result(T,
  !)`, `Result(!, E)` and `Option(!)`; `.Err(die())`; a value of `Result(u32,
  !)` used twice; `is_copy(!)` in a `comptime` assert; a linear `T` in
  `Result(T, !)`, consumed in the `.Ok` arm alone; a use after a move inside an
  arm that never runs (accepted) and a type error there (reported).
- **ui (typeck), rejected:** a missing `.Ok` on `Result(u32, !)`, with the
  witness `.Ok(_)` only; `match o { .None => 0 }` on `Option(Result(!, !))`, with
  the witness `.Some(_)`; a literal, a variant and a constant pattern at a
  position of type `!`; `?` on
  `Result(T, !)` in a function returning `Result(U, u8)` and in one returning
  `u32`; `[!; 2]`, a field `!` and a made struct field `T` with `T = !`
  (`ty::never-in-memory`), a parameter `e: E` with `E = !` (`ty::param-type`);
  two ordinary arms where the first covers the second, beside an arm without a
  value (`ty::unreachable-pattern` still).
- **ui (mir) and (codegen):** no code of an arm that never runs; nothing after a
  `match` with no arm that can run, with an arm and without; `?` with one case
  and with none; a `match` that names such a variant and has a `_` arm.
- **ui (eval):** the tag of `Err` in a `Result(u32, !)` built from bytes,
  reaching a `match` without a catch-all and a `?` (`eval::panic`), and a `_`
  arm, which takes it.
- **ui (analysis):** a function called only from an arm that never runs, whose
  call would be a recursion (accepted).
- **Unit tests** of the search (`src/ty/usefulness.rs`): witnesses at the
  scrutinee and nested.
- **Layout and calls against clang:** structs with fields of the types of the
  table; `Result(u32, !)` passed to C and returned from it, in both directions.
- **e2e:** the driver of the step (plan `.claude/plans/M6.3.md`); a byte array
  whose tag says `Err` read through a cast pointer as a `Result(u32, !)`, which
  panics in a `match` with `.Ok` alone, in one that names `Err` too and in a
  `?`, and reaches `_` in another, at both optimization levels.
- **Differential test** (ADR 0027): the generic functions above at compile time
  and at run time.

## Consequences

- Code generic over its error type has infallible instances, whose callers
  write one arm, `match r { .Ok(let v: u8) => v }`.
- `Option` and `Result` need no exception of their own for `!`: they are enums
  like any other (ADR 0139).
- A declared enum may have a variant nobody can build, `B(!) = 1`. It is of
  little use, and harmless.
- An error in an arm that never runs is found when it is an error of types, and
  not when an analysis of MIR would find it, as in code after `loop { }`.
- An infallible `match` still costs the compare of its tag, since the compiler
  assumes nothing of memory (ADR 0036); LLVM removes it where it sees the value
  built.

## Alternatives considered

- **`!` as a payload only where the type is computed** — catches `B(!)`
  written by hand, at the cost of a second rule for one type.
- **`!` only as an argument of `Option` and `Result`** — a generic enum of the
  program's own could not be instantiated with `!`, and the two types, now
  written in Erebos (ADR 0139), would be an exception in the compiler.
- **An arm on a variant without a value as a dead arm** — stricter, but a
  generic function with `.Err(let e: E)` would have no instance with `E = !`
  before `if comptime`.
- **An arm that runs when the tag says so** — `.Err(_)` reads no payload, so it
  would be sound, but `.Err(let e: !)` would read a `!` from memory; two rules
  for two spellings of one pattern.
- **Counting such tags as covered, with no check at run time** — an
  `unreachable` default would make memory with that tag undefined, which ADR
  0036 refuses.
- **Emptiness computed through types** (`Result(!, !)` as a payload) — more
  matches would be exhaustive, but a nested rule with recursion through types,
  for no program yet. It can come later: it only accepts more.
- **`?` on `Result(T, !)` in any function** — short in `main`, but whether `?`
  compiles would depend on the error type, and a generic function could compile
  in its infallible instance only.
- **Accepting parameters of type `!` in instances** — more generic code would
  compile, but each such instance is a body that can never be called, with a
  rule in the ABI, the stack bound and MIR.
- **Keeping `is_copy(!)` false** — `Result(u32, !)` used twice would be
  `ty::use-after-move`.
