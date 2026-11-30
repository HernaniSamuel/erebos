# 0136. Types of the parameters of a generic function

- Status: Accepted; amended by 0141 (the question its Consequences leave open), 0146 (the number of signatures is limited), 0149 (the order of a call; the signature with all the `comptime` arguments)
- Date: 2026-11-23
- Amends: 0126 (when the type of each parameter is computed; the order in which
  a call checks its arguments; the signature as a level of a chain; what the
  type of a `comptime` parameter reports), 0132 (the positions are also checked
  on the type of a `comptime` parameter before an instance exists)

## Context

ADR 0126 gives a generic function parameters whose types may name the earlier
`comptime` parameters (`comptime v: T`, `buf: &mut [T; N]`), and ADR 0125 lets
any type position hold a type computed at compile time: a constant of type
`type`, a call of a type function, an array length. The two meet in a
parameter's type, and ADR 0126 does not say when such a type is computed, with
which arguments, or who reports what goes wrong in it. The instance is what
signatures are checked in, but the type of a `comptime` parameter is needed
before the instance exists: its argument is checked against that type, and the
argument's value is part of the instance.

Where nothing was said, the compiler got it wrong (found in M6.2, and while
planning this step):

1. A type that needs computing, in a parameter with no `comptime` parameter
   before it, fails without a report, and the compiler stops with `internal
   error: entered unreachable code`: `comptime m: Switch` with `const Switch:
   type = Mode;`, `comptime n: Byte()`, and also the run-time `a: Byte()` or
   `a: [u8; K]` of `fn pick(a: [u8; K], comptime n: u8)`.
2. A `comptime` parameter whose type breaks a rule on what is in memory fails
   without a report, with the same internal error: `fn k(comptime T: type,
   comptime x: T)` called as `k([u8], 0)`, `comptime x: [T; 2]` with `T = type`,
   `comptime x: [!; 2]`. These rules are reported in each instance, and no
   instance is made.
3. A failure in a run-time parameter's type has no note saying which call it
   came from: `fn g(comptime N: usize, a: [u8; 4 / N])` called as `g(0, [0])`.
   With a `comptime` parameter after it, it is reported twice, since the type is
   computed once at the call and once in the instance.
4. A failure in a `comptime` parameter's type has no note saying who called the
   generic function, and a call written in such a type is an edge from no body,
   as if a non-generic item made it: the instance it names has depth 1 whatever
   the depth of the code that needed it.

## Decision

### When a parameter's type is computed

- **A `comptime` parameter's type is computed at the call**, before the
  instance exists, with the arguments of the `comptime` parameters before it
  bound, and none when there is none before it. That is all its type can name
  (ADR 0126). It is computed once for each distinct list of those arguments:
  a second call with the same ones, the instance itself, and an instance of a
  function written in a made type whose maker has the parameter (ADR 0130) all
  use the type computed first, and never compute it with the arguments that
  come after.
- **Any other parameter's type is computed in the instance**, with every
  `comptime` argument bound, as the return type is.

Whether a `comptime` parameter's type is allowed is judged on the type it
denotes, however it is written: `comptime m: Switch` is `comptime m: Mode`, and
an enum without payloads made by a function (`comptime m: Mode()`) is an enum
without payloads. `comptime T: A` with `const A: type = type;` is a parameter of
type `type`.

A generic function that no call names computes none of its parameters' types:
only name resolution looks at it (ADR 0028, 0126).

### The order of a call

A call of a generic function checks its arguments in two passes:

1. the arguments of `comptime` parameters, left to right, each checked against
   its type and evaluated;
2. then the instance is found or made, and the other arguments are checked,
   left to right, against the instance's signature.

This is the order of checking only. At run time the arguments that are passed
are evaluated left to right as in any call, and `comptime` arguments have no
evaluation at run time.

If a `comptime` argument or its parameter's type fails, no instance is made.
Each later `comptime` argument is checked against `{error}`. Each other
argument, wherever it stands in the list, is checked against its parameter's
type if that type **needs no computing**, and against `{error}` otherwise. The
same holds when no instance is made because of `ty::too-many-instances`.

