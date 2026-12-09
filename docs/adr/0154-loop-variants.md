# 0154. Loop variants: `decreases`

- Status: Accepted
- Date: 2026-12-09
- Amends: 0053 (the panic reason `LoopVariant`), 0032 (a variant known at
  compile time is an error)

## Context

M7 is about loops that end (roadmap, "M7 steps"). A `for` ends by its form
(ADR 0152), but many loops are not counting loops: a binary search narrows
`lo..hi`, a parser walks a buffer by steps of varying length, a retry loop
counts attempts down. Each is a `while` or a `loop` whose end a reader has to
argue, and nothing in the program checks the argument. When it is wrong, the
loop hangs, and on bare metal a hang is silent: no message, no exit, only a
watchdog if there is one.

SPARK Ada (`pragma Loop_Variant (Decreases => E)`) and Dafny (`decreases E`)
let the programmer write the argument down as an expression that every
iteration makes smaller and that cannot get smaller forever. The roadmap fixes
for M7.2: `decreases e` on a `while`, `e` an unsigned integer, checked at run
time as a division is (ADR 0007), so that a loop with a variant ends or calls
the panic function, and never hangs silently; and that a `loop` is infinite on
purpose and needs no variant. It leaves open where the check runs and what
`continue` does to it, whether a `loop` may carry one, whether a variant may be
required, and the panic's message. These, and the questions below, were
settled with the user on 2026-12-09.

M7.3 will prove some variants at compile time and remove their checks; this
ADR fixes what a variant means, so that a check means the same whether it is
removed or not.

## Decision

### The form

```
while COND decreases VARIANT {
    BODY
}

loop decreases VARIANT {
    BODY
}
```

- `decreases` is a word recognized only in these two places: after the
  condition of a `while`, and right after `loop`. Elsewhere it is a name, as
  `in` is (ADR 0152): `let decreases: u32 = 3;` still compiles, and `erebos
  svd` does not rename it.
- `VARIANT` is parsed as the condition of a `while` is: a struct literal in it
  needs parentheses. A `{` right after `decreases` is
  `parser::unexpected-token` ("expected a loop variant"), so a block as the
  variant needs parentheses too, as the end bound of a `for` does
  (ADR 0152).
- A loop has at most one variant. The variant ends at the first token that
  cannot continue its expression: in `loop decreases a decreases b {` the
  first `decreases` is the word and `a` the variant, and the second
  `decreases`, like a `,` after the variant (`decreases a, b`), is
  `parser::unexpected-token` at it, "expected `{`". A variant may itself be a
  variable named `decreases`: `while x decreases decreases {` is accepted.
- A `for` takes no variant: `decreases` after its range is
  `parser::unexpected-token` at `decreases`, with a help: "a `for` always ends;
  it takes no variant".
- A labelled loop writes its label first, as always (ADR 0153):
  `'search: loop decreases hi - lo { .. }`.
- A `while` or `loop` without `decreases` is unchanged.

### Types

- `VARIANT` is checked with no expected type, and its type must be an unsigned
  integer type: `u8`, `u16`, `u32`, `u64` or `usize`. Any other type (a signed
  integer, `bool`, a pointer, an enum, a bit-field struct, `!`, `()`) is
  `ty::variant-type`, at the variant, with a help: "a variant is an unsigned
  integer that each iteration makes smaller; a signed value that cannot be
  negative converts with `as`". A literal alone, `decreases 10`, has no type
  and is `ty::untyped-literal`, as anywhere without an expected type (ADR 0008).
- Any expression of such a type may be a variant: calls, reads through
  pointers and of statics included, as in the condition of a `while` or an
  `assert`. It is evaluated as written, once per iteration (below).
- In a generic function the check is made in each instance, as the rest of its
  body is checked.

### Meaning

A `while` with a variant means exactly this block, where `first`, `last` and
`now` are variables no code can name, and `T` is the variant's type:

```
{
    let mut first: bool = true;
    let mut last: T = 0;
    while COND {
        let now: T = VARIANT;
        if !first && !(now < last) {
            // the panic function, with `PanicReason::LoopVariant`,
            // located at `decreases`
        }
        last = now;
        first = false;
        BODY
    }
}
```

and a `loop` with a variant means the same with `loop` in place of
`while COND`. `<` is unsigned. So:

