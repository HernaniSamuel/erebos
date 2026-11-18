# 0128. Depth of the types built at compile time

- Status: Accepted; amended by 0129 (the depth of a made type), 0133 (a limit on the size of a type)
- Date: 2026-11-18
- Amends: 0125 (a type made at compile time nests at most 64 levels). ADR
  0125's status line and the index say "amended by 0128"; no other ADR
  changes.

## Context

`hir::Ty` is a `Copy` tree whose parts are leaked references (`Ptr`, `Ref`,
`Array`, `Slice`), and an `Option(T)` or `Result(T, E)` normalizes to an enum
instance whose arguments are kept in a table (`Queries::instances`). Every walk
over a type is a Rust recursion on the compiler's own stack: `is_normal`,
`Queries::normalize`, the derived `PartialEq` that `Queries::type_value` uses
to number a type (ADR 0125), layout, `Display`. Nothing bounds how deep a type
is, so a deep one overflows the stack of the compiler instead of being a
diagnostic, against the rule that a user error is never a panic.

Types written in source and types built at compile time reach the stack
differently. **This ADR covers only the second.** A type function can build an
ever deeper type in a loop: `tests/ui/eval_type_values.ers` without the
`i += 1;` of `Wrap` (`t = *const t` forever) makes one type per iteration, each
one deeper than the last. The step budget of ADR 0029 (10,000,000 steps) does
not stop it, because the stack is gone after a few thousand steps.
`tests/fuzz.rs` finds this once files are added to its corpus.

Measured with `erebos build f.ers --emit=llvm-ir` on the main thread (1 MB
stack on Windows). "Builds" is the deepest case tried that compiled; "overflows"
the shallowest that did not; the depths between were not tried. A level is one
`*const`, one parenthesis, one struct.

| Where the depth is built | Debug builds | Debug overflows | Release builds | Release overflows |
|--------------------------|--------------|-----------------|----------------|-------------------|
| `size_of(Wrap(N))`, a type function looping `N` times (evaluator, `type_value`, layout) | 500 | 1000 | 3000 | 4000 |
| `*const` N times in a type position (`static X: *const ... u8`; parser `ty`, lowering) | 250 | 300 | 1000 | 3000 |
| `*const` N times as an expression (`const T: type = *const ... u8;`, ADR 0125; parser `expr_bp`) | 60 | 70 | 300 | 500 |
| N nested parentheses, `((((1))))` (parser `expr_bp`; no type involved) | 45 | 60 | 200 | 300 |
| a chain of N structs, each holding the previous, `size_of` of the last (layout) | 500 | 1000 | 2000 | 4000 |

The release build is measured (`cargo build --release`), one run per case; it
gives the evaluator about six times, and the parser and layout three to four
times, the room of the debug build. A composite, a type written 240 levels
deep with `Wrap(256)` inside it, builds in the debug build.

Each existing limit of the compiler is an error with a code and the number in
its message: `eval::step-limit` (10,000,000 steps), `eval::call-depth` (256
calls; ADR 0029), `ty::instantiation-depth` (64 calls) and
`ty::too-many-instances` (10,000 instances; ADR 0126). None fits: the step
limit says the evaluation did not finish and does not fire before the stack
runs out; the others count calls and instances.

## Decision

- **The limit is 64 levels,** one constant `MAX_TYPE_DEPTH` in `src/ty/types.rs`
  (next to `MadeTypeFailure`, which `query` already names), and the message is
  formatted from it. A type made at compile time nests at most 64 levels.
- **Depth counts constructors on the longest path.**
  - Leaves are 0: the integer types, `bool`, `()`, `type`, `!`, structs,
    bit-field structs, enums that are declared, and peripheral types. A named
    type is a leaf whatever it holds: the type of its fields is its own
    definition's business (a struct that holds itself is `ty::cycle`, ADR 0028),
    so a struct holding a 64-level pointer is a leaf again for the types made
    of it.
  - `*const T`, `*mut T`, `&T`, `&mut T`, `[T; N]` and `[T]` are 1 plus the
    depth of `T`.
  - `Option(T)` is 1 plus the depth of `T`, and `Result(T, E)` 1 plus the
    larger of the depths of `T` and `E`. They count **deliberately**, though
    they normalize to an enum instance, a leaf of the `hir::Ty` tree: the
    walks that recurse on them (layout of the payload, the instance's argument
    table, `Display`) go as deep as the arguments do, so `Option(Option(...))`
    nested 1000 times is as deep as a pointer nested 1000 times.
  - This is the specification of the number stored for a type: it equals the
    structural depth above, counting an `Option` or `Result` instance by its
    arguments, and it is the same whichever way the type was made, since two
    ways to the same type reach the same number. `*const *const u8` is 2.
