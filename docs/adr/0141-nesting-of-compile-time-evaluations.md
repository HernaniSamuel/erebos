# 0141. Nesting of compile-time evaluations

- Status: Accepted
- Date: 2026-11-24
- Amends: 0028 (evaluations that need each other nest to a fixed height), 0126
  (the evaluations that force a held instance are bounded by the height), 0129
  (the limit of 64 on members computed inside each other is replaced, and its
  known exception removed), 0136 (the question its Consequences leave open)

## Context

Computing a value at compile time may need another value computed first: a
constant that names a constant, a `comptime` expression in a function that an
evaluation calls, a length in its body, a type, the members of a made type.
The compiler computes the second inside the first, on its own stack
(ADR 0028). Two things are wrong with that today.

**Nothing limits it but for one case**, so the stack overflows instead of a
diagnostic being reported. Measured on the debug build at `--emit=typeck`, on
the 16 MB of stack the binary uses (the largest of the chains tried that
worked):

| Chain, each item needing the next | Works up to |
|---|---|
| `const A1: usize = A2 + 0;` | 507 |
| the same through a function, `const A1: usize = g1();` | 480 |
| `fn f1() -> usize { comptime f2() }` | 468 |
| an argument, `id(f2())` with `fn id(comptime N: usize)` | 468 |
| a length, `let a: [u8; f2()] = ..;` | 808 |
| a type, `let x: f2() = 0;` in a type function | 792 |

So a level costs 20 to 35 KB. An expression written deep inside each level
adds to it: with 80 levels of array literals, calls, blocks, `if` or operators
around the name, the chain works up to 6 to 15 levels, at most about 17 to 30 KB
of stack for each written level. A chain through `fn f(comptime N: usize) ->
usize { comptime f(N + 1) }`, which never ends, always overflows: ADR 0126
forces an instance that an evaluation calls, whatever its depth, and ADR 0136's
signatures make no instance at all.

**The one limit there is depends on the order of the items.** ADR 0129 stops
the members of made types at 64 computations in progress. What is in progress
depends on what was asked first. A chain of 100 makers, `fn F1() -> type {
struct { x: [u8; size_of(F2())] } }` and so on, is rejected when `F1` is
written first and accepted when the same items are written last to first.
ADR 0129 accepts this as a known exception and leaves it to M6.4. Constants
show the same thing with the overflow: 600 constants of the first row above
overflow the stack written first to last, and compile written last to first.

## Decision

### Evaluations, and what they need

An **evaluation** is one of:

- the computation of one value at compile time: of a constant, a static, a
  variant, a `comptime` expression or block, an argument of a `comptime`
  parameter, an array length, a repeat count, the argument of an attribute, the
  bits or the default of a bit field, the condition of a `#[copy]`, or a type
  computed at compile time (ADR 0125);
- the computation of the members of one made type (ADR 0129).

An evaluation is told apart by the place where it is written and the instance
it is in: `Ring(u8, 4)` written in two places is two evaluations of a type,
while the members of `Ring(u8, 4)` are one. A value that needs no computing is
none: a literal, a parameter that stands alone as a type or a length, `Self`,
and a call of `Option` or `Result` in a type position, whose arguments are
evaluations only if they are computed (the condition of their `#[copy]` is one,
as any other, ADR 0139). A length that is only a constant's name, `[u8; K]`, is
computed: it is one, and needs the constant's.

An evaluation **needs** another if its result is asked for while the first is
computed. This is so whether it is computed then or was computed before, and
whether it is asked for directly or through something else that the first
needs: the check or the MIR of a function that it calls, a layout, a signature
(ADR 0136), whether a type is copy. The address of a static needs no value of
the static (ADR 0030), so two statics that point to each other need neither of
the other's evaluations.

The members of a made type that a computed type contains, through pointers
too, are needed by **whatever asked for the type**, not by the evaluation of the
type, which ended before (ADR 0129: making a type computes no members). Each one
that asks needs them, the first and the later ones alike.

What an evaluation needs is fixed by the program: it does not depend on what
was computed first.

### Height

Evaluations that need each other form a **group**: those that each need the
other, directly or not. An evaluation in no cycle is a group of one. The
**height** of a group is the number of evaluations in it plus the greatest
height of the groups its evaluations need, 0 if they need none; the height of
an evaluation is its group's.

Without cycles this is the length of the longest chain of evaluations, each
needing the next. A group of more than one is either an error (`ty::cycle`) or
holds made types that point to each other, which is none. Such a group counts
the members of each of its types once, whatever the number of their fields,
since the types written in the fields are in no cycle. They are evaluations that
need nothing, so they add 1 to the height of the group: a ring of N makers that
hold pointers to each other has height N + 1. It also counts what else
is in the cycle, such as a condition of `#[copy]` that asks for the size of its
own type.

