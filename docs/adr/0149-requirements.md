# 0149. Requirements on the arguments of a generic function: `where`

- Status: Accepted
- Date: 2026-11-30
- Amends: 0120 (requirements are compile-time bodies), 0126 (a call checks the
  requirements before it finds or makes the instance), 0136 (the order of a
  call; the signature with all the `comptime` arguments)

## Context

ADR 0124 decides the model: "A requirement is a `comptime` function returning
`bool`, named in the signature (`where is_bus(B)`) and checked at each
instantiation, so that a failure is reported at the call with the requirement's
name, as C++20 concepts do (M6.5). There is no trait system: a body is still
checked only in its instances". It leaves the form, when a requirement is
checked, and what is reported.

Today a generic function that does not take some arguments either fails in its
body, at whatever operation the argument does not support, or rejects them with
`compile_error` (ADR 0144). Both are reported in the generic function, with the
wrong call in the notes. ADR 0144 leaves "the cases that a requirement does not
state" to `compile_error`, and the report at the call to requirements.

ADR 0147 gives compile-time functions, in which a requirement is written, and
ADR 0148 the queries on fields and functions it asks.

ADR 0124's words, "a requirement is a `comptime` function returning `bool`",
describe the usual requirement, a call such as `is_bus(B)`. This ADR lets a
requirement be any `comptime` expression of type `bool`, so that `N > 0` needs
no function of its own; a call of a compile-time function is one such
expression. It widens the wording and changes no decision of ADR 0124, which it
does not amend.

## Decision

### The form

```
fn read_word(comptime B: type, bus: &mut B, at: u8) -> u16
    where is_bus(B)
{
    let hi: u16 = bus.read(at) as u16;
    let lo: u16 = bus.read(at + 1) as u16;
    (hi << 8) | lo
}

fn Ring(comptime T: type, comptime N: usize) -> type
    where is_copy(T), N > 0
{
    struct { .. }
}
```

- `where` is a keyword. It follows the return type, or the parameter list when
  there is none, and comes before the body, or before the `;` of a function
  without one (an `extern fn`, which is never generic, so that the error is
  `resolve::where-not-generic`, below). It takes one or more
  **requirements**, separated by commas, with a comma after the last allowed as
  in a parameter list.
- Each requirement is an expression, parsed as the condition of an `if` is, so
  that the `{` of the body ends it: `where N > M { .. }` is the requirement `N >
  M` and the body.
- A requirement is a `comptime` expression of type `bool` (ADR 0029):
  `ty::mismatched-types` for another type. It may name what the types of the
  function's parameters may name (constants, items, `Self` in a function of a
  type), and every `comptime` parameter of the function, in any position of the
  list, those that a function of a made type takes from its maker included
  (ADR 0130). A run-time parameter in it is `ty::not-comptime`, and `return` or
  `?` is `resolve::return-in-comptime`, as in any `comptime` expression; both
  are reported by HIR lowering, which finds them in every `comptime` expression
  today.
- `where` is written on a **generic function** (ADR 0126): one with `comptime`
  parameters, or a function of a made type, whose instances hold the type's
  arguments (ADR 0130). A type function, a compile-time function and an `unsafe
  fn` that are generic may have one. On any other function, `where` is
  **`resolve::where-not-generic`**, at `where`: such a function has one
  instance, whose requirements nothing would vary.

A requirement on a function of a made type that takes no `comptime` parameter
of its own makes a function that exists for some instances of the type only:

```
fn Ring(comptime T: type, comptime N: usize) -> type {
    struct {
        slots: [T; N],
        pub fn sum(&self) -> T where is_integer(T) { .. }
    }
}
```

`r.sum()` with `r: Ring(u8, 4)` is accepted, and with `r: Ring(Point, 4)` is
rejected at the call.

### When requirements are checked

A call of a generic function checks its arguments in the order of ADR 0136, with
one step between its two passes:

1. the arguments of the `comptime` parameters, left to right, each checked
   against its type and evaluated;
2. **the requirements**, in the order they are written, each evaluated with
   every `comptime` argument bound, stopping at the first that is `false` or
   that fails;
3. then the instance is found or made, and the other arguments are checked.

This holds for every call that names an instance: a call written as such, a
method call, a call through a type value, a call in a type position or in the
type of a parameter, and the calls checked in compile-time bodies. A call in a
branch not taken (ADR 0143), or in a generic function never instantiated, is
not checked, so neither are its requirements.

Requirements are evaluated **once for each distinct list of `comptime`
arguments**, the first time a call needs them, and their verdict is kept: every
later call with the same arguments, from any body, uses it. Since the first
false requirement stops the others, a requirement may assume those before it:
`where is_struct(T), has_field(T, regs)`. A requirement does not see the body,
and nothing in the body is checked against the requirements: the body is
checked in each instance, as before (ADR 0124).

