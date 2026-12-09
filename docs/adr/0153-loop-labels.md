# 0153. Loop labels

- Status: Accepted
- Date: 2026-12-09

## Context

`break` and `continue` name the innermost loop (reference, "Control flow").
Leaving two loops at once, as a search over a grid does when it finds what it
looks for, takes a flag today:

```
let mut found: bool = false;
let mut r: usize = 0;
while r < rows && !found {
    let mut c: usize = 0;
    while c < cols {
        if grid[r][c] == key { found = true; break; }
        c = c + 1;
    }
    if !found { r = r + 1; }
}
```

The roadmap puts loop labels in M7.1 with `for` (ADR 0152): `loop`, `while`
and `for` may carry a label, and `break` and `continue` may name one. It leaves
open the syntax of a label and whether a block that is not a loop can be left
with `break`. These were settled with the user on 2026-12-09, together with
what a label repeated in nested loops does.

In the compiler, HIR already gives every `break` and `continue` the id of the
loop it leaves, and MIR building leaves `critical` blocks up to that loop
(ADR 0086); only the choice of the loop is new.

## Decision

### The form

```
'outer: for r: usize in 0..rows {
    for c: usize in 0..cols {
        if grid[r][c] == key { break 'outer; }
    }
}
```

- A **label** is one token: `'` immediately followed by an identifier, with no
  space: `'outer`, `'row_2`, `'_x`, and `'u8`, as `u8` is a name. `'_` is no
  label, as `_` is no identifier, and neither is `'` before a keyword (`'loop`,
  `'for`, `'self`): a word the lexer reads as a keyword is no identifier.
  `'` followed by anything but an identifier is `lexer::unexpected-character`,
  as it is today, at the `'`, with a help that a label is `'` and a name. A
  label directly followed by `'`, as in `'a'`, reports that second `'` as
  `lexer::unexpected-character` with a help: Erebos has no character
  literals, and a byte is `b'a'` (ADR 0016).
- A label followed by `:` stands before `loop`, `while` or `for`, and before
  nothing else: `'a: { ... }`, `'a: if ...` and `'a:` before any other
  expression are `parser::unexpected-token`, with a help that a label names a
  `loop`, `while` or `for`.
- `break 'name`, `break 'name value` and `continue 'name` name the loop with
  that label. Without a label, `break` and `continue` name the innermost loop,
  as today. The label comes first after the keyword: `break 'a x` is a `break`
  of `'a` with the value `x`.

### Which loop a label names

- A label names its loop inside the loop's body. A `while`'s condition and a
  `for`'s bounds are outside its body, as they are for an unlabelled `break`
  (which there names the enclosing loop): a label used there names an
  enclosing loop of that name, if there is one.
- A label that no enclosing loop has is `resolve::unknown-label`, at the label.
  As for an unlabelled `break`, a `comptime` expression or block starts with no
  enclosing loops: the label of a loop outside it is unknown inside it, and a
  loop inside it may take the same label as a loop outside it.
- A loop whose label an enclosing loop already has is
  `resolve::duplicate-label`, at the inner label, with the outer one shown.
  Loops side by side, or in different functions, may have the same label.
- Labels are names of their own: a label `'i` and a variable `i` do not meet.

### What a labelled `break` or `continue` does

- `break 'a` leaves the loop `'a`, and every loop and `critical` block between
  them, as an unlabelled `break` leaves its loop; each `critical` block it leaves
  restores the interrupt state it saved (ADR 0086). `continue 'a` goes on with
  the next iteration of `'a` (for a `for`, its next value, ADR 0152) in the same
  way.
- `break 'a value` is allowed when `'a` is a `loop`; when it is a `while` or a
  `for` it is `resolve::break-value-in-while` or `resolve::break-value-in-for`,
  as an unlabelled `break` with a value is; the check is against the loop the
  label names, not the innermost one, and the diagnostic points at that loop.
  The type of a `loop` is that of all
  its `break` values, the labelled ones from inside inner loops included, and it
  is `!` only when no `break` names it.
- A `break` whose value is a reference is not allowed out of a `critical` block,
  labelled or not (reference, "`critical` blocks").
- `break` and `continue` keep the type `!`.

### Where it is built

The lexer gives the label token; the parser puts an optional label on `loop`,
`while` and `for`, and on `break` and `continue`. HIR lowering resolves a label
to the loop's id, which `Break` and `Continue` already carry. Nothing after HIR
changes.

## Consequences

- A nested search is left in one statement, with no flag and no test after the
  inner loop.
- A `break` far from its loop is easier to read with its label, and a label
  costs nothing at run time.
- The label token is the first use of a lone `'`; character literals, which
  ADR 0016 leaves out, can never be written `'a'` without a change to it.
- Two new codes, `resolve::unknown-label` and `resolve::duplicate-label`, each
  with a snippet in `tests/rejected.rs` (ADR 0069); a misplaced label is
  `parser::unexpected-token`, and the help on `'a'` is on an existing code.

## Alternatives considered

- **`outer: for ...` with `break :outer`, as in Zig** — no new token, but a
  name and a `:` at the start of a statement read like a declaration, and
  `break :outer` differs from Rust, whose labels Erebos's readers know.
- **Labelled blocks, `'b: { ... break 'b value; }`** — a block that can be
  left early, with a value. `loop { ...; break value }` does the same with what
  exists, and a block that `break` can leave adds a rule on how `break` meets
  `critical` and `unsafe` blocks, which are blocks too. It can come later, in
  an ADR of its own.
- **A repeated label that shadows the outer one, as in Rust** — Rust warns
  about it, and Erebos has no warnings; a `break 'a` that does not name the
  `'a` a reader sees further out is a trap with no use.
- **Keywords as labels, `'loop:`** — the token alone is unambiguous, but
  `break 'loop` reads as a keyword where a name belongs, and a keyword added
  later would turn names that are labels today into ones that are not, so a
  label is a name from the start.
- **A label in a `while`'s condition naming its own loop** — the condition
  runs before the body each time, and leaving the loop from it is already the
  condition's job; an unlabelled `break` there names the enclosing loop, and a
  labelled one follows the same rule.
