# 0155. Loop variants proved

- Status: Accepted
- Date: 2026-12-10
- Amends: 0093 (the result of an analysis may remove checks from MIR), 0095
  (the rule V1; the validator also runs after checks are removed)

## Context

A loop with a variant (ADR 0154) compares its variant, at the start of every
iteration but the first, with the one of the iteration before, and calls the
panic function when it is not smaller. Most variants can be seen to decrease by
reading the loop:

```
while t > 0 decreases t { ..; t -= 1; }
while i < len(s) decreases len(s) - i { ..; i += 1; }
while n > 0 decreases n { ..; n /= 10; }
```

The roadmap gives M7.3 an analysis over MIR (ADR 0093) that proves what it can
and removes those checks; the others stay. It leaves open what the proof knows,
whether it runs at `-O0`, and whether the compiler reports what stayed
(ADR 0156). These were settled with the user on 2026-12-10.

Since a counting loop is a `for` (ADR 0152), the loops left to a variant are
mostly countdowns and timeouts, loops that step by more than one, loops that
divide, and binary searches. Those are the ones worth proving.

A wrong proof is worse than none: it removes a check that would have failed,
and the loop hangs in silence, which is what a variant exists to prevent. So the
proof is a short list of rules, each with its argument below, and no general
solver.

What the proof can rely on:

- MIR is the same at every optimization level (ADR 0093).
- ADR 0154 gives one anchor: a variant's check is the only code that ends in
  `panic(loop variant did not decrease)`, and the code around it has one shape.
- No interrupt handler and no other function can change a local whose address
  its function never takes.

In this ADR, the **function** is the MIR body that holds the loop, and the **loop
body** is the block of code between the loop's braces.

## Decision

### What a proof does

A check is **proved** when no iteration can fail it. A proved check is removed
from the program, at `-O0` and at `-O` alike. Nothing else depends on the proof:

- A program means the same with its proved checks as without them.
- No program is accepted or rejected by the proof. A variant that the proof
  would show to never decrease is no error: its check stays, and fails at run
  time if a second iteration starts. So a later compiler may prove more without
  breaking a program.
- Code run at compile time keeps every check: the evaluator runs the MIR as it
  was built, and its step count (`eval::step-limit`) does not change.
- Which checks are proved is no part of the language. ADR 0156 reports it.

### Where it runs

In the driver, on the MIR of the whole program, after `analysis::check` passed
and before `leave_out`:

1. `analysis::variants(&Mir)` looks at every function that is not `comptime` and
   gives, for each variant's check, whether it is proved. It is an analysis like
   the others: it reads only MIR. It reports no diagnostic.
2. `--emit=variants` prints its report from that result, and stops (ADR 0156).
3. `Mir::remove_checks` removes the proved ones ("Removing a check", below),
   each named by its function and its `FAILED` block.

So the errors of `analysis::check` (shared statics, recursion) are those of the
program with all its checks, and never depend on a proof. Every stage from
`mir` on is of the program without the proved checks: `--emit=mir` shows what
code generation is given, and the stack bound (ADR 0123), which measures the
code that is flashed, does not count a call of the panic function that is not
there.

### The check in MIR

ADR 0154 builds a variant as the blocks below. Their names are used in the rest
of this ADR; `first`, `last` and `now` are locals.

| Block | Holds |
|-------|-------|
| `ENTER` | ends with `first = const true; last = const 0; goto HEAD` |
| `HEAD` | where each iteration starts: the condition of a `while`, or the variant of a `loop` |
| `TEST` | ends with `now = ..; if copy first -> [true: STORE, false: COMPARE]` |
| `COMPARE` | `d = Lt(copy now, copy last); if copy d -> [true: PASSED, false: FAILED]` |
| `PASSED` | `goto STORE` |
| `FAILED` | `panic(loop variant did not decrease)` |
| `STORE` | starts with `last = copy now; first = const false`, and goes on with the loop body |

`HEAD` and `TEST` may be one block. `src/mir/` finds these blocks from each
`FAILED`, for the validator, the proof and the removal. The validator gains a
rule:

| Id | Rule |
|----|------|
| V1 | a block that ends in `panic(loop variant did not decrease)` is the `FAILED` of a check, which has the seven parts below |

