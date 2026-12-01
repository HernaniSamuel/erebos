# 0150. The stack bound and recursion that only compile time runs

- Status: Accepted
- Date: 2026-11-30
- Amends: 0123 (a cycle made only of calls that no part reaches is no
  `analysis::stack-cycle`; one that a part reaches has a message of its own;
  in a component with a `sym` operand among its edges, the cycle shown goes
  through one; its sentence on what ADR 0120 has rejected and, in "What ADR
  0120 left open", the bullet on a recursive function that only C or `sym`
  calls at run time read as said below; `depth unbounded` in the report)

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
of that graph, so no `Terminator::Panic` edge, from one of its functions to one
of its functions is a `Statement::Call`. The functions of a component reach
each other, so all of them are reached or none is.

| Component with a cycle | Reached | Result |
|------------------------|---------|--------|
| a cycle of calls | no | no error |
| a cycle of calls | yes | `analysis::stack-cycle`, with the message of "The diagnostic of a cycle of calls" |
| any other: an edge of another kind among its edges | yes or no | `analysis::stack-cycle`, with ADR 0123's message and the cycle of "The cycle shown beside a `sym` operand" |

**In the third row, one of those edges is a `sym` operand.** Besides
`Statement::Call`, this graph has `critical` edges, `sym` operands and inserted
calls, and of these three only a `sym` operand can be an edge of a component.
An inserted call leads into the inserted closure (ADR 0123, "The graph"), whose
edges in this graph stay inside it, and whose functions have no inserted calls:
nothing leads from there back to a function with an inserted call. A `critical`
edge leads to `core`'s `__critical_enter` or `__critical_exit`, which call
nothing and name nothing with `sym`: only inserted calls may leave them, and
none of those is an edge of a component.

Only the edges **between** the functions of a component are looked at. A `sym`
operand outside it that names one of them does not make it another kind of
component: it matters only to whether the component is reached. So a naked
function that a part reaches and that names `fact` makes the program above an
error again, since the assembly may call `fact`, and then nothing bounds the
stack. A naked function that no part reaches, such as an `#[export]` one that
only C calls, leaves it accepted.

ADR 0123 says of this graph: "ADR 0120 has already rejected every cycle of
calls alone, so a cycle found here goes through a `sym` operand or an inserted
call." Both halves now read differently. ADR 0120 has rejected every cycle of
calls that a run-time root reaches. So a component with a cycle found here has
a `sym` operand among its edges, or is a cycle of calls that no run-time root of
ADR 0120 reaches. A cycle of calls that the bound finds reached is one of the
latter, which ADR 0120 let pass: compile time reaches its functions, and no
run-time root does.

**A part reaches a cycle of calls through a `sym` operand, or from the panic
function where compile time reaches that function.** ADR 0120 rejects its
cycles before the bound runs, so calls alone lead from none of its run-time
roots to a cycle of calls that the bound sees. Take a path with no `sym`
operand from the start of a part to such a cycle, and what follows its last
check, or all of it if it has none. A `critical` edge or an inserted call leads
into code of `core` from which calls alone stay in code of `core`, which does
not recurse: from there calls alone do not lead to the cycle. So the last edge
there that is not a call, if there were one, could be neither, and what follows
is calls alone. Those calls lead to the cycle from the panic function, where a
check ends, or from the start of the part, so the function they start from is
no run-time root. The reset entry and the declared handlers always are one: no
code, at compile time either, may call the entry function
(`resolve::call-entry`) or a handler (`resolve::call-interrupt`), and `_start`
is `core`'s own, which nothing calls.
The panic function is a run-time root only while compile time does not reach
it. Where compile time does, ADR 0120 no longer counts it as one, and a part
still starts there. In this program, which writes no `sym`, ADR 0120 accepts
the recursion and the bound rejects it:

```
panic fn on_panic() -> ! { on_panic() }
fn f(x: u32) -> u32 { if x > 10 { on_panic() } x }
const K: u32 = f(1);
entry fn main() -> ! { loop {} }
```

The note of its error is "the cycle: `on_panic` → `on_panic`" and "the stack
bound reaches `on_panic` through `on_panic`".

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

### Recursion that C or `sym` runs

ADR 0123 says of a function that no part reaches that its depth is "the number
the program adds" to the `N` of the `extern fn` through which the program
enters the C code that calls it. For a function whose depth is unbounded, the
report gives no number. Its recursion, if C runs it, is
part of that `N`, as ADR 0123 already says: the program's word, which counts
how deep the recursion goes, and which nothing checks.

ADR 0123, "What ADR 0120 left open", also says: "A recursive function that
compile time reaches and that only C or `sym` calls at run time: through `sym`
it is a cycle of this graph; through C it is in the `N` of the `extern fn` that
calls it." The part about `sym` now reads: through `sym` it is an error when a
part reaches the recursion, or when a `sym` operand is an edge of its
component. Otherwise the part about C applies: the `sym` operand is then in
code that no part reaches, such as a naked function that only C calls, and the
recursion is in the `N` of the `extern fn` through which the program enters
that C code.

### The diagnostic of a cycle of calls

A reached cycle of calls is no cycle "through assembly", even when assembly is
what leads to it. Its code is `analysis::stack-cycle`, with one error for each
component. The cycle is the one ADR 0123 shows, the shortest from the
component's first function, which here is made of calls alone.

- **The message** has the form of ADR 0120's for the number of functions in the
  cycle: "`fact` calls itself in code the stack bound reaches, so the stack has
  no bound"; "`even` and `odd` call each other in code the stack bound reaches,
  so the stack has no bound"; for three or more, "`a`, `b` and `c` call each
  other in a cycle in code the stack bound reaches, so the stack has no bound".
- **The labels** are on the calls of the cycle.
- **The note** has two lines: the cycle, "the cycle: `fact` → `fact`", and how
  it is reached, in the form of `analysis::missing-stack`, "the stack bound
  reaches `fact` through `_start` → `main` → `jump` → `fact`". The function it
  names is the first of the cycle, and the path is the shortest one from a
  part's start, as for `analysis::missing-stack`.
- **No chain of instances.** `analysis::recursion` (ADR 0120) carries the chain
  of an instance it names; this error, like the other diagnostics of the stack
  bound, carries none, and its note is those two lines. The names it prints are
  still those of the instances.
- **A help:** "a function that runs on the target may not reach itself, so that
  its stack has a bound; write the recursion as a loop, or keep the running
  program from reaching it, through `sym` or any other way". It is one text for
  every such cycle, though for a recursion of the panic function itself, which
  the running program always reaches, only the loop helps.

### The cycle shown beside a `sym` operand

For a component that is not a cycle of calls, ADR 0123 shows "the shortest
cycle from the component's first body". That cycle may be made of calls alone,
which this ADR allows when nothing reaches them. In this program, on riscv32:

```
fn fact(n: u32) -> u32 {
    if n == 0 {
        1
    } else if n == 1000 {
        unsafe { tramp() };
        0
    } else {
        fact(n - 1)
    }
}
#[naked]
#[stack(0)]
fn tramp() { asm("j {}", sym fact, options(noreturn)); }
const G: u32 = if false { fact(5) } else { 1 };
```

the component is `fact` and `tramp`, and the shortest cycle from `fact` is its
call of itself: the error shows `fact` → `fact` with one label, on
`fact(n - 1)`, and neither `tramp` nor the `sym`. Without the `sym`, that call
would be accepted: the error would point at code that is not its cause.

So for a component that is not a cycle of calls, the cycle shown **goes through
an edge that is not a call**:

- **The edge** is the first one between two functions of the component that is
  not a `Statement::Call`: the functions in MIR's order, and the edges of each
  in ADR 0123's order. It is a `sym` operand ("The rule").
