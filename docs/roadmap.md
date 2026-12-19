# Roadmap

Each milestone runs **end to end** through every compiler layer (ADR 0003)
and ends with a program running on QEMU, verified by an automated test.

| Milestone | Delivers |
|-----------|----------|
| **M0** ✅ | `entry fn main() -> ! { loop {} }` compiles to an object file, links, and boots on QEMU. Every layer that has work to do exists, even if trivial (const evaluation waits for M2). |
| **M1** ✅ | Functions, integers, `bool`, typed `let`, `if`/`while`/`loop`, raw and volatile pointers (ADR 0013), byte literals (ADR 0016), checked division (ADR 0007), the panic function (ADR 0014). Prints "hello" over the QEMU UART via volatile pointer writes. |
| **M2** ✅ | Compound data, enums and modules, in the steps below. |
| **M3** ✅ | `memory { ... }` blocks generating the linker script; `peripheral` blocks with native MMIO. The UART is declared in the language. |
| **M4** ✅ | Interrupt handlers, vector tables, inline `asm`, compiler and hardware fences (ADR 0023), in the steps below. |
| **M5** (M5.1 to M5.11 ✅) | Moves/ownership, then references and borrow checking (ADR 0009); methods (`impl`, `self`, `&self`, `&mut self`, `x.f()`); references returned when tied to the one reference parameter (ADR 0118); `unsafe` for what the checks do not cover (ADR 0119); no recursion in code that runs on the target (ADR 0120); the stack bound (ADR 0121 to 0123). |
| **M6** (M6.1 to M6.5 ✅) | Types as values and `comptime` parameters: generics in the Zig model, monomorphized (ADR 0027, 0124), in the steps below. |
| **M7** (M7.1 to M7.3 ✅) | Loops that end: `for` over integer ranges and loop labels, then loop variants checked at run time, then a proof that removes the checks it can, in the steps below. |
| **M8** | Contracts: pre- and postconditions (`requires`, `ensures`) checked at run time, then proved inside the function's body, then proved at its calls, each proof removing the checks it can, in the steps below. |

## M2 steps

M2 is split into steps that each end like a milestone: ADRs, the reference
updated, and a program on QEMU.

| Step | Delivers | Program on QEMU |
|------|----------|-----------------|
| **M2.1** ✅ Structs and arrays | `struct`, `[T; N]`, fields, checked indexing, `&raw const/mut` (ADR 0021); C layout, `size_of`/`align_of`/`offset_of`, `#[packed]`, `#[align(N)]`, `bool` loads (ADR 0022); unchecked pointer indexing (ADR 0021); volatile access widths (ADR 0023); `memcpy`/`memset` in `rt/` | a ring buffer on the stack |
| **M2.2** ✅ Aggregates across calls | passing and returning structs and arrays by value with the riscv32 C ABI (small ones in registers, large ones through a hidden pointer) | calls a C function built with clang, to prove the ABI is the real one |
| **M2.3a** ✅ Compile-time execution | the MIR interpreter and on-demand checking (ADR 0027, 0028); `const` items; `comptime` expressions and blocks; array lengths and attribute arguments computed at compile time | a lookup table computed by the compiler, and `comptime` checks of struct layouts |
| **M2.3b** ✅ Statics and byte strings | `static`/`static mut` with compile-time initializers, `#[align(N)]` on statics; `_start` initializes `.data` and `.bss`; `b"..."`; slices `*const [T]` | prints with a real `print` function |
| **M2.4a** ✅ Enums and `match` | enums with explicit discriminants (`enum Mode: u8 { Off = 0, Run = 3 }`), `match` on integers, `bool` and enums, with exhaustiveness and dead arms checked | a state machine |
| **M2.4b** ✅ Enum payloads | variants carrying data, their layout and ABI, patterns nested in payloads | a command decoder: messages with payloads, decoded from bytes and dispatched with `match` |
| **M2.4c** ✅ Cost of `match` | code of a `match` on an enum with payloads tested arm by arm, linear in its patterns (ADR 0042); checks of exhaustiveness and dead arms that examine once the values the arms do not tell apart; at most four witnesses searched (ADR 0043) | matches whose code and checks grew exponentially, built and run |
| **M2.5** ✅ `Option` and `Result` | built into the compiler until generics exist; the `?` operator | a number parser returning `Result` |
| **M2.6** ✅ Modules and panic information | `mod`, `use`, `pub`, `core`; `panic fn on_panic(info: *const PanicInfo) -> !` with file, line and a `PanicReason` enum (ADR 0014) | a panic prints `division by zero at main.ers:12` |

Decisions already agreed for the later steps (their ADRs come with the step):

- **M2.2:** the earlier idea of never passing aggregates by value is
  dropped; `Result` is only useful if functions can return it.
- **M2.3b:** `b"abc"` has type `[u8; 3]`, its length counted by the compiler.
  It is a place in read-only memory, so `&raw const b"abc"` points at it
  without a copy, while `let s: [u8; 3] = b"abc";` copies it. This revisits
  ADR 0016 (no strings).
- **M2.4:** every `match` is exhaustive; on integers that means a
  catch-all arm (`_` or a `let` binding, ADR 0037).
- **M2.5:** `Option(T)` and `Result(T, E)` are compiler-known types, as
  `[T; N]` is; in M6 they become ordinary comptime functions in `core`
  returning enums (ADR 0027), with the same syntax, so programs do not
  change. They are written with parentheses, like any comptime call. `?`
  requires the same error type, with no conversion. `Option(*mut T)` takes 8
  bytes: address 0 is valid (ADR 0019), so there is no null niche for
  `None`.

## M3 steps

M3 is split into steps like M2's, each ending with ADRs, the reference
updated, and a program on QEMU.

| Step | Delivers | Program on QEMU |
|------|----------|-----------------|
| **M3.1** ✅ Memory maps | `memory { ... }` blocks: regions, where code, data and the stack go, the linker script generated from them; the stack with a declared size at the start of its region; region overflows as diagnostics (ADR 0057) | a program laid out as on a small board, checking where its code, data and stack are |
| **M3.2** ✅ Peripherals | `peripheral` blocks: registers at offsets, with widths and access modes (read-only, write-only, read-write), accessed as MMIO; a write to a read-only register is a compile error; the UART declared in the language | hello world through a UART and a test finisher declared as peripherals |
| **M3.3** ✅ Register fields | fields at bit positions of a register (representation clauses, as in Ada), enums in fields, write-1-to-clear fields, reads with side effects, reset values | the UART configured through its fields |
| **M3.4a** ✅ Register arrays and clusters | register arrays and clusters (ADR 0064), access modes of fields (ADR 0065), peripherals over others (ADR 0066), from the design checked against the SVD of three real riscv32 chips (ADR 0067) | the PLIC's priorities, enable words and contexts, and the eight virtio-mmio transports through one driver |
| **M3.4b** ✅ SVD | `erebos svd`, a subcommand writing Erebos source from an SVD file (ADR 0070), how it names items (ADR 0071) and treats what has no declaration (ADR 0072); the ESP32-C3's SVD generated and compiled | a peripheral generated from SVD, run on QEMU |
| **M3.5** ✅ Second target | ARM Cortex-M on QEMU; what depends on the target becomes a per-target description (pointer width, widest access, ABI, startup, linker script, LLVM setup, runtime functions) | the e2e programs on both targets |

Decisions already agreed for the later steps:

- **M3.5:** the second target comes before M4, so that interrupts and
  vector tables, the most target-specific part of the language, are
  designed with both targets in view.

## M4 steps

M4 is split into steps like M3's, each ending with ADRs, the reference
updated, and a program on QEMU. The concurrency model they share is
ADR 0078.

| Step | Delivers | Program on QEMU |
|------|----------|-----------------|
| **M4.1** ✅ Inline assembly | `asm` expressions with operands, options and naked functions (ADR 0079); `core::arch`, a file per target (ADR 0080); `compiler_fence` and `fence` (ADR 0081); `__aeabi_uldivmod` and `__aeabi_ldivmod` in `core` | the thumbv7m board stops QEMU through `bkpt` in Erebos; C code divides 64-bit values on both targets; machine registers read through `asm` on each target |
| **M4.2** ✅ Startup in the language | `_start` moves into `core::arch`, written in Erebos and assembly (ADR 0012 superseded by 0083); `sym entry` | the e2e programs boot through `core`'s `_start` on both targets |
| **M4.3** ✅ Handlers and vector tables | `interrupt fn ... at` for exceptions and the target's interrupts, the vector table (thumbv7m) and the trap entry (riscv32) generated from them, `critical` blocks (ADR 0078), a vector without a handler calling the panic function | a timer interrupt (the CLINT on `virt`, SysTick on `mps2-an385`) counting ticks shared with the entry function; a fault reaching the panic function on both targets |
| **M4.4** ✅ External interrupts | the chip's interrupts as a list `erebos svd` writes from `<interrupt>`, the NVIC's interrupts in the thumbv7m table, the PLIC's dispatched by the program on riscv32 | a UART driven by its interrupt on both targets |
| **M4.5** ✅ Shared statics checked | the rule of ADR 0078 checked over the call graph | programs with handlers checked; rejected programs as ui tests |

Decisions already agreed for the later steps:

- **M4.5:** only `static mut` and `extern static mut` named in the
  program are checked; peripherals and raw pointers wait for M5.

Until M5.5, there were no methods: functions were free and took their receiver
explicitly (`fn rect_area(r: *const Rect) -> u32`), and modules (M2.6)
provided namespacing. Method receivers are references (`&self`,
`&mut self`), and taking an address implicitly at `x.f()` would have been an
implicit conversion (ADR 0008), so methods waited for references instead of
being designed twice (ADR 0113, 0114).

## M5 steps

M5 is split into steps like M4's, each ending with ADRs, the reference
updated where the language changes (M5.1 changes none), and a program on
QEMU. The ownership model they share is ADR 0094.

| Step | Delivers | Program on QEMU |
|------|----------|-----------------|
| **M5.1** ✅ MIR validation | the rules of MIR checked after each body is built, after the program is assembled and after `leave_out` (ADR 0095); no change to the language | every program of the tests, on both targets at both levels, passes the validator |
| **M5.2** ✅ Moves | `#[copy]`; moves in MIR; use after a move rejected, per body, before evaluation; constants and statics of non-copy types; the tests and `core` migrated | pins in typestate: a pin taken from disabled to output by functions that consume it |
| **M5.3** ✅ Linear values | types that must be consumed; the check on every path that returns | a transfer to a device whose handle must be waited for |
| **M5.4a** ✅ References | `&T`, `&mut T`, `&place`, `*r`; second-class references; the borrow check; references to places that are not volatile and not `static mut`, `&*p`; references across the C ABI | a ring buffer with free functions over `&mut Ring` and `&Ring` |
| **M5.4b** ✅ Slices behind references | `&[T]`, `&mut [T]`, `len`, `(*s)[i]`, arrays to slices, sub-slices | a driver writing and filling buffers passed as `&[u8]` and `&mut [u8]` |
| **M5.4c** ✅ References, statics and handlers | references to `static mut` inside `critical`; a `&mut` passed for a static its callee also names; references to volatile places, peripherals and clusters (a register keeps no address) | a buffer in a `static mut` filled by a handler and read by the thread through a reference taken in `critical` |
| **M5.5** ✅ Methods | `impl`, `self`, `&self`, `&mut self`, `x.f()`, functions of a type | the ring buffer and the UART driver written as methods |
| **M5.6** ✅ Ownership of peripherals | handles to peripherals that one context owns; races on registers between contexts (ADR 0078) | a UART owned by its handler, with the thread context sending through it |
| **M5.7** ✅ Fewer raw pointers | `assert` takes a `&[u8]` message and the panic function a `&core::PanicInfo` (ADR 0116); `core` and the tests moved to references where they can; what stays raw, measured (ADR 0117) | the e2e programs with references, the same output |
| **M5.8** ✅ Returned references | a function returns a reference tied to its one reference parameter, or to read-only static data when it has none; `&mut self -> &mut Self` chains and getters of non-copy parts (ADR 0118); the migration of the raw returns, with a recount | a ring buffer with `peek` and `slot`, a UART configured by a chain, a decoder walking a buffer, panic reasons from `reason(r) -> &[u8]`, on both targets |
| **M5.9** ✅ `unsafe` | `unsafe { }` and `unsafe fn`; accesses through raw pointers, `asm`, `extern fn` calls, `extern static` accesses and calls to an `unsafe fn` need `unsafe`; `enable_interrupts` an `unsafe fn` (ADR 0119); every program migrated, with a count | the e2e programs with `unsafe`, the same output, and a safe interface built on `unsafe`, on both targets |
| **M5.10** ✅ No recursion | a cycle in the run-time call graph is an error, with the cycle in the diagnostic; the analysis in `src/analysis/` over MIR; the e2e programs that recurse migrated (the compiler counts 52 `analysis::recursion` errors, one per function that calls itself, on the tree before the migration: 45 in `tests/e2e/` and 7 in `tests/ui/`; 43 programs repeated a recursive `print_u32` or `print_u64`: one shared copy in each `tests/boards/` module); ADR 0120 | the e2e programs, the same output, and a rejected program for direct and mutual recursion, on both targets |
| **M5.11** ✅ Stack bound | the worst-case stack depth of the program, computed after code generation and before the link, checked against the stack declared in `memory` (ADR 0057); frame sizes from the backend; `#[stack(N)]` for what the compiler cannot measure (`asm`, `#[naked]`, `extern fn`); the handlers' share; a second panic stops in a guard of the panic function (ADR 0121); ADR 0122 and 0123, the second amending the layer rule; the 231 attributes the migration added are counted under "After M5" | a program whose stack fits, and one whose stack does not fit, rejected with the path of calls that needs the most, on both targets at both levels |

