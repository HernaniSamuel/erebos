# 0130. Functions of a made type, and paths through type values

- Status: Accepted; amended by 0137 (a path goes through a constant or parameter written `type`), 0140 (a call before `::`, and type positions)
- Date: 2026-11-18
- Amends: 0113 (a made type has functions, written inside its expression;
  `parser::impl-item` covers them), 0126 (the instance of a function of a made
  type holds its type's arguments; its symbol), 0049 (a path may go through a
  constant or `comptime` parameter of type `type`)

## Context

ADR 0124 decides that the functions of a type made by a function are written
inside its struct or enum expression, where `Self` is the instance's type and
the function's `comptime` parameters are visible; there is no `impl` with
parameters and no generic declaration form. ADR 0129 gives the expression.
This ADR gives its functions, when they are checked, how they are called and
named, and how code outside the type names them.

What exists: functions of a type in `impl` blocks (ADR 0113), called as
`x.f()` (ADR 0114) or `T::f()` where `T` is a path naming a declared type; a
path before `::` resolved in HIR lowering, through modules, to an enum or a
type with functions (ADR 0049, 0113); struct literals `Name { .. }` resolved
there too. A constant of type `type` or a `comptime` parameter of type `type`
before `::` is `resolve::not-an-enum` or `resolve::unknown-path` today, and in
a struct literal `resolve::unknown-type`. A generic function's instance is made
by a call that names it, and one never called gets name resolution only (ADR
0126).

## Decision

### Functions inside a made type

After the fields of a made struct, or the variants of a made enum, come its
functions, as in an `impl` block (ADR 0113):

```
fn Ring(comptime T: type, comptime N: usize) -> type {
    struct {
        slots: [T; N],
        head: usize,
        count: usize,

        pub fn new(fill: T) -> Self {
            Self { slots: [fill; N], head: 0, count: 0 }
        }

        pub fn push(&mut self, v: T) -> bool {
            if self.count == N { return false; }
            self.slots[(self.head + self.count) % N] = v;
            self.count += 1;
            true
        }
    }
}
```

```
made_struct = "struct" "{" [ field { "," field } [ "," ] ] { fn_decl } "}"
made_enum   = "enum" ":" int_type "{" [ variant { "," variant } [ "," ] ] { fn_decl } "}"
```

- What an `impl` block accepts (ADR 0113): functions with a body, `fn` or
  `pub fn`, `unsafe fn` included (ADR 0119), with the receivers of ADR 0113.
  Anything else (an `extern fn`, the entry or panic function, an interrupt
  handler, a constant, a struct, ...) is `parser::impl-item`; a field after a
  function is `parser::unexpected-token`.
- Attributes as on a function of an `impl` (ADR 0113), less two: `#[naked]`
  and `#[export]` are `resolve::misplaced-attribute`, since these functions
  have instances, and a function called by its symbol has none (ADR 0126). The
  argument of `#[align(N)]` sees constants only, not the `comptime` parameters
  of the function that makes the type: a function's attributes are evaluated
  once per function, not per instance (ADR 0126), unlike the made type's own
  attributes (ADR 0129).
- A parameter of the function, `comptime` or not, may not have the name of a
  `comptime` parameter of the function that makes the type:
  `resolve::duplicate-param`, at the inner one, since both are parameters of
  its instances (below).
- They are the **functions of the made type**, in its namespace with its
  variants, under ADR 0113's rules: two of one name, or a function and a
  variant of one name, are `resolve::duplicate-item`; a function may have the
  name of a field or of a built-in.
- A function sees the module's items, `Self` (the made type), the `comptime`
  parameters of the function that makes the type (constants of the instance),
  and its own parameters. It does not see that function's locals
  (`resolve::unknown-name`).
- Visibility is ADR 0113's, the type's module being the module of the function
  that makes it (ADR 0129).

### Instances, made on demand

A function of a made type is **generic over the `comptime` parameters of the
function that makes its type**, followed by its own. Its instance is the
function and the values of all of them, in that order: `push` of `Ring(u8, 64)`
and `push` of `Ring(u16, 64)` are two instances, and `get(3)` of `Ring(u8, 64)`
a third with its own argument.

An instance is made by a call that names it, as for any generic function (ADR
0126), and only then: **a function of a made type that no call names is never
checked**, it gets name resolution only, even when its type is made, and even
when the function that makes the type has no `comptime` parameter. Every
instance made is checked and compiled for the target as ADR 0126 says, with the
call edges, depth, chains and diagnostics it gives; a function of a made type
whose return type is `type` is a type function (ADR 0125).

