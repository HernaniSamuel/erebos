# 0150. The stack bound and recursion that only compile time runs

- Status: Accepted
- Date: 2026-11-30
- Amends: 0123 (a cycle made only of calls that no part reaches is no
  `analysis::stack-cycle`; one that a part reaches has a message of its own;
  `depth unbounded` in the report)

## Context

ADR 0120 forbids recursion in code that runs on the target only. A function
that only compile time calls may recurse: the evaluator limits the depth of
its calls. ADR 0149 says the same of a function that only requirements and
other compile-time bodies call.

The stack bound of ADR 0123 has a node for every body that is not `comptime`,
and an ordinary function that only compile time calls is such a body: it is
compiled for the target like any other, and C or assembly may call it
(ADR 0120, 0126). The bound looks for cycles among all its nodes, and ADR 0123
says why a cycle it finds goes through assembly: "ADR 0120 has already
rejected every cycle of calls alone". That is not so. ADR 0120 rejects the
cycles that a run-time root reaches, and lets the others pass. So this program
passes `--emit=mir` and `--emit=llvm-ir`, and `erebos build` and
`--emit=stack` reject it:

```
fn fact(n: u32) -> u32 { if n <= 1 { 1 } else { n * fact(n - 1) } }
const F: u32 = fact(5);
```

The error is `analysis::stack-cycle`, "`fact` reaches itself through
assembly, so the stack has no bound", of a program that has no assembly of its
own. What ADR 0120 allows cannot be built.

ADR 0123 itself treats what no part of the bound reaches apart: such a
function is not in the total, it gets no `analysis::missing-stack`, and what
runs of it at run time runs inside the `N` of the `extern fn` through which
the program enters the C code that calls it (ADR 0122). Of a recursive
function that compile time reaches and that only C calls at run time, it says
that the recursion is in that `N`.

## Decision

### The rule

A function is **reached** when a part of the bound reaches it: there is a path
in the bound's graph from the reset entry, a declared handler or the panic
function to it, along edges of any kind, the checks that call the panic
function included. It is what the report of `--emit=stack` already marks, by
"not reached" on the others.

`analysis::stack-cycle` is looked for as ADR 0123 says: in the strongly
connected components that hold a cycle, of the graph without the
`Terminator::Panic` edges. A component is a **cycle of calls** when every edge
from one of its functions to one of its functions is a `Statement::Call`. The
functions of a component reach each other, so all of them are reached or none
is.

| Component with a cycle | Reached | Result |
|------------------------|---------|--------|
| a cycle of calls | no | no error |
| a cycle of calls | yes | `analysis::stack-cycle`, with the message below |
| any other: a `sym` operand or an inserted call among its edges | yes or no | `analysis::stack-cycle`, as in ADR 0123 |

Only the edges **between** the functions of a component are looked at. A `sym`
operand outside it that names one of them does not make it another kind of
component: it matters only to whether the component is reached. So a naked
function that a part reaches and that names `fact` makes the program above an
error again, since the assembly may call `fact`, and then nothing bounds the
stack. A naked function that no part reaches, such as an `#[export]` one that
only C calls, leaves it accepted.

ADR 0123's sentence, that ADR 0120 has rejected every cycle of calls alone,
now reads: ADR 0120 has rejected every cycle of calls that a run-time root
reaches. A cycle of calls that reaches the bound is one that ADR 0120 let
pass, which compile time reaches.

**A `sym` operand is the only way a part reaches a cycle of calls.** The parts'
starts are run-time roots of ADR 0120, so a path of calls alone from one of them
to the cycle makes it run-time code, which ADR 0120 rejects before the bound
runs. An edge of the other kinds, but `sym`, ends at a run-time root too:
`critical` at `core`'s `__critical_enter` or `__critical_exit`, an inserted
call at one of `core`'s inserted functions, a check at the panic function. A
path from there by calls alone is again run-time code. So every path from a
part to a cycle of calls holds a `sym` operand.

### Depths

A function in a cycle of calls that is not an error has no depth, and neither
has one that reaches it through any edge (by a call, such a function is one
that only compile time calls too, or ADR 0120 rejects the program). The report
shows both as **`depth unbounded`**, a form of its own: no `#[stack(N)]`
anywhere would give them a number. `depth unknown` keeps the one meaning ADR
0123 gives it, a function that needs `#[stack(N)]` and has none, or that
reaches one. A function that reaches both a recursion and a missing
`#[stack(N)]` is `depth unbounded`: writing the `N` would not bound it. Every
other function has the depth that ADR 0123 defines. All three are the same
whatever function is asked first.

**The rest of the bound is computed as before.** The functions that the parts
reach are closed under the edges: what a reached function calls is reached. So
no reached function is in a cycle that is not an error, and none reaches one.
The worst case, its four parts, their paths, `analysis::missing-stack` and
`analysis::stack-overflow` are as they would be without such a cycle.

ADR 0123's "the graph of pairs (body, state) has no cycle" holds for what the
parts reach, once there is no `analysis::stack-cycle`. What they do not reach
may keep cycles of calls.

### Recursion that C runs

ADR 0123 says of a function that no part reaches that its depth is "the number
the program adds" to the `N` of the `extern fn` through which the program
enters the C code that calls it. For a function whose depth is unbounded, the
report gives no number. Its recursion, if C runs it, is
part of that `N`, as ADR 0123 already says: the program's word, which counts
how deep the recursion goes, and which nothing checks.

### The diagnostic of a cycle of calls

A reached cycle of calls is no cycle "through assembly", even when assembly is
what leads to it. Its code is `analysis::stack-cycle`, with one error for each
component, and the cycle and its labels are chosen as for any other cycle of
ADR 0123.

