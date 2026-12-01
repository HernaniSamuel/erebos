# Open findings

Minor findings the reviews left open, worked off between steps. The
`Left open` sections of the plans in `.claude/plans/` keep when and why
each was found; this file lists what is still open, each entry ending
with the step that found it. Remove an entry when it is fixed.

The findings M2 left open were worked off on 2026-10-21, and those of
M3.1 to M3.3 on 2026-10-28; these remain.

## Code

- Values computed at compile time are numbered after `core`'s bodies, so
  their `FnId` in a `hir` dump moves whenever `core` gains a body; eight
  `hir` snapshots show them since M6.3 step 4, which shifted them by 2.
  `core`'s ids must be known before the program is lowered, and the number
  of values only after, so keeping them stable means renumbering after
  lowering; left until the shifts hurt. (M2.6, M6.3)
- The `ty::step-too-small` label in `src/query/hardware.rs` reads "each
  element of `u8` takes 1 bytes"; the plural is wrong for 1. (M3.4a)
- The overlap check of ADR 0064 costs about the shorter length per pair of
  entries, so a user-written `[T; 0x7FFF_FFFF]` stalls the compiler for
  minutes; the ADR accepts it, but `docs/reference.md` does not say so.
  (M3.4a)
- `src/query/check.rs` (`check_instance`), `src/ty/generic.rs`
  (`comptime_argument`) and `src/ty/pattern.rs` (lines 65-67 and 325) use
  `diags.len()` before and after a call to decide `ok`, to decide whether
  the check of an argument failed, and to count diagnostics reported
  elsewhere. `len` counts warnings too, so the first warning a compiler
  layer emits would mark a function or an argument as failed; count errors
  only when adding it. (M3.4b)
- The SVD reader looks siblings up linearly (`lookup` builds a vector of
  every peripheral id for each `derivedFrom`), so many derived peripherals
  cost quadratic time (20 000 take 11 s in a debug build); a map from name
  to id per parent would fix it. The generator is quadratic in the number
  of peripherals too (each is compared with every earlier one): 65 536
  stacked peripherals in a 300-byte file take minutes, with bounded output
  and memory; a cap on peripheral lists would bound the time. (M3.4b)
- ADR 0071 makes the generator's output quadratic in the number of equal
  names ("`_` as many times as it takes"); there is no cap. (M3.4b)
- `src/svd/names.rs`, `suffix`: the `is_reserved` branch cannot fire and
  `Converted.changed` is never read; `src/svd/fields.rs` (around line 643)
  falls back to an integer or `bool` without a word if a planned enum is
  missing (only input that already gives `svd::invalid-name` reaches it).
  (M3.4b)
- `erebos svd tests/svd/chips/esp32c3.svd` prints about 83 KB of warnings:
  the `svd::renamed` warning of `RTC_CNTL` has labels 1 600 lines apart and
  miette draws every line between them. Options: leave it, put the other
  item's position in the message, or print far-apart labels as separate
  snippets in `render`. (M3.4b)
- The `svd::renamed` and `svd::invalid-name` warnings for an alternate
  group, and `svd::not-declared` and `svd::overlap`, label the whole
  element, since the model has no span for `alternateGroup`. (M3.4b)
- `src/link.rs` (line 16): the comment of `UNLOADED` cites
  `attributes_section`, which does not exist (the match is inside
  `unloaded(arch)`); `src/codegen/mod.rs` (`lower`, line 109) has
  redundant parentheses in `(mir.bodies()).map(...)`. (M3.5)
- `div64_false_links_with_core` (`src/codegen/mod.rs`) checks only that the
  build and link succeed, not the values, and writes to a fixed directory
  (`erebos-codegen-div64`) that two concurrent test processes would share.
  (M3.5)