- In each iteration, `COND` is evaluated, then `VARIANT`, then `BODY`
  (ADR 0018). `VARIANT` is evaluated once per iteration that starts, and never
  when `COND` is `false`: in `while i < n decreases n - i`, `n - i` is never
  evaluated with `i > n`, where it would wrap (ADR 0007).
- A `loop` has no condition to guard its variant: `VARIANT` is evaluated at
  the start of every iteration, the one whose body then leaves with `break`
  included. So the variant of a `loop` must still be smaller at the start of
  that last iteration: `loop decreases n - i { if i >= n { break; } i = i + 2;
  }` with `n` odd reaches `i = n + 1`, where `n - i` wraps, and calls the
  panic function although the `break` would have ended the loop. A variant
  that is only meaningful under a test belongs on a `while` with that test as
  its condition. A binary search `loop decreases hi - lo` that keeps
  `lo <= hi` at the start of every iteration is safe.
- The value of each iteration is compared with the value of the iteration
  before it; the first iteration compares nothing. An iteration starts only
  with a variant strictly below the one before, or the panic function is
  called. A variant of the first iteration `v` therefore lets at most `v + 1`
  iterations start: the loop ends, or calls the panic function.
- Each time the loop is entered it starts afresh: `first` is set where the
  loop is entered, not once per function, so a loop with a variant inside
  another loop compares nothing in the first iteration of each entry, and a
  value of an earlier entry is never compared.
- `continue` goes to the test of `COND`, as it does without a variant, and so
  reaches the variant of the next iteration: no path skips the check, and
  `continue` needs no rule of its own.
- `break`, `return` and `?` leave the loop with no check: the last iteration's
  variant is compared with nothing after it.
- A `break` or `continue` inside `VARIANT` names the loop around this one, and
  this loop's own label is not visible there, as in `COND` (ADR 0153): the
  variant is resolved and checked outside the loop.
- The type of the loop does not change: a `while` is `()`, and a `loop` is the
  type of its `break` values, or `!` without a `break`. A `loop` with a variant
  and no `break` ends only by calling the panic function.
- The variant bounds the number of iterations of this loop, not the time one
  iteration takes: a body that calls a function that never returns, or holds a
  `loop` without a variant, still hangs.

### The panic

`core::PanicReason` gains a variant (amending ADR 0053):

```
pub enum PanicReason: u8 {
    ...
    UnhandledVector = 5,
    LoopVariant = 6,
}
```

- The failed check is located at the word `decreases` of its loop: its file,
  line and column, as for the other checks of ADR 0053.
- `message` is an empty slice, as for every check other than `assert`.
- The compiler names the cause "loop variant did not decrease" where it
  describes it: in `eval::panic` and in the MIR dump.
- A handler that matches the reason without a catch-all arm must handle the
  new variant (ADR 0053, "Consequences").

### Checks on known values

ADR 0032 makes an error of a check that fails whenever it is reached. A
variant's check is not one of those: it fails only if a second iteration
starts. Amending ADR 0032 with a rule of a different kind:

- A `VARIANT` known at compile time (ADR 0032, "Values known at compile
  time": built only from literals, constants, `comptime` expressions, layout
  queries and operators) never changes. It is `ty::known-variant`, at the
  variant, with a help: "a variant that never changes allows only one
  iteration; use a variant that the body changes, or an `if`". A `comptime`
  parameter is a constant of its instance (ADR 0126): `decreases N` is
  reported in each instance.
- The error is deliberate even where the loop may leave on its first
  iteration, as `loop decreases LIMIT { ..; break x; }` does, and where it
  always does. A variant that cannot change bounds the loop to at most one
  iteration: if a second iteration ever starts, the program calls the panic
  function; if none ever does, that bound is all the variant says, and an
  `if` says it plainly. The compiler takes it for a mistake, which it can see
  without running the program; the
  loop is written without a variant, with one that the body changes, or as
  an `if`.
- It is not reported where the rules of ADR 0032 do not check: in a `while`
  whose condition is known `false`, and in code those rules leave out (the
  branch an `if` never takes and the rest of their list). In a `while` whose
  condition is known `false`, `VARIANT` is not checked by the other rules on
  known values either, as `BODY` is not.
- `first`, `last` and `now` are locals, never known: the comparison itself is
  not checked at compile time. A variant that is not known but never changes
  (`decreases n` with `n` never assigned) is found at run time, or by the
  proof of M7.3.

### Compile time