### Calls

- `x.f(..)`, on a value of a made type or a reference to one (ADR 0114), and
  `Self::f(..)` inside the made type, name the function of that type; so does a
  path through a type value (below). The type's arguments are part of the type
  and are never written at the call; the function's own `comptime` arguments
  are written in their places, as for any function (`ring.get(3)`, ADR 0126).
- `Self { .. }` inside the made type is a literal of it, and `Self::V` a
  variant of it. Their fields and variants are known when the function is
  lowered (the members are lowered once, ADR 0129), so the errors of names
  (a missing, unknown, duplicate or private field, an unknown variant) are
  found there, with the `resolve::` codes a literal or variant of a declared
  type has; the number of a variant's values is checked in type checking, as
  for a declared enum (`ty::wrong-payload-count`).

### Paths through type values

A path **whose segment before the last names a constant of type `type`, or is
a `comptime` parameter of type `type`**, names something of the type that value
denotes, with its last segment:

```
const ByteRing: type = Ring(u8, 8);

fn reset(comptime T: type) -> T { T::new(0) }

let r: ByteRing = ByteRing::new(0);
let p: Point = T::origin();         // in an instance with T = Point
```

- `A::f(..)` calls the function `f` of the type; `A::V` and `A::V(..)` are the
  variant `V` of an enum, in an expression.
- `A { .. }` is a struct literal of the type, with ADR 0021's and 0050's rules
  on the fields.
- `A` is one name, or a path through modules to a constant (`types::Byte::new()`).
  A `comptime` parameter is always one name.
- The type may be declared or made: `const P: type = Point; P::new()` is
  `Point::new()`.

Since the type is known only once the value is computed, such a path is
resolved in type checking, in each instance; HIR lowering resolves its first
segments to the constant or the parameter and keeps the last as a name. **An
error keeps the code it has for a declared type named directly**, whatever way
the type was named, so a user meets one code per mistake; type checking
reports it, with the instance's chain:

- a literal: a missing field, a field written twice, an unknown field and a
  field that is not visible are the codes of a literal of a declared struct
  (`resolve::missing-fields`, `resolve::unknown-field`,
  `resolve::duplicate-field`, `resolve::private-field`);
- a variant: a variant built with the wrong number of values is
  `ty::wrong-payload-count`; one of an enum that is not reachable is
  `ty::private-variant` (ADR 0050);
- a function that is not visible is `ty::private-method`, under ADR 0113's
  rule.

Two cases have no counterpart for a declared type, and get type checking's
codes:

- a type that has no function or variant of that name, or a type that has none
  at all (`u8`, a pointer), is `ty::unknown-method` for a call and
  `ty::unknown-variant` for a variant, naming the type;
- a literal of a type that is not a struct is `ty::not-a-struct`, naming the
  type.

In a pattern, a path through a type value is not resolved in M6.2: it stays
`resolve::not-an-enum` (a constant) or `resolve::unknown-path` (a parameter);
`.V` patterns work on made enums as on any enum. Calls written on a type
expression (`Ring(u8, 8)::new()`) are M6.3's, with `Option(u32)::...`.

### Names and symbols

- In diagnostics and dumps a function of a made type is shown as its type
  followed by `::` and its name, `ring::Ring(u8, 64)::push`, and an instance
  with its own arguments adds them, `Ring(u8, 64)::get(3)`; the note of a
  chain names it so (ADR 0126).
