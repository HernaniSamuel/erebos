# 0143. Branches at compile time: `if comptime`

- Status: Accepted
- Date: 2026-11-24
- Amends: 0028 (in the branch not taken of an `if comptime`, a non-generic
  function gets name resolution only), 0126 (an instance is checked except for
  its branches not taken; a branch stops a chain of instances), 0127 (a block
  with code that no instance checks is not `ty::unused-unsafe`)

## Context

ADR 0124 decides that `if comptime cond { a } else { b }` checks and compiles
only the branch that the condition selects in each instance, and that an `if`
whose condition merely happens to be known checks both. It leaves the details
to M6.4b.

What the compiler does today:

- `if comptime c { .. }` is already valid. `comptime` covers the whole
  expression to its right (ADR 0029), so it is an ordinary `if` whose condition
  is a `comptime` expression, and both branches are checked. No program of the
  repository writes it. Parentheses leave no trace in the syntax tree, so
  `if (comptime c)` is the same tree.
- A `comptime` expression is evaluated after its body is type checked. The
  argument of a `comptime` parameter is evaluated while its body is checked
  (ADR 0126).
- Things are looked at for a body as a whole, not where the check walks: the
  types of all its variables, the reports on types as written (ADR 0031, 0034,
  0105, 0125, 0132), several walks over every expression, and, in non-generic
  code, every type and length computed at compile time, before any body is
  checked.
- To evaluate an argument of a `comptime` parameter, the compiler computes the
  type of every variable of the function around it.

So pruning must also reach what is not found by walking the checked branch:
`if comptime N > 0 { let x: Next(N - 1) = ..; }` must not compute
`Next(N - 1)`, neither for the branch nor to evaluate the condition itself.

## Decision

### The form

An **`if comptime`** is an `if` whose condition begins with the keyword
`comptime`, written right after `if`:

```
fn put(comptime T: type, v: T) {
    if comptime is_integer(T) {
        put_int(T, v);
    } else if comptime T == bool {
        put_bool(v);
    } else {
        compile_error(&b"`put` takes an integer or a `bool`")
    }
}
```

- The condition is the operand of that `comptime`, which covers the whole
  condition, as any `comptime` does: `if comptime a && b { .. }` is
  `if comptime (a && b) { .. }`.
- `if (comptime c) { .. }`, `if !comptime c { .. }` and
  `if c && comptime d { .. }` are ordinary `if`s, whose branches are all
  checked.
- The parser decides by the token right after `if`, so it needs no trace of
  parentheses: in `if (comptime c)` that token is `(`. A block may be the
  operand: `if comptime { true } { .. }`.
- Each `if` of an `else if` chain is one or the other by itself. An ordinary
  `else if` in the branch not taken of an `if comptime` is pruned with it.
- It may be written wherever an expression may, in any body: a generic
  function, a non-generic one, a type function, a constant's initializer, a
  `comptime` block or operand, an argument, a length.

### The condition

It is a `comptime` expression of type `bool` (ADR 0029), and everything said of
those holds: it names no variable (`ty::not-comptime`), it is an evaluation for
ADR 0141, and it exempts nothing from ADR 0120 (ADR 0135). The one difference,
on which ADR 0029 says nothing, is when it is evaluated: **while its body is checked**, right after the
condition itself is checked, as an argument of a `comptime` parameter is. A
condition that needs the check of its own body is `ty::cycle`.

If the condition fails (its check, its evaluation, or a refusal by ADR 0141),
**no branch is checked**, the `if` has type `{error}`, and nothing is reported
but what made it fail.

### The branch not taken

The condition's value selects one branch: the first for `true`; for `false`
the `else`, or nothing if there is none. The other branch is **not taken**. It
gets what a generic function that is never instantiated gets (ADR 0028): what
the parser reports and what HIR lowering reports while it resolves names
(`resolve::` errors, a wrong number of arguments of a built-in, a variable
named in `comptime`), and the search for variables in an argument of a
`comptime` parameter that the `if` is inside of (`ty::not-comptime`). Beyond
that, nothing in it exists for the instance:

- it is not type checked, and no type, length, repeat count or `comptime`
  expression written in it is computed;
- it makes no instance, no signature, no made type and no call edge;
- no type of a variable it declares, or a pattern in it binds, is computed or
  needs a layout;
- none of the reports on types as written looks at the types in it;
- it has no MIR, so no analysis, no check of ADR 0032, no call graph and no
  stack bound sees it. A move, a borrow or an `end` in it does not happen.