- `src/syntax/parser.rs` (`report_unexpected`, `report_unexpected_help`): a
  string literal met inside an `asm` where the operand takes none
  (`in(reg) "str"`, `sym "x"`) is `parser::string-outside-asm` ("string
  literals exist only inside `asm`"), which misleads there; the step 1
  Decisions say `asm` uses its own `asm_expected`, true only for its direct
  arguments. Also the lexer's "unterminated string literal" message and its
  `asm` help are pinned by no snapshot (a unit test checks the code only);
  `quoted` picks the help with `open.starts_with('b')`. (M4.1)
- `src/mir/mod.rs` (`Body::for_each_asm`): clones and `Box::leak`s the
  `InlineAsm` of every `noreturn` terminator on each call, and `leave_out`
  and the callers of `for_each_operand` call it more than once per body; it
  could leak only when `f` changes something. `Terminator::InlineAsm`
  holds a leaked `&'static`, a per-compile leak in long test processes. (M4.1)
- `const` operands reuse `comptime` evaluation, so an evaluation error
  inside one says "this `comptime` expression" (one origin text in
  `query`); `in("")` prints "`` is no register". `ty::asm-register` and
  `eval` could carry their own wording. (M4.1)
- `src/codegen/asm.rs`: a `sym` naming a function that is also a register
  name (`x10`) is pasted into the template unquoted. (M4.1)
- `rt/builtins.ers` (the header of the 64-bit division section): "A zero
  divisor never reaches them, since division checks happen before the call
  (ADR 0007)" is true only for Erebos code now that C code reaches
  `__erebos_udivmoddi4` through `__aeabi_*`; add "from Erebos code".
  `__divdi3` and `__moddi3` now repeat the sign logic of
  `__erebos_divmoddi4`. (M4.1)
- A template that makes LLVM call `report_fatal_error` still ends the
  compiler: the diagnostic handler of ADR 0082 does not see it, and a
  process-wide fatal error handler would need an ADR. (M4.1)
- `check_start` (`src/hir/lower.rs`, around line 1033) asks whether an
  item is in the program with `module.0 < core_root.0`, and
  `check_symbols` asks the same through its `in_core` helper (`>=`); one
  helper would say it once. (M4.2)
- `ast::SymTarget::Entry(Span)` keeps a span that nothing reads: it is
  there for symmetry with `Path`, and a lint on it would mean dropping
  the span. (M4.2)
- `extern interrupt fn external() at Vector::SysTick;` gives a second,
  misleading parser error ("expected `{`, found `;`") after the right one
  ("expected `fn`, found `interrupt`"): `recover_to_item` stops at
  `interrupt fn` and the rest is parsed as a handler with a body. One
  error would be enough; `extern entry fn` recovers cleanly. (M4.3)
- The doc comment of `Hir::dump` in `src/hir/mod.rs` runs past 100 columns
  after `chip_interrupts` was added to its list; `rustfmt` does not reflow
  comments. (M4.4)
- `Interrupt::span` in `src/svd/mod.rs` is filled in by the parser and read
  by nothing (`name_span` is used everywhere); clippy does not warn since
  the field is `pub`. (M4.4)
- `interrupt_block` in `src/svd/interrupts.rs` builds the left-out lines with
  `flat_map(|text| comment(0, "// svd: ", text))`; `svd_lines(0, &left_out)`
  in `src/svd/write.rs` does the same. (M4.4)
- The `svd::renamed` warning for `Interrupt_` labels the first interrupt's
  `name` (the enum has no SVD element of its own), so it reads as if that
  interrupt were renamed; a label text saying "the enum, written at the end"
  would help. (M4.4)
- `chip_table_words` in `src/query/hardware.rs` ends in a `max()?` for a list
  with no variant, which cannot occur (`enum I: u32 {}` is
  `resolve::empty-enum`); `docs/reference.md` ("The table with the chip's
  interrupts") says such a list leaves the table at 16 words. Drop the
  sentence, or say that an empty enum is rejected first. (M4.4)
- `--emit=hir` prints `FnKind::Interrupt(HandlerVector { enum_id, variant,
  span })` through `Debug`, so the new `enum_id` shows in the HIR dump of any
  handler. No snapshot has one today; the day one does, it churns with the
  ids of enums. (M4.4)
- In `unprotected` in `src/analysis/shared_statics.rs`, the parameter
  `handlers` (the maskable roots, used only for `is_empty`) sits next to
  `handler: &Context`; a name like `maskable_roots` would not be confused
  with it. (M4.5)
- In `src/mir/validate.rs`, `volatile_after` has a `_ => from.volatile` arm
  (as `Builder::is_volatile` does), so a new projection that crosses a
  pointer compiles without setting volatility, while the module header says
  the `PlaceElem` matches have no `_` arm. Reword the header or name the
  projections. (M5.1)
- In `src/mir/validate.rs`, `binary` has two arms with the same result
  (`Unit | Never | Array | Slice | Struct` and `Enum | Peripheral`); they
  could be one. (M5.1)
- `Builder::cast` in `src/mir/build.rs` builds a `SliceAddress` plus a
  `Cast` for `*mut [u8]` to `*const u8`, which `fits` would accept without
  the `Cast` (ADR 0024); using `fits` there keeps the earlier MIR for that
  case. Harmless as it is. (M5.1)
- `report` in `src/mir/validate.rs` formats with a string holding a raw
  newline and two spaces instead of `format!("\n  {violation}")`; the
  output is the same, but the form is harder to read and no `Decisions`
  entry records it. (M5.1)
- The `Display` arm of `Location::Program` in `src/mir/validate.rs` is never
  reached, since `Violation::fmt` returns early for it; drop its text or say
  that it is a placeholder. (M5.1)
- `src/mir/build/asm.rs` and `src/mir/build/bit_struct.rs` still test
  `matches!(.., Operand::Copy(_))`; they only see integers and pointers, so it
  is harmless, but the plan says to use `Operand::place()`. (M5.2)
- `diagnostic` in `src/analysis/moves.rs` names the first site by span when a
  fault is reached by sites of different depth (`a.f.g` and `a` moved, `a.f`
  used), which may not be the place that holds the use; `describe` can name a
  place `m.One.0`, which no source can write. (M5.2)
- A type error in a file without `entry` and `panic fn` shows
  `resolve::missing-entry` and `resolve::missing-panic` instead of the type
  error; nobody looked into why. (M5.2)
- The enum arm of `lacks_layout` in `src/query/layouts.rs` clones the payload
  `Vec` only to call `copy_declaration_fails`, which could take a slice.
  (M5.2)

- A value of one origin with several linear paths (`let p: Pair = pair();
  let mut x = p.a; x = p.b;`) written over by another of its paths is
  `analysis::linear-not-consumed`, not `linear-overwritten`: ADR 0103 takes
  "same origin" as "came round a loop". Precise origins per linear part need
  an ADR amending 0103; pinned by `same_origin` in
  `tests/ui/linear_not_consumed.ers`. (M5.3)
- `is_linear` in `src/ty/linear.rs` keeps no memo of finished types, so a
  non-linear acyclic nest (A holds two B, B two C, ...) is walked 2^depth
  times. (M5.3)
- `report_made_arrays` in `src/ty/linear.rs` walks the whole type of every
  expression of a program with a `#[linear]` struct; quadratic in the worst
  case. (M5.3)
- The L1 violation for a bad projection in `linear_place`
  (`src/mir/validate.rs`) prints the `Debug` form of `PlaceElem`, where other
  violations print the MIR dump form. (M5.3)
- `hop_labels` in `src/analysis/linear.rs` compares the description with
  `THIS` to tell "moved here" from "moved into `x` here"; the local's
  `name.is_none()` would not depend on `describe`. `type Key` there repeats
  what `bits::key` returns; export the alias from `bits.rs`. (M5.3)
- `is_reserved` in `src/svd/names.rs` renames no built-in function name
  (`assert`, `len`, `slice`, `end`), so an SVD item named `end` would give
  `resolve::reserved-name` in the generated program; not confirmed with an
  SVD. (M5.3)
- `src/analysis/borrows.rs`, `later_use`: `reach_from` marks every block
  reachable from the fault's successors and does not tell a forward edge from
  a back edge, so a later use in a forward block whose span starts before the
  access is labelled "in the next iteration of the loop" in a body with no
  loop (the bounds check of an index splits `(*r).buf[(*r).head]` into two
  blocks). ADR 0106 and 0107, as amended on 2026-11-11, say only a read
  reached through a back edge gets that mark; the fix is to use the wording
  only when the fault's block is reachable from the use's block. The label is
  the only thing wrong, not what is accepted. (M5.4a, step 4 and the fix to
  `pointer_place`)
- `src/analysis/moves.rs`, `diagnostic` (around line 387): a move whose span
  starts after the start of the use is called "in an earlier iteration of the
  loop" whether or not the body has a loop, so
  `(*r).buf[{ let q: &mut Ring = r; (*q).head }]` says so. The rule is
  textual and dates from the analysis of moves (ADR 0097, 0099). (M5.4a)
- References have no debug type (`&T` named in the pointer type): there is no
  debug-info emission in `src/codegen/` to attach it to. (M5.4a)
- `src/ty.rs` (around lines 959-966): the help "a `&` reference never becomes
  `&mut`..." is also given when the referents differ (`&i32` where `&mut u32`
  is expected), where it misleads; add `want.referent == have.referent` to the
  condition. (M5.4a)
- `src/mir/build.rs`: `argument` falls back to `self.expr` when
  `self.current` is `None`, a path that cannot happen and that no Decision
  records; `is_mut_variable` takes `&mut self` only because `ty_of` does.
  The `Const` guard of step 2 (a use of a constant of reference type has type
  `{error}`) is redundant with the return check; it is kept because
  `read_constant` fails without it. (M5.4a)
- The generated programs of ADR 0068 have only scalar types, so no generated
  program holds a reference. (M5.4a)
- `touch(&mut (*s)[0], &(*s)[1])` on a slice gives two errors (the index check
  reads `s` through `len(s)`, then the elements overlap), one on an array; it
  follows ADR 0108 and is only noisy. In `two(&mut (*s)[..4], &mut (*s)[4..])`
  the message is "cannot use `s`", where "cannot borrow `(*s)[_.._]`" would
  match the other cases. (M5.4b)
- `src/layout.rs`: `layout::of` works on `hir::Ty`, whose `slice_elem` and
  `is_aggregate` stay raw-only, so a HIR `&[T]` would get a thin pointer's
  layout; no input reaches it today, a latent trap if references become
  layout operands. (M5.4b)
- `len(&buf)` leaves a dead `_7 = &_1` in MIR, so `len(&mut buf)` takes a
  `&mut` borrow that can conflict with a live one. `name()` writes
  `ConstSubslice(0, N)` of an `N`-element array as the array, so `&buf[0..N]`
  reads "`buf` is borrowed here" like the converted `&buf`; `&raw const
  (*v)[n..]` through a volatile pointer has a non-volatile type, as `&raw
  const (*v)[n]` does. (M5.4b)
- `src/mir/build.rs`: `slice_index` and `reference_slice_index` evaluate the
  index before reading `len(s)`, where ADR 0109 writes `len(s)` first
  (ranges do it as the ADR says); observable only through a raw-slice
  variable reassigned inside the index. (M5.4b)
- `src/ty/reference.rs`: ADR 0110 asks for a label "the value of a `break`
  out of a `critical` block"; the code puts that wording in the message, as
  the other `ty::reference-position` cases do, and keeps the tail case's
  label. (M5.4c, step 1)
- `src/analysis/borrows.rs`: `Flow::name` indexes `registers[*index]`
  directly where the neighbouring `Struct` arm uses `.get()`, so a hand-built
  test with a wrong index would panic; the doc comment of `later_use` does not
  mention `Point::whole_call`. `src/mir/validate.rs`, `address_temporaries`:
  `addressed.contains` and the filter over `written` are quadratic in a
  body's static references times its writes, harmless at current sizes. The
  `bytes` of a peripheral saturates on overflow, and a `sym` access carries
  `reads: None`; step 2's Decisions do not list these two. (M5.4c, steps 2 and 3)
- `src/analysis/call_graph.rs`: `Reach::search` and `path` take `C:
  AsRef<[Call]>` so that `Scan` and a plain `Vec<Vec<Call>>` both serve;
  CONTRIBUTING prefers plain data before generics. (M5.4c, step 3)
- `src/ty/method.rs`, `method_call` (about lines 83 to 98): with `fn g(s: &&S)
  -> u32 { s.f() }` the compiler reports `ty::reference-position` and then
  `ty::unknown-method` ("`&S` has no method `f`"), a cascade of the first
  error. A `Ty::Ref` referent could be taken as `Ty::Error` there; `s.n` on
  such a base may do the same and was not checked. (M5.5)
- `src/ty/place.rs`, the doc comment of `dereferenced` (around line 641) says
  the base "is read as the operand of `*` is", but the function reads
  nothing: it records the base in `Tables::derefed` and builds the place.
  (M5.5, step 2)
- `src/hir/lower/resolve.rs`, `no_function`: the help "its functions are ..."
  also lists reserved or already-reported names, such as `__bad` in
  `Q::missing()`. `use self;` in a module gives `resolve::use-cycle`
  ("brings in `m::self` through itself") and `use self::a;` gives
  `resolve::unknown-path`; the plan says such a path "is judged when
  resolved", so both follow it, but the first message is confusing.
  (M5.5, step 1)
- `src/analysis/shared_statics.rs`: `unprotected_peripherals` and
  `unmaskable_peripherals` repeat the lines that compute `itself`, `reaches`
  and the wording of the title; a helper would remove the copy. `Named::key`
  converts the index with `index as u64`, where `u64::try_from` would say it
  is checked. (M5.6, step 3)
- `src/driver.rs`, the comment before `Found`: an edit left a short wrapped
  line ("... and no peripheral (ADR 0115)" / "and have no check. The walk");
  reflow the paragraph. (M5.6, final review)
- `src/ty.rs`, the `assert` message help (`value_tails`): `loop { break p; }`
  and `comptime { <raw slice> }` as a message get `ty::mismatched-types`
  without the `&*msg` help, because the mismatch is on the `break` value or
  the `comptime` operand; the reference's "a block, an `if` or a `match`" is
  accurate, and step 1's decision does not name the two. `rt/arch/armv7m.ers`
  (around line 291): the comment line added for the `__aeabi_` divisions is 91
  characters where the paragraph wraps near 78. (M5.7, final review)
- `src/analysis/borrows.rs`, `Flow::refusal`: `&CONST` returned from a
  function is told as "a constant, which has no address of its own", with the
  help to declare a `static`, only when the constant is an aggregate (MIR
  building copies its data into a temporary with `LocalDecl::constant` set);
  for a scalar constant (`const LIMIT: u32 = 8; fn f() -> &u32 { &LIMIT }`) the
  error is "a temporary value of this function" with the local's help. Both
  are `analysis::returned-borrow`, so the program is rejected either way; ADR
  0118 asks for the constant's help in both. (M5.8, step 11)
- `src/analysis/borrows.rs`: an `analysis::borrow-conflict` whose sites are
  held through two calls and read by one use (`let b: &u8 = if c { first(&buf)
  } else { other(&buf) }; buf[0] = 1; *b`) repeats the label "the borrow is
  used later here" once per site, at the same `*b`; the older snapshots with
  several sites do the same, so it was left. (M5.8, step 6)
- `src/mir/validate.rs`, R5: the message for two or more reference parameters
  reads "returns the shared reference `T`, but has 2 reference parameters,
  `_1` (...), `_2` (...), not at most one"; "has 2 reference parameters (...),
  but at most one is allowed" reads better. The tests match substrings only.
  (M5.8, step 1)
- `src/analysis/borrows.rs`, `call_def_of`: it takes `args.first()` and drops
  any other reference argument without saying so. It is sound only because R5
  and P3 leave at most one for a callee that returns a reference; a
  `debug_assert!` or a pointer to R5 at the call site would say it. (M5.8,
  step 2)
- `src/analysis/borrows.rs`, `returned_borrows`: the `seen` deduplication
  cannot fire for one site reaching one `Return` by two paths, because the
  held state at a block start is already merged. It matters only for two
  `Return` blocks with the same borrow span and the same "returned here" span,
  and it is redundant for the borrow's span, which is already in the labels.
  (M5.8, step 2)
- `src/ty/unsafety.rs` (around lines 95-103): `Operation::label` repeats the
  verb table of `Access::gerund` for `ExternStatic`; one small helper on
  `Access` would remove it. (M5.9)
- `tests/snapshots/ui__ui@naked_unsafe_block.ers.snap`, case
  `block_after_the_asm`: the `unsafe` block is labelled "not allowed here",
  while the other two cases say "an `unsafe` block, not needed on a naked
  function"; consistent with step 3's decision, so a note. (M5.9)
- The two boards hold the same `print_u32` and `print_u64`, copied by hand;
  nothing keeps the copies equal. (M5.10, step 1)
- `src/diag.rs`: the unit test of `note` writes its source with a literal
  line break where the neighbouring tests use `"fn main() {}\n"`. The working
  copy of `src/analysis/mod.rs` and of two `tests/ui/recursion_*.ers` files
  has CRLF line endings; Git normalizes them on commit
  (`.gitattributes`), so only the editor is at fault. (M5.10, step 3)
- The doc comment of `Mir::inserted` (`src/mir/mod.rs`) says "on thumbv7m the
  `__aeabi_` functions"; the `__aeabi_mem*` functions exist on both targets and
  only `__aeabi_uldivmod` and `__aeabi_ldivmod` are thumbv7m's. (M5.11, step 3)
- `codegen::diagnostics::handle` turns every warning's description into a
  `String` before it asks whether it is a frame warning; testing `contains` on
  the borrowed text first would keep the conversion for errors only. (M5.11,
  step 5)
- `analysis::bound`: `parts()` returns `None` through `depths.of(..).value?`,
  and `bound` then returns no total and no diagnostic. It cannot happen today
  (`Depths` and `Reach` follow the same edges from the same roots), but if they
  ever diverge a build would be accepted with no bound; a diagnostic or an
  `expect` (which raises `PANICS`) would close it. (M5.11, step 6)
- `Report::render` reads `frames`, `depths`, `reached`, `calls` and `inserted`
  with `get(at).copied().unwrap_or(0)`, so a slice of the wrong length would
  print frame 0 instead of failing; `bound` indexes the same slices.
  (M5.11, step 7)
- A deep type written in the source overflows the compiler's stack instead of
  being a diagnostic (ADR 0128 bounds only the types built at compile time).
  Reproducers, files of repeated text built with `erebos build f.ers
  --emit=llvm-ir`, the debug build (the release build reaches about four times
  as far): `static X: *const ... u8 = 0 as *const ... u8;` with 300
  `*const` (type grammar); `const T: type = *const ... u8;` with 70 (expression
  grammar), a `*const (*const (...))` with 37 and `Option(Option(...))` with 50.
  Cause: `expr_bp` frames of about 20 KB in the debug build and the recursion of
  `ty` and `block`; a guard with a nesting counter in the parser (a `parser::`
  code) and smaller frames are a later ADR. The numbers were measured on the
  16 MB of stack the binary had then; the compiler runs on 256 MB since M6.4a
  (ADR 0141), which moves the points and was not measured again, and nothing
  else changes. A chain of evaluations (ADR 0141's limit of 256) that each hold
  an expression of more than about 30 levels is covered by neither limit.
  (M6.1, M6.4a)
- Nested expressions that are not types overflow the stack too: 60 nested
  parentheses, `const X: u32 = ((((1))))`, in the debug build (300 in the
  release build). Blocks, calls and array literals were not measured and are
  expected to behave alike. Same cause and same later ADR as the finding above.
  (M6.1)
- A chain of structs, each holding the previous one, used by value at run time
  (a parameter and a `let` of the last, passed on to a call) overflows the
  stack while MIR is built: `Queries::mir_struct` and `mir_ty` recurse from a
  struct to the one it holds, at between 320 and 325 structs in the debug
  build on the 16 MB of stack of the time (measured with a generated chain; the
  release build was not measured, and the 256 MB of M6.4a moves the point
  without removing it; not measured again), at `--emit=mir` and after it. Found by reading, not reached
  yet: the walks of `mir::Ty` (`is_linear_in`, `linear_parts_in`) and of the
  evaluator (`contains_slice`, `slice_at`) recurse across structs too; code
  generation does not (an aggregate is bytes there). The layout, the walks of
  ADR 0048 and the derivation of linear no longer do: a chain of 4000 structs
  is accepted where only its size is asked. (M6.1; narrowed in M6.2, step 4)
- A type function that calls itself by recursion with an ever deeper type,
  `fn W(comptime T: type, n: u32) -> type { if n == 0 { T } else { W(*const T,
  n - 1) } }`, meets both limits, `ty::type-depth` (ADR 0128) and
  `ty::instantiation-depth` (ADR 0126), at 64; which is reported, first or at
  all, is not decided and not tested. (M6.1)
- A maker that nothing evaluates is reported under `--emit=mir` for the values
  its type holds, against ADR 0129 ("a maker that nothing evaluates makes no
  type", so it reports nothing of its members). `fn Unseen() -> type { enum:
  usize { A = 1 / 0 } }` with an `entry` and a `panic fn` that never call it
  is accepted by `--emit=typeck` and reports `ty::division-by-zero` under
  `--emit=mir`; the same for a `#[align(1 / 0)]` on a non-generic maker's
  struct. A generic maker is silent. Cause: `--emit=mir` builds the body of
  every value that is not generic, and the variant values of a made enum and
  the argument of a made struct's `#[align(N)]` are bodies of the maker like a
  length's (`check_all` skips them for the `comptime` loop through
  `made_values`, but the MIR build does not). Seen since step 9 for variant
  values; the arguments of attributes share it
  (`typeck_made_type_attrs_unevaluated.ers` is a `--emit=typeck` file because
  of it), and so does the condition of a made type's `#[copy(e)]`:
  `#[copy(size_of(u8) / 0 == 0)]` on a non-generic maker's struct is reported
  under `--emit=mir` (`typeck_copy_cond_unevaluated.ers` has generic makers
  and `--emit=typeck`). (M6.2, step 10; extended in step 15)
- The help of a use after a move that the MIR analysis gives (`suggest_copy` in
  `src/analysis/moves.rs`, ADR 0097) offers `#[copy]` for a type that has
  `#[copy(false)]`, or a `#[copy(is_copy(T))]` that is false for this `T`,
  when all its fields are copy; MIR types carry the flag only, not that the
  attribute is written, so the analysis cannot tell. The type checker's own
  help (`ty::suggest_copy`) says the condition is false. Adding the fact to
  `StructRef` and `EnumRef` touches their 27 constructors. (M6.2, step 15)
- `Queries::generic_symbol_named` scans every instance on each evaluation
  failure, so it costs O(instances), up to 10,000 of them. (M6.1, step 5)
- `release_held` and `conclude_instances` each recompute `shortest_paths` over
  all the edges, cloning the call-site vectors; it is quadratic only in an
  adversarial chain that releases one instance per round. (M6.1, step 5)
- Computing the members of N made types takes time cubic in N in the debug
  build: 125 makers, each with a length that is the next one's size, 0.3 s; 200,
  1.1 s; 300, 3.5 s; 400, 8 s. Cause: each made type's members run the report
  passes over every written type of the program (`ty::report_member_types`),
  and each pass calls `Queries::reaches` for each of them, which scans all the
  generic functions and all the made types (`made_members_at`): N types times N
  records times N. A chain at the limit of ADR 0141 (129 makers through a
  length) takes 0.4 s, so the limit is not what it costs; a program of many
  makers does. A table from a span to the type whose members are written there,
  or to the generic function it is in, would make `reaches` constant. (M6.4a,
  step 3)
- ADR 0142 does not say that the loop over instances does not check the parts of
  a held instance (the bodies of the lengths, types and `comptime` expressions
  written in a generic function, which are instances of their own with
  provisional depth 0) until it is released. Without the rule the endless chains
  through one maker made 10,000 instances and `ty::too-many-instances`, since
  checking a part asks for the members of the next type, which start a new chain
  from an empty stack after a refusal at 256 evaluations. The rule is built and
  described in `docs/reference.md`, "Depth, number and chain of instances"; the
  ADR needs a sentence, which is the user's to write. (M6.4a, step 4)
- Results that `query` reads without asking for them, `computed_type_if_known`
  (`ty::is_copy`, `is_linear`, `mentions_peripheral`) and `known_discriminant`,
  record no need, since they take `&self` and compute nothing: a height read
  from the graph may be too small where only they link two evaluations (ADR 0141
  says a missing record never overflows the stack). No order test found one.
  `bit_default` records the need of a default before it knows that the field's
  type is a bit field type, so a second ask in a program already rejected
  (`ty::bit-field-type`) counts 1 more in a height. (M6.4a, step 2)
- Functions of `core` that a program never calls stay in its executable:
  `rt/builtins.ers` and the rest of `core` are compiled into every program
  (ADR 0020, 0052), and `ld.lld` is run with no `--gc-sections` (ADR 0051 and
  0030 leave "removing unused functions" as a separate decision). A program
  that only prints and reads a line over the UART (riscv32, `-O0` and `-O`
  alike, `.text` 2960 and 2956 bytes, an image of 3252 bytes) carries about
  800 bytes, a quarter of its code, of 64-bit division it never calls:
  `__erebos_udivmoddi4` 308, `__erebos_divmoddi4` 186, `__divdi3` 124,
  `__moddi3` 114 and `__erebos_udivmod64` 62; nothing in the program or in
  the other functions of `core` calls them, only each other. Two things come
  first: an audit of `core` for what a program can drop (which of its
  functions only LLVM's libcalls reach, which only an `asm`, the vector
  table or the trap entry names), and a choice between `--gc-sections` with
  the roots kept (`_start`, the vector table, the trap entry, every
  `#[export]` function, which C code linked with `--link` may call) and
  leaving the helpers out unless the program needs them. Either changes
  `tests/elf.rs` and any test that reads a symbol of `core` from the
  executable, and the stack bound's report, which lists `core`'s functions
  (ADR 0123). The size of an ELF shown by a file manager is no measure of
  this: about 4 KB of it is the page alignment of the first section, and
  another 1.4 KB its symbol tables. The same holds for the program's own
  code: two helper functions called only from a `comptime { assert(...) }`
  block (`is_ok` and `is_overflow`) stay in the executable, 44 bytes at `-O`
  and 187 at `-O0`, while the block and the messages of its asserts leave
  nothing; this is a reason to settle the choice above together with the
  "Tests of a program's own code" idea of the roadmap. (Found 2026-11-19,
  measuring a small program written as a tutorial after M6.1.)
- `1 + comptime(X) + self.f()` reports a bogus `ty::not-comptime` ("`self` is
  only known at run time") at `self`, in a plain `impl` as well as in a
  function of a made type. The parser takes the whole rest of the binary
  expression as the operand of `comptime` (`--emit=ast` shows
  `Comptime(Binary(Add, (X), self.f()))` for `comptime(X) + self.f()`), so
  `self.f()` is lowered as compile-time code (`Lowerer::comptime_operand`).
  Reproducer: `const X: u32 = 2; struct S { n: u32 } impl S { fn f(&self) -> u32
  { self.n } fn g(&self) -> u32 { 1 + comptime(X) + self.f() } }`. Found by the
  review of step 12, outside it; step 13 does not touch it. (M6.2, step 12)
- The functions after a made type's members are recognized by token kind
  (`at_made_type_item` in `src/syntax/parser.rs`), which leaves out
  `memory { .. }` and `peripheral X`, recognized by text. `struct { a: u8,
  memory { region ram: 0x2000_0000 size 4 } fn f() {} }` gives a misleading
  `parser::unexpected-token` ("expected `:`, found `{`") and a second "expected
  an item, found `}`", where the same `memory {}` after a function is
  `parser::impl-item`. Diagnostic only, no panic. Found by the review of step
  11. (M6.2, step 11)
- A field or variant written after a function of a made type
  (`parser::unexpected-token`, "expected `fn` or `}`") labels `pub` but names
  the token after it ("found identifier"): `report_unexpected_help` is given the
  span of the first token, taken before `attrs_and_vis` runs, and the text of
  the current one. Cosmetic. (M6.2, step 11)
- The scopes that a function of a made type hides (`made_info` in
  `src/hir/lower/item.rs`) are those of the immediate maker. In a made function
  that makes a type itself, a variable of the outermost function gets the plain
  `resolve::unknown-name` or `resolve::unknown-function`, not the help that says
  a made type does not see the function's variables. Still an error; the
  resolve snapshot has no nested case. (M6.2, step 11)
- `Queries::instances_with_args` (`src/query/instances.rs`) now means
  "instances of generic functions", which may have no arguments
  (`Point3().sum`); a name such as `generic_instances_of` would say so. (M6.2,
  step 12)
- The field help of `ty::unknown-method` through a type value reads "read it as
  `x.x`" when the field is named `x`; correct, but odd. (M6.2, step 13)
- `a_cycle_of_copy_conditions_is_named_from_the_first_whatever_asked_first` in
  `tests/ui.rs` joins lines in its `flip` closure with a string literal that
  holds a real line break; `"\n"` would read better. (M6.2, step 15)
- A peripheral type reached through a type value is not
  `ty::peripheral-by-value`, though ADR 0136 lists "a peripheral type by value"
  among the rules that apply to a computed type as to a written one:
  `report_computed_use` (`src/ty/types.rs`) has no case for it. With `T = Dev`,
  a run-time `x: T` or `let y: [T; 2] = ..` in an instance gets `ty::too-large`
  from the layout of the local, and `comptime x: T` stays
  `ty::comptime-parameter-type` (a signature reports what an instance reports,
  so it says no more). Written out, the type is `ty::peripheral-by-value` in
  all of them. Fixing it means a rule for computed types, with the positions
  that take a peripheral type (a pointee, a cluster's array), and what lowering
  records for it. The user decided on 2026-11-23 to leave it. (M6.2-comptime-type-param)
- `src/query/instances.rs`: `reaches` answers `ReportScope::InSignature` in an
  early return and again in a match arm that nothing reaches (a comment or an
  `unreachable!` would say so); `PerNode<T>` (`src/query.rs`) is a small
  generic with two `Index` impls where plain data would do, and `chain_node`
  has redundant parentheses in its `return`; `known_body_key` now reaches the
  `debug_assert!` on the length of the context through `body_args`, a change
  that only debug builds see. `src/hir/mod.rs`: `param_type_spans` is
  written with the full path `std::collections::HashMap`.
  (M6.2-comptime-type-param)
- `written_needs_computing` (`src/hir/lower/expr.rs`) takes `Int(None)`, a
  literal the lexer rejected, as needing computing, while `comptime_int` lowers
  it as a known length of 0: `const Z: [u8; 99999999999999999999]` gets the help
  of ADR 0137 as well as `lexer::int-too-large`. The help of a parameter says
  "not found in the root module" as its label, wording that is not new and
  misleads for a `comptime` parameter. (M6.2-comptime-type-param)
- Every checked `comptime` argument now makes a signature and an edge, even for
  `comptime T: type`, and a new signature scans the written-type records
  (`report_signature_types`). The suite stays in its usual time; a program near
  10,000 instances was not measured. Worth a look if M6.4 or M7 sees slow
  compiles. (M6.2-comptime-type-param)
- `src/ty/usefulness.rs`: the doc comment of `missing` (around lines 299 to 306)
  is rewrapped raggedly; reflow it. (M6.3)
- `src/hir/lower.rs`, `declare`: `!in_core && is_builtin_type(name)` skips
  `resolve::duplicate-type` for any item of `core` with a built-in type name,
  not only `Option` and `Result`; only the shipped `core` is affected. The
  `resolve::type-argument-count` label for a call in an expression position
  (`const A: type = core::Option(u8, u8)`) reads "in this type". (M6.3)
- The `Ty::Applied` arm of `ty::copy_value` and the `false` for `Option` and
  `Result` in `lacks_layout` were kept when their copy moved to `core`'s
  condition; they may be dead and could go. (M6.3)
- The help of `resolve::not-an-enum` for `Option::None` says "write
  `Option(T)::None` ... or `.None`", but in a pattern only `.None` works, since
  `Option(T)::None` there is `parser::unexpected-token`. `Slot(u8)::Free()` as a
  type gives two errors (the payload count, then `ty::not-a-type`), and
  `Option(Pair(..)::First())` written as an expression stays on the fallback of
  `expr_ty_written`. `N::Element()` with `comptime N: usize`, and `y::Element()`
  with a variable, say "not found in the root module" (wording that misleads,
  as noted for M6.2). (M6.3)
- `no_instance_is_reported` in `src/query/check.rs` has a `debug_assert!` that a
  call that makes no instance has an error reported. Step 3 made it accept
  `Queries::nesting_refused()` too, for a refused `comptime` argument, which
  makes no instance and is reported only when nothing is left to check. After
  any refusal it then accepts every call without an instance, so a refusal that
  `conclude_nesting` never reports (a chain with no evaluation that has a
  position, which no program was found to make) would not trip it. A check that
  the refusal is the call's own would close it. Debug builds only. (M6.4a,
  step 3, review)
- A held instance with no path (`shortest_paths` gives `None` for it) would be
  neither released nor reported by `conclude_instances`, and its parts would stay
  unchecked, so a failed instance could be accepted without a diagnostic. No case
  was found that makes one, and no test pins it. (M6.4a, step 4, review)
- A finite chain of 600 constants, written first to last, gets two reports of
  `eval::nesting-depth`: the first at the `[u8; K1]` length in `main`, which is
  innocent user code that only names the head of the chain, and the second at
  `K256`. ADR 0141 allows it ("the set of the chains that are reported may depend
  on the order"), but the first label points at code that is not wrong.
  (M6.4a, final review)
- An array of references or of linear values written as a type value is not
  reported (`ty::reference-position`, `ty::linear-array`; ADR 0101, 0105,
  0132). Where nothing needs its layout the program is accepted, as with
  `const T: type = [&u8; 2];`, or `fn id(comptime T: type) {}` called as
  `id([&u8; 2])`. Where a body needs it, the body is left out with no report
  and the compiler panics. With `--emit=mir` (`--emit=typeck` accepts it),
  this panics in `src/query/program.rs` ("every body of a well-typed program
  is built"), and so it does with `of([L; 2])` for a
  `#[linear] struct L { a: u8 }`:

  ```
  fn of(comptime T: type) -> usize { size_of(T) }
  fn f() { of([&u8; 2]); }
  entry fn main() -> ! { loop {} }
  panic fn on_panic() -> ! { loop {} }
  ```

  Where what needs the layout is in the argument of a `comptime` parameter,
  the debug build panics sooner, with `--emit=typeck` too, in
  `no_instance_is_reported` ("a call that makes no instance has an error
  reported"):

  ```
  fn show(comptime n: usize) -> usize { n }
  fn of(comptime T: type) { show({ size_of(T) }); }
  fn f() { of([&u8; 2]); }
  entry fn main() -> ! { loop {} }
  panic fn on_panic() -> ! { loop {} }
  ```

  (M6.4b)
- A length that breaks a rule of position, in a member of a type that is
  never made, is accepted by `--emit=typeck`, and the compiler panics with
  `--emit=mir`, `--emit=llvm-ir` and `build` ("every body of a well-typed
  program is built", `src/query/program.rs`). The body of the length fails,
  and its report follows the members, which nothing makes. A fix decides what
  happens to a body that fails with no report. A branch of an `if comptime` in
  such a length does the same.

  ```
  fn Holder() -> type { struct { data: [u8; size_of([!; 23])] } }
  entry fn main() -> ! { loop {} }
  panic fn on_panic() -> ! { loop {} }
  ```

  (M6.4b)
- A struct too large that is made only by a type written in a branch of an
  `if comptime` is not `ty::too-large` with `--emit=mir`,
  `--emit=llvm-ir` or `build` (`--emit=typeck` reports it): the loop of
  `check_all` over the layouts of structs judges only those made before it.
  A generic function does the same, and did before M6.4b; step 3 of M6.4b
  extended it to non-generic code, which was rejected before. With the
  branch it builds, at `-O0` and `-O` (add a `memory` block to build):

  ```
  const PICK: bool = true;
  fn Big() -> type { struct { a: [u8; 0x7fff_ffff], b: u8 } }
  fn Id(comptime T: type) -> type { u8 }
  fn f() { if comptime PICK { let x: Id(Big()) = 0; } }
  entry fn main() -> ! { loop {} }
  panic fn on_panic() -> ! { loop {} }
  ```

  (M6.4b)
- A computed type that fails the same way in two instances of a generic
  function is reported twice: the error is inside the type function, so it is
  not one of an instance and is not deduplicated. (M6.4b)
- The limit of 100,000 signatures (ADR 0146) takes long to reach in the debug
  build: the failing tree of the ADR's "Context", with `--emit=typeck`, takes
  32 to 33 s, and 4.9 s in the release build. The time grows with the number of
  signatures, about 0.33 ms each in the debug build (with the constant lowered
  for the measurement, 10,000 took 3.3 s, 25,000 8.2 s and 50,000 16.3 s), so no
  pass whose cost grows faster was seen; it was not profiled. `ui_slow` in
  `tests/ui.rs` runs that program, and the ui binary takes 33 s where it took
  20 s. The user decided on 2026-11-30 that the number stands. (M6.4b, step 9)
- The time to check a program grows faster than linearly with the number of
  `if comptime`s: 2000 functions with one each took 1.87 s with
  `--emit=mir` in the debug build, and 0.70 s with `if (comptime c)` (500
  functions: 0.28 s and 0.25 s). Not profiled. The likely cause is that
  `comptime_branch_at` and `in_checked_code` (`src/query/instances.rs`)
  scan every branch of the program, and that each branch taken makes a pass
  over lists of the whole program. It does not matter at realistic sizes.
  (M6.4b)
- A call of `compile_error` with a wrong message can get a second report,
  though ADR 0144 says it is one error for the call and the argument is never
  evaluated. In `unsafe { compile_error({ let v: u32 = *p; &b"x" }) }` the
  block is also `ty::unused-unsafe`, since the argument is dropped with its
  only unsafe operation. In a function that is not generic, a length written
  inside the argument is still evaluated and reported, and so is one inside an
  `if comptime false` of the argument, whose branches are never checked. Only
  code that is already wrong in an unusual way sees it. (M6.4b)
- The doc comment of `Queries::unsafe_blocks` (`src/query.rs`) says it holds
  the `unsafe` blocks of generic functions with whether some instance uses
  each. It also holds the branches of an `if comptime` inside each block that
  no instance has checked (ADR 0143). (M6.4b)
- A known departure from ADR 0142, whose Consequences say that a mistake gives
  one `ty::instantiation-depth`: a recursion that goes from signature to
  signature gives one for each instance past the depth, 191 for the program
  below. The ADR reports an instance past the depth if no instance before it on
  its chain is reported, and never reports a signature. Here each signature is
  made from the one before it, so none of these instances has another before it
  on its chain. A query on a function makes the shape easy to write; through a
  type function that asks the query (`-> Pick(N)`) the same recursion gives 2.

  ```
  fn Ring(comptime N: usize) -> type {
      struct { pub fn get(&self) -> fn_return(Ring(N + 1), get) { loop {} } }
  }
  const A: bool = fn_return(Ring(0), get) == u8;
  entry fn main() -> ! { loop {} }
  panic fn on_panic() -> ! { loop {} }
  ```

  It needs no query, and so predates the queries on functions: the type of a
  `comptime` parameter that calls the function again does it too, 191 for the
  program below.

  ```
  fn Leaf(comptime N: usize) -> type { u8 }
  fn Pick(comptime T: type, comptime y: usize) -> type { usize }
  fn F(comptime N: usize, comptime x: Pick(Leaf(N), F(N + 1, 0))) -> type { u8 }
  const A: F(0, 0) = 0;
  entry fn main() -> ! { loop {} }
  panic fn on_panic() -> ! { loop {} }
  ```

  The user decided on 2026-12-01 to record it, to be handled between steps, and
  not to hold M6.5 for it. (M6.5)
- `Queries::generic_symbol_named` finds the body where an evaluation failed by
  its symbol, which a body computed at compile time (a requirement, a length)
  shares with an instance of a generic function of the same name and
  arguments. The failure then gets that instance's chain. Below, the failed
  `assert` of the requirement of `f(0)` is reported ``in `requirement(0)` ``,
  called in `a`, where ``in `f` ``, called in `g`, is right. A length in `f(0)`
  and a user's `fn length(comptime N: usize)` do the same, and did before M6.5.

  ```
  fn requirement(comptime N: usize) {}
  fn a() { requirement(0); }
  fn f(comptime N: usize) where ({ assert(N > 0); true }) {}
  fn g() { f(0); }
  entry fn main() -> ! { loop {} }
  panic fn on_panic() -> ! { loop {} }
  ```

  (M6.5)
- Where the types of two `comptime` parameters write one array of linear
  elements, which of the two gets the one `ty::linear-array` follows the order
  of the calls: below it is at `x`, and with the bodies of `a` and `b` swapped
  in the source it is at `y`. Requirements no longer have this; parameters'
  types had it before M6.5.

  ```
  #[linear] struct L { a: u8 }
  fn W(comptime n: usize) -> type { u8 }
  fn f(comptime N: usize, comptime x: W(size_of([L; 2]))) {}
  fn h(comptime N: usize, comptime y: W(size_of([L; 2]))) {}
  fn a() { f(0, 0); }
  fn b() { h(0, 0); }
  entry fn main() -> ! { loop {} }
  panic fn on_panic() -> ! { loop {} }
  ```

  (M6.5)
- The help of `ty::type-in-memory` and that of `ty::type-at-run-time`
  (`src/ty/types.rs`) name a type function as where a type may be held, and not
  a compile-time function, whose body may hold one too. (M6.5)
- `unsafe comptime entry fn` gets `parser::misplaced-unsafe`, which speaks of a
  `comptime` block that is not there, before the right "expected `fn` or `{`".
  (M6.5)
- A `comptime fn` takes part in `resolve::duplicate-symbol`, as a type function
  does, though ADR 0147 says it has no symbol: one in the root module and an
  `extern fn` of its name in another clash. Leaving both kinds out of the check
  is the alternative. (M6.5)
- A type function written without `comptime` accepts `#[export]`, `#[align(8)]`
  and `#[stack(8)]` without a word, and `#[naked]` gives errors that do not say
  why, while `comptime fn` rejects the four (`resolve::misplaced-attribute`).
  ADR 0147 calls them the same function. Rejecting them on the plain form too
  is a language decision. (M6.5)
- The comments of `src/query/computed.rs` and `src/query/made.rs` that say
  "Every number's size is at most `MAX_TYPE_SIZE`, so the sum cannot overflow"
  give a reason that no longer holds: `field_type` numbers a field's type with
  no limit. (M6.5)
- The label of `eval::member-query` says to guard with `&&` or `if comptime`.
  In the type of a parameter neither can be written; a type function that asks
  `has_field` in a plain `if` works there, which the label does not say and no
  test covers. (M6.5)
- The doc comment of `Report::unbounded` (`src/analysis/stack.rs`) says that a
  body with no depth that is not in it has an unknown one, which is not so for
  a `comptime` body, nor for any body after `analysis::stack-cycle`. (M6.5)
- `report_types_of` (`src/ty/types.rs`) drops what `report_linear_arrays`
  returns, on the path of an `if comptime` branch taken in a requirement, so
  the rule that any broken rule fails the requirement is not made there by that
  value. The review found no program where it matters, did not find what fails
  the requirement instead, and no test pins the case. (M6.5)
- The doc comments of `Signature` and `ReportScope::InSignature`
  (`src/query.rs`), `report_signature_types` (`src/ty.rs`) and
  `report_computed_uses_in` (`src/ty/types.rs`) name `comptime` parameters'
  types and requirements, and not the types that a query computes in a
  signature. (M6.5)
- In a field of a made struct, `b: P(Self)` is `ty::cycle` even where the type
  function `P` ignores its argument, while the same `Self` given to a `comptime
  fn` in an array length is accepted. Not investigated: it may be intended, and
  no sentence found in `docs/reference.md` states it. (M6.5)
- `editors/vscode/examples/sample.ers` does not parse: `enum Command` has no `:
  u8` (`parser::enum-without-type`). It predates M6.5. (M6.5)

## Tests

- `tests/e2e/compile_time_branches.ers` would not notice an `if comptime` in
  `Next` that pruned nothing: with an ordinary `if` in `Next` alone the program
  still builds, on both targets at `-O0`, since `walk`'s `if comptime` is what
  stops the chain of types. An ordinary `if` in `chain` or in `walk` alone is
  rejected. (M6.4b, step 10, review)
- `tests/rejected.rs` injects nothing into the body of a function whose header
  declares an `Option(!)` or a `Result(!, _)` (`Block::no_success`), since the
  code after a `?` or a `match` on such a value is not built into MIR (ADR 0138)
  and the checks on values known at compile time skip it. It loses 24 places in
  14 functions of 3 bases (`codegen_never_payload.ers` from 13 to 7,
  `mir_never_payload.ers` from 22 to 13, `typeck_never_payload.ers` from 27 to
  18), though after `o?;` only the injections of `ty::shift-out-of-range`,
  `ty::division-by-zero` and `ty::index-out-of-bounds` were accepted of the 61
  statements. Such a value that no header declares, as a local or the result of
  a call, is still not seen: no base needs it, and the harness would fail on
  it, not pass. (M6.4b, step 9)

- The exit code 101 of the compiler binary when a layer panics is tested by no
  program: none makes the compiler panic, and a test that ran a test binary
  again would test the harness's own 101. What is tested is that a panic in the
  thread of `driver` reaches the caller of `dump` and `build` with its payload;
  Rust's runtime makes the exit code of a panic that leaves `main`. (M6.4a,
  step 1)
- The `bss` check of `tests/e2e/memory_map.ers` and `memory_map_ram.ers`
  cannot fail on QEMU, which starts with RAM zeroed (their comments now
  say so); one that can fail needs the harness to fill RAM before the
  program starts, and the range `_start` zeroes is checked by
  `tests/elf.rs`. (M3.1)
- Seeds 723, 891, 1093 and 2485 of `generated_programs_agree` disagree
  only with `-O`. It is an LLVM bug, not Erebos's: the RISC-V backend
  (RV32 with M, `-O1` or higher; LLVM 22.1 and 23.1.3, and plain C with
  clang) drops the high word of an `i64` product when two or more
  multiplications by a constant like `-(2^k - 1)`, `k` from 34 to 60, are
  in one basic block. The emitted IR is valid (no `nsw`, `nuw`,
  `inbounds`). Confirmed for 723, 1093 and 2485; 891 (`mul i64 x,
  -9223372036854775709`) is probably the same, its reduction was
  inconclusive. The default run (20 seeds) does not reach them. A
  reproducer in IR:
  `define i64 @f(i64 %b, i64 %b2) { %m = mul i64 %b, -4503599627370495;
  %m2 = mul i64 %b2, -4503599627370495; %r = xor i64 %m, %m2; ret i64 %r }`
  (one instruction per line); compile it for `riscv32 -march=rv32imac -O2`
  and `a1` is never written. Documented in `docs/reference.md`, "Integer
  semantics"; not worked around (the other options were a split `mul` in
  codegen or other optimization flags). Remove this entry when a fixed LLVM
  is in use. (testing-oracles)
- The rejected and generated tests are not in `.cargo/mutants.toml`;
  the divisor of ADR 0068 section 1 differs from the generator (`(e | 1)`);
  small cleanups in `tests/e2e.rs`, `tests/generated.rs`, `tests/rejected.rs`
  and `CONTRIBUTING.md` are listed in `.claude/plans/testing-oracles.md`,
  `## Left open`. (testing-oracles)
- The header of `tests/e2e/plic_virtio/devices.ers` says `PLIC_M0` is served
  by the same driver as `PLIC.ctx[i]`; `main.ers` reads it directly.
  (M3.4a)
- `tests/e2e/register_index_out_of_bounds.ers` covers a read past a
  register array only; a write has no run-time test. (M3.4a)
- `src/diag.rs`, the test `a_warning_renders_with_the_warning_glyph`: an
  `assert!(out.contains("something is odd"))` repeats the stricter
  `"⚠ something is odd"` assertion two lines above. (M3.4b)
- `tests/e2e/svd_virt/virt.svd`: the Decisions of step 6 name the access of
  each register except `DLL`, `DLM` and `IER`, which inherit the device's
  `read-write`. (M3.4b)
- `tests/e2e.rs`: two string literals of the harness tests hold a real line
  break instead of `\n`; `tests/e2e/panic_location/main.ers` has `use
  board::exit;` out of order among its imports. (M3.5)
- `tests/ui/target_thumbv7m_aggregate_abi.ers` pins only three call forms
  of the caller at `-O0` and none at `-O`; `byval align 8`, the copied
  over-aligned `byval`, `i8`/`i16` returns and `[N x i64]` of other sizes
  are checked only by `aapcs_c` on QEMU. (M3.5)
- `tests/e2e/aapcs_c.ers` and `.c` (about 1300 and 950 lines) were written
  by a script that is not kept; a change to ADR 0075's table means editing
  53 regular blocks by hand. Keep the generator as a documented script.
  The step 7 Decisions of the plan also say `x72_1` skips `r1` (only
  `x72_0` does) and that the script is both kept out and the author of the
  comments. (M3.5)
- `tests/elf.rs` (`Symbol` parsing): `size.parse().unwrap_or(0)` turns an
  unparsable size into 0, so the `compiler_fence` check (`len() <= 4`)
  would pass without checking; `ARCH_FILES` in `tests/e2e.rs` repeats the
  file names `core_arch_file` in `src/driver.rs` holds. (M4.1)
- `tests/e2e/fence_handoff.ers` cannot fail if `fence()` or
  `compiler_fence()` emitted nothing (QEMU does not reorder; ADR 0081 says
  so); only `tests/elf.rs` checks the instructions. Do not cite it as
  evidence of ordering. (M4.1)
- The Tests line of plan step 7 names a "harness test that a failing exit
  code fails the run"; none has that name (`generated.rs` line 172 and the
  `expect-exit: 1` programs cover it). `tests/boards/thumbv7m-none-eabi.ers`
  has a comment line of 82 columns and an `asm(...)` line of 96. (M4.1)
- `tests/architecture.rs` (the handler file check of ADR 0082) is textual:
  a glob import such as `use inkwell::llvm_sys::core::*` followed by a
  function the allow-list does not name would not be caught. The ADR
  accepts the limit; an `extern`/`use` parse instead of a text search
  would close it. (M4.1)
- ADR 0083's conformance list names the LLVM IR of `sym entry` in the root
  module and with the entry function in a module; the ui snapshots
  (`asm_sym_entry*.ers`) cover only the entry function in `mod app`. The
  root case runs on QEMU in every e2e program, but has no snapshot. (M4.2)
- `tests/e2e/critical_race_riscv32.ers` has `PERIOD = 50` (5 microseconds
  at the 10 MHz `mtime`), chosen because a longer period made the test
  prove too little. On a very loaded host a handler that outlasts one
  period leaves the timer pending again at `mret`, and the 200000
  increments could overrun the harness timeout. Not reproduced (12
  parallel QEMU processes passed); lower the count or raise the period if
  it ever flakes. (M4.3)
- `the_takes_exceptions_header_is_read` (`tests/e2e.rs`) does not test a
  repeated `// takes-exceptions: yes`, which ADR 0088 says changes
  nothing; the code handles it. (M4.3)
- `tests/rejected.rs` with `EREBOS_REJECTED_PROGRAMS=2000` (seed 0): one
  injection of 65203 is accepted, the existing `ty::index-out-of-bounds`
  snippet at `tests/e2e/layout.ers:37`. Not a snippet of M4.3 and not
  checked against the tree before M4.3; the default run of 40 passes.
  (M4.3)
- Two `///` lines run past the width of their neighbours, which `rustfmt`
  does not wrap: the doc comment of `call_of` in `tests/e2e.rs` and the
  one of `function_alignment_moves_the_symbol` in `tests/elf.rs`. (M4.3)
- The `dsb`/`isb` of `nvic_disable` cannot be observed on QEMU, and
  `irq_disabled_armv7m.ers` only disables a line before pending it; the
  plan's `Decisions` do not say the barriers go untested (ADR 0091 cites
  CMSIS for them). (M4.4)
- A generated list value past `u32` is written as is for the compiler to
  reject (`ty::literal-out-of-range`); only the reader's unit test in
  `src/svd/read.rs` covers it, no snapshot. (M4.4)
- The header comment of `tests/ui/shared_static_unmaskable.ers` could say
  that `EVERY` is reported under rule 2 for `crash` only (one body, one
  owner), and that the maskable handler `tick` appears only in rule 1's
  label. (M4.5)
- In `tests/ui/shared_static_flow.ers`, the `return` and `?` cases cannot
  tell a walk over depth from a reading of the text (the access after the
  block is outside either way), and `continue` is not tested apart; only
  `break` and the nested `critical` discriminate. A gap against the literal
  wording of ADR 0093, not a bug. (M4.5)
- `the_inserted_roots_are_there` in `src/driver.rs` asserts `memcpy`, the
  `critical` pair and `__aeabi_uldivmod` only, so the rename of another root
  (`__udivdi3`, `memmove`...) drops it silently; the step 4 `Decisions` list
  more roots than any test asserts, and the root filter (`runtime` and no
  `.` in the symbol) relies on how body names are written. (M4.5)
- No test says that a kept body with a `critical_enter` statement, while
  `Mir::critical_enter` is `None`, is not a P2 (a reading of ADR 0095 that
  the step 4 `Decisions` record); one line in `a_valid_program_reports_nothing`
  in `src/mir/validate.rs`. (M5.1)
- No test covers a binding both inside a nested or-pattern and moved out of a
  static (both errors are reported); none for `match make().items[i]` with a
  non-copy binding (only the `let` form); no MIR snapshot of a `match` in
  place on a `Deref`, `Static` or `Index` scrutinee (the e2e ids 121 to 125 of
  `comptime_differential` run them). (M5.2)
- No ui test pins several `consume(a)` after one move (two errors);
  `use_after_move_once.ers` uses reads on purpose. (M5.2)

- `linear_array_made.ers` has no array literal inside an `if`, `match` or
  `loop` (they work, checked by hand). (M5.3)
- `end.ers` lost the shape `end(if c { t } else { make(2) })` with a
  parameter moved inside the `if`; `EnumDef::set_value` and
  `Queries::known_discriminant` have no unit test of their own (covered by ui
  tests); the `debug_assert_eq!` in `into_mir` that the list of enum values
  agrees with the MIR type mostly checks the wiring of `set_value`. (M5.3)
- The `later_use` fix in `src/analysis/borrows.rs` (a use outside a loop is
  "used later") has no test on an array, `touch(&mut a[i], &a[j])`.
  The comment in `tests/e2e/slice_driver.ers` says the checksum wraps in 32
  bits, but no payload wraps; drop the word or add a payload that does.
  (M5.4b)
- `tests/e2e/static_buffer_riscv32.ers` and `static_buffer_armv7m.ers` exit
  with 4 when `clear` did not zero the buffer, a code no header comment
  names; the programs declare their own 16550 and CMSDK peripheral types
  where ADR 0110 says the board's. The 10 new snapshots of step 4 carry an
  `assertion_line` header, which 23 of the tracked snapshots now have; strip it with the next snapshot update. (M5.4c,
  steps 4 and 7)
- `tests/rejected.rs`, `never_functions`: `.chain(["exit"])` hard-codes the
  name of the board's terminator, so a board that names it otherwise has the
  same blind spot that step 4 fixed for `exit`; reading the signature of the
  board's function would be sturdier. (M5.5, step 4)
- `tests/ui/parse_impl.ers`: `#[align(N)]` and `#[naked]` on a function of a
  type (ADR 0113, "What does not change") have only a parser snapshot, and
  nothing tests that they reach codegen (`#[align(64)]` gives `define void
  @S.f() #1 align 64` by hand). One line in `codegen_impl_symbols.ers` would
  pin it. (M5.5, final review)
- `tests/ui/reference_places.ers`: `&mut r[i]` through a `&mut [T]` has no
  direct case (`&mut t[..2]`, `t[1] = x` and `&mut m.buf[0]` are there); the
  code path is shared. (M5.5, step 2)
- `tests/e2e/uart_interrupt_riscv32/main.ers` (header, lines 17-19) says the
  generated `Finisher` is still written by `svd_virt` and `uart_fields`; only
  `svd_virt` writes the generated `virt::test::Finisher`, and `uart_fields`
  writes a hand-written `FinisherStatus` (a bit-field struct of the same
  kind). Say "a bit-field finisher struct". (M5.6, step 1)
- `tests/e2e/uart_interrupt_armv7m/main.ers`: the comment on the `critical`
  block says why the block exists but not why `nvic_enable` and
  `enable_interrupts` stay outside it (they name no peripheral), as step 1's
  Decisions say it does. (M5.6, step 1)
- `tests/e2e/uart_owned_armv7m/main.ers` and `tests/e2e/uart_owned_riscv32/
  main.ers`: header lines longer than the wrap (a 122-character line at line
  16 of the first; 81 characters at line 2 of the first and lines 14, 15 and
  140 of the second), and the paragraph at lines 17-18 of the second breaks
  after "which". (M5.6, step 4)
- `tests/e2e/assert_message.ers`, line 3: the header still says the message is
  dropped "until M2.6", which is old; `docs/roadmap.md` (the M2.6 row) shows
  `info: *const PanicInfo` as history. (M5.7, final review)
- `src/mir/validate.rs`: no test shows that a volatile result with one
  reference parameter that is not volatile is accepted by R5, as the step's
  Decisions say; type checking ties the two. (M5.8, step 1)
- `src/analysis/borrows.rs`, the test
  `a_borrow_held_without_a_call_gets_no_call_label`: its `apart` case does not
  test what its comment says (the walk starts from a local defined by the
  `Ref` itself, so the call on another local is never visited); and no test
  makes the call label come from the next-iteration branch of `holding_call`
  (`round: true`). (M5.8, step 3)
- `src/analysis/borrows.rs`, the test
  `a_temporary_copied_from_a_constant_is_the_constant_whatever_borrows_it`:
  its comment says "A part of it, `&CONST[1]`", but the case borrows the whole
  temporary through a reborrow in a `let`. (M5.8, step 4)
- `src/ty/reference.rs`, `report_made_references`: a `return` inside a
  `comptime` expression inside a `critical` block is recorded by the walk;
  that expression is its own `Fn`, so it is judged unreachable, and no test
  shows it. (M5.8, step 5)
- `tests/ui/returned_reference_borrows_accepted.ers`: the twins `lent`
  (`poke(slot(r, 0))`) and `no_parameter` (`table()`) are accepted because
  they leave nothing for a conflict to attach to; their snapshots are a MIR
  dump and would not show a result that held too much. The unit tests of steps
  2 and 3 cover the mechanism. (M5.8, step 6)
- The LLVM snapshots of step 7 have no volatile result and no `&mut` result
  through an `extern fn`, and the C program of step 8 runs only a `&[u8]`
  result across the ABI; the ABI reads the signature, so kind and linkage add
  nothing, but no test says so. (M5.8, steps 7 and 8)
- `tests/ui/`: the compile-time bodies other than the four of ADR 0119's
  conformance list (a repeat count, `#[align]`, a bit-field default, a `memory`
  region value, a register offset, a peripheral address) have no `unsafe`
  test; they work, because every `Fn` with a body is a root, but nothing pins
  it. (M5.9)
- `tests/rejected.rs`, the `unsafe` removal test: it scans the root file of
  each e2e program, so the blocks of submodule files
  (`panic_location/parse/digits.ers`, 3 blocks) are not removed one by one; its
  tokenizer ends an unterminated character literal at the end of the line,
  where the lexer reports an error. (M5.9, step 7)
- `tests/e2e/unsafe_boundary.ers`: the comment "Called once: two rings would
  share the bytes" documents a contract the safe `pub fn` does not enforce; not
  a soundness hole, two rings would only print odd output. (M5.9, step 8)
- `docs/reference.md` says that `&raw const p[i]` emits no `inbounds`; no
  review looked at the LLVM IR for it. (M5.9, step 10)
- The snapshot of `call_borrows_accepted.ers` lost its `assertion_line:`
  header (insta metadata) when it was updated by hand in step 2; the next
  `cargo insta` run will put it back. (M5.10, step 2)
- No test covers `Mir::leave_out` clearing `Body::stack` (nor `align` or
  `naked`). (M5.11, step 2)
- `mir_lists_the_inserted_functions` (`src/driver.rs`) checks membership, not
  the exact list, so a non-`#[export]` function of `core` without a `.` in its
  name would not fail it; an exact count per target would tighten it.
  (M5.11, step 3)
- The arm of `codegen::diagnostics::handle` that turns an unreadable frame
  warning into a `codegen::llvm` error (the guard against a silently low
  bound) has no test; `frame_of` returning `None` is tested, the arm is not.
  The two new `codegen::llvm` messages ("LLVM made the function `x`..." and
  "cannot read the frame size in ...") have no rendered snapshot either, since
  no program triggers them. (M5.11, step 5)
- The default handlers' frame is 0 in every real build (`call panic;
  unreachable`), so `frames_of` for them and `D_def`'s frame term are only
  exercised with synthetic numbers; a later LLVM change that gives them a
  frame would be counted correctly but not seen by a real test. (M5.11, steps
  5 and final review)
- `tests/e2e.rs`: the comment that `analysis::missing-stack` would be reported
  "when it gets to run" sits next to one assertion and the other three
  assembler-failure tests repeat the bare assertion; it belongs in the tests'
  doc comment. (M5.11, step 6)
- `tests/ui/stack_report.ers` does not show the aggregate copy at `-O0` as a
  cost of its own: it appears only as `inserted calls` on `main`, because
  `__divdi3` is deeper and ends every path. (M5.11, step 7)
- `--emit=stack` is snapshotted for `analysis::stack-overflow` only; the "no
  report on a bound error" path of `analysis::missing-stack` and
  `analysis::stack-cycle` is covered through `build` in `tests/elf.rs`.
  (M5.11, final review)
- The measured-stack oracle is slack: its lower check (512) passes with
  counts of 844 to 1988, so it would pass if the 512-byte local left the
  frame, and its count excludes the entry function's frame, so a bound too
  small by up to about 40% still passes (count/bound 1988/3232, 944/1600,
  872/1776, 1980/3644). Comparing `count + frame(main)` with the bound would
  close part of it; ADR 0123 calls it "slightly slack". (M5.11, steps 8 and
  final review)
- `MIN_TRANSFERS = 3` in `tests/stack.rs` is the observed minimum
  (`peripherals` on riscv32 at `-O`); the `_start` check already catches a
  format change, so 1 would catch the same breakage without the fragility.
  (M5.11, step 8)
- The program `tests/elf.rs` rejects with a too-small stack (`stack_program`)
  is not the measured program that runs on QEMU, although the plan's header
  says "the same program"; rejecting `stack_measured_*` with a stack just
  below its reported bound would tie the two. (M5.11, final review)

- `typeck_generic_ring_short_before` and `_after` never exercise
  `release_held`: the ring never goes over 64 instances there, and only
  `typeck_generic_ring_forced` covers the release. Their header comments should
  claim no more than "accepted". (M6.1, step 5)
- A failed instance's uses and the `stopped` rule of `report_unused_unsafe` are
  tested only through `typeck_generic_depth` and `typeck_generic_too_many`;
  that is enough today, but there is no file of their own. (M6.1, step 6)
- At `-O` the run-time calls of `tests/e2e/generic_functions.ers` have literal
  arguments and the optimizer may fold them; the instances run for real at
  `-O0`. The same holds for `generic_functions_min.ers`. (M6.1, step 7)
- The header comment of `tests/e2e/generic_functions.ers` about the `unsafe`
  block of `first` reads awkwardly; suggested: "the block is used by the
  `*const u8` instance". (M6.1, step 7)
- `tests/e2e/generic_functions.ers` uses `bool` and enum `comptime` values only
  as values, not in array lengths as ADR 0126's e2e list words it; the integer
  case covers the array length. (M6.1, final review)
- `tests/e2e/stack_measured_riscv32.ers` at `-O` has a timing race of its own:
  about 1 run in 30 on an idle machine (more under load) gives exit code 2 and
  "not reached", which fails `the_measured_stack_is_within_the_bound` in
  `tests/stack.rs`. The compare register starts at 0 and interrupts are enabled
  before `deepest` arms the timer, so a first machine-timer tick fires early and
  `TICKS` is already 1 when `deepest` runs; `deepest` then arms `MTIMECMP_LOW =
  MTIME + 1000` (100 microseconds on QEMU's timer) and reads `critical { TICKS }
  - 1`, which must still be 0 for `seed / zero` to trap; if the second tick
  lands before that read, `TICKS` is 2, there is no division by zero and the
  program reaches "not reached". The write order of `MTIMECMP_HIGH` and `LOW` is
  not the cause. Fixes: arm the timer once before enabling interrupts (write
  the low compare word to 0xFFFF_FFFF first), or make the divisor not depend on
  exactly one tick. The other `stack_measured_*` programs were not checked for
  the same race. (M6.2 step 18)
- `tests/rejected.rs` (`statement_boundaries`) no longer injects into any
  function written in a made type, since an error injected into one that no
  instance makes is never checked. The injection could reach the instantiated
  ones: the base program says which are called, and a statement injected there is
  checked. Coverage of `injected_errors_are_rejected` is lower until it does.
  (M6.2-comptime-type-param)
- One statement of ADR 0136 holds by construction and no test pins it: a
  signature is shown in no dump (no existing snapshot changed). No ui case has a
  made type's function whose `comptime` parameter type fails (tried by hand, with
  the right chain); the `Option(u8)` argument of
  `typeck_generic_too_many_arguments.ers` cannot show the call past the limit.
  The snapshots of `typeck_generic_never_argument*` and
  `typeck_generic_too_many_arguments` carry an `assertion_line:` header that
  most snapshots lack, and `tests/e2e/comptime_parameter_types.ers` names a
  parameter `same` like a function of the file. (M6.2-comptime-type-param)
- The header comment of `tests/ui/typeck_option_result_errors.ers` keeps a short
  orphan line after the case that left, and the doc comment of `c_name` in
  `tests/c_layout.rs` is over 100 columns. The unit test
  `core_declares_the_functions_of_option_and_result` (`src/hir/mod.rs`) repeats
  the body of `builtin_made` in an assertion; a check that `made.maker == id`
  would be stronger. The snapshots that step 9 added or changed carry an
  `assertion_line:` header that most lack, and the help of
  `ty::wrong-payload-count` for a pattern with the wrong number of patterns
  (`.Used(_, _)` on `Slot(u8)`) has no snapshot of its own. ADR 0139's item
  "`ty::private-variant` is never reported for `Option` and `Result`, from any
  module" has no test of its own; a one-line case in
  `typeck_private_variants.ers` would pin it. (M6.3)
- A thread of the compiler that cannot be started (`on_compiler_stack` in
  `src/driver.rs`, the error "cannot start the thread of the compiler, which
  needs a stack of 256 MB") has no test: it needs the operating system to refuse
  a thread, which a test cannot cause without limits on the process. Two claims
  of step 1's Decisions were not checked again by the review: that the test of
  250 constants overflows with a stack of 2 MB, and that `tests/fuzz.rs` takes
  about the same time with a thread for each program. (M6.4a, step 1)
- The header of `tests/ui/typeck_nesting_two_roots.ers` says each of the two roots
  makes signatures that the other does not; its snapshot shows two refusals and
  one report, not which signatures each root made, so the header claims more than
  the snapshot pins. (M6.4a, step 3, review)
- The unit test `a_released_instance_has_its_parts_checked_once` in
  `src/query/tests.rs` passes whatever `is_part_of_held` answers; only
  `the_parts_of_an_instance_that_stays_held_are_not_checked` pins the rule. Step 4's
  Decisions say both fail when `is_part_of_held` always answers false; the
  review did not run that again. (M6.4a, step 4, review)
- The 200 constants of `tests/e2e/nested_evaluations.ers` are on one line of
  about 6,000 characters (the file was generated, then kept by hand), which no
  editor shows well and a diff shows whole. One constant a line would do, with
  the same chain. (M6.4a, step 5)
- ADR 0141's list of conformance tests is not met to the letter, and each gap is
  recorded in the plan: no finite chain of signatures at 256, 257 and 1000 (ADR
  0126 stops a finite one at 64, so the chains over the limit are the endless ones
  of the ui files); no 1000 case for chains of makers (the cubic time of checking
  them, above); no case for the bits or the default of a bit field, nor for the
  `#[align]` of a static, whose rows the unit tests of step 2 count instead.
  (M6.4a, final review)
- `the_measured_stack_is_within_the_bound` in `tests/stack.rs` failed once with
  "not reached 236322" while the whole suite ran in parallel, and passed when run
  again. Suspected: a timing flake of the guest on QEMU under load; it was not
  run at the base commit of M6.4a, so a cause in this milestone is not excluded.
  (M6.4a, final review)
- The `if comptime` of `build` in `tests/e2e/compile_time_branches.ers` stops
  the chain of types too, going up: made ordinary alone, the program is
  rejected (checked on riscv32). So the entry above on `Next`, and the
  Decisions of step 10 in the plan, are wrong to name `walk`'s `if comptime`
  as the only thing that stops that chain. (M6.4b)
- The header of `tests/ui/analysis_if_comptime_linear.ers` reads as if the
  function that is not generic were accepted. The snapshot rejects it, rightly,
  since its condition is `false`. (M6.4b)
- `tests/ui/typeck_type_queries.ers` has a dead line, `t = [t; 0];`, which the
  next line overwrites before any query. (M6.4b)
- The filter of `tests/rejected.rs` on functions that take a value with no
  success case (the entry above) leaves out more than it needs: 14 of the 24
  places are the opening of a function, which always runs, and an injection
  there was reported in each. Applying `no_success` only to the places after a
  `;` would keep them. (M6.4b)
- The module doc of `tests/ui.rs` does not mention `tests/ui/slow/`. (M6.4b)
- Two comments of `tests/e2e/compile_time_branches.ers` are loose: "the
  elements, pointees and referents are integers" should say unsigned integers,
  since a signed one would print as a large number, and "The last one is a
  `compile_error`", after a list of types, means the last branch. (M6.4b)
- No test pins that a type's own member asking for a field it has not is
  `eval::member-query` and no `ty::cycle`, the order of `member_query` in
  `src/query/computed.rs`. (M6.5)
- `a_recursion_that_sym_lets_a_part_reach_is_a_stack_cycle_of_calls`
  (`src/analysis/stack.rs`) asserts that there is no chain of instances on a
  function that is not generic, which could have none, so it does not test ADR
  0150's "No chain of instances". (M6.5)
- Two runs of the gates failed once each and passed when run again, with no
  change: in `generated_programs_agree`, seed 6 on riscv32 "did not exit within
  10s" (it passes alone in under 1 s); in `e2e`, `ld.lld` could not open the
  object files of several programs. Load, and two runs sharing `target/`, are
  the likely causes; neither was proved. (M6.5)

## Docs

- ADR 0138 says that `fn log(comptime E: type, e: E)` "has no instance with
  `E = !`", and that the `ty::param-type` is "in its instance". The compiler
  checks the whole body of `log(!)`, so what it does with `e` is reported too: a
  `put(E, e)` in it also reports `ty::param-type` in `put(!)`, and what the body
  of `put(!)` does. `docs/reference.md`, "Variants without a value", says what
  the compiler does. The ADR is accepted, so its sentence is the user's to
  amend. (M6.4b, step 10)
- ADR 0144 says that the code around a `compile_error` call "reports nothing
  because of it", while an expression of type `!` still gets
  `ty::never-in-memory` under `&`, `ty::match-type` under a `match` and
  `ty::mismatched-types` as the right operand beside it. Only a `comptime`
  operand is excepted, as the user decided on 2026-11-30; the ADRs are
  unchanged, and `docs/reference.md`, "`compile_error`", says what the compiler
  does. (M6.4b, step 7)
- ADR 0149, "A cycle", says that a requirement that needs its own verdict is
  `ty::cycle` "found in the signature and reported there once, with its chain".
  So it is when the verdict is the first of the cycle to be asked for. A cycle
  first entered from outside the signature, as through a compile-time function
  that is checked before any call asks for the verdict, is reported as any
  other `ty::cycle` (ADR 0028), with no chain. The user confirmed on
  2026-12-01 that it stays so, with no new ADR; `docs/reference.md`,
  "Requirements", says what the compiler does. (M6.5, step 4)
- ADR 0028 says that a generic function never instantiated gets name resolution
  "and nothing more", ADR 0127 that one with no instance "has no checked body
  and reports nothing", ADR 0130 that a function of a made type that no call
  names "is never checked", and ADR 0149 that a generic function that no call
  names gets name resolution only. A type that a query computes of such a
  function of a made type is checked, `unsafe` included, with no instance, as
  ADR 0148 requires. `docs/reference.md` says so; the ADRs are accepted, so
  their sentences are the user's to amend. (M6.5, step 5)
- ADR 0149, "A requirement is a compile-time body", says that an ordinary
  function that only requirements (and other compile-time bodies) call may
  recurse, and of `comptime` expressions only that a requirement is not one
  of a run-time body, which exempts nothing (ADR 0135). A `comptime`
  expression written in a requirement exempts nothing either: with a
  recursive `fact` that nothing else calls,
  `fn f(comptime N: u32) where comptime fact(N) > 0 {}` and a call `f(3)`
  give `analysis::recursion` ("`fact` calls itself"), while
  `where fact(N) > 0` is accepted. The evaluator drops the body of the
  expression (ADR 0120), so no body in MIR calls `fact`.
  `docs/reference.md`, "No recursion", says what the compiler does. The ADR
  is accepted, so its sentence is the user's to amend. (M6.5, step 7)
- `docs/reference.md`: two paragraphs of the M3.4a text are wrapped wider
  than 75 columns ("A name of nothing after `over`..." and the line
  "against the length first (see ..."), and the bullet "A `step` is the
  word after the offset only when no `:` follows it, and so is `in`"
  needs an example. (M3.4a)
- ADR 0071 (lines about 84 and 129) says `svd::renamed` is reported "at its
  SVD element"; it is now reported at the element's `<name>`. Proposed fix:
  "at the `<name>` of its SVD element (at the register, for an alternate
  group), labeling the other". An accepted ADR, so the user's call.
  (M3.4b)
- ADR 0072 says a field with two sets and one bit is "an integer"; the code
  writes a `bool`, as its field-type rule ("otherwise `bool` for one bit")
  supports; the sentence should say so. (M3.4b)
- `docs/reference.md`, "Peripherals from SVD": the excerpts of the example
  omit some blank lines that `virt.ers` has, and two hand-wrapped
  paragraphs (the end of the register-mode paragraph and the `derivedFrom`
  paragraph) run past the file's width. (M3.4b)
- ADR 0075 does not say that a C callee compiled by clang does not realign
  an over-aligned `byval` parameter (the C twin of the 80-byte
  `#[align(16)]` row of `aapcs_c` checks only bytes). One sentence; an
  accepted ADR, so the user's call. (M3.5)
- `docs/reference.md` (line 2721): "Two places depend on the target" lists
  three; line 2745 says the reset entry "sits alone" before the thumbv7m
  parenthesis. `docs/roadmap.md` (lines 67 to 69 and 203 to 216) still
  speaks of M3.5 in the future. `CONTRIBUTING.md` says the ELF tests'
  checks run for every target; three of them stay on riscv32. (M3.5)
- ADR 0063 (lines about 6 and 43) still names `builtin` as a shared module, which
  M6.3 step 7 removed; ADR 0139 does not list 0063 among the ADRs it amends. An
  accepted ADR, so the user's call. (M6.3)
- `docs/reference.md`, the `ty::asm-operand-type` row of the diagnostics
  table: it omits the `const` that is not an integer (`asm("{}", const
  true)`), which ADR 0079 and the compiler give this code; the "Operands"
  bullet says "any integer type" without naming the error. (M4.1)
- `.claude/plans/M4.1.md`, step 1 `Decisions`: the `asm_names.ers` entry
  says the test shows every contextual word as a local, a function, a
  parameter and a field; it spreads the words across those roles (fields:
  `options`, `reg`, `sym`, `pure`, `clobber_abi`; functions: `inout`,
  `lateout`; locals and parameters: the rest). (M4.1)
- `docs/reference.md`, "Symbols": the bullet on `_start` has one line
  wider than its neighbours ("`extern static`, because `core::arch`
  defines it (ADR 0083): the program gets the one"). (M4.2)
- `.claude/plans/M4.2.md`, step 1 `Changes` says the HIR dump prints `sym
  entry`; the dump is derived `Debug` and shows `Sym(Entry)`, as its
  `Decisions` say. (M4.2)
- `docs/reference.md`, "Panic information", near the end: "(28 bytes, the
  name and the small function)" dangles after its bullet list and reads
  as if 28 bytes held the name and the function; the `PanicInfo` is 28
  bytes, with the name and the function on top. A few lines edited for
  M4.3 are not wrapped at the file's width. (M4.3)
- ADR 0088, "Consequences", still says the harness tests of the header
  "run on thumbv7m only" and that step 6's first riscv32 program is that
  target's test; step 6 made both tests loop over both targets. One
  sentence; an accepted ADR, so the user's call. (M4.3)
- `.claude/plans/M4.3.md`: step 2 `Tests` says "`static mut` counting runs"
  (the restart programs count in the board's scratch RAM, as its
  `Decisions` say); step 4 `Changes` says "`src/query.rs`: handlers are
  roots" (nothing was added for roots; `into_mir` fills `Mir::handlers`);
  step 5 `Decisions` call ADR 0088 `Proposed` and say the index lists it
  so (it is Accepted since `03a30c0`). (M4.3)
- The `Decisions` of the M4.4 plan: step 1 does not say that only the first
  list is type-checked (a second list gets `resolve::duplicate-interrupts`
  and nothing else); step 3 says a list with no variant leaves the table at
  16 words, which cannot occur (see the `chip_table_words` entry under
  Code); step 4's bullet "From the final review" says "(5 for `Spi`, 4 for
  the hole, 2 for the no-parameter one)" right after "exits with 4", which
  reads as the exit code, and the header comments of the three
  `irq_unhandled_*` tests do not say that the panic function also checks
  `IPSR`. (M4.4)