- **Where it is checked.** In `Queries::make_type`, the one function that makes
  a type of types at compile time. It has two callers, and both are covered
  without a check of their own:
  - the evaluator, `Rvalue::MakeType`, for a type whose operands are known only
    when the body runs: a loop, a variable of a type function, a call
    (`Wrap(..)`, `Result(Wrap(..), ..)`);
  - the MIR builder, `Builder::make_type` (`src/mir/build.rs`), which folds the
    type into a constant when every operand is one: a type name, a constant
    (`ExprKind::Const` becomes a `Const::Type`), or a `comptime T: type` of an
    instance (ADR 0126). A chain through constants takes this path.

  There is one source for the depth of a number: a vector next to
  `type_values`, filled when a number is given. `type_value` takes the depth
  from its caller: 0 for the leaves that `type_const` numbers (every
  `ExprKind::TypeValue` is a leaf), and, from `make_type`, 1 plus the greatest
  depth of the operands, read from the vector in constant time. So a number is
  given a depth once, and `make_type` never walks a type. Order of the checks in
  `make_type`: first the existing ones on the operands, in the order they have
  (`type`, then `!`, then an unsized `[T]` where a size is needed, then a failed
  one: `ty::type-in-memory`, `ty::never-in-memory`, `ty::unsized`, or silent);
  only then the depth, which when it is more than `MAX_TYPE_DEPTH` returns the
  new `MadeTypeFailure::TooDeep` **before** making the type. Depth is never
  reported for an operand that already fails otherwise.
- **The diagnostic: one code, `ty::type-depth`.** `report_made_type` reports it
  as it does the other failures of a made type (`ty::type-in-memory`,
  ADR 0125), and with the same shape: **one label, at the operation** (in the
  loop above, at `*const t`; for the builder, at the span it holds). In the
  evaluator `report_made_type` is followed by `Failure::Poisoned`, and only the
  `Failure::Error` path (`Interp::diagnostic`) adds the calls on the way,
  "while evaluating ..." and the instance, so this diagnostic does not carry
  them, as those of ADR 0125 do not; the evaluator's failure handling does not
  change. Message: ``a type nested more than 64 levels`` (the number from the
  constant). Label: ``this type is more than 64 levels deep`` (likewise): every
  number is at most 64 levels, so the type that fails is always 65 deep and
  the failure carries no depth. Help: ``a type nests to a fixed depth, which catches a type function that
  wraps a type without end, as `t = *const t` in a loop does; a struct holding
  the type is a name and starts again at 0 (ADR 0128)``. It is an error; one
  code serves both callers.
- **After the report, the type is `{error}`, silently.** The evaluator is
  poisoned (`Failure::Poisoned`): the constant or the body is not evaluated
  further, and nothing else is reported about it; the builder marks the body
  failed, as it does for the other failures. A use of the type is `{error}`,
  compatible with every type (ADR 0034, 0125), so one mistake does not cascade.
- **No change to the parser, to `normalize`, or to the step budget.** The
  parser does not name `ty` (ADR 0063) and has no constant of this ADR. A type
  that reaches `normalize` is a written type with computed parts in it; the
  computed parts are at most 64 levels, and the written part is at most as deep
  as the parser can reach before its own stack overflows (250 levels in the
  debug build for a type position, measured above), so a walk meets at most
  their sum, about 310 levels: below the 500
  that the debug build was measured to build in the evaluator, and `Wrap(256)`
  inside a 240-level written type builds. `normalize` has no span to report
  at and would report the same mistake a second time. A loop that does not
  build types still ends at `eval::step-limit`.
