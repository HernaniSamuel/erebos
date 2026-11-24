# 0139. `Option` and `Result` defined in `core`

- Status: Accepted
- Date: 2026-11-23
- Amends: 0045 (the types are made by functions of `core`), 0052 (`core` holds
  them; the compiler knows them by path), 0096 (their copy is a `#[copy]`
  condition), 0125 (what `Option(e)` and `Result(e, f)` denote), 0126 (their
  instances are not levels of a chain, nor counted), 0129 (how they are shown
  and spelled, and when their members are computed)

## Context

ADR 0045 built `Option(T)` and `Result(T, E)` into the compiler until generics
exist, and says that they become functions of `core` returning enums with the
same variants, values, tag type, order and layout, no program changing. ADR
0124 assigns that to M6.3: their names stay reserved and seen from every
module, and `?` recognizes their instances as the compiler's own items, with no
trait. The roadmap leaves open how `?` recognizes them, and how the names stay
reserved and visible once they are items of `core`.

ADR 0129 to 0131 give the mechanism: a function whose final expression is an
`enum: u8 { .. }` makes a type that is its instance, with `#[copy(is_copy(T))]`
computed per instance. ADR 0138 lets a payload be `!`.

Three differences stand between an ordinary call of such a function and
`Option(T)` as programs use it:

1. **Arguments.** An argument of a `comptime` parameter may name no variable
   (`ty::not-comptime`, ADR 0126). `Option(e)` takes any expression of type
   `type` (ADR 0125), so a type function may write `t = Option(t);`, which ADR
   0133 uses as its example, while `t = Mk(t);` is an error.
2. **Errors.** A wrong member of a made type is reported in the body of its
   maker, with the chain (ADR 0129). `Option(&u8)`, `Option([u8])` and a type
   too large are reported today where the program wrote them; as members they
   would point into `rt/core.ers`, where ADR 0052 says that an error is a bug of
   the compiler.
3. **Limits.** Each instance counts for the depth of a chain and for the 10,000
   of a program (ADR 0126), and members nested inside each other are limited to
   64 (ADR 0129). `Option(T)` counts for none of them today.

## Decision

### The definition

`rt/core.ers` declares, as `pub` items of the root of `core`:

```
pub fn Option(comptime T: type) -> type {
    #[copy(is_copy(T))]
    enum: u8 { None = 0, Some(T) = 1 }
}

pub fn Result(comptime T: type, comptime E: type) -> type {
    #[copy(is_copy(T) && is_copy(E))]
    enum: u8 { Ok(T) = 0, Err(E) = 1 }
}
```

They are functions that make types (ADR 0129), and their types are made enums:
the variants, the layout, whether a value is copy or linear, matching, calls and
the functions such a type may have are those of any made enum. **They have no
functions in M6.3.**

### The names

- `Option` and `Result` stay **names of built-in types** (ADR 0045): every
  module sees them without a path, and any item, module or `use` of the program
  with one of these names is `resolve::duplicate-type`, `use core::Option;`
  included. The declarations in `core` are the only items that have them.
- The same two functions may also be named by a path, `core::Option(u8)`, or
  through a `use` with another name, `use core::Option as Maybe;`. What is
  written then means the same: what follows is about the **function named**, not
  about how it is named.
- The compiler knows the two functions by their paths, `core::Option` and
  `core::Result`, as it knows `core::PanicInfo` (ADR 0052).

### A call of `Option` or `Result`

A call of either keeps the form ADR 0045 and 0125 give it, which is not that of
an ordinary generic function:

- Its arguments are **types, not `comptime` arguments**: in a type position,
  each is a type position; in an expression, each is any expression of type
  `type`, a variable of a type function included. Any other rule of ADR 0125 on
  type expressions holds (`ty::type-at-run-time` in a body compiled for the
  target).
- An argument must be a type a payload may have: ADR 0045's list, and `!` (ADR
  0138). One that is not is reported **at the argument**, with the code and the
  text it has today: `ty::unsized` for `[T]`, `ty::type-in-memory` for `type`,
  `ty::reference-position` for a reference (ADR 0105, 0132), the code of a
  peripheral type by value (ADR 0058); for a computed type, in the instance that
  computes it, with its chain. The whole type is then `{error}`.
- A wrong number of arguments, or none, is `resolve::type-argument-count`, found
  in name resolution. `Option` alone, in a type position, is too.
- A type too large is `ty::too-large` at each place it is written, as ADR 0045
  says, and a type that contains itself is `ty::infinite-size` at the first
  struct or enum of the cycle that the **program** declares or makes.

So **no diagnostic is found in the body of either function, and none labels
`rt/core.ers`**: whatever can go wrong in their members is an argument that was
rejected before. A `ty::cycle` that goes through one of their types, or through
its copy condition, gives it no label and does not name the condition in its
note, so that it reads as today: "whether `M1` is copy, then whether `M2` is
copy" for `#[copy(is_copy(Option(M2)))]` on `M1` and the reverse on `M2`.

### Their instances

- The type `Option(T)` is that of the instance of `core::Option` with the type
  `T` (ADR 0129), so equal arguments give one type, as in ADR 0045.
- Such an instance is **not a level of a chain**: the type it makes is made by
  the compiler directly, with no call edge, no depth, never held, and not
  counted in `ty::too-many-instances`. Nothing in either body can call anything,
  so the limits, which stop chains, lose nothing.
- Its **members need no evaluation and are there as soon as the type is made**:
  the payload types are the arguments, and the values and the tag type are
  literals. So they never nest in another type's members (ADR 0129). The
  arguments' own members are computed when ADR 0129 says, not by making
  `Option` of them.
