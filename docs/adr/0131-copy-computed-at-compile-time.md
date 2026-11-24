# 0131. Copy computed at compile time: `#[copy(cond)]` and `is_copy`

- Status: Accepted; amended by 0138 (`is_copy(!)` is true)
- Date: 2026-11-18
- Amends: 0096 (`#[copy]` takes an optional `bool`; a struct or enum is copy
  when its condition is true), 0048 (a failed condition of `#[copy]` is a
  failed value), 0029 (the condition of `#[copy]` is a place required at
  compile time), 0049 (`is_copy` is a built-in name no item may take)

## Context

ADR 0096 makes copy opt-in: a struct or an enum with payloads is copy when it
is declared `#[copy]`, and the attribute takes no argument. ADR 0124 decides,
for types made by functions (ADR 0129), that `#[copy]` takes an optional `bool`
computed at compile time, with `is_copy(T)`, so that a made type is copy for
some arguments and not others: `Ring(u32, 4)` copy, `Ring(Transfer, 4)` not.
Without an argument it means `#[copy(true)]`. ADR 0094 left the question to
M6, and the roadmap leaves its details to M6.2.

Today whether a struct or enum is copy is a flag fixed when its item is
lowered. The check of ADR 0096 (`ty::copy-field-not-copy`) makes the
declaration true, so no type is computed recursively.

## Decision

### The attribute

`#[copy]` and `#[copy(e)]` may be written where ADR 0096 allows `#[copy]`: on
a struct (not a bit-field struct) and on an enum with payloads, declared as
items or made by functions (ADR 0129). `#[copy]` is `#[copy(true)]`.

- `e` is an expression of type `bool`, **required at compile time** (ADR 0029).
  On an item it is evaluated once, and may name constants and call functions as
  any constant may. On a made type it is evaluated in each instance, and may
  also name the `comptime` parameters of the function that makes the type, and
  `Self`.
- The other rules of ADR 0096 hold: on another item it is
  `resolve::misplaced-attribute`, twice it is `resolve::duplicate-attribute`,
  and with `#[linear]` it is `resolve::conflicting-attributes` whatever `e` is
  (ADR 0101), since the conflict is in what is written.
- `#[copy(false)]` is valid: the type is not copy, as without the attribute. A
  condition computed from arguments needs that value.

### Which types are copy

ADR 0096's list holds, with its last item now reading: a struct or an enum with
payloads **whose `#[copy]` condition is true**.

**When the condition is evaluated.** It is a member of its type: for an item,
it is evaluated when the item is checked, as every item is (ADR 0028), or
earlier if something needs it; for a made type, when the type's members are
computed (ADR 0129: when needed, or when the loop over instances checks the
instance that made the type). Its value is kept. So every condition is
evaluated and its errors reported, whether or not anything copies the type,
and whether a type is erroneous because its condition failed does not depend
on which body first asked.

**What reading it needs.** Whether a type is copy reads its condition's value
and nothing else: not its fields, and not whether it reaches a failed value.
The check that a true condition holds (`ty::copy-field-not-copy`, below) is a
separate check of the type, and asks only whether each field's type is copy,
which for a pointer field needs nothing of its pointee. So a condition such as
`#[copy(is_copy(T))]` on `Cursor(T)`, where `T` is a struct holding a
`*const Cursor(T)`, reads `T`'s condition only, and is no cycle.

When the condition is true, the check of ADR 0096 applies: every field and
payload value must be copy, else `ty::copy-field-not-copy` at the attribute,
once per field. On a made type, the check runs in each instance whose
condition is true, and is reported as an instance's diagnostics are (ADR 0126):
`#[copy]` without argument on `Ring` with `T = Transfer` is an error in that
instance; `#[copy(is_copy(T))]` makes `Ring(Transfer, 4)` simply not copy.

Linear stays derived from the fields (ADR 0101), in each instance of a made
type.

### A condition that fails

A condition that is not of type `bool` is `ty::mismatched-types`; one whose
evaluation fails reports its own error (a division by zero, a failed `assert`,
`ty::not-comptime`, ...). A condition that needs whether its own type is copy,
directly (`#[copy(is_copy(Self))]`) or through other types, is `ty::cycle`,
reported once, naming each type of the cycle (ADR 0028's `ty::cycle` shows
the cycle), at the condition that comes first in the order the compiler
numbers files and offsets, and, between instances of one made type that share
that position, at the instance whose arguments come first in the order of
their symbols (ADR 0126), so that which body asked first changes nothing. A condition
that calls a function taking a pointer to its own type
(`#[copy(f(0 as *const Self))]`) meets ADR 0048's false cycle, kept by ADR
0134.

In every case the condition is a **failed value** (ADR 0048, amended): the
type, or the instance of a made type, reaches a failed value and counts as
erroneous, so its uses report nothing more and the code using it is not built
into MIR. One mistake in a condition gives one error, not a cascade of moves
judged from a guess. A failed condition has no value: `is_copy` of its type
fails without a report, as any use of a failed value does (ADR 0048), so a
constant or `assert` using it is not evaluated, and another type's condition
that asks it fails too, silently, its type then reaching a failed value as
well.

### `is_copy`

`is_copy(t)` is a built-in function: `t` is an expression of type `type`, and
the result is a `bool`, true when the type `t` denotes is copy:

