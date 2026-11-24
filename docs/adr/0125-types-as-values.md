# 0125. Types as values

- Status: Accepted; amended by 0128 (a type made at compile time nests at most 64 levels), 0139 (what `Option(e)` and `Result(e, f)` denote), 0140 (type functions of type values in type positions)
- Date: 2026-11-17
- Amends: 0095 (MIR gains the type `type`; the rule Y1), 0096 (`type` is a
  copy type)

## Context

ADR 0124 sets M6's model: `type` is the type of types, its values exist only at
compile time, and types are written as expressions where a value is expected.
This ADR gives the forms and the rules, for M6.1. ADR 0126 uses them for
`comptime` parameters.

Today a type and an expression have separate grammars (ADR 0004 hand-written
parser). In a type position, `Name(args)` parses as `Option(T)` or `Result(T,
E)` with types as arguments (ADR 0045); in an expression, `Name(args)` is a
call with expressions as arguments. The only types written in an expression are
the operands of `size_of`, `align_of` and `offset_of`, through a form of their
own. Items share one namespace (ADR 0029), so a name denotes one item, a type
or a value. The names of the built-in types are no item's (ADR 0045, 0049).

Several forms of types read as expressions already: `[x; 4]` is a repeat,
`&x` a borrow, `()` the unit value. Which one a form is can then depend on
what its operand is, which only type checking knows when the operand is a
`comptime` parameter.

## Decision

### `type`

`type` is a keyword and a type: the type of types. A value of type `type` is a
type, compared as types are (ADR 0045: after array lengths are computed,
`[u8; 4]` and `[u8; 2 + 2]` are the same, and a type alias is the type it
denotes).

`type` is a **copy** type, added to the list of ADR 0096: a type is a value
with nothing to own, so reading a constant of type `type`, passing the same
`comptime T` twice (`max(T, a, b)` inside a function given `T`) and `let u:
type = t;` in a type function copy it. ADR 0094's rule that a constant or a
`comptime` value has a copy type therefore accepts `const Byte: type = u8;`.

### Types written as expressions

These expressions have type `type`, and their value is the type they denote:

| Expression | Type it denotes |
|---|---|
| a path naming a struct, bit-field struct, enum or peripheral type; a built-in type name (`u8`, `bool`, ...); `Self` where it names a type | that type |
| a path naming a constant of type `type` (below), or a `comptime` parameter of type `type` (ADR 0126) | its value |
| `type` | the type `type` |
| `*const e`, `*mut e`, `*const volatile e`, `*mut volatile e` | the raw pointer to `e` |
| `&e`, `&mut e`, `&volatile e`, `&mut volatile e`, with `e` of type `type` | the reference to `e` |
| `[e; n]`, with `e` of type `type` | the array of `n` `e`s; `n` is a `usize` required at compile time, as any length |
| `[e]`, an array literal of one element, with `e` of type `type` | the slice type `[e]`, valid behind a pointer or reference as always |
| `()`, where the expected type is `type` (a `type` parameter, a constant of type `type`, the right operand of `==` or `!=` whose left one is of type `type`, as `x + 1` gives `1` the type of `x`) | the unit type |
| `!` followed by a token that cannot begin an expression (`)`, `,`, `;`, `]`, `}`, `=>`, or a binary operator that cannot begin one, such as `==`, `+` or `|`; `-`, `*`, `&` and `&&` can, so `!-x`, `!*p` and `!&x` stay nots) | the never type |
| `Option(e)`, `Result(e, f)` | the built-in types of ADR 0045, until M6.3 |
| a call of a function returning `type` | the type it returns (below) |

`e` and `f` are expressions of type `type`. In `&e`, `[e; n]` and `[e]`, the
operand's type decides: of type `type`, the expression is a type; otherwise it
is the borrow, repeat or array literal it is today. An array literal of
several elements of type `type` is `ty::type-in-memory` (below). `&volatile e`
and `&mut volatile e` exist only as types: with an operand not of type `type`
they are `ty::not-a-type`, since a volatile reference is made by borrowing a
volatile place with `&` (ADR 0110). `!` followed by a token that can begin an
expression is the logical or bitwise not of it, as today, so `!{ .. }` and
`!( .. )` are nots: the never type before `{` is written `(!)`. `*const` and
`*mut` never begin a dereference, so they need no rule.

