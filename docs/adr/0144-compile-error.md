# 0144. `compile_error`

- Status: Accepted
- Date: 2026-11-24
- Amends: 0049 (`compile_error` is a built-in name no item may take)

## Context

ADR 0031 left out `compile_error(msg)`, since without instances it would reject
every function that contains it, and says it returns with `comptime` parameters
(under its alternatives, so that this ADR amends nothing of it).
ADR 0124 decides that it is an error where it is checked, so that under `if
comptime` (ADR 0143) it rejects the instances that reach it. It leaves open its
message, its type, and what is reported when several instances reach it.

ADR 0126 reports what an instance finds at the position in the generic
function, with the chain of calls as notes, and reports the same code, message
and labels from several instances once, with the first chain. For `compile_error`
that would show one wrong call at a time, though each rejected instance is a
mistake of its own.

## Decision

`compile_error(msg)` is a built-in function. **Checking a call of it is an
error**, `ty::compile-error`, in every body that is checked: not in a generic
function never instantiated (ADR 0028), not in a branch not taken (ADR 0143),
and always in code that is checked, whether it could run or not (after a
`return`, in a `match` arm, in the right operand of `&&`).

### The message

`msg` is a byte string literal borrowed, `&b"..."`, the form of a literal
message of `assert` (ADR 0116). Anything else is `ty::compile-error-message`, at
the argument, in place of `ty::compile-error`: one error for the call. It is read when the program is
compiled and never evaluated. The number of arguments is one
(`ty::wrong-arg-count`, as for the other built-ins).

### The type

A call has type `!`, whether its message is good or not, so it is valid where
any value is expected, and the code around it reports nothing because of it.

The body it is in has failed, as with any error of type checking, and what
depends on it follows the rules there are, without a report: an evaluation that
needs the body has a failed value (ADR 0048), a call whose signature failed
makes no instance (ADR 0136), and a caller of a failed instance is checked
against its signature as usual.

### The diagnostic

| Where the call is checked | Message |
|---|---|
| in an instance of a generic function, or in a body computed inside one | ``` `put(Point)`: `put` takes an integer or a `bool` ``` |
| in a signature (ADR 0136) | the same, with the function without arguments, `` `put` `` |
| anywhere else | the message alone |

The instance is shown as its notes show it (ADR 0126; `Ring(u8, 4)::push` for a
function of a made type). The text is the message, with bytes outside printable
ASCII as `\xNN`, as `eval::assertion-failed` shows one (ADR 0031). The one label
is at the call, ``rejected by `compile_error` ``, and the notes are the
instance's chain. There is no help: the message is the help.

ADR 0126's rules are unchanged, and give:

- two instances that reach one `compile_error`: two diagnostics, since their
  names differ, each with its own chain;
- one instance reached from two callers: one, with the chain that comes first,
  as for anything an instance reports. The arguments that are wrong are the
  same, and the instance is the mistake reported;
- two `compile_error` calls in one instance: two, at two positions;
- two signatures of one function that reach one `compile_error`: one, since a
  signature is shown without arguments (ADR 0136).

### The name

`compile_error` is a built-in name: an item with it is `resolve::reserved-name`
(ADR 0049), a variable may have it, and a call of it is always the built-in.

### Diagnostic codes

| Code | Meaning |
|------|---------|
| `ty::compile-error` | a `compile_error` in code that is checked |
| `ty::compile-error-message` | an argument of `compile_error` other than a borrowed byte string literal |

### Conformance tests

- **ui (resolve):** an item named `compile_error`; a variable with the name;
  no argument and two.
- **ui (typeck):** in a branch taken by two instances and not by a third (two
  diagnostics, each with its chain); reached by one instance from two callers
  (one); reached by two signatures of one function (one); in a function of a made type; in a length, a `comptime`
  operand and a type function called from an instance; in a signature; in a
  non-generic function, in a constant under `if comptime` with the branch not
  taken (silent) and taken; after a `return` (reported); as a value of type
  `u32`, and as a statement, with no other report; a message with `\n` and
  `\xff`; a message that is a variable, a constant, `b"..."` without `&`, and
  `&raw const b"..."` (`ty::compile-error-message` alone, also as a value of type `u32`); a constant
  that evaluates a function that failed so (silent).
- **ui (order):** two instances rejected, with the items in two orders.
- **rejected:** catalog entries for both codes (`tests/rejected.rs`).

## Consequences

- A generic function says which arguments it does not take, in its own words,
  at compile time.
- The report is in the function's body, and the call that is wrong is in the
  notes. M6.5's requirements report at the call; `compile_error` stays for the
  cases that a requirement does not state.
- The name is taken from programs; none in the repository has it.

## Alternatives considered

- **One report for all the instances that reach it** — ADR 0126's rule with the
  message alone; shorter, but the second wrong call shows only when the first
  is fixed.
- **The label at the call that makes the instance** — points at the mistake, but
  against ADR 0126's position for every other diagnostic, and it is what M6.5
  does for requirements.
- **A message computed at compile time**, as an `assert` message — it would be
  evaluated during the check of the body, and its value is a reference, which no
  evaluation gives (ADR 0105). Can be added without changing a program.
- **`compile_error(b"...")`** — shorter; two forms for one kind of message.
- **An error only where the call could run** — would need control flow, which is
  only known in MIR, after the instance has been made; ADR 0124 says where it is
  checked.
- **Type `{error}`** — silences what is around it as well, but a block ending
  in the call would then need a value after it.
