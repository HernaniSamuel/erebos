# 0148. Queries on the fields and functions of a type

- Status: Accepted
- Date: 2026-11-30
- Amends: 0049 (seven built-in names no item may take)

## Context

ADR 0124 gives M6.5 requirements on type arguments, and the roadmap says what
they need: "comptime queries on types (which functions and fields a type has,
their types)". ADR 0145 gave queries on the kind of a type (`is_struct(T)`,
...) and left these to M6.5: "M6.5 needs queries on fields and functions, and
may add those with them."

A requirement such as "a bus has `read(&mut self, addr: u8) -> u8`" asks
whether a type has a function of that name, and what its parameters and result
are. The language has no function types (ADR 0124 keeps function pointers out
of M6), and no value names a field or a function: `comptime` parameters have no
byte strings (ADR 0124, 0126). It has types as values (ADR 0125), compared with
`==`, and `offset_of(T, field)`, which takes a field written as a name.

## Decision

Seven built-in functions. `t` is an expression of type `type`; `name` is a name
written as such; `i` is an expression of type `usize`.

| Query | Gives |
|---|---|
| `has_field(t, name)` | `bool`: `t` is a struct with a field `name` visible here |
| `field_type(t, name)` | `type`: the type of that field |
| `has_fn(t, name)` | `bool`: `t` has a function `name` visible here |
| `is_generic_fn(t, name)` | `bool`: that function has `comptime` parameters of its own |
| `fn_params(t, name)` | `usize`: the number of parameters of that function |
| `fn_param(t, name, i)` | `type`: the type of its parameter number `i`, from 0 |
| `fn_return(t, name)` | `type`: its return type |

```
comptime fn is_bus(comptime B: type) -> bool {
    has_fn(B, read)
        && !is_generic_fn(B, read)
        && fn_params(B, read) == 2
        && fn_param(B, read, 0) == &mut B
        && fn_param(B, read, 1) == u8
        && fn_return(B, read) == u8
}
```

### The name

- `name` is one identifier, as the field of `offset_of(T, field)` is. It is not
  resolved: a variable, constant or item with that name changes nothing. Any
  other argument in its place (a path of two segments, a literal, an
  expression) is **`resolve::member-name`**, at the argument.
- There is no other way to give the name: no byte string, no constant.

### Fields

- `has_field(t, f)` is true when `t` denotes a type for which `is_struct` is true
  (a struct, declared or made, one of `core` too) that has a field `f`
  **visible where the call is written** (ADR 0050). It is false for every other
  type, a bit-field struct and a peripheral type among them, and for a field
  that is private there.
- `field_type(t, f)` gives the type of that field: the type written in the
  declaration, and for a made struct the type its members computed in that
  instance (ADR 0129).

### Functions

- `has_fn(t, f)` is true when `t` denotes a type that may have functions (a
  struct, an enum, a bit-field struct, a peripheral type, declared or made) with
  a function `f` (ADR 0113, 0130) **visible where the call is written**. A
  variant of an enum is no function, nor is a field. A compile-time function
  (ADR 0147) is one. It is false for every other type. It asks for the name
  and the visibility only: the requirements of the function (ADR 0149) are not
  checked, so `has_fn` is true for a function whose requirement is false for
  `t`, which no call can use.
- `is_generic_fn(t, f)` is true when that function has `comptime` parameters of
  its own, those that a function of a made type takes from its type not
  counted. Where `has_fn` is false, it is an error, as the queries below.
- `fn_params(t, f)` counts the parameters written in the function's own list,
  the receiver included: `fn read(&mut self, addr: u8) -> u8` has 2. The
  parameters a function of a made type takes from its type (ADR 0130) are not
  counted: `t` is the instance, which has their values.
- `fn_param(t, f, i)` gives the type of parameter `i` of that list, with `Self`
  and the type's arguments substituted: parameter 0 of `read` above is
  `&mut B` when `t` is `B`.
- `fn_return(t, f)` gives the return type, `()` when none is written.
- A function that has `comptime` parameters of its own has no single signature,
  since its types may name them: `has_fn` is true for it, `is_generic_fn` tells
  it apart, and `fn_params`, `fn_param` and `fn_return` are an error. A
  requirement writes `has_fn(B, read) && !is_generic_fn(B, read) && ...`.