### Type positions

Where a type is written (a `let`, a parameter, a return type, a field, an
element, a pointee, a cast's target, a payload, a static, a constant, the
operand of `size_of`, `align_of` and `offset_of`), the grammar of types stays,
and gains:

- a path may name a constant of type `type`, or a `comptime` parameter of type
  `type`;
- `Name(args)` is a call whose arguments are expressions: of `Option` or
  `Result` (whose arguments are then types written as expressions,
  `Option(*const Node)`), or of a function returning `type`;
- a path naming anything else (a constant of another type, a function, a
  static) is `ty::not-a-type`, and so is a call of a function that does not
  return `type`. Type checking reports it, HIR resolving the name only, so that
  one code covers a path whose meaning HIR knows and a `comptime` parameter
  whose type only type checking knows.

The value of a type position is required at compile time (ADR 0029), as an
array length is: it is evaluated where it is written, may name constants and
`comptime` parameters, and no variable of the body (`ty::not-comptime`).

### Constants of type `type`

`const Byte: type = u8;` is a constant whose value is a type: a **type alias**.
`let b: Byte` is `let b: u8`, `*const Byte` is `*const u8`, and diagnostics
show the type it denotes (`u8`), as they show computed lengths. `pub` applies
as to any constant (ADR 0050). A constant's declared type may itself be a
constant of type `type` (`const X: Byte = 7;`): `Byte` is evaluated first, and
a constant whose type needs its own value, directly or through others, is
`ty::cycle`.

### Functions returning `type`

A function whose declared return type is `type` is a **type function**: it
runs only in the evaluator, and is never compiled for the target, nor a root or
a node of ADR 0120's and 0123's graphs (ADR 0126 says how this extends ADR
0120's compile-time bodies; "compile-time only" keeps ADR 0120's meaning, a
body only compile-time bodies reach). It may hold variables of type `type` (`let mut t:
type = u8;`), assign them, branch on them and return them; the values of other
types it computes are ordinary compile-time values (ADR 0027). A call to it
anywhere else than a place required at compile time (a type position, a
constant, `comptime`, an argument of a `comptime` parameter, the body of
another type function) is `ty::type-at-run-time`. In M6.1 it returns types that
exist (`fn Reg(wide: bool) -> type { if wide { u32 } else { u16 } }`); M6.2
lets it make new ones. Its parameters that are not of type `type` need not be
`comptime`: it runs only at compile time, so every argument of a call to it is
already a value required at compile time. A parameter of type `type` is
`comptime` in every function (ADR 0126).

A type function without `comptime` parameters is checked once, as every
non-generic function is (ADR 0028).

### `type` is no type of memory

No memory holds a type. `type` as the type of a field, an array or slice
element, a payload, a pointee (`*const type`, `&type`), a `static` or `extern
static`, the operand of `size_of`, `align_of` or `offset_of`, or the target of
`as` is `ty::type-in-memory`, reported once, and the type containing it is
erroneous as one containing `!` is (ADR 0034). A parameter of type `type`
that is not `comptime`, in any function, is `ty::type-at-run-time`; so are, in
a body compiled for the target, a `let` of type `type` and an expression of
type `type` anywhere but a type position or a place required at compile
time. A constant of type
`type` is fine: a constant is a value, not memory (ADR 0029).

### Operations on types

`==` and `!=` compare two types and give a `bool`: `T == u8`. The comparison
needs both values, so it is a compile-time expression: inside a body compiled
for the target it must be under `comptime` or in another place required at
compile time, or it is `ty::type-at-run-time`. No other operator applies to a
type (`ty::invalid-operand`), and `as` converts no type, neither to nor from
`type` (`ty::invalid-cast`).

### Diagnostics