- Its **copy condition** is evaluated when something asks whether the type is
  copy, and is the member ADR 0131 describes. It replaces ADR 0096's "`Option(T)`
  with `T` copy, `Result(T, E)` with `T` and `E` copy", and answers the same
  for every type those could hold. Asking late changes no verdict, which ADR
  0131 guards against: the condition reports nothing of its own, and fails only
  when an argument's own condition failed, which makes that argument, and so the
  whole type, erroneous by ADR 0131 whether or not this one was asked. A cycle
  of conditions always holds one of the program, since type arguments alone are
  finite, and is reported at the first of those.
- For depth and size of types (ADR 0128, 0133) they count as before.

When one of them gains functions, a call of such a function is a call edge from
the code that calls it, as for any made type (ADR 0130); these rules are about
making the type.

### How they are shown

Their types are shown, in diagnostics and dumps, and spelled in symbols as ADR
0045 and 0126 say: `Option(u32)`, `Result([u8; 4], ParseError)`, with no
`core::`. Their variants are shown as `.None` and `.Ok(_)` (ADR 0044). Dumps
list each one after the declared enums, sorted by name (ADR 0045); they leave
out the two functions and their instances with the rest of `core` (ADR 0052).

A variant of one of them is reachable from every module.

### `?`

`?` (ADR 0046) takes a value whose type was made by `core::Option` or
`core::Result`, and its function's return type must be made by the same one. The
compiler finds the variants by name in the definition: `Some` and `None`, `Ok`
and `Err`. An enum of the program with the same variants is not one of them
(`ty::try-operand`).

### In the compiler

- HIR keeps the ids of the two functions, and the forms it has today for a
  written type `Option(T)` and for the expression `Option(e)`. Normalizing the
  first gives the made enum of the instance; the second stays an operation of
  its own in MIR, which the evaluator runs on type values as it runs `*const e`
  (so `t = Option(t)` works), and which asks `query` for the same made enum.
- `query` makes the two types from `core`'s definition, as any made enum; the
  second origin of enums that ADR 0045 added goes, and with it the enum
  definitions written in Rust and the special case of copy.
- `src/builtin.rs` goes: name resolution knows the two names, and the parser
  none.
- Layer edges do not change (ADR 0003, 0028, 0063).

### Diagnostic codes

No new code, and no code changes meaning.

### Conformance tests

- **Every existing test of `Option`, `Result` and `?`** passes with the output
  it has, but for what ADR 0138 and ADR 0140 change.
- **ui (resolve):** `core::Option(u8)` and `use core::Result as R;` in types and
  expressions, each the type `Option(u8)` or `Result(..)` is; `use
  core::Option;` (`resolve::duplicate-type`); a wrong count through each
  spelling.
- **ui (typeck):** `core::Option(u8)` passed where `Option(u8)` is expected;
  `Option(T)` in a generic function with `T` a reference, `[u8]` and `type`, at
  the argument with its chain, through each spelling; a type too large and one
  that contains itself, through each spelling, with no label in `rt/core.ers`;
  an enum of the program with the variants of `Option`, under `?`
  (`ty::try-operand`); `t = Option(t)` in a type function; `Option(T)` in an
  instance at depth 64, accepted; 64 nested `Option`s of a made type whose
  length needs another type's size, accepted as before; the copy of `Option` and
  `Result` of copy, non-copy, linear and failed arguments; a cycle of `#[copy]`
  conditions through `Option`, with the labels and the note it has today;
  `ty::private-variant` never reported for them, from any module.
- **ui (dumps):** `--emit=hir`, `--emit=typeck` and `--emit=mir` of a program
  that uses both, with nothing of `core`.
- **Unit test:** the ids of the two functions are found in `core`, and the
  variants `?` uses exist in their definitions.
- **e2e:** every program with options and results, unchanged; `core::Option` in
  one; and the program of the step, a driver generic over its error type with an
  infallible instance (plan `.claude/plans/M6.3.md`).

## Consequences

- `Option` and `Result` are Erebos code that a reader finds in `rt/core.ers`,
  and functions of these types can be added there, in a later step, without
  touching the compiler.
- What ADR 0045 built into the compiler shrinks to the form of the call and the
  check of its arguments. That is less than ADR 0124's "lose their special
  place": the two names stay special in name resolution, in the check of
  arguments and in the limits.
- A library that wants the same quality of errors for its own types waits for
  requirements (M6.5), and one that wants `Mk(t)` with a variable for a rule
  that nothing needs yet.
- A program that names neither pays nothing: a generic function nobody calls
  gets name resolution only.

## Alternatives considered

- **An ordinary call** — removes more of the compiler, but `t = Option(t)`
  becomes `ty::not-comptime`, errors in arguments point into `rt/core.ers`, and
  a program near a limit changes verdict, against ADR 0045's "no program
  changes".
- **An ordinary call, with makers accepting type variables inside type
  functions** — uniform and breaks nothing, but a call whose arguments are known
  only while the body runs has no instance when it is type checked; that is a
  feature of its own, and leaves the errors and the limits.
- **A prelude** bringing `core` items into every module — ADR 0052 refused it;
  two reserved names need no mechanism.
- **`?` on any enum with the right variants** — recognition by shape makes the
  meaning of an enum depend on its names; a trait is out of the language (ADR
  0124).
- **An attribute marking the two functions** (a lang item) — nothing but the
  compiler would write it; a path is what `core::PanicInfo` uses.
- **Functions such as `is_some` and `unwrap_or` now** — useful, but which ones,
  and what they do with values that are not copy or are linear, is a design of
  its own; adding them later breaks nothing.
- **Members computed as any made type's** — `Option`s nested around a made type
  whose members nest too would reach ADR 0129's limit of 64, which they do not
  count for today.