A type needs computing if, as written, it holds any of: a name of a constant or
of a `comptime` parameter, a call (of a type function, and also `Option(..)` and
`Result(..)`, whatever their arguments), `Self` in a made type, a `comptime`
expression, or an array length that is not an integer literal. `u8`, `&Point`,
`[u8; 4]` and `*const Mode` need none.

### The signature as a level of a chain

The **signature** of a generic function with the arguments of its first
`comptime` parameters is what computes the type of the next one: `g` with `N =
0` computes `Len(N)` in `fn g(comptime N: usize, comptime x: Len(N))`. It is a
node of ADR 0126's graph of call edges, besides the instances:

- A call checked in a body, an instance's, a non-generic item's or a
  signature's, is an edge from that body to the signature of each `comptime`
  parameter whose argument it gets to check, at the call's span, whether the
  type is computed now or was for an earlier call.
- A call written in a type that a signature computes is an edge from the
  signature to the instance it names, at that call's span. A type, length or
  `comptime` expression inside that type counts as the signature, as one inside
  an instance counts as the instance.
- A signature counts one level of depth. The instance that the same call makes
  is at that same depth, so a call in a `comptime` parameter's type makes
  instances exactly as deep as the same call in the instance's body.
- A signature is no instance: it is never held, never `ty::instantiation-depth`
  itself, not counted in `ty::too-many-instances`, not compiled, and shown in no
  dump.
- Its note is ``in `g`, called at main.ers:3:17``, the function shown without
  arguments, as ADR 0126's report of `ty::comptime-parameter-type` already
  names the function of a call that makes no instance.
- ADR 0126's rule for choosing among shortest paths stays as it is. A signature
  and the instance that the same call makes have paths of the same call sites,
  as have two signatures of one call, but no two of them hold the same call: a
  call written in a `comptime` parameter's type belongs to that parameter's
  signature alone, since no instance computes the type again. So no tie is left
  that the order of checking could break.

A diagnostic found while a signature computes a type, at a position in the
generic function, is found in that signature: it gets the notes of the
signature's chain, and ADR 0126's final pass orders it and removes its
duplicates as it does for an instance's.

### What a `comptime` parameter's type reports

When the first call needs a signature, once for the signature, and found in it:

1. what evaluating the type reports (a division by zero, a `ty::cycle`,
   `ty::not-a-type`);
2. what the rules on where a type may be written report of this parameter's
   type: `[T]` without a size, `type` or `!` as a part of a type in memory, a
   reference where none may be, a peripheral type by value. They are the rules
   an instance applies to every type it writes (ADR 0031, 0034, 0058, 0105,
   0125, 0132), with their codes (`ty::unsized`, `ty::type-in-memory`,
   `ty::reference-position`, ...), and apply to a type that is written out and
   to one that is computed alike.

If neither reports anything and the type is not one ADR 0126 allows, each call
reports `ty::comptime-parameter-type`, as today. If either reports, it does not:
`comptime x: [T; 2]` with `T = &u8` and `comptime x: [&u8; 2]` are both
`ty::reference-position` alone, as they are for a parameter that is not
`comptime`. (Today the second is `ty::comptime-parameter-type`.) A reference,
`!` or `()` as the whole type breaks no rule of position and stays
`ty::comptime-parameter-type`. The rule that a parameter may not be `()` or `!`
(`ty::param-type`) is about values passed at run time, and `comptime` arguments
are not passed: what types a `comptime` parameter may have is ADR 0126's list,
with its own code.

Nothing of this is reported for a function that no call names, as nothing is for
the types of its other parameters (ADR 0126).

So a call that makes no instance always has a report that says why.

### Conformance tests

- **ui (typeck):** the type of a first `comptime` parameter written as a
  constant and as a call, of an integer, of `bool`, of a declared enum and of a
  made enum; as `[u8; K]` and as a made struct (`ty::comptime-parameter-type`);
  as a constant of type `u32` (`ty::not-a-type`); a type that fails to evaluate,
  in an instantiated function (reported, with its chain) and in one that no call
  names (silent); a parameter's type that needs itself (`ty::cycle`), directly
  and through a constant.