A type value is shown as the type it denotes, with lengths computed (ADR
0045). An erroneous type value, for example one whose computation failed, is
reported once where it failed and then counts as erroneous (ADR 0048): its
uses report nothing more.

### In the compiler

- HIR gains the type `type`, and a type written with a part computed at
  compile time (a path to a constant of type `type`, a call) becomes a
  compile-time body of its own, as an array length does (`ArrayLen::Comptime`);
  type checking normalizes it to the type it denotes before use.
- In the evaluator a value of type `type` is an opaque number naming an entry
  of a table of types `query` keeps (ADR 0124). Like a pointer into an object
  (ADR 0027), it cannot be converted to an integer or read as one; it is
  copied with the memory holding it.
- MIR gains the type `type` for the locals of compile-time bodies, and a
  type function's body is marked `comptime`, as a constant's is.
  The MIR validator (ADR 0095) gains the rule **Y1**: a body not marked
  `comptime` has no local of type `type`, and so no operand or place of it.
  Code generation never meets the type.

### Diagnostic codes

| Code | Meaning |
|------|---------|
| `ty::type-in-memory` | `type` as the type of memory: a field, element, payload, pointee, static, layout query operand or cast target; several types in an array literal |
| `ty::type-at-run-time` | a parameter of type `type` that is not `comptime`; a value of type `type`, a call of a type function or a comparison of types in a body compiled for the target, outside a type position or a place required at compile time |
| `ty::not-a-type` | a type position naming something that is not a type: a constant of another type, a function, a static, or a call of a function that does not return `type` |

### Conformance tests

- **ui (parser):** every form of the table in an argument and in a `const`
  initializer; `!` with and without an operand; `type` as a keyword
  (`let type: u8` is a parser error); `Option(*const u8)` with its argument
  parsed as an expression.
- **ui (typeck):** `&x` and `[x; 4]` with `x` a variable and with `x` a type;
  `&volatile x` with `x` a variable; `T == ()` and `T == (!)`; each case of
  `ty::type-in-memory`, `ty::type-at-run-time` and `ty::not-a-type`; a
  constant of type `type` used in every type position, shown resolved in a
  mismatch; `Byte == u8` and `[u8; 4] == [u8; 2 + 2]` true at compile time;
  `T == u8` at compile time and outside it; `T < u8` (`ty::invalid-operand`)
  and a type value under `as` (`ty::invalid-cast`); a constant of type `type`
  read twice and passed twice (accepted: `type` is copy); a type value whose
  computation fails, reported once with its uses silent; a cycle through
  constants of type `type`.
- **ui (eval):** a type function choosing a type by a branch, and one that
  loops over a variable of type `type`; `assert(Reg(true) == u32)` in a
  `comptime` block, passing and failing.
- **e2e:** a program using type aliases and a type function in
  locals, fields and `size_of`, on both targets at both levels.

## Consequences

- Type aliases and computed types come for free from constants and functions.
- The parser accepts the forms of types in expressions, and type checking
  decides between a type and a value for `&e`, `[e; n]` and `[e]` by the
  operand's type: one more place where an expression's meaning depends on
  types, as `.V` depends on the expected type (ADR 0044).
- `type` becomes a keyword: no program of the tests uses it as a name, and
  `erebos svd` renames an SVD name that is a keyword (ADR 0071), so it renames
  `type` too.
- HIR types gain a part computed at compile time, as array lengths have; type
  checking normalizes it before use.

## Alternatives considered

- **A marker for compound types in expressions** (`type(*const u8)`) and **only
  names as type arguments**: see ADR 0124.
- **Deciding `&e` and `[e; n]` in HIR by what the name denotes** — works for
  items, but a `comptime` parameter of type `type` is a variable whose type
  only type checking knows.
- **A separate syntax for type aliases** (`type Byte = u8;`) — a second way to
  name a value computed at compile time; a constant already is one.
- **Types as values at run time** (a type id in memory, run-time reflection) —
  needs a layout and data for every type, and has no use without dynamic
  dispatch.