What a chain counts, for each item in it:

| A chain of items, each needing the next | Evaluations an item |
|---|---|
| a constant, or a static that reads a constant, naming the next, directly or through a function | 1 |
| a function with `comptime f2()`, an argument `id(f2())`, a length `[u8; f2()]` or, in a type function, `let x: f2() = 0;` | 1 |
| a signature whose parameter's type calls the function again (ADR 0136) | 1 |
| a maker with a field that holds the next type, by value or behind a pointer | 1 |
| a maker with a length, an `#[align(N)]`, a variant's value or a condition of `#[copy]` that needs the next type's members | 2 |

The last item of a chain needs nothing that computes a value: it counts 1, so a
chain of N items, the last included, has height N where each counts 1, and
2N - 1 where each counts 2. The table and these numbers are normative.

**An evaluation of height more than 256 is `eval::nesting-depth`.** The number
is one constant, `MAX_NESTING`. It counts every evaluation of the list above,
generic or not.

Height is a property of the program: whether a program is rejected for it does
not depend on the order of its items, nor on what was computed first.

### How it is found

1. **While computing,** the compiler records which evaluation needs which. An
   evaluation that would begin while 256 others are in progress, each needed
   by the one before, is **refused**: it is not begun and nothing is remembered
   about it; the one that asked has a failed value (ADR 0048) and nothing more
   is reported about that. The evaluations in progress are a chain, so the
   outermost has a height of more than 256: a refusal only happens in a program
   that is rejected. From the refusal until no evaluation is in progress any
   other that would begin is refused too, so that a refused evaluation that
   needs two others does not try both at every level.
2. **When nothing is left to check,** where ADR 0126 computes the depths of
   instances, the heights are computed from what was recorded, if nothing was
   refused. Evaluations already known are looked at once each, not recursively
   on the compiler's stack. Values first needed when MIR is built (ADR 0033)
   are looked at again when every body is built.

So a program has `eval::nesting-depth`, or the report that takes its place
(below), exactly if an evaluation's height is over the limit.

Something that only type checking asks for and that computes nothing that can
be needed (a declared layout) is no evaluation, but what it needed counts for
whoever asks for it later, so each result that the compiler remembers also
remembers what it needed.

### The diagnostic

Message: ``compile-time evaluations nested more than 256 deep``. One label:
``this needs others, which need others, more than 256 deep``. Help: ``evaluating
something at compile time may need other values, which need others, to a fixed
height, so that compiling ends; a chain that never ends is the usual cause
(ADR 0141)``. It names no instance and has no chain of instances. The code is
`eval::nesting-depth`, not `ty::instantiation-depth`, since a chain of constants
has no instances. It takes the place of ADR 0129's report on members.

- **After a refusal,** the label is at the evaluations in progress: at the one
  whose position is first (file, then offset) among those whose position
  occurs more than once, and at the outermost if every position is different.
  Its position is where it is written: the constant's or the static's name, the
  expression, the length, the type, the `struct` or `enum` keyword of a made
  type. It is reported once for each position.
- **Without a refusal,** it is reported once, at an evaluation of the least
  height that is over 256; among those, at the first by position, and then by
  the symbol of its instance.
- **It is left out when the chain is `ty::instantiation-depth`:** if what the
  evaluation it would be reported at needs, directly or not, or that evaluation
  itself, is in an instance that ADR 0126 reports as too deep. Such a chain is
  reported with the name of its instance and its notes, which say more. So
  `comptime f(N + 1)` without end is one diagnostic, about `f(65)`.

A constant that needs an instance too deep is left out with it, even if it is
at the end of a chain too long by itself: the user sees that chain once the
instance is fixed.

The verdict never depends on the order of the items. In a program that is
rejected, the position of the label and the set of the chains that are reported
may: two chains of 300 are both reported if each is entered at its head, and one
of them may not be if it is entered at its tail. For one endless chain that
repeats at most 128 positions, the output does not depend on it. ADR 0126 accepts
as much for `ty::too-many-instances`.

### The stack

The limit is a rule of the language, the same in a debug and a release build;
the compiler's stack has to hold it. The compiler runs on a thread with
**256 MB** of stack, reserved and not used, 1 MB for each level: about 30 times
what a level costs in the debug build, and room for about 30 levels of
expression written inside each. `driver` starts the thread, not
`main`, so that every caller of the library has it, the tests included. A
thread that cannot be started is an error of the command, not a compilation on
whatever stack the caller has, where the limit might not fit.

Expressions and types that are nested deeply in the source overflow the parser
without any evaluation (ADR 0128, "Not covered"). This ADR adds no limit for
those. A chain of 256 evaluations, each inside an expression of more than about
30 levels, is the composite of both and is not covered until that limit
exists.

