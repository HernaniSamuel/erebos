# 0126. `comptime` parameters and instances

- Status: Accepted; amended by 0129 (a symbol spelling for made types), 0130 (instances of functions of a made type), 0136 (types of the parameters, order of a call, the signature as a level of a chain), 0139 (instances of `Option` and `Result` are no level of a chain, nor counted), 0141 (the evaluations that force a held instance are bounded by the height), 0142 (which instances past the depth are reported), 0143 (branches not taken; a branch stops a chain of instances), 0146 (`ty::too-many-instances` also counts signatures), 0147 (instances of a compile-time function are not compiled), 0149 (a call checks the requirements before it finds or makes the instance)
- Date: 2026-11-17
- Revised: 2026-11-18, while building step 5 of the M6.1 plan: a held instance
  that a compile-time evaluation forces is checked and keeps its diagnostics
  ("Depth, and the chain of an instance"); decided with the user.
- Amends: 0028 (the depth of an instance is its shortest chain; diagnostics of
  instances at one position are ordered by chain and message; a limit on the
  number of instances), 0120 (type functions and their instances are
  compile-time bodies)

## Context

ADR 0124 sets M6's model: a function with `comptime` parameters is generic,
each distinct set of `comptime` arguments is an instance, checked and compiled
as an ordinary function, and arguments are never inferred. ADR 0125 makes
types values. This ADR gives the rules of the parameters, the calls and the
instances, for M6.1.

What it builds on: ADR 0028 checks a generic function only in its instances,
leaves an uninstantiated one unchecked, and limits the nesting of
instantiations (`ty::instantiation-depth`); ADR 0029 defines the places whose
value is required at compile time; ADR 0120 and 0123 build their graphs from
the bodies compiled for the target; symbols are the item's path joined by dots
(`uart.init`), or its bare name in the root module, for `#[export]` and for
`extern` items, and a symbol two items share is `resolve::duplicate-symbol`.

## Decision

### Parameters

`comptime name: T` declares a `comptime` parameter, anywhere in a function's
parameter list, after `self` in a function of a type (ADR 0113):

```
fn max(comptime T: type, a: T, b: T) -> T {
    if a > b { a } else { b }
}

fn fill(comptime T: type, comptime N: usize, buf: &mut [T; N], v: T) {
    let mut i: usize = 0;
    while i < N { (*buf)[i] = v; i += 1; }
}
```

- `T` is `type`, an integer type, `bool`, or an enum without payloads
  (ADR 0035). Anything else is `ty::comptime-parameter-type`.
- A parameter of type `type` must be `comptime`, in every function, a type
  function included (`ty::type-at-run-time`, ADR 0125).
- The types of the parameters after a `comptime` parameter, and the return
  type, may name it: `a: T`, `buf: &mut [T; N]`, `-> T`, and so may the type of
  a later `comptime` parameter (`fn splat(comptime T: type, comptime v: T)`). A
  parameter's type naming a `comptime` parameter written after it is
  `resolve::unknown-name`. The function's attributes are outside its scope: an
  `#[align(N)]` naming a `comptime` parameter is `resolve::unknown-name`, since
  attributes are evaluated once per function, not per instance.
- In the body, a `comptime` parameter is a **constant of its instance**: it is
  read as a value, used in types, array lengths, repeat counts and `comptime`
  expressions, never assigned nor borrowed (`ty::not-assignable`,
  `ty::address-of-immutable`), as a constant (ADR 0029). `comptime mut` is a
  parser error.
- A function with at least one `comptime` parameter is **generic**. A
  function whose declared return type is `type` is a **type function**
  (ADR 0125), generic or not; being one is a property of the function, never of
  an instance.

### What is checked without an instance

