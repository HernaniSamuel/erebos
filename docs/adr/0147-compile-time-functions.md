# 0147. Compile-time functions: `comptime fn`

- Status: Accepted
- Date: 2026-11-30
- Amends: 0120 (compile-time functions and their instances are compile-time
  bodies), 0126 (instances of a compile-time function are not compiled for the
  target)

## Context

M6.5 brings requirements (ADR 0124): "a `comptime` function returning `bool`,
named in the signature (`where is_bus(B)`)". A requirement such as `is_bus`
asks questions about a type, with the queries of ADR 0145 and those of ADR
0148, and is only ever called at compile time.

The language has no such function today. A function is compiled for the target
unless it is a type function (its declared return type is `type`, ADR 0125), and
every instance made is compiled for the target, used at run time or not
(ADR 0126). So a requirement written today as

```
fn is_bus(comptime B: type) -> bool { has_fn(B, read) }
```

is rejected: a query takes a value of type `type`, and in a body compiled for
the target it must be in a place required at compile time
(`ty::type-at-run-time`, ADR 0131, 0145). It has to be written

```
fn is_bus(comptime B: type) -> bool { comptime { has_fn(B, read) } }
```

and each of its instances, `is_bus(Uart)`, `is_bus(Spi)`, is then compiled into
the program, where nothing calls it. ADR 0126 foresaw this, under its
alternatives: "M6.5's requirements are the likely trigger: a requirement is an
ordinary function returning `bool`, called only at compile time, and each of
its instances would be compiled for nothing."

## Decision

### The form

`comptime fn` declares a **compile-time function**:

```
comptime fn is_bus(comptime B: type) -> bool {
    has_fn(B, read) && has_fn(B, write)
}

comptime fn log2(n: u32) -> u32 {
    if n <= 1 { 0 } else { 1 + log2(n / 2) }
}
```

- `comptime` is written right before `fn`, after `pub` if there is one:
  `pub comptime fn`. It may be written wherever a function with a body may: in
  a module, in an `impl` block, and in a struct or enum expression of a made
  type (ADR 0130). After `comptime` the parser expects `fn` or, as today, a
  block: `comptime unsafe fn`, `unsafe comptime fn`, `comptime extern fn`,
  `comptime entry fn` and the others are `parser::unexpected-token`.
- The attributes that are about code in the program, `#[export]`, `#[naked]`,
  `#[align(N)]` and `#[stack(N)]`, are `resolve::misplaced-attribute` on it.
- Everything else of a function holds: parameters (`comptime` ones too, so it
  may be generic), receivers, a return type of any type, `Self`.
- A type function stays what it is: a function whose declared return type is
  `type` is compile-time without the keyword. `comptime fn F() -> type` is the
  same function; nothing reports the keyword as redundant.

### What it is

A compile-time function, and each of its instances, is a **compile-time body**,
as a type function is (ADR 0125, 0126):

- It is never compiled for the target: no symbol, no code, no entry in the
  object file. It is marked `comptime` in MIR, and is never a root of the graphs
  of ADR 0120 and 0123. ADR 0120's point 2 applies to it as to a constant's
  body: it may recurse (`log2` above), bounded by the evaluator's call depth and
  step budget (ADR 0027).
- Its body is outside the bodies compiled for the target, so a query on types
  (ADR 0131, 0145, 0148) may be called anywhere in it, as in a type function's
  body, without `comptime` around it.
- It is checked as any function is: a non-generic one whether or not anything
  calls it (ADR 0028), a generic one in its instances only (ADR 0126).
- It runs in the evaluator, with the evaluator's rules (ADR 0027): a volatile
  access, an `asm`, a call of an `extern fn` are errors when it reaches them.

### Where it may be called

This section is about a function declared `comptime fn` whose return type is
not `type`. A function returning `type`, with the keyword or without, is a type
function, and its calls keep ADR 0125's rules: in type positions, in paths
through a call (ADR 0140), and `ty::type-at-run-time` for a type value at run
time.

A call of a compile-time function is a compile-time expression. It may be
written

