# 0152. `for` over integer ranges

- Status: Accepted
- Date: 2026-12-09
- Amends: 0108 ("Grammar": a range also stands in the head of a `for`)

## Context

M7 is about loops that end (roadmap, "M7 steps"). Today a counting loop is a
`while` over a variable the program declares and steps itself:

```
let mut i: u32 = start;
while i < count(...) {
    ...
    i = i + 1;
}
```

Nothing in it says that the loop ends. The body may assign `i`; `count(...)`
runs again before every test and may give another value each time; a
`continue` before the last line skips the step and the loop never ends; and
`i <= MAX` with `i = i + 1` wraps (ADR 0007) and never ends either. A reader
has to check all of it, and so would the proof of M7.3.

The roadmap fixes for M7.1: `for i in a..b` over integer ranges, with no
general iterators; the bounds evaluated once; `i` not assignable in the body,
so that the loop always ends. It leaves open the type of `i` and of the bounds
(with no inference, ADR 0008), whether a range may be inclusive, and whether
`for` at compile time counts against the evaluator's limits as `while` does.
These were settled with the user on 2026-12-09.

## Decision

### The form

```
for NAME: TYPE in START..END {
    BODY
}
```

- `for` is a keyword. `in` stays a word recognized only in its place, as it is
  in a memory map and in `asm`, and is a name elsewhere.
- `NAME` is an identifier, never `_` (as `let _` is `parser::unexpected-token`).
- `: TYPE` is required, as on every `let` (ADR 0008). Without it the parser
  reports `parser::unexpected-token` at `in`, with a help that shows
  `for i: u32 in a..b`.
- `START..END`: both bounds are required. `..` binds more loosely than every
  operator and `as`, as in an index (ADR 0108): `for i: u32 in a + 1..n as u32`
  is `(a + 1)..(n as u32)`. Both bounds are parsed as the condition of a
  `while` is: a struct literal in either needs parentheses, so that
  `for i: u32 in n {` reads `{` as the body and gets the help below, not a
  struct literal `n { ... }`.
- The range is **half-open**: `START..END` runs from `START` up to but not
  including `END`. `..=` is `parser::unexpected-token`, with a help: "a range
  in a `for` is half-open; write `a..b + 1` to include `b`, or a `while` loop
  to reach the largest value of the type". A missing bound (`a..`, `..b`, `..`)
  is `parser::unexpected-token` too.
- Anything after `in` that is not a range, such as `for x: u8 in s {` or
  `for i: u32 in n {`, is `parser::unexpected-token` at the token where `..`
  was expected, with a help: "a `for` takes a range, `a..b`; to walk a slice
  `s`, write `for i: usize in 0..len(s)`". A second `..`, as in `a..b..c`, is
  `parser::unexpected-token` at it.
- `NAME` is in scope in the body only: `START` and `END` see the names around
  the `for`, so in `for n: u32 in 0..n` the bound is the outer `n`.
- A `for` may carry a label, `'outer: for ...` (ADR 0153).
- It is a block-like expression of type `()`, as `while` is: it may stand as a
  statement without `;`.

### Types

- `TYPE` is an integer type: `u8`, `u16`, `u32`, `u64`, `usize`, `i8`, `i16`,
  `i32`, `i64` or `isize`. Any other type is `ty::for-variable-type`, at the
  type. In a generic function the check is made in each instance, as the rest
  of its body is checked.
- `START` and `END` are each checked against `TYPE`, bidirectionally: a literal
  takes `TYPE`, and a value of another type is `ty::mismatched-types`, with no
  conversion. `for i: u8 in 0..300` is `ty::literal-out-of-range`.

### Meaning

A `for` means exactly this block, where `next` and `end` are variables no code
can name:

```
{
    let mut next: TYPE = START;
    let end: TYPE = END;
    while next < end {
        let NAME: TYPE = next;
        next = next + 1;
        BODY
    }
}
```

with `<` signed or unsigned as `TYPE` is. So:

- `START` and then `END` are evaluated once, in that order (ADR 0018), before
  the first iteration. When `START >= END` the body never runs.
- The step comes before the body, so `continue` goes on with the next value,
  and no path through the body skips it.
- `next < end <= MAX` before the step, so `next + 1` never wraps: the loop runs
  `END - START` times, when that is positive, unless the body leaves it with
  `break`, `return` or `?`, or never reaches its end.
- `NAME` is a variable without `mut`, a new one in each iteration, as a `let`
  at the top of the body is. Assigning it is `ty::assign-immutable`; `&mut NAME`
  is `ty::mut-borrow-of-immutable` and `&raw mut NAME`
  `ty::address-of-immutable`. Its value can be copied, borrowed with `&` for
  the iteration, and shadowed by a `let` of the body. The bounds cannot be
  changed through it: `end` holds a copy of `END`.
