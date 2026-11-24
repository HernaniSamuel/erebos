# 0129. Types made by functions

- Status: Accepted; amended by 0139 (how `Option` and `Result` are shown, and their members), 0141 (the limit on members computed inside each other is replaced, and the known exception removed), 0142 (the members of a type whose instance is held are computed when needed)
- Date: 2026-11-18
- Amends: 0126 (the spelling table of symbols gains a row for a made type),
  0128 (a made type counts for the depth of a type as `Option` does)

## Context

ADR 0124 sets M6's model: a function returning `type` may return a new struct
or enum, written as an expression in its body, and the same arguments give the
same type. ADR 0125 makes types values and type functions (functions whose
return type is `type`) run only in the evaluator; ADR 0126 makes a function
with `comptime` parameters generic, each distinct set of arguments an
instance. In M6.1 a type function returns only types that exist
(`fn Reg(wide: bool) -> type { if wide { u32 } else { u16 } }`). This ADR
lets it make new ones, for M6.2.

The roadmap leaves to M6.2: the identity of a type made by a function across
modules; how such a type is named in diagnostics and symbols (`Ring(u8, 64)`);
and whether the parameters of a type function that are not `comptime`, which
ADR 0125 allows, count for the identity of a type it makes.

What exists: struct and enum items (ADR 0021, 0035) with fields, variants,
attributes (`#[packed]`, `#[align(N)]`, `#[copy]`, `#[linear]`) and functions
in `impl` blocks (ADR 0113); `Option(T)` and `Result(T, E)`, the one place
where the compiler makes an item from arguments and gives equal arguments the
same item (ADR 0045). The functions written inside a made type are ADR 0130's,
and the argument of `#[copy]` is ADR 0131's.

## Decision

### The expression

A **made type** is written as an expression, with the grammar of a struct or
enum item without its name, attributes first:

```
fn Ring(comptime T: type, comptime N: usize) -> type {
    assert(N > 0);
    struct {
        slots: [T; N],
        head: usize,
        pub count: usize,
    }
}

fn Slot(comptime T: type) -> type {
    enum: u8 {
        Free = 0,
        Used(T) = 1,
    }
}
```

```
made_type   = { attr } ( made_struct | made_enum )
made_struct = "struct" "{" [ field { "," field } [ "," ] ] "}"
made_enum   = "enum" ":" int_type "{" [ variant { "," variant } [ "," ] ] "}"
```

`field` and `variant` are those of the items (ADR 0021, 0035, 0050): a field
may be `pub`, a variant has an explicit value and may have payloads. `struct`
followed by `{`, and `enum` followed by `:`, begin a made type wherever an
expression may begin; `struct Name` and `enum Name` inside a body stay the
parser errors they are. An attribute before an expression is a parser error
unless a made type follows it (`parser::unexpected-token`). The functions
written after the fields or variants are ADR 0130's; a bit-field struct and a
peripheral type have no expression form in M6.2.

### Where it is written

A made type is the **final expression of the body of a function whose return
type is written `type`**, outside any nested block, `if` or loop: the value the
function returns. Statements may come before it (`assert(N > 0);`). Anywhere
else, a second one in the same function included, it is
`resolve::made-type-position`, at the `struct` or `enum` keyword, with a help
saying to make it the final expression of a function returning `type`
(`return struct { .. };` included). So a function makes at most one type, and
the type it makes is its instance's.

A type function whose return type is a constant of type `type` that denotes
`type` is still a type function (ADR 0125), but cannot make a type: the
position rule reads the return type as written, so that it is checked when the
function is lowered, before any constant is evaluated.

### Parameters

Every parameter of a function that makes a type is `comptime`. One that is not
is `resolve::made-type-parameter`, at the parameter, with a help saying to
write `comptime`. So the arguments that tell two made types apart are exactly
the instance's (ADR 0126), and `Mk(1)` and `Mk(2)` are never one type in
silence. A type function that makes no type keeps ADR 0125's rule: its
parameters other than `type` need not be `comptime`.

### What its members see

The field types, the payload types, the values of the variants and the
arguments of the attributes of a made type see the items of the module, the
`comptime` parameters of the function (constants of the instance, ADR 0126)
and `Self`, which names the made type itself (ADR 0113's `Self`, inside the
expression). They do not see the function's local variables, nor its
parameters that are not `comptime` (there are none, above): naming a local is
`resolve::unknown-name`, with a help saying that a member sees the `comptime`
parameters and constants, so the local's expression is written in the member,
or computed by a function. They are type positions and places required at
compile time (ADR 0125, 0029).

