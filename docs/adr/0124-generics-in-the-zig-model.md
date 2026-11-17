# 0124. Generics in the Zig model: the plan for M6

- Status: Accepted
- Date: 2026-11-17
- Amends: 0027 (return types are written `-> T`; the functions of a type made
  by a function are written inside it; a branch is left unchecked only under
  `if comptime`), 0045 (`!` becomes a valid type argument, from M6.3), 0096
  (`#[copy]` takes an optional `bool` argument, from M6.2)

Each step's own ADR implements the part of these amendments it delivers and
says so; until that step is built, the amended ADR holds as written.

## Context

M6 delivers "types as values and `comptime` parameters: generics in the Zig
model, monomorphized" (roadmap). ADR 0027 chose the model: `type` is a type
whose values are types, functions take `comptime` parameters and may return
types, each distinct set of `comptime` arguments gives one instance compiled
like ordinary code, arguments are never inferred (ADR 0008), and a function is
checked only in its instances (ADR 0028). It left the details to M6.

M6 is split into steps (roadmap, "M6 steps"). Like ADR 0078 for M4 and ADR
0094 for M5, this ADR sets the model the steps share before the first starts,
so that no step decides something a later one must break. Each step's own ADRs
settle what this one leaves to them.

Where the compiler stands (the facts the steps build on):

- A type is never an expression. The parser has a grammar for types apart
  from the one for expressions, and only `size_of`, `align_of` and `offset_of`
  take a type where an expression is written. HIR resolves every type to a
  closed `hir::Ty`; a type written with a computed part has one only in array
  lengths, as a compile-time body of its own (`ArrayLen::Comptime`).
- The evaluator (ADR 0027) holds bytes in the target's layout and has no
  value that is a type.
- Type checking, MIR building and evaluation run once per HIR function
  (ADR 0028); their results are kept per function, and MIR names a callee by
  the function's id.
- `Option(T)` and `Result(T, E)` are built in (ADR 0045): the one place where
  the compiler makes an item from arguments and gives equal arguments the same
  item, for enums only.

The roadmap lists what M6 must settle: `compile_error` (ADR 0031), `!` as a
type argument (ADR 0045), pointers to types that reach a failed value
(ADR 0048), whether a type made by a function is copy (ADR 0094), requirements
on type arguments (ADR 0027), the `-> T` return syntax, and `unsafe` in generic
bodies (ADR 0119).

## Decision

### Types are values

`type` is the type of types. Its values exist only at compile time: no
variable of a body that runs on the target, no field, element, payload,
pointee or static holds one. **Types are written as expressions** where a
value is expected (`max(*const u8, p, q)`), and a type position accepts
expressions of type `type` (`let r: Ring(u8, 2 * N)`), so a constant of type
`type` is a type alias and a function returning `type` computes a type. ADR
0125 gives the forms and rules (M6.1).

### Generics are functions with `comptime` parameters

A parameter written `comptime name: T` takes a value known at compile time.
A function with one is **generic**; its arguments are written at every call,
never inferred, and each distinct set of them is an **instance**, checked and
compiled as an ordinary function (monomorphization). A function that is never
instantiated gets name resolution only (ADR 0028). Instances nest to a fixed
depth (`ty::instantiation-depth`, ADR 0028). Every rule of the language holds
of each instance as of a function written out by hand: the moves, the borrow
check, linear values, `unsafe`, no recursion and the stack bound see instances,
each its own function. ADR 0126 gives the details (M6.1).

The types a `comptime` parameter may have are `type`, the integers, `bool` and
enums without payloads, whose values the compiler compares directly. Wider
kinds (structs and arrays of these, byte strings) can be added later without
changing a program.

Return types are written `-> T`, as for every function (ADR 0015); ADR 0027's
`fn max(comptime T: type, a: T, b: T) T` is written
`fn max(comptime T: type, a: T, b: T) -> T`.

### Types are made by functions

A function returning `type` may return a new struct or enum, written as an
expression (`struct { ... }`, `enum: u8 { ... }`) in its body (M6.2):

```
fn Ring(comptime T: type, comptime N: usize) -> type {
    struct {
        slots: [T; N],
        head: usize,
        count: usize,

        pub fn push(&mut self, v: T) -> bool { ... }
    }
}
```

- The same arguments give the same type (ADR 0027): `Ring(u8, 64)` is one
  type wherever it is written, compared by the function and the values of its
  arguments.
- The **functions of such a type are written inside the struct or enum
  expression**, where `Self` is the instance's type and the function's
  `comptime` parameters are visible, as Zig does. There is no `impl` with
  parameters and no generic declaration form (`struct Ring(T) { }`): one
  mechanism, and no matching of `Ring(u8, 64)` against a pattern `Ring(T, N)`,
  which would be inference.
- **Copy** stays opt-in (ADR 0096): `#[copy]` takes an optional `bool`
  computed at compile time, `#[copy(is_copy(T))]`, so that `Option(u32)` is
  copy and `Option(Transfer)` is not. Without an argument it means
  `#[copy(true)]`. This amends ADR 0096, which says `#[copy]` takes no
  argument. Linear stays derived from the fields (ADR 0101). `type` itself is a
  copy type (ADR 0125, M6.1).