- `docs/reference.md`: the paragraphs on the table's length and alignment
  ("multiple of 128 because of the table (of", "`_start` is at the origin
  plus 64 (without a list)...") and the one on `code_align` are wrapped
  unevenly, and "as every program did before M4.4" puts a milestone name in
  the reference ("as every program does without one"). (M4.4)
- `docs/reference.md`, "Shared statics": the two examples build only on
  thumbv7m (`Vector::SysTick` and `Vector::NMI` do not exist on riscv32) and
  only the first names the target; "NMI, SVCall and the faults" reads
  narrowly, since every exception of riscv32 is unmaskable too ("the
  exceptions" covers both targets); the printed source line of the sample
  error lacks the `// error: ...` comment that line 6 of the example
  program carries. (M4.5)
- `AGENTS.md`: the sentence added to "Respect layer boundaries" leaves a
  short, ragged line before `tests/architecture.rs checks the modules each`.
  (M4.5)
- `docs/roadmap.md`, "M5.1 done": the gloss of T1 to T9 says "no value of an
  unsized type", where T3 says `!`, `[T]` and peripheral types; and "the
  ADR's rules stand as written" hides two readings that step 4 records (P2
  also covers `VectorWord::Default(i)`, and a `critical_enter` statement with
  `Mir::critical_enter == None` is not a P2); "no test's MIR broke a rule
  beyond the cast" would be exact. (M5.1)
- The step 4 `Decisions` of `.claude/plans/M5.1.md` do not list the
  re-exports that step adds to `src/mir/mod.rs` (`check_program`,
  `assert_valid_program`, `programs_checked`); only step 1 lists the ones it
  added. (M5.1)
- The step 3 `Decisions` of `.claude/plans/M5.2.md` say the nested or-pattern
  error is reported "once, at the binding"; it is once for each binding
  pattern (`.A(let b) | .B(let b)` gives two). They also do not mention that
  `is_place` in `src/ty/place.rs` includes `Peripheral` and `ByteString` (both
  copy, so no behavior changes). (M5.2)
- ADR 0069, section 1, says the stage of a snippet is "the layer whose output
  is needed to see the error"; the catalog now runs every `ty::` snippet to `Mir`
  on purpose, so that the bodies ADR 0032 lowers are checked too. One line in the
  ADR, or a note in its catalog. The `register-*` and `step-*` `injected_use`
  functions name their parameter `p`, not `injected_p`; and the check
  `injections >= programs.min(CATALOG.len())` is global, so a `Mir` snippet
  skipped on most bases goes unnoticed (nobody measured how many bases compile
  to `Mir`). (M5.2)
- `docs/reference.md`, "In MIR": the L3 summary leaves out "through fields,
  payloads and pointees" (ADR 0103), and the L1 phrasing "a local, followed
  by fields and payloads, of a `#[linear]` struct" is ambiguous. A few lines
  of the "M5.3 done" entry in `docs/roadmap.md` run past the usual wrap.
  (M5.3)
- `docs/reference.md` (around line 2564), the borrow check's "The error": one
  line of the paragraph about ties is not wrapped like its neighbours. The
  `.claude/plans/M5.4a.md` Decisions of steps 3 and 6 have a badly wrapped
  line (step 3, first bullet) and a `\n` split across two lines inside
  backticks, and the Decisions of step 6 say "as the interrupted run left it",
  which a later reader cannot place; the `Changes` list of step 2 still names
  the `comptime` positions that the Decisions say do not exist. (M5.4a)
- `docs/reference.md`: a reference to a slice "casts as the raw slice of its
  mutability does" (around line 2559) reads as if `&[T] as *mut [T]` were
  rejected, and the compiler accepts it; a few lines of the M5.4b text are
  broken or overlong (around lines 166, 287, 1832, 2279, 2349, 2881, 2893) and
  "the exception that is not one" (around line 2657) is cryptic. The
  `.claude/plans/M5.4b.md` Decisions of step 4 describe `number` as used "once
  for the length and once for the checksum" and the ui file's `copy` as taking
  a `&[u8]` (it takes a `&mut [u8]`); the plan's test bullet for
  `slice_borrows_conversion.ers` expects "converted to a slice here" for
  `held`, where the snapshot has "`buf` is borrowed here". (M5.4b)
- `docs/reference.md`, the `ty::move-out-of-place` row of the check tables
  (around line 7812) names `(*p).f`, `(*s)[i]` and `(*r).f` as places through
  a pointer or reference; the prose and the Decisions of M5.5 step 2 say that
  `r.f`, `r[i]` and a method call with a `self` receiver give the same error,
  and the row should list them. (M5.5, final review)
- `docs/reference.md`, "Shared statics": the sentence "The errors of
  peripherals follow those of statics for the same rule." is glued to a
  147-character line and would sit better next to the sentence on the other
  context's places it qualifies; "...and names no `static mut` and no
  peripheral), nor is a default handler..." overflows the wrap; the text
  before the `main.ers` example of "Peripherals in the rule" names the
  `external` handler, which the shortened block does not show. (M5.6, step 5)