`Self` written in the function's body outside the made type keeps its meaning
there (`resolve::unknown-self` in a function that is not a function of a
type).

### Identity

**A made type is the instance of the function that makes it.** Two calls with
the same `comptime` arguments, compared as ADR 0126 compares them, give the
same type, from any module and through any path (`Ring(u8, 64)`, a constant
`const ByteRing: type = Ring(u8, 64);`, a generic function given `T = u8`).
Two different instances give two different types, even with the same fields.

The type exists from the moment its instance evaluates the expression: it is
given its number then (with its depth and size, below), before its members are
computed, so a member may name it: `next: *const Self`, or `*const Ring(T, N)`
inside `Ring`, is a pointer to the type being made. A field holding the type
itself by value is `ty::infinite-size`, as for an item.

### When its members are computed

The members are the field and payload types, the variants' values and the
attributes' arguments (the condition of `#[copy]` included, ADR 0131). They
are computed **after the type is made, never inside the evaluation that makes
it**: making a type only gives it its number. Its members are computed, once,
at the first of:

- a check or an evaluation that needs them (a layout, a field, a variant,
  whether the type is copy or linear, whether it reaches a failed value);
- the loop over instances (ADR 0126) checking the instance that made the type.

So every made type has its members computed and checked, used or not, as
every instance made is checked, and making a type never computes another's
members.

A member's value may still need another made type's members:
`[u8; size_of(Ring(T, N + 1))]`, `#[copy(is_copy(Ring(T, N + 1)))]`, a
variant's value or an `#[align(N)]` using `size_of` of another instance. The
evaluation then forces that type's members (as ADR 0126 forces a held
instance an evaluation calls), inside the computation of the first. **Such
nesting is bounded: computing a made type's members while 64 computations of
members are already in progress, each forced from inside the one before, is
`ty::instantiation-depth`**, and the member that asked is then a failed value
(ADR 0048). The number is ADR 0126's depth limit, one constant.

Which instance of an endless chain reaches the 65th level depends on where the
chain was entered, so this report names none: its message is ``members of made
types computed more than 64 levels inside each other``, its one label is at
the member that asked, in the maker's body, and it carries no chain notes. It
is reported once per member position. ADR 0126's own `ty::instantiation-depth`
for the instances past depth 64 is reported beside it, from the call edges,
as for any instance; that one does not depend on the order either.

A chain through one maker (`Ring(T, N + 1)` inside `Ring`) is endless in M6.2,
since a branch does not stop the instances it names before `if comptime`
(ADR 0126), so its verdict does not depend on which type was asked first. **A
finite chain through many makers is the known exception**: 70 makers `F1` to
`F70`, each with a length `size_of(F2())`, ..., `size_of(F70())`, nest 70
deep when `F1` is asked first and fail, but pass when `F35` was computed before
and kept. Such a program is contrived; the exception is accepted for M6.2 and
written here, and M6.4, which makes finite chains through one maker possible,
revisits it (roadmap, pending decisions).

A call written in a member (a type function such as `Ring(T, N + 1)`, a
function computing a length) is a **call edge from the instance that made the
type**, at the call's span, as a call in that instance's body is (ADR 0126):
it gives the instances it makes their depth and their chain. A chain of types
each naming the next, `*const Ring(T, N + 1)` inside `Ring`, is therefore
bounded as a chain of calls is: the instances past depth 64 are
`ty::instantiation-depth`, with their chain, and the program makes no more than
ADR 0126's 10,000 instances (`ty::too-many-instances`), whatever the order in
which the compiler meets them; the same holds for a chain held by value,
`inner: Ring(T, N + 1)`. The walks of type checking that follow members from
one struct or enum to the next (the layout, by value; ADR 0048's check of a
failed value, through pointers too; the derivation of linear, ADR 0101) do
not recurse on the compiler's stack from one to the next: they keep their own
list of the types still to visit. So a chain of made types, which in M6.2 is
endless and rejected, is a diagnostic, never an overflow. (This also covers
the long chain of declared structs under `size_of` that
`docs/open-findings.md` lists; whether MIR building and code generation
recurse on a long chain of declared structs used by value is not measured,
and stays an open finding.)

A function that makes a type but that nothing evaluates makes no type: as a
generic function never called, only the resolve errors of its members are
reported, for a non-generic one too (`fn P() -> type { struct { x: &u8 } }`
reports nothing if `P` is never evaluated).

### Its members, per instance