- **The cycle** is the shortest one that holds that edge: the edge, then the
  shortest path from the function it names back to the function that holds it,
  through functions of the component only, found breadth first with the edges
  of each function in order. The path is empty when the two are one function.
- **It is written from its first function in MIR's order**, as the other cycles
  of ADRs 0120 and 0123 are: the names in the message, the labels and the note
  start there.

Here the edge is the `sym` in `tramp`, the cycle is `fact` → `tramp` → `fact`,
and the error is "`fact` and `tramp` reach each other through assembly, so the
stack has no bound", with a label on the call of `tramp` and one on the `sym`.
A component that holds one cycle only reports as ADR 0123 says.

Apart from which cycle is shown, ADR 0123's error stays as it is: its forms of
message, its labels, its note, and no help.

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
  - the program of "The cycle shown beside a `sym` operand", whose component no
    part reaches and whose first function also calls itself:
    `analysis::stack-cycle`, "`fact` and `tramp` reach each other through
    assembly, so the stack has no bound", a label on the call of `tramp` and
    one on the `sym`, none on `fact(n - 1)`, and the note "the cycle: `fact` →
    `tramp` → `fact`";
  - the program of "The rule" in which a constant reaches the panic function,
    which calls itself: `analysis::stack-cycle`, "`on_panic` calls itself in
    code the stack bound reaches, so the stack has no bound", the note "the
    cycle: `on_panic` → `on_panic`" and "the stack bound reaches `on_panic`
    through `on_panic`", the help, and no total;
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

- A cycle of calls that no part reaches, which ADR 0120 lets pass for compile
  time, no longer stops a build, so ADR 0149's promise, that a function only
  requirements call may recurse, holds past `--emit=mir`. The other errors of a
  build stay, and such a program may still meet them. The bound rejects a cycle
  that a part reaches and one with a `sym` operand among its edges, though
  ADR 0120 can accept both: it does not see `sym`, as in the program of "The
  cycle shown beside a `sym` operand", and it no longer counts the panic
  function as a root once compile time reaches it ("The rule"). And code
  generation still refuses a function that LLVM made, whose frame the bound
  cannot place (ADR 0123).
- **No program that builds today is rejected**: the change removes errors,
  rewords the one of a reached cycle of calls, and, among functions with a `sym`
  operand between them, may show another cycle than today, so another message
  and other labels.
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
the user to correct when accepting it. The four after them are about the cycle
shown beside a `sym` operand; which edge it goes through and which function it
is written from are choices for the user to correct too.

- **ADR 0123's message for a reached cycle of calls too** ("reaches itself
  through assembly") — nothing new to write, but the cycle shown is of calls
  alone, so no `sym` is in its labels, and the program may write none that
  leads to it. The note of the new message says how the bound reaches it, which
  the old one does not.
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
  one condition, but what ADRs 0120 and 0149 allow is a recursion that compile
  time runs, and compile time runs no assembly: it never follows a `sym`
  operand, so no recursion it runs needs one. ADR 0120 does not see `sym`, so
  it accepts a program with such a cycle, and leaves the cycle to ADR 0123,
  which reports it whether or not something reaches it.
- **ADR 0123's cycle, the shortest from the component's first function**, beside
  a `sym` operand too — nothing to change, but it may show calls alone, which on
  their own may be accepted, and no `sym`.
- **That cycle, with one more label on a `sym` operand** — the `sym` is then in
  sight, but the labels and the note no longer describe one cycle.
- **The shortest of the cycles through any `sym` operand of the component** —
  the report may be shorter, but it takes a search for each `sym` and a rule
  for cycles of one length. The first edge needs neither.
- **Writing the new cycle from the function that holds the `sym`** — the note
  would start at the cause, but every other cycle of ADRs 0120 and 0123 starts
  at its first function in the program, and writing it so keeps the report of a
  component that holds one cycle only as it is.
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