The evaluator runs a loop with a variant as the MIR of the block above: a
failing check is `eval::panic` with the cause "loop variant did not decrease",
located at `decreases`, and the statements of the check count against the
step limit (`eval::step-limit`) as every other statement does.

### Where it is built

The parser gives the variant, with the span of `decreases`, as an optional
part of the `while` and `loop` nodes, and so does HIR. Type checking checks
it after the condition and outside the loop. MIR building lowers it to the
blocks of the block above, with `first`, `last` and `now` as locals of the
function that no name reaches, and the call to the panic function as a
`Terminator::Panic` with a new cause. MIR has no other new construct:
validation learns the cause, and the analyses, the evaluator and codegen see an
ordinary loop and an ordinary check. Every walk over HIR expressions that has a
case for `while` or `loop` visits the variant, after the condition and before
the body.

## Consequences

- A loop that is not a counting loop can state why it ends, and a wrong
  argument is a panic with a location instead of a silent hang.
- Each iteration of a loop with a variant costs the variant's evaluation, a
  compare and a branch, and the loop two locals; M7.3 removes the checks it
  proves.
- M7.3 finds each variant's check by its terminator,
  `Terminator::Panic(PanicCause::LoopVariant, ..)`, the one anchor this ADR
  gives it: the locals `first`, `last` and `now` have no names and look like
  any other unnamed local, those of a `for` among them. The shape around that
  terminator is the block above, but if M7.3 needs to know the locals of a
  variant more directly, it adds a marker of its own.
- A program that writes `decreases` with a known value is rejected, even when
  its loop never starts a second iteration (above, "Checks on known values").
- `PanicReason` has a seventh variant: every handler that matches it
  exhaustively, those of `tests/e2e` among them, gains an arm, and
  `tests/layout` its value.
- Two more codes, `ty::variant-type` and `ty::known-variant`, each with a
  snippet in `tests/rejected.rs` (ADR 0069).
- `decreases` is no keyword: no program and no generated SVD module changes.
- No loop needs a variant. Requiring one (in an interrupt handler, or by a
  requirement of the effect system) is deferred (roadmap, "Deferred ideas").

## Alternatives considered

- **The check at the end of each iteration** — evaluates the variant twice per
  iteration, at the start and at the end of the body; `continue` must reach the
  check from every point of the body; and the evaluation at the end is outside
  the condition's guard, so `while i < n decreases n - i { i = i + 2; }` with
  `n` odd wraps on its last iteration and panics although the loop ends. (A
  `loop` has no guard under either rule: see "Meaning".)
- **The check before each test of the condition** — one evaluation per
  iteration, but the last one, before the test that is `false`, is outside the
  guard too, with the same false panic.
- **`decreases` on `while` only** — as the roadmap first wrote it; but only a
  `loop` takes `break value`, so a search that returns what it found could not
  state its variant. A `loop` without a variant is still infinite on purpose.
- **`decreases` a keyword** — the same form, but an identifier `decreases`
  stops compiling and `erebos svd` renames it; a word recognized in its place
  is unambiguous after a condition and after `loop`.
- **An attribute, `#[decreases(e)] while ..`** — attributes stand on items
  today; this would be the first on an expression.
- **The variant as a statement inside the body, as SPARK places its pragma** —
  its place in the body would change what it means (which statements run
  between two checks), and a `continue` before it would skip it.
- **Only expressions without effects** — closer to Dafny, but Erebos has no
  notion of a pure function to check it against; the variant is evaluated
  once per iteration, at a fixed point of the order, as a condition is.
- **Signed variants with a lower bound** (Dafny's `int`, SPARK's discrete
  types) — the bound would be a second check; an unsigned type is bounded
  below by `0` for free.
- **Several variants compared in order, `decreases a, b`** (Dafny's tuples)
  — more than the roadmap asks; an ADR of its own if a loop needs one.
- **Not reporting a variant known at compile time** — one code fewer, and
  closer to ADR 0032, whose checks are errors only when they fail whenever
  reached. But a variant that cannot change is a mistake whether or not a
  second iteration starts (above), and the compiler sees it.
- **Reporting it only when the body cannot leave before its end** — as close
  to ADR 0032 as the rule can get, but it needs an analysis of the body's
  exits while MIR is built, and accepts a variant that states nothing.
- **Required variants now** (an attribute such as `#[terminates]` on a
  function) — more code and diagnostics in this step, and its natural home is
  the effect system, where a requirement can be stated once for a context.