- Its symbol is the symbol of the function that makes the type (ADR 0051),
  the type's arguments spelled in parentheses by ADR 0126's table (and ADR
  0129's row), a dot, its name, and its own arguments in parentheses if it has
  any: `ring.Ring(u8,64).push`, `Ring(u8,64).get(3)`,
  `Slot(ring::Ring(u8,4)).take`, and `Point3().new` for a maker without
  parameters (ADR 0129). ADR 0113's argument holds: a module and a
  function of one name cannot share a namespace, so no two symbols collide.

### Diagnostic codes

| Code | Meaning |
|------|---------|
| `ty::not-a-struct` | a struct literal `A { .. }` through a constant or `comptime` parameter whose type is not a struct |

`ty::unknown-method`, `ty::unknown-variant`, `ty::private-method`,
`ty::private-variant`, `ty::wrong-payload-count` and the `resolve::` codes of
struct literals gain the paths through type values (the latter reported by
type checking there, which the rows of `docs/reference.md` say, so that a
`resolve::` code is not read as found by HIR only); `parser::impl-item`, `resolve::duplicate-param` and
`resolve::misplaced-attribute` gain the functions of a made type.

### Conformance tests

- **ui (parser):** functions with each receiver inside a made struct and a made
  enum; a field after a function; a constant and a struct inside
  (`parser::impl-item`).
- **ui (resolve):** a function naming a local of the function that makes the
  type; two functions of one name; a function and a variant of one name;
  `#[naked]` and `#[export]` on one; a parameter named as a `comptime`
  parameter of the maker (`resolve::duplicate-param`); an `unsafe fn` and an
  `#[align(4)]` function, accepted; an uninstantiated function with a type
  error (not reported) and a resolve error (reported); `Self { .. }` with a
  missing and an unknown field (the literal codes, at lowering).
- **ui (typeck):** `x.f()`, `Self::f()`, `Self { .. }` and `Self::V`; a
  function of a made type never called whose body has a type error, accepted;
  the same error reported once called, with its chain naming
  `Ring(u8, 4)::push`; a method with its own `comptime` parameter; `T::new()` in
  a generic function with `T` a made type and with `T` a declared struct;
  `ByteRing::new()`, `ByteRing { .. }` and `M::V` through constants, one of them
  through a module path; `T::f()` with `T = u8` and with a type without `f`
  (`ty::unknown-method`); `M::W` with no variant `W` (`ty::unknown-variant`);
  `M::V(1, 2)` for a variant of one value (`ty::wrong-payload-count`);
  a private function through a type value from another module
  (`ty::private-method`); `A { .. }` through a constant with a missing, an
  unknown, a duplicate and a private field (the literal codes, from type
  checking); `A { .. }` with `A` an enum (`ty::not-a-struct`); a path through
  a type value in a pattern, still rejected; a function of a made type whose
  maker has no parameters, never called, with a type error, accepted.
- **ui (analysis):** a function of a made type calling itself
  (`analysis::recursion`).
- **ui (mir):** the instances of functions of made types in `--emit=mir`, with
  their symbols.
- **e2e:** a ring buffer `Ring(T, N)` used with `u8`, `u32` and a struct, built
  with `T::new` and `ByteRing::new`, pushed and popped, its counts and values
  printed; pins in typestate, `Pin(comptime state: PinState)`, whose
  transitions consume a pin and return another type, and whose `set_high`
  holds `comptime { assert(state == PinState::Output); }` so that only an
  output pin can call it (the rejected call is a ui test); each result
  compared with the same computation at compile time where it can run there; on
  both targets at both levels. The stack oracles of `tests/stack.rs` and the
  mechanical removal of `unsafe` of `tests/rejected.rs` run over it.

## Consequences

- A generic type carries its operations, as Zig's do, with one mechanism:
  the made type's functions are generic functions whose arguments come from
  the type.
- Like any generic code, a function of a made type is checked only in the
  instances called; a library of made types is validated by calling them, and
  the typestate pattern works by an `assert` that only the wrong instances
  reach.
- Code outside a made type names it through a constant (`ByteRing::new()`) or
  a parameter (`T::new()`) until M6.3 brings calls on a type expression.
- Generic code may call functions of a type it is given (`T::new()`) without
  any declaration of what `T` offers; an instance whose `T` lacks it is
  rejected in that instance (requirements are M6.5).

## Alternatives considered

- **Check every function of a made type when the type is made**, as a
  non-generic function is (ADR 0028) — finds errors without a call, but
  compiles every function of `Option(T)` (M6.3) for each `T` a program names,
  and rejects a type whose unused function does not fit one argument; C++ and
  Zig instantiate members on use.
- **Calls on a type expression now** (`Ring(u8, 8)::new()`,
  `Ring(u8, 8) { .. }`) — no constant needed, but a struct literal after a call
  clashes with `if f(x) { .. }`, and M6.3 settles the form for `Option` too.
- **Resolving paths through type values in HIR**, by evaluating the constant
  there — works for constants, not for a `comptime` parameter, whose value only
  an instance has; one rule in type checking covers both.
- **Patterns through type values** — needs patterns resolved in type checking;
  `.V` covers the made enums of M6.2.
