# 0135. `comptime` expressions in run-time bodies exempt nothing from ADR 0120

- Status: Accepted
- Date: 2026-11-18

It settles the question ADR 0120 and 0126 left to M6 by keeping what they
decide, so it amends no ADR.

## Context

ADR 0120 forbids recursion in code that runs on the target: every function
compiled for the target is a root of its call graph, and a cycle among them is
`analysis::recursion`. A function only compile-time bodies reach (a constant's
initializer, a `comptime` block at module level, and since ADR 0126 a type
function and its instances) is compile-time only and may recurse.

A `comptime` expression, an argument of a `comptime` parameter and an array
length are evaluated at compile time even when written inside a body compiled
for the target. ADR 0126 says they exempt nothing: a function that only such
expressions call is still a root if it is compiled for the target, and may not
recurse. It records, as the user decided on 2026-11-16, that M6 may reopen
the question, and the roadmap assigns it to M6.2.

## Decision

**They still exempt nothing.** Whether a function is compile-time only is a
property of the bodies that call it, not of the expressions the calls are
written in: a function called from a `comptime` expression inside `main` is
compiled for the target, as every non-generic function and every instance is
(ADR 0028, 0126), so it is a root and may not recurse.

Reasons:

- A function compiled for the target is in the executable whether or not the
  target calls it; ADR 0120's guarantee is about what the executable could run,
  and ADR 0123's stack bound covers it as a root.
- Nothing in M6.2 needs the exemption: the conditions of `#[copy(..)]` (ADR
  0131) and the bodies of type functions are compile-time bodies already, and
  their callees are compile-time only when nothing else calls them.
- A recursive computation at compile time remains possible: in a constant's
  initializer or a type function, called from the `comptime` expression.

## Consequences

- No change to the compiler or to ADR 0120 and 0126; the question of ADR
  0126's "Calls" section is closed.
- A `comptime` expression that needs a recursive helper calls it through a
  constant or a type function.

## Alternatives considered

- **Exempt what only `comptime` expressions, `comptime` arguments and lengths
  call** — lets a helper recurse when only compile-time code uses it, but the
  helper is still compiled for the target, so the executable would hold a
  recursive function the stack bound must then leave out; and the call graph
  would need to tell the sites apart inside one body.
- **Exempt, and compile such functions only for the evaluator** — a rule about
  reachability that ADR 0126 rejected for instances.