- **A query makes no instance** and checks no requirement. For a function of a
  declared type, the types are those of its one signature. For a function of a
  made type, whose parameters' types are computed in each instance (ADR 0136),
  they are computed with the type's arguments bound, in **the signature with all
  its arguments** (ADR 0149), which the first query or call that needs it makes,
  whether the function has requirements or not, and which is never compiled.
  The query is an edge from the body it is checked or evaluated in to that
  signature, at the query's span, as a call is (ADR 0136); a failure in a type
  is found in that signature and gets its chain. An instance made later by a
  call computes the same types; a failure in them is the same diagnostic, which
  ADR 0126 reports once.

### Where "here" is

Visibility is judged from the module the call is written in, as for a place
that names a field (ADR 0050): in a function of a made type, the module of its
maker. A requirement written in one module and a generic function in another
may see different fields; what the body of an instance uses is checked there, as
always.

### Errors

- `field_type`, `is_generic_fn`, `fn_params`, `fn_param` and `fn_return` of a
  field or function for which `has_field` or `has_fn` is false, `fn_param` with
  `i` not less than
  the count, and the three function queries of a function with `comptime`
  parameters of its own are **`eval::member-query`**, an error of the evaluation
  that asked, with its chain (ADR 0027): "`Point` has no field `regs` visible
  here", "`read` of `Uart` has 2 parameters; parameter 2 was asked for",
  "`get` of `Ring(u8, 4)` has `comptime` parameters, so its parameters have no
  types of their own". A requirement writes `has_fn(B, read) && ...`, and `&&`
  does not evaluate its right operand after a false one.