### Conformance tests

- **order** (a new test file, programs generated in Rust): for each kind of
  evaluation of the list, a chain of 256, 257 and 1000 items that each need the
  next, written first to last, last to first and shuffled with fixed seeds:
  accepted or rejected by the length alone. The same for made types that point
  to each other in a cycle of 2 and of 100, accepted, of 255 (height 256),
  accepted, and of 256, rejected; for a hub that points to 254 types that point
  back (accepted) and to 255 (rejected); and for a cycle at the end of a chain.
  The chains at the limit have 256 and 257 items where each counts 1, and 128
  (height 255) and 129 (height 257) where each counts 2. A ring of 300 statics by
  address is accepted. Each program is also built to MIR, with the same
  verdict and the same report as at `--emit=typeck`.
- **ui (typeck):** each endless chain of `docs/open-findings.md` and of ADR
  0129's tests, with its one diagnostic; the chain of signatures of ADR 0136
  (`eval::nesting-depth`, since no instance is made); an endless chain with two
  alternating positions, entered from either, the same output; a chain of 257
  constants and its label; the same evaluation refused from two roots,
  reported once.
- **unit:** the heights of a graph with a group of several evaluations, one
  evaluation reached by two paths, and one needed from two groups.
- **e2e:** chains of makers and of nested evaluations within the limits, among
  them one longer than 64 makers, each result compared with the same
  computation at compile time, on both targets at both levels.
- `tests/fuzz.rs` takes the new ui files into its corpus.

## Consequences

- No evaluation nested in others overflows the compiler's stack; the exception
  is the composite above, until the parser has a limit.
- A chain of more than 256 constants, each the next plus one, is rejected,
  however it is written. Today it is accepted written last to first, and from
  about 500 overflows the stack written first to last. Nothing in the
  repository has one; the limit is one constant if a program needs more.
- A chain of makers through a length is at most 128 makers long, and one through
  a pointer or by value at most 256. Both are longer than ADR 0129's 64.
- A program with more than 255 made types that all reach each other through
  pointers is rejected, though its evaluations may be nested only a few deep:
  a hub that points to 300 types that point back nests 2 deep and counts 301,
  and 1 more for the types written in the fields.
- `query` records what needs what at every result that it remembers, also the
  ones that are no evaluation. A missing record makes a height too small, never
  an overflow: the count of evaluations in progress does not depend on the
  records. The order tests are what finds one.
- `ty::instantiation-depth` is again only about instances.
- When `if comptime` (M6.4b) makes finite chains through one maker, this limit
  and ADR 0126's depth are already independent of the order.
- Left open: ADR 0136's signatures are not counted by any limit. A chain of
  them is limited here; a finite tree of them, `x: G(F(2 * N, 0), F(2 * N + 1,
  0))` stopped by `if comptime`, is not (roadmap, M6.4b).

## Alternatives considered

- **Counting the evaluations in progress, as ADR 0129** — simple, but what is in
  progress depends on what was asked first, so the order of the items would
  decide the verdict.
- **The distance from a non-generic item** (ADR 0126's depth, applied to
  evaluations) — independent of the order too, but the depth of an instance is
  only known when nothing is left to check, so a refused evaluation must be
  undone and tried again when a shorter path appears, with everything that
  depended on it; and a chain of constants has no depth to limit.
- **A stack that grows** (the crate `stacker`) — accepts every finite chain
  and needs no rule, but adds a dependency with native code, takes hundreds of
  megabytes in the debug build for a long chain, and needs some other limit for
  the endless ones.
- **Computing constants in the order that they need each other** — removes the
  nesting of constants and statics alone, through a walk of what every body
  names, and leaves the generic chains, which need a limit anyway.
- **A limit of 64** — rejects a chain of 65 constants, which a generated program
  may have. **1000** — leaves 260 KB of stack a level, and an endless chain of
  made types takes long to report (the time grows with the cube of its length:
  300 makers take 3.2 s in the debug build).
- **Not counting constants and statics** — the endless chains are generic, but a
  long chain of constants overflows the stack as well, and the same rule for
  both is easier to state.
- **A group counts the longest chain in it, not its size** — exact, and accepts
  the hub, but the longest simple path of a graph has no efficient algorithm.
- **A group counts 1** — accepts the hub, but a ring of 1000 made types nests 1000
  deep inside it, so it would have to be refused by where it was entered.
- **Members reached only through a pointer computed later, outside the nesting**
  — accepts the hub, and leaves chains through pointers to ADR 0126's limits,
  but every read of a field would have to ask for the members first, which
  changes ADR 0129's schedule.
- **A failed value for each evaluation over the limit** — the height is known
  when everything was computed, so nothing is left to fail; one report per
  program is enough.