- **ui (typeck):** a run-time parameter of a computed type and of a computed
  length before the first `comptime` parameter, after it, and between two,
  accepted, and failing once, with its chain; a run-time `a: A` with `A` an
  alias of `type` (`ty::type-at-run-time`).
- **ui (typeck):** arguments of the wrong type before and after a failed
  `comptime` argument, for parameters of types that need computing and not, and
  in a call past the limit on instances.
- **ui (typeck):** each rule of position, for a `comptime` parameter's type
  written out and computed, with the same code.
- **ui (typeck):** the chain of a failure in a `comptime` parameter's type, in
  the type itself and inside a function it calls, for a call from a non-generic
  function, from a generic one, and from a function of a made type; two callers,
  the note naming the first, with the callers in both orders.
- **ui (typeck):** the depth of an instance that a `comptime` parameter's type
  names, called from an instance near the limit; a signature past the limit,
  never reported itself.
- **ui (typeck and mir):** a made type whose maker has a `comptime` parameter of
  a computed type, with functions that have `comptime` parameters of their own.
- **e2e:** generic functions and functions of made types with such parameters,
  each result compared with the same call at compile time, and a call whose
  run-time arguments, on both sides of a `comptime` one, have effects in order
  (ADR 0018), on both targets at both levels.

## Consequences

- A `comptime` parameter may be typed by an alias, a type function or a made
  enum, as any other position may.
- Failures in the types of run-time parameters get the chain every other
  failure of an instance has.
- A `comptime` argument is checked before the run-time arguments to its left.
  An accepted program does the same either way, and diagnostics are shown in
  source order (ADR 0028).
- While a `comptime` argument of a call is in error, the arguments whose types
  need computing are not checked against them; they are once it is fixed.
- `query` keeps nodes for signatures besides instances.
- Not settled here: a parameter's type whose computing needs ever new types of
  the same kind, `fn F(comptime N: usize, comptime x: F(N + 1, 0)) -> type`,
  overflows the compiler's stack, as it did before this ADR. It is one way among
  others to nest compile-time evaluations without end (`fn f(comptime N: usize) -> usize {
  comptime f(N + 1) }`), which no limit stops; a limit for this one alone would
  leave the others. It is in the roadmap's pending decisions, under M6.4, next
  to ADR 0129's limit on nested members. A first parameter adds no such nesting:
  its type has one list of arguments, the empty one, so needing itself is a
  `ty::cycle`.

## Alternatives considered

- **Computing every parameter's type at the call, left to right** — what the
  compiler does today; a run-time parameter's type is then computed before the
  instance, whose chain its failures should have, and again in it.
- **A type that names no `comptime` parameter computed once for the function,
  like a non-generic item's** — needs no context for a first parameter, but a
  generic function without instances would report type errors, against ADR 0028.
- **Notes that stop at the parameter's type** — no node for signatures, but the
  user is told that `Len(0)` fails and not which call of `g` passed 0.
- **An edge from the calling body to the instances a parameter's type names** —
  no node either, but the type is computed once for all its callers, so the
  later callers' edges would have to be found again, and an instance would not
  be at the depth the same call has in the body.
- **An instance of the function for each list of first arguments** — reuses
  every table of instances, but such an instance is checked, compiled and dumped
  by every pass that does not exclude it.
- **Computing a `comptime` parameter's type again in the instance, with every
  argument** — needs no mark on what belongs to a signature, but the same type
  is computed twice, a call in it is an edge from two nodes whose paths tie, and
  a function of a made type would compute its maker's with a list of arguments
  that is neither's.
- **The position rules only for a type that comes out `{error}`** — keeps the
  code `[&u8; 2]` has today, but gives one type two codes, by how it is written.
- **`ty::comptime-parameter-type` for a type that breaks a position rule** —
  one code, but such a type often cannot be shown (`[!; 2]` is no type), and the
  rule it breaks, which the code of the rule names, is not about parameters.