- The error is reported only by an evaluation that runs the query, as any error
  of the evaluator. A query whose answer is known when MIR is built (see "In the
  compiler") never reports it there: a guarded `fn_params(B, read)` of a `B`
  without `read` is no error, in any body.
- An argument `t` that is `{error}` makes the call fail without a report, as for
  the queries of ADR 0145. So does a field or parameter whose type failed.
- `has_field`, `has_fn` and `is_generic_fn` need the names of the fields and
  functions and of their parameters only, which are written in the declaration
  or the expression, so they never need
  the members of a made type computed and are never part of a cycle.
  `field_type`, `fn_param` and `fn_return` need the types: in the members of a
  made type, asking one of the type itself is a `ty::cycle`, as any member that
  needs the members it is part of (ADR 0129).

### Where a call may be written

As for the queries of ADR 0145: in a body compiled for the target, only in a
place required at compile time, or it is `ty::type-at-run-time`; anywhere in a
compile-time body (a constant, a type function, a compile-time function, a
`#[copy(..)]` condition). An argument `t` that is not of type `type` and an
argument `i` that is not of type `usize` are `ty::mismatched-types`; another
number of arguments is `ty::wrong-arg-count`. A query that gives a type may be
written where a type is expected, as any expression of type `type` may
(ADR 0125): `let r: field_type(T, regs)`.

### The names

Each name is built in, as those of ADR 0145: an item with it is
`resolve::reserved-name` (ADR 0049), a variable or a function of a type may
have it, and a call of it is always the built-in.

### In the compiler

The seven are one form in HIR and one operation in MIR, with the query and the
name as parts of it, beside the queries of ADR 0145. The evaluator asks `query`
for the answer, as it does for those. Where the type is known when MIR is built,
as that of a `comptime` parameter, the MIR holds the answer as a constant **if
there is one**. A query that would be `eval::member-query` stays an operation,
so that the error is reported only if an evaluation runs it, with that
evaluation's chain: the code that ADR 0145's queries fold to a failed body
(`src/mir/build.rs`, for an answer that is missing) must not do so for these. A
query whose argument is `{error}` fails without a report, as ADR 0145's do.
Dumps print the query and the name as written: `has_field(T, regs)`.

### Diagnostic codes

| Code | Meaning |
|------|---------|
| `resolve::member-name` | the name argument of a query on fields or functions that is not one identifier |
| `eval::member-query` | a query asking for the type of a field, or whether a function is generic or a part of its signature, that the type does not have; a parameter past the last; the signature of a function with `comptime` parameters of its own |

### Conformance tests

- **ui (resolve):** an item with each name; a variable with one; a name argument
  that is a path, a literal and a parenthesized name; a name that is also a
  variable and a constant (not resolved).
- **ui (typeck):** `has_field` and `field_type` on a declared struct, a made
  one, one of `core`, a `#[packed]` one, a bit-field struct, a peripheral type,
  an enum, an integer and `type`; a private field from its module and from
  another; a field of a failed type (silent); through an alias, a computed type
  and a `comptime` parameter; `field_type` in a type position.
- **ui (typeck):** `has_fn`, `is_generic_fn` and the three function queries on a
  struct with an `impl`, an enum (a variant of the name: false), a peripheral
  type, a made type (with `Self` and the maker's arguments substituted), and a
  type without functions; a receiver of each of the four forms, a function
  without receiver, without return type, a compile-time function, a private
  function from another module, a function with `comptime` parameters of its
  own, a function of a made type with a requirement that is false for `t`
  (`has_fn` true).
- **ui (eval):** each case of `eval::member-query`, with its chain, in a
  constant and in a compile-time function called from an instance.
- **ui (typeck):** `has_fn(B, read) && fn_params(B, read) == 2` and
  `has_fn(B, get) && !is_generic_fn(B, get) && fn_params(B, get) == 1` on types
  where the guard is false (false, no error), in a compile-time function whose
  `B` is a `comptime` parameter; a made type whose members ask `has_field` of
  itself (no cycle) and `field_type` of itself (`ty::cycle`); a query at run
  time (`ty::type-at-run-time`); arguments of the wrong types and number.
- **ui (mir):** the operation in a compile-time function, and the constant where
  the type is known; the guarded `fn_params` above in a body built with `B`
  known, with the body not failed; `fn_param` of a function of a made type that
  nothing calls, with no instance of it in the dump.
- **ui (typeck):** a parameter of a failed type in a function of a made type,
  asked by a query and called: one report.
- **unit:** the validator rule of the operation.
- **rejected:** catalog entries for both codes.
- **e2e:** the program of M6.5 uses each query.

## Consequences

- A requirement can state the fields and the signatures a type must have, in
  Erebos, with no function type and no trait.
- The signature of a function is asked part by part, so a requirement over a
  function is several comparisons; a requirement is written once and named.
- Seven more names are taken from programs; none in the repository uses them.
- A requirement that holds does not prove that a body type checks: an `unsafe
  fn`, a compile-time function, a function whose own requirement is false, or a
  function visible to the requirement and not to the generic function passes,
  and the body, or the call in it, reports in the instance.

## Alternatives considered

- **Names and field types only** (`has_field`, `field_type`, `has_fn`) — fewer
  names, but a requirement could not state a signature, and a `read` of the
  wrong signature would be reported in the body, which is what requirements are
  for.
- **A pattern of a signature** (`has_fn(B, fn read(&mut self, u8) -> u8)`) —
  reads best, but puts a grammar of signatures inside a call and needs a rule of
  matching (`Self`, receivers, conversions).
- **Function types** (`fn_type(B, read) == fn(&mut B, u8) -> u8`) — one query
  for a signature, but a kind of type that function pointers would have to
  agree with later, and ADR 0124 keeps those out of M6.
- **Names as byte strings** (`has_field(T, b"regs")`), as Zig — a name could be
  computed, but byte strings are no `comptime` argument (ADR 0124), and
  `offset_of` already takes a name.
- **Ignoring visibility** — simpler to state, but a requirement would accept a
  type whose private field the generic function cannot name.
- **`has_field` true for bit-field structs and peripheral types** — their fields
  and registers are no fields of a struct (ADR 0059, 0058), as `is_struct`
  already says; can be added with queries of their own.
- **Counting the `comptime` parameters** of a function in `fn_params` — the
  types of the others would depend on arguments the query does not have.
- **`has_fn` false for a function with `comptime` parameters of its own**, or
  **an error with no way to test for it first** — no new name, but `has_fn`
  would deny a function that exists, or a requirement over any type could fail
  in its evaluation where its author wanted `false`. Chosen: `is_generic_fn`.
- **`has_fn` checking the requirements of the function** (false for `sum` of a
  `Ring(Point, 4)`, ADR 0149) — closer to "a function that exists for some
  instances only", but `has_fn` would become an evaluation that may fail or be
  part of a cycle, where it now reads names only.
