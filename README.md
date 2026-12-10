<p align="center">
  <img alt="Erebos: a small systems language for bare metal" src="docs/images/banner.jpg" width="100%">
</p>

<p align="center">
  <strong>A small systems language for bare metal, where memory maps, registers and interrupts are part of the language.</strong>
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: Apache 2.0" src="https://img.shields.io/badge/license-Apache%202.0-blue.svg"></a>
  <img alt="Targets: riscv32, thumbv7m" src="https://img.shields.io/badge/targets-riscv32%20%7C%20thumbv7m-informational">
  <img alt="Backend: LLVM 22" src="https://img.shields.io/badge/backend-LLVM%2022-lightgrey">
  <img alt="Status: experimental" src="https://img.shields.io/badge/status-experimental-orange">
</p>

---

Erebos is a Rust-inspired language for code that runs with **nothing underneath
it**: no operating system, no standard library, no runtime, no heap. The things
firmware is made of (where code and the stack live, the registers of a device,
interrupt handlers) are written in the language, and the compiler checks them,
instead of being left to linker scripts, C macros and vendor headers.

```rust
// Where code, data and the stack go: the linker script is generated from this.
memory {
    region FLASH { origin: 0x8000_0000, size: 0x0400_0000 }
    region RAM { origin: 0x8400_0000, size: 0x0400_0000 }
    code in FLASH;
    data in RAM;
    stack in RAM { size: 0x1_0000 }
}

// A 16550 UART, declared in the language: registers at offsets, with access modes.
peripheral Uart16550 {
    write thr: u8 at 0x00,
    read lsr: u8 at 0x05,
}

peripheral UART0: Uart16550 at 0x1000_0000;

impl Uart16550 {
    fn write(&mut self, s: &[u8]) {
        let mut i: usize = 0;
        while i < len(s) {
            while (self.lsr & 0x20) == 0 {} // wait until the transmitter is empty
            self.thr = s[i];                // a volatile write, always
            i += 1;
        }
    }
}

// QEMU's test device: writing 0x5555 stops the machine with success.
peripheral Finisher {
    write cmd: u32 at 0x0,
}

peripheral FINISHER: Finisher at 0x0010_0000;

entry fn main() -> ! {
    UART0.write(&b"Hello from Erebos!\n");
    FINISHER.cmd = 0x5555;
    loop {}
}

panic fn on_panic() -> ! {
    loop {}
}
```

```console
$ erebos build hello.ers
$ qemu-system-riscv32 -machine virt -nographic -bios none -kernel hello.elf
Hello from Erebos!
```

That is the whole program. There is no startup file, linker script or
register header next to it. Mistakes against the hardware are compile errors:

```console
$ erebos build bad.ers
ty::write-to-read-only

  × the register `lsr` of `Uart16550` is read-only
    ╭─[bad.ers:13:10]
 13 │     read lsr: u8 at 0x05,
    ·          ─┬─
    ·           ╰── declared `read`
    ╰────
    ╭─[bad.ers:38:5]
 38 │     UART0.lsr = 0;
    ·     ────┬────
    ·         ╰── written here
    ╰────
  help: a `read` register can only be read; declare it `read write` if the device also lets it be
        written (ADR 0058)
```

The compiler also knows how much stack the program can use in the worst case:

```console
$ erebos build hello.ers --emit=stack
worst case: 880 bytes, 65536 declared
thread context: 272 bytes: `_start` (0) → `main` (32) → `Uart16550::write` (32) → ...
```

## Why Erebos

- **It fits in one head.** The language is small on purpose. Every feature
  has a written reason, and the whole language is described in a single
  [reference](docs/reference.md).
- **The machine is explicit.** No type inference, no implicit conversions.
  Integer `+ - *` wrap, division is checked, and every access to a register
  is volatile with the access mode that was declared for it.
- **What is left out is left out on purpose.** There is no heap, no OS
  support, no recursion in code that runs on the target, and only the C ABI.
  Each of these cuts is an [architecture decision](docs/adr/README.md), not
  a gap waiting to be filled.

## Features

| | |
|---|---|
| **Memory maps** | `memory { }` blocks declare regions and where code, data and the stack go. The linker script is generated, and overflows are diagnostics. |
| **Peripherals** | `peripheral` blocks with registers, bit fields, enums in fields, register arrays and clusters, access modes and reset values, all as native MMIO. |
| **SVD import** | `erebos svd chip.svd` writes Erebos source from a vendor SVD file. The ESP32-C3's is generated, compiled and tested. |
| **Interrupts** | Interrupt handlers, vector tables and external interrupts are language constructs on both targets. Startup code is written in Erebos itself. |
| **Low level** | Inline `asm` with operands, naked functions, compiler and hardware fences, `#[packed]`, `#[align(N)]`, C layout checked against clang. |
| **Ownership** | Moves, linear types, references with borrow checking, methods, and `unsafe` blocks for what the checks cannot cover. |
| **Stack bound** | The compiler computes the worst-case stack of every context (thread, handlers, faults) and checks it against the declared stack. |
| **Compile time** | `comptime` code runs in the compiler. Types are values, and generics are monomorphized in the Zig model, with requirements checked at compile time. |
| **Data** | Structs, arrays, slices, enums with payloads, exhaustive `match`, `Option` and `Result` with `?`, byte strings, statics. |
| **C interop** | Call C and be called from C through the target's real C ABI, aggregates by value included. |