- `docs/reference.md` (around line 5490, "Tests on both targets"): a line of 102
  characters in the paragraph that now names `board::print`; `CONTRIBUTING.md`
  (lines 88-89): the same edit left a short wrapped line. The
  `.claude/plans/M5.7.md` Decisions of step 4 give the counts of programs and
  definitions in one hard-to-follow sentence ("41 programs ... 43 definitions
  ... 55 definition lines removed, 13 rewritten as kept, 1 file deleted");
  split it into plain counts. ADR 0095's status line does not name P5, though
  the validator now rejects a raw pointer as the panic function's parameter;
  the change is the user's (see the report of M5.7). (M5.7, final review)
- `docs/roadmap.md` (the "After M5" entry, around lines 317-322): the sentence
  "A reference that is stored is what still holds them" is not true of the 3
  sites of `erebos_skip`: nothing is stored there, and it stays raw because C
  calls it and `slices.ers` tests the cast. The recount keeps M5.7's reading
  (reason 8: 19 sites, 45 lines in `tests/e2e/`) so the counts compare; step 9
  reads it as reason 1 (16 sites, 43 lines). Both are in the plan and the
  roadmap; which one the roadmap commits to is the user's. (M5.8, step 10)
- `.claude/plans/M5.8.md`: step 6's header says "no compiler code" though a
  `fix(analysis)` precedes it; step 9 calls `x` of `byte_strings.ers` a
  `-> *const [u8]` while it returns `*const [u8; 1]`; the 45 lines of step
  10's recount include `parse.ers:13`, a cast line with no site, so a reader
  who recounts lines by kind finds 44. (M5.8, final review)
- `docs/reference.md`: several lines of M5.9's text run past the 80 columns of
  the rest ("External functions" around line 327, "Statements and blocks",
  "What may be borrowed", "Slices behind references", the `sym COUNT` example,
  `bkpt 0xab`, `csrs mie`), as does the M5.9 status entry of
  `docs/roadmap.md`; the `ty::unsafe-required` row of "Diagnostics" reads as
  if the help about an `unsafe fn` body appeared at compile time too (it
  appears only in an `unsafe fn` body). (M5.9, step 10)
- `docs/roadmap.md` says "117 programs hold the 1004 operations" next to "118
  of 177 files": the difference is `panic_location/parse/digits.ers`, counted
  under its root; a parenthesis would say so. The plan of M5.9 (step 9)
  describes the count of `tests/e2e/` in prose; a short script would make it
  cheaper to repeat. (M5.9, step 9)
- ADR 0030 ("Erebos has no `unsafe`") and ADR 0117 (marking the dereference
  "deferred until it is clear what remains") are stale: neither is marked
  amended by 0119 and 0119's `Amends` does not list them. Whether to add
  "amended by 0119" to their status lines and the index is the user's.
  `.claude/agents/code-reviewer.md` has no item for ADR 0119's two review
  rules (now in `CONTRIBUTING.md`); that change is the user's too. (M5.9,
  final review)