- **The message** names the functions as ADR 0120 does: "`fact` calls itself
  in code the stack bound reaches, so the stack has no bound"; "`even` and
  `odd` call each other in code the stack bound reaches, so the stack has no
  bound"; for three or more, "`a`, `b` and `c` call each other in a cycle in
  code the stack bound reaches, so the stack has no bound".
- **The labels** are on the calls of the cycle.
- **The note** has two lines: the cycle, "the cycle: `fact` → `fact`", and how
  it is reached, in the form of `analysis::missing-stack`, "the stack bound
  reaches `fact` through `_start` → `main` → `jump` → `fact`". The function it
  names is the first of the cycle, and the path is the shortest one from a
  part's start, as for `analysis::missing-stack`.
- **A help:** "a function that runs on the target may not reach itself, so that
  its stack has a bound; write the recursion as a loop, or name it with `sym`
  only from code the running program does not reach".

The messages of the other cycles do not change.

### Conformance tests

- **unit (analysis):** on a program with frames given by the test,
  - a function that calls itself and that only a constant calls: no
    diagnostic; the total and the parts are those of the program without it;
    its depth is unbounded and it is not reached;
  - the same with two functions that call each other, and a third that only a
    constant calls and that calls one of them (unbounded too), beside a
    function outside the cycle that one of them calls (its depth is known);
  - a function that only a constant calls, and that calls both a recursive
    function and an `extern fn` without `#[stack(N)]`: unbounded; the same
    without the recursive call: unknown;
  - a cycle of three with a call that leaves it, with the bodies written in
    two orders: the same depths;
  - such a function named by `sym` from a naked function that the entry
    function calls: `analysis::stack-cycle` with the message of a cycle of
    calls and no total;
  - the same, with the naked function, which has `#[stack(N)]`, that nothing
    calls: no diagnostic, and the naked function's depth unbounded;
  - a component that holds a call and a `sym` edge, that no part reaches:
    `analysis::stack-cycle` with ADR 0123's message;
  - a program with a cycle of calls that no part reaches and a stack too
    small: `analysis::stack-overflow`.
- **ui (analysis), `--emit=stack`, on both targets:** the report of a program
  with a recursive function that a constant calls, an instance of a generic one
  that a top-level `comptime` item calls, and a function that calls neither.
- **Build tests** (`tests/elf.rs`), on both targets at both levels: a program
  with a recursive function that only a constant calls builds; the same program
  with a naked function that the entry function calls and that names it with
  `sym` is rejected with `analysis::stack-cycle`, snapshotted.
- **ui (analysis), `--emit=stack`** (ADR 0149): an ordinary recursive function
  that only a requirement calls, accepted. It comes with requirements.

## Consequences

- A program that ADR 0120 accepts for a recursion at compile time can be built,
  and ADR 0149's promise for requirements holds for a whole build.
- **No program that builds today is rejected**: the change only removes
  errors, and rewords the one of a reached cycle of calls.
- The soundness of the bound is unchanged: the total counts what the parts
  reach, and a cycle there is still an error. What C runs was the program's
  word already (ADR 0122), and stays so.
- The code of a recursive function that only compile time calls is still in the
  executable. If C calls it and the `extern fn`'s `N` forgets the depth of its
  recursion, the stack can overflow; the report shows no number to check `N`
  against, only `unbounded`.
- The report has one more form of a depth, `depth unbounded`, beside those of
  ADR 0123 ("The report"); `docs/reference.md` describes it. `tests/stack.rs` reads a depth that is not
  a number as none, so its oracles read both forms unchanged; its test of the
  parser gains a line with `depth unbounded`.
- A function that only a `comptime` expression calls is still a run-time root
  of ADR 0120, which rejects its recursion before the bound runs.
- `docs/reference.md`, which repeats that ADR 0120 rejects every cycle of
  calls, is corrected.

## Alternatives considered

The first four are choices this ADR makes beyond "fix the stack bound", for
the user to correct when accepting it.

- **ADR 0123's message for a reached cycle of calls too** ("reaches itself
  through assembly") — nothing new to write, but the cycle shown is of calls
  alone, and the program may have no `sym` that leads to it in the labels. The
  note of the new message says how the bound reaches it, which the old one
  does not.
- **`depth unknown` for a recursion too** — no new form of a line, but one
  word for two causes that call for different fixes: a missing `#[stack(N)]`
  is fixed by writing it, a recursion only by removing it. The reader would
  have to follow the calls on the lines to tell them apart. Chosen with the
  user on accepting: `depth unbounded`.
- **An error for a recursion that C may run** — the report then always has a
  number for `N`, but the compiler does not know what C calls, so every
  recursion that no part reaches would be rejected, which is today's behavior.
  ADR 0123 already counts such a recursion in `N`.
- **No error for any cycle that no part reaches**, those through `sym` too —
  one condition, but ADR 0120 allows recursion at compile time, which runs no
  assembly: a cycle through `sym` is never one it allows, and ADR 0123 reports
  it whether or not something reaches it.
- **Keeping the rejection, and requiring `comptime fn`** (ADR 0147) for a
  recursion that runs at compile time, with a better message — no change to the
  bound, but it takes back what ADR 0120 and 0149 allow, and `--emit=mir` and
  `erebos build` would still disagree unless ADR 0120 changed too.
- **Excusing the functions that ADR 0120 calls compile-time only**, reached or
  not — compile time may call a function that a `sym` operand also names in
  code that runs, where the stack has no bound. What the parts reach is the
  question the bound asks.
- **Not compiling the functions that only compile time calls** — no node, no
  cycle, but a rule of reachability for code generation, which ADR 0126
  rejected and ADR 0147 settled without; C may call such a function by its
  symbol.
- **Leaving it, as a known limit** — `comptime fn` avoids it, but accepted ADRs
  would keep promising what a build rejects.