The members are computed in each instance, with the `comptime` parameters bound
to its arguments. Each check an item's members get applies to them
(duplicate fields and variants, the variants' values, `ty::infinite-size`,
`ty::reference-position` (ADR 0132), the layout of ADR 0022, ...). What a check
finds in an instance is reported in the function's body, at the span written
there, with the instance's chain, as any diagnostic of an instance (ADR 0126).
A check that needs no argument (a field written twice) is a `resolve::` error,
reported once when the function is lowered.

A made type is laid out as the item with the same members would be, and
crosses calls by value with the rules of ADR 0025 and 0075. Code generation
sees a struct or an enum.

### Attributes

`#[packed]`, `#[align(N)]` and `#[linear]` may be written on a made struct, and
`#[copy]` on a made struct and on a made enum with payloads, under the rules of
the items (ADR 0022, 0087, 0096, 0101; ADR 0131 for the argument of `#[copy]`).
Their arguments are evaluated in each instance and may name the function's
`comptime` parameters, unlike a function's own attributes (ADR 0126), which
are outside the parameters' scope. A failed `#[align(N)]` is a failed value
of that instance's type (ADR 0048).

### Visibility

A made type has no name in a module. Its **module is the module of the
function** that makes it, and it is **reachable where that function is
visible**: a `pub` function makes types reachable wherever the function can be
named, a private one only in its module and descendants. Fields without `pub`
are visible in that module and its descendants, `pub` fields wherever the type
is reachable (ADR 0050); a variant is visible wherever the type is. The codes
are ADR 0050's and 0113's, whatever way the type was named: reading a field
that is not visible is `ty::private-field`, a literal naming one is
`resolve::private-field`, a `.V` of a made enum that is not reachable is
`ty::private-variant`, a method that is not visible `ty::private-method`.

Today reachability is computed for the types an item declares, not for
functions; the reachability of a function through `pub use` and `pub` modules
is computed the same way for the functions that make types.

### Names and symbols

A made type is shown, in diagnostics and dumps, as its function is shown (ADR
0049, 0113: by its path from the root module, so two functions of one name in
two modules are told apart) followed by its arguments in parentheses, as ADR
0126 shows an instance: `Ring(u8, 64)`, `ring::Ring(u8, 64)`,
`Slot(Ring(u8, 4))`. A function without parameters that makes a type shows it
with empty parentheses, `Point3()`, so that it reads as made.

In `--emit=typeck` the made types come right after the function that makes
them, sorted by how they are shown, with their members; the functions of a made
type are HIR functions, and their instances follow ADR 0126's order of dumps
and bodies. No output lists made types in the order the compiler made them.

As an argument in a symbol, ADR 0126's spelling table gains the row:

| Argument | Spelled |
|---|---|
| a made type | the function's full path from the root module, as a path is written in source, then its arguments spelled by this table in parentheses, separated by a comma with no space: `ring::Ring(u8,64)` |

The symbols of the functions of a made type are ADR 0130's.

### Depth and size

ADR 0128 counts a declared struct or enum as a leaf of depth 0. A made type
counts as `Option` does: **1 plus the greatest depth of its arguments that are
types**, and 1 when it has none, since its name, its arguments' table and its
display recurse into them. ADR 0133 bounds the size of its name. Both are
known from the instance's arguments, so they are given with the type's number
when it is made, never later: no path may number a made type as a leaf first.
A made type deeper than ADR 0128's limit is `ty::type-depth`, and one larger
than ADR 0133's is `ty::type-size`, reported at the `struct` or `enum` keyword
of the expression, as a diagnostic of the instance that makes it, with its
chain (ADR 0126); the instance's value is then `{error}`, silently.

### In the compiler

- HIR gains the made type expression, holding the members lowered once, with
  types that may name the `comptime` parameters and `Self`.
- `query` makes a made type when an instance's body evaluates the expression
  (`Rvalue::MakeType` gains the form), keyed by the instance, as
  `Queries::instance` keys `Option` and `Result`; the definition it makes holds
  the members computed in that instance. Every place that reads a struct's or
  an enum's definition reads it through `query`, so that a made one is found
  as a declared one is.
- The layer edges of ADR 0003, 0028, 0063 and 0123 do not change: type
  checking and MIR building ask for a type and get one; code generation sees
  MIR and layouts.

### Diagnostic codes

| Code | Meaning |
|------|---------|
| `resolve::made-type-position` | a `struct { }` or `enum: T { }` expression that is not the final expression of a function whose return type is written `type`, or a second one in a function |
| `resolve::made-type-parameter` | a parameter that is not `comptime` in a function that makes a type |

### Conformance tests