- `break` leaves the loop; `break value` is `resolve::break-value-in-for`, a
  code of its own beside `resolve::break-value-in-while`, as a `for` has no
  value. An unlabelled `break` or `continue` in a `for` names the `for` when it
  is the innermost loop.

### Checks on known values

- `NAME` is never a value known at compile time (ADR 0032), even when both
  bounds are known: it has a value of its own in each iteration.
- The body of a `for` whose bounds are both known, with `START >= END`, is not
  checked by the rules on known values (`ty::division-by-zero`,
  `ty::index-out-of-bounds` and the rest), as the body of a `while` whose
  condition is known `false` is not; type checking still covers it.

### Compile time

The evaluator runs a `for` as the MIR of the block above, so each of its
statements and terminators counts against the step limit, as those of a
`while` do (`eval::step-limit`). There is no exception for a loop that is known
to end: `for i: u64 in 0..1 << 40` ends, and is still stopped by the limit.

### Where it is built

The parser gives a `for` node of its own, and so does HIR, with `NAME` as a
local of the body; type checking checks it there. MIR building lowers it to
the blocks of the `while` above, with `next` and `end` as locals of the
function that no name reaches. MIR has no new construct, so validation,
analyses, the evaluator and codegen see an ordinary loop. Every walk over HIR
expressions that has a case for `while` gets one for `for`, with `NAME` among
the locals the body declares; inside a `comptime` operand a `break` or
`continue` to a `for` there, and a read of `NAME`, are as they are for a
`while` and a `let`.

### What 0108 said

ADR 0108, "Grammar", says that a range exists only inside `[ ]`. It now also
stands between `in` and the body of a `for`. A range is still no expression:
`a..b` alone has no value and no type, and cannot be stored or passed.

## Consequences

- A counting loop is one line, and its end follows from its form: the bounds
  are fixed, the variable is not written, and the step cannot be skipped or
  wrap. Most counting loops will need no variant (M7.2).
- M7.3's proof meets a `for` as MIR whose counter is assigned in one place,
  with a fixed bound; the shape is the one it is built to recognize.
- A loop down to `0`, by a step other than `1`, or up to the largest value of
  its type, is still a `while`: `for k: u32 in 0..n { let i: u32 = n - 1 - k; }`
  counts down, and a range that includes `MAX` cannot be written. Each would
  be an ADR of its own, if wanted.
- An index by `NAME` stays checked at run time even when the bounds show it
  in range: `for i: usize in 0..4 { a[i] }` on `[u8; 4]` keeps its check. Removing
  it would be a proof like M7.3's, on another kind of check.
- `for` is a keyword: an identifier `for` stops compiling, and `erebos svd`
  renames a register or field named `for` as it renames every keyword.
- Two more codes: `ty::for-variable-type` and `resolve::break-value-in-for`,
  each with a snippet in `tests/rejected.rs` (ADR 0069).

## Alternatives considered

- **The type from the bounds, `for i in a..b`** — a literal takes the type of
  the other bound, so `for i in 0..n` with `n: u32` reads well; but `for i in
  0..10` has no type at all and needs `0 as u32`, and `NAME` would be the only
  variable whose type is not written where it is declared (ADR 0008).
- **An inclusive range `a..=b` too** — `a..=MAX` cannot step past the last
  value without wrapping, so the loop needs a test before the step and a
  different shape from the half-open one, and the proof of M7.3 two cases. A
  half-open range is how ADR 0108 reads `..` too; the bit fields' `..=` names a
  last bit, not a count.
- **General iterators, `for x in slice`** — need a protocol of next values,
  and with it traits or a fixed list of things to iterate; agreed out of M7
  (roadmap). `for i: usize in 0..len(s) { s[i] }` covers a slice.
- **The step after the body, as C's `for` does** — `continue` then needs to
  reach the step from every point of the body, and the variable holds `END`
  after the last iteration, where `END == MAX + 1` cannot be held.
- **The bounds evaluated before every test** — the loop's length could then
  change while it runs, which is what the form exists to rule out.
- **A `for` lowered to a `while` in HIR** — HIR would invent locals and
  expressions with no source of their own, and diagnostics in them (a bound of
  the wrong type) would read as errors in code nobody wrote. A node of its own
  costs a case in every walk over HIR expressions (the declared locals, the
  checks of a `comptime` operand, linearity, `unsafe`, the dumps) and in MIR
  building, and nothing after MIR.
- **No step limit for a `for` at compile time** — the loop ends, but it may run
  `2^64` times, and the limit exists so that compile time ends.