A generic function never instantiated gets name resolution only (ADR 0028):
the `resolve::` errors of its signature and body are reported, among them
`resolve::generic-fixed-symbol` and `resolve::unknown-name`, and nothing else.
Every check of its signature that needs types runs in each instance, with the
`comptime` arguments substituted, and is reported as an instance's other errors
are (below): `ty::comptime-parameter-type`, `ty::type-in-memory`,
`ty::not-a-type`, `ty::type-at-run-time`. A `comptime` parameter whose type is
not allowed (`comptime s: Point`, or `comptime v: T` with `T` a struct) leaves
no value to make an instance from: the check of the signature at each call that
would make one reports it, at the parameter in the generic function, with the
chain of that call's body plus the call itself as its notes, and no instance is
made. The dedup below keeps one report for all such calls.

An argument may make a signature that breaks a position rule:
`fn id(comptime T: type, x: T) -> T` instantiated as `id(type, u8)` has a
parameter `x` of type `type` that is not `comptime`, which is
`ty::type-at-run-time` in that instance, with its chain. The instance is not a
type function, though its return type is `type`: `id` is not one. `max(type,
..)` and `[T; 4]` with `T = type` likewise report the position rules of ADR
0125 in the instance.

### Which functions cannot be generic

A function the target, C or assembly calls by its symbol has one signature
and one symbol, so it has no `comptime` parameter: `entry`, an `interrupt fn`,
the `panic fn`, an `#[export]` function, an `extern fn` and a `#[naked]`
function. One is `resolve::generic-fixed-symbol`, at the parameter. A `sym`
operand naming a generic function is `ty::asm-sym`: no instance is named.
A generic function may be an `unsafe fn` and a function of a type; it may
return a reference (ADR 0118), whose rules apply to each instance's signature.

### Calls

A call writes every argument, the `comptime` ones in their places:
`max(u32, x, y)`, `fill(u8, 16, &mut buf, 0)`, `ring.get(u8, 3)`. An argument
of a `comptime` parameter is **required at compile time** (ADR 0029): it is
evaluated where the call is written, may name constants and the `comptime`
parameters of the instance it is in, and naming a variable is
`ty::not-comptime`. Its type is checked against the parameter's type, with the
earlier `comptime` arguments substituted (`max(u32, x, y)` checks `x` and `y`
against `u32`). A wrong number of arguments is the existing error for any
call.

A call of a generic function evaluates its `comptime` arguments, finds or
makes the instance for their values, and calls that instance with the other
arguments. At compile time the evaluator does the same.

An argument of a `comptime` parameter is evaluated as a `comptime` expression
is, and like one it exempts nothing from ADR 0120: a function that only such
arguments call is still a root if it is compiled for the target, and may not
recurse. Whether `comptime` expressions and these arguments should exempt what
they call is the question ADR 0120 leaves open, for a later step of M6.

### Instances

- An instance is the function and the values of its `comptime` arguments, in
  order. Two calls with the same values call the same instance: types are
  compared as types (ADR 0125), integers and `bool` by value, enum values by
  variant. A non-generic function is its one instance, with no arguments.
- An instance is type checked with each `comptime` parameter bound to its
  value, then built into MIR and analysed like any body. Every instance made is
  compiled for the target, used at run time or not, as every non-generic
  function is (ADR 0028), unless it is an instance of a type function
  (ADR 0125).
- Its **signature** (the types of its parameters and its result, with the
  arguments substituted) is all a call needs; its **body** is checked apart.

### Depth, and the chain of an instance

None of what follows may depend on the order in which the compiler meets
instances, which follows the on-demand schedule (ADR 0028): moving an item in
the source, or adding a constant that evaluates a call earlier, changes that
order and must change no verdict and no output.

