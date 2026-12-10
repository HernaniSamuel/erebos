# 0156. The report of loop variants: `--emit=variants`

- Status: Accepted
- Date: 2026-12-10

## Context

ADR 0155 removes the checks of the loop variants it proves. Nothing in the
program or in a build shows which: a proved loop and a checked one look the
same, and the proof reports no diagnostic. Someone who wants a loop to cost
nothing, or who wants to know which loops of a program can still call the panic
function, has to look for `panic(loop variant did not decrease)` in
`--emit=mir`.

The roadmap left open whether the compiler reports which checks stayed, as the
stack bound reports its parts (`--emit=stack`, ADR 0123). It was settled with
the user on 2026-12-10: a list, with the reason a check stays.

## Decision

A new stage, `--emit=variants`, prints one line for each loop variant of the
program:

```console
$ erebos build main.ers --emit=variants
main.ers:12:21: search: proved
main.ers:31:17: step: checked: not shown to decrease
drain.ers:8:20: drain.run: checked: the variant's value is not known
```

- A line gives the file, the line and the column of the word `decreases`, as the
  panic function is told them (the column counted in bytes from 1, ADR 0053),
  whether the check is removed or not; the function, by its symbol, as
  `--emit=mir` writes it; and the verdict.
- A line is for a check that MIR has in a body that is not `comptime`. A
  generic function has a line for each of its instances (ADR 0126); a variant in
  a `comptime` expression, or in code that MIR building finds unreachable, has
  none. `core` is left out, as in the other dumps (ADR 0052).
- The lines are in the order of the bodies in MIR, then of the spans of the
  words `decreases`. A program without variants prints nothing.
- The verdicts:

  | Verdict | Meaning (ADR 0155) |
  |---------|--------------------|
  | `proved` | the check is removed |
  | `checked: too many paths` | the proof reached its limit |
  | `checked: the variant's value is not known` | on some path, `V`, the variant of the first of the two iterations, is not a known value: it calls a function, reads memory, or uses arithmetic the proof does not follow |
  | `checked: not shown to decrease` | on some path, no rule shows that `V'`, the variant of the second, is below `V`, also because `V'` is not known, as after a step read from memory: the loop may be wrong, or right for a reason the proof does not see |

  When more than one holds, the first of the table is printed: past its limit,
  the proof does not know whether the others hold.
- The stage runs after the analyses of the whole program, as `--emit=mir` does,
  and fails with their diagnostics. It needs no `memory` block. `-O` and
  `--target` change nothing in it but what they change in MIR.
- `erebos build` itself stays silent: a check that stays is no fault, and the
  compiler has no warnings.

## Consequences

- The verdict of a loop can be tested: the snapshot tests of ADR 0155 are of
  this stage.
- The verdicts are text for people; they may change with the proof.

## Alternatives considered

- **No report** — `--emit=mir` has the answer, for a reader of MIR.
- **The verdict without a reason** — fewer words to keep, but the first question
  of who reads `checked` is why.
- **The path that fails, with the values the proof found** — more help, but it
  shows the proof's inner terms, and a source location for a path needs more than
  MIR keeps. Left until someone misses it.
- **A note in every build** — most checks that stay are meant to, and the notes
  would be warnings under another name (roadmap, "Deferred ideas").
- **A way to demand a proof** (`#[proved]` on a loop, an error when it is not) —
  the proof would then decide which programs compile, which ADR 0155 rules out.