This is so in **every body**, a non-generic function's included: that is its
one instance (ADR 0126). `const DEBUG: bool = false;` with `if comptime DEBUG
{ log(..); }` is conditional compilation, and a type error in the branch is
unreported until the constant changes. This amends ADR 0028, where every
non-generic function is checked whole.

Evaluating an expression inside a body computes the types of the variables
that **the expression itself** declares, and of no other: it can name no
other. So a condition, or a `comptime` argument, never needs the type of a
variable in a branch, whatever the order of checking.

### The type

- With an `else`, the type of an `if comptime` is that of the branch taken,
  checked against the expected type if there is one. The branch not taken has
  no type to agree with. If the branch taken has type `!`, so has the `if`.
- Without an `else`, the `if` gives no value: where a value other than `()` is
  expected it is `ty::if-without-else`, **whatever the condition is**, with
  ADR 0015's message. Otherwise its branch, if taken, is checked against `()`,
  and the `if` has type `()`, as an ordinary `if` without `else` has, even if
  the branch taken diverges.

Only a branch is pruned. The code after an `if comptime` that returns is
checked like any code after a `return`:

```
if comptime T == u8 { return 1; }
compile_error(&b"..")          // checked in the instance for `u8` too
```

so the alternatives are written as an `else if` chain.

### `unsafe`

The check of `unsafe` (ADR 0119) looks at the branches taken. An `unsafe` block
is `ty::unused-unsafe` only if no instance uses it **and every branch of an `if
comptime` inside it is taken in some checked instance**: where one is not, an
operation in it might use the block. A block inside a branch that no instance
takes is not looked at. The rule is the same for a non-generic function, whose
one instance takes one branch of each `if comptime`.

### Chains of instances

A branch stops a chain. With `fn f(comptime N: usize) -> usize { if comptime N >
0 { 1 + f(N - 1) } else { 0 } }`, a call of `f(63)` in `main` is accepted, since
`f(0)` is at depth 64, and `f(64)` is `ty::instantiation-depth`. The limits stay
as they are: the depth of 64 and the 10,000 instances of ADR 0126, the height of
256 of ADR 0141, and ADR 0146's on signatures. A maker may hold a finite chain
of its own types:

```
fn Next(comptime N: usize) -> type { if comptime N == 0 { u8 } else { List(N - 1) } }
fn List(comptime N: usize) -> type { struct { n: usize, next: *const Next(N) } }
```

Each item of this chain is two levels of depth, `List` and `Next`, so
`List(31)` in a constant is the longest accepted: a type written in a member is
a call edge from the instance that made the type, and the call in `Next` an
edge from `Next` (ADR 0129, 0126). A chain through a length, `pad: [u8;
size_of(Next(N))]` in place of `next`, has the same edges and the same limit.
(Measured on the compiler of the base with the functions of each level written
out, 31 and 32 levels, for both chains.)

Two instances of one function may call each other without a cycle, and each
instance is its own node of ADR 0120's graph.

A parameter of type `!` still has no instance (ADR 0138). Code that must not
call such a function writes `if comptime E == (!) { .. } else { log(E, e) }`.

### Dumps

`--emit=ast` and `--emit=hir` show both branches and mark the `if`
`if comptime`. `--emit=typeck` shows an `if comptime` with the value of its
condition (`if comptime true`), lists the expressions of the condition and of
the branch taken, and the variables declared in code that was checked.
`--emit=mir` has no condition and no branch: the code of the branch taken is
where the `if` is.

### In the compiler

- The parser marks an `if` (the token after `if` is `comptime`) in the syntax
  tree, and HIR keeps the mark. No later layer looks at the form of the
  condition.
- Type checking records, in the tables of the instance, which branch each `if
  comptime` takes. Every later pass over HIR that has an instance's tables
  walks **the code that was checked**, one walk of HIR that skips the branches
  not taken. MIR building builds only the branch taken.
- The reports on types as written, and the computing of types and lengths of
  non-generic code before any body is checked, leave out what is written in a
  branch of an `if comptime`. It is computed and reported when an instance
  takes the branch, as what is written in a generic function is in its
  instances.
- MIR has a local for a variable only if it is declared in the code built.

### Diagnostic codes

No new code. `ty::mismatched-types`, `ty::not-comptime`, `ty::cycle` and
`ty::if-without-else` gain the cases above.

### Conformance tests

- **ui (parser):** `if comptime`, `else if comptime`, mixed chains,
  `if (comptime c)`, `if comptime a && b`, `if comptime { true } { .. }`, an
  ordinary `else if` after one, in `--emit=ast` and `--emit=hir`.
