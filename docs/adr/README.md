# Architecture Decision Records

This directory records the decisions that shape Erebos: what was decided, why,
and what it costs. Chats and memory fade; these files do not.

## When to write an ADR

Write one when a decision:

- changes what the language means (syntax, semantics, types, ABI), or
- changes how the compiler is structured (layers, dependencies, backends), or
- would surprise a new contributor who only reads the code.

Do not write one for local implementation details that the code already explains.

## How

1. Copy [`0000-template.md`](0000-template.md) to `NNNN-short-kebab-title.md`
   using the next free number.
2. Start with `Status: Proposed`. Change to `Accepted` once decided.
3. ADRs are immutable once accepted; only their status line changes. To
   change a decision, write a new ADR that either:
   - **supersedes** the old one, which is marked `Superseded by NNNN`; or
   - **amends** part of it: the new ADR says `Amends: NNNN` under its
     status, naming what it changes, and the old one's status becomes
     `Accepted; amended by NNNN (what changed)`.
4. Add it to the index below in the same commit (`docs(adr): ...`).

## Index

| #    | Title                                                            | Status   |
|------|------------------------------------------------------------------|----------|
| 0001 | [Record architecture decisions](0001-record-architecture-decisions.md) | Accepted |
| 0002 | [Bare-metal-only scope](0002-bare-metal-only-scope.md)           | Accepted |
| 0003 | [Layered compiler pipeline](0003-layered-compiler-pipeline.md)   | Accepted, amended by 0028, 0033, 0063, 0123 |
| 0004 | [Hand-written lexer and parser](0004-hand-written-lexer-and-parser.md) | Accepted |
| 0005 | [LLVM backend via inkwell](0005-llvm-backend-via-inkwell.md)     | Accepted |
| 0006 | [C ABI as the only ABI](0006-c-abi-as-the-only-abi.md)           | Accepted |
| 0007 | [Wrapping integer arithmetic](0007-wrapping-integer-arithmetic.md) | Accepted, amended by 0032 |
| 0008 | [Explicit types, no inference](0008-explicit-types-no-inference.md) | Accepted, amended by 0024, 0031, 0105, 0108, 0114 |
| 0009 | [Defer borrow checking](0009-defer-borrow-checking.md)           | Accepted |
| 0010 | [First target: riscv32 on QEMU `virt`](0010-first-target-riscv32-qemu-virt.md) | Accepted, amended by 0073, 0077 |
| 0011 | [Development environment: native Windows with prebuilt LLVM 22](0011-development-environment.md) | Accepted |
| 0012 | [Provisional compiler-generated startup code](0012-provisional-compiler-generated-startup.md) | Superseded by 0083 |
| 0013 | [Provisional volatile pointers](0013-provisional-volatile-pointers.md) | Accepted, amended by 0058 |
| 0014 | [Panic handler](0014-panic-handler.md)                          | Accepted, amended by 0053, 0116, 0121 |
| 0015 | [Expression-oriented blocks and implicit unit return](0015-expression-oriented-blocks.md) | Accepted |
| 0016 | [Literals: integers and bytes; no chars, strings or floats](0016-literals-bytes-no-floats.md) | Accepted, amended by 0079 |
| 0017 | [Literal operands of `as` take the target type](0017-literal-cast-operands.md) | Accepted, amended by 0059 |
| 0018 | [Evaluation order](0018-evaluation-order.md)                   | Accepted, amended by 0031 |
| 0019 | [Conversions, pointer representation and pointer validity](0019-integer-pointer-conversions-and-operator-details.md) | Accepted, amended by 0031, 0059 |
| 0020 | [Runtime support functions written in Erebos](0020-runtime-support-functions-in-erebos.md) | Accepted, amended by 0052, 0076, 0119 |
| 0021 | [Structs and arrays](0021-structs-and-arrays.md)               | Accepted, amended by 0031, 0032, 0034, 0059, 0108 |
| 0022 | [Data layout and alignment control](0022-data-layout-and-alignment.md) | Accepted, amended by 0030, 0031, 0034, 0059, 0087 |
| 0023 | [Volatile access guarantees](0023-volatile-access-guarantees.md) | Accepted, amended by 0031, 0035, 0039, 0058, 0059, 0081, 0110 |
| 0024 | [Implicit conversion from `*mut T` to `*const T`](0024-mut-to-const-pointer-conversion.md) | Accepted |
| 0025 | [Aggregates across calls on riscv32](0025-aggregates-across-calls.md) | Accepted, amended by 0031, 0039, 0059 |
| 0026 | [External functions](0026-external-functions.md) | Accepted, amended by 0051, 0119, 0122 |
| 0027 | [Compile-time execution (comptime)](0027-compile-time-execution.md) | Accepted, amended by 0030, 0124 |
| 0028 | [On-demand type checking and evaluation](0028-on-demand-compilation.md) | Accepted, amended by 0033, 0123, 0126, 0141, 0143 |
| 0029 | [Constants and comptime expressions](0029-constants-and-comptime-syntax.md) | Accepted, amended by 0030, 0031, 0034, 0049, 0131 |
| 0030 | [Statics and startup initialization](0030-statics-and-startup-initialization.md) | Accepted, amended by 0034, 0051, 0057, 0074, 0083, 0085, 0086 |
| 0031 | [Byte strings and slices](0031-byte-strings-and-slices.md) | Accepted, amended by 0053, 0108, 0116 |
| 0032 | [Checks on values known at compile time](0032-checks-on-values-known-at-compile-time.md) | Accepted, amended by 0035, 0037, 0039, 0059, 0108, 0154 |
| 0033 | [The compiler pipeline with compile-time evaluation](0033-compiler-pipeline-with-evaluation.md) | Accepted, amended by 0063, 0094 |
| 0034 | [`!` is not a type of memory](0034-never-is-not-a-type-of-memory.md) | Accepted, amended by 0039, 0138 |
| 0035 | [Enums with explicit discriminants](0035-enums-with-explicit-discriminants.md) | Accepted, amended by 0038, 0039, 0044, 0049, 0059 |
| 0036 | [Enum values that are no variant](0036-enum-values-that-are-no-variant.md) | Accepted, amended by 0039, 0040, 0053, 0059, 0138 |
| 0037 | [`match` and patterns](0037-match-and-patterns.md) | Accepted, amended by 0038, 0040, 0041, 0044 |
| 0038 | [The enum values a `match` needs](0038-enum-values-a-match-needs.md) | Accepted, amended by 0040 |
| 0039 | [Enum variants with payloads](0039-enum-variants-with-payloads.md) | Accepted, amended by 0044, 0104, 0138 |
| 0040 | [Patterns in payloads](0040-patterns-in-payloads.md) | Accepted, amended by 0042, 0043, 0044, 0138 |
| 0041 | [Bindings in or-patterns](0041-bindings-in-or-patterns.md) | Accepted, amended by 0042 |
| 0042 | [`match` code tested arm by arm](0042-match-code-tested-arm-by-arm.md) | Accepted, amended by 0098, 0138 |
| 0043 | [At most four witnesses searched](0043-at-most-four-witnesses.md) | Accepted |
| 0044 | [Variants named by the expected type](0044-variants-named-by-the-expected-type.md) | Accepted, amended by 0140 |
| 0045 | [`Option(T)` and `Result(T, E)`](0045-option-and-result.md) | Accepted, amended by 0047, 0124, 0138, 0139, 0140 |
| 0046 | [The `?` operator](0046-the-question-mark-operator.md) | Accepted, amended by 0138 |
| 0047 | [Zero-sized payloads have an offset](0047-zero-sized-payloads-have-an-offset.md) | Accepted |
| 0048 | [Types with a failed length or alignment are erroneous](0048-types-with-a-failed-length-or-alignment-are-erroneous.md) | Accepted, amended by 0055, 0058, 0059, 0064, 0131 |
| 0049 | [Modules and paths](0049-modules-and-paths.md) | Accepted, amended by 0113, 0130, 0131, 0144, 0145, 0148 |
| 0050 | [Visibility](0050-visibility.md) | Accepted, amended by 0054, 0059, 0113 |
| 0051 | [Symbol names](0051-symbol-names.md) | Accepted, amended by 0113 |
| 0052 | [The `core` module](0052-the-core-module.md) | Accepted, amended by 0056, 0080, 0083, 0084, 0086, 0139 |
| 0053 | [Panic information](0053-panic-information.md) | Accepted, amended by 0059, 0085, 0116, 0154 |
| 0054 | [Only `_` covers an enum that is not reachable](0054-only-wildcards-cover-unreachable-enums.md) | Accepted |
| 0055 | [Repeat counts and dead arms under failed values](0055-repeat-counts-and-dead-arms-under-failed-values.md) | Accepted |
| 0056 | [`rt` is reserved in the root module](0056-rt-is-reserved-in-the-root-module.md) | Accepted |
| 0057 | [Memory maps](0057-memory-maps.md) | Accepted, amended by 0083, 0090, 0123 |
| 0058 | [Peripherals](0058-peripherals.md) | Accepted, amended by 0060, 0061, 0064, 0066, 0110, 0115 |
| 0059 | [Bit-field structs](0059-bit-field-structs.md) | Accepted, amended by 0062, 0065 |
| 0060 | [Register fields](0060-register-fields.md) | Accepted, amended by 0064, 0065 |
| 0061 | [Alternate registers](0061-alternate-registers.md) | Accepted, amended by 0064 |
| 0062 | [Bit-field defaults are no part of the bit layout](0062-bit-field-defaults-are-no-part-of-the-bit-layout.md) | Accepted |
| 0063 | [Architecture rules checked by tests](0063-architecture-rules-checked-by-tests.md) | Accepted, amended by 0070, 0082, 0093, 0099 |
| 0064 | [Register arrays and clusters](0064-register-arrays-and-clusters.md) | Accepted |
| 0065 | [Field access modes](0065-field-access-modes.md) | Accepted |
| 0066 | [Peripherals over others](0066-peripherals-over-others.md) | Accepted |
| 0067 | [Peripherals checked against SVD](0067-peripherals-checked-against-svd.md) | Accepted |
| 0068 | [Generated programs checked against independent oracles](0068-generated-programs-checked-against-oracles.md) | Accepted |
| 0069 | [Programs with an injected error are rejected](0069-programs-with-an-injected-error-are-rejected.md) | Accepted |
| 0070 | [Peripherals generated from SVD](0070-peripherals-generated-from-svd.md) | Accepted, corrected 2026-11-02, amended by 0092 |
| 0071 | [Names generated from SVD](0071-names-generated-from-svd.md) | Accepted, amended by 0092 |
| 0072 | [SVD constructs, and what has no declaration](0072-svd-constructs-and-what-has-no-declaration.md) | Accepted, amended 2026-11-02, amended by 0092 |
| 0073 | [Targets](0073-targets.md) | Accepted, corrected 2026-11-03 |
| 0074 | [The ARMv7-M target](0074-armv7m-target.md) | Accepted, amended by 0080, 0083, 0085, 0090 |
| 0075 | [Aggregates across calls on ARMv7-M](0075-aggregates-across-calls-on-armv7m.md) | Accepted |
| 0076 | [64-bit division calls `core` where LLVM's call cannot be written](0076-64-bit-division-calls-core.md) | Accepted, amended by 0080 |
| 0077 | [Programs tested on every target](0077-programs-tested-on-every-target.md) | Accepted, amended by 0079, 0088, 0117 |
| 0078 | [Concurrency with interrupt handlers](0078-concurrency-with-interrupt-handlers.md) | Accepted, amended by 0093, 0115 |
| 0079 | [Inline assembly](0079-inline-assembly.md) | Accepted, amended by 0083, 0084, 0119, 0122 |
| 0080 | [`core::arch`, one file per target](0080-core-arch-per-target.md) | Accepted, corrected 2026-11-04 |
| 0081 | [Fences](0081-fences.md) | Accepted |
| 0082 | [The LLVM diagnostic handler reaches `llvm_sys`, in one file](0082-llvm-diagnostic-handler-reaches-llvm-sys.md) | Accepted, amended by 0123 |
| 0083 | [Startup code in `core::arch`](0083-startup-code-in-core-arch.md) | Accepted, amended by 0085, 0086, 0090 |
| 0084 | [Interrupt handlers](0084-interrupt-handlers.md) | Accepted, amended by 0089 |
| 0085 | [Vector tables, the trap entry and default handlers](0085-vector-tables-and-the-trap-entry.md) | Accepted, amended by 0090, 0121 |
| 0086 | [Masking and waiting for interrupts](0086-masking-and-waiting-for-interrupts.md) | Accepted, amended by 0119 |
| 0087 | [`#[align(N)]` on functions](0087-align-on-functions.md) | Accepted |
| 0088 | [Programs that take exceptions on purpose](0088-programs-that-take-exceptions.md) | Accepted |
| 0089 | [The chip's interrupts](0089-the-chips-interrupts.md) | Accepted |
| 0090 | [The thumbv7m table with the chip's interrupts](0090-the-thumbv7m-table-with-the-chips-interrupts.md) | Accepted |
| 0091 | [Enabling and dispatching external interrupts](0091-enabling-and-dispatching-external-interrupts.md) | Accepted |
| 0092 | [Interrupts generated from SVD](0092-interrupts-generated-from-svd.md) | Accepted |
| 0093 | [Shared statics checked](0093-shared-statics-checked.md) | Accepted, amended by 0110, 0112, 0115, 0123, 0155 |
| 0094 | [Ownership: copies, moves and references](0094-ownership-moves-and-references.md) | Accepted, amended by 0110, 0115, 0118 |
| 0095 | [MIR validation](0095-mir-validation.md) | Accepted, amended by 0098, 0103, 0104, 0107, 0109, 0112, 0116, 0118, 0125, 0155 |
| 0096 | [Copy types and `#[copy]`](0096-copy-types.md) | Accepted, amended by 0124, 0125, 0131, 0139 |
| 0097 | [Moves](0097-moves.md) | Accepted, amended by 0100, 0103, 0105 |
| 0098 | [Moves in MIR](0098-moves-in-mir.md) | Accepted, amended by 0103, 0107 |
| 0099 | [The analyses of one body](0099-analyses-of-one-body.md) | Accepted, amended by 0100, 0103, 0107 |
| 0100 | [Moves as built in M5.2](0100-moves-as-built.md) | Accepted |
| 0101 | [Linear types and `#[linear]`](0101-linear-types.md) | Accepted, amended by 0105, 0151 |
| 0102 | [Consuming linear values, and `end`](0102-consuming-linear-values.md) | Accepted, amended by 0113 |
| 0103 | [Linear values in MIR, and their analysis](0103-linear-values-in-mir.md) | Accepted |
| 0104 | [Variant values in MIR](0104-variant-values-in-mir.md) | Accepted |
| 0105 | [References](0105-references.md) | Accepted, amended by 0108, 0110, 0114, 0116, 0118, 0119, 0132, 0151 |
| 0106 | [The borrow check](0106-the-borrow-check.md) | Accepted, amended 2026-11-11, amended by 0108, 0111, 0118 |
| 0107 | [References in MIR, and the borrow analysis](0107-references-in-mir-and-the-borrow-analysis.md) | Accepted, amended 2026-11-11, amended by 0109, 0112, 0118 |
| 0108 | [Slices behind references](0108-slices-behind-references.md) | Accepted, amended by 0110, 0116, 0118, 0152 |
| 0109 | [Slices behind references in MIR](0109-slices-behind-references-in-mir.md) | Accepted, amended 2026-11-12, amended by 0112 |
| 0110 | [References to statics, peripherals and volatile places](0110-references-to-statics-peripherals-and-volatile-places.md) | Accepted, amended by 0115, 0118 |
| 0111 | [Borrows of statics and peripherals, across calls](0111-borrows-of-statics-and-peripherals-across-calls.md) | Accepted, amended by 0116 |
| 0112 | [Borrows of statics, peripherals and volatile places in MIR](0112-borrows-of-statics-in-mir-and-the-analyses.md) | Accepted |
| 0113 | [Functions of a type](0113-functions-of-a-type.md) | Accepted, amended by 0118, 0130 |
| 0114 | [Method calls, and places through a reference](0114-method-calls-and-places-through-references.md) | Accepted |
| 0115 | [Peripherals owned by contexts](0115-peripherals-owned-by-contexts.md) | Accepted |
| 0116 | [References in `assert` and the panic function](0116-references-in-assert-and-the-panic-function.md) | Accepted |
| 0117 | [What stays a raw pointer](0117-what-stays-a-raw-pointer.md) | Accepted, amended by 0118 |
| 0118 | [Returning references](0118-returning-references.md) | Accepted, amended by 0119 |
| 0119 | [`unsafe`](0119-unsafe.md) | Accepted, amended by 0127 |
| 0120 | [No recursion in code that runs on the target](0120-no-recursion.md) | Accepted, amended by 0126, 0147, 0149 |
| 0121 | [A second panic stops](0121-a-second-panic-stops.md) | Accepted |
| 0122 | [`#[stack(N)]`: stack the compiler cannot measure](0122-stack-attribute.md) | Accepted |
| 0123 | [The stack bound](0123-the-stack-bound.md) | Accepted, amended by 0150 |
| 0124 | [Generics in the Zig model: the plan for M6](0124-generics-in-the-zig-model.md) | Accepted |
| 0125 | [Types as values](0125-types-as-values.md) | Accepted, amended by 0128, 0139, 0140 |
| 0126 | [`comptime` parameters and instances](0126-comptime-parameters-and-instances.md) | Accepted, amended by 0129, 0130, 0136, 0139, 0141, 0142, 0143, 0146, 0147, 0149 |
| 0127 | [`unsafe` in generic bodies](0127-unsafe-in-generic-bodies.md) | Accepted, amended by 0143 |
| 0128 | [Depth of the types built at compile time](0128-depth-of-the-types-built-at-compile-time.md) | Accepted, amended by 0129, 0133 |
| 0129 | [Types made by functions](0129-types-made-by-functions.md) | Accepted, amended by 0139, 0141, 0142 |
| 0130 | [Functions of a made type, and paths through type values](0130-functions-of-a-made-type-and-paths-through-type-values.md) | Accepted, amended by 0137, 0140 |
| 0131 | [Copy computed at compile time: `#[copy(cond)]` and `is_copy`](0131-copy-computed-at-compile-time.md) | Accepted, amended by 0138 |
| 0132 | [References as type arguments](0132-references-as-type-arguments.md) | Accepted, amended by 0136, 0151 |
| 0133 | [Size of the types built at compile time](0133-size-of-the-types-built-at-compile-time.md) | Accepted |
| 0134 | [Pointers to types that reach a failed value stay erroneous](0134-pointers-to-failed-types-stay-erroneous.md) | Accepted |
| 0135 | [`comptime` expressions in run-time bodies exempt nothing from ADR 0120](0135-comptime-expressions-exempt-nothing-from-recursion.md) | Accepted |
| 0136 | [Types of the parameters of a generic function](0136-types-of-the-parameters-of-a-generic-function.md) | Accepted, amended by 0141, 0146, 0149 |
| 0137 | [Paths through type values need `type` written](0137-paths-through-type-values-need-type-written.md) | Accepted |
| 0138 | [`!` as a payload type: variants without a value](0138-never-as-a-payload-type.md) | Accepted |
| 0139 | [`Option` and `Result` defined in `core`](0139-option-and-result-in-core.md) | Accepted |
| 0140 | [Paths through a call that gives a type](0140-paths-through-a-call-that-gives-a-type.md) | Accepted |
| 0141 | [Nesting of compile-time evaluations](0141-nesting-of-compile-time-evaluations.md) | Accepted |
| 0142 | [Instances past the depth, and the members of their types](0142-instances-past-the-depth.md) | Accepted, amended by 0151 |
| 0143 | [Branches at compile time: `if comptime`](0143-branches-at-compile-time.md) | Accepted |
| 0144 | [`compile_error`](0144-compile-error.md) | Accepted |
| 0145 | [Queries on types](0145-queries-on-types.md) | Accepted |
| 0146 | [Number of signatures](0146-number-of-signatures.md) | Accepted |
| 0147 | [Compile-time functions: `comptime fn`](0147-compile-time-functions.md) | Accepted |
| 0148 | [Queries on the fields and functions of a type](0148-queries-on-fields-and-functions.md) | Accepted |
| 0149 | [Requirements on the arguments of a generic function: `where`](0149-requirements.md) | Accepted |
| 0150 | [The stack bound and recursion that only compile time runs](0150-compile-time-recursion-and-the-stack-bound.md) | Accepted |
| 0151 | [One report past a signature, and type values that hold a reference](0151-one-report-past-a-signature-and-type-values.md) | Accepted |
| 0152 | [`for` over integer ranges](0152-for-over-integer-ranges.md) | Accepted |
| 0153 | [Loop labels](0153-loop-labels.md) | Accepted |
| 0154 | [Loop variants: `decreases`](0154-loop-variants.md) | Accepted |
| 0155 | [Loop variants proved](0155-loop-variants-proved.md) | Accepted |
| 0156 | [The report of loop variants: `--emit=variants`](0156-report-of-loop-variants.md) | Accepted |