- A **call edge** goes from a checked body (a non-generic item's, or an
  instance's) to each instance one of its calls names, at that call's site.
- The **depth** of an instance is the number of edges of the shortest path to it
  from a non-generic item, which is at depth 0. It is a property of the
  program, not of the schedule. An instance at depth more than 64 is
  `ty::instantiation-depth` (ADR 0028), its body is not checked by the loop
  over instances, and nothing it would call is made, unless a compile-time
  evaluation forces it (below). `fn f(comptime N: usize) { f(N + 1); }` stops
  there.
- The compiler finds it in two parts, so that no verdict rests on the order of
  checking:
  1. **While checking**, each instance gets a provisional depth: that of the
     body whose call made it, plus one. A provisional depth is the length of
     a real path, so it is never less than the depth. An instance whose
     provisional depth is more than 64 is **held**: the loop over instances
     does not check its body yet, and nothing it would call is made by that
     loop. Bodies are checked on demand, as today, compile-time evaluation
     forcing a body when it needs one. A held instance that an evaluation
     calls is forced like any other: its body is checked, it keeps its own
     diagnostics, and it may make instances, held or not by the same rule. If
     it is still held when nothing is left to check, it is
     `ty::instantiation-depth` all the same, its diagnostics staying. This
     does not depend on the schedule: the evaluation of a program forces the
     same bodies whatever the order of its items.
  2. **When nothing is left to check**, the depths are computed from all the
     call edges, breadth first from the non-generic items. A held instance whose
     depth is 64 or less is released and checked, which may add edges and
     instances; the two parts repeat until no held instance is released. Every
     instance still held is then `ty::instantiation-depth`. Each round checks
     instances not checked before, and their number is bounded (below), so the
     repetition ends.
  An instance checked at a provisional depth larger than its depth is not
  checked again: its body does not depend on its depth.
- The **chain** of an instance is one shortest path to it: among the edges into
  it from bodies one level shallower, the one whose call site comes first
  (file in the order the compiler numbers files, then offset), then the chain
  of that body, and so on to a non-generic item. It is computed when nothing is
  left to check, from all the edges, so it does not depend on which edge was
  met first.
- The **number** of instances is bounded too: depth bounds a chain, not a tree,
  and `fn f(comptime N: u64) { f(N * 2); f(N * 2 + 1); }` makes 2^64 instances
  within depth 64. A program that makes more than 10,000 instances is
  `ty::too-many-instances`, reported once with no label, naming the generic
  function with the most instances when the limit is reached; no further
  instance is made and no held instance is released. Whether a program reaches
  the limit does not depend on the schedule (it is the size of the set of
  instances it needs, up to the limit); which function the message names, and
  which diagnostics of the instances made before the limit appear, may, in a
  program that is rejected anyway. The chains of those diagnostics are computed
  from the edges known when the limit stopped checking.

### What an instance reports

- What an instance's checking finds is reported in the generic function's
  body, at the span written there, with one **note per level of the instance's
  chain**, innermost first: ``in `max(bool)`, called at main.ers:12:18``.
- Chains exist only when nothing is left to check, and diagnostics are found
  while checking. So a diagnostic of an instance is kept with the instance it
  came from, and a **final pass** over the collected diagnostics, before they
  are shown, adds the notes, removes the duplicates and orders them, as the
  next two points say.
- Two instances that find the same diagnostic (the same code, message and
  labels) report it once, with the chain that comes first, chains being
  compared call site by call site from the outermost.
- Diagnostics are sorted by the position of their primary label (ADR 0028).
  Between two at the same position, those of instances are ordered by their
  chains as above, then by message, and no longer by order of emission, which
  follows the schedule. Diagnostics of non-generic code keep ADR 0028's order.
- `ty::unsafe-required` and `ty::unused-unsafe` follow ADR 0127.

### Recursion and the stack

Each instance is a body of its own in the graphs of ADR 0120 and 0123: `max(u8)`
and `max(u16)` are two nodes, so an instance that calls itself is
`analysis::recursion` as any function is, and instances that call each other
with different arguments are a chain, finite by the depth above.

A type function and its instances are compile-time bodies, like a constant's:
marked `comptime` in MIR, never a root, never compiled for the target. ADR 0120
lists the compile-time bodies as those marked `comptime`; this ADR adds type
functions to them. Its point 2 then applies as it does to constants: an
ordinary function that only type functions (and other compile-time bodies)
call is compile-time only in ADR 0120's sense, and may recurse. That is
intended: a type function runs in the evaluator, bounded by its call depth and
step budget (ADR 0027), as a constant's initializer does.

Until `if comptime` (M6.4), a branch cannot stop an instance chain:
`fn f(comptime N: usize) { if N > 0 { f(N - 1); } }` checks `f(N - 1)` in the
instance `f(0)` too, makes `f(4294967295)` (`usize` is 32 bits, and
compile-time arithmetic wraps as the target's does, ADR 0027), and goes on to
`ty::instantiation-depth`. A loop is the
way to write such a function in M6.1.

### Symbols

An instance's symbol is its function's symbol followed by its `comptime`
arguments in parentheses, separated by a comma with no space:
`max(u32)`, `uart.fill(u8,16)`, `pin.set(pin::PinState::Output)`. Each
argument is spelled as follows, so that two different instances never share a
symbol:

| Argument | Spelled |
|---|---|
| an integer | in decimal, with a `-` if negative: `16`, `-3` |
| a `bool` | `true`, `false` |
| an enum value | the enum's full path, `::` and the variant: `pin::PinState::Output` |
| a built-in type | its name: `u8`, `bool`, `()`, `!`, `type` |
| a struct, bit-field struct, enum or peripheral type | its full path from the root module, as a path is written in source: `uart::Config`, `Point` |
| `*const T`, `*mut T`, `*const volatile T`, `*mut volatile T` | so, with one space after `const`, `mut` and `volatile` |
| `&T`, `&mut T`, `&volatile T`, `&mut volatile T` | so, with one space after `mut` and `volatile` |
| `[T; N]` | `[T;N]`, `N` in decimal |
| `[T]` | `[T]` |
| `Option(T)`, `Result(T, E)` | `Option(T)`, `Result(T,E)` |

A constant of type `type` is spelled as the type it denotes. Diagnostics show
the same spellings with a space after each comma and semicolon (`fill(u8, 16)`,
`[u8; 4]`), as types are shown today (ADR 0045).

Symbols then hold parentheses, commas, colons and spaces, and never `", "` or
`": "`. LLVM and ELF accept any byte but NUL in a name. Every tool of the
repository that reads symbols reads them whole: the `--emit=stack` report of
ADR 0123, whose separators are `", "`, `": "` and `"; calls "`, and the
readers of `tests/stack.rs` (of `--emit=mir`, of the disassembly and of the
symbol table), which split names at `(` and at whitespace today and are fixed
in the step that makes instances. An instance's symbol is never written in a
linker script or in assembly, since `sym` cannot name one.

### Dumps and the order of bodies

`--emit=typeck` and `--emit=mir` show items in source order (ADR 0028); a
function's instances come right after it, sorted by symbol. MIR's bodies are
numbered in the same order once every body is built (HIR function order, each
function's instances after it, sorted by symbol), so that the order of
functions in the object file, and every output that lists bodies, does not
depend on the schedule.

### Diagnostic codes

| Code | Meaning |
|------|---------|
| `ty::comptime-parameter-type` | a `comptime` parameter whose type is not `type`, an integer, `bool` or an enum without payloads |
| `resolve::generic-fixed-symbol` | a `comptime` parameter on `entry`, an `interrupt fn`, the `panic fn`, an `#[export]`, `extern` or `#[naked]` function |
| `ty::instantiation-depth` | an instance whose shortest chain from a non-generic item is longer than 64 calls (ADR 0028) |
| `ty::too-many-instances` | a program that makes more than 10,000 instances |

`ty::not-comptime` gains the case of an argument of a `comptime` parameter
naming a variable, and `ty::asm-sym` that of a generic function.

### Conformance tests

- **ui (parser):** `comptime` parameters in every position, after `self`, and
  `comptime mut` rejected.
- **ui (resolve):** `resolve::generic-fixed-symbol` for each kind of function;
  a parameter type naming a later `comptime` parameter; an `#[align(N)]` naming
  a `comptime` parameter; an uninstantiated generic function with a resolve
  error (reported) and a type error (not reported).
- **ui (typeck):** `ty::comptime-parameter-type` for a struct, a pointer and an
  enum with payloads, each in an instantiated function, and `comptime v: T` with
  `T` a struct; a variable as a `comptime` argument (`ty::not-comptime`); an
  argument checked against a substituted type; `id(type, u8)`
  (`ty::type-at-run-time` in the instance); an error in a generic body found by
  one instance and not by another, with its note; the same error in two
  instances reported once; two instances reporting different messages at one
  position, in chain order; `ty::instantiation-depth` with its chain, and the
  same program with a shorter path to the deep instance added before and after
  the long one, accepted both ways, and once more with the shorter path from a
  function checked after a constant whose evaluation forces the long chain
  (the deep instance first met at a provisional depth over 64, then released); `ty::too-many-instances`; assigning and
  borrowing a `comptime` parameter; `sym` of a generic function; one instance
  reached from two callers, whose note names the first call site.
- **ui (order):** a program whose diagnostics come from instances, compiled
  with its items in two orders (a constant that makes an instance moved before
  and after the function that makes it at run time), giving identical output.
- **ui (mir):** the instances in `--emit=mir`, sorted after their function,
  with symbols of every row of the spelling table.
- **ui (analysis):** an instance calling itself (`analysis::recursion`); two
  instances of one function calling each other without a cycle, accepted; a
  recursive ordinary function called only from a type function, accepted.
- **e2e:** generic functions over each of the ten integer types, over structs
  moved and copied, over references and raw pointers, with `comptime` value
  parameters of an integer type, of `bool` and of an enum (in array lengths and
  as values), and a method with a `comptime` parameter; each instance's result
  compared with the same call evaluated at compile time; on both targets at
  both levels.
- **stack:** the oracles of ADR 0123 on a program with instances: their
  symbols are read back from the report, the MIR dump and the executable.

## Consequences

- Generic functions exist, each instance a function of its own: no code
  shared between instances, no run-time cost, and code size grows with the
  instances a program makes.
- The checks of M5 and the stack bound need nothing new: they see instances
  as functions.
- Symbols of instances contain parentheses, commas, colons and spaces. The
  readers of `tests/stack.rs` change to read them whole; an outside tool that
  splits symbols on spaces would see them cut.
- Diagnostics of generic code carry several notes, so a diagnostic holds a
  list of notes where it holds one today; the dedup keeps one report per
  distinct error, with a chain chosen by source order, never by schedule.
- `query` keeps the call edges, holds the instances too deep for now, and
  repeats checking until no held instance is released; the diagnostics of
  instances wait for a final pass. Today each item is checked when first needed
  and its diagnostics are final when emitted.

## Alternatives considered

- **`comptime` parameters only first in the list** — simpler to describe, but
  a function of a type must keep `self` first (ADR 0113), so the position
  would differ there; Zig allows any position.
- **Instances compiled only when the target reaches them** — smaller output,
  but a rule about reachability that non-generic functions do not have, and
  ADR 0028 compiles every non-generic function, used or not; `-O` drops
  nothing a linker does not, so this waits for a measured need. M6.5's
  requirements are the likely trigger: a requirement is an ordinary function
  returning `bool`, called only at compile time, and each of its instances
  would be compiled for nothing.
- **Depth as the length of the chain that first made the instance** — simple
  to implement, but which chain comes first follows the schedule, so moving an
  item could turn an accepted program into a rejected one.
- **Only a depth limit** — leaves a tree of instances unbounded; **only a count
  limit** — loses the chain that explains an endless recursion of instances.
- **Reporting each instance's errors separately** — faithful, but one mistake
  in a generic body used with ten types prints ten times.
- **Mangled symbols** (`max__u32`, Rust's v0 scheme) — safe for any tool, but
  unreadable in a disassembly, and nothing reading these symbols needs it;
  revisit if a tool does.
- **A smaller or configurable depth** — 64 nested instantiations is far beyond
  any program of the tests; a way to raise it comes when a program needs it,
  as for the step budget (ADR 0027).