- **Why 64.** No program has a type nested more than six or seven levels
  (`*mut [Option(Reg); 4]` is 3), so any limit above ten is invisible to a
  program. 64 is eight times below the 500 levels that the evaluator builds in
  the debug build, the narrowest case measured for a made type, and forty-seven
  times below the 3000 of the release build; with the composite above it leaves
  a margin of 1.6 in the worst case the parser allows. The two conventions it
  matches, `ty::instantiation-depth` (64 calls) and a power of two, make it
  easy to remember. 32 would also be safe and would reject a type no program
  has; 128 would leave a margin of 1.3 in the composite case of the debug
  build (250 + 128 against 500). The release margins are measured above, for
  the evaluator walk, not for the composite.

## Not covered, and still crashing

This ADR removes the crash of a type function that builds a type without end.
It does not remove the crash on a deep type written in the source, nor any
other deep recursion of the compiler. These overflow the stack today; each has
a reproducer in the table of the Context, built as a file of repeated text:

- **A deep type written in the source,** through the type grammar
  (`static X: *const ... u8`, 300 levels in the debug build), through the
  expression grammar (`const T: type = *const ... u8;`, 70 levels, and a
  `*const (*const (...))` that reaches overflow at 37 levels, found in the
  review of this ADR), and through `Option(Option(...))` (50 levels, likewise
  found in the review). The cause is the size of the frame of `expr_bp` (about
  20 KB in the debug build) and the recursion of `ty` and `block`.
- **Nested expressions that are not types,** parentheses (60 levels in the
  debug build, 300 in the release build); blocks, calls and array literals
  were not measured and are expected to behave alike.
- **A chain of structs,** each holding the previous one, with `size_of` of the
  last (1000 in the debug build): the layout recurses.

A guard on the recursion of the parser (`expr_bp`, `ty`, `block`) with one
nesting counter and a code of the `parser::` family, and a smaller frame for
`expr_bp`, are work for a later ADR. The parser does not name `ty`, so its
limit and this one would be separate constants. The reproducers are entries of
`docs/open-findings.md` (M6.1).

## Consequences

- A type function that builds a type without end is a diagnostic and the
  compiler goes on. A type built at compile time cannot be deeper than 64
  levels; every other deep recursion in the compiler is as before.
- A made type deeper than 64 levels is rejected. None exists in the programs of
  the repository (`tests/e2e/`, `rt/`, the generated programs and the SVD
  output); the limit is one constant if a program needs more.
- `type_value` stores one number more per type; `make_type`'s depth comes from
  the operands in constant time, so the check costs nothing in a loop.
- The change touches `src/query.rs` (the vector of depths, the check),
  `src/ty/types.rs` (the constant, the failure, the diagnostic) and the call of
  `type_value` in `src/mir/build.rs` (it passes 0); the evaluator and the
  builder otherwise handle one more failure of an existing result.

## Alternatives considered

- **Charge the step budget by the depth of the type made.** It reuses
  `eval::step-limit` and needs no new code, but the stack is gone before the
  budget is: one step per level allows levels in the thousands inside
  10,000,000 steps (an estimate, not run), above the 500 levels that the debug
  build builds; charging more makes the limit a measure of time for a defect of
  size and depends on how the cost is chosen. Rejected.
- **Run the compiler in a thread with a large stack** (for example 256 MB). It
  hides the defect without removing it: the loop would still build leaked types
  up to the step budget, a limit would become a fact of the platform rather than
  a rule of the language, and past it an overflow is still a panic. It could
  be added later next to a parser guard; it does not replace a limit.
- **Check in `normalize` as well,** or at the places where the type checker
  composes types. Described under the decision: not needed while a made part is
  at most 64 and the written part is at most what the parser can reach; no
  span there.
- **The limit counted in the parser too, with a constant shared with `ty`.**
  `syntax` may name no other module (ADR 0063), and a counter that is reset by a
  parenthesis or a call, as the grammar does, does not bound the recursion of
  the expression grammar. Left to the later ADR above.
- **A limit that depends on the target or the build** (a smaller one in debug).
  The set of accepted programs would depend on how the compiler was built.
- **A limit of 32 or of 128.** Weighed under "Why 64"; both would work, the
  first with a wider margin and the second with a narrower one.
- **Make the walks iterative,** `is_normal`, `normalize`, equality, layout and
  `Display`, each with an explicit stack. A large change, and the parser's
  recursion would remain; it can come with the later ADR if wanted.