- Whether a pointer to a type that reaches a failed value stays usable where
  its pointee is not reached (ADR 0048) is decided there, since functions over
  self-referential types make it common.

### `Option` and `Result` move to `core`

They become functions of `core` returning enums (M6.3), with the layout,
variants and syntax of ADR 0045, so no program changes. Their names stay
reserved and seen from every module. `?` (ADR 0046) recognizes their instances
as the compiler's own items of `core`; there is no trait for it. `!` becomes a
valid type argument, amending ADR 0045, which rules it out: a variant whose
payload is `!` has no value, so a `match` need not cover it and `?` never
takes it; `!` stays no type of memory everywhere else. ADR 0034 leaves to each
later feature how `!` fits it, so this settles that question for type
arguments without amending it.

### Branches checked only when taken

An `if` whose condition is a `comptime` expression, `if comptime cond { a }
else { b }`, checks and compiles only the branch the condition selects in each
instance (M6.4). The pruning is visible where it happens; an `if` whose
condition merely happens to be known at compile time checks both branches, as
today. `compile_error(msg)` (ADR 0031) is an error where it is checked, so it
rejects the instances that reach it. M6.4 adds the queries on types such a
condition needs (`is_integer(T)`, `is_copy(T)`, ...).

### Requirements on type arguments

A requirement is a `comptime` function returning `bool`, named in the
signature (`where is_bus(B)`) and checked at each instantiation, so that a
failure is reported at the call with the requirement's name, as C++20
concepts do (M6.5). There is no trait system: a body is still checked only in
its instances, dynamic dispatch is a struct of function pointers (a deferred
idea, not part of M6), and properties such as what may be shared with handlers
(ADR 0078, 0115) are not requirements.

### `unsafe` in generic bodies

Whether an operation is unsafe is decided in each instance. An `unsafe` block
is `ty::unused-unsafe` only when no instance uses it, and whether a function is
an `unsafe fn` never depends on a `comptime` parameter (ADR 0127, M6.1).

### In the compiler

- An evaluated type is a value like any other: type checking and MIR building
  ask the evaluator for it and get back a type, never MIR. In the evaluator a
  type is an opaque number that names an entry of a table `query` keeps; the
  layer edges of ADR 0003, 0028, 0063 and 0123 do not change.
- Type checking, MIR bodies and the values computed at compile time are kept
  per instance: a function and the values of its `comptime` arguments, a
  function without them being its one instance. MIR names a callee by its
  instance; code generation sees only MIR bodies, as now.

### What stays out of M6

Function pointers and dynamic dispatch, traits, the inference of `comptime`
arguments, closures, generic statics and constants (a constant has no
parameters; a function returning the value is the way), and `comptime`
parameters of a function that the target or C calls by its symbol (ADR 0126).

## Consequences

- One mechanism for constants, checks, tables, type aliases, generic
  functions and generic types; the language to learn stays Erebos itself.
- Errors in generic code appear in instances, with the chain of
  instantiations, and a function no one instantiates is not checked (ADR
  0027, 0028); a generic library is validated by instantiating it.
- The front end changes at its core: the grammar of expressions gains the
  forms of types, HIR types gain parts computed at compile time, the
  evaluator gains type values, and the caches of `query` gain instances. M6.1
  pays for most of it; the later steps add forms on top.
- `Option` and `Result` lose their special place in the compiler in M6.3, which
  removes most of what ADR 0045 built in.
- Every step adds its programs on QEMU on both targets, and the generic code
  of each is checked by instantiating it there.

## Alternatives considered

- **Rust-style generics with traits** — checked at the definition, but a
  second mechanism beside `comptime` and a trait system; ADR 0027 rejected it.
- **A separate grammar for type arguments, with a marker for compound types**
  (`max(type(*const u8), p, q)`) — simpler for the parser, but types would
  stay a second kind of thing in a language where they are values, and every
  compound type argument would carry the marker.
- **Only names as type arguments**, compound types through a constant first
  — the smallest parser change, but `max(*const u8, p, q)` needs a constant
  declared for it.
- **`impl` blocks with parameters** (`impl(comptime T: type) Ring(T) { }`) —
  closer to Rust, but a call on `Ring(u8, 64)` must match it against
  `Ring(T)` to find `T`, which is inference (ADR 0008), and it is a second way
  to attach functions to a type.
- **Copy derived for types made by functions** (copy when every field is) —
  shorter, but an exception to the opt-in of ADR 0096. **`#[copy]` checked per
  instance** — would make `Option(Transfer)` an error.
- **Pruning every branch whose condition is known at compile time**, as Zig —
  less to write, but a reader cannot tell where a branch stops being checked.
  **No pruning** — leaves `compile_error` and type-dependent branches out of
  the language.
- **`comptime` parameters of any copy type** — byte strings and pointers need
  a rule for when two of them are the same argument; nothing in M6 needs them.