- in a compile-time body: another compile-time function, a type function, a
  constant's or a static's initializer, a `#[copy(..)]` condition;
- in any place required at compile time (ADR 0029, and those added since: the
  argument of a `comptime` parameter, ADR 0126; the condition of an `if
  comptime`, ADR 0143; a requirement, ADR 0149): a `comptime` expression, an
  array length, a repeat count, an attribute argument, an enum discriminant,
  and the others that ADR 0029 lists. The rule is the one that already says where a
  query on types may be called (ADR 0131, 0145), so the two cannot differ.

Anywhere else it is **`ty::comptime-fn-at-run-time`**, at the call, written
`f(..)`, `T::f(..)` or `x.f(..)`, with a help to write `comptime` before the
call. A call is not evaluated at compile time because its function is a
compile-time one: where it is evaluated is visible where the call is written, as
ADR 0124 wants of pruning. A `sym` operand naming a compile-time function is
`ty::asm-sym`, as for a generic function: it has no symbol.

### Diagnostic codes

| Code | Meaning |
|------|---------|
| `ty::comptime-fn-at-run-time` | a call of a compile-time function in a body compiled for the target, outside a place required at compile time |

### Conformance tests

- **ui (parser):** `comptime fn` and `pub comptime fn` in a module, in an
  `impl` and in a made struct and enum; `comptime unsafe fn`, `unsafe comptime
  fn`, `comptime extern fn` rejected.
- **ui (resolve):** each of the four attributes on a compile-time function.
- **ui (typeck):** a call in each kind of place required at compile time (a
  `comptime` expression, a `comptime` argument, an `if comptime` condition, a
  length, a repeat count, `#[align(..)]`, an enum discriminant) and in each
  compile-time body, accepted; a type function called in a type position and in
  a path through a call in a run-time body, accepted as before; a call at run time written as a call, as a path
  through a type and as a method call (`ty::comptime-fn-at-run-time`); a query
  on types in its body without `comptime`; a generic compile-time function with
  two instances; `comptime fn F() -> type` used as a type function; a `sym` of
  one (`ty::asm-sym`); an error in a non-generic compile-time function that
  nothing calls (reported).
- **ui (analysis):** a compile-time function that calls itself, called from a
  constant and from a `comptime` expression of a run-time body, accepted.
- **ui (mir):** the body marked `comptime`; `--emit=llvm` of a program that
  calls one at compile time has no symbol of it.
- **rejected:** a catalog entry for `ty::comptime-fn-at-run-time`.
- **e2e:** the program of M6.5 uses compile-time functions as requirements and
  for a value computed by recursion.

## Consequences

- Requirements, and any helper that only computes at compile time, are written
  as plain code, with no `comptime { }` around a body and no instance compiled
  for nothing.
- What ADR 0126's alternative "Instances compiled only when the target reaches
  them" expected M6.5 to trigger is settled without a rule of reachability: the
  function says it runs at compile time.
- `comptime` before an item now starts a block or a function; the parser
  decides by the next token.
- A function that some code calls at run time and other code at compile time
  stays an ordinary function.

## Alternatives considered

- **Ordinary functions with `comptime { }` in their bodies** — nothing new, but
  every instance of a requirement is compiled into the program, and the body of
  each requirement is wrapped.
- **Not compiling the instances that only compile-time evaluation makes** — no
  keyword, but a rule of reachability that non-generic functions do not have
  (ADR 0126 rejected it for M6.1), and the body still needs `comptime { }`
  around each query.
- **Evaluating a call of a compile-time function at compile time wherever it is
  written** — shorter at the call, but whether code runs at compile time would
  depend on the declaration of the function it calls, not on the code written
  at the call.
- **`unsafe comptime fn`** — the evaluator checks every access a compile-time
  body makes and stops at the first invalid one (ADR 0027), so no caller has a
  promise to keep; `unsafe { }` blocks in its body are as in any body.
- **Only `bool` as the return type** — what requirements need, but a
  compile-time helper returning a length or an integer is as useful, and
  nothing in the rule depends on the type.