1. `FAILED` is reached from one block alone, `COMPARE`, which holds one
   statement and the terminator of the table, and is itself reached from one
   block alone, `TEST`.
2. `PASSED` is reached from `COMPARE` alone, and holds only its `goto`.
3. `TEST` ends as the table says: an assignment to `now`, then the `if`.
4. `STORE` is reached from `TEST` and `PASSED` alone, and its first two
   statements are those of the table.
5. `first` and `last` are written in two places each: in `STORE`, and as the last
   two statements of one other block, `ENTER`, which ends in a `goto`; `HEAD` is
   the block it goes to.
6. No `&`, `&mut` or `&raw` takes the address of `first`, `last` or `now`.
7. Every path to `TEST`, from the start of the function or from `STORE`, goes
   through `HEAD`.

So where `TEST` is reached without going through `ENTER` since the last `STORE`,
`first` is `false` and `last` is the `now` that the last `TEST` gave `STORE`:
nothing between the two writes `now` (1 to 4), and nothing else writes `first` or
`last` (5, 6). And what holds on every path from `HEAD` to `TEST`, such as the
condition of a `while`, holds in every iteration (7). That is what the proof
relies on.

### The proof

The proof of one check follows every path that two iterations in a row can
take, and shows that the second one's variant is below the first one's.

**The region.** The blocks of the loop are those that a path from `STORE` to
`TEST` goes through without going through `ENTER`. A path that leaves them has
left the loop: it compares nothing, or comes back through `ENTER`, where the
loop starts afresh. With no such path (the loop body always leaves), no second
iteration starts and the check is proved.

**The paths.** The proof starts at `HEAD`, with nothing known of any variable,
so that what it shows holds of any two iterations in a row. It goes on to
`TEST`, where the value of `now` is `V`, the variant of the first iteration;
from there to `STORE`, through the loop body, and through `HEAD` again to `TEST`,
where the value of `now` is `V'`. The check is proved when, on every path,
`V' < V` by one of the rules D1 to D6 below; where `V` or `V'` is not known,
none applies. A path ends where it leaves the region, or at a terminator that
goes nowhere: a panic, a `return`, the end of a block that a call of type `!`
makes unreachable.

**Values.** Along a path, the proof knows the value of some locals: those whose
type is an unsigned integer or `bool` and whose address the function never
takes, inside the loop or outside it (no `&`, `&mut` or `&raw` of it). `x₀` is
the value that local `x` had where the path started. The value of an integer is
**known** when it is one of:

- a constant, or `x₀`;
- the length of the slice in a local that no block of the region writes and whose
  address the function never takes;
- the sum or the difference of two known values, which wraps (ADR 0007);
- `a / k`, or `a >> k` (which is `a / 2^k`), for a known `a` and a constant `k`,
  not 0 for the division and below the width for the shift;
- `a % b` of two known values.

A copy has the value it copies, and so has a cast between unsigned integers of
the same width. Where the whole function writes `x` in exactly one place, with a
constant, and every path to `HEAD` goes through that place, `x₀` is that
constant. Two values are **the same** when they are the same sum of constants,
`x₀`s, lengths, quotients and remainders, modulo `2^w` (`w` is the width of the
type). The value of a `bool` is known when it is a constant, a comparison of two
known values, or the `!` of one.

Anything else is unknown: a product, a cast that widens or narrows, what is read
from memory or from part of an aggregate. A statement changes the value of the
locals it writes and of no other:

- an assignment to a whole local gives it the value of what is assigned, known
  or not;
- a call makes its destination unknown, and inline assembly its outputs;
- `critical_enter` makes unknown the local in which it records the state of
  interrupts;
- the others write no local that has a value.

**Inner loops.** Some blocks of the region can reach themselves again without
going through `TEST`: those of a loop inside this one. At the start of each such
block, every local that is written in a block on a cycle with it becomes unknown.

**Bounds.** The proof also keeps, for some known values, a lower and an upper
bound. `lo(a)` and `hi(a)` are those of `a`: the constant itself for a constant,
the bound found for that value if there is one, and otherwise 0 and `2^w - 1`.
They come from the branches a path takes. Where an `if` tests a comparison of
two known values, the branch taken tells the path which of these holds:

| What holds | What it gives |
|------------|---------------|
| `a < b` | `a ≤ hi(b) - 1`; `b ≥ lo(a) + 1`; `1 ≤ b - a ≤ hi(b)` |
| `a <= b` | `a ≤ hi(b)`; `b ≥ lo(a)`; `b - a ≤ hi(b)` |
| `a != b` | `b - a ≥ 1`; `a - b ≥ 1` |
| `a == b` | nothing |

`a > b` is `b < a`, `a >= b` is `b <= a`, and where the test is `false` its
opposite holds. A branch that a constant `bool` or the bounds (a lower one above
the upper one) show to be impossible is not followed. The `if` of a check, such
as an `assert`'s or an array index's, is an `if` like any other. A `switch` (a
`match`) on a known integer `a` tells the path of each case nothing, as `a == b`,
and the path of `otherwise` that `a != b` for the value `b` of every case. Every
branch of any other `if` or `switch` is followed, and tells nothing.

**The rules.** `c`, `k` are constants.

| Id | `V'` is | and |
|----|---------|-----|
| D1 | any known value | `hi(V') < lo(V)` |
| D2 | `V - c`, with `1 ≤ c < 2^w` | `lo(V) ≥ c`, or `hi(V') < 2^w - c + lo(V)` |
| D3 | `V / k`, with `k ≥ 2` | `lo(V) ≥ 1` |
| D4 | `V - V / k - 1`, with `k ≥ 2` | `lo(V) ≥ 1` |
| D5 | `V - V / k`, with `k ≥ 2` | `lo(V) ≥ k` |
| D6 | `a % V` | |

- **D2**: if `V ≥ c`, then `V - c` does not wrap and is below `V`. If `V < c`, it
  wraps, to `V - c + 2^w`, which is at least `lo(V) - c + 2^w`; the second
  condition says that `V'` is below that, so this cannot be. It is the case of a
  step of more than 1 up to a constant: in `while i < 64 decreases 64 - i { i +=
  4; }`, the condition gives `V ≥ 1` in the first iteration and `V' ≤ 64` in the
  second.
- **D3**: `V / k ≤ V / 2 < V`. **D4**: `V / k + 1 ≤ V / 2 + 1 ≤ V`, so the
  subtraction does not wrap, and takes at least 1. **D5**: `1 ≤ V / k ≤ V`.
- **D6**: the remainder was computed, so its divisor is not 0 (ADR 0007), and a
  remainder is below its divisor.

D3 to D5 are the binary search: with `mid = lo + (hi - lo) / 2`, `hi = mid` gives
D3, `lo = mid + 1` gives D4, and `lo = mid` under `hi - lo > 1` gives D5.

**A limit.** What is known at a point of a path is whether `V` was reached yet,
`V`, the values and the bounds. Two paths that arrive at a block knowing the same
go on as one. So that what does not matter does not keep two paths apart, some of
it is forgotten at the start of each block:

- the value of a local that no path of the region from there carries, through
  assignments, into `now` at `TEST` or into what an `if` or a `switch` tests;
- once `V` is known, a bound on a value that mentions an `x₀` or a length that
  `V` does not mention. A rule that would need it does not apply: the bounds
  that matter are those of `V`, and of a `V'` made from what `V` is made of.

The proof follows every path to its end, also after one that is not proved, so
that the pairs of a block and what is known at its start are one set, whatever
the order it is found in. Past 4096 pairs the proof gives up, and the check is
not proved. The limit bounds the compiler's time, and also what would grow
without end, as the bounds do around an inner loop that tests `a < b` and then
`b < a`.

### What is proved, and what is not

Proved, for any `n`, `t`, `s`:

```
while t > 0 decreases t { t -= 1; }                       // D2
while !ready() && t > 0 decreases t { t -= 1; }           // D2
loop decreases t { if t == 0 { break; } t -= 1; }         // D2
while i < len(s) decreases len(s) - i { i += 1; }         // D2
while i < 64 decreases 64 - i { i += 4; }                 // D2
while n > 0 decreases n { n /= 10; }                      // D3
while lo < hi decreases hi - lo {                         // D3, D4
    let mid: usize = lo + (hi - lo) / 2;
    if SORTED[mid] < key { lo = mid + 1; } else { hi = mid; }
}
while b != 0 decreases b {                                // D6
    let r: u32 = a % b;
    a = b;
    b = r;
}
```

