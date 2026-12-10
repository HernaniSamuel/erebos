# Agent guide

Instructions for AI coding agents working on Erebos. Humans: see
[`CONTRIBUTING.md`](CONTRIBUTING.md), which also applies to agents.

## What Erebos is

A small, Rust-inspired systems language for **bare metal only**: no OS, no
std, no runtime, no heap. Hardware concepts (memory maps, MMIO, interrupts)
become language constructs. The compiler is written in Rust and uses LLVM via
`inkwell`.

## Before you change anything

1. Read the ADR index in [`docs/adr/README.md`](docs/adr/README.md). The
   accepted ADRs are binding.
2. Check [`docs/roadmap.md`](docs/roadmap.md) to see which milestone is
   current. Do not implement features from later milestones unless asked.
3. If a task requires contradicting an ADR, **stop and say so**. Do not
   silently work around it. Propose a new ADR instead.

## Hard rules

- Everything in the repository is in **English**, even when the conversation
  is in another language.
- Respect layer boundaries (ADR 0003, 0028): a compiler layer only consumes
  the output of the layer directly before it. The one edge back: type
  checking and MIR building ask the compile-time evaluator for values, and
  get values, never MIR. Codegen sees only MIR and evaluated data. The
  evaluator names HIR items only by their ids, and `query` schedules all
  of it (ADR 0063). Analyses (`src/analysis/`, ADR 0093) read only MIR; the
  stack bound (`src/analysis/stack.rs`, ADR 0123) also reads the frame sizes
  that codegen measured, as plain numbers the driver passes it.
  `tests/architecture.rs` checks the modules each
  layer may name; do not widen its tables to make it pass, ask.
- No type inference and no implicit conversions (ADR 0008).
- Integer `+ - *` wrap; never emit `nsw`/`nuw` (ADR 0007).
- Only the target C ABI exists (ADR 0006). Aggregates cross calls by value,
  with the riscv32 rules of ADR 0025 and the AAPCS rules of ADR 0075 on
  thumbv7m.
- Hand-written lexer and parser; do not add parser generators (ADR 0004).
- User errors produce `miette` diagnostics with spans, never panics.
- Do not add dependencies without stating why in the commit body.

## Workflow

- For questions about Rust symbols (definitions, references, callers,
  implementations, types), prefer the language server (the `LSP` tool)
  over text search when it is available; use text search for everything
  else (diagnostic messages, ADRs, snapshots, comments). The server needs
  a few seconds to load the workspace: an empty answer right after it
  starts means retry, not "no results".
- Read only what the task needs. In a large file (several hundred lines,
  like `src/ty.rs` or `docs/reference.md`), find the part with the
  language server or a search and read that range; read a whole file only
  when the task needs all of it. Do not read again what is already in
  your context and has not changed since. Read again when something else
  may have changed it: `cargo fmt`, a snapshot update, another agent, or
  a compaction of your context, or when an edit fails because the text
  differs.
- Work in small steps that each build and pass
  `cargo fmt --all && cargo clippy --all-targets -- -D warnings && cargo test`.
- Add or update tests with every change (snapshot tests per layer,
  end-to-end tests on QEMU).
- Commit messages follow Conventional Commits with layer scopes
  (see `CONTRIBUTING.md`). Only commit when asked.
- When you make a design decision that is not covered by an ADR, write it
  down as a `Proposed` ADR and flag it to the user.
- Record every other choice you make that the plan, an ADR or the
  existing code does not dictate (where code lives, what a diagnostic
  says and where, why one approach over another, which tests): under
  `Decisions` in the plan step, or in the commit body when there is no
  plan. Plans are versioned so that this record is kept.

## Project layout

```
docs/adr/       Architecture Decision Records (binding)
docs/roadmap.md Milestones and pending decisions
docs/reference.md The language as implemented (keep in sync with the compiler)
docs/open-findings.md Minor findings left open, to work off between steps
.claude/plans/  Implementation plan per roadmap step, with the decisions taken while building it
src/            Compiler (single crate; modules per layer, see ADR 0003)
src/svd/        `erebos svd`, the generator of Erebos source from SVD (ADR 0070 to 0072); no layer of the compiler
rt/             The `core` module in Erebos, built into every program (ADR 0020, 0052)
editors/vscode/ VS Code extension: syntax highlighting for `.ers` (a TextMate grammar); no layer of the compiler
tests/ui/       Snapshot tests per compiler stage
tests/e2e/      Programs run on QEMU, with expected output and exit code
tests/boards/   One board module per target (`mod board;` of the e2e and generated programs), with a C file where the board needs one
tests/layout/   Structs whose layout is checked against clang
tests/svd/      SVD files that `tests/svd.rs` generates, snapshots and type checks, and `chips/`: the ESP32-C3's, built into executables
tests/common/   Helpers shared by the tests: QEMU harness, program generator
tests/generated.rs Generated programs run against two oracles (ADR 0068)
tests/rejected.rs Programs with an injected error must be rejected (ADR 0069)
tests/architecture.rs Layer edges, wrap flags and panic counts (ADR 0063)
tests/stack.rs  The stack bound against the machine's calls and a measured stack (ADR 0123)
tests/variants.rs Proved loop variants run on a model of the loop, looking for one that fails (ADR 0155)
scripts/check.sh The quality gate as one command
```