- `docs/roadmap.md`, the M5.10 status bullet: "62 e2e programs use them" is
  not what the count measures; step 1 migrated 62 programs, 21 of which had
  a digit loop that did not recurse. The recount of step 4 (43 programs with
  a recursive digit printer) and the migrated 41 recursive ones do not
  reconcile in the plan or the roadmap, and step 1's Decisions count
  `structs`, `modules/uart` and `panic_location/fmt` unevenly. (M5.10, steps
  1, 4 and 5)
- ADR 0120, Context, keeps the text-search estimate ("about 70 definitions in
  more than 55 programs"); a pointer to the roadmap's recount would stop the
  two numbers clashing. ADR 0077's list of what the boards offer lacks
  `print_u32` and `print_u64`. Both are the user's to change (accepted ADRs).
  (M5.10, final review)
- `docs/roadmap.md`, the "M6.1 done" status entry has a stray sentence,
  "`Diagnostic` holds several notes.", to merge into the sentence that says
  where the code is, or drop. (M6.1, step 8)
- ADR 0128's conformance wording says `&mut` (a reference cannot be a type
  argument, ADR 0118; the tests use `*mut`) and, for `Up(Wrap(64))`, "one
  label" without the instance trailer that the compiler adds; loose wording of
  an accepted ADR, the user's to change. (M6.1, final review)