A requirement **guards nothing of step 1**: each `comptime` argument is checked
against its parameter's type, and that type computed, before any requirement is
evaluated. `fn f(comptime T: type, comptime x: T) where is_integer(T)` called as
`f(Point, p)` reports `ty::comptime-parameter-type` (ADR 0126, 0136), not
`ty::requirement-not-met`. What a requirement guards is the instance: the types
of the run-time parameters and of the result, and the body.

**A requirement is a compile-time body**, as a constant's initializer and a type
function are: a MIR body marked `comptime`, never compiled for the target, never
a root of ADR 0120's graph. Its point 2 applies: an ordinary function that only
requirements (and other compile-time bodies) call may recurse. This amends ADR
0120, whose compile-time bodies are those marked `comptime`, ADR 0126 adding
type functions and ADR 0147 compile-time functions. It is not a `comptime`
expression of a run-time body, which exempts nothing (ADR 0135): it is written
in the signature, outside every run-time body, and is a body of its own.

**A cycle.** The verdict for a list of arguments is in progress while its
requirements are evaluated. A requirement whose evaluation needs that same
verdict, as `fn f(comptime N: usize) -> u32 where f(N) > 0`, is `ty::cycle`, as
any compile-time value that needs itself, found in the signature and reported
there once, with its chain. The verdict is then failed: no instance is made, and
every call with those arguments, that one and later ones, has no report of its
own, as for a requirement that fails (below). A requirement that needs the
verdict for ever new arguments (`where f(N + 1) > 0`) is no cycle: each
evaluation nests in the one before, and ADR 0141's limit on nesting stops it
(`eval::nesting-depth`).

Their evaluation is done in **the signature with all the `comptime`
arguments**: the node of ADR 0136's graph of call edges that a signature with
the arguments of the first `comptime` parameters is, with the whole list. Its
rules are those of ADR 0136: it counts one level of depth, the instance the same
call makes is at the same depth, it is never held, never
`ty::instantiation-depth` itself, never compiled, shown in no dump, counted in
ADR 0146's limit on signatures, and its note is ``in `read_word`, called at
main.ers:20:9``, the function without arguments. A call written in a
requirement is an edge from that signature, and each requirement is an
evaluation for the limit on nesting (ADR 0141). The signature is made by the
first thing that needs it: a call of a function with requirements, or a query
of ADR 0148 on the types of a function of a made type, whether that function
has requirements or not. A query makes the signature and computes types in it;
it does not evaluate the requirements. The note of a signature that a query
made has the same words, ``in `Sensor(Uart)::read`, called at ..``, the place
being that of the query, which is an edge as a call is.

### When one is not met

If a requirement is `false`, no instance is made, and **each call** that
checks it reports **`ty::requirement-not-met`**:

- at the call, in the body where it is written, with the notes of that body's
  chain, as any diagnostic of that body (ADR 0126);
- the message names the instance and the requirement as written:
  ``the call `read_word(Point)` does not meet the requirement `is_bus(B)` ``,
  the requirement's source text with its comments left out and each run of
  white space made one space (a comment counting as white space); the
  instance is named as the notes of a chain name it (`Ring(Point, 4)::sum` for a
  function of a made type);
- the one label is at the call, ``requirement not met``; a note gives where the
  requirement is written, ``required at bus.ers:12:11``, before the notes of the
  chain;
- no help: the name of the requirement is the explanation, and a
  `compile_error` in the body is the way to say more.

The rules of ADR 0126 on what an instance reports then give: two calls of
`read_word(Point)` at two places, two diagnostics; one call in a generic body
that two of its instances check with the same arguments, one, with the chain
that comes first; one call that two instances check with different arguments,
one for each.

If a requirement **fails** (its check reports, its evaluation stops with an
error of the evaluator, or it reaches a failed value), what made it fail is
reported once, where it is found, as any failure found in a signature (ADR
0136): an error of the requirement's check at its position in the generic
function, an error of the evaluator where the evaluation stopped (in `is_bus`,
say), each with the notes of the signature's chain; a failed value that was
reported where it failed adds nothing. No call reports `ty::requirement-not-met`
for it, and no instance is made: the call has the report that says why, as ADR
0136 wants of every call that makes no instance.

With no instance, the call is checked as one whose `comptime` argument failed
(ADR 0136): each other argument against its parameter's type if that type needs
no computing, against `{error}` otherwise, and the call has the type `{error}`,
so that nothing around it reports because of it.

### What a function that is never called reports

