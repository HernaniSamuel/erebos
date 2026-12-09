# 0142. Instances past the depth, and the members of their types

- Status: Accepted; amended by 0151 (one report for the instances past a signature past the limit)
- Date: 2026-11-24
- Amends: 0126 (which instances past the depth are reported), 0129 (the members
  of a type whose instance is held are computed when something needs them)

## Context

ADR 0126 holds an instance whose provisional depth is over 64: the loop over
instances does not check it, and releases it when a shorter path to it is
found. The provisional depth depends on the order in which the compiler meets
the instances; the final verdict does not, because holding only delays.

Two refusals do not only delay. Where something needs the members of a made
type whose instance is held, or its condition of `#[copy]`, they are not
computed and the one that asked has a failed value, silently (ADR 0129 as built
in M6.2). The failed value is remembered. If the instance is released later,
nothing asks again: the field of a made struct, or a computed type, stays
`{error}` without a report, and could reach MIR. No program was found that
does this, because a chain through one maker is endless; a finite chain through
more than 64 generic makers, entered first at its far end, would
(`docs/open-findings.md`), and M6.4b's `if comptime` makes finite chains through
one maker.

The refusals exist to stop an endless chain of types, each naming the next.
ADR 0141 stops the same chains by their height, whatever the order.

Also, ADR 0126 reports every instance still held at the end. An endless chain
that evaluations force (`comptime f(N + 1)`) makes instances as far as
ADR 0141's limit, so about 190 instances would be reported for one mistake.

## Decision

- **Holding only delays.** A held instance is not checked by the loop over
  instances, and the loop does not compute the members of the types that it
  makes, until it is released. Nothing else asks whether an instance is held:
  the members of a made type and the condition of its `#[copy]` are computed
  when something needs them, whether the instance is held or not, as a body is
  (ADR 0126). What ends an endless chain is ADR 0141's limit. No failed value
  is remembered for an instance that may be released.
- **Only the first instance past the depth is reported.** An instance still
  held when nothing is left to check is `ty::instantiation-depth` if no
  instance before it on its chain is. An instance that is made past one that is
  reported is not reported itself. Which instances these are does not depend on
  the order: depth and chain do not (ADR 0126). A signature (ADR 0136) on the
  chain is never reported, so an instance made by a signature past the limit is
  the one reported.

The instances that are not reported are not checked by the loop, as before;
those that an evaluation forced keep their own diagnostics.

### Conformance tests

- **order** (with ADR 0141's): a finite chain of 70 generic makers, each naming
  the next by a pointer, entered at its far end by one constant and near its
  middle by another, in both orders: accepted, and the same output, with the
  types of the fields intact in `--emit=typeck`. The same chain by value, and
  through a length (140 evaluations): accepted in both orders. Each of the three
  without the second constant: rejected in both orders, with the same output.
- **ui (typeck):** the endless chains of `typeck_made_types_chains.ers` and
  its siblings report one diagnostic each (the snapshots change); an endless
  chain through an evaluation reports one instance, not 190; two separate
  chains, two reports; an instance past a signature past the limit.

## Consequences

- The members and the copy of a type never fail because of where the compiler
  met its instance first. The finding "a type refused because its instance is
  held stays failed" is closed at its cause.
- An endless chain of types makes more instances than before until ADR 0141
  stops it, about 256 through a pointer instead of 65. They are in the count of
  10,000 (ADR 0126).
- A mistake gives one `ty::instantiation-depth`, where several were given
  before.

## Alternatives considered

- **A note of what a held refusal failed**, read when the instance is released
  to compute it again — what the finding proposed; the values that depended on
  the failed one must be found and undone too.
- **Starting the checks again from nothing** with the depths already found —
  nothing stale can remain, but the whole program is checked twice for a case
  no program has.
- **Reporting every instance past the depth** — 190 reports for one mistake.
