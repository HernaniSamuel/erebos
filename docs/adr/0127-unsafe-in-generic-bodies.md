# 0127. `unsafe` in generic bodies

- Status: Accepted; amended by 0143 (a block with code that no instance checks is not unused)
- Date: 2026-11-17
- Amends: 0119 (an `unsafe` block of a generic function is used when one of
  its instances uses it)

## Context

ADR 0119 checks `unsafe` in type checking, after a body is typed
(`src/ty/unsafety.rs`): each unsafe operation marks the innermost `unsafe`
block around it used, or is `ty::unsafe-required`, and every block left
unused is `ty::unused-unsafe`, so that every `unsafe` in a program marks
something real. Its Consequences leave two questions to M6: whether a block is
`ty::unused-unsafe` only when no instantiation uses it, and whether a
function's `unsafe` can depend on a `comptime` parameter.

A generic body is typed per instance (ADR 0126), and whether an operation is
unsafe can depend on a type argument:

```
fn first(comptime P: type, p: P) -> u8 {
    unsafe { *p }       // unsafe for P = *const u8, safe for P = &u8
}
```

## Decision

- **Operations are found per instance.** The pass of ADR 0119 runs on each
  instance's typed body. An unsafe operation outside an `unsafe` block is
  `ty::unsafe-required` in the instance that has it, reported as ADR 0126
  reports what an instance finds (in the generic body, with the chain of
  instantiations, once for identical reports).
- **A block of a generic function is used when one instance uses it.** The
  instances' uses are joined, and a block of a generic function that no
  checked instance uses is `ty::unused-unsafe`, once, at its `unsafe` keyword,
  with no note of an instance. It is reported after every instance has been
  checked, when the uses are known; a generic function with no instance has
  no checked body and reports nothing (ADR 0028). In a non-generic function
  nothing changes.
- **An `unsafe fn` is so in every instance.** `unsafe` is written on the
  declaration, never computed: a call to any instance of a generic `unsafe fn`
  is unsafe operation 5, and no form makes a function's `unsafe` depend on a
  `comptime` parameter.

In `first` above, `first(*const u8, p)` uses the block, so `first(&u8, r)` in
the same program is accepted; a program whose only instance is `first(&u8, r)`
gets `ty::unused-unsafe`.

## Consequences

- A generic function may hold an `unsafe` block that only some instances need,
  and every block still marks an operation that some instance of the program
  performs.
- Whether a block is reported depends on which instances the program makes: a
  library's block can be reported in a program that only uses the safe
  instances. The fix is in that program's choice of type, or a block that only
  wraps what is unsafe in every instance.
- The `ty::unused-unsafe` of generic functions comes last in the work of type
  checking; the diagnostics are sorted by position (ADR 0028), so the output
  does not show it.
- `tests/rejected.rs` (ADR 0069) removes the `unsafe` of every outer block of
  the e2e programs and expects `ty::unsafe-required`; a block of a generic
  function is used in some instance, so the removal is rejected there too.

## Alternatives considered

- **`ty::unused-unsafe` per instance** — every instance that does not use a
  block is an error, which forbids writing one function over raw pointers and
  references.
- **No `ty::unused-unsafe` in generic bodies** — simpler, but a useless
  `unsafe` passes unseen, against ADR 0119's reason for the error.
- **A function's `unsafe` computed from a `comptime` argument**
  (`unsafe(is_pointer(P)) fn`) — the signature of a function would depend on
  evaluation, and a reader of a call could not tell whether it is unsafe; no
  program of the tests needs it.