A generic function that no call names gets name resolution only (ADR 0028,
0126), its requirements too: `resolve::` errors and `ty::not-comptime` are
reported, and nothing else.

### Dumps

`--emit=ast` and `--emit=hir` show the requirements of a function.
`--emit=typeck` shows nothing of them, as of a signature. A requirement's body
is a MIR body marked `comptime`, as a constant's is, for the analyses to read
(see "A requirement is a compile-time body"); `--emit=mir` shows it as it shows
the other compile-time bodies computed in a signature, the types of its
parameters, and shows no node of the signature itself.

### Diagnostic codes

| Code | Meaning |
|------|---------|
| `ty::requirement-not-met` | a call of a generic function whose arguments make one of its requirements `false` |
| `resolve::where-not-generic` | `where` on a function that is not generic |

### Conformance tests

- **ui (parser):** one requirement and several, with a trailing comma; `where`
  without a return type; `where N > M { .. }`; `where` with no requirement;
  `where` on a function of an `impl` and of a made type, on an `extern fn`
  before its `;`.
- **ui (resolve):** `resolve::where-not-generic` on a plain function, an
  `entry`, an `extern fn` and a function of a declared type; a run-time
  parameter in a requirement (`ty::not-comptime`); `return` in one; a
  requirement naming a `comptime` parameter written after another; an unknown
  name in a generic function never called (reported) and a type error there
  (silent).
- **ui (typeck):** a requirement met and not met, through a call, a method call,
  a call through a type value, a type position (`let r: Ring(u8, 0)`) and the
  type of a parameter of another generic function; the first of two false
  requirements reported alone; a later requirement that would fail after a
  false one (not evaluated); two calls with the same arguments (two reports);
  one call checked by two instances with the same and with different arguments;
  a requirement on a function of a made type without `comptime` parameters of
  its own (`sum`); a requirement of type `u32`; a requirement that fails to
  evaluate (one report, in the signature, no `ty::requirement-not-met`); a
  requirement calling a compile-time function that has a type error; run-time
  arguments of a rejected call; the message of a requirement written over two
  lines with a comment in it; a call in a branch not taken (silent); a
  requirement on a generic compile-time function, on a type function and on a
  generic `unsafe fn`; `f(Point, p)` with `comptime x: T` and a requirement on
  `T` (`ty::comptime-parameter-type` alone).
- **ui (typeck):** the depth of an instance whose requirement calls a generic
  function, near the limit; a requirement that calls the function it is written
  on with the same arguments (`ty::cycle`, once, and no report at a second
  call), and with ever new arguments (`eval::nesting-depth`).
- **ui (analysis):** an ordinary recursive function called only from a
  requirement, accepted.
- **ui (order):** two rejected calls in two bodies, with the items in two
  orders, giving identical output.
- **rejected:** catalog entries for both codes.
- **e2e:** a driver generic over a bus, with a requirement, on two buses; the
  rejected instance is a ui test.

## Consequences

- A generic function says what it takes in its signature, and a wrong call is
  reported where it is written, with the requirement that it breaks.
- A requirement is a value, not a constraint the compiler reasons with: the body
  of a generic function is checked only in its instances, so a requirement does
  not catch an error of the body that no instance reaches, and does not help
  check a body.
- Requirements do not choose between functions: there is no overloading, and a
  call whose requirement is false is an error, not a call of another function.
- `compile_error` stays for what a requirement does not state, reported in the
  body (ADR 0144).
- `where` is taken from programs as a name; none in the repository uses it.
- A requirement cannot keep a wrong `comptime` argument from its parameter's
  type check, which comes first; it guards the instance only.

## Alternatives considered

- **Requirements only as calls** (`where is_bus(B), is_small(B)`) — the name of a
  requirement is always a function's, but `N > 0` needs a function of its own.
- **One expression** (`where is_bus(B) && N > 0`) — one rule fewer, but the
  report shows the whole conjunction, not the part that is false.
- **Every false requirement reported** — more at once, but a requirement often
  assumes the one before it (`is_struct(T)` before `has_field(T, regs)`), and
  would then fail in its evaluation.
- **One report for each instance**, at the first call — fewer reports, but the
  second wrong call shows only once the first is fixed, which ADR 0144 rejected
  for `compile_error`.
- **Requirements checked against the body**, as traits are — the body would be
  checked once for all instances, but that is the trait system ADR 0027 and 0124
  rule out.
- **`where` allowed on any function**, as a static assertion — a non-generic
  function would report its requirement once, at no call; `comptime { assert(..)
  }` says that already.
- **A label at the requirement** besides the one at the call — the requirement
  is often in another file than the call, and one diagnostic shows one file; the
  note gives its place.