Not proved, because it can fail:

```
while i < n decreases n - i { i += 2; }     // n = 2^32 - 1: i goes from n - 1 to 0
loop decreases n - i { i += 1; }            // nothing says i < n
```

An `assert` states what the proof does not know, at the price of its own check:
`assert(i < n);` before `i += 1` proves the second.

Not proved, although it cannot fail: what needs a value that is not known (a
field of a struct, a step read from memory, `decreases n as u64` for a `u32`),
or a fact that no branch of the two iterations tests. The check stays, and the
loop still ends or calls the panic function.

### Removing a check

- `TEST` ends in `goto STORE`. `COMPARE`, `PASSED` and `FAILED`, which nothing
  reaches any more, are taken out of the function, and its other blocks
  renumbered in their order. Only terminators name blocks.
- The `core::PanicInfo` of the check, read-only data of its own (ADR 0053), is
  taken out of the program, and the other read-only data renumbered. The byte
  string that names the file stays.
- The rest stays as it is: `VARIANT` is evaluated where it is written, and
  `first`, `last` and `now` are written and never read. What `VARIANT` does
  besides giving a value, such as the check of a division or a call in a block,
  it still does. LLVM drops what nothing reads: `mem2reg`, which runs at `-O0`
  too, drops the three locals, and leaves at most the arithmetic of the variant.
- The validator runs on the result, as after every pass over MIR (ADR 0095):
  after `remove_checks`, and again after `leave_out`.

## Consequences

- A loop whose check is proved has no compare, no branch and no call of the panic
  function for it, at either level. At `-O` it costs what the loop without a
  variant does; at `-O0` the arithmetic of the variant may stay.
- The proof can be wrong only by a bug of the compiler, and that bug removes a
  check in silence. A test guards it: loops generated over `u8` variables, of
  which those reported as proved are run by a model of the loop from every
  starting value, two iterations each, looking for one that does not decrease.
- `--emit=mir` no longer shows the MIR as it was built for a loop whose check is
  proved. Tests of ADR 0154's blocks use loops that stay checked.
- The stack bound of a program may fall with its checks, as a function that
  loses its last check no longer reaches the panic function.
- Pre- and postconditions (roadmap, tier 1) want the same kind of proof. They
  would start from the values and bounds here, with rules of their own.
- A value read from a field (`self.at`) is not followed, so loops over a cursor
  behind a `&mut` keep their checks.

## Alternatives considered

- **Only steps by a constant** — the smallest proof, and all the roadmap asks,
  but it proves the loops that could mostly be a `for`, and leaves the ones that
  could not.
- **Removing proved checks only at `-O`** — `-O0` would keep every check as a
  guard against a bug of the proof, but the two levels would then differ in
  their checks, and a bug would show only in the code that is flashed. The
  evaluator and the generated loops guard it without that.
- **An error for a variant shown to never decrease** — catches `decreases n` with
  `n` never assigned without running it, as `ty::known-variant` does for a
  constant. But what is an error would then depend on how much the proof sees,
  which ADR 0032 already refused ("any expression whose value the optimizer can
  find"), and a better proof would break programs.
- **Leaving it to LLVM** — at `-O` it removes some of these checks by itself.
  At `-O0` it removes none, it does not say which, and changes with its version.
- **An SMT solver** (as Dafny and SPARK use) — proves far more, but it is a
  dependency larger than the compiler, its answers change with its version and a
  time limit, and a reader cannot redo them.
- **Joining the paths at each block** into ranges of values — no limit on paths
  would be needed, but the two branches of a binary search (`lo = mid + 1` or
  `hi = mid`) have no common value, and it would not be proved.
- **A marker in MIR for each variant**, filled in by MIR building — nothing would
  have to recognize the blocks, but the marker could disagree with the code, and
  the check that it does not is the same recognition.
- **The proof as an analysis of one body** (ADR 0099), before evaluation — the
  evaluator would then run without the proved checks, and could no longer show
  that the proof is wrong.