- **ui (typeck):** in the branch not taken, in a generic and in a non-generic
  function, each of: a type error; a mismatched value; an undefined name
  (reported); a call of a generic function that has no valid instance; a
  variable of a type that fails to compute, one too large, one of `[T]`; a
  written type that breaks each rule of position (`[!; 2]`, `[&u8; 2]`, `*const
  type`); a length `1 / 0`; a `comptime { assert(false); }`; a `match` with
  bindings. All silent but the name, and each reported when the condition is
  inverted, with the instance's chain in a generic function.
- **ui (typeck):** a branch taken by one instance and not by another, with an
  error in one only, and its note; a condition naming a variable, of type `u8`,
  that fails, and that needs its own function (`ty::cycle`), each with no other
  report; a condition evaluated while a variable further down, in a branch not
  taken, has a type that would make instances without end (accepted); a
  `comptime` argument beside it, the same.
- **ui (typeck):** the types: branches of different types (accepted), the
  taken one mismatched, one that diverges, no `else` with a value expected in
  both values of the condition, code after an `if comptime` that returns; one
  without `else` that diverges and ends a function returning `!` (rejected, as
  an ordinary `if` is).
- **ui (typeck):** the dump of two instances that take different branches, with
  a variable in each; a `break` with a reference out of a `critical` block, in
  the branch not taken (silent) and taken.
- **ui (typeck):** `ty::unused-unsafe`: a block whose only use is in a branch
  not taken, in a generic and a non-generic function (silent); a block with two
  `if comptime` branches both taken by instances and no use (reported); a block
  inside a branch never taken (silent).
- **ui (typeck):** the finite chains: `f(63)` accepted and `f(64)`
  `ty::instantiation-depth`; `List(31)` accepted and `List(32)` rejected, through a pointer and through a
  length; two instances that call each other; an endless chain under
  a branch always taken, rejected as before.
- **ui (order):** the same program with the items in two orders, a constant that
  evaluates an instance moved before and after the function that takes the
  other branch, with the same output.
- **ui (mir):** a moved value, a linear value ended, and a borrow, each in one
  branch, in two instances that take different branches; the two instances'
  MIR, with no `switch` on the condition; a variable declared in the branch not
  taken, with no local.
- **ui (analysis):** recursion only in a branch not taken (accepted); a linear
  value ended only in a branch not taken (rejected in that instance).
- **e2e:** the program of the step (plan `.claude/plans/M6.4b.md`).
- `tests/fuzz.rs` takes the new ui files into its corpus.

## Consequences

- Generic functions can do different things for different kinds of type, and
  chains of instances can end.
- A branch that no build takes is not checked: a library must be instantiated
  in both ways, and a program built with both values of a constant, to know.
- `if comptime c` changes the meaning of text that was valid, but only to
  accept more; no program of the repository has it.
- Adding or removing the parentheses of `if (comptime c)` changes whether the
  other branch is checked. The form is the point: what is pruned is visible
  where it is written.
- `query`, type checking and MIR building have one more thing that depends on
  the instance: the code that exists. A pass that walks the whole body instead
  of the checked code would see expressions with no type.
- Compile-time arguments no longer fail because the type of an unrelated
  variable of the function failed.

## Alternatives considered

- **Pruning only where the condition depends on a `comptime` parameter** — no
  unreported error in non-generic code, but the same text would mean two things,
  and a constant could not choose a configuration.
- **`if comptime` only in generic functions** — stricter, and could be lifted
  later; the user chose one rule.
- **`if (comptime c)` pruning as well** — the parentheses would have to be kept
  in the syntax tree or ignored; with one form, a reader sees the keyword in one
  place.
- **Code after an `if comptime` that returns not checked**, as in Zig — a
  branch then prunes what is outside its braces, which the form does not show.
- **Type `!` without an `else` when the branch taken diverges** — would let a
  function end in it, but the type would depend on the instance, and an
  ordinary `if` without `else` is `()` there.
- **Without an `else`, the type of the branch taken** — `let x: u32 = if
  comptime C { 5 };` would be valid or not by the value of `C`, with an error at
  a distance.
- **Checking both branches and keeping the reports of the one taken** — the
  branch not taken makes instances while it is checked, which is what pruning
  must prevent.
- **`match comptime` and `while comptime`** — a `match` on a `comptime`
  parameter of an enum type would read better than a chain of `==`. Nothing in
  M6 needs either; both can be added without changing a program.
- **`ty::unused-unsafe` as if branches not taken held nothing** — flipping a
  constant would turn a valid `unsafe` block into an error.