## Targets

| Target | Machine (QEMU) | ABI |
|---|---|---|
| `riscv32imac-unknown-none-elf` (default) | `virt` | riscv32 ilp32 |
| `thumbv7m-none-eabi` | `mps2-an385` (Cortex-M3) | AAPCS |

Select one with `--target <name>`.

## Getting started

You need:

- **Rust** (stable, edition 2024)
- **LLVM 22** with `clang` and `ld.lld`, pointed to by `LLVM_SYS_221_PREFIX`
- **QEMU** with `qemu-system-riscv32` and `qemu-system-arm`, to run programs

On Linux, LLVM 22 comes from <https://apt.llvm.org> (`llvm-22-dev`,
`libpolly-22-dev`, `lld-22`), and the build needs
`export CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu`, because the repository's
Cargo configuration targets Windows. The Windows setup has a few extra steps,
which are described step by step in
[CONTRIBUTING.md](CONTRIBUTING.md#development-environment).

```console
$ cargo run --release -- build hello.ers -O
$ qemu-system-riscv32 -machine virt -nographic -bios none -kernel hello.elf
Hello from Erebos!
```

`erebos build --emit=<stage>` prints any stage of the compiler instead of
building (`tokens`, `ast`, `hir`, `typeck`, `mir`, `variants`, `linker-script`,
`llvm-ir`, `stack`). This is the quickest way to see what the compiler does with a
program.

For more programs, see [`tests/e2e/`](tests/e2e/): every file there is a
complete program with the output it must print on QEMU. Syntax highlighting
for VS Code is in [`editors/vscode/`](editors/vscode/).

## How it is verified

A compiler for bare metal is only useful if it is right, so most of the work
in this repository is in checking it:

- **End-to-end on QEMU.** Over 150 programs are built and run on every target
  they apply to, both unoptimized and with `-O`, and each must print exactly
  the expected output and exit with the expected code.
- **Snapshots of every stage.** Over 1,000 UI tests pin down tokens, syntax
  trees, types, MIR and diagnostics.
- **Layout against clang.** Struct sizes, alignments and offsets are compared
  with what clang computes for the same C structs on each target.
- **The ABI against C.** Programs call C code built by clang and are called by
  it, with aggregates passed by value.
- **Generated programs, two oracles.** Random programs are evaluated by the
  compile-time interpreter and run on QEMU, and both results must agree
  ([ADR 0068](docs/adr/0068-generated-programs-checked-against-oracles.md)).
- **Injected errors.** Valid programs are given one error each, and the
  compiler must reject every one
  ([ADR 0069](docs/adr/0069-programs-with-an-injected-error-are-rejected.md)).
- **The stack bound against reality.** The computed bound is compared with the
  calls in the machine code and with the stack measured on QEMU.
- **Architecture rules as tests.** Which compiler layer may use which is
  checked by [`tests/architecture.rs`](tests/architecture.rs).

The whole gate is one command: [`scripts/check.sh`](scripts/check.sh).

## Architecture

The compiler is one Rust crate, with one module per layer. Each layer only
consumes the output of the layer before it
([ADR 0003](docs/adr/0003-layered-compiler-pipeline.md)).

```mermaid
flowchart LR
    src[".ers source"] --> lex[Lexer] --> parse[Parser] --> hir[HIR]
    hir --> ty[Type checking] --> mir[MIR]
    mir --> an["Analyses<br/>(moves, borrows, stack)"]
    mir --> cg["Codegen<br/>(LLVM)"] --> link["Link<br/>(ld.lld)"] --> elf[".elf"]
    ev["Compile-time<br/>evaluator"] -. values .-> ty
    ev -. values .-> mir
```

The lexer and parser are hand-written, diagnostics are reported with
[`miette`](https://github.com/zkat/miette), and code is generated through
[`inkwell`](https://github.com/TheDan64/inkwell). The `core` module, which is
built into every program, is written in Erebos and lives in [`rt/`](rt/).

## Design decisions

Every decision about the language and the compiler is written down as an
**Architecture Decision Record**: what was decided, the options that were
considered, and why. There are over 150 of them, and the accepted ones are
binding. Start from the [index](docs/adr/README.md).

## Status

Erebos is **experimental**. The language still changes between milestones,
and nothing about it is stable yet.

The milestones M0 to M6 are done: from booting on QEMU, through compound data,
memory maps and peripherals, interrupts and inline assembly, ownership and
borrow checking, to compile-time code and generics. See the
[roadmap](docs/roadmap.md) for what each one delivered and what comes next.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for the development environment, the
quality gates, the test suites and the commit conventions. AI coding agents
should also read [AGENTS.md](AGENTS.md).

## License

Licensed under the [Apache License 2.0](LICENSE). See also [NOTICE](NOTICE).