- ADR 0135, Context, lists "an array length" loosely among the expressions that
  exempt nothing from ADR 0120. ADR 0120, which ADR 0135 amends nothing of, says
  an array length written without the `comptime` keyword is compile-time only
  and one written with it is never exempt; the compiler follows ADR 0120 and
  `analysis_comptime_callee_recursion.ers` pins that. A wording question of an
  accepted ADR, the user's to change. (M6.2, step 16)
- ADR 0136, "What a `comptime` parameter's type reports", point 2, lists "a
  peripheral type by value" among the rules that apply to a computed type; the
  compiler does not report it through a type value (see the entry under Code).
  A note in the ADR or in its Consequences would keep a reader of the ADR alone
  from being misled; an accepted ADR, so the user's call. Several lines that
  M6.2-comptime-type-param added to `docs/reference.md` and to the plan's
  `Decisions` run to 81 or 82 columns. (M6.2-comptime-type-param)
- The plan of M6.4a, step 1, says in its `Changes` and `Tests` lines that the
  compiler's exit code 101 on a panic is tested; its `Decisions` say it is not
  (no program makes the compiler panic) and that the user accepted that. The two
  parts of the step disagree; the `Decisions` are what was built. (M6.4a, step 1,
  review)
- `docs/roadmap.md`, the M6.2 status entry: "the members nested 64 deep take about
  22 KB of stack a level in the debug build" has no "(settled in M6.4a)" as the
  other old statements have, though the limit it describes is gone and the
  compiler's stack is 256 MB. For a ring of 300 makers `eval::nesting-depth` is
  reported at the `struct` keyword of `M2`, not of `M1`, where "first by position"
  of ADR 0141 would give `M1`; `docs/reference.md` does not state it, and why the
  label falls there is not explained (the reference names the hub only).
  (M6.4a, step 6)