- **ui (parser):** a made struct and a made enum with attributes, fields,
  `pub` fields, payloads and trailing commas, in `--emit=ast`; an attribute
  before an expression that is not a made type; `struct Name { }` in a body
  still rejected.
- **ui (resolve):** `resolve::made-type-position` in a nested block, an `if`,
  a `let` initializer, a constant, a function returning `u32`, a function whose
  return type is an alias of `type`, and a second one; `resolve::made-type-
  parameter` for a plain parameter, and for `self` in a function of a made type
  that itself makes a type (ADR 0130); a field type naming a local
  (`resolve::unknown-name`); a field and a variant written twice.
- **ui (typeck):** `Ring(u8, 4) == Ring(u8, 4)` and `Ring(u8, 4) != Ring(u8,
  8)` at compile time; the same type reached through an alias, a generic
  function and another module; two functions with the same fields giving two
  types (a mismatch shown with both names); `size_of`, `align_of` and
  `offset_of` of instances; a field read through a pointer; `*const Self` and
  `*const Ring(T, N)` in a field; `Self` by value (`ty::infinite-size`); a
  field naming `Ring(T, N + 1)` by pointer, another by value, a length
  `size_of(Ring(T, N + 1))` and a condition `is_copy(Ring(T, N + 1))`
  (`ty::instantiation-depth` with its chain, no overflow; a finite chain needs
  `if comptime`, M6.4, since a branch does not stop instances before it, ADR
  0126); an error in a field type found by one instance and not another,
  with its note; an error in a field of an instance made but never used,
  reported; a non-generic maker never evaluated, with a field `&u8`, silent;
  a private field read from another module (`ty::private-field`); a `pub`
  field of a made type of a private function, read from a sibling module
  through a `pub` constant (`ty::private-field`, the type not reachable);
  `Point3()` in a mismatch;
  `#[packed]`, `#[align(N)]` with `N` a `comptime` parameter, and its failure
  in one instance; a made enum built with `.V` and matched, its coverage
  checked; `ty::type-depth` for a made type nested past the limit, at the
  keyword with its chain.
- **ui (order):** a program whose constant makes a type, moved before and after
  the function that uses the type at run time, with identical `--emit=typeck`
  output and diagnostics.
- **ui (mir):** the made types in `--emit=mir`, and a symbol whose argument is
  a made type.
- **e2e:** ADR 0130's.

## Consequences

- Generic data structures exist: a ring buffer, a pool or a typestate handle is
  one function, instantiated per element type and size, each instance a type
  of its own with its own layout and no run-time cost.
- A type function makes at most one type, as its returned value. Two types
  from one function, or a made type inside a branch, need two functions; lifting
  the rule later breaks no program.
- A function that makes a type takes only `comptime` parameters, so a type
  function such as `fn Reg(wide: bool)` must write `comptime wide: bool` once
  it makes a type.
- Struct definitions are read through `query`, as enum definitions already are
  for `Option` and `Result`.

## Alternatives considered

- **Several made types per function, identified by the expression's site and
  the instance** (Zig's model) — allows a type made in a branch or a type used
  only as a field of the returned one, but those need names of their own in
  diagnostics and symbols, and a made type in a loop needs a rule for what it
  may capture. One per function covers the programs M6 targets.
- **A made type anywhere an expression of type `type` fits** — the same
  questions of naming and capture as above, for little gain.
- **Made types in constants** (`const P: type = struct { .. };`) — a second way
  to declare a struct beside `struct P { }`, with a name that is the constant's.
- **Counting every argument of a type function for identity, `comptime` or
  not** — a type function without `comptime` parameters is one instance, checked
  once (ADR 0125, 0126); memoizing it by all its arguments would make it
  generic in a way its signature does not show.
- **Every made type reachable everywhere, as `Option`** — a private function
  could hand out a type whose `pub` methods then work in any module, which ADR
  0113 rules out for declared types.
- **Members computed inside the evaluation that makes the type**, nested — a
  simpler schedule, but a chain of types each naming the next then needs a
  nesting limit, and with made types kept once made, whether a finite chain
  longer than the limit is accepted would depend on which of its types was made
  first, against ADR 0126's rule that no verdict depends on the order of items.
- **Checking the members of a non-generic maker that nothing evaluates**, as
  ADR 0028 checks every non-generic function — the plan review asked for it;
  it means evaluating a type function nobody called (an `assert` in it could
  fail for nothing), and gives non-generic makers a rule generic ones do not
  have. Its body is still type checked; only the made type waits for a call.
- **Bit-field structs and peripheral types as expressions** — useful for
  parameterized registers, but nothing in M6.2 needs them; they can come later
  without breaking programs.