- by ADR 0096's list as amended above, `type` included (ADR 0125);
- false for `!` and for peripheral types, which have no kind (ADR 0094), and
  for a slice type `[T]`, which no value has by itself (a pointer to one is
  copy, as ADR 0096 says);
- for a struct or enum, the value of its condition, evaluated if not yet known,
  and nothing else (above).

These are the built-in's own answers: the compiler's check of copy, which
never meets `!`, a peripheral type or `[T]` as the type of a value, answers
differently for them today, and is not reused for them.

Its argument is a value of type `type`, so a call is a compile-time expression,
as a comparison of types is (ADR 0125): in a body compiled for the target it
must be in a place required at compile time, else `ty::type-at-run-time`. It
may be written in a `#[copy(..)]` condition, a constant, a `comptime`
expression, a `comptime` argument and the body of a type function. An
argument that is `{error}` makes the call fail without a report (ADR 0034,
0125); a type that reaches a failed value but is not itself `{error}` is
answered by its condition, as above. As for `len` and `assert`, no item may be
named `is_copy` (ADR 0049).

### In the compiler

Whether a struct or enum is copy becomes a value `query` computes and keeps,
per declared type and per instance of a made type, as a layout is; the copy
flag that MIR types carry (ADR 0098) is read from it. HIR keeps the condition
as a compile-time body, as an array length (ADR 0125).

Asking whether a type is copy may evaluate: for a made type whose members are
not computed yet, the question computes them first (ADR 0129), condition
included. So the checks that ask it do so through `query` with the means to
evaluate, as they already do to normalize a computed type; the copy check that
takes a shared `Queries` today, and cannot evaluate, changes accordingly.
Which check asks first changes no verdict and no output: the condition's
value does not depend on who asked, its diagnostics are sorted by ADR 0126's
final pass, and a cycle is reported at the position given above.

### Diagnostic codes

No new code. `ty::copy-field-not-copy` is reported per instance for made types;
`ty::cycle`, `ty::mismatched-types` and `ty::type-at-run-time` gain the cases
above; `resolve::reserved-name` gains an item named `is_copy`, as for `len`.

### Conformance tests

- **ui (resolve):** `#[copy(e)]` on a bit-field struct, an enum without
  payloads and a function (`resolve::misplaced-attribute`); twice; with
  `#[linear]`, with a true and a false condition; an item named `is_copy`.
- **ui (typeck):** `#[copy(true)]` and `#[copy(false)]` on items, a value used
  after a copy and after a move accordingly; `#[copy(C)]` with `C` a constant;
  `#[copy(is_copy(T))]` on a made struct and a made enum, copy for `u32` and
  not for a non-copy struct, a value used twice in each (accepted and
  `ty::use-after-move`); `#[copy]` without argument on a made struct with a
  non-copy `T` (`ty::copy-field-not-copy` in that instance, with its chain);
  `#[copy(1)]` (`ty::mismatched-types`), `#[copy(1 / 0 == 0)]` and
  `#[copy(is_copy(Self))]` (`ty::cycle`), each reported once with the type's
  uses silent; two structs whose conditions ask each other (`ty::cycle` once,
  at the first in source order, the same with the items in either order); a
  bad condition on an item nothing uses, and on an instance made but never
  used, reported; `#[copy(is_copy(T))]` on `Cursor(T)` with `T` a struct
  holding a `*const Cursor(T)`, accepted; `is_copy` of each kind of type in a
  `comptime` assert, `!`, a peripheral type and `[u8]` included; `is_copy` of a
  struct with a failed length, answered by its condition; `is_copy` of a struct
  whose condition failed, in an `assert` and in another struct's condition,
  silent, the second struct's uses silent too; a cycle between two instances
  of one made type, `fn Flip(comptime B: bool) -> type` with
  `#[copy(is_copy(Flip(!B)))]`, reported once at `Flip(false)` whichever is
  asked first; `is_copy(T)` in a body compiled for the target
  outside `comptime` (`ty::type-at-run-time`); `is_copy(5)`
  (`ty::mismatched-types`).
- **ui (mir):** a made type copy in one instance and moved in another, as MIR
  shows them.
- **e2e:** ADR 0130's ring buffer is `#[copy(is_copy(T))]`, copied for a copy
  element type.

## Consequences

- `Option(u32)` can be copy and `Option(Transfer)` not, once M6.3 writes them as
  made enums of `core` with `#[copy(is_copy(T))]`.
- Whether a type is copy is computed, not read from a flag, so the passes that
  ask it go through `query`; it stays a property of the type, never of a value.
- A condition may call ordinary functions at compile time; they are
  compile-time only in ADR 0120's sense when nothing else calls them, as a
  constant's are.

## Alternatives considered

- **The argument only on made types, items keeping `#[copy]` bare** — two
  spellings of one attribute depending on where it is; a condition on an item
  is also how a constant chooses a configuration.
- **Copy derived when every field is copy, for made types** — ADR 0124 rejects
  it: an exception to the opt-in of ADR 0096.
- **A failed condition read as false** — the type would be judged non-copy and
  every copy of it reported as a move, errors caused by the failure, not the
  program.
- **`is_copy` as a keyword taking a written type, as `size_of`** — `size_of`
  takes a type in the grammar of types; `is_copy` must take a `comptime`
  parameter or any expression of type `type`, so it is a function. M6.4's
  queries on types will take the same form.