- ADR 0141 says that `comptime f(N + 1)` without end is one diagnostic "about
  `f(65)`", and the build reports `f(64)`; ADR 0142 says about 190 reports of
  `ty::instantiation-depth` before the change, and `docs/reference.md` says
  about 200 (no test pins the number). The ADRs are accepted, so the user's to
  amend. (M6.4a, final review)
- A coverage audit of the hardware the language describes and checks. For a
  real chip (the ESP32-C3 of `tests/svd/chips/` and one thumbv7m chip), list
  the facts a program needs: address, width and access of each register,
  reset values, interrupt numbers and priorities, memory regions, pins,
  clocks, DMA; mark each as declared once in the language, checked by the
  compiler, or left to the programmer. The roadmap lists known gaps (the MPU
  or PMP against the memory map, a static in a named region, reading the
  memory map from code, priorities, effects, a bound on execution time),
  but nothing lists the gaps nobody has named. Best done before the language
  is declared stable, since a gap found afterwards reopens it. It needs the
  sections of `docs/reference.md` on memory maps, devices and interrupts
  read in full. (M6.4a, usage review)
- `docs/reference.md`, "Where a linear value may not be held", on which place
  takes `ty::linear-array` when one is in a branch of an `if comptime`: "those
  of the structs come first" may be read to include made structs, which are
  ordered with the function that makes them, and "those of the constants,
  statics, `comptime` blocks and enums, each of these in the order of the
  source" as one group in source order, where the constants come first, then
  the statics, the blocks and the enums, each group in source order. The order
  is what the compiler does; no ADR asks for it, so the text could instead say
  only that the place does not depend on the order of checking. (M6.4b)
- `.claude/plans/M6.4b.md`, the Decisions of step 6, "Tests": the case of a
  failed condition "in the only instance that leaves a branch unchecked" does
  not describe `one_not_taken`, whose other instance also leaves a branch
  unchecked. The header of the `.ers` file is right. (M6.4b)
- `docs/reference.md`, "Depth, number and chain of instances", says that a
  signature and the instance of the same call never hold the same call. A type
  that a query computes is computed by both, so both hold the calls written in
  it. (M6.5)
- A Decision of step 3 in `.claude/plans/M6.5.md` says that a `where` with no
  requirement gives one report for each function. A block requirement without
  parentheses, followed by the body, gives a second one at the second `{`.
  (M6.5)