Before M6, because the call graph is closed now (no function pointers, no heap)
and the features that open it (function pointers, M6's generics) are designed
better knowing the rule. M5.10 is done: ADR 0120 (Accepted) settled it, and
`.claude/plans/M5.10.md` records the steps. Where the ADR changed the bullets
below, it wins: checks that call the panic function are no edge, and every body
compiled for the target is a root unless compile time reaches it, not only
`entry`, handlers, `panic fn` and `#[export]` functions; and a `comptime`
expression inside a function or an array length exempts nothing (the evaluator
drops its body), where the bullets say compile-time recursion stays allowed.
M5.11 is done: ADR 0121 to 0123 (Accepted) settled it, and
`.claude/plans/M5.11.md` records the steps. Where they changed the bullets
below, the ADRs win.

Agreed in conversation (2026-11-16), settled by ADR 0120 (the bullets below
are the conversation as it was; the ADR wins where they differ):

- Recursion is forbidden by default, not limited by an annotation. An
  annotation (`#[recursion(depth = N)]`) is the program's word, which the
  compiler cannot check for a depth that depends on data, so it would weaken
  the stack bound; and forbidding now can be relaxed later without breaking a
  program, where the reverse cannot. The user chose to forbid (ADR 0120). The
  reason is a provable worst-case stack, not speed (LLVM already turns tail
  recursion into a loop in `-O2`, not in `-O0`).
- The rule is about code that runs on the target. Recursion at compile time
  (ADR 0027, with its depth limit) stays allowed: a function that recurses and
  is only used by `comptime` is accepted, and the same function called from a
  root is not. Roots: `entry`, handlers, `panic fn` and `#[export]` functions
  (C may call them). Mutual recursion counts, and the diagnostic shows the
  whole cycle and points to a loop with an explicit stack in a fixed array.
- A text search (not the compiler) found direct recursion in the e2e programs
  almost only as the digit-printing idiom; `rt/` and `tests/boards/` have none;
  the real recursions seen are `fib` (`functions.ers`), `walk`
  (`returned_references.ers`) and a few ui tests. The compiler redid the count
  (52 errors, under "After M5"); all were migrated.
- Function pointers (deferred ideas) are not part of these steps, but the rule
  must be written so that they fit: a call through one reaches every function
  of a compatible signature whose address is taken (ADR 0078), so the graph
  stays closed and finite; its edges count for recursion and for the stack
  (the worst case over the possible targets). M6's `comptime` function
  parameters are direct calls after monomorphization and need nothing here.
- The stack depth cannot be read from MIR: a frame's size exists after
  register allocation and differs between `-O0` and `-O2`, and some call
  edges appear only in code generation (`memcpy`/`memset` for large
  aggregates, `__aeabi_uldivmod`). The design to settle is a pass after code
  generation that joins MIR's call graph with the backend's frame sizes (LLVM's
  `.stack_sizes` section is the candidate; whether `inkwell` exposes it is not
  checked) or reads the machine code. It reads more than MIR, so it amends the
  rule of ADR 0003, 0028 and 0093 that analyses read only MIR; the ADR says so.

Left for the planner of M5.11 (settled by ADR 0121 to 0123; the bullets are the
question as it was):

- Nesting of handlers in the worst case: on thumbv7m the hardware stacks 32
  bytes per exception and handlers of different priorities can preempt; the
  language has one priority level (ADR 0078) and the ADRs 0078 and 0084 say
  what nesting is assumed. Priorities (after M6) would refine the bound.
- What an opaque function costs: `asm`, `#[naked]` and `extern fn` need a
  declared `#[stack(N)]`, which is the program's word; whether a missing one
  is an error or a default, and whether the annotation belongs under `unsafe`
  (ADR 0119).
- Whether the check is mandatory or a flag, how `-O0` and `-O2` are reconciled
  (the e2e programs run at both), and the diagnostic: the path of calls that
  needs the most stack, with each frame's size.
- The standards behind the rule (the JPL "Power of Ten" and MISRA C forbid
  recursion; ISO 26262 asks for static analysability) were cited from memory in
  conversation and are to be checked before an ADR cites them.
- What M5.10's rule leaves unbounded (ADR 0120, Consequences): a check that
  fails inside the panic function, or in what it calls, re-enters the panic
  function (checks are no edge of ADR 0120's graph); a guard in `core` that
  stops a second panic is the candidate, amending ADR 0014 and 0053. And the
  cycles the compiler does not see: through C (an `extern fn` that calls back
  into Erebos), through assembly (`sym`), and a recursive function that
  compile time reaches and that only C or `sym` calls at run time.

Decisions already agreed for the later steps (ADR 0094 holds them):

- Types are affine by default; linear is opt-in, by marking a type (M5.3).
- Copy is opt-in, with `#[copy]` on a struct or an enum with payloads; scalars,
  raw pointers, slices and arrays of copy types are copy.
- References are second-class: parameters and `let` without `mut`, and the
  result of a function tied to its one reference parameter (ADR 0118, M5.8);
  never in fields, statics or `Option`; no lifetime is written; the analyses
  are the compiler's own, with no dependency.
- The analyses of one body run before compile-time evaluation runs it.
- A `const` or `comptime` value of a non-copy type is an error; a static of
  one is never moved out of.

## M6 steps

M6 is split into steps like M5's, each ending with ADRs, the reference
updated, and a program on QEMU. The model they share is ADR 0124.

| Step | Delivers | Program on QEMU |
|------|----------|-----------------|
| **M6.1** ✅ Generic functions | `type` and types written as expressions, constants of type `type`, type functions returning types that exist (ADR 0125); `comptime` parameters, instances checked and compiled per set of arguments, their symbols, notes with the chain of instantiations, `ty::instantiation-depth` (ADR 0126); `unsafe` in generic bodies (ADR 0127) | generic functions over integers, structs, references and raw pointers, with `comptime` lengths and type aliases, each instance compared with the same call at compile time, on both targets |
| **M6.2** ✅ Types made by functions | `struct { ... }` and `enum: u8 { ... }` as expressions in a function returning `type`; the same arguments, the same type; functions of such a type written inside it, `Self`; `#[copy(cond)]` and `is_copy`; pointers to types reaching a failed value (ADR 0048) | a generic ring buffer `Ring(T, N)` used with several element types, and pins in typestate `Pin(comptime state: PinState)` |
| **M6.3** ✅ `Option` and `Result` in `core` | both become functions of `core` returning enums, with the layout, variants and syntax of ADR 0045; `?` on their instances; `!` as a type argument; `Option(u32)::...` paths | the e2e programs unchanged, the same output, and a driver generic over its error type with an infallible instance `Result(T, !)` |
| **M6.4a** ✅ Limits of compile-time evaluation | a limit on evaluations nested inside each other, so that none overflows the compiler's stack (ADR 0141); verdicts on chains of instances and of made types that do not depend on the order in which the compiler meets them (ADR 0141, 0142) | chains of makers and nested evaluations within the limits, each result compared with the same computation at compile time; the chains past them as ui tests, with the items in several orders |
| **M6.4b** ✅ Branches at compile time | `if comptime cond` checks only the taken branch; `compile_error` (ADR 0031); queries on types (`is_integer`, `is_copy`, ...) | a generic function with a branch per kind of type, and instances rejected by `compile_error` as ui tests |
| **M6.5** ✅ Requirements | `where` with `comptime` functions returning `bool`, checked at each instantiation, reported at the call with the requirement's name; the queries on types they need | a driver generic over a bus, with a requirement, and a rejected instance |

Decisions already agreed for the later steps (ADR 0124 holds them; agreed with
the user on 2026-11-17):

- Types are expressions where a value is expected (Zig's way), not a separate
  grammar with a marker.
- The functions of a type made by a function are written inside its struct or
  enum expression, with `Self`; no `impl` with parameters, no generic
  declaration form.
- `comptime` parameters are of type `type`, an integer type, `bool` or an enum
  without payloads; wider kinds can come later without breaking programs.
- Copy of a type made by a function: `#[copy(cond)]`, a `bool` computed at
  compile time, with `is_copy(T)`; linear stays derived from the fields.
- `if comptime cond` prunes the branch not taken; an `if` whose condition is
  merely known at compile time checks both.
- `!` is a valid type argument from M6.3; a variant whose payload is `!` has
  no value.
- An `unsafe` block of a generic function is unused only when no instance uses
  it; a function's `unsafe` never depends on a `comptime` parameter (ADR 0127).

## M7 steps

M7 takes the first three items of tier 1 of the suggested order below (defined
with the user on 2026-12-09). Each step ends with its ADRs, the reference
updated, and a program on QEMU, on both targets. Pre- and postconditions and a
bound on execution time, the rest of that tier, stay deferred: the first is a
design not yet agreed, the second needs tier 3 for its full form.

| Step | Delivers | Program on QEMU |
|------|----------|-----------------|
| **M7.1** ✅ `for` and loop labels | `for i in a..b` over integer ranges, without general iterators: the bounds evaluated once, `i` not assignable in the body, so the loop always ends; labels on `loop`, `while` and `for`, with `break` and `continue` naming one | counting loops written with `for`, a nested search left with a labelled `break`, each result compared with the same computation under `comptime` |
| **M7.2** ✅ Loop variants | `decreases e` on a `while` or a `loop`, as SPARK Ada and Dafny have it: `e`, an unsigned integer, must decrease at every iteration, checked at run time like division (ADR 0007); a loop with a variant ends or calls the panic function, and never hangs silently | loops with variants that end, compared with `comptime`, and one whose variant does not decrease, which calls the panic function, checked by its output and exit code |
| **M7.3** ✅ Variants proved | an analysis over MIR (ADR 0093) that proves a variant decreases where it can, as `i = i + 1` with `n` fixed under `decreases n - i`, and removes those checks; the others stay | the programs of M7.2 unchanged, the same output, with a test that the proved checks are gone from the code and the others are still there, at both levels |

Agreed so far (the entries the steps came from):

- No general iterators: `for` takes an integer range only.
- A variant is an unsigned integer and its check behaves like the check of a
  division: a failure calls the panic function.
- A check the compiler proves is removed; the program means the same with or
  without it.
- A `loop` is infinite on purpose and needs no variant, but may carry one
  (ADR 0154).

Questions for the ADRs of each step (open unless marked settled):

- M7.1 (settled by ADR 0152 and 0153, 2026-12-09): the type of `i` and of the
  bounds, with no inference (ADR 0008); a half-open range only, or an
  inclusive one too; whether `for` at compile time counts against the
  evaluator's limits as `while` does; the syntax of a label, and whether a
  labelled block (not a loop) can be left with `break`.
- M7.2 (settled by ADR 0154, 2026-12-09): where the check runs (at the end of each iteration, or before each
  test of the condition) and what `continue` does to it; whether `loop` with a
  `break` may carry a variant; whether a variant may be required, for example
  in a handler or under a requirement of the effect system later; the message
  of the panic.
- M7.3 (settled by ADR 0155 and 0156, 2026-12-10): what the proof knows (constants, assignments in the body, the
  condition), whether it runs at `-O0` too so that both levels keep the same
  checks, and whether the compiler reports which checks stayed, as the stack
  bound reports its parts. Answers: the proof knows constants, the locals the
  loop assigns, the conditions it passes and quotients and remainders, by six
  rules (D1 to D6); it runs on MIR, so the same at both levels, and removes the
  checks it proves at both; and `--emit=variants` reports each check with the
  reason it stays.

## M8 steps

M8 takes item 4 of tier 1 of the suggested order below, pre- and
postconditions (defined with the user on 2026-12-19). It has the shape of M7:
a check at run time first, then a proof that removes the checks it can,
here in two steps, since a contract has two sides: the function's body, which
assumes its precondition and owes its postcondition, and each call, which owes
the callee's precondition and may assume its postcondition. Each step ends with
its ADRs, the reference updated, and a program on QEMU, on both targets.
Invariants between fields and registers, the other half of the roadmap's entry,
and the bound on execution time, item 5 of tier 1, stay deferred.

The first question of M8.1's ADR is the one the entry asked: whether a library
in `comptime` can do it, with errors as good as the compiler's. If it can, M8 is
defined again before M8.2 is planned.

| Step | Delivers | Program on QEMU |
|------|----------|-----------------|
| **M8.1** Contracts checked | `requires` and `ensures` on a function, as SPARK Ada and Dafny have them: a precondition the caller must meet and a postcondition the function must, each a `bool`, checked at run time like division (ADR 0007), a failure calling the panic function with a reason of its own and the place of the clause | functions with contracts that hold, each result compared with the same computation under `comptime`, and one program per failure (a precondition and a postcondition that fail), checked by its output and exit code |
| **M8.2** Contracts proved in the body | an analysis over MIR (ADR 0093) that starts from the values and bounds of ADR 0155, assumes the function's precondition, and proves its postcondition on the paths where it can, removing those checks; the others stay | the programs of M8.1 unchanged, the same output, with a test that the proved checks are gone from the code and the others are still there, at both levels |
| **M8.3** Contracts proved at the calls | the same proof at each call: the callee's precondition proved from what the caller knows, and its postcondition assumed after the call, so that a caller's own checks can be proved from it; the checks of the preconditions proved removed | a driver whose functions state a relation among their arguments or fields (as "if `mode` is `Pwm` then `duty <= period`"), called with arguments that prove it and with some that do not, with the same test of which checks are gone |

Agreed so far (the entry the steps came from, and the conversation of
2026-12-19):

- A contract is a `bool` checked like a division: a failure calls the panic
  function, and the function never runs on with a broken contract.
- A check the compiler proves is removed; the program means the same with or
  without it (as ADR 0155 has it for variants).
- The proof starts from ADR 0155's values, bounds and removal of a check, with
  rules of its own.
- Invariants between fields and registers are not in M8.

Questions for the ADRs of each step (open unless marked settled):

- M8.1: whether a `comptime` library can do it (a `comptime` function cannot
  see the flow of the body that calls it, and a postcondition must hold at every
  way out of the function, `return` and `?` included, which a library could not
  reach without something like `defer`); the syntax and its place in a signature
  (before or after `where`, one clause or several); how a postcondition names the
  result, and whether it may name a parameter's value at entry (`old`), given
  that a parameter written `mut` may change; what a clause may contain (calls,
  `comptime fn`s, statics, volatile reads, `*r` through a reference, effects),
  and whether a clause is code that must be pure; where a precondition is
  checked, in the callee or at each call, given the callers the compiler does
  not see (`#[export]` functions called from C, `sym`); contracts on the entry,
  panic and interrupt functions, on `extern fn` (assumed, not checked?) and on
  `unsafe fn` (whether a precondition replaces part of what ADR 0119 leaves to
  the reader); contracts of generic functions, checked per instance, and how
  they differ from `where` (ADR 0149), which is checked at compile time; the
  reasons and messages of the panic; and whether code run at compile time checks
  contracts as code on the target does.
- M8.2: what the proof knows beyond ADR 0155 (the fields of a struct parameter,
  `*r` through a reference, `self`; ADR 0155 follows no field); whether a
  precondition assumed in the body also proves other checks (a division, an
  index, a loop variant); whether it runs at `-O0` too, as ADR 0155 does; how
  the compiler reports the checks that stayed (`--emit=variants`, ADR 0156, or a
  report of its own); and a test that guards the proof, as `tests/variants.rs`
  guards ADR 0155's.
- M8.3: whether a precondition proved at every call is removed from the callee
  as well, which needs every caller known (no `#[export]`, no `sym`, no call
  from code run at compile time); how an instance of a generic function counts;
  whether a postcondition assumed after a call stays sound when the callee's
  own check of it was removed by M8.2's proof; how a check that stays at a call
  is reported, with its reason; and whether the program can demand a proof
  (left open by M7.3), making a check that stays an error.

## Deferred ideas

Agreed as useful, not yet scheduled:

- Warnings (unreachable code, unused variables, private types in public
  signatures, ADR 0050); today there are only errors.
  Among them, loops that certainly never end once entered: a `while`
  whose condition reads nothing the body can change (no assignment to
  its variables, no call, no write through a pointer, no volatile read),
  and a `while` from which no path leaves, as one whose body always
  enters a `loop` without `break`. A `loop` is infinite on purpose (but may
  carry a variant, ADR 0154) and a volatile read may change from outside, so neither is warned about.
- Handlers with a frame: a handler that receives the interrupted state
  (the stacked `pc` on thumbv7m, `mepc` and the saved registers on
  riscv32), so that a fault handler can report where it happened, or repair
  the cause and return, and `ecall` can return past itself. ADR 0084 allows
  a return only where nothing needs repairing; this step would relax that,
  with the trap entry saving `mepc` and `mstatus` (ADR 0085).
- A compiler server for AI agents: look up a symbol by name and get its
  definition, type and uses from the compiler, and edit by symbol (a patch
  to a function or item) with the change type checked before it is
  applied, instead of reading and matching file text. Unlike LSP, queries
  are by name, not by cursor position. It builds on the on-demand queries
  of ADR 0028 and the structured diagnostics; still to be designed.
- Function pointers, as a safe, copyable type and not a raw pointer: one
  points to code that does not change and, with no closures, carries no
  environment, so the borrow checker has nothing to check in it. Not
  decided. The step that adds them must settle the rule of ADR 0078 (a call
  through a pointer reaches every function whose address is taken, unless
  its type says more), whether a pointer to an `unsafe fn` says so in its type
  (a call through an `unsafe` one is unsafe operation 5, ADR 0119), the Thumb
  bit 0 in their value on thumbv7m (ADR
  0074), and whether a pointer to a function that may run only in some
  context can be told from one that may run in any (the effect system
  below). Dynamic dispatch is a struct of them (M6).
- An effect system: annotations such as "never panics" or "safe in an
  interrupt handler", checked over the call graph. With "anything" as the
  default and annotations only restricting, it can be added without
  changing existing programs, so it can wait. The one effect needed soon,
  which statics an interrupt handler reaches, belongs to the concurrency
  model of M4 and M5. Requiring a loop variant (ADR 0154), in an interrupt
  handler or under an effect, belongs here too; ADR 0154 deferred it.
- A generator of random valid programs, as Csmith does for C, feeding the
  differential tests: each program runs at compile time and on QEMU at
  `-O0` and `-O`, and the outputs must agree. Today's fuzzing only checks
  that the compiler does not panic; this is what finds miscompilations.
  It can start with a small part of the language and grow with it.
  The generator of ADR 0068 has only scalar types; structs, and with them
  moves of non-copy values (ADR 0097), are a way for it to grow.
- Tests of a program's own code, kept apart from the program. Today the only
  way is `comptime { assert(...) }`, which runs in the evaluator (so it
  cannot touch a peripheral: `eval::volatile-access`), runs on every build
  and stops it at the first failure. That is right for invariants of the
  program (`assert(size_of(Header) == 7)`), which must always hold, but not
  for tests of examples (`parse_u32(&b"42")` gives 42): those slow every
  build, block the executable while one is broken, and their helper
  functions stay in the executable, since nothing removes functions no one
  calls (see `docs/open-findings.md`). One shape to weigh: `erebos build`
  leaves tests out and `erebos test` runs them in the evaluator and reports
  every failure; tests live in a module that exists only in test mode;
  invariants stay in `comptime`. Questions for an ADR: an attribute, an item
  or a function kind; what a test module sees of the program; how the
  evaluator reports several failures; whether tests on the target (QEMU,
  with the finisher or semihosting for the verdict, as `tests/e2e/` does)
  belong to the same feature. Until then a program keeps its tests in a
  module it leaves out of the build. Raised 2026-11-19 by a user learning the
  language.
- Deferred formatting for logs, as `defmt` does in Rust: the program sends
  the index of a format string and its arguments, and the strings stay on
  the host, in a section that is not loaded. `comptime` can build the
  table.
- More concurrency than one core with one priority level, not scheduled
  but kept open on purpose: later steps must not close it. Two parts:
  - Priorities and nesting (ADR 0078, "What later steps may add"):
    handlers of several priorities, and `critical` blocks that mask only up
    to a ceiling, as RTIC's stack resource policy does. One level is the
    case where every handler has the same priority, so programs written
    for M4 keep their meaning. What each target gives has to be checked
    first: the NVIC has priorities on thumbv7m, while on riscv32 the
    CLINT and exceptions have none and the PLIC has priorities and a
    threshold for external interrupts only.
  - Several cores (harts) sharing memory. A critical section protects
    nothing from another core (ADR 0078), so this needs atomics (the `A`
    extension on riscv32, exclusive loads and stores on ARMv7-M) and a
    memory model of their own, and the rule for shared statics would gain
    a kind of context for code running on another core. On
    microcontrollers concurrency is mostly interrupts, which M4 covers.
  ADR 0094 says how ownership and references extend to both, as ADR 0078
  says for its own rule.
- A bound on execution time, the dual of the stack bound (M5.11, ADR 0123):
  the compiler proves a worst-case time for a body, and with it the time
  interrupts stay masked in a `critical` block. That cheaper form comes
  first: a ceiling on the instructions of a `critical` block says how long
  the latency of every handler can grow. The full form, with the priorities
  and ceilings above, would be a response-time analysis of the handlers, as
  RTIC's. The language already has the structure such a bound needs: no
  recursion on the target (ADR 0120), so the call graph is finite
  (ADR 0093), and, once the loop variants of M7 exist, a bound on every
  loop. Without a variant a loop has no bound and the analysis must say so
  and not guess. Not scheduled; needs a `Proposed` ADR reviewed before any
  implementation. Questions for it:
  - Where the cost of an instruction comes from: LLVM's scheduling model
    or the assembly that codegen emits, as the stack bound reads the frame
    sizes codegen measured (ADR 0123).
  - What the time depends on and the compiler cannot see: the wait states of
    flash, caches, bus contention. A Cortex-M3 has no cache, so a bound in
    cycles is plausible there; a target with a cache would need an
    assumption written in the `memory` block or no bound at all.
  - What the guarantee is worth on QEMU, which has no real timing: the
    tests could check the analysis against instruction counts, not against
    time.
  - Whether a bound is checked against a number the program states (an
    attribute such as `#[stack(N)]`, ADR 0122) or only reported.

  Raised 2026-11-20 by a user learning the language, as the one guarantee
  that follows from the structure the compiler already enforces.
- The MPU or PMP checked against the memory map. `memory` is checked today
  (the code's alignment, the stack's size and alignment, overflow of a
  region; ADR 0057), and the configuration of the Cortex-M MPU or the
  RISC-V PMP describes the same regions in another form, with sizes that
  are powers of two and aligned (the NAPOT form on RISC-V). The compiler
  could prove that the configured regions cover what the program uses,
  the stack bound (ADR 0123) included, and that nothing is reachable
  outside them. An extension of the checks of the memory map, not a new
  kind of check. Not scheduled; the first question for an ADR is whether
  the configuration is declared in the `memory` block, so that one source
  states both, or written as code and read back by the compiler. Raised
  2026-11-20.
- Invariants between fields and registers: a condition over the fields of a
  register or of two, such as "if `mode` is `Pwm` then `duty <= period`",
  checked the way division is (ADR 0007), at run time through the panic
  function, and removed where the compiler proves it. Pre- and postconditions
  as SPARK Ada has them, `requires` and `ensures` on a function, were part of
  this entry and became M8 on 2026-12-19 (see "M8 steps"); an invariant would
  be checked and proved as they are, so it waits for M8. Range types
  (Ada-inspired types, above) bound one value; this relates several.
  Reserved bits are already settled (zero in a literal, kept by a partial
  write; ADR 0059, 0060). Not specific to hardware, so the first question
  for an ADR is the roadmap's own: could it be a library in `comptime`,
  with errors as good as the compiler's? A `comptime` function cannot see
  the flow of the body that calls it. Not scheduled. Raised 2026-11-20.
- A wait with nothing to wake it: `wait_for_interrupt` (ADR 0086) in a
  program where no enabled interrupt with a handler can end it. ADR 0086
  settles the wake-up that is lost between a test and the `wfi`; this is the
  other question, whether any wake-up exists. It needs the compiler to
  follow which interrupts are enabled along the flow of the program, and
  the program can enable them by writing a register the compiler reads as
  data, so a proof would often be out of reach. Low priority; kept here so
  that the enabling of interrupts is not made harder to follow than it is.
  Raised 2026-11-20.
- The MMU itself, which the address spaces of "After M6" do not cover: they
  name the spaces and forbid mixing them, but prove no translation exists,
  nothing about permissions, and nothing about the TLB. ADR 0084 leaves
  paging out ("do not arise"), so nothing here is designed. Two parts, to
  be weighed against the roadmap's question of what `comptime` can do:
  - A static mapping (the identity map of the boot) built in `comptime`
    and checked there, including that no page is writable and executable
    at once. Probably a library.
  - The order of operations, which is the compiler's: using a mapping
    after writing its entry and before the TLB maintenance that makes it
    visible (`sfence.vma` on RISC-V, `tlbi` on AArch64), a fact about the
    flow of a body.
  Wait for the xv6 goal, the one program that needs it: with no program,
  the design would be a guess (as the placement of statics in a region,
  above, found no case in the tests). Raised 2026-11-20.
- Privilege modes as a property of the call graph: code declared for user
  mode never reaches an instruction, a CSR or a peripheral that only
  machine or supervisor mode can use, checked as the rule of ADR 0078 is
  (M4.5). ADR 0084 leaves modes out; the effect system above names "reads
  MMIO" and "safe in a handler" but not privilege, and could carry it. What
  each target gives differs (M, S and U on RISC-V; privileged and
  unprivileged thread mode on ARMv7-M), as for priorities. Wait for the xv6
  goal as well. Raised 2026-11-20.
- After M6: more architectures and the rest of the concurrency model.
  The order is a suggestion, and each step needs its own `Proposed` ADR,
  reviewed before any implementation:
  1. Priorities and ceilings, as RTIC's stack resource policy, as an
     analysis of the call graph that extends ADR 0093. Not a library:
     `comptime` cannot see the whole call graph. The targets differ (the
     NVIC has priorities; the CLINT of riscv32 has none; the PLIC has a
     threshold for external interrupts only), so what the language says
     must be what each target can give.
  2. A 64-bit target simpler than x86-64 first: riscv64 on QEMU `virt`. It
     forces pointer width to be a parameter of layout, types, the
     interpreter and the ABI (the note under M3), which is the costly part,
     and it reuses the CLINT and the PLIC, has an MMU (Sv39) to test
     addresses with, and has several harts (`-smp`) to test cores with.
  3. Address spaces as types: physical, virtual, bus (what a DMA engine
     sees, which differs from physical behind an IOMMU) and, on x86, port
     I/O; no implicit conversion between them (ADR 0008), and the type
     parameterized by the space once M6 exists. It reads ADR 0002 ("the
     physical machine is the only thing that exists") and ADR 0084 (paging
     does not arise) in a new way, so it needs an ADR of its own.
  4. A memory model and safe multicore: atomics and their ordering; what
     may cross from one core to another (a `comptime` predicate, since the
     language has no traits, in place of Rust's `Send` and `Sync`); statics
     of one core and statics shared by several; DMA that is not coherent
     with the caches; chips whose cores have different instruction sets.
     References and moves never cross contexts (ADR 0094), which keeps this
     smaller than it is in Rust.
  5. x86-64: its ABI, long mode, the IDT and GDT and the rings, boot by
     UEFI or Multiboot with the memory map coming from the firmware (the
     `memory` block is fixed today), port I/O, and TSO as its memory model.
     The note under M3 says it is not planned; amend it when it is.
  A question to ask of each, and of any new construct: could this be a
  library in `comptime` with errors as good as the compiler's? It is the
  compiler's when it needs an analysis of the whole program or of the flow
  of a body (ceilings, absence of data races, linearity), a primitive of
  the machine (an instruction, an ordering, an address space, a layout or
  a placement), or a guarantee and a diagnostic about hardware that a
  library cannot state as precisely (ADR 0002). It is a question to
  answer under "Alternatives considered" of the ADR, not a rule that
  rejects a proposal: ADR 0002 already chooses language constructs for
  hardware that `comptime` could partly express.
- Ada-inspired types for hardware. Representation clauses are bit-field
  structs (ADR 0059), whose fields are checked against their bits at
  run time through the panic function; what remains is range types
  checked the same way (ADR 0007, 0014), which a bit field could then
  have as its type, and possibly a `newtype` that keeps a distinct type
  with the same representation. Compatible with ADR 0008 (no implicit
  conversions) and with the no-runtime rule. Fixed point is out of scope
  for now. Needs a `Proposed` ADR reviewed before any implementation.
- Range-typed array indexes, as in Ada (`type Pin is range 0 .. 3`, an
  array indexed by `Pin`): when the index type is exactly the array's
  range, no bounds check is needed. A third way next to the checked and
  unchecked indexing of M2.1; part of the Ada-inspired types above. Handles
  into static arrays built on it would replace the raw pointers of linked
  data; M5.7 counted them (ADR 0117, reason 7): 6 sites (16 lines) in three
  programs of `tests/e2e/` (`structs`, `static_pointers`,
  `comptime_differential`), all of which test linked data by pointer on
  purpose, so none is an incidental use that handles would remove.
- Typestate for hardware, as Rust's `Pin<Input>` / `Pin<Output>` pattern:
  a conversion consumes the old value and returns the new type, so using
  an input pin as an output is a compile error. It needs the moves of
  M5 and no new type-system feature; M5.2's program is one, with a struct
  per state until M6 gives `Pin(comptime state: PinState)`.
- Placing a static in a named region of the memory map, for DMA buffers
  or memory with other properties, and statics left uninitialized so that
  they survive a reset. A region other than `data`'s holding initial
  values needs `_start` to fill more than one range. Region names are
  not items (ADR 0057), so how a static names its region is open: an
  attribute on the static naming a region would make region names
  visible to code, while a placement in the `memory` block naming the
  static would not. M5.7 counted what it would remove (ADR 0117, reason 6, a
  device reads memory at an address the program computes): 0 sites in `rt/`,
  `tests/boards/` and `tests/e2e/`. The tests' DMA buffers are locals and
  byte strings whose addresses a simulated device holds as numbers (reason
  9), so the idea has no case in the tests; that says nothing of a program
  for a chip.
- Reset code of the program, for boards that must run code before
  `.bss` and `.data` are initialized, such as setting up an external
  memory controller that holds them (ADR 0083 gives every program
  `core`'s `_start`). The open variant is a hook in assembly: a naked
  function of the program that `_start` calls before the loops, as
  `cortex-m-rt`'s `__pre_init`. A hook of compiled code would read
  statics not yet set, which is why `cortex-m-rt` deprecated its Rust
  `#[pre_init]`; a program-defined `_start` repeats the loops.
- Reading the values of the memory map from code (a region's origin and
  size, the stack's bounds), for example to check stack use. Until then a
  value both need is a `const` used in the block and in the code
  (ADR 0057).
- Returning a reference tied to the one reference parameter, as Rust's
  lifetime elision does (`fn get(r: &Buf) -> &u8`): accessors and chaining
  on `&mut self` with no lifetime ever written. ADR 0094 leaves it out of
  M5 to keep the first checker small, and says it breaks no program when
  added; the borrow analysis of ADR 0107 already tracks which borrows a
  local may hold, so a call's result takes the set of its argument. Built as
  M5.8 (ADR 0118); the evidence for it was
  - M5.5, where a method `&self -> &T` is the same shape; ADR 0113 says a
    getter returns a copy until this exists;
  - M5.7, where the references that stay raw pointers are counted. If most
    of them stay raw because the safe form returns or stores a reference,
    open an ADR for this (a `Proposed` one, reviewed first). Storing a
    reference in a struct is a larger step (it needs written lifetimes or
    regions) and is not part of this idea. Counted (ADR 0117): of 59
    candidate sites (reasons 2, 6, 7, 8) 53 are reason 8, 89.8 percent, above
    the 60 percent that ADR 0117 sets, so this idea is now a pending decision
    (see "After M5" below), with the caveat that 29 of those sites are
    functions returning a static byte string chosen by a value, not a
    sub-slice of an argument. Designed in ADR 0118 (Accepted): the scope
    is decided (the tied result, and a result with no reference parameter
    borrowing read-only static data), and built as M5.8. Recounted after its
    migration (the commands of M5.7): of the 53 sites of reason 8, 34 are now
    references and 19 remain: 12 slices or pointers stored in a `const` or
    `static`, 4 that hold or carry a stored slice (the field and the parameter
    of `Reader`, the local that reads the field, `widest`'s table), and the 3
    sites of `erebos_skip` (see "After M5" below). A reference that is
    stored is what still holds them.
  Splitting a `&mut [T]` in two halves in use together, as Rust's
  `split_at_mut`, is not part of M5.8 (ADR 0118, "What stays out"): ADR 0108
  leaves it out because the two references could be neither returned nor bound
  in pairs, and a function returns one reference.
- Effects in function types ("reads MMIO", "disables interrupts", "may
  panic"), for example to forbid some calls inside interrupt handlers.
  A type-system feature of its own; not scheduled. Revisit after M6.

### Suggested order of the deferred ideas

Written 2026-11-24, after M6.4a. A suggestion, not a schedule: every item
that changes the language still needs its own `Proposed` ADR, reviewed before
any implementation. The weight is an estimate of the layers touched and the
design left open (light: one or two layers and nothing open; medium: several
layers or an ADR with a few questions; heavy: a new analysis, a new target or
a design not yet agreed). Items already built are left out: returning a
reference (M5.8), typestate for hardware (M6.2), and "effects in function
types", which is the effect system below. Within a tier the order is by
dependency first, then from heavy to light; an item that others wait for goes
before them even when it is lighter.

**Tier 0: finish M6.** M6.4b (heavy: `if comptime`, `compile_error`, queries
on types), then M6.5 (medium: requirements, which use those queries).

**Tier 1: the loop family, one chain.** Items 1 to 3 became M7 on
2026-12-09 (see "M7 steps"), item 4 became M8 on 2026-12-19 (see "M8
steps"); 5 stays here.

1. Loop variants (heavy): a run-time check like division (ADR 0007) and a
   proof that removes the checks it can. Everything below that wants a bound
   waits for it. M7.2 and M7.3.
2. `for i in 0..n` (light): not blocked by the variants, and it makes most
   counting loops need none. M7.1.
3. Loop labels (light): independent of the rest. M7.1.
4. Pre- and postconditions, `requires` and `ensures` (heavy): reuse the
   proof that removes checks (item 1, ADR 0155); the first question for its ADR is
   whether a `comptime` library can do it. M8.
5. A bound on execution time (heavy): needs item 1 for loops, the stack
   bound for its shape (ADR 0123), and, for its full form, the priorities of
   tier 3. Its cheaper form, a ceiling on the instructions of a `critical`
   block, needs only item 1.

**Tier 2: checks on the machine, independent of one another.**

1. Reading the values of the memory map from code (light): the others of
   this tier use it.
2. The MPU or PMP checked against the memory map (medium): needs item 1 and
   an answer to where the configuration is declared.
3. Placing a static in a named region (medium): shares the open question of
   how code names a region with item 2.
4. Reset code of the program (light to medium): a hook in assembly called by
   `_start`; nothing depends on it.
5. Handlers with a frame (medium): the trap entry saves `mepc` and
   `mstatus`; needed by the xv6 goal, nothing else waits for it.

**Tier 3: the call-graph analyses, one chain.**

1. Function pointers (medium): they decide the rule of ADR 0078 for calls
   through a pointer, so they come before the effect system.
2. The effect system (heavy): annotations over the call graph; needs item 1
   to type a call through a pointer, and M6.5's `comptime` predicates are
   its nearest neighbour.
3. Priorities and ceilings (heavy): an analysis extending ADR 0093; the full
   response-time bound of tier 1 waits for it. Item 2 can carry its
   "safe in a handler" effect.
4. Privilege modes (medium): carried by item 2; waits for the xv6 goal.

**Tier 4: the target chain, from the "After M6" list.** Each step needs the
one before it, in this order: riscv64 on QEMU `virt` (heavy: pointer width
becomes a parameter of layout, types, the interpreter and the ABI), address
spaces as types (medium, needs M6), a memory model and safe multicore (heavy,
needs the atomics of the new target and tier 3's priorities), x86-64 (heavy).
The MMU (heavy) and a wait with nothing to wake it (low priority, the one
that is hard to prove) wait for this tier and for the xv6 goal, as their
entries say.

**Tier 5: types for hardware and tools, after the language is stable.**

1. Range types (medium), then range-typed array indexes (light, on top of
   the range types), then a `newtype` if wanted.
2. Tests of a program's own code (medium): an ADR first; independent, but
   best after M6.4b, since `comptime` assertions are what tests replace.
3. Deferred formatting for logs (medium): needs `comptime` to build the
   table, so after M6.4b.
4. Warnings (medium): the never-ending loops among them are easier after
   tier 1's variants.
5. A compiler server for AI agents (heavy), the generator of random programs
   and its reducer (heavy) and the docs and UX phase: kept as the decisions
   already taken say, after the roadmap stabilizes and, for the docs, after
   x86-64. They depend on nothing above, and nothing depends on them.

## Notes for M2

- Struct and array literals are built in a temporary and then copied into
  their variable. Building them in place would save a copy at `-O0`; `-O`
  already removes it.
- A large argument is copied by the caller and, if it is a variable,
  that copy is all there is; a temporary argument could be passed without
  the copy. `-O` removes most of it already.

## Pending decisions

Questions accepted ADRs leave to a later step, to settle in that step's
ADRs:

- **M3** (M3.2 to M3.4b for peripherals, M3.5 for the target):
  - `peripheral` blocks must express what an SVD file describes, so that
    a `svd2erebos` can generate them. Access modes, offsets and widths
    are settled (ADR 0058); fields at bit positions, enums in fields and
    defaults used as reset values (ADR 0059), the six `oneTo*`/`zeroTo*`
    write effects and read effects (ADR 0060); alternate registers
    (ADR 0061); register arrays and clusters (ADR 0064), field access
    modes (ADR 0065) and peripherals over others (ADR 0066). The SVD
    files of the ESP32-C3, GD32VF103 and CH32V003 were surveyed
    (ADR 0067): `derivedFrom` is several peripherals of one type, and
    the write effects without a neutral value (`clear`, `set`,
    `modify`), the reset value of a register without fields, arrays of
    bit fields and arrays of peripherals are not added, none of the
    three using them.
  - M3.4b: settled by ADR 0070 (`erebos svd`, a subcommand writing
    Erebos source, the compiler never reading SVD; XML read with
    `roxmltree`; the ESP32-C3's file and a hand-written one of QEMU
    `virt` in the tests), 0071 (names, keywords and names that meet) and
    0072 (each construct; what has no declaration declared as close as
    possible, with a comment and a warning; access values that are no
    SVD value read as absent; `over` computed from the file).
  - A second target, so that riscv32 assumptions are found before they
    spread: ARM Cortex-M on QEMU (`mps2-an385` or `lm3s6965evb`) is
    32-bit like riscv32, so `usize` keeps its width, and is where most
    microcontrollers are. Today the target is fixed in several places:
    `POINTER_BITS` and `WIDEST_ACCESS_BITS` are constants
    (`src/target.rs`), the ABI is riscv32's alone (`src/codegen/abi.rs`,
    ADR 0025), and `_start`, the linker script and LLVM's initialization
    are written for RISC-V (ADR 0012, 0030); the 64-bit division of
    `core` exists because RV32 lacks it (ADR 0020). Decided: the second
    target is M3.5, which makes those places a per-target description;
    M3.1 took the board out of the target (ADR 0057). A
    64-bit target, such as x86-64 bare metal, would also make the
    pointer width a parameter of layout, types and the compile-time
    interpreter; it is not planned (ADR 0002, 0010).
  - M3.5: settled by ADR 0073 (one description per target, chosen with
    `--target`, riscv32 by default; pointer width and widest access
    stay shared constants, checked per target), 0074 (`thumbv7m-none-eabi`
    on QEMU `mps2-an385`: a two-word vector table before `_start`, ARM
    unwind tables discarded, the EABI's memory functions in `core`),
    0075 (aggregates across calls in the AAPCS, as clang lowers them),
    0076 (64-bit division a call to `core` that code generation emits
    where LLVM would call the EABI's functions; riscv32 unchanged) and
    0077 (test programs reach their machine through a board module per
    target, which the harness supplies; semihosting on ARM).
- **M4** (M4.1 to M4.5):
  - The concurrency model spanning M4 and M5 is ADR 0078: contexts
    (thread, handler, unmaskable), one priority level, `critical`
    blocks, and the rule for shared statics, checked from M4.5; M5 and
    priorities only add to it. Calls through function pointers are left
    to the step that adds them, with the constraint the ADR states.
  - M4.1: settled by ADR 0079 (inline assembly), 0080 (`core::arch`)
    and 0081 (fences, amending ADR 0023).
  - M4.2: settled by ADR 0083 (`_start` a naked function of
    `core::arch`, found by path; `sym entry`; no reset code of the
    program; the thumbv7m vector table's words emitted by the compiler
    in `.vector_table`), which supersedes 0012 and amends 0030, 0052,
    0057, 0074 and 0079.
  - M4.3: settled by ADR 0084 (handlers: `core::arch::Vector`, which are
    unmaskable, which must return `!`), 0085 (the table on each target,
    the riscv32 trap entry with `mtvec` direct, default handlers, which
    are not contexts of ADR 0078), 0086 (`_start` masks, the portable
    items, how `critical` lowers, the wait) and 0087 (`#[align(N)]` on
    functions).
  - M4.4: settled by ADR 0089 (`#[interrupts]` on one enum; vectors on
    thumbv7m, a list for the program on riscv32), 0090 (the table's length,
    a word with no variant, default handlers for lines, the origin's
    alignment per program), 0091 (`core::arch::nvic_*` on thumbv7m; the PLIC
    and its dispatch are the program's) and 0092 (`erebos svd` writes the
    enum; the milestone programs).
  - M4.5: settled by ADR 0093 (a new layer, `analysis`, over the whole
    program's MIR before any dump of it; one error per place, with the path of
    calls from the context; only what a body does at run time names a static,
    so a pointer from a `const` is a raw pointer, and the way out).
  - Not in M4: priorities and nesting (ADR 0078, "What later steps may
    add"); function pointers.
- **M5** (M5.1 to M5.9). The model is ADR 0094: affine by default and
  linear opt-in, `#[copy]` opt-in, second-class references, the analyses
  of one body before evaluation, no `const` of a non-copy type and no move
  out of a static. ADR 0095 is the validator of M5.1. Left to each step:
  - M5.2: settled by ADR 0096 (`#[copy]` on structs and enums with
    payloads, which types are copy, no `const`, `comptime` value or `[v; N]`
    of a non-copy type), 0097 (moves out of locals and their fields and out
    of payloads bound by `match`, not out of array elements, places through
    pointers or statics; `match` does not move its scrutinee; assignments
    and `&raw` after a move; the diagnostics), 0098 (`move` operands with
    their spans, kinds in MIR types, `match` on a non-copy place, the rules
    M1 to M4, amending ADR 0095 and 0042) and 0099 (`query` runs the
    analyses of one body after building it, amending ADR 0063; the analysis
    of moves). The tests get `#[copy]` only where they need it.
  - Not yet scheduled: a binding of a non-copy type inside an or-pattern
    nested in a payload, an error from M5.2 (ADR 0097), allowed once a
    program needs it, for instance through a hidden local recording which
    alternative passed.
  - M5.3: settled by ADR 0101 (`#[linear]` on structs only, enums linear by
    holding a linear value; no static, array or write through a pointer of a
    linear type; `extern fn` and `#[export]` may take and give them), 0102
    (what gives and consumes a linear value, a test of the tag included;
    owed at returns only, not on paths that do not return; overwrites
    rejected; the built-in `end`, where every field is visible) and 0103
    (`new` and `end` in MIR, the rules L1 to L4, the analysis of linearity
    over every local, temporaries included; amending 0095, 0097, 0098 and
    0099).
  - Not yet scheduled, from M5.3: `#[linear]` on enums with payloads, if a
    program needs it (ADR 0101); statics of linear types, which M5.6 kept
    out (ADR 0115: nothing moves out of a static); arrays of linear types,
    once elements can be moved out.
  - M5.4 is split in three (M5.4a to M5.4c), each with its ADRs and its
    program.
  - M5.4a: settled by ADR 0105 (the types and expressions; `(*r).f` and
    `(*r)[i]`, no automatic dereference; `&` of a value that is not a place
    borrows a local of its own, `&mut` of one an error; where a reference may
    be written, and the `if`, `match` or block whose value is one; `&mut T` to
    `&T` where ADR 0024 converts, amending ADR 0008; casts to raw pointers
    only; no comparison; `&*p` through a pointer that is not volatile;
    references in `extern fn`, `#[export]` and `#[naked]` signatures, passed
    as pointers; no move out of and no linear write through a reference),
    0106 (a borrow lasts until the last use of what holds it; fields of one
    struct do not overlap, elements of one array always do; the conflicts;
    a `&mut` argument lent by a reborrow; raw pointers not followed;
    `analysis::borrow-conflict`) and 0107 (`Ty::Ref`, `Rvalue::Ref`, the
    rules R1 to R3, what MIR building writes, the analysis over the locals
    that may hold a borrow and their liveness; amending 0095, 0098, 0099).
  - M5.4b: settled by ADR 0108 (`&[T]` and `&mut [T]`, laid out and passed
    as raw slices, `extern fn` and `#[export]` included; `&[T; N]` converts to
    `&[T]` where ADR 0024 applies, amending ADR 0008; `(*s)[i]` checked, `len`
    of a reference reading nothing and moving nothing; `&*s` and `&(*s)[i]`
    from a raw slice that is not volatile; sub-slices as a range in an index,
    `a..b`, `a..` and `..b`, a place of type `[T]` borrowed with `&`, `&mut`
    or `&raw`, checked with the cause `IndexOutOfBounds`; no split of a
    `&mut` in two halves; elements and sub-slices of one slice always overlap)
    and 0109 (a reference to a slice in MIR; places of type `[T]`, `Index` on
    them and the projections `Subslice` and `ConstSubslice`; the conversion as
    a `Ref`; S7, T1, T2, T5, R3 and the rule U1; the paths of the borrow
    analysis).
  - Not yet scheduled, from M5.4b: splitting a `&mut [T]` in two halves in
    use together (deferred ideas, with returning a reference); `base[..]` and
    `base[a..=b]`, which can be added without breaking programs (ADR 0108).
  - M5.4c: settled by ADR 0110 (`&` and `&mut` of a `static mut` and an
    `extern static mut`, a borrow being a place of ADR 0093 and a use of the
    reference none; a `break` with a reference out of a `critical` block is
    `ty::reference-position`, closing ADR 0094's argument; references to
    peripherals, clusters and elements of cluster arrays, of the peripheral
    type; volatile references `&volatile T` and `&mut volatile T`, made by
    borrowing a volatile place, with no conversion to or from references that
    are not volatile; registers, register arrays and bit fields stay without
    an address), 0111 (statics and peripherals are roots of the borrow check,
    parts of one peripheral always overlap, two peripherals when their bytes
    meet; a call conflicts with a borrow of a static or a peripheral in use
    when a function it reaches accesses it against ADR 0106's table,
    `analysis::borrow-conflict-in-call`) and 0112 (`Ref` carries volatility,
    T5 and R3 changed, the rule R4 for the temporaries holding a static's or
    a peripheral's address; the roots of the borrow analysis; the analysis
    `call_borrows` over the whole program).
  - Not yet scheduled, from M5.4c: registers and clusters of one peripheral
    compared by their bytes in the borrow check, instead of always
    overlapping (ADR 0111); a `break` with a reference out of `critical`
    accepted when the reference holds no borrow of a static (ADR 0110).
    Either can be added without breaking programs.
  - M5.5: settled by ADR 0113 (`impl` blocks in the module that declares a
    struct, an enum or a peripheral type, several per type; the receivers
    `self`, `mut self`, `&self` and `&mut self`; `Self`; every function of a
    type called as `T::f(...)`, none named by `use`; names of built-ins
    allowed for them; visibility as for items; symbols `ring.Ring.push`; what
    a getter is until references are returned) and 0114 (`x.f()` makes its
    receiver from `x`, or from `*x` through a reference, as `P`, `&P` or
    `&mut P`, amending ADR 0008; the receiver runs first and no two-phase
    borrow; fields, indexes and ranges through a reference, `r.f` and `r[i]`,
    amending ADR 0105; raw pointers unchanged; nothing new in MIR).
  - Not yet scheduled, from M5.5: an `impl` in another module than its
    type's, as for a peripheral type generated by `erebos svd` (M5.6 did not
    need it, ADR 0115); the receiver's borrow taken after the
    arguments (two-phase), so that `v.push(v.len())` is accepted; volatile
    receivers; associated constants and types. Each can be added without
    breaking programs (ADR 0113, 0114).
  - M5.6: settled by ADR 0115 (a context owns a peripheral or a `static mut`
    when it is the only context that reaches it, read off the call graph;
    the handle to a peripheral is a reference to it, with no token and
    nothing taken once; a value two contexts use is shared through a static,
    assigned in `critical`, with no transfer of ownership; peripherals join
    the rule of ADR 0078 and 0093 as whole devices, a peripheral shared
    through another whose bytes meet it,
    `analysis::unprotected-peripheral` and `analysis::unmaskable-peripheral`;
    programs that name peripherals keep their meaning and are checked).
  - Not yet scheduled, from M5.6: registers and clusters of one peripheral as
    separate units of the rule, as for the borrow check (ADR 0111); a
    `replace` on statics that moves the old value out, which would let a
    static hold a linear value (ADR 0101), or any other move of a value from
    one context to another. Either can be added without breaking programs
    (ADR 0115). Until then a driver that starts a linear transfer in the
    thread and finishes it in a handler (M5.3's `Transfer`, a DMA driver)
    keeps its state in a static that is not linear; M5.7 measured the DMA
    buffers of the tests and found none that needs it (ADR 0117, reasons 6
    and 9).
  - M5.7: settled by ADR 0116 (`assert` takes a `&[u8]` message, the panic
    function a `&core::PanicInfo`) and ADR 0117 (the rule for `rt/`, the
    boards and the e2e programs, the nine reasons a raw pointer stays,
    `board::print`, the measurement). The counts are under "After M5" below.
  - Typestate written `Pin(comptime state: PinState)` waits for M6; M5.2's
    program uses one struct per state.
  - M5.8: settled by ADR 0118 (a returned reference, tied to the one reference
    parameter or borrowing read-only static data; `ty::reference-return` and
    `analysis::returned-borrow`). Its plan is `.claude/plans/M5.8.md`: the
    cluster on thumbv7m is the CMSDK dual timer, declared by its program, and
    the programs on QEMU are one portable program and one per target for what
    needs a device. The counts are under "After M5" below.
  - M5.9: settled by ADR 0119 (`unsafe { }` and `unsafe fn`; five unsafe
    operations: an access through a raw pointer, `asm`, a call to an `extern
    fn` or a `#[naked]` function, an access to an `extern static` and a call to
    an `unsafe fn`; `static mut` stays safe, as ADR 0093 checks it; an unused
    block is an error; `enable_interrupts` an `unsafe fn` with a convention for
    its callers; checked in type checking by `src/ty/unsafety.rs`). Its plan is
    `.claude/plans/M5.9.md`. The count of blocks and `unsafe fn`s is under
    "After M5" below.
  - Not in M5: references stored in structs (ADR 0094); function
    pointers; priorities and several cores, to which ADR 0094 says how it
    extends.
- **After M5**, from the measurement of M5.7 (ADR 0117), recounted after M5.8
  (ADR 0118). What stays a raw pointer in `rt/`, `tests/boards/` and
  `tests/e2e/`: 729 lines and 351 sites in 77 files (886, 385 and 89 after
  M5.7; 1587, 538 and 112 before it; the sites are declarations of raw type
  and the `&raw` expressions that flow into none, counted as the plan
  `.claude/plans/M5.7.md` records, step 7, with the same commands, so the
  three measurements compare). The programs M5.8 added to `tests/e2e/`
  (`returned_references`, `uart_chain_riscv32`, `uart_chain_armv7m` and
  `returned_references_c`) write no raw pointer: they add no line, site or
  file. By reason, as sites (lines), with M5.7's count beside: 1 the test's
  subject 97 (121), as before; 2 an analysis rejected the reference 0, as
  before; 3 a signature fixed by another caller 26 (15), as before; 4 an
  `asm` operand 1 (1), as before; 5 a fixed address outside a peripheral 96
  (101), as before; 6 device memory at a computed address 0, as before;
  7 linked data 6 (16), as before; 8 a reference returned or stored 21 (47),
  19 (45) without the two fields of `core::PanicInfo`, from 55 (204) and 53
  (202); 9 reinterpreting memory 104 (428), as before. Only reason 8 moved:
  M5.8 removed 34 of its sites and 157 net of its lines, all in `tests/e2e/`.
  `aapcs_c.ers` alone is 373 of the lines and 55 of the sites.
  - `unsafe`, counted after M5.9 (ADR 0119, Consequences), in the same three
    directories, as the plan `.claude/plans/M5.9.md` records, step 9, with the
    commands. ADR 0117's count of raw pointers is unchanged by the migration:
    `unsafe` marks where a raw pointer is used, not where one is declared, and
    no declaration moved (729 lines, 351 sites, 77 files, as above). The one
    program added since, `unsafe_boundary` (M5.9's step 8), writes 3 lines and
    2 sites of reason 1 in 1 file: 732 lines, 353 sites, 78 files now.
    `unsafe` blocks, `unsafe fn`s and files that write `unsafe`: `rt/` 36, 17
    and 3 of 4; `tests/boards/` 4, 0 and 2 of 2; `tests/e2e/` 820, 1 and 118 of
    177; 860 blocks and 18 `unsafe fn`s in all. (`rt/`'s `unsafe fn`s are
    `enable_interrupts` of each target, `memcpy`, `memmove`, `memset` and the
    twelve `__aeabi_*` entry points that call them; `tests/e2e/`'s is `fill` of
    `unsafe_boundary`.) The operations the blocks cover, as the compiler counts
    them (one `ty::unsafe-required` per operation when the `unsafe` of every
    block is removed, ADR 0119), numbered as the ADR does; a block can hold
    several, so 1049 operations are in 860 blocks. Operations of `rt/` and
    `tests/boards/` are counted once per file: the two `rt/arch/` files and
    the two boards are each for one target, and `tests/e2e/` once per
    program, on the first target it runs on:

    | operation | `rt/` | `tests/boards/` | `tests/e2e/` | total |
    |---|---|---|---|---|
    | 1 access through a raw pointer | 10 | 6 | 362 | 378 |
    | 2 `asm` | 15 | 1 | 84 | 100 |
    | 3 call of an `extern fn` or a naked function | 0 | 0 | 508 | 508 |
    | 4 access of an `extern static` | 0 | 0 | 7 | 7 |
    | 5 call of an `unsafe fn` | 13 | 0 | 43 | 56 |
    | total | 38 | 7 | 1004 | 1049 |

    In `tests/e2e/`, operation 3 is 500 calls of an `extern fn` and 8 of a
    naked function, and 117 programs hold the 1004 operations. The raw
    pointer accesses of `rt/` and the boards are `core`'s memory functions
    (5), the NVIC registers (5) and the two boards' UART and finisher
    registers (6): reasons 3 and 5 of ADR 0117. A review of a program's soundness
    starts from these 860 blocks and 18 functions (a search for `unsafe`
    finds them, C and naked functions included).
  - Recursion, counted after M5.10 (ADR 0120, Consequences) by the compiler,
    on the tree before the migration (commit `24981a6`) with the check of
    `analysis::recursion` taken from M5.10's step 3, as the plan
    `.claude/plans/M5.10.md` records, step 4, with the commands. Errors, each
    one a cycle: 52, all of one function that calls itself, and none of two or
    more that call each other, so 52 functions. `rt/` 0, `tests/boards/` 0
    (both are in every one of the 161 programs of `tests/e2e/`, on both
    targets), `tests/svd/chips/` 0 (the ESP32-C3's), `tests/layout/` 0,
    `tests/e2e/` 45 (in 45 of the 161 programs, each counted on the first
    target it runs on; the other target finds the same ones) and `tests/ui/` 7
    (in 7 of the 731 programs; the check runs on the 346 that reach it, the
    others stop on an earlier error or at a stage before MIR). In `tests/e2e/`:
    29 recursive `print_u32` (28 programs, and `uart::print_u32` of `modules`),
    14 recursive `print_u64`, `fib` of `functions` and `walk` of
    `returned_references`. In `tests/ui/`: `fib` of `typeck_calls`, `pass` of
    `typeck_bit_struct_values`, `last` of `returned_references` and of
    `returned_references_mir`, `recurse` of `call_borrows_accepted`,
    `recursive` of `shared_static_accepted` and `spin` of `shared_static_path`.
    The text searches of M5.10's steps 1 and 2 found the same 52 (45 and 7).
    The "about 55 programs" of the table above was an estimate from a text
    search, before the check existed: the compiler finds 43 programs with a
    recursive digit printer (29 and 14). Step 1 migrated 62 programs, 21 of
    them with a digit loop that did not recurse. The compiler does not see
    what the searches found in `tests/ui/impl_errors.ers`, `parse_try.ers` and
    `typeck_pointer_index_errors.ers`, which stop before the analyses (at the
    `hir`, `ast` and `typeck` stages), nor the snippets embedded in `tests/*.rs`
    and the `print_u64` that `tests/common/generator.rs` writes into every
    generated program (not files of these directories; step 3 rewrote it).
  - `#[stack(N)]` and `nostack`, counted after M5.11 (ADR 0122, "Programs
    migrated"; the plan `.claude/plans/M5.11.md`, steps 4 and 7, has the method).
    The migration added 231 `#[stack(N)]` attributes: 5 in `rt/` (`_start` on both
    targets, the riscv32 trap entry, `__aeabi_uldivmod` and `__aeabi_ldivmod`), 220 in
    28 programs of `tests/e2e/` and 6 in `tests/elf.rs`. By kind: 211 on an
    `extern fn` (208 in `tests/e2e/` in 24 programs, 3 in `tests/elf.rs`), 17 on a
    naked function (5 in `rt/`, 9 in `tests/e2e/`, 3 in `tests/elf.rs`) and 3 on the
    `main` of the programs whose `asm` pushes (`handler_registers_*`,
    `handler_stack_armv7m`). ADR 0122 expected about 210. The generator of ADR 0068
    writes 10 more in every generated program, from one line of
    `tests/common/generator.rs`. The numbers of an `extern fn` come from
    `clang -fstack-usage` on its C definition at both levels, the larger one, plus
    the depth of the Erebos functions it calls back as the report gives them: step 7
    replaced 79 numbers (77 in `tests/e2e/`, 2 in `tests/elf.rs`) that step 4
    had set with 256 bytes for those functions. 25 lines gained `nostack`, where
    the template does not touch the stack (`tests/e2e/`, `tests/e2e.rs`,
    `tests/elf.rs`). `tests/boards/`, `tests/svd/chips/`, `tests/layout/` and the
    snippets of `tests/rejected.rs` needed none. The bound rejected no program for
    a missing number or a stack too small (the boards declare 1 MiB), and the
    machine's calls of the 167 programs of `tests/e2e/` (524 builds, each on the
    targets it runs on, at both levels) are all edges of the report's lines.
  - Marking the dereference of a raw pointer, since the language had no
    `unsafe` (ADR 0030): moved here from M5, as ADR 0117 says, whatever the
    counts. The question was whether what remains is rare and local enough to
    be marked. What remains is mostly not rare: 729 lines in 77 files, but
    the sites in the programs that exist to test raw pointers (reasons 1, 9:
    201 of 351) are the point of those tests, and reasons 3 to 5 (123 sites)
    are `core`'s memory functions, the boards' registers and `asm`. Settled:
    the user decided (2026-11-15) to mark it before M6, and ADR 0119
    (Accepted) built it as M5.9, for the dereference of a raw pointer and for
    four more operations the checks do not cover. The count above is what
    marks the language now.
  - Returning a reference tied to the one reference parameter (deferred
    ideas): of the 59 candidate sites (reasons 2, 6, 7, 8) that M5.7 counted,
    53 were reason 8 without `PanicInfo`'s fields, 89.8 percent, which was
    above the 60 percent that ADR 0117 sets, so this became a pending
    decision, settled by ADR 0118 (Accepted; its scope decided with the user,
    a step of its own, M5.8, after M5.7 and before M6, with the migration and
    a recount). M5.8 built it and moved 31 return types (the 29 that return a
    byte string chosen by an enum, an integer or a `bool`, which ADR 0118
    ties to read-only static data, and `rest` and `part`, which return a
    sub-slice of their argument), the parameter `s` of `part` and the
    operands of `slice(..)` in `rest` and `part` to references: 34 sites.
    What reason 8 still holds, 19 sites (45 lines) in `tests/e2e/`, by
    kind: 12 `const`s and `static`s that store a slice or a pointer (7 byte
    strings: `HEX_DIGITS` in `command_decoder`, `memory_map`, `memory_map_ram`
    and `print`, `TOPICS`, `GREETING`, `EVENTS`; 2 arrays of byte strings:
    `MESSAGES` of `print`, `INPUTS`; 2 arrays of pointers to peripherals:
    `TRANSPORTS` of `plic_virtio` and `svd_virt`; 1 pointer to a peripheral:
    `CONSOLE`), 3 parameters (`erebos_skip`'s `s`, `widest`'s `table`,
    `reader`'s `text`), 1 return type (`erebos_skip`), 1 field
    (`Reader.text`), 1 local (`digits::next`'s `text`) and 1 operand of
    `slice(..)` (`erebos_skip`); plus `PanicInfo`'s two fields in `rt/`. They
    are the references the language does not store (ADR 0094); `erebos_skip`
    is called from C, and M5.8's step 9 left it raw as the subject of
    `slices.ers`, so by that reading its 3 sites are reason 1 and reason 8
    holds 16 (43 lines). Reason 2 has no case, neither in M5.7 nor now: no
    program was rejected by the borrow check, the check of moves, the rule
    of shared statics or the rules of a returned reference when it moved to
    references.
  - A static placed in a named region and handles with range-typed indexes
    (deferred ideas): counts in their entries (reason 6: 0 sites, reason 7:
    6 sites).
- **M6** (ADR 0124 sets the model, and assigns each question below to a step;
  the directions agreed with the user on 2026-11-17 are under "M6 steps"):
  - M6.1: settled by ADR 0125 (types as values), 0126 (`comptime` parameters
    and instances) and 0127 (`unsafe` in generic bodies, the question ADR
    0119's Consequences left: a block is `ty::unused-unsafe` only when no
    instance uses it, and a function's `unsafe` never depends on a `comptime`
    parameter). ADR 0124 settles the return syntax: `-> T`, not ADR 0027's
    Zig-style `fn max(comptime T: type, a: T, b: T) T`, since by ADR 0015 a
    function without `->` returns `()`. Its plan is `.claude/plans/M6.1.md`.
  - M6.2: settled by ADR 0129 (types made by functions: one per function, its
    final expression, every parameter `comptime`, the type is the instance,
    named `Ring(u8, 64)`, members computed after it is made), 0130 (functions
    of a made type, made on demand; paths through type values), 0131
    (`#[copy(cond)]` and `is_copy`), 0132 (a reference as a `comptime` type
    argument, the question ADR 0127's example left against ADR 0105), 0133
    (the size of a type built at compile time, which closes the `Result(T, T)`
    abort found while closing M6.1), 0134 (pointers to types that reach a
    failed value stay erroneous, ADR 0048 kept) and 0135 (a `comptime`
    expression or array length in a run-time body exempts nothing from ADR
    0120, the question M6.1 left). Its plan is `.claude/plans/M6.2.md`.
  - M6.3: settled by ADR 0138 (`!` as a payload type: variants without a value,
    `match` coverage, `?`, layout and `is_copy(!)`), 0139 (`Option` and `Result`
    made by functions of `core`, their names, how `?` recognizes them, and the
    form their calls keep) and 0140 (paths through a call that gives a type, in
    expressions and type positions; variants of made enums shown as `.V`). Its
    plan is `.claude/plans/M6.3.md`.
  - M6.4b: settled by ADR 0143 (`if comptime`: only the branch taken is checked
    and compiled, in every function), 0144 (`compile_error(&b"..")`, one
    diagnostic for each instance), 0145 (eight built-in queries on types, as
    `is_copy`) and 0146 (at most 100,000 signatures, `ty::too-many-instances`).
    Its plan is `.claude/plans/M6.4b.md`.
  - M6.4a: settled by ADR 0141 (nesting of compile-time evaluations: a limit of
    256 on the height of an evaluation in the graph of what needs what, the same
    whatever the order of the items, in place of ADR 0129's 64 nested members;
    `eval::nesting-depth`) and 0142 (holding an instance only delays, so no type
    stays failed for it; only the first instance past the depth is reported).
    Finite chains through one maker come with `if comptime` in M6.4b. M6.4 was
    split in two on 2026-11-23, M6.2 having grown too large; ADRs and findings
    written before say M6.4. Its plan is `.claude/plans/M6.4a.md`.
  - M6.5: settled by ADR 0147 (compile-time functions, `comptime fn`: never
    compiled for the target, may recurse, a call at run time is
    `ty::comptime-fn-at-run-time`), 0148 (seven queries on the fields and
    functions of a type, a name written as an identifier, visibility from where
    the query is written, `eval::member-query`) and 0149 (requirements: `where`
    with a list of `comptime` expressions of type `bool`, evaluated once per
    list of `comptime` arguments before the instance is made, the first false
    one reported at each call as `ty::requirement-not-met`). No trait system:
    the body is still checked only when instantiated. 0150, found while
    building it, lets a recursion that only compile time runs, which 0120 and
    0149 allow, pass the stack bound. Its plan is `.claude/plans/M6.5.md`.

Documentation owed:

- The informal grammar reference ADR 0004 asks for in `docs/`; with
  `comptime` precedence and expressions inside types, it is overdue.

## Status

- Environment ready and verified (ADR 0011): an `inkwell` + LLVM 22 smoke test
  emitted a valid `riscv32` object file, and a hand-written assembly program
  linked with `ld.lld` booted on QEMU `virt`, printed over the UART at
  `0x1000_0000` and exited through the test finisher at `0x0010_0000`
  (ADR 0010).
- **M0 done.** `erebos build` runs lexer, parser, HIR lowering, type
  checking, MIR building, LLVM codegen and `ld.lld`; the result boots on QEMU
  through the provisional `_start` (ADR 0012) and is checked by `tests/e2e.rs`.
- **M1 done.** Programs with functions, recursion, loops, branches, integer
  arithmetic and volatile pointers print over the UART and exit QEMU through
  the test finisher; end-to-end tests compare their output and exit code.
  The language is Turing-complete.
- **M2.1 done.** Structs, arrays, checked and unchecked indexing, `&raw`,
  C layout with `#[packed]` and `#[align(N)]`, layout queries, and the
  volatile guarantees of ADR 0023. The milestone program, a ring buffer on
  the stack, runs on QEMU; layouts are checked against clang, and volatile
  accesses in LLVM IR with and without `-O`. `rt/` provides `memcpy`,
  `memmove` and `memset`.
- **M2.2 done.** Structs and arrays cross calls by value with the riscv32 C
  ABI (ADR 0025), and `extern fn` declares functions defined elsewhere
  (ADR 0026). The milestone program exchanges aggregates of every size
  class with C code compiled by clang, in both directions.
- **M2.3a done.** Erebos runs code at compile time in the Zig model
  (ADR 0027): a MIR interpreter with the target's semantics computes
  constants, `comptime` expressions and checks, array lengths and
  `#[align]` arguments, on demand and with cycles reported (ADR 0028,
  0029). The milestone program computes a CRC-32 table at compile time and
  checks a message on QEMU; a differential test compares 21 functions run
  by the compiler and on the target, and builds are reproducible.
- **M2.3b done.** Statics (`static`, `static mut`, `extern static`) get
  their initial values at compile time and may point at each other through
  relocations; `_start` zeroes `.bss` and copies `.data` from an image laid
  out as on a board with flash (ADR 0030). Byte strings and slices, with
  checked element access, `len`, `slice` and messages in `assert`
  (ADR 0031). Shift amounts, divisors and indices known at compile time are
  checked, not only literals (ADR 0032); `!` is no longer a type of memory
  (ADR 0034); pointer comparisons at compile time give the run-time answer
  or an error. The milestone program prints byte strings and numbers on
  QEMU through a `print` function taking a slice, with its messages in a
  static table; an ELF test checks where statics go and the symbols
  `_start` relies on.
- **M2.4a done.** Enums with an explicit integer type and explicit values
  (ADR 0035), stored, passed and accessed through volatile pointers as
  that integer, checked against C23 enums in layout and across calls.
  `match` on integers, `bool` and enums (ADR 0037), with literal, constant,
  variant, `let` and or-patterns, compiled to a switch; a differential
  test checks that it runs alike at compile time and on the target. Every
  `match` is exhaustive, and dead arms are errors. An enum value that is
  no variant is defined, and a `match` without a catch-all arm calls the
  panic function on one (ADR 0036). The milestone program runs a state
  machine over a byte string of events on QEMU, printing each transition,
  and checks the same machine in a `comptime` block.
- **M2.4b done.** Enum variants carry payloads of one or more positional
  values (ADR 0039), laid out as a C union of structs that each start with
  the tag, checked against clang in layout and across calls, where they
  pass as aggregates; `!` is no payload type. `match` reaches payloads
  through nested variant patterns (ADR 0040), with exhaustiveness and dead
  arms checked over every position by the usefulness of patterns, at most
  three missing values listed, and compiles to a decision tree of
  switches; or-patterns may bind variables when every alternative binds
  the same ones (ADR 0041). A differential test runs nested matches alike
  at compile time and on the target. The milestone program decodes a
  stream of command bytes into messages with payloads on QEMU, dispatches
  them with nested and or-patterns, printing each action, and checks the
  decoder in a `comptime` block.
- **M2.4c done.** A `match` on an enum with payloads is tested arm by
  arm (ADR 0042): a switch on the tag, then per variant a chain of the
  alternatives naming it, in arm order, ending in the first catch-all arm
  or a call to the panic function, so that its code is linear in its
  patterns; a `let` is copied where its position is reached, and the first
  matching alternative binds. Exhaustiveness and dead arms examine once
  the values the remaining arms do not tell apart, and the search for
  missing values stops at the fourth: three are listed, then "and more"
  (ADR 0043). A test generates matches over 32 positions, whose checks and
  code grew exponentially, and bounds their MIR; a differential test runs
  smaller ones alike at compile time and on the target. The milestone
  program runs such matches on QEMU, at both optimization levels, printing
  the arm each input takes, and checks the same arms in a `comptime` block.
- **M2.5 done.** A variant may be named by the expected type, `.Run` or
  `.Write(3, 4)`, in expressions and patterns, wherever a literal takes its
  type but in the operand of `as` (ADR 0044). `Option(T)` and `Result(T, E)`
  are built-in enums with payloads, one per set of type arguments, with a
  `u8` tag and no niches, checked against clang in layout and across calls
  (ADR 0045); `!` is not a type argument until M6. The `?` operator returns
  a `.None` or an `.Err(x)` from the function, with the same error type and
  no conversion, and calls the panic function on a tag that is no variant
  (ADR 0046). A differential test runs options, results and `?` alike at
  compile time and on the target. The milestone program parses decimal
  numbers from a static table of byte strings into
  `Result(u32, ParseError)`, combining checked operations with `?` and
  reporting overflow, empty input and the bad digit, on QEMU at both
  optimization levels, and checks the same results in a `comptime` block.
  Its follow-ups record that a zero-sized payload value has an offset, as
  any other (ADR 0047), and make a type that reaches a failed array length
  or struct alignment erroneous, so that the failure is reported once
  instead of a cascade computed from a wrong layout (ADR 0048).
- **M2.6 done.** Programs are split into modules, inline or in files found
  by a fixed rule, each with its own namespace; items are named by paths
  from `crate`, `super`, `core` or a name in scope, and brought in with
  `use` (ADR 0049). Items and fields are private to their module unless
  `pub`, variants are visible where their enum is reachable, and `pub use`
  offers items of private children (ADR 0050, 0054). Functions and statics
  outside the root module have their paths as symbols, `uart.init`, and
  `#[export]` keeps a name for C (ADR 0051). The runtime support functions
  became the module `core`, written in Erebos and shipped inside the
  compiler (ADR 0052). The panic function may take a
  `*const core::PanicInfo` giving the reason, file, line and column of the
  failed check and the message of an `assert`, read-only data for every
  check but an `assert` with a message; a handler without it pays nothing
  (ADR 0053). Diagnostics may point into several files, and the test
  harnesses run programs of several files. The milestone program, in five
  files, averages groups of readings on QEMU, at both optimization levels,
  until a division by zero makes its handler print
  `division by zero at main.ers:12`. With it, M2 is done.
- **M3.1 done.** A program declares its board's memory in a `memory`
  block (ADR 0057): regions, whose origins and sizes are computed at
  compile time, and the regions that hold the code, the data and the
  stack, which has a declared size at the start of its region, so that an
  overflow leaves the region instead of running over the statics. The
  compiler checks the map (empty, overlapping or out-of-range regions, a
  misaligned code origin, a stack that does not fit) and generates the
  linker script from it, which `--emit=linker-script` prints; `_start`
  sits alone at the origin of the code's region and takes the stack's top
  from the script, so code generation does not depend on the board. A
  region too small for what it holds is reported at the region in the
  source, from the linker's error. The target description no longer holds
  QEMU's RAM, and every program built, the test programs included,
  declares its map. The milestone program, laid out as on a small board
  with 64 KiB of flash and 16 KiB of RAM, checks on QEMU at both
  optimization levels that its stack, statics and read-only data are
  where its map puts them; a second one runs from RAM, its code and data
  in one region.
- **M3.2 done.** Devices are declared in the language (ADR 0058): a
  peripheral type gives a device's registers at offsets computed at
  compile time, each a `u8`, `u16` or `u32` with an access mode (`read`,
  `write` or `read write`), and a peripheral is an instance of one at an
  address, so that two instances of one design share a type and one
  driver serves both through a pointer to it. Each register access is one
  volatile load or store of the register's width, from a peripheral with
  no pointer on its path or through a pointer written without
  `volatile`; reading a write-only register and writing a read-only one
  are compile errors, as are `&raw` of a register and a device used as a
  whole. The compiler checks register types, misaligned and overlapping
  registers, and misaligned, overlapping or out-of-range peripherals, and
  treats failed offsets, register types and addresses as failed values
  (ADR 0048). Volatile pointers stay for memory that is not a register.
  The milestone program prints hello world on QEMU at both optimization
  levels through a 16550 UART and the test finisher declared as
  peripherals, its driver reaching the UART through a pointer held in a
  static; the hello world test writes them through peripherals too.
- **M3.3 done.** Registers have fields (ADR 0059 to 0062). A bit-field
  struct, `struct Lcr: u8 { ... }`, is a value stored as its integer
  type (`u8`, `u16`, `u32` or `u64`), whose fields sit at bit positions
  written as a datasheet gives them (`dlab: bool at 7`, `word_length:
  WordLength at 0..=1`); fields are `bool`, integers or enums, may have
  defaults, and a literal ends with `..` to take them. A value written to
  a field must fit its bits, checked at compile time when known and
  otherwise by a panic (`FieldOutOfRange`). `as` converts a bit-field
  struct to integers and back from its own integer type, and it is a
  scalar in calls and volatile accesses. A register may have such a
  struct, or an enum, as its type; a field assignment is one read and one
  write of the register. A field may declare a write effect (`write 1
  clears`, six combinations), and then a field assignment to a register
  writes the other effect fields with the value that has no effect, and
  a compound assignment to it is an error; a register or a field may
  declare a read effect (`read clears`, `read sets`, `read modifies`),
  and then a read-modify-write of it is an error, the program reading
  into a local instead. A field's default is its reset value. Registers
  of another mode of the device, such as the 16550's divisor latch, go
  in an alternate group (`in dlab`) and are checked for overlap against
  their group only. The milestone program configures the 16550 on QEMU
  through its fields at both optimization levels: it sets DLAB and writes
  the divisor, builds the line control and FIFO control registers with
  literals, turns on loopback, and reads a received byte and an overrun
  that a read clears. Bit-field structs were also run against clang's
  calling convention and layout. Left to M3.4: access modes of fields,
  the write effects without a neutral value, a register's reset value
  without fields, and peripherals sharing addresses.
- **M3.4a done.** A peripheral type holds register arrays and clusters
  (ADR 0064, 0067). A register whose type is an array, `priority: [u32;
  96] at 0x0`, is `N` registers, `step` bytes apart (the width by
  default); an entry without an access mode is a cluster, whose type is a
  peripheral type or an array of one (which needs its `step`), so one
  driver serves every context of the PLIC through a pointer to the
  cluster's type, `&raw mut PLIC.ctx[1]`. An index into either is checked
  against the length, by a panic at run time and a compile error when
  known, and costs one comparison that `-O` removes where it is proved.
  The compiler checks steps (too small, misaligned), the overlap of
  entries element by element, and a type that contains itself through
  clusters, and treats failed steps, lengths and cluster types as failed
  values (ADR 0048). A bit field may declare an access mode, `read` or
  `write`, checked in volatile places beside its register's (ADR 0065).
  A peripheral may name another it overlaps, `peripheral RNG: Rng at ...
  over APB_CTRL;`, and the two are not checked for overlap (ADR 0066).
  The milestone program runs on QEMU at both optimization levels: it
  writes and reads the PLIC's priorities in a loop with a run-time index,
  sets an enable word and the thresholds of both contexts through one
  driver, reads a context a second time through a peripheral `over` the
  PLIC, and prints the magic value, version, device and vendor of the
  eight virtio-mmio transports through one driver; a second program
  checks that an index past a register array calls the panic function.
  Left to M3.4b: `svd2erebos`, and what it does with what has no
  declaration (ADR 0067).
- **M3.4b done.** `erebos svd <input.svd> [-o <output.ers>]` writes an
  Erebos module from an SVD file (ADR 0070 to 0072); the compiler never
  reads SVD, so a build is still a function of its `.ers` files. The
  generator is the module `svd`, reading the XML with `roxmltree`, and
  reports through `diag`, which gained warnings (the compiler emits none).
  It writes a module per peripheral type, then the peripherals, with
  registers, register arrays and lists, clusters, bit-field structs,
  fields with their modes, effects and defaults, and enums; names are
  converted to Erebos's (keywords and names that meet get a `_`, with a
  warning when a name changed); `derivedFrom`, `dim` and the properties
  SVD inherits are resolved; what has no declaration is declared as close
  as the language allows, with a `// svd:` comment and a warning; an
  `access` value that is no SVD value is read as absent and warned; and
  peripherals that share bytes are written `over` the first candidate, with
  a comment, or warned (`svd::overlap`) when no `over` can say it. The
  output is a function of the file's bytes and name. The ESP32-C3's SVD
  (version 18, 1.37 MB, Apache 2.0, in `tests/svd/chips/`) is generated
  whole and built into executables at both optimization levels, not run
  since the official QEMU has no such machine: 34 peripheral types, 37
  peripherals, 1 429 registers, 3 507 fields, no error, two warnings; small
  hand-written files of `tests/svd/` cover the constructs it lacks, each
  generated, type checked and snapshotted. The milestone program runs on
  QEMU at both optimization levels: the devices of QEMU `virt`, described
  in a hand-written SVD (`tests/e2e/svd_virt/virt.svd`) and generated into
  `virt.ers`, kept and compared by a test, are configured and used through
  their fields, a register array with a run-time index, a cluster array
  served by a driver, a peripheral found `over` the PLIC, and eight
  transports through one driver. The reader limits what a hostile file can
  cost (nesting, `derivedFrom` chains and copies, lists), reported as
  `svd::too-large`. Interrupts, which the generator does not write, are
  M4's.
- **M3.5 done.** There are two targets, chosen with `erebos build --target
  <name>`: `riscv32imac-unknown-none-elf` (the default, so every earlier
  command builds as before) and `thumbv7m-none-eabi` (ADR 0073, 0074). What
  depended on the target is one description per target (`target::Target`,
  `TARGETS`): LLVM's machine, the stack alignment (16 and 8), the code
  alignment (4 and 128), and whether LLVM's 64-bit division may be emitted;
  the pointer width and the widest access stay shared constants, checked
  against every description. The memory map checks (`ty::misaligned-code`,
  `ty::stack-size`) read the build's target. On thumbv7m the reset entry is
  a two-word vector table (the stack's end and `_start`) before `_start`, the
  linker script says `OUTPUT_ARCH(arm)`, places `.ARM.attributes` and
  discards the ARM unwind tables, and aggregates cross calls as the AAPCS
  says, as clang lowers them: `[N x i32]` and `[N x i64]` up to 64 bytes,
  `byval` above, `i8`/`i16`/`i32` returns, classified by the natural
  alignment, without the aggregate's own `#[align(N)]` (ADR 0075). 64-bit
  `/` and `%` are calls to `core`'s `__udivdi3`, `__umoddi3`, `__divdi3` and
  `__moddi3` where LLVM would call the EABI's functions, which no function
  with the C ABI can be (ADR 0076), and `core` defines the EABI's twelve
  memory functions. The milestone program is the e2e programs on both
  targets: every portable program of `tests/e2e/` builds for both and runs
  on QEMU `virt` and on `mps2-an385`, at both optimization levels, with the
  same output and exit code, each reaching its machine through a board
  module the harness supplies (`tests/boards/`), and stopping QEMU through
  the test finisher or through semihosting; the generated programs, the
  layout tests, the ELF checks and the reproducible builds run on both too,
  and `aapcs_c` calls C and is called by C with every row of ADR 0075's
  table, at the AAPCS's register boundaries (ADR 0077). Left to M4:
  exception handlers and the rest of the vector table (a fault on thumbv7m
  locks the processor up), and inline assembly, with which `core` can define
  `__aeabi_uldivmod` and `__aeabi_ldivmod`, so that C code linked into a
  thumbv7m program can divide 64-bit values. Not planned: Cortex-M0,
  floating-point units, big-endian and 64-bit targets.
- **M4.1 done.** `asm` is an expression (ADR 0079): a template of string
  literals, which exist only there, and operands (`in`, `out`, `lateout`,
  `inout`, `sym`, `const`, `clobber_abi`) with `reg` or a named register,
  and options (`pure`, `nomem`, `readonly`, `nostack`, `preserves_flags`,
  `noreturn`). Type checking reads each target's table of registers
  (`target::Target`) and checks the placeholders, the registers, the types
  and the options; MIR has an `asm` statement, or a terminator with
  `noreturn`; code generation derives LLVM's constraint string and emits
  inline assembly, with a handler for LLVM's diagnostics, so that an
  instruction the assembler rejects is `codegen::asm` at the `asm`
  expression and never ends the compiler (ADR 0082); an `asm` cannot run at
  compile time (`eval::asm`). `#[naked]` functions have a body that is one
  `asm` and no code of the compiler's. `core::arch` is a module of `core`
  whose file depends on the target, `rt/arch/riscv32.ers` or
  `rt/arch/armv7m.ers` (ADR 0080); its portable items are `compiler_fence`
  and `fence` (ADR 0081, `fence iorw, iorw` and `dmb sy`), which lift the
  limitation of ADR 0023 for handing memory to a device, and `armv7m.ers`
  defines the naked `__aeabi_uldivmod` and `__aeabi_ldivmod`, so that C code
  on thumbv7m divides 64-bit values (a program cannot define either name:
  `resolve::reserved-name` on every target, ADR 0080 corrected). The
  thumbv7m board stops QEMU through `bkpt` in Erebos and has no C file. The
  milestone programs run on QEMU at both optimization levels: every program
  on `mps2-an385` stops through `asm`; `asm_riscv32` and `asm_armv7m` read
  machine registers (`csrr`, `mrs`) and move values through every kind of
  operand, `sym` with `clobber_abi("C")` and a `noreturn` jump; the naked
  functions are called from Erebos and from C; `fence_handoff` hands a
  descriptor to a "device" across `core::arch::fence()` on both targets.
  Left to later steps: `_start` is still generated by the compiler (M4.2),
  and nothing masks interrupts or waits for one (M4.3); finer fences
  (`fence w,o`, `dmb st`, `dsb`, `isb`) wait for a step that needs one.
- **M4.2 done.** `_start` is a private `#[export]` `#[naked]` function of
  `core::arch`, one per target (`rt/arch/riscv32.ers`, `rt/arch/armv7m.ers`),
  with the four steps of ADR 0030 in assembly: the stack, `.bss`, `.data`, a
  jump to the entry function (ADR 0083, which supersedes ADR 0012). The
  jump is `sym entry`, a new operand of `asm` that names the entry function's
  symbol whatever its module and name, so no startup stub is left in code
  generation; on riscv32 it is a `tail`, which reaches the whole address
  space where the old `j` reached 1 MiB each way, and on thumbv7m a
  `movw`/`movt` pair and `bx`. The compiler names `core::arch::_start` by
  path and puts it in `.text.start`; a program that defines `_start` is still
  one `resolve::reserved-name`, whose help now says that `core::arch` defines
  it, and no `resolve::duplicate-symbol`. `--emit=llvm-ir` leaves `core` out,
  so `_start` is read in `rt/arch/`; the program's IR has no `module asm` on
  riscv32, and on thumbv7m only the two words of the vector table, which the
  compiler still emits, now in a section of their own, `.vector_table`,
  placed by the linker script before `.text.start`. The milestone program is
  every e2e program on both targets at both levels, booting through `core`'s
  `_start`, with the startup tests of ADR 0030, a program whose entry function
  is in a module, a program per target that jumps back to its entry function
  through `sym entry`, and one whose entry function is more than 1 MiB from
  `_start`; `tests/elf.rs` checks that `_start` is a function with a size on
  both targets at both levels. Left to M4.3: handlers and the rest of the
  vector table, the riscv32 trap entry, `critical` blocks, whether `_start`
  masks interrupts on thumbv7m, and the table's size and `code_align`; a
  program cannot run code before `_start`, and reset code of the program is a
  deferred idea.
- **M4.3 done.** A handler is `interrupt fn name() at Vector::X` (ADR 0084),
  with a path to a variant of `core::arch::Vector`, an enum in each file of
  `core::arch` (`rt/arch/riscv32.ers`, `rt/arch/armv7m.ers`) whose values are
  `mcause` and the exception number. It takes no parameters, returns `()` or
  `!`, must return `!` where returning would run the trapping instruction
  again (the faults, and on riscv32 every exception), cannot be called, and
  is a root; `src/target.rs` holds what the compiler needs of each vector, and
  a test keeps it equal to the enums. Five codes are new:
  `resolve::call-interrupt`, `resolve::not-a-vector`,
  `resolve::duplicate-vector`, `ty::interrupt-params` and
  `ty::interrupt-return`. `#[align(N)]` applies to functions (ADR 0087), set on
  the LLVM function and shown in the MIR dump. `critical { ... }` is an
  expression (ADR 0078, 0086): MIR has `critical_enter` and `critical_exit`,
  emitted on every way out of the block, innermost first, and code generation
  calls `core::arch`'s private `__critical_enter` and `__critical_exit`; the
  evaluator does nothing for them. `_start` masks interrupts first on both
  targets, and `core::arch` gains the portable `enable_interrupts`,
  `wait_for_interrupt` and `interrupts_enabled`. The compiler generates the
  table (ADR 0085): on thumbv7m `.vector_table` has 16 words and `_start` is
  at the origin plus 64; on riscv32 `__erebos_trap_table` has 33 words, and
  `_start` sets `mtvec` to `__erebos_trap`, a naked `#[align(4)]` function of
  `core::arch` that saves the 16 registers the C ABI does not preserve. A
  vector without a handler names a default handler that calls the panic
  function, with the new `PanicReason::UnhandledVector` and a `PanicInfo` of
  an empty file, line 0 and the vector's name as message (`unknown` for a
  cause of riscv32 `Vector` lacks); the table and the defaults are left out of
  the dump of a program without handlers. The milestone programs run on both
  targets at both levels: a timer (SysTick on `mps2-an385`, the CLINT on
  `virt`) counting five ticks that the entry function reads in a `critical`
  block while waiting with `wait_for_interrupt`; a fault reaching the panic
  function (`udf` as `HardFault`, an illegal instruction as
  `IllegalInstruction`); handlers that keep every register and the stack's
  alignment; and a race on a counter that is exact only with `critical`. The
  harness gained the header `// takes-exceptions: yes`, which needs
  `// expect-exit:` and reduces the QEMU event log to guest errors (ADR 0088).
  Left to M4.4: the chip's interrupts and the length of the thumbv7m table
  beyond the system exceptions, `code_align`, and enabling interrupts in the
  NVIC and the PLIC; the check of shared statics is M4.5.
- **M4.4 done.** The chip's interrupts are an enum with `#[interrupts]`, one
  per program, `u32` with no payloads (ADR 0089); `erebos svd` writes it last in
  the generated file from the SVD's `<interrupt>` elements, merging a line
  shared by several peripherals and leaving out a second name for a value
  (ADR 0092), and a hand-written one works the same. Four codes are new:
  `resolve::duplicate-interrupts`, `ty::interrupts-enum`,
  `ty::interrupt-number` and `ty::interrupt-not-a-vector`. On thumbv7m the list's
  variants are vectors: `interrupt fn ... at Interrupt::Uart0Tx`, maskable, told
  apart from `Vector`'s by enum and variant, with a value of 496 or more
  rejected (ADR 0089). `.vector_table` has `16 + m + 1` words for a list whose
  largest value is `m`; a hole holds `__erebos_unhandled_other`, a line without a
  handler `__erebos_unhandled_irq_<variant>`, and `ty::misaligned-code` asks the
  origin a multiple of the power of two that holds the table (ADR 0090).
  `core::arch` gains `nvic_enable`, `nvic_disable`, `nvic_pend`, `nvic_unpend`
  and `nvic_is_pending` on thumbv7m, taking the line's number and failing an
  `assert` at 496 (ADR 0091). On riscv32 the compiler reads the list for
  nothing: a handler at its variant is `ty::interrupt-not-a-vector`, and the
  program enables the PLIC and dispatches from `Vector::MachineExternal`, a
  `claim` loop over the sources (ADR 0091). The milestone programs run on both
  targets at both levels: a UART driven by its interrupt, the CMSDK UART0's
  transmit line through the NVIC on `mps2-an385` and the 16550 through the PLIC
  on `virt`, each printing a message through the handler alone from a ring
  buffer; and, on riscv32, the 16550's loopback giving a received byte and a
  transmit interrupt of one source. Reception on thumbv7m is not tested end to
  end (the CMSDK UART has no loopback, and a byte through QEMU's standard input
  did not reach it on Windows; ADR 0092). Left to M4.5: the check of shared
  statics; priorities and nesting stay out of M4 (ADR 0078).
- **M4.5 done.** The rule of ADR 0078 for shared statics is checked by a new
  layer, `src/analysis/`, the first MIR analysis (ADR 0093): after MIR is
  built for the whole program, `core` included, and before any dump of it, it
  finds the functions each context reaches by calls and by the checks that
  reach the panic function. `analysis::unprotected-static` reports a place in
  the thread context, outside `critical`, naming a `static mut` or
  `extern static mut` that the handlers of maskable vectors also reach;
  `analysis::unmaskable-static` one that an unmaskable handler reaches and
  another context reaches too, `critical` or not. Each error is one place,
  with the path of calls from the context, a place of the other context and a
  help. Only what a body does at run time names a static: a pointer made at
  compile time (`const P: *mut u32 = &raw mut X;`) is a raw pointer, the way
  out, which waits for M5 like peripherals. The calls the compiler inserts
  reach no check and no static, which a unit test keeps. The nine e2e programs
  that shared a static without the rule were rewritten with the same output
  (a read in `critical`; a `const` pointer for `nmi_returns` and
  `svcall_returns`), and `critical_race` and `uart_interrupt` on both
  targets are the programs that share one. Left open: accepting accesses before
  `enable_interrupts` or after the last interrupt (ADR 0078), function
  pointers, handlers in the generator of ADR 0068, and whether the analyses of
  M5 run before compile-time evaluation.
- **M5.1 done.** MIR is validated (ADR 0095, `src/mir/validate.rs`), and the
  language does not change. The validator states the rules MIR must keep, and
  later passes (moves, borrows, `critical` analyses) can rely on them. It
  checks the shape of each body (blocks, edges, locals, constant locals not
  written, the `asm` placeholders; S1 to S9), the types of places, operands
  and rvalues (projections that apply, no value of an unsized type, no
  aggregate through a volatile place, the types of rvalues, `switch` cases,
  `asm` operands; T1 to T9), the depth of `critical` blocks along every path
  (a join agrees on the open blocks, an exit closes the innermost one, a
  `return` is at depth 0; C1 to C3) and the program as a whole (ids and roles
  in range, calls against their callees, `comptime` callers, the shape of
  `entry`, panic and handlers, statics, relocations, panic sites; P1 to P8).
  It runs at three points: at the end of building each body, `comptime`
  expression bodies included; on the program `Queries::into_mir` assembles;
  and on what `Mir::leave_out` leaves. A violation is a bug of the compiler,
  never of the user's program, so it panics with the whole list, in a fixed
  order, one violation per fault and no cascade; the one `panic!` is counted
  in `tests/architecture.rs`. Running it over every program of the tests
  found one bug of MIR building, fixed in the same step: `Builder::cast` built
  a slice cast to a thin pointer of another pointee (`s as *mut u16`) as an
  address of the slice assigned to a temporary of the target type, so the
  statement read one pointer type and wrote another; it now assigns the
  address to a temporary of the slice's own address type and casts that when
  the target differs (the ui test `mir_slice_address_casts`). No other rule
  was broken by the MIR of any test, so the ADR's rules stand as written.
  The analyses that run before evaluation, which ADR 0094 requires, come
  with the first of them, in M5.2.
- **M5.2 done.** Types are copy or non-copy (ADR 0096): a struct or an enum
  with payloads is copy only when declared `#[copy]`, whose fields and payload
  values must be copy (`ty::copy-field-not-copy`); a `const` or `comptime`
  value of a non-copy type and `[v; N]` of one, but for a variant written
  without payload values, are errors (`ty::non-copy-constant`,
  `ty::non-copy-repeat`). A non-copy value moves out of locals, parameters,
  their fields and the payloads a `match` binds, not out of an array element, a
  place through a pointer or a static (`ty::move-out-of-place`), and a non-copy
  binding in an or-pattern nested in a payload is an error
  (`ty::non-copy-binding-in-or-pattern`; ADR 0097). MIR has the operand `move`
  with the span of its expression, the kind of a type in its definitions, a
  `match` on a non-copy place tested in place and bindings moved at the end of
  their alternative, and four more rules in the validator, M1 to M4 (ADR 0098).
  `analysis::use-after-move` runs on each body when `query` has built it, before
  anything evaluates it, so a `const` or `comptime` expression whose body
  uses a value after moving it reports that and nothing from evaluation (ADR
  0099, amending ADR 0063: `query` uses `analysis`). `tests/e2e/typestate_pins.ers`
  takes a pin from disabled to input to output and back with functions that
  consume it, on both targets at both levels; the wrong uses are ui tests.
  `#[copy]` went only to the types of the tests that needed it, in `tests/e2e`
  and `tests/ui`; `core`, `tests/layout`,
  `tests/boards` and the chips of `tests/svd` needed none. Left open, for the
  planner: ADR 0097 says an array element is not movable "whatever `i`", and
  type checking also rejects the element of a temporary's array
  (`make().items[i]`), because MIR's rule M3 allows no `Index` in a `move`; ADR
  0099 should say that the analysis follows only named variables and
  parameters, since MIR building writes literals, variants and the tags of
  `[.None; N]` into reused temporaries by parts, which its rules would take for
  uses after a move; ADR 0097's "a second use after the same move is not
  reported" holds only for uses that do not move, since a use that is a `move`
  makes its own site; a binding of a non-copy type inside a nested or-pattern
  stays an error until a program needs it; the generated programs of ADR 0068
  have no structs, so moves are tested by hand-written ui and e2e programs
  only; and why a type error in a file replaces its other errors with
  `resolve::missing-entry` and `missing-panic` when the file has no entry
  function was not looked into.
- **M5.3 done.** A struct declared `#[linear]` (not a bit-field struct; not with
  `#[copy]`) has values that must be consumed; a struct, an enum, `Option` or
  `Result` that holds one is linear without a mark (ADR 0101). A linear value
  is held from where it comes in (a parameter, a call, a struct literal) until
  it is moved, ended by the built-in `end` (a reserved name; the struct's
  fields must be visible where it is written) or shown absent by a test of a
  tag; one still held at a return is `analysis::linear-not-consumed`, one
  written over is `analysis::linear-overwritten`, and paths that do not return
  owe nothing, so the entry function is checked for overwrites only (ADR
  0102). A static of a linear type, an array or slice of one and a write of
  one through a pointer are type errors (`ty::linear-static`,
  `ty::linear-array`, `ty::linear-through-pointer`); `ty::end-type` and
  `ty::end-private-field` are `end`'s. MIR has the flag of a linear struct,
  `new` where a literal of one is complete, `end`, and the rules L1 to L4 (ADR
  0103); the analysis of linearity follows facts, a linear path with the origin
  of its value, over every local, temporaries included, in `src/analysis/linear.rs`,
  after the analysis of moves and only on a body that passed it. It needed the
  value of each variant in the MIR type of an enum, so that a `switch` edge
  tells which variant is possible; it is stored when known and never waited
  for (ADR 0104, amending ADR 0039 and 0095, rule E1). `tests/e2e/linear_transfer.ers`
  starts two transfers to a simulated device, waits for them in the other
  order and tries a third through an `Option`, on both targets at both levels;
  the wrong uses are ui tests. Left open, for the planner: `#[linear]` on enums
  with payloads, statics of linear types (M5.6 may relax the rule) and arrays
  of linear types (once elements can be moved out), as above; a value of one
  origin with several linear paths, overwritten by another of its paths, is
  reported as not consumed, not as overwritten, which precise origins per part
  would change (an ADR amending 0103); MIR building gives the write of a `let`
  the span of its initializer, so the label of a value that comes round a loop
  sits there, since HIR keeps no span for a `let`; whether a function of a type
  (M5.5) may be named `end` is M5.5's, with how `impl` items are
  named; the generated programs of ADR 0068 have only scalar types, so
  linear values are tested by hand-written ui and e2e programs only.
- **M5.4a done.** `&T` and `&mut T` are types, `&place` and `&mut place`
  make them and `*r` is the place they refer to, with `(*r).f` and `(*r)[i]`
  and no automatic dereference (ADR 0105). A reference is held by a parameter
  or a `let` without `mut` and lent to calls; it is never a field, an
  element, a payload value, a type argument, a return type, a `static` or a
  `const`, the pointee of a pointer or the referent of a reference, and not the
  value of a `critical` block or a `comptime` expression
  (`ty::reference-position`). `&T` is copy and `&mut T` is not; a `&mut T`
  converts to a `&T` where a `*mut T` converts to a `*const T`; a reference
  casts to a raw pointer only and is not compared; a value is not moved out of
  `*r` and a linear one is not written through it. A value that is not a place
  is borrowed `&` from a local of its own, `&mut` of one is
  `ty::mut-borrow-of-immutable`; a `static mut`, a volatile place, a peripheral
  and a cluster were errors until M5.4c (`ty::reference-to-static-mut`,
  `ty::reference-to-volatile`, both removed there). A reference crosses the C
  ABI as a pointer, in `extern fn`, `#[export]` and `#[naked]` signatures. The
  borrow check is an
  analysis of each body in `src/analysis/borrows.rs`, run by `check_body` after
  the analysis of moves and with the analysis of linearity: a borrow lasts until
  the last use of what holds it, two fields of one struct do not overlap and two
  elements of one array always do, a `&mut` argument is lent by a reborrow, raw
  pointers are not followed, and a conflict is `analysis::borrow-conflict` (ADR
  0106, 0107). MIR has `Ty::Ref` and `Rvalue::Ref` and the rules R1 to R3 (ADR
  0107, amending 0095, 0098, 0099); the references of a call whose result
  returns through memory get a temporary result slot. ADR 0106 and 0107 were
  amended in place on 2026-11-11 for the later use the error labels, and ADR
  0107 for a `&mut` base read in place under a non-simple index; a bare
  `return` or `break` before a `,` parsed wrongly and was fixed on the way.
  `tests/e2e/references.ers`, `references_c.ers` and `ring_references.ers` run
  on both targets at both levels, the last being the ring buffer with free
  functions over `&mut Ring` and `&Ring`; the wrong uses are ui tests. Left
  open, for the planner: references returned or stored (ADR 0094), comparing
  constant indexes (ADR 0106), `&mut` of a temporary, comparisons of
  references and LLVM attributes on references (ADR 0105) are errors or
  unused, to lift later without breaking programs; the `comptime` parameter and
  `comptime T: type` positions of ADR 0105 have no code, since the language has
  neither parameter yet; a static has no path in the borrow analysis, which
  M5.4c gave when it allowed a borrow of a `static mut`; the debug type of
  a reference (`&T`) is not emitted, since `src/codegen/` emits no debug
  types; and the generated programs of ADR 0068 have only scalar types, so
  references are tested by hand-written ui and e2e programs only; and two
  labels say "iteration of the loop" in a body with no loop (the later use of
  a borrow in a forward block, and a move after the use in the text), which is
  wording only, not what is accepted.
- **M5.4b done.** `&[T]` and `&mut [T]` are types, laid out and passed as the
  raw slice of their mutability on both targets, across the C ABI in `extern
  fn`, `#[export]` and `#[naked]` signatures included (ADR 0108). They are made
  by `&*s` and `&mut *s` from a raw slice that is not volatile or from another
  reference, by the implicit conversion of `&[T; N]` to `&[T]` and of `&mut [T;
  N]` to `&mut [T]` or `&[T]` where ADR 0024 converts (amending ADR 0008), and
  by a sub-slice. `(*s)[i]` is checked against the length, `s[i]` is
  `ty::cannot-index`, `len` takes a reference to a slice or to an array and
  moves nothing, and a reference to a slice casts as the raw slice of its
  mutability. A range in an index, `a..b`, `a..` and `..b`, makes a place of
  type `[T]` of an array or a slice, borrowed with `&`, `&mut` or `&raw` and
  checked with the cause `IndexOutOfBounds` (a range with literal bounds on an
  array at no cost, a bound known at compile time past the length
  `ty::index-out-of-bounds`); `base[..]` and `base[a..=b]` are
  `parser::unexpected-token`. The borrow check gives the elements and
  sub-slices of one array or slice the overlap arrays had, so `f(&mut buf[0..4],
  &mut buf[4..8])` is `analysis::borrow-conflict`, `len(s)` is a read of `s`,
  and a reference to an array that is converted is lent or described as
  "converted to a slice here" (ADR 0106, 0108, 0109). MIR has places of type
  `[T]`, `Index` on them and the projections `Subslice` and `ConstSubslice`, and
  the rules S7, T1, T2, T5, R3 and the new U1 (ADR 0109, amending 0095 and 0107;
  ADR 0109 was amended on 2026-11-12 to say which rule reports each use of a
  place of type `[T]`). Code generation and the evaluator lower a place of type
  `[T]` to an address and a length; `PANICS` rose by one in `src/codegen/mod.rs`
  and one in `src/eval.rs`, for a length no valid MIR leaves out. The borrow
  analysis's label for a later use in a function with no loop was fixed on the
  way (a read it reaches is "used later", wherever its span starts).
  `tests/e2e/slice_driver.ers` is a driver that encodes byte strings into a
  `[u8; 32]` lent as `&mut [u8]` and writes them through `&[u8]`, with
  sub-slices of `*out` and of the buffer, on both targets at both levels;
  `slice_references_c.ers` crosses the C ABI both ways; five programs
  (`subslice_*.ers`) each reach the panic function by a way a range fails, and
  `slice_reference_index_out_of_bounds.ers` by an index; the wrong uses are ui
  tests. Left open, for the planner: splitting a `&mut [T]` in two halves in use
  together, and `base[..]` and `base[a..=b]`, as above; `core` and the tests
  keep their raw slices and `assert` its `*const [u8]` message until M5.7; `s[i]`
  on a reference to a slice keeps M5.4a's `ty::cannot-index` text, whose help
  writes `(*r)[i]` for any reference; a written `&buf[0..N]` over a whole array
  has the MIR of the conversion of `&buf` and is told "`buf` is borrowed here",
  where ADR 0108 names a sub-slice `[_.._]`; `touch(&mut (*s)[0], &(*s)[1])` on
  a slice is two errors and on an array one, because the check of the second
  index reads `s`; an index into a sub-slice is checked at run time even when
  its length is known while building, where ADR 0108 is silent; a range on an
  array of `!` has no code, since the array type is `ty::never-in-memory` first;
  and the generated programs of ADR 0068 have only scalar types, so slices are
  tested by hand-written ui and e2e programs only.
- **M5.4c done.** `&` and `&mut` of a `static mut`, an `extern static mut` and
  their fields, elements and sub-slices are allowed, and so are those of a
  peripheral, a cluster and an element of a cluster array, whose reference is
  `&T` or `&mut T` with `T` the peripheral type and through which registers are
  reached volatile and with their access mode (ADR 0110). A register, a register
  array, a cluster array taken whole and a bit field keep no address. A
  reference may be volatile, `&volatile T` and `&mut volatile T`, made exactly
  by borrowing a volatile place (through a volatile pointer, a volatile raw
  slice or a volatile reference), with no conversion to or from references that
  are not; `&volatile` of a peripheral type is `ty::volatile-peripheral`.
  `ty::reference-to-static-mut` and `ty::reference-to-volatile` are removed. A
  borrow names its static where it is taken, so the check of shared statics
  counts it as a place and a use of the reference as none; a `break` whose value
  is a reference, out of a `critical` block, is `ty::reference-position`, which
  closes ADR 0094's argument (a loop inside the block is unchanged). Statics and
  peripherals are roots of the borrow analysis, behind the rule R4 of the
  validator (the temporary holding a static's or a peripheral's address is
  written once and never borrowed); parts of one peripheral always overlap, two
  peripherals when their bytes meet, and a `sym` of a `static mut` is a write
  (ADR 0111, 0112). A new analysis of the whole program, `call_borrows`,
  finds a call during which a borrow of a static or a peripheral is in use
  while the callee, or a function it reaches, accesses an overlapping place
  against the table of ADR 0106: `analysis::borrow-conflict-in-call`, with the
  path of calls; the panic function that a check calls is not followed. It
  shares with the check of shared statics one walk of the call graph, and with
  the borrow analysis the collection of accesses and of the borrows in use at a
  call. MIR's `Ref` carries volatility (T5 and R3 changed, ADR 0112), and the
  type checker, MIR, code generation and the evaluator agree on it. `tests/e2e/
  static_buffer_riscv32.ers` and `static_buffer_armv7m.ers` fill a `static mut`
  buffer from the machine timer's and SysTick's handler and read it in `critical`
  through `&SAMPLES[0..FILLED]`, `&SAMPLES` and `&mut SAMPLES`, over two rounds;
  `peripheral_references_*.ers` drive the 16550 and the CMSDK UART through `&mut`
  of their peripheral types, and `volatile_references.ers` lends the descriptors of
  a ring in memory reached through a `*mut volatile`, on both targets at both
  levels; the wrong uses are ui tests. A peripheral type is now allowed as the
  referent of a written reference (`&Uart16550`), not only as a pointee, in
  `hir/lower/types.rs`; `PANICS` is unchanged. Left open, for the planner:
  sharing peripherals between contexts, and handles to them, is M5.6's (ADR
  0078, 0110); comparing the registers and clusters of one peripheral by their
  bytes in the borrow check, instead of always overlapping, and accepting a
  `break` with a reference out of `critical` when the reference holds no borrow
  of a static, are not scheduled, as above (ADR 0110, 0111); a function
  returning `!` that is reached by an ordinary call is checked, which rejects a
  callee writing a lent static on a path that then diverges without using the
  reference (ADR 0111); a callee that only reads a static is rejected under a
  `&mut` borrow of it, even of a part the caller does not touch through the
  reference; `core` and the tests keep `&raw` and raw pointers, and `assert` its
  `*const [u8]` message, until M5.7; references returned or stored stay out of M5
  (ADR 0094); and the generated programs of ADR 0068 have only scalar types, so
  references to statics, peripherals and volatile places are tested by
  hand-written ui and e2e programs only.
- **M5.5 done.** A struct, a bit-field struct, an enum or a peripheral type has
  functions, written in `impl Name { ... }` blocks in the module that declares
  it, several per type (ADR 0113). `Self` names the type inside; a function whose
  first parameter is `self`, `mut self`, `&self` or `&mut self` is a method. Every
  function of a type is called `T::f(...)`, methods too, with the receiver as the
  first argument; none is named by `use`; their names may be those of the
  built-ins (`end`, `len`); their visibility is that of items; their symbols are
  `ring.Ring.push` (`Ring.push` in the root module), and `llvm` is reserved for a
  type of the root module as for a module. `x.f(args)` makes its receiver from
  `x`, or from `*x` through a reference, as `P`, `&P` or `&mut P`, with the rules
  and codes of those expressions (ADR 0114, amending ADR 0008); the receiver runs
  first and its borrow is taken there, with no two-phase borrow, so `v.push(v.len())`
  is `analysis::borrow-conflict` and is written with a `let`; a bit-field struct's
  method called on a register works by value (one volatile read) and is
  `ty::register-address` by reference. `r.f`, `r[i]` and `r[a..b]` through a
  reference are those of `(*r)` (ADR 0114, amending ADR 0105), so `ty::no-fields`
  and `ty::cannot-index` arise for the referent and lose their `(*r)` helps; raw
  pointers are unchanged. Nothing is new in MIR beyond the `Deref` a base gets and
  the call with its receiver first. New diagnostic codes: `parser::local-impl`,
  `parser::impl-item`, `parser::misplaced-self`, `resolve::impl-type`,
  `resolve::unknown-self`, `resolve::use-type-function`, `ty::unknown-method`,
  `ty::not-a-method` and `ty::private-method`. `tests/e2e/ring_methods.ers`
  (both targets), `uart_methods_riscv32.ers` and `uart_methods_armv7m.ers` write
  the ring buffer and the UART drivers as methods, at both levels; the wrong uses
  are ui tests and snippets of `tests/rejected.rs`. `PANICS` grew by one in
  `src/hir/lower.rs` and in `src/hir/lower/resolve.rs` (no user input reaches
  either). Left open, for the planner: an `impl` outside the module of its type
  (a peripheral type generated by `erebos svd` takes wrapper functions until
  then), two-phase borrows of the receiver, volatile receivers and associated
  constants and types are not scheduled, as above (ADR 0113, 0114); a getter
  returns a copy until references can be returned (ADR 0094); `core` and the
  existing tests keep their free functions, which M5.7 measures; the generated
  programs of ADR 0068 have only scalar types, so methods are tested by
  hand-written ui and e2e programs only; the harness of ADR 0069 now counts
  `exit` among the functions that do not finish, since the seeded places moved
  when the programs were added.
- **M5.6 done.** A context owns a peripheral, or a `static mut`, when it is the
  only one that reaches it; nothing is declared and nothing is a value (ADR
  0115). The check of shared statics now reads peripherals: a place naming a
  peripheral (a register access, a borrow of it or of a cluster, `&raw`, a
  method call) in the thread context outside `critical`, when the handler
  context reaches it, is `analysis::unprotected-peripheral`; in an unmaskable
  handler, when any other context reaches it, `analysis::unmaskable-peripheral`.
  The unit is the whole peripheral, and peripherals whose bytes meet (a
  peripheral `over` another) are one device, so the title and the label name the
  other one; a peripheral of extent 0 meets no other. The handle to a peripheral
  is a reference to it, with no token and nothing taken once; a value two
  contexts use is shared through a `static mut` assigned in `critical`, with no
  transfer of ownership. The borrow check had counted an empty peripheral
  strictly inside another's range as meeting it, against ADR 0111; it now
  shares one comparison, `meet` in `src/analysis/bits.rs`, with the new check.
  The three programs that shared a peripheral (`uart_interrupt_riscv32/`,
  `uart_interrupt_armv7m/`, `uart_loopback_riscv32.ers`) put the thread's
  accesses in `critical`, and the riscv32 one exits through `board::exit`, with
  the same output. `tests/e2e/uart_owned_armv7m/` and `uart_owned_riscv32/` send
  a message through a UART that only handlers name, with the thread queueing in
  `critical` and raising an interrupt (`nvic_pend` on armv7m, the CLINT's `msip`
  on riscv32), at both levels; their generated modules are compared by
  `tests/svd.rs`. The wrong uses are ui tests (`shared_peripheral_*`, the UART
  written outside `critical` included); the two codes are exempt from
  `tests/rejected.rs`, as those of ADR 0093 are. `PANICS` is unchanged. Left
  open, for the planner: registers and clusters of one peripheral as separate
  units of the rule, `replace` on statics and any move of a value between
  contexts, and an `impl` outside the module of its type are not scheduled, as
  above (ADR 0115); priorities and several cores are not in M5 (ADR 0094,
  0115); a device set up by the thread before interrupts are enabled still
  needs `critical`, as for statics.
- **M5.7 done.** An `assert` message is a `&[u8]` and the panic function takes
  a `&core::PanicInfo` (ADR 0116): `assert(c, &b"...")` replaces `&raw const
  b"..."`, a raw slice or a pointer to an array of `u8` as the message is
  `ty::mismatched-types` with a help naming the form to write, and a
  `*const core::PanicInfo`, a `&mut` or a `&volatile` is `ty::panic-param`.
  The parameter is a reference like any other (not `mut`, `info.line` for
  `(*info).line`); `PanicInfo`'s `file` and `message` stay `*const [u8]`,
  written `&*info.message` where a `&[u8]` is wanted. The call a check makes is
  still not followed by the analyses, now because the reference it passes is to
  the check's own `PanicInfo` (ADR 0111); a call by name is followed. The
  validator's T8 wants the message `&[u8]`, and its P5 a thin reference for
  the panic function's parameter; the ABI and the LLVM IR did not change. `core`
  lends the remainder of its 64-bit division by `&mut`, the boards offer
  `print(s: &[u8])`, and 80 files of `tests/e2e/` that print, pass
  slices and buffers, or lend values moved to references under ADR 0117's
  rule, with the same output and exit code on both targets at both levels,
  except the panic locations that moved with their lines. What stays a raw
  pointer, in `rt/`, `tests/boards/` and `tests/e2e/`: 886 lines in 89 files
  and 385 sites (1587 lines in 112 files and 538 sites before), counted as the
  plan records. By reason, as sites: the test's subject 97, a fixed signature
  26 (`memcpy` and its family), an `asm` operand 1, a fixed address outside a
  peripheral 96, linked data 6, a reference returned or stored 55, reinterpreted
  memory 104; no program was rejected by an analysis (reason 2) and none needs
  a static in a named region (reason 6). Reason 8 is the one a feature
  removes: ADR 0118 (Accepted) returns references, as M5.8, with the migration
  and a recount. Left open, for the planner: marking the dereference of a raw
  pointer (ADR 0030), whether what remains is rare and local enough, moved to
  "After M5" with the counts; ADR 0117's estimate of fewer than ten lines
  under reasons 3 to 5 was 29 (the 15 lines of `builtins.ers` that reason 3
  covers); `docs/reference.md` and the plan record the rest. ADR 0095's table
  still says T8's message is a `*const [u8]` and P5's parameter "one thin
  pointer": the ADR is immutable and ADR 0116 names T8 only, so the table is
  read with ADR 0116 and the reference says what the validator checks.
- **M5.8 done.** A function may return a reference (ADR 0118): `-> &T`, `&mut
  T`, `&[T]`, `&mut [T]` and the volatile forms, at the top of the return type,
  tied by the signature to its one reference parameter (`&self` and `&mut self`
  included), or, with none, to read-only static data (a byte string, a `static`
  or an `extern static` without `mut`, or a part of one). A `&mut` result needs
  a `&mut` parameter; two or more reference parameters, a `&mut` result of a
  `&` parameter and a `&mut` or volatile result with none are
  `ty::reference-return`, at the return type with a label at each reference
  parameter, on any function that declares a return type. At a call, the result
  holds what its reference argument held and the loan of the argument itself
  until its last use, so `analysis::borrow-conflict` gains a label at the call,
  "the result of this call holds the borrow" (it names no function: the analysis
  of one body knows a callee by an id only, ADR 0093, 0099); a `&T` result of a
  `&mut` parameter keeps the mutable loan; a chain `cfg.baud(1).parity(2)`
  borrows its receiver until the last call returns. A body may return parts of
  its tied parameter, the parameter, read-only static data and a reference made
  through a raw pointer; a borrow of a local, a `static mut` or a peripheral
  that reaches the returned value is the new `analysis::returned-borrow`, at the
  borrow with a "returned here" label and a help by case, one error per borrow
  and `return`. A `return` of a reference inside a `critical` block is
  `ty::reference-position`, as a `break` is; so is `&f(&x)` with `f` returning
  a reference, and a return type holding a reference below its top is reported
  at the inner one. The validator allows `_0: &T` (R1) and gains R5, the
  signature rule for MIR. A reference is returned as the raw pointer, or the
  raw slice, of its mutability, with no LLVM attribute, so the evaluator, MIR
  building (but for the span of the write of `_0`) and code generation did not
  change. Getters of non-copy parts, chaining on `&mut self -> &mut Self` and a
  peripheral method returning a cluster are written with references.
  `tests/e2e/returned_references.ers` (a ring buffer with `peek`, `slot` and a
  getter, a decoder walking a buffer with `rest`, panic reasons from `reason`),
  `uart_chain_riscv32.ers` and `uart_chain_armv7m.ers` (a UART configured by a
  chain, and a getter of a cluster: the PLIC's contexts, and the CMSDK dual
  timer, which the program declares) and `returned_references_c.ers` (an
  `#[export]` function returning a `&[u8]` called from C) run at both levels;
  the ui tests cover the signature rule, the returned borrows, what callers
  see, compile time and the LLVM IR on both targets, and `tests/rejected.rs`
  has a snippet for each new code. The migration moved 31 return types in 23
  files of `tests/e2e/` (the 29 that return a byte string chosen by a value,
  and `rest` and `part`) to references, and `&*f(..)` at their callers to
  `f(..)`. Recounted as M5.7 counted, with the same commands: 729 lines in 77
  files and 351 sites (886, 89 and 385 after M5.7); only reason 8 moved, to 21
  sites (47 lines) from 55 (204), 34 sites and 157 lines net, all in
  `tests/e2e/`; the four new programs write no raw pointer. Of the candidate
  sites of ADR 0117 (reasons 2, 6, 7, 8, without `PanicInfo`), 25 remain
  against 59, 19 of them reason 8: stored references (constants and statics
  holding slices or pointers, `Reader` and `widest`'s table) and the 3 sites
  of `erebos_skip`, which is called from C. Two gaps the tests showed were fixed
  before the step that found them: a returned `&CONST` of an aggregate was told
  as a temporary, and the label "the borrow is used later here" of a callee that
  writes what it returns pointed at the whole body. `PANICS` is unchanged. Left
  open, for the planner: references stored in a field, an element, a payload, a
  `const` or a `static` (`-> Option(&T)` included), written lifetimes and
  `&static T`, a result tied to several parameters, `split_at_mut`, a reference
  moved forward in a loop, two-phase borrows, downgrading a `&T` result of a
  `&mut` parameter, and LLVM attributes on returned references are not scheduled
  (ADR 0118, "What stays out" and "Open questions"); marking the dereference of
  a raw pointer waits for the user, with the counts under "After M5"; `&CONST`
  of a scalar constant is told as a temporary and not as a constant, and an
  error that joins two calls repeats its "used later" label (both in
  `docs/open-findings.md`); ADR 0095's status line does not name P5 (the user's,
  from M5.7).
- **M5.9 done.** `unsafe` marks the operations that the checks of M5 cannot
  cover (ADR 0119). `unsafe { }` is an expression, typed and evaluated as its
  block, with the same MIR; `unsafe fn` declares a function whose callers must
  uphold a condition, with a body that is not an `unsafe` block. Five
  operations need an `unsafe` block, each `ty::unsafe-required`, one per
  operation, at the operation: an access through a raw pointer (read, write or
  borrow of `*p`, `p[i]`, `(*p).f`, `(*s)[i]`, a volatile pointer or a pointer
  to a peripheral type, and a method whose receiver borrows such a place),
  `asm` outside a naked body, a call to an `extern fn` or a `#[naked]`
  function, a read, write or borrow of an `extern static`, and a call to an
  `unsafe fn`. `&raw`, casts, comparisons, `slice` and `len`, a `static mut`,
  peripherals and a `sym` operand stay safe. A block with no operation directly
  inside it is `ty::unused-unsafe` (a nested one with a label at the block
  around it), so every `unsafe` is a mark of something real; `unsafe` before
  `extern fn`, the entry, panic and interrupt functions, `impl` and any other
  item is `parser::misplaced-unsafe`, and an `unsafe` block around a naked
  body is `ty::naked-body`. The rule applies to every body, those run at
  compile time included, and coverage is lexical. The pass is
  `src/ty/unsafety.rs`, after a body is typed; nothing after type checking sees
  `unsafe`. In `core`, `memcpy`, `memmove`, `memset` and the twelve
  `__aeabi_mem*` are `unsafe fn`, and so is `enable_interrupts` on both
  targets, called in an `unsafe` block only from the entry function outside
  `critical`, or from an `unsafe fn` with the same contract (a review rule, not
  checked). Every program was migrated: `rt/`, the boards, the programs of
  `tests/e2e/` (with the same output on both targets at both levels), the ui
  tests, the snippets of `tests/rejected.rs`, the programs embedded in the Rust
  tests and the generated programs of ADR 0068. The count is under "After M5":
  860 `unsafe` blocks and 18 `unsafe fn`s in `rt/`, `tests/boards/` and
  `tests/e2e/`, 1049 operations. `tests/rejected.rs` removes the `unsafe` of
  every outer block of the programs of `tests/e2e/`, one at a time, and each
  must be rejected with `ty::unsafe-required` (over 1,300 removals, counting a
  program once per target; a second oracle for `ty::unused-unsafe`); `tests/e2e/unsafe_boundary.ers` builds a safe
  interface (a ring over a static buffer, a fill through an `unsafe fn`) on
  both targets at both levels. `PANICS` is unchanged. Left open, for the
  planner: unsafe attributes, `unsafe` on types and `impl`, an `extern fn`
  declared safe, and a check of `enable_interrupts` against `critical` and
  handlers (which would make it safe again) are not scheduled (ADR 0119, "What
  stays out"); generic bodies and function pointers owe what ADR 0119's
  Consequences list, under "M6" and in the deferred ideas.
- **M5.10 done: no recursion.** A function that runs on the target may not
  reach itself through calls, directly or through others: a cycle in the
  call graph is `analysis::recursion` (ADR 0120). The graph is the one of
  ADR 0093 (a call statement in a reachable block is an edge) without the
  checks that call the panic function. Every body compiled for the target is a
  root, `core`'s too, except those only compile time reaches: constants,
  statics, array lengths written without the `comptime` keyword and the
  top-level `comptime { }` item. A `comptime` expression inside a function or
  an array length exempts nothing (the evaluator drops its body; user
  decision of 2026-11-16, which M6 may reopen). One error for each strongly
  connected component, with a label on each call of the shortest cycle from
  its first function and a note with the cycle. The pass is
  `src/analysis/recursion.rs`, over MIR, with the components and the cycle
  in `src/analysis/call_graph.rs`; `Diagnostic` gained a note. The programs
  were migrated first: `print_u32` and `print_u64` are in each board module,
  62 e2e programs use them, and `fib`, `walk` and the ui tests that recursed
  are loops. The count is under "After M5". Left open, for M5.11 (ADR 0120,
  Consequences): the re-entry of the panic function, cycles through C and
  assembly, and a recursive function that compile time reaches and only C or
  `sym` calls. The rule is in `docs/reference.md`, "No recursion".
- **M5.11 done: the stack bound.** Every `erebos build` computes the worst-case
  depth of the program's stack and rejects the program when it is more than the
  stack `memory` declares (ADR 0123). The frames are LLVM's, measured per function
  from the `"warn-stack-size"` warnings the diagnostic handler keeps (`codegen`
  records them; no dependency, no `.stack_sizes`); the graph is MIR's calls,
  `critical`, checks and `sym` operands, plus the calls MIR does not show, assumed
  from every function to each `#[export]` function of `core` (`Mir::inserted`);
  the depth has two states, before a panic and while panicking; and the total is
  the thread, the deepest maskable handler, every unmaskable one and the faults.
  `analysis::stack-overflow` names the path that needs the most;
  `analysis::missing-stack` asks for `#[stack(N)]` on what the compiler cannot
  measure (a naked function, an `asm` without `nostack`, an `extern fn`; ADR 0122,
  a plain attribute, not under `unsafe`); `analysis::stack-cycle` rejects a cycle
  through `sym` or an inserted call. The pass is `src/analysis/stack.rs`, the one
  analysis that also reads what code generation measured, as plain numbers the
  driver passes it; `erebos build --emit=stack` prints its report. The panic
  function starts with a guard (a flag in `.bss`), so a second panic spins and the
  panic function's body runs once (ADR 0121). The oracles of ADR 0123 run in
  `tests/stack.rs`: every call of the executables' machine code is an edge of the
  report (at `-O0` direct, at `-O` through other lines, which inlining makes
  sound), and a program on QEMU measures the stack it used, through a check and
  through a fault, and it is at most the bound and at least 512 bytes. The
  migration is counted under "After M5". `PANICS` rose in `src/codegen/mod.rs` (the
  guard) and `src/analysis/stack.rs` (the check of the inserted closure), each with
  its reason in the plan. The rule is in `docs/reference.md`, "The stack bound".
  Left open: priorities and nested maskable handlers, which would make the sum of
  the parts tighter (after M6); function pointers, which ADR 0123 says will be an
  edge to every function of a compatible signature whose address is taken; the
  program's word in `#[stack(N)]`, which no oracle of the program can see (a wrong
  number, in `rt/`, a board or an `extern fn`, makes the bound wrong, as a wrong
  declared size does) and which a later tool could measure better than `clang
  -fstack-usage` by hand; a hook for what a second panic does other than spin;
  a guard for a declared fault handler that faults, which leaves ADR 0078's model;
  the machine's calls that default handlers make, which the oracle does not
  compare as edges because they are in no line of the report (the fault programs
  exercise that path at run time); and unsafe attributes (ADR 0119).
- **M6.1 done: generic functions.** `type` is a keyword and a copy type, and a
  type is an expression where a value is expected (`*const u8`, `&T`, `[T; N]`,
  `Option(T)`, a call of a function returning `type`); a constant of type `type`
  is a type alias and a function returning `type` is a type function that runs
  only in the evaluator (ADR 0125). A parameter written `comptime name: T`, of
  type `type`, an integer type, `bool` or an enum without payloads, makes a
  function generic: each distinct set of arguments is an instance, type checked,
  analysed and compiled like an ordinary function, with a symbol such as
  `fill(u8,16)`; arguments are never inferred (ADR 0126). Diagnostics of an
  instance are reported in the generic body with one note per level of the
  chain of calls that made it; the depth of an instance is its shortest chain
  (at most 64), a program makes at most 10,000 instances, and no verdict or
  output depends on the order of the items, which a final pass over the
  diagnostics and held instances released in rounds guarantee. An `unsafe`
  block of a generic function is used when one of its instances uses it
  (ADR 0127).
  `Diagnostic` holds several notes. The code is in `src/syntax/` (the forms of
  types as expressions), `src/hir/` (type values, computed types and
  `comptime` parameters), `src/ty/` (`types.rs`, `generic.rs`, `unsafety.rs`),
  `src/query.rs` (instances, edges, held instances, the limits), `src/eval.rs`
  (a value of type `type`), `src/mir/` (the type `type`, the rule Y1, instance
  bodies) and `src/diag.rs` (notes, the final pass). The program on QEMU,
  `tests/e2e/generic_functions.ers`, calls `max` with each of the ten integer
  types, `pick` with a moved and a copied struct, `fill` and `sum` with two
  lengths, `scaled` and `level` with a `bool` and an enum, `first` with a raw
  pointer and a reference, a type alias, a type function and a method with a
  `comptime` parameter, comparing each result with the same call at compile time,
  on both targets at both levels; the stack oracles of `tests/stack.rs` and the
  mechanical removal of `unsafe` of `tests/rejected.rs` run over it. `PANICS` is
  unchanged. The rules are in `docs/reference.md`, "Types as values and generic
  functions". Where ADR 0126 was revised while building (a held instance that a
  compile-time evaluation forces is checked and keeps its diagnostics), the ADR
  says so. Fixed during the milestone: the evaluator had no budget that stopped
  a type function that built ever deeper types (`*const *const ..` in a
  loop) before the stack of the compiler overflowed, found by `tests/fuzz.rs`
  on a mutation of `tests/ui/eval_type_values.ers` and present since the types
  as values of step 2; ADR 0128 (amending ADR 0125) bounds a type made at
  compile time to 64 levels (`ty::type-depth`), commits 5d2c3de and 5bd31be.
  The crashes it does not cover (deep types written in the source, nested
  expressions, a chain of structs under `size_of`, and the order of
  `ty::type-depth` and `ty::instantiation-depth` on one recursion) are entries
  of `docs/open-findings.md`. Left open, for the planner: a reference is
  accepted as a `comptime T: type` argument
  (ADR 0127's `first(&u8, r)`), against the wording of ADR 0105 that forbids it
  (settled in M6.2 by ADR 0132, which also checks those positions per instance),
  and the positions of "Where a reference may be" are checked on an instance's
  expressions but not on the types written with `T` (`let mut m: T`, `[T; 2]`),
  which an instance with `T = &u8` accepts; `ty::unused-unsafe` is not reported
  for a block of a function with an instance that was never checked, nor after
  `ty::too-many-instances`, which ADR 0127 does not say; "two instances of one
  function calling each other without a cycle" cannot be tested before
  `if comptime` (M6.4), since a branch does not prune the instances;
  `Result(T, T)` nested about 30 levels (`fn R(comptime T: type) -> type {
  Result(T, T) }`, `R(R(R(.. u8)))`) aborts the compiler with a failed
  allocation of 12 GB, since the name of the enum instance doubles at each level
  while the layout stays tiny and the depth is far below ADR 0128's limit (an
  entry of `docs/open-findings.md`; settled in M6.2 by ADR 0133, a limit on the
  size of a type); and
  generic functions are not in the generated programs of ADR 0068 nor in more of
  the snippets of `tests/rejected.rs` than the catalog's entries for the new codes.
- **M6.2 done: types made by functions.** A function whose return type is
  `type` makes a struct or an enum written as an expression, `struct { .. }` or
  `enum: u8 { .. }`, as its final expression, with `#[packed]`, `#[align(N)]`,
  `#[linear]` and `#[copy]` before it; every parameter of such a function is
  `comptime`, and the type is the function's instance, so the same arguments give
  the same type, shown as `Ring(u8, 64)` (ADR 0129). A made type's members are
  computed after the type is made, when something needs them or when the loop
  over instances checks its maker, and the members computed from inside one
  another nest at most 64 deep (`ty::instantiation-depth`, a report that names no
  instance); a finite chain through more than 64 makers is the known exception,
  revisited in M6.4 (settled in M6.4a). Its functions are written inside the expression with
  `Self`, and are generic over the type's arguments followed by their own:
  made on demand by the calls that name them, checked only when called, with
  symbols such as `ring.Ring(u8,64).push` (ADR 0130). Outside the type its
  functions, literals and variants are named through a constant or a `comptime`
  parameter of type `type` (`ByteRing::new(0)`, `T::new()`, `ByteRing { .. }`,
  `M::V`), resolved in type checking in each instance with the codes a declared
  type has, and `ty::not-a-struct`. `#[copy(cond)]` takes a `bool` required at
  compile time, with the built-in `is_copy(T)`, and a failed condition is a
  failed value (ADR 0131). A reference is a valid `comptime T: type` argument and
  the positions of ADR 0105 are checked on each instance's types (ADR 0132);
  a type built at compile time has at most 1024 names (`ty::type-size`, ADR
  0133), which closes the `Result(T, T)` abort found while closing M6.1; pointers
  to types that reach a failed value stay erroneous (ADR 0134, pinned by tests);
  and a `comptime` expression in a run-time body exempts nothing from ADR 0120
  (ADR 0135, pinned by tests). The code is in `src/syntax/` (the expression, its
  attributes and functions), `src/hir/` (made types, `literal.rs`, the paths
  through type values), `src/ty/` (`type_path.rs`, copy through `query`,
  reference positions of computed types, the derivation of linear without
  recursion from one struct to the next), `src/query.rs` and
  `src/query/composite.rs` (made structs and enums, the schedule of members,
  copy, the limits, the layout and the walk of ADR 0048 likewise), `src/eval.rs`,
  `src/mir/` (the form
  of `MakeType`, `IsCopy`) and `src/main.rs` (the compiler runs on a thread with
  16 MB of stack, so that 64 nested computations of members do not overflow it).
  The program on QEMU, `tests/e2e/made_types.ers`, has a ring buffer
  `Ring(T, N)` with `new`, `push`, `pop` and `count`, `#[copy(is_copy(T))]` and
  a made enum `Slot(T)` that `pop` returns, used with `u8`, `u32` and a
  `#[copy]` struct through a constant, a `comptime` parameter and a generic
  function over a ring, one of its instances copied, and pins in typestate,
  `Pin(comptime state: PinState)`, whose `into_output` and `into_input`
  consume a pin and whose `set_high` holds `comptime { assert(state ==
  PinState::Output); }`; each result is printed and compared with the same
  computation at compile time where it can run there, on both targets at both
  levels, and the call that `assert` rejects is the ui test
  `typeck_made_types_typestate.ers`. The stack oracles of `tests/stack.rs` and
  the mechanical removal of `unsafe` of `tests/rejected.rs` run over it.
  `PANICS` fell in two files (`src/syntax/parser.rs` 1 to 0, `src/hir/lower/expr.rs`
  3 to 2) and rose in none. The rules are in `docs/reference.md`, "Types made by
  functions". Recorded limits: a bit-field struct through a type value is
  `ty::not-a-struct`; `ty::invalid-align` of a made struct is told when it is laid
  out; calls on a type expression (`Ring(u8, 8)::new()`), paths through type
  values in patterns, one made type per function, a made type in a constant or a
  branch, and bit-field or peripheral types as expressions are not there. Fixed
  during the milestone: the walks of layout, of ADR 0048 and of linear recursed on
  the compiler's stack from one struct to the next, so a chain of a few thousand
  structs overflowed it (the chain used by value in a body still overflows MIR
  building at about 320); `offset_of` through a constant of type `type` reached an
  `unreachable!`; the injections of `tests/rejected.rs` went into the bodies of
  generic functions, which are checked in no instance when never called. Left
  open, in `docs/open-findings.md`: a deep type or expression written in the
  source still overflows the stack of the compiler (the parser, an ADR of its
  own); the members nested 64 deep take about 22 KB of stack a level in the debug
  build, which a caller of the library on a default stack may not have; a type
  refused because its instance is held stays failed if the instance is released
  later (no program found; M6.4; settled in M6.4a); a maker that nothing evaluates is reported by
  `--emit=mir` for the values its type holds; the help of a use after a move
  offers `#[copy]` for a `#[copy(false)]` type; a `comptime` parameter typed by a
  call or a constant of type `type` stops the compiler with an internal error;
  `1 + comptime(X) + self.f()` reports a bogus `ty::not-comptime`; and the
  wording of ADR 0135's context about array lengths, the user's to change. Made
  types are not in the generated programs of ADR 0068 nor in more of the
  snippets of `tests/rejected.rs` than the catalog's entries for the new codes.
  The plan, `.claude/plans/M6.2.md`, keeps the decisions of each step.
- **Types of the parameters of a generic function (between M6.2 and M6.3).**
  ADR 0136 and 0137 settle what M6.2 left: a `comptime` parameter whose type is
  written as a call or as a constant of type `type` (`comptime m: Switch`,
  `comptime n: Byte()`), which stopped the compiler with an internal error, is
  an ordinary parameter now. A `comptime` parameter's type is computed at the
  call with the arguments of the `comptime` parameters before it only, once for
  each distinct list of them, in a function of a made type as well; every other
  parameter's type is computed in the instance. A call checks the arguments of
  its `comptime` parameters first, then the instance is made and the other
  arguments are checked against it; after a failed `comptime` argument, one whose
  type needs no computing is still checked and the others are checked against
  `{error}`. The signature, a generic function with the first arguments, is a node
  of the graph of call edges besides the instances (never held, limited,
  counted, compiled or dumped), so that a failure in a `comptime` parameter's
  type has the notes of its chain, and a call written in it has the depth of the
  same call in the instance. The rules of position of ADR 0031, 0034, 0058, 0105,
  0125 and 0132 are checked on a `comptime` parameter's type before an instance
  exists, written out and computed alike, with their own codes; a written `[&u8;
  2]` is `ty::reference-position` now and no longer
  `ty::comptime-parameter-type`. A path goes through a constant or a `comptime`
  parameter only if its declared type is written `type`, with a help when the
  type is computed (ADR 0137). A `comptime` argument of type `!` (`k(die())`)
  had been dropped without a report; the evaluator reports it. The code is in
  `src/ty/generic.rs` (the two passes, the signatures of a call), `src/query.rs`
  (the mark of a body, the nodes of the graph, `in_signature`), `src/ty.rs` and
  `src/ty/types.rs` (the reports of a signature), `src/hir/` (the mark, the span
  of a parameter's type, the help of ADR 0137) and `src/diag.rs`. The program on
  QEMU, `tests/e2e/comptime_parameter_types.ers`, prints each result and
  compares it with the same call under `comptime`: a declared enum, a length, a
  call giving `u8` and a made enum as types of a first parameter, `comptime v:
  Id(T)`, run-time parameters of a computed type and length before, between and
  after the `comptime` ones in a function and in a function of a declared type,
  a made struct whose maker has a `comptime` parameter of a computed type, and
  arguments with effects (`say(b'a', 1)`) in order on both sides of a `comptime`
  one, on both targets at both levels. `PANICS` is unchanged. The rules are in
  `docs/reference.md`, "`comptime` parameters", "Calls and instances", "Depth,
  number and chain of instances", "What an instance reports" and "Paths through
  type values". Left open, in `docs/open-findings.md`: a peripheral type through
  a type value is not `ty::peripheral-by-value` (ADR 0136 lists it; the user
  decided on 2026-11-23 to leave it); compile-time evaluations nested without
  end, which now include a `comptime` parameter whose type names its own function
  with a new argument, overflow the stack of the compiler (a decision of M6.4,
  pending decisions; settled in M6.4a); and the injected errors of `tests/rejected.rs` skip the
  functions of made types that are called. The plan is
  `.claude/plans/M6.2-comptime-type-param.md`, with the decisions of each step.
- **M6.3 done: `Option` and `Result` in `core`.** `!` is the type of a payload
  value in any enum, declared or made, and an argument of `Option` and `Result`
  (ADR 0138): a variant with such a payload has no value, so a `match` need not
  cover it and `?` never takes it, an arm that names one is accepted, optional
  and no code, the tag of such a variant is a value that is no variant, its
  payload takes no bytes, and `is_copy(!)` is true; `!` stays no type of memory
  in a field, an element, a pointee, a static, a constant or a layout query, and
  a parameter of type `!` stays `ty::param-type`. `Option` and `Result` are `pub
  fn`s of `core`, written in `rt/core.ers` as any function that makes a type,
  and their types are the enums that definition makes, with their copy by
  `#[copy(is_copy(T))]` (ADR 0139); the names stay built-in (`use core::Option;`
  is `resolve::duplicate-type`), `core::Option(u8)` and `use core::Result as R;`
  mean the same function, a call keeps a form of its own, whose arguments are
  types and are checked where the program writes them, and `?` finds the
  variants in the definition by name. Their instances are no level of a chain
  and count for no limit; the enum definitions written in Rust, the special case
  of copy and `src/builtin.rs` are gone. A call may be followed by `::` (ADR
  0140): `Ring(u8, 8)::new(0)`, `Option(u32)::None` and a chain such as
  `Pair(u8, u16)::Wrapped()::new(4)` in expressions, and `Pair(u8,
  u16)::First()`, `P::First()`, `T::First()` and `Self::First()` in type
  positions, so that a signature may name the types a parameter offers
  (`Bus::Error()`); the variants of made enums are shown as `.V` where a
  diagnostic says what to write. The code is in `rt/core.ers`, `src/syntax/`
  (the call path and chain of type calls), `src/hir/` (the two functions' ids,
  `applied_enum`, `type_value_call`, `call_path`), `src/query.rs` (`core_enum`,
  the makers of the two, the copy condition), `src/ty/usefulness.rs` and
  `src/ty/pattern.rs` (coverage with variants without a value), `src/ty/copy.rs`
  (`is_copy(!)`) and `src/mir/build.rs` (arms that never run, `?`). The program
  on QEMU, `tests/e2e/generic_errors.ers`, has a driver `Sensor(comptime Bus:
  type, comptime E: type)` over a bus that can fail (`E = BusError`) and one
  that cannot (`E = !`, so `read` returns `Result(u8, !)`), passing errors on
  with `?` and with a `match` that has an `.Err(let e: E)` arm, the caller of
  the infallible one writing `.Ok` alone; each result is printed and compared
  with the same computation under `comptime`, on both targets at both levels,
  and every other e2e program gives the same output. The layouts of `Result(u32,
  !)` and the others against clang, `Result(u32, !)` across calls to C, and a
  tag that names `Err` read from memory (one program per panic) are in
  `tests/layout/` and `tests/e2e/`. `PANICS` rose in `src/hir/lower.rs` (9 to
  10, the `core_item` of the two functions, reached only if the shipped
  `rt/core.ers` lacks one) and fell in `src/hir/mod.rs` (3 to 2);
  `tests/architecture.rs` lost its `builtin` entries. The rules are in
  `docs/reference.md`, "`Option` and `Result`", "Variants without a value" (in
  "Enums"), "`match`", "The `?` operator", "`core`" and "Paths through a call
  that gives a type". Not in M6.3, and with no step yet: functions of `Option`
  and `Result` (`is_some`, `unwrap_or`; ADR 0139 says adding them later breaks
  nothing), a struct literal after a call and paths through a call in patterns
  (ADR 0140). A parameter of type `!` in an instance and a `match` on `!` wait
  for `if comptime` in M6.4b, which is the way around them (ADR 0138). The plan,
  `.claude/plans/M6.3.md`, keeps the decisions of each step.
- **M6.4a done: limits of compile-time evaluation.** An evaluation of height more
  than 256 in the graph of what needs what is `eval::nesting-depth` (ADR 0141):
  the height counts constants, statics, `comptime` expressions, arguments,
  lengths, computed types and the members of made types, each needing the next,
  and the same verdict holds whatever the order of the items, in place of ADR
  0129's 64 members computed inside each other (a chain of 70 makers, which
  failed or passed by the order, is accepted; 257 constants are rejected, and 600
  constants, which overflowed the stack written first to last and compiled
  written last to first, are rejected in any order). The compiler runs on a
  thread with 256 MB of stack that `driver` starts, so the limit fits in a debug
  build and every caller of the library has it; a thread that cannot be started
  is an error of the command. Holding an instance only delays (ADR 0142): the
  members of a made type and the condition of its `#[copy]` are computed when
  needed whether the instance is held or not, so no type stays failed because of
  where its instance was met first, and only the first instance past depth 64 of
  a chain is `ty::instantiation-depth` (one report for `comptime f(N + 1)`
  without end, where about 190 were reported). The loop over instances does not
  check the parts of a held instance (the bodies of its lengths, types and
  `comptime` expressions) until it is released, a rule that ADR 0142 does not
  state and that `docs/reference.md` describes. The code is in `src/driver.rs`
  (the thread), `src/query/needs.rs` (what each result needs, the stack of nodes,
  the heights by Tarjan's algorithm without recursion) and `src/query.rs` (the
  refusal at 256 evaluations in progress, its conclusion, `first_held`, the parts
  of held instances); the report is `unchained`, as ADR 0129's was. The program
  on QEMU, `tests/e2e/nested_evaluations.ers`, has a chain of 70 makers (each
  with a length `size_of` of the next and a field of its own), a chain of 100
  functions that need the next through a `comptime` expression, a length, an
  argument or a computed type, a chain of 200 constants written first to last and
  four made types that point to each other; each result is printed and compared
  with the same computation under `comptime`, on both targets at both levels.
  `tests/nesting.rs` builds each kind of chain at the limit and past it in three
  orders, to `typeck`, to MIR and, if accepted, to LLVM IR, and has the order test
  of ADR 0142; ui files hold the endless chains with one diagnostic each
  (`typeck_nesting_*.ers`, `typeck_endless_*.ers`). `PANICS` is unchanged. The
  rules are in `docs/reference.md`, "How deep compile-time evaluations may nest",
  "When the members are computed" and "Depth, number and chain of instances".
  Left open, in `docs/open-findings.md`: the time of checking N made types grows
  with the cube of N (300 makers take 3.5 s in the debug build, because each
  members' computation runs the report passes over every written type; a chain
  at the limit takes 0.4 to 1 s); a deep expression or type written in the source
  overflows the parser, so a chain of evaluations that each hold one is not
  covered; MIR building recurses from a struct to the one it holds by value
  (the stack moves the point); ADR 0142 lacks a sentence on the parts of a held
  instance; the number of signatures has no limit (M6.4b). The plan,
  `.claude/plans/M6.4a.md`, keeps the decisions of each step.
- **M6.4b done: branches at compile time.** `if comptime cond` checks and
  compiles only the branch that the condition selects in each instance, in every
  function, a non-generic one too (ADR 0143): the condition is evaluated while
  its body is checked, and the branch not taken gets name resolution only, so it
  makes no instance, computes no type and has no MIR. A branch ends a chain of
  instances or of made types (`f(63)` down to `f(0)`; `List(31)` with `Next`),
  within the limits as they were, and an `unsafe` block with a branch that no
  instance takes is not `ty::unused-unsafe`. `compile_error(&b"..")` is an
  error wherever it is checked, with the instance's name in the message, so each
  rejected instance is one diagnostic (ADR 0144). Eight queries on types
  (`is_integer`, `is_signed`, `is_pointer`, `is_reference`, `is_array`,
  `is_slice`, `is_struct`, `is_enum`) join `is_copy` as one form in HIR and one
  operation in MIR (ADR 0145). Signatures have a limit of their own, 100,000,
  reported as `ty::too-many-instances` (ADR 0146); the ADR's failing tree takes
  32 to 33 s to reach it in the debug build and 4.9 s in the release build, which
  the user accepted. The only new diagnostic codes are `ty::compile-error` and
  `ty::compile-error-message`. `src/query.rs` was first split into the modules
  of `src/query/`. A change the ADRs did not ask for: the argument of a
  `comptime` parameter whose own check failed is no longer evaluated, which
  ended panics of the compiler (the user's decision of 2026-11-29).
  The code is in `src/ty/branch.rs`, `src/ty/compile_error.rs`,
  `src/ty/type_query.rs`, `src/ty/unsafety.rs`, `src/hir/mod.rs` (the walk of
  the code that was checked) and `src/query/`. The program on QEMU,
  `tests/e2e/compile_time_branches.ers`, has a generic `put` with a branch per
  kind of type, a finite chain of instances and one of types through one maker, a
  driver that skips a call of a parameter of type `!`, and a non-generic function
  under a constant; each result is printed and compared with the same
  computation under `comptime`, on both targets at both levels, and the
  instances that `compile_error` rejects are ui tests. The count of panics in
  `tests/architecture.rs` did not grow (the split of `src/query.rs` only moved
  them). The rules are in `docs/reference.md`, under "Types as values and generic
  functions" ("`if comptime`", "`compile_error`", "Queries on types", "Calls and
  instances", "Depth, number and chain of instances"), and in "`unsafe`",
  "Control flow", "When the members are computed" and "Diagnostics". Not in
  M6.4b: requirements and the queries on the fields and functions of a type
  (M6.5); and, with no step yet, queries that take a type apart, `match comptime`
  and `while comptime`, and a message of `compile_error` computed at compile
  time. Left open, in `docs/open-findings.md`: panics on a variable of type
  `type` in code that runs at compile time, on an array of references or of
  linear values written as a type value and on a failed length in the members of
  a type never made; a made struct too large that only a type in a branch makes,
  which `build` accepts; a computed type that fails the same way in two
  instances, reported twice; the time of the limit on signatures; where the
  wording of ADR 0138 and of ADR 0144 differs from what the compiler does; and
  two gaps in the tests, what the program on QEMU does not notice of `Next` and
  what `tests/rejected.rs` no longer injects into. The plan,
  `.claude/plans/M6.4b.md`, keeps the decisions of each step.
- **M6.5 done: requirements.** `comptime fn` declares a compile-time function
  (ADR 0147): never compiled for the target, it may recurse, its body asks
  queries on types without `comptime`, and a call of it at run time, outside a
  place required at compile time, is `ty::comptime-fn-at-run-time`. Seven
  queries ask the fields and functions of a type (ADR 0148): `has_field`,
  `field_type`, `has_fn`, `is_generic_fn`, `fn_params`, `fn_param` and
  `fn_return`, with the name written as an identifier and visibility judged
  where the query is written; one that has no answer is `eval::member-query`
  only in an evaluation that runs it, and none makes an instance. `where`, a
  new keyword, gives a generic function its requirements (ADR 0149): `comptime`
  expressions of type `bool`, evaluated in order, up to the first false one,
  once for each list of `comptime` arguments, in the signature with all of
  them, before the instance is found or made; a false one is
  `ty::requirement-not-met` at each call, with its text and place. A `fix` the
  step needed (ADR 0150): the stack bound took for granted that ADR 0120
  rejects every cycle of calls, so a recursive function that only compile time
  ran failed the build with `analysis::stack-cycle`; such a cycle is now an
  error only when a part of the bound reaches it, and the report says `depth
  unbounded` of the others. The other new diagnostic codes are
  `resolve::member-name` and `resolve::where-not-generic`. The code is in
  `src/ty/requirement.rs`, `src/ty/type_query.rs`, `src/query/functions.rs`,
  `src/query/computed.rs`, `src/query/instances.rs`, `src/hir/lower/` and
  `src/analysis/stack.rs`. The program on QEMU, `tests/e2e/requirements.ers`,
  has a driver generic over a bus whose requirement `is_bus`, a compile-time
  function, asks every query on fields and functions, used with two buses; made
  types with requirements, one with a function that only a bus that counts
  accesses has; and a compile-time function that recurses. Each result is
  printed and compared with the same computation under `comptime`, on both
  targets at both levels, and the rejected instances are ui tests
  (`typeck_requirement_bus.ers`, `typeck_requirement_ring.ers`). The count of
  panics in `tests/architecture.rs` did not grow. The rules are in
  `docs/reference.md`, under "Types as values and generic functions"
  ("Compile-time functions: `comptime fn`", "Queries on fields and functions",
  "Requirements: `where`", "Calls and instances", "Depth, number and chain of
  instances"), and in "No recursion", "The stack bound" and "Diagnostics". Not
  in M6.5, and with no step yet: function types and a pattern of a signature in
  a query, queries on the registers of a peripheral type and the fields of a
  bit-field struct, queries that take a type apart, `match comptime` and `while
  comptime`, a computed message of `compile_error`, names given as byte strings
  and `comptime` parameters of other kinds. Requirements are not checked
  against a body and choose between no functions (ADR 0149, as ADR 0124 has
  it). Left open, in `docs/open-findings.md`: a recursion from signature to
  signature, which gives one `ty::instantiation-depth` for each instance past
  the depth, against ADR 0142; two cases where a diagnostic's chain or place
  follows the symbol of a body or the order of the calls; and where the words
  of ADR 0028, 0127, 0130 and 0149 differ from what the compiler does. The
  plan, `.claude/plans/M6.5.md`, keeps the decisions of each step.
- **M6 done.** Types are values and `comptime` parameters make generics, in the
  Zig model, monomorphized (ADR 0027, 0124): the steps are under "M6 steps".
  What is agreed as useful and not scheduled is under "Deferred ideas", with
  a suggested order; M7 (defined 2026-12-09) takes the first three items of
  its tier 1, under "M7 steps".
- **M7.1 done: `for` and loop labels.** `for NAME: TYPE in START..END { }`
  counts over a half-open range of integers (ADR 0152): `for` is a keyword, the
  type of the variable is written and checked, with the bounds, against an
  integer type (`ty::for-variable-type`), and `in` is a word recognized only
  there. The bounds run once, in order, before the first iteration; the
  variable is a new immutable local of each iteration; the step comes before the
  body, so `continue` goes on with the next value and nothing skips it or
  wraps, and `END` may be the largest value of the type. `..=`, a bound left
  out, a range that is no range, `break value` (`resolve::break-value-in-for`)
  and a `for` without a type are errors with helps. At compile time a `for`
  counts against the step limit as a `while` does, and the body of one whose
  bounds are both known with start not below end is not checked by the rules on
  known values. Labels (ADR 0153) are a token, `'` and a name, on `loop`,
  `while` and `for`, named by `break 'a`, `break 'a value` and `continue 'a`,
  which leave the `critical` blocks between them as an unlabelled jump does; a
  label no enclosing loop has is `resolve::unknown-label`, and one an enclosing
  loop has is `resolve::duplicate-label`. A lone `'` stays
  `lexer::unexpected-character`, with a help on `'a'` and on a label that is a
  keyword. The code is in `src/syntax/` (the label token, `for_expr`,
  `loop_expr`), `src/hir/lower/expr.rs` (the loops stack with kinds and labels),
  `src/ty.rs` and the walks over HIR that had a `while` case, and
  `src/mir/build.rs` and `src/mir/build/known.rs`: MIR has no new construct,
  so validation, the analyses, the evaluator and codegen did not change. The
  program on QEMU, `tests/e2e/for_loops.ers`, has bounds that are calls
  counting how often they run, bodies that assign what a bound read, a `u8`
  range ending at 255, signed ranges across zero, empty ranges, a search over a
  grid left with `break 'outer` and `continue 'outer`, and a `loop` left with
  `break 'outer value` from inside a `for`, also inside `critical`; each result
  is printed and compared with the same computation under `comptime`, on both
  targets at both levels. The program generator of ADR 0068 writes `for` and
  labelled jumps, and `tests/rejected.rs` knows an empty `for` as a block that is
  not checked. The count of panics in `tests/architecture.rs` did not grow. The
  rules are in `docs/reference.md`, under "Lexical structure", "Control flow"
  ("`for`", "Loop labels"), "Checks on values known at compile time" and
  "Diagnostics". Not in M7.1, and with no step yet: general iterators, ranges
  going down, steps other than 1, inclusive ranges, labelled blocks, and
  removing the index checks that the bounds of a `for` prove. Left open, in the
  plan `.claude/plans/M7.1.md` ("Left open"): a compiler panic in type checking
  found while checking step 3, that the commit before M7.1 already has and that
  no `for` or label takes part in (a `debug_assert` of `FieldDefs::deref` with
  two made structs that point to each other and a `#[linear]` struct). The
  plan keeps the decisions of each step. Next is M7.2, loop variants.
- **M7.2 done: loop variants.** `while COND decreases V { }` and `loop decreases
  V { }` state why a loop ends (ADR 0154): `V` is an unsigned integer
  (`u8`, `u16`, `u32`, `u64` or `usize`, else `ty::variant-type`), evaluated at
  the start of each iteration that starts, after the condition holds and before
  the body, and compared with the value of the iteration before; an iteration
  that starts with a variant not below it calls the panic function, with the new
  reason `PanicReason::LoopVariant = 6` ("loop variant did not decrease"),
  located at `decreases`. So a loop with a variant ends or panics, and never
  hangs silently. The first iteration of each entry compares nothing,
  `continue` reaches the check through the condition, and `break`, `return` and
  `?` leave without one. `decreases` is a word recognized after a condition and
  after `loop`, no keyword, and a `for` takes none. The variant of a `loop` has
  no condition to guard it, so it must still be smaller in the iteration that
  breaks; a `while` with the test as its condition is the form for a variant
  that only holds under one. A variant known at compile time never changes and
  is `ty::known-variant`, also on a `loop` that leaves in its first iteration,
  and not in code the rules on known values do not check. No loop needs a
  variant: requiring one stays deferred to the effect system. The code is in
  `src/syntax/` (`loop_variant`), `src/hir/` (the variant on `While` and `Loop`),
  `src/ty/` (the check and the walks), and `src/mir/build.rs` and
  `src/mir/build/known.rs`: MIR has no new construct but the cause
  `PanicCause::LoopVariant`, so validation, the analyses, the evaluator and
  codegen see an ordinary loop with an ordinary check. `rt/core.ers` gains the
  variant of `PanicReason`, and every handler of `tests/e2e` that matches the
  reason without a catch-all arm gained an arm. The programs on QEMU are
  `tests/e2e/loop_variants.ers` (a binary search, a step of 2 with `n` odd, a
  `continue`, a `u8` countdown from 255, a labelled `while` around a `for`, an
  inner loop re-entered with a larger first variant, a variant read through a
  call that counts how often it runs, and a `return` and a `?` out of loops
  whose next variant would not have decreased; each result printed and compared
  with the same computation under `comptime`) and
  `tests/e2e/panic_loop_variant.ers` (a variant that does not decrease on the
  third iteration, checked by the reason, file, line and column that its panic
  function prints, and by its exit code), on both targets at both levels. The
  program generator of ADR 0068 writes variants (`BOUND - COUNTER`), and
  `tests/rejected.rs` has a snippet for each of `ty::variant-type` and
  `ty::known-variant`. The count of panics in `tests/architecture.rs` did not
  grow. The rules are in `docs/reference.md`, under "Lexical structure",
  "Control flow" ("Loop variants"), "Checks on values known at compile time",
  "Panic information" and "Diagnostics". Not in M7.2, and with no step yet:
  signed variants and several variants compared in order. The compiler panic
  that M7.1 left open (a `debug_assert` of `FieldDefs::deref` with two made
  structs that point to each other and a `#[linear]` struct) showed again while
  step 3 added a snippet, and was fixed in 405b9de. The plan
  `.claude/plans/M7.2.md` keeps the decisions of each step. Next is M7.3,
  variants proved.
- **M7.3 done: variants proved; M7 done.** The compiler proves that the variant
  of a loop decreases where it can, and removes the check of each loop it
  proves, at `-O0` and at `-O` alike (ADR 0155). The proof is an analysis over
  MIR, so it is the same at both levels and on both targets: it follows two
  iterations in a row along every path, knowing constants, sums and differences
  modulo `2^w`, the length of a slice, quotients, shifts by a constant and
  remainders of the unsigned integers and `bool`s whose address is never taken,
  and what the `if`s and `while` conditions it passes tell (a `match` only that
  its `_` arm is none of the cases), and shows `V' < V` by one of six rules
  (D1 to D6: a counter set low, a countdown or a step by a constant, also one
  that wraps when the bounds put `V'` below the wrapped value, a division, the
  two halves of a binary search, and Euclid's algorithm). A check it does not prove stays as ADR 0154 builds it, and no
  program is accepted or rejected by the proof; code run at compile time keeps
  every check, and the analyses of statics, recursion and borrows see the program
  with all of them (the stack bound measures what is flashed). `erebos build --emit=variants` prints a line for each loop
  variant, with the file, line and column of `decreases`, the function and
  `proved` or `checked:` with a reason (`too many paths`, `the variant's value
  is not known`, `not shown to decrease`), and `erebos build` stays silent
  (ADR 0156). The code is in `src/mir/variants.rs` (the check found again in
  MIR, the rule V1 of the validator, `Mir::remove_checks`), `src/analysis/variants.rs`
  with `variants/value.rs` and `variants/bounds.rs` (the values, the bounds and
  the rules), and `src/driver.rs` (`Stage::Variants`, the removal before
  `leave_out`). The programs on QEMU are those of M7.2, unchanged and with the
  same output (`tests/e2e/loop_variants.ers`, `panic_loop_variant.ers`), where
  the checks of `search`, `skip_odd`, `countdown`, `find` and `entered_again`
  are gone and those of `step_by_two`, `counted`, `leave_by_return`,
  `leave_by_try` and of the panic program stay. `tests/variants.rs` guards the
  proof: it generates loops over `u8` variables and runs each one reported as
  proved on a model, from every starting value of two of the variables and some
  of the third, looking for a second iteration that does not decrease (`EREBOS_VARIANT_LOOPS`, `EREBOS_VARIANT_SEED`). The
  count of panics in `tests/architecture.rs` did not grow. The rules are in
  `docs/reference.md`, under "Control flow" ("Proved loop variants"), "Building"
  and "Panic information". Not in M7.3, and with no step yet: signed variants and
  several variants compared in order (as in M7.2), values the proof does not
  follow (fields, widening casts, products), the path or the values of a check
  that stays in the report, and a way to demand a proof. The plan
  `.claude/plans/M7.3.md` keeps the decisions of each step. M8 (defined
  2026-12-19) takes item 4 of tier 1 of the suggested order, pre- and
  postconditions, under "M8 steps". Next is M8.1, contracts checked.