- **Count a named type by the depth of its fields.** It would make a made
  type depend on definitions it only names and give struct cycles another
  report; the walks do not recurse on a struct's fields while walking the
  type.

## Conformance tests

All are ui tests (`tests/ui/`, snapshot under `tests/snapshots/`), run by
`cargo test` with the others; the limit is compile-time only, so no run on QEMU
and no `-O` run is needed. Each rejected file has several constants that fail
alone, one diagnostic each.

- `tests/ui/eval_type_depth.ers`: the fuzz-found input, `eval_type_values.ers`
  without the `i += 1;` of `Wrap`. Snapshot: one `ty::type-depth`, at
  `*const t`, with that one label and no call chain (see the diagnostic), the
  evaluator's path (`Rvalue::MakeType`). `tests/fuzz.rs` needs no edit: its
  corpus is all of `tests/ui` and `tests/e2e`, so the new files join it.
- `tests/ui/eval_type_depth_edge.ers` (accepted, so its snapshot is that of the
  default `llvm-ir` stage of an empty program, small; the claim is that it
  compiles):
  - `Wrap(64)` through the evaluator, `size_of` asserted in a `comptime` block;
  - `Result(Wrap(63), u8)` and `Result(u8, Wrap(63))`, 64 by either argument;
  - a mixed type of 62 levels, `[Option(&mut Wrap(59)); 2]` (59 + `&mut`,
    `Option`, array = 62), and one of exactly 64, `[Option(&mut Wrap(61)); 2]`;
  - a chain through constants, `const A: type = *const x20 u8;`
    `const B: type = *const x20 A;` `const C: type = *const x20 B;` (60);
  - a generic function `fn Up(comptime T: type) -> type { *const T }` called
    with `Wrap(63)`, an instance whose `T` is 63 levels and whose body makes 64
    (the builder's folding path, `T` being a constant of the instance); the
    chain through constants above takes that path too, while `Wrap`,
    `Result(Wrap(..), ..)` and the mixed types take the evaluator's;
  - a struct with a field of type `Wrap(64)`, and `*const` of that struct
    wrapped 64 times by a type function (a struct is a leaf: the field's 64
    levels do not count).
- `tests/ui/eval_type_depth_errors.ers` (rejected):
  - `Wrap(65)` (the evaluator's path);
  - `Result(Wrap(64), u8)` and `Result(u8, Wrap(64))` (65 by the larger
    argument), `Option(Wrap(64))` (65);
  - the mixed type `[Option(&mut Wrap(62)); 2]` (65);
  - the chain through constants taken one step further, `const D: type =
    *const x5 C;` (65; the builder's path, the failure in the body of `D`);
  - `Up(Wrap(64))` (65; the builder's path again, in the body of the instance
    `Up`, at `*const T`, with one label);
  - the order of the checks: `[[Wrap(63)]; 2]`, an array of an unsized slice
    that would also be 65 levels deep, gives only the existing `ty::unsized`,
    not `ty::type-depth`;
- `tests/ui/eval_type_depth_cascade.ers`: `const T: type = Wrap(65);` and its
  uses, `static X: T = 0;`, `fn f(x: T) { }`, `size_of(T)`: one diagnostic in
  all, none for the uses (`{error}`, ADR 0034).
- No parser test and no test of the cases in "Not covered". A type function
  that calls itself with an ever deeper type by recursion is not tested either:
  its instances meet `ty::instantiation-depth` (ADR 0126) at 64 calls too, and
  which of the two reports first is not decided here.
- `docs/reference.md`: the limit and `ty::type-depth` in the catalog, with a
  snippet, as ADR 0126 added `ty::instantiation-depth`.

## Open questions

Settled on acceptance: the limit is 64 (32 and 128 were weighed), and the
reproducers of "Not covered" are entries of `docs/open-findings.md`. Left open:

- **Recursion.** Which of `ty::type-depth` and `ty::instantiation-depth`
  (ADR 0126) a type function that calls itself with an ever deeper type reports
  first, both limits being 64; no test of it.
- **The release margins for the composite** (a written type with `Wrap(64)`
  inside it) were not measured, only that of the evaluator alone; the debug
  composite was.
