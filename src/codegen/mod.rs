//! MIR -> LLVM IR -> object file, through inkwell (ADR 0005).

mod abi;
mod asm;
mod diagnostics;
mod vectors;

use std::collections::HashMap;
use std::path::Path;

use inkwell::AddressSpace;
use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::basic_block::BasicBlock as LlvmBlock;
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::{Linkage, Module};
use inkwell::passes::PassBuilderOptions;
use inkwell::targets::{
    CodeModel, FileType, InitializationConfig, RelocMode, Target as LlvmTarget, TargetMachine,
    TargetTriple,
};
use inkwell::types::{
    AnyType, BasicMetadataTypeEnum, BasicType, BasicTypeEnum, IntType, StructType,
};
use inkwell::values::{
    BasicMetadataValueEnum, BasicValue, BasicValueEnum, FunctionValue, GlobalValue, IntValue,
    PointerValue, ValueKind,
};
use inkwell::{IntPredicate, OptimizationLevel};

use crate::diag::Diagnostic;
use crate::mir::{
    BinOp, Body, Const, IntTy, Local, Mir, Operand, PanicInfoAt, Place, PlaceElem, Ptr, Relocation,
    Rvalue, Statement, Terminator, Ty, UnOp,
};
use crate::target::{Arch, Target};
use abi::{Cast, FnAbi, PassMode};
use diagnostics::Collector;

/// How much LLVM optimizes. Without optimization, locals are still promoted
/// to registers (`mem2reg`), which keeps the IR readable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OptLevel {
    #[default]
    None,
    /// LLVM's `-O2` pipeline.
    Speed,
}

impl OptLevel {
    fn passes(self) -> &'static str {
        match self {
            OptLevel::None => "mem2reg",
            OptLevel::Speed => "default<O2>",
        }
    }

    fn backend(self) -> OptimizationLevel {
        match self {
            OptLevel::None => OptimizationLevel::None,
            OptLevel::Speed => OptimizationLevel::Default,
        }
    }
}

/// An error of code generation that has no `asm` expression to blame: LLVM
/// could not do what it was asked.
fn llvm_error(message: impl Into<String>) -> Vec<Diagnostic> {
    vec![Diagnostic::error("codegen::llvm", message)]
}

/// The textual LLVM IR, for `--emit=llvm-ir`. Every error LLVM reports on the
/// way is a diagnostic (ADR 0082).
pub fn emit_llvm_ir(mir: &Mir, target: &Target, opt: OptLevel) -> Result<String, Vec<Diagnostic>> {
    let machine = target_machine(target, opt).map_err(llvm_error)?;
    // Declared before the context: LLVM calls the handler until the context
    // is dropped (ADR 0082).
    let collector = Collector::default();
    let context = Context::create();
    collector.install(&context);
    let module = lower(&context, mir, target, &machine, opt);
    let text = module.print_to_string().to_string();
    let errors = collector.take();
    if errors.is_empty() {
        return Ok(text);
    }
    Err(asm::diagnose(errors, mir, &machine, target.arch))
}

/// What code generation measured of an object: the frames (ADR 0123), as
/// plain numbers, for the stack bound.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frames {
    /// The frame of each body, in bytes, indexed by the body's id. A body
    /// with no frame, one that LLVM inlined everywhere and removed, a body
    /// run only at compile time and an `extern fn` have 0.
    pub bodies: Vec<u64>,
    /// The largest frame among the default handlers (ADR 0085), which MIR
    /// does not show; 0 without any.
    pub default_handlers: u64,
}

/// Writes the object file at `path` and returns its frames. A build whose
/// LLVM reported an error fails, and its object is discarded, even when LLVM
/// went on to write one (ADR 0082); an error of the assembler is
/// `codegen::asm` (ADR 0079).
pub fn emit_object(
    mir: &Mir,
    target: &Target,
    opt: OptLevel,
    path: &Path,
) -> Result<Frames, Vec<Diagnostic>> {
    compile(mir, target, opt, Some(path))
}

/// Compiles the object in memory and returns its frames, for `--emit=stack`
/// (ADR 0123): what `emit_object` returns, without a file.
pub fn emit_frames(mir: &Mir, target: &Target, opt: OptLevel) -> Result<Frames, Vec<Diagnostic>> {
    compile(mir, target, opt, None)
}

/// Compiles an object, to the file `path` or to memory, with LLVM reporting
/// the frame of every function it defines (ADR 0123).
fn compile(
    mir: &Mir,
    target: &Target,
    opt: OptLevel,
    path: Option<&Path>,
) -> Result<Frames, Vec<Diagnostic>> {
    let machine = target_machine(target, opt).map_err(llvm_error)?;
    let collector = Collector::default();
    let context = Context::create();
    collector.install(&context);
    let module = lower(&context, mir, target, &machine, opt);
    ask_for_frames(&context, &module);
    let written = match path {
        Some(path) => machine
            .write_to_file(&module, FileType::Object, path)
            .map_err(|e| format!("cannot write `{}`: {e}", path.display())),
        None => machine
            .write_to_memory_buffer(&module, FileType::Object)
            .map(drop)
            .map_err(|e| format!("cannot generate the object: {e}")),
    };
    let errors = collector.take();
    let reported = collector.take_frames();
    let mut failures = if errors.is_empty() {
        Vec::new()
    } else {
        asm::diagnose(errors, mir, &machine, target.arch)
    };
    if let Err(message) = written {
        failures.extend(llvm_error(message));
    }
    // The frames of an object that failed say nothing worth checking.
    if failures.is_empty() {
        match frames_of(mir, reported) {
            Ok(frames) => return Ok(frames),
            Err(found) => failures = found,
        }
    }
    if let Some(path) = path {
        asm::discard(path);
    }
    Err(failures)
}

/// Sets `"warn-stack-size"="0"` on every function the module defines, so that
/// LLVM reports each frame to the diagnostic handler (ADR 0123). It runs
/// after the passes, so that it also reaches a function they made, which
/// `frames_of` then refuses; the IR of `--emit=llvm-ir` does not have it.
fn ask_for_frames(context: &Context, module: &Module) {
    let attribute = context.create_string_attribute("warn-stack-size", "0");
    for function in module.get_functions() {
        if function.count_basic_blocks() > 0 {
            function.add_attribute(AttributeLoc::Function, attribute);
        }
    }
}

/// The frames the warnings `reported` give, as `(function, bytes)`: each to
/// the body or the default handler it names (ADR 0123). A name that is
/// neither is a function LLVM made, which the bound cannot place, and an
/// error.
fn frames_of(mir: &Mir, reported: Vec<(String, u64)>) -> Result<Frames, Vec<Diagnostic>> {
    let bodies: HashMap<&str, usize> = mir
        .bodies()
        .filter(|(_, body)| !body.comptime)
        .map(|(id, body)| (body.name.as_str(), id.0 as usize))
        .collect();
    let defaults = vectors::symbols(mir);
    let mut frames = Frames {
        bodies: vec![0; mir.bodies().count()],
        default_handlers: 0,
    };
    let mut unknown: Vec<Diagnostic> = Vec::new();
    for (name, bytes) in reported {
        if let Some(&body) = bodies.get(name.as_str()) {
            if let Some(frame) = frames.bodies.get_mut(body) {
                *frame = (*frame).max(bytes);
            }
        } else if defaults.contains(&name.as_str()) {
            frames.default_handlers = frames.default_handlers.max(bytes);
        } else {
            unknown.extend(llvm_error(format!(
                "LLVM made the function `{name}`, which the stack bound does not know"
            )));
        }
    }
    if unknown.is_empty() {
        Ok(frames)
    } else {
        Err(unknown)
    }
}

fn target_machine(target: &Target, opt: OptLevel) -> Result<TargetMachine, String> {
    match target.arch {
        Arch::Riscv32 => LlvmTarget::initialize_riscv(&InitializationConfig::default()),
        Arch::Armv7m => LlvmTarget::initialize_arm(&InitializationConfig::default()),
    }
    let triple = TargetTriple::create(target.llvm_triple);
    let llvm_target = LlvmTarget::from_triple(&triple).map_err(|e| e.to_string())?;
    llvm_target
        .create_target_machine(
            &triple,
            target.llvm_cpu,
            target.llvm_features,
            opt.backend(),
            // Bare metal: code runs at its link address.
            RelocMode::Static,
            CodeModel::Small,
        )
        .ok_or_else(|| format!("LLVM cannot create a machine for `{}`", target.llvm_triple))
}

fn lower<'ctx>(
    context: &'ctx Context,
    mir: &Mir,
    target: &Target,
    machine: &TargetMachine,
    opt: OptLevel,
) -> Module<'ctx> {
    let module = context.create_module("erebos");
    module.set_triple(&machine.get_triple());
    module.set_data_layout(&machine.get_target_data().get_data_layout());

    // Declare everything first so bodies can refer to any function.
    let abis: Vec<FnAbi> = (mir.bodies())
        .map(|(_, body)| FnAbi::of(target.arch, body))
        .collect();
    // Bodies run at compile time are not part of the program (ADR 0029).
    let fns: Vec<Option<FunctionValue>> = mir
        .bodies()
        .zip(&abis)
        .map(|((_, body), abi)| (!body.comptime).then(|| declare(context, &module, body, abi)))
        .collect();
    // One copy of the panic function exists, with one guard and one frame
    // (ADR 0121).
    if let Some(panic) = fns[mir.panic.0 as usize] {
        add_attribute(context, panic, AttributeLoc::Function, "noinline");
    }
    // Statics keep their names: they are declared before the private data,
    // and come before the byte strings in `mir.statics`; LLVM renames
    // those instead if a name is taken (ADR 0030). Initial values may
    // point at each other, so they are set once all exist.
    let globals: Vec<GlobalValue> = mir
        .statics
        .iter()
        .map(|s| static_global(context, &module, s))
        .collect();
    let statics: Vec<PointerValue> = globals.iter().map(|g| g.as_pointer_value()).collect();
    for (s, global) in mir.statics.iter().zip(&globals) {
        // An `extern static` stays a declaration for the linker to resolve.
        if s.def.def().external {
            continue;
        }
        global.set_initializer(&initial_value(context, &s.bytes, &s.relocations, &statics));
    }
    let data: Vec<PointerValue> = mir
        .data
        .iter()
        .enumerate()
        .map(|(i, data)| const_data(context, &module, i, data, &statics))
        .collect();
    let shared = Shared {
        fns: &fns,
        abis: &abis,
        data: &data,
        statics: &statics,
        panic: mir.panic.0 as usize,
        module: &module,
        div64: target.div64,
        mir,
        arch: target.arch,
    };
    for (((_, body), function), abi) in mir.bodies().zip(&fns).zip(&abis) {
        // An `extern fn` stays a declaration for the linker to resolve.
        if let Some(function) = function
            && !body.external
        {
            FnCodegen::new(context, body, abi, *function, &shared).define();
        }
    }

    // The table's words name the handlers and the default handlers, which
    // only the hardware reaches (ADR 0085).
    let defaults = vectors::lower(context, &module, mir, target.arch, &fns, &data);
    asm::keep_symbols(context, &module, mir, &fns, &statics, &defaults);

    // The reset entry is `core`'s `_start`, alone in the section the linker
    // script places at the code's origin (ADR 0083, 0057). A dump leaves
    // `core` out, and with it `_start`.
    if let Some(reset) = mir.reset
        && let Some(function) = fns[reset.0 as usize]
    {
        function.set_section(Some(RESET_SECTION));
    }

    if let Err(e) = module.verify() {
        panic!("codegen produced invalid LLVM IR: {}", e.to_string());
    }
    // Locals start as stack slots; every level promotes them to registers.
    module
        .run_passes(opt.passes(), machine, PassBuilderOptions::create())
        .expect("the pass pipelines are valid");
    module
}

/// The flag the panic function's guard reads and sets (ADR 0121). Names that
/// start with `__` belong to the compiler and `core` (ADR 0020).
const PANICKING: &str = "__erebos_panicking";

fn int_type(context: &Context, int: IntTy) -> IntType<'_> {
    match int.bits() {
        8 => context.i8_type(),
        16 => context.i16_type(),
        32 => context.i32_type(),
        64 => context.i64_type(),
        bits => unreachable!("no {bits}-bit integer type"),
    }
}

/// The LLVM type of a MIR value, as held in registers; `()` and `!` have no
/// representation, and aggregates live only in memory.
fn basic_type(context: &Context, ty: Ty) -> Option<BasicTypeEnum<'_>> {
    match ty {
        Ty::Bool => Some(context.bool_type().into()),
        Ty::Int(int) => Some(int_type(context, int).into()),
        // A slice is an aggregate (ADR 0031), and so is a reference to one
        // (ADR 0109).
        Ty::Ptr(_) | Ty::Ref(_) if ty.slice_elem().is_some() => None,
        // A reference is a thin pointer (ADR 0105, 0107).
        Ty::Ptr(_) | Ty::Ref(_) => Some(context.ptr_type(AddressSpace::default()).into()),
        Ty::Unit
        | Ty::Never
        | Ty::Array(..)
        | Ty::Slice(_)
        | Ty::Struct(_)
        | Ty::Enum(_)
        | Ty::Peripheral(_)
        // Code generation never meets a type (ADR 0125).
        | Ty::Type => None,
    }
}

/// The LLVM type of a slice: its address and its length, as the C struct
/// `struct { const T *ptr; size_t len; }` (ADR 0031).
fn slice_type(context: &Context) -> StructType<'_> {
    let ptr = context.ptr_type(AddressSpace::default()).into();
    let len = int_type(context, IntTy::Usize).into();
    context.struct_type(&[ptr, len], false)
}

/// The LLVM type of a MIR value in memory. A `bool` occupies a byte
/// (ADR 0022), unlike in registers.
fn memory_type(context: &Context, ty: Ty) -> Option<BasicTypeEnum<'_>> {
    match ty {
        Ty::Bool => Some(context.i8_type().into()),
        Ty::Array(elem, len) => {
            let len = u32::try_from(len).expect("the type checker limits sizes");
            Some(element_type(context, *elem).array_type(len).into())
        }
        Ty::Ptr(_) | Ty::Ref(_) if ty.slice_elem().is_some() => Some(slice_type(context).into()),
        // Bytes laid out by MIR (ADR 0022, 0039); fields, tags and payload
        // values are reached by offset.
        Ty::Struct(_) | Ty::Enum(_) => {
            let size = u32::try_from(ty.layout().size).expect("the type checker limits sizes");
            Some(context.i8_type().array_type(size).into())
        }
        _ => basic_type(context, ty),
    }
}

/// Where the length of the place of type `[T]` that a slice at `address`
/// points to is, if `pointee` is one (ADR 0109).
fn length_through(address: Address<'_>, pointee: Ty) -> Option<Length<'_>> {
    matches!(pointee, Ty::Slice(_)).then_some(Length::Stored {
        slice: address.ptr,
        volatile: address.volatile,
    })
}

/// The type whose size is the distance between consecutive elements of
/// type `ty` in memory.
fn element_type(context: &Context, ty: Ty) -> BasicTypeEnum<'_> {
    memory_type(context, ty).unwrap_or_else(|| context.i8_type().array_type(0).into())
}

/// A static (ADR 0030): a global named by it, visible to the linker, for
/// its initial value, which is set later; a `static` is constant, so that
/// LLVM may use its value instead of reading it. A byte string (ADR 0031)
/// is a private constant instead.
fn static_global<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    s: &crate::mir::Static,
) -> GlobalValue<'ctx> {
    let def = s.def.def();
    // Private and of no address that matters, so that identical byte
    // strings may be merged (ADR 0031).
    if def.byte_string.is_some() {
        let ty = initial_type(context, &s.bytes, &s.relocations);
        let global = module.add_global(ty, None, "bytes");
        global.set_constant(true);
        global.set_linkage(Linkage::Private);
        global.set_unnamed_addr(true);
        global.set_alignment(1);
        return global;
    }
    let ty = if def.external {
        let size = u32::try_from(def.ty.layout().size).expect("the type checker limits sizes");
        context.i8_type().array_type(size).into()
    } else {
        initial_type(context, &s.bytes, &s.relocations)
    };
    let global = module.add_global(ty, None, &def.name);
    global.set_constant(!def.mutable);
    global.set_linkage(Linkage::External);
    global.set_alignment(u32::try_from(s.align).expect("alignments are small"));
    global
}

/// Read-only data computed at compile time (ADR 0029), as a private
/// constant.
fn const_data<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    index: usize,
    data: &crate::mir::ConstData,
    statics: &[PointerValue<'ctx>],
) -> PointerValue<'ctx> {
    let initial = initial_value(context, &data.bytes, &data.relocations, statics);
    let global = module.add_global(initial.get_type(), None, &format!("data{index}"));
    global.set_initializer(&initial);
    global.set_constant(true);
    global.set_linkage(Linkage::Private);
    global.set_unnamed_addr(true);
    global.set_alignment(u32::try_from(data.align).expect("alignments are small"));
    global.as_pointer_value()
}

/// A run of bytes, or a pointer into a static, in an initial value.
enum Piece<'a> {
    Bytes(&'a [u8]),
    Pointer(Relocation),
}

/// The pieces of an initial value, in order: the bytes between its
/// pointers into statics, and the pointers (ADR 0030).
fn pieces<'a>(bytes: &'a [u8], relocations: &[Relocation]) -> Vec<Piece<'a>> {
    let mut pieces = Vec::new();
    let mut at = 0;
    for relocation in relocations {
        let start = relocation.offset as usize;
        assert!(
            start >= at && start + crate::target::POINTER_BYTES as usize <= bytes.len(),
            "relocations are sorted, apart and inside their value"
        );
        if start > at {
            pieces.push(Piece::Bytes(&bytes[at..start]));
        }
        pieces.push(Piece::Pointer(*relocation));
        at = start + crate::target::POINTER_BYTES as usize;
    }
    if at < bytes.len() || pieces.is_empty() {
        pieces.push(Piece::Bytes(&bytes[at..]));
    }
    pieces
}

/// The LLVM type of an initial value: an array of bytes, or a packed
/// struct of byte arrays and pointers when it holds pointers into statics.
fn initial_type<'ctx>(
    context: &'ctx Context,
    bytes: &[u8],
    relocations: &[Relocation],
) -> BasicTypeEnum<'ctx> {
    if relocations.is_empty() {
        return context.i8_type().array_type(bytes.len() as u32).into();
    }
    let fields: Vec<BasicTypeEnum> = pieces(bytes, relocations)
        .iter()
        .map(|piece| match piece {
            Piece::Bytes(run) => context.i8_type().array_type(run.len() as u32).into(),
            Piece::Pointer(_) => context.ptr_type(AddressSpace::default()).into(),
        })
        .collect();
    context.struct_type(&fields, true).into()
}

/// An initial value, of the type `initial_type` gives: its bytes, with the
/// address of each static it points into, plus the offset, for the linker
/// to fill in (ADR 0030).
fn initial_value<'ctx>(
    context: &'ctx Context,
    bytes: &[u8],
    relocations: &[Relocation],
    statics: &[PointerValue<'ctx>],
) -> BasicValueEnum<'ctx> {
    if relocations.is_empty() {
        return context.const_string(bytes, false).into();
    }
    let fields: Vec<BasicValueEnum> = pieces(bytes, relocations)
        .iter()
        .map(|piece| match piece {
            Piece::Bytes(run) => context.const_string(run, false).into(),
            Piece::Pointer(relocation) => {
                let target = statics[relocation.target.0 as usize];
                if relocation.addend == 0 {
                    return target.into();
                }
                let offset = context
                    .i32_type()
                    .const_int(u64::from(relocation.addend), false);
                // The linker adds the offset to the address.
                unsafe { target.const_gep(context.i8_type(), &[offset]) }.into()
            }
        })
        .collect();
    context.const_struct(&fields, true).into()
}

/// The LLVM type of an aggregate held in registers (ADR 0025, 0075).
fn cast_type(context: &Context, cast: Cast) -> BasicTypeEnum<'_> {
    match cast {
        Cast::Byte => context.i8_type().into(),
        Cast::Half => context.i16_type().into(),
        Cast::Word => context.i32_type().into(),
        Cast::Long => context.i64_type().into(),
        Cast::Words(len) => context.i32_type().array_type(len).into(),
        Cast::Longs(len) => context.i64_type().array_type(len).into(),
    }
}

/// The LLVM type that carries a value of type `ty` passed as `mode`.
fn abi_type(context: &Context, ty: Ty, mode: PassMode) -> Option<BasicTypeEnum<'_>> {
    match mode {
        PassMode::Ignore => None,
        PassMode::Direct => basic_type(context, ty),
        PassMode::Cast(cast) => Some(cast_type(context, cast)),
        PassMode::Indirect | PassMode::ByVal { .. } => {
            Some(context.ptr_type(AddressSpace::default()).into())
        }
    }
}

/// The attributes of a pointer to an aggregate `ty` that the ABI gives a
/// meaning: `kind`, `sret` or `byval`, which names the memory type, and its
/// alignment.
fn pointee_attributes(context: &Context, kind: &str, ty: Ty, align: u64) -> [Attribute; 2] {
    let memory = memory_type(context, ty).expect("aggregates live in memory");
    let kind = context.create_type_attribute(
        Attribute::get_named_enum_kind_id(kind),
        memory.as_any_type_enum(),
    );
    let align = context.create_enum_attribute(Attribute::get_named_enum_kind_id("align"), align);
    [kind, align]
}

/// Marks the hidden pointer to a returned aggregate, as clang does.
fn sret_attributes(context: &Context, ty: Ty) -> [Attribute; 2] {
    pointee_attributes(context, "sret", ty, ty.layout().align)
}

/// Marks an argument the callee receives as its own copy, as clang does: the
/// type it copies and the alignment of the copy in the argument area. The
/// call site repeats them, for the backend lowers the call by them.
fn byval_attributes(context: &Context, ty: Ty, align: u32) -> [Attribute; 2] {
    pointee_attributes(context, "byval", ty, u64::from(align))
}

fn declare<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    body: &Body,
    abi: &FnAbi,
) -> FunctionValue<'ctx> {
    let ptr = context.ptr_type(AddressSpace::default());
    let mut params: Vec<BasicMetadataTypeEnum> = Vec::new();
    if abi.ret_mode == PassMode::Indirect {
        params.push(ptr.into());
    }
    params.extend(
        abi.params
            .iter()
            .filter_map(|&(ty, mode)| abi_type(context, ty, mode))
            .map(BasicMetadataTypeEnum::from),
    );
    let fn_type = match abi_type(context, abi.ret, abi.ret_mode) {
        Some(_) if abi.ret_mode == PassMode::Indirect => {
            context.void_type().fn_type(&params, false)
        }
        Some(ty) => ty.fn_type(&params, false),
        // Both `()` and `!` return nothing; `!` additionally never returns.
        None => context.void_type().fn_type(&params, false),
    };
    let function = module.add_function(&body.name, fn_type, None);
    if abi.ret_mode == PassMode::Indirect {
        for attribute in sret_attributes(context, abi.ret) {
            function.add_attribute(AttributeLoc::Param(0), attribute);
        }
    }

    // There is no unwinding on bare metal (ADR 0002).
    add_attribute(context, function, AttributeLoc::Function, "nounwind");
    // What clang's `-fno-builtin` sets. LLVM replaces copy and fill loops
    // with calls to `memcpy` and `memset`; it spares functions with those
    // two names, but relying on that heuristic for the whole runtime would
    // leave the others free to call into themselves.
    if body.runtime {
        function.add_attribute(
            AttributeLoc::Function,
            context.create_string_attribute("no-builtins", ""),
        );
    }
    // Address 0 is an ordinary address on bare metal (ADR 0019); without
    // this, LLVM treats accesses to it as undefined and may delete them.
    add_attribute(
        context,
        function,
        AttributeLoc::Function,
        "null_pointer_is_valid",
    );
    if body.ret == Ty::Never {
        add_attribute(context, function, AttributeLoc::Function, "noreturn");
    }
    // No code of the compiler's, and nothing to inline (ADR 0079): the body
    // is the template and `unreachable`.
    if body.naked {
        add_attribute(context, function, AttributeLoc::Function, "naked");
        add_attribute(context, function, AttributeLoc::Function, "noinline");
    }
    // The function's first instruction is at a multiple of it (ADR 0087);
    // LLVM may align further, never less.
    if let Some(align) = body.align {
        function
            .as_global_value()
            .set_alignment(u32::try_from(align).expect("alignments are small"));
    }
    // The C ABI (ADR 0006) widens narrow integers to a full register; LLVM
    // needs to be told how, as clang does.
    for (i, &(ty, mode)) in abi.params.iter().enumerate() {
        let Some(index) = abi.llvm_param(i) else {
            continue;
        };
        if let Some(ext) = extension(ty) {
            add_attribute(context, function, AttributeLoc::Param(index), ext);
        }
        if let PassMode::ByVal { align } = mode {
            for attribute in byval_attributes(context, ty, align) {
                function.add_attribute(AttributeLoc::Param(index), attribute);
            }
        }
    }
    if let Some(ext) = extension(body.ret) {
        add_attribute(context, function, AttributeLoc::Return, ext);
    }
    function
}

/// How the C ABI extends a value narrower than a register: the same on both
/// targets (ADR 0074).
fn extension(ty: Ty) -> Option<&'static str> {
    match ty {
        Ty::Bool => Some("zeroext"),
        Ty::Int(int) if int.bits() < 32 && int.is_signed() => Some("signext"),
        Ty::Int(int) if int.bits() < 32 => Some("zeroext"),
        _ => None,
    }
}

fn add_attribute(context: &Context, function: FunctionValue, loc: AttributeLoc, name: &str) {
    let kind = Attribute::get_named_enum_kind_id(name);
    function.add_attribute(loc, context.create_enum_attribute(kind, 0));
}

/// Where a place is in memory, and how it may be accessed.
#[derive(Clone, Copy)]
struct Address<'ctx> {
    ptr: PointerValue<'ctx>,
    /// The last pointer on the path to the place is volatile (ADR 0023),
    /// or the place is a register (ADR 0058).
    volatile: bool,
    /// The path from that pointer goes through a field of a `#[packed]`
    /// struct, so the place may be misaligned (ADR 0022).
    misaligned: bool,
    /// For a place of type `[T]`: its length (ADR 0109).
    len: Option<Length<'ctx>>,
}

/// The length of a place of type `[T]`.
#[derive(Clone, Copy)]
enum Length<'ctx> {
    /// The slice the place was reached through: the length is the second part
    /// of the slice at `slice`.
    Stored {
        slice: PointerValue<'ctx>,
        volatile: bool,
    },
    /// The bounds of a `ConstSubslice`.
    Known(u64),
    /// The bounds of a `Subslice`, in locals: `to - from` once the length is
    /// needed.
    Between { from: Local, to: Local },
}

impl Address<'_> {
    /// The alignment to promise LLVM for an access of type `ty`.
    fn align(self, ty: Ty) -> u32 {
        let align = if self.misaligned {
            1
        } else {
            ty.layout().align
        };
        u32::try_from(align).expect("alignments are small")
    }
}

/// Lowers one MIR body. Every local with a representation gets a stack
/// slot; values of type `()` and `!` are skipped.
struct FnCodegen<'a, 'ctx> {
    context: &'ctx Context,
    body: &'a Body,
    abi: &'a FnAbi,
    function: FunctionValue<'ctx>,
    /// Every function of the module and how it is called, indexed by body
    /// id.
    fns: &'a [Option<FunctionValue<'ctx>>],
    abis: &'a [FnAbi],
    /// Read-only data computed at compile time, by id.
    data: &'a [PointerValue<'ctx>],
    /// The global of each static, by id.
    statics: &'a [PointerValue<'ctx>],
    /// The panic function, which failed checks call (ADR 0014).
    panic: usize,
    /// The module, where the 64-bit division functions are found when the
    /// target needs them (ADR 0076).
    module: &'a Module<'ctx>,
    /// Whether LLVM's 64-bit division may be emitted (ADR 0076).
    div64: bool,
    /// The program, where the names of the symbols `asm` expressions use are
    /// found (ADR 0079), and the architecture it is built for.
    mir: &'a Mir,
    arch: Arch,
    builder: Builder<'ctx>,
    blocks: Vec<LlvmBlock<'ctx>>,
    slots: Vec<Option<PointerValue<'ctx>>>,
    /// Locals whose address is taken, so that their slot is memory others
    /// can access, in the memory representation (ADR 0022).
    in_memory: Vec<bool>,
}

/// What every function of the module refers to.
#[derive(Clone, Copy)]
struct Shared<'a, 'ctx> {
    /// Every function and how it is called, by body id; bodies run at
    /// compile time have no function.
    fns: &'a [Option<FunctionValue<'ctx>>],
    abis: &'a [FnAbi],
    /// Read-only data computed at compile time, by id.
    data: &'a [PointerValue<'ctx>],
    /// The global of each static, by id.
    statics: &'a [PointerValue<'ctx>],
    /// The panic function, which failed checks call (ADR 0014).
    panic: usize,
    module: &'a Module<'ctx>,
    div64: bool,
    mir: &'a Mir,
    arch: Arch,
}

impl<'a, 'ctx> FnCodegen<'a, 'ctx> {
    fn new(
        context: &'ctx Context,
        body: &'a Body,
        abi: &'a FnAbi,
        function: FunctionValue<'ctx>,
        shared: &Shared<'a, 'ctx>,
    ) -> Self {
        let Shared {
            fns,
            abis,
            data,
            statics,
            panic,
            module,
            div64,
            mir,
            arch,
        } = *shared;
        let blocks = body
            .blocks()
            .map(|(bb, _)| context.append_basic_block(function, &bb.to_string()))
            .collect();
        let mut in_memory = vec![false; body.locals.len()];
        for (_, data) in body.blocks() {
            for statement in &data.statements {
                if let Statement::Assign(
                    _,
                    Rvalue::AddressOf { place, .. } | Rvalue::Ref { place, .. },
                ) = statement
                {
                    in_memory[place.local.0 as usize] = true;
                }
            }
        }
        FnCodegen {
            context,
            body,
            abi,
            function,
            fns,
            abis,
            data,
            statics,
            panic,
            module,
            div64,
            mir,
            arch,
            builder: context.create_builder(),
            blocks,
            slots: Vec::new(),
            in_memory,
        }
    }

    fn define(mut self) {
        // A naked function has no frame: its body is the `asm` terminator,
        // which names no local, and its parameters stay in the registers the
        // C ABI put them in (ADR 0079).
        if self.body.naked {
            self.builder.position_at_end(self.blocks[0]);
            self.slots = vec![None; self.body.locals.len()];
            for (bb, data) in self.body.blocks() {
                self.builder.position_at_end(self.blocks[bb.0 as usize]);
                self.terminator(data.terminator);
            }
            return;
        }
        // Stack slots go first in the start block, which nothing jumps to.
        // The panic function's start block is the guard's (ADR 0121): its
        // slots stay in the block LLVM promotes them from, and the body's
        // first block comes after the guard.
        let guarded = self.function == self.function(self.panic);
        let start = if guarded {
            self.context.prepend_basic_block(self.blocks[0], "guard")
        } else {
            self.blocks[0]
        };
        self.builder.position_at_end(start);
        self.slots = self
            .body
            .locals()
            .map(|(local, _)| {
                // An aggregate passed in memory already has a place: the
                // caller's copy, or the memory it returns into (ADR 0025).
                if let Some(pointer) = self.memory_param(local) {
                    return Some(pointer);
                }
                // Bound to read-only data, which is its memory.
                if let Some(data) = self.body.locals[local.0 as usize].constant {
                    return Some(self.data[data.0 as usize]);
                }
                self.representation(Place::local(local)).map(|ty| {
                    let slot = self
                        .builder
                        .build_alloca(ty, &local.to_string())
                        .expect("builder is positioned");
                    // A struct is an array of bytes to LLVM, which would
                    // otherwise align it to 1.
                    let align = self.body.local_ty(local).layout().align;
                    slot.as_instruction_value()
                        .expect("an alloca is an instruction")
                        .set_alignment(u32::try_from(align).expect("alignments are small"))
                        .expect("the alignment is a power of two");
                    slot
                })
            })
            .collect();
        // Parameters in registers get their slots `_1..`.
        for (i, &(ty, mode)) in self.abi.params.iter().enumerate() {
            let place = Place::local(Local(i as u32 + 1));
            let Some(index) = self.abi.llvm_param(i) else {
                continue;
            };
            let value = self
                .function
                .get_nth_param(index)
                .expect("declared with this many parameters");
            match mode {
                PassMode::Direct => self.write(place, value),
                PassMode::Cast(_) => self.store_cast(value, self.address(place), ty),
                // The argument area's copy is aligned to less than the
                // type: the parameter lives in a slot of its own.
                PassMode::ByVal { align } if self.byval_is_copied(ty, align) => {
                    let to = self.address(place);
                    let from = value.into_pointer_value();
                    self.copy_bytes(to.ptr, to.align(ty), from, align, ty.layout().size);
                }
                PassMode::Ignore | PassMode::Indirect | PassMode::ByVal { .. } => {}
            }
        }
        if guarded {
            self.guard(start);
        }

        for (bb, data) in self.body.blocks() {
            self.builder.position_at_end(self.blocks[bb.0 as usize]);
            for statement in &data.statements {
                self.statement(statement);
            }
            self.terminator(data.terminator);
        }
    }

    /// The guard that ends the start block `start` of the panic function
    /// (ADR 0121): it reads the flag `__erebos_panicking`, and the function
    /// spins when it is set; otherwise it sets the flag and the body runs.
    /// The accesses are volatile, so that a handler that preempts the panic
    /// function sees the flag set; the spin is a block that branches to
    /// itself, which stays because no Erebos function has `mustprogress`.
    fn guard(&self, start: LlvmBlock<'ctx>) {
        let byte = self.context.i8_type();
        // In `.bss` (zero-initialized) and private to the object.
        let flag = self.module.add_global(byte, None, PANICKING);
        flag.set_linkage(Linkage::Internal);
        flag.set_initializer(&byte.const_zero());
        flag.set_alignment(1);
        let spin = self.context.insert_basic_block_after(start, "spin");
        let first = self.context.insert_basic_block_after(spin, "first");

        let set = self
            .builder
            .build_load(byte, flag.as_pointer_value(), "panicking")
            .expect("builder is positioned");
        let load = set.as_instruction_value().expect("loads are instructions");
        load.set_volatile(true).expect("loads can be volatile");
        load.set_alignment(1).expect("loads have an alignment");
        let panicking = self
            .builder
            .build_int_compare(
                IntPredicate::NE,
                set.into_int_value(),
                byte.const_zero(),
                "second",
            )
            .expect("builder is positioned");
        self.builder
            .build_conditional_branch(panicking, spin, first)
            .expect("builder is positioned");

        self.builder.position_at_end(spin);
        self.builder
            .build_unconditional_branch(spin)
            .expect("builder is positioned");

        self.builder.position_at_end(first);
        let store = self
            .builder
            .build_store(flag.as_pointer_value(), byte.const_int(1, false))
            .expect("builder is positioned");
        store.set_volatile(true).expect("stores can be volatile");
        store.set_alignment(1).expect("stores have an alignment");
        self.builder
            .build_unconditional_branch(self.blocks[0])
            .expect("builder is positioned");
    }

    /// A function of the program; only those run at compile time have no
    /// code, and nothing at run time calls them.
    fn function(&self, body: usize) -> FunctionValue<'ctx> {
        self.fns[body].expect("the program calls only functions of the program")
    }

    /// Whether a `byval` argument of type `ty`, whose copy is aligned to
    /// `align` bytes, is copied again into a slot with the alignment of the
    /// type: the argument area aligns to 4 or 8 at most (ADR 0075), and a
    /// `#[align(N)]` type may need more.
    fn byval_is_copied(&self, ty: Ty, align: u32) -> bool {
        ty.layout().align > u64::from(align)
    }

    /// The LLVM parameter that is the memory of `local`: a parameter
    /// passed indirectly or by copy, or the return place when the result is
    /// indirect.
    fn memory_param(&self, local: Local) -> Option<PointerValue<'ctx>> {
        let index = match local.0 as usize {
            0 if self.abi.ret_mode == PassMode::Indirect => 0,
            0 => return None,
            i if i <= self.abi.params.len() => {
                let (ty, mode) = self.abi.params[i - 1];
                match mode {
                    PassMode::Indirect => {}
                    PassMode::ByVal { align } if !self.byval_is_copied(ty, align) => {}
                    _ => return None,
                }
                self.abi.llvm_param(i - 1)?
            }
            _ => return None,
        };
        let param = self
            .function
            .get_nth_param(index)
            .expect("declared with this many parameters");
        Some(param.into_pointer_value())
    }

    /// A stack slot for a temporary, in the start block so that LLVM can
    /// promote it.
    fn entry_alloca(&self, ty: BasicTypeEnum<'ctx>, align: u64) -> PointerValue<'ctx> {
        let builder = self.context.create_builder();
        match self.blocks[0].get_first_instruction() {
            Some(first) => builder.position_before(&first),
            None => builder.position_at_end(self.blocks[0]),
        }
        let slot = builder.build_alloca(ty, "").expect("builder is positioned");
        slot.as_instruction_value()
            .expect("an alloca is an instruction")
            .set_alignment(u32::try_from(align).expect("alignments are small"))
            .expect("the alignment is a power of two");
        slot
    }

    /// The bytes of an aggregate of type `ty` at `address`, read as its
    /// register form. The bytes beyond its size are unspecified (ADR 0025).
    fn load_cast(&self, address: Address<'ctx>, ty: Ty, cast: Cast) -> BasicValueEnum<'ctx> {
        let cast_ty = cast_type(self.context, cast);
        let temp = self.entry_alloca(cast_ty, 8);
        self.copy_bytes(temp, 8, address.ptr, address.align(ty), ty.layout().size);
        self.builder
            .build_load(cast_ty, temp, "")
            .expect("builder is positioned")
    }

    /// Stores the register form of an aggregate of type `ty` at `address`.
    fn store_cast(&self, value: BasicValueEnum<'ctx>, address: Address<'ctx>, ty: Ty) {
        let temp = self.entry_alloca(value.get_type(), 8);
        self.builder
            .build_store(temp, value)
            .expect("builder is positioned");
        self.copy_bytes(address.ptr, address.align(ty), temp, 8, ty.layout().size);
    }

    fn copy_bytes(
        &self,
        to: PointerValue<'ctx>,
        to_align: u32,
        from: PointerValue<'ctx>,
        from_align: u32,
        size: u64,
    ) {
        if size == 0 {
            return;
        }
        let size = int_type(self.context, IntTy::Usize).const_int(size, false);
        self.builder
            .build_memcpy(to, to_align, from, from_align, size)
            .expect("the alignment is a power of two");
    }

    /// A call, with arguments and result passed as the callee's ABI says
    /// (ADR 0025).
    fn call(&self, dest: Option<Place>, callee: usize, args: &[Operand]) {
        let abi = &self.abis[callee];
        let mut values: Vec<BasicMetadataValueEnum> = Vec::new();
        // An aggregate result is written straight into its destination, a
        // fresh temporary, or into a slot of its own if it is unused. A call
        // with an argument of a reference type writes it to a slot of its own
        // and copies it to the destination after the call: the borrow check
        // accepts `x = f(&x)`, so the callee must not be handed one address as
        // both its result and its argument (ADR 0107).
        let result_slot = if abi.ret_mode == PassMode::Indirect {
            let lent = args
                .iter()
                .any(|arg| matches!(self.body.operand_ty(arg), Ty::Ref(_)));
            let result = match dest {
                Some(dest) if !lent => self.address(dest).ptr,
                _ => {
                    let memory = memory_type(self.context, abi.ret).expect("an aggregate");
                    self.entry_alloca(memory, abi.ret.layout().align)
                }
            };
            values.push(result.into());
            (lent && dest.is_some()).then_some(result)
        } else {
            None
        };
        for (arg, &(ty, mode)) in args.iter().zip(&abi.params) {
            let place = || match arg {
                Operand::Copy(place) | Operand::Move(place, _) => *place,
                Operand::Const(_) => unreachable!("aggregates are places"),
            };
            match mode {
                PassMode::Ignore => {}
                PassMode::Direct => values.push(self.operand(arg).into()),
                PassMode::Cast(cast) => {
                    let value = self.load_cast(self.address(place()), ty, cast);
                    values.push(value.into());
                }
                PassMode::Indirect | PassMode::ByVal { .. } => {
                    // The callee may change its copy (ADR 0025); for `byval`
                    // the call copies it again into the argument area, from
                    // a copy aligned as the type is (ADR 0075).
                    let layout = ty.layout();
                    let memory = memory_type(self.context, ty).expect("an aggregate");
                    let copy = self.entry_alloca(memory, layout.align);
                    let source = self.address(place());
                    let align = u32::try_from(layout.align).expect("alignments are small");
                    self.copy_bytes(copy, align, source.ptr, source.align(ty), layout.size);
                    values.push(copy.into());
                }
            }
        }
        let call = self
            .builder
            .build_call(self.function(callee), &values, "")
            .expect("builder is positioned");
        if abi.ret_mode == PassMode::Indirect {
            for attribute in sret_attributes(self.context, abi.ret) {
                call.add_attribute(AttributeLoc::Param(0), attribute);
            }
        }
        for (i, &(ty, mode)) in abi.params.iter().enumerate() {
            if let (PassMode::ByVal { align }, Some(index)) = (mode, abi.llvm_param(i)) {
                for attribute in byval_attributes(self.context, ty, align) {
                    call.add_attribute(AttributeLoc::Param(index), attribute);
                }
            }
        }
        let Some(dest) = dest else {
            return;
        };
        if let Some(result) = result_slot {
            // The slot is at least as aligned as the destination, whose
            // alignment is the one both are copied with.
            let to = self.address(dest);
            let align = to.align(abi.ret);
            self.copy_bytes(to.ptr, align, result, align, abi.ret.layout().size);
        }
        let value = || match call.try_as_basic_value() {
            ValueKind::Basic(value) => value,
            _ => unreachable!("the callee returns a value"),
        };
        match abi.ret_mode {
            PassMode::Direct => self.write(dest, value()),
            PassMode::Cast(_) => self.store_cast(value(), self.address(dest), abi.ret),
            PassMode::Ignore | PassMode::Indirect | PassMode::ByVal { .. } => {}
        }
    }

    fn statement(&self, statement: &Statement) {
        match statement {
            Statement::Assign(place, rvalue) => {
                // Places of type `()` hold nothing.
                if self.representation(*place).is_none() {
                    return;
                }
                if self.body.place_ty(*place).is_aggregate() {
                    match rvalue {
                        Rvalue::Use(Operand::Copy(source) | Operand::Move(source, _))
                        // A reference to a slice cast to the raw slice: the
                        // same two words (ADR 0109).
                        | Rvalue::Cast(Operand::Copy(source) | Operand::Move(source, _), _) => {
                            self.copy(*place, *source)
                        }
                        // The place of type `[T]` borrowed: its address and
                        // the length it was reached with (ADR 0109).
                        Rvalue::Ref { place: borrowed, .. }
                        | Rvalue::AddressOf { place: borrowed, .. } => {
                            let address = self.address(*borrowed);
                            self.write_slice_part(*place, 0, address.ptr.into());
                            self.write_slice_part(*place, 1, self.place_length(address));
                        }
                        Rvalue::Slice { ptr, len } => {
                            self.write_slice_part(*place, 0, self.operand(ptr));
                            self.write_slice_part(*place, 1, self.operand(len));
                        }
                        _ => unreachable!("aggregates are only copied, and slices made or borrowed"),
                    }
                    return;
                }
                let value = self.rvalue(rvalue);
                self.write(*place, value);
            }
            Statement::Call { dest, callee, args } => {
                self.call(*dest, callee.0 as usize, args);
            }
            Statement::InlineAsm(inline) => self.inline_asm(inline),
            // Calls of the two functions of `core::arch`, which hold the
            // instructions (ADR 0086): the local receives what the first
            // returns and is passed to the second.
            Statement::CriticalEnter(was) => {
                self.call(Some(Place::local(*was)), self.critical_callee(true), &[]);
            }
            Statement::CriticalExit(was) => {
                let args = [Operand::Copy(Place::local(*was))];
                self.call(None, self.critical_callee(false), &args);
            }
            // Say where a linear value is complete and where it is ended,
            // for the analyses (ADR 0103).
            Statement::New(..) | Statement::End(..) => {}
        }
    }

    /// The index of the body that a `critical` statement calls: the one that
    /// masks (`enter`) or the one that puts back.
    fn critical_callee(&self, enter: bool) -> usize {
        let callee = if enter {
            self.mir.critical_enter
        } else {
            self.mir.critical_exit
        };
        callee
            .expect("a program with a `critical` block keeps the two functions of its statements")
            .0 as usize
    }

    /// The address of a place. A place is volatile when the last pointer or
    /// reference on its path is (ADR 0023, 0110), and a register always is
    /// (ADR 0058). MIR
    /// building repeats this rule in `Builder::is_volatile`
    /// (`src/mir/build.rs`), to give a field written in a volatile place,
    /// and only there, the masks that keep the other fields' write effects
    /// from acting (ADR 0060); the two change together.
    fn address(&self, place: Place) -> Address<'ctx> {
        let Some(slot) = self.slots[place.local.0 as usize] else {
            // A local of type `()` occupies no memory; its address is any
            // aligned one (ADR 0022).
            let one = int_type(self.context, IntTy::Usize).const_int(1, false);
            return Address {
                ptr: one.const_to_pointer(self.context.ptr_type(AddressSpace::default())),
                volatile: false,
                misaligned: false,
                len: None,
            };
        };
        let mut address = Address {
            ptr: slot,
            volatile: false,
            misaligned: false,
            len: None,
        };
        let mut ty = self.body.local_ty(place.local);
        let usize_type = int_type(self.context, IntTy::Usize);
        let byte_type = self.context.i8_type().into();
        for elem in place.projection {
            let (step, index) = match (elem, ty) {
                (PlaceElem::Deref, Ty::Ptr(ptr)) => {
                    let len = length_through(address, *ptr.pointee);
                    address = self.through(address, ptr);
                    address.len = len;
                    ty = *ptr.pointee;
                    continue;
                }
                // A reference holds an address as a pointer does, and is
                // volatile when it is (ADR 0107, 0110).
                (PlaceElem::Deref, Ty::Ref(r)) => {
                    let ptr = Ptr {
                        mutable: r.mutable,
                        volatile: r.volatile,
                        pointee: r.referent,
                    };
                    let len = length_through(address, *r.referent);
                    address = self.through(address, ptr);
                    address.len = len;
                    ty = *r.referent;
                    continue;
                }
                (PlaceElem::Offset(index), Ty::Ptr(ptr)) => {
                    address = self.through(address, ptr);
                    ty = *ptr.pointee;
                    let index = self.read(Place::local(*index)).into_int_value();
                    (element_type(self.context, ty), index)
                }
                (PlaceElem::Index(index), Ty::Array(elem, _)) => {
                    ty = *elem;
                    let index = self.read(Place::local(*index)).into_int_value();
                    (element_type(self.context, ty), index)
                }
                (PlaceElem::ConstIndex(index), Ty::Array(elem, _)) => {
                    ty = *elem;
                    (
                        element_type(self.context, ty),
                        usize_type.const_int(*index, false),
                    )
                }
                // An element of what a slice points to; MIR building checked
                // the index against the length (ADR 0109).
                (PlaceElem::Index(index), Ty::Slice(elem)) => {
                    ty = *elem;
                    address.len = None;
                    let index = self.read(Place::local(*index)).into_int_value();
                    (element_type(self.context, ty), index)
                }
                // The elements of an array from `from` to `to`, whose bounds
                // MIR building checked; its length is `to - from` (ADR 0109).
                (PlaceElem::ConstSubslice(from, to), Ty::Array(elem, _)) => {
                    ty = Ty::Slice(elem);
                    address.len = Some(Length::Known(to - from));
                    (
                        element_type(self.context, *elem),
                        usize_type.const_int(*from, false),
                    )
                }
                // The same, with the bounds in locals, of an array or of what a
                // slice points to.
                (PlaceElem::Subslice(from, to), Ty::Array(elem, _) | Ty::Slice(elem)) => {
                    ty = Ty::Slice(elem);
                    address.len = Some(Length::Between {
                        from: *from,
                        to: *to,
                    });
                    let from = self.read(Place::local(*from)).into_int_value();
                    (element_type(self.context, *elem), from)
                }
                (PlaceElem::Field(index), Ty::Struct(s)) => {
                    let field = &s.def().fields()[*index as usize];
                    ty = field.ty;
                    address.misaligned |= s.def().packed;
                    (byte_type, usize_type.const_int(field.offset, false))
                }
                // At its offset, accessed volatile whatever the pointer it is
                // reached through (ADR 0058); its offset is aligned for it.
                (PlaceElem::Field(index), Ty::Peripheral(p)) => {
                    ty = p.def().registers[*index as usize].ty;
                    address.volatile = true;
                    (
                        byte_type,
                        usize_type.const_int(p.def().offset(*index), false),
                    )
                }
                // An element of a register array or a cluster array
                // (ADR 0064): `offset + i * step`, in `usize` arithmetic that
                // wraps (ADR 0007). The step is the distance between
                // elements, not the element's size, so the index steps over
                // `[step x i8]`; a step is a `usize`, so it fits the `u32` of
                // the array type.
                (PlaceElem::Element(entry, index), Ty::Peripheral(p)) => {
                    ty = p.def().registers[*entry as usize].ty;
                    address.volatile = true;
                    address.ptr = self.step_over(
                        byte_type,
                        address.ptr,
                        usize_type.const_int(p.def().offset(*entry), false),
                    );
                    let index = self.read(Place::local(*index)).into_int_value();
                    let stride = self
                        .context
                        .i8_type()
                        .array_type(p.def().step(*entry) as u32);
                    (stride.into(), index)
                }
                (PlaceElem::ConstElement(entry, index), Ty::Peripheral(p)) => {
                    ty = p.def().registers[*entry as usize].ty;
                    address.volatile = true;
                    let def = p.def();
                    let offset = def
                        .offset(*entry)
                        .wrapping_add(index.wrapping_mul(def.step(*entry)));
                    (byte_type, usize_type.const_int(offset, false))
                }
                // At offset 0 of the enum (ADR 0039).
                (PlaceElem::Tag, Ty::Enum(e)) => {
                    ty = Ty::Int(e.def().int);
                    continue;
                }
                (PlaceElem::Payload { variant, index }, Ty::Enum(e)) => {
                    let value = e.def().payload(*variant, *index);
                    ty = value.ty;
                    (byte_type, usize_type.const_int(value.offset, false))
                }
                (elem, ty) => unreachable!("projection {elem:?} of `{ty}`"),
            };
            address.ptr = self.step_over(step, address.ptr, index);
        }
        address
    }

    /// `ptr` moved over `index` values of type `step`. Not `inbounds`: the
    /// arithmetic wraps and is never undefined (ADR 0021).
    fn step_over(
        &self,
        step: BasicTypeEnum<'ctx>,
        ptr: PointerValue<'ctx>,
        index: IntValue<'ctx>,
    ) -> PointerValue<'ctx> {
        // SAFETY: the element type is sized and the index is an integer, as
        // LLVM requires of a `getelementptr`.
        unsafe { self.builder.build_gep(step, ptr, &[index], "") }.expect("builder is positioned")
    }

    /// The address a pointer stored at `address` points to. Pointers are
    /// assumed aligned (ADR 0019).
    fn through(&self, address: Address<'ctx>, ptr: Ptr) -> Address<'ctx> {
        let load = self
            .builder
            .build_load(
                self.context.ptr_type(AddressSpace::default()),
                address.ptr,
                "",
            )
            .expect("builder is positioned");
        self.set_access(load, address, Ty::Ptr(ptr));
        Address {
            ptr: load.into_pointer_value(),
            volatile: ptr.volatile,
            misaligned: false,
            len: None,
        }
    }

    /// Makes a load or store as volatile and as aligned as its place.
    fn set_access(&self, access: BasicValueEnum<'ctx>, address: Address<'ctx>, ty: Ty) {
        let instruction = access
            .as_instruction_value()
            .expect("loads and stores are instructions");
        if address.volatile {
            instruction
                .set_volatile(true)
                .expect("loads and stores can be volatile");
        }
        instruction
            .set_alignment(address.align(ty))
            .expect("loads and stores have an alignment");
    }

    /// The address of part `index` of the slice in `place`: 0 for its
    /// address, 1 for its length (ADR 0031).
    fn slice_part(&self, place: Place, index: u32) -> Address<'ctx> {
        self.part_of(self.address(place), index)
    }

    /// The address of part `index` of the slice at `slice`.
    fn part_of(&self, slice: Address<'ctx>, index: u32) -> Address<'ctx> {
        let ptr = self
            .builder
            .build_struct_gep(slice_type(self.context), slice.ptr, index, "")
            .expect("a slice has two parts");
        Address {
            ptr,
            len: None,
            ..slice
        }
    }

    /// The length of the place of type `[T]` at `address`: the second part of
    /// the slice it was reached through, or the one a `ConstSubslice` gives
    /// (ADR 0109).
    fn place_length(&self, address: Address<'ctx>) -> BasicValueEnum<'ctx> {
        let length = address.len.expect("a place of type `[T]` has a length");
        match length {
            Length::Stored { slice, volatile } => {
                let slice = Address {
                    ptr: slice,
                    volatile,
                    misaligned: false,
                    len: None,
                };
                self.load_part(self.part_of(slice, 1), Ty::Int(IntTy::Usize))
            }
            Length::Known(len) => int_type(self.context, IntTy::Usize)
                .const_int(len, false)
                .into(),
            // `from <= to` was checked, so this does not wrap.
            Length::Between { from, to } => self.rvalue(&Rvalue::Binary(
                BinOp::Sub,
                Operand::Copy(Place::local(to)),
                Operand::Copy(Place::local(from)),
            )),
        }
    }

    /// The type of part `index` of a slice of type `ty`.
    fn slice_part_ty(ty: Ty, index: u32) -> Ty {
        match index {
            0 => ty.slice_address_ty().expect("a slice"),
            _ => Ty::Int(IntTy::Usize),
        }
    }

    fn write_slice_part(&self, place: Place, index: u32, value: BasicValueEnum<'ctx>) {
        let part = self.slice_part(place, index);
        let ty = Self::slice_part_ty(self.body.place_ty(place), index);
        let store = self
            .builder
            .build_store(part.ptr, value)
            .expect("builder is positioned");
        if part.volatile {
            store.set_volatile(true).expect("stores can be volatile");
        }
        store
            .set_alignment(part.align(ty))
            .expect("stores have an alignment");
    }

    /// Reads part `index` of the slice in `place`.
    fn read_slice_part(&self, place: Place, index: u32) -> BasicValueEnum<'ctx> {
        let part = self.slice_part(place, index);
        let ty = Self::slice_part_ty(self.body.place_ty(place), index);
        self.load_part(part, ty)
    }

    /// Loads the part of a slice at `part`, of type `ty`.
    fn load_part(&self, part: Address<'ctx>, ty: Ty) -> BasicValueEnum<'ctx> {
        let memory = basic_type(self.context, ty).expect("the parts of a slice are scalars");
        let value = self
            .builder
            .build_load(memory, part.ptr, "")
            .expect("builder is positioned");
        self.set_access(value, part, ty);
        value
    }

    /// Copies an aggregate. Places that may overlap (reached through
    /// pointers, or a local whose address is taken) use `memmove`, which
    /// LLVM turns into `memcpy` where it can tell they do not.
    fn copy(&self, dest: Place, source: Place) {
        let layout = self.body.place_ty(dest).layout();
        if layout.size == 0 {
            return;
        }
        let may_overlap = [dest, source]
            .iter()
            .any(|place| place.is_indirect() || self.in_memory[place.local.0 as usize]);
        let ty = self.body.place_ty(dest);
        let to = self.address(dest);
        let from = self.address(source);
        let size = int_type(self.context, IntTy::Usize).const_int(layout.size, false);
        let (to_align, from_align) = (to.align(ty), from.align(ty));
        let copy = if may_overlap {
            self.builder
                .build_memmove(to.ptr, to_align, from.ptr, from_align, size)
        } else {
            self.builder
                .build_memcpy(to.ptr, to_align, from.ptr, from_align, size)
        };
        copy.expect("the alignment is a power of two");
    }

    /// Locals are private to the function, so they hold values as in
    /// registers; memory reached through a pointer, or that a pointer may
    /// reach, uses the memory representation (ADR 0022).
    fn representation(&self, place: Place) -> Option<BasicTypeEnum<'ctx>> {
        let ty = self.body.place_ty(place);
        // A projection reaches into memory: through a pointer, or into an
        // aggregate, which lives in memory.
        if ty.is_aggregate()
            || !place.projection.is_empty()
            || self.in_memory[place.local.0 as usize]
        {
            memory_type(self.context, ty)
        } else {
            basic_type(self.context, ty)
        }
    }

    fn read(&self, place: Place) -> BasicValueEnum<'ctx> {
        let memory = self.representation(place).expect("read of `()`");
        let address = self.address(place);
        let value = self
            .builder
            .build_load(memory, address.ptr, "")
            .expect("builder is positioned");
        self.set_access(value, address, self.body.place_ty(place));
        if memory != self.context.i8_type().into() || self.body.place_ty(place) != Ty::Bool {
            return value;
        }
        // Any nonzero byte is `true`, so every byte is a valid `bool` in
        // memory, wherever it came from (ADR 0022).
        let zero = self.context.i8_type().const_zero();
        self.builder
            .build_int_compare(IntPredicate::NE, value.into_int_value(), zero, "")
            .expect("builder is positioned")
            .into()
    }

    /// Writes a value in the place's representation: a `bool` in memory
    /// becomes a byte holding 0 or 1.
    fn write(&self, place: Place, value: BasicValueEnum<'ctx>) {
        let address = self.address(place);
        let value = match (self.representation(place), value) {
            (Some(BasicTypeEnum::IntType(memory)), BasicValueEnum::IntValue(int))
                if memory != int.get_type() =>
            {
                self.builder
                    .build_int_z_extend(int, memory, "")
                    .expect("builder is positioned")
                    .into()
            }
            (_, value) => value,
        };
        let store = self
            .builder
            .build_store(address.ptr, value)
            .expect("builder is positioned");
        if address.volatile {
            store.set_volatile(true).expect("stores can be volatile");
        }
        store
            .set_alignment(address.align(self.body.place_ty(place)))
            .expect("stores have an alignment");
    }

    fn rvalue(&self, rvalue: &Rvalue) -> BasicValueEnum<'ctx> {
        let b = &self.builder;
        let int = |operand: &Operand| self.operand(operand).into_int_value();
        let built = match rvalue {
            Rvalue::Use(operand) => return self.operand(operand),
            Rvalue::Unary(UnOp::Neg, operand) => b.build_int_neg(int(operand), ""),
            Rvalue::Unary(UnOp::Not, operand) => b.build_not(int(operand), ""),
            Rvalue::Binary(op, lhs, rhs) if op.is_comparison() => {
                return self.compare(*op, lhs, rhs).into();
            }
            Rvalue::Binary(op, lhs, rhs) => {
                let (l, r) = (int(lhs), int(rhs));
                // Never `nsw`/`nuw`: integer arithmetic wraps (ADR 0007).
                match op {
                    BinOp::Add => b.build_int_add(l, r, ""),
                    BinOp::Sub => b.build_int_sub(l, r, ""),
                    BinOp::Mul => b.build_int_mul(l, r, ""),
                    // MIR guarantees a nonzero divisor and no `MIN / -1`
                    // (ADR 0007), where LLVM's division is undefined.
                    BinOp::Div | BinOp::Rem => {
                        let ty = self.int_of(lhs);
                        let signed = ty.is_signed();
                        match (op, signed) {
                            // Where LLVM would call a function with a
                            // convention C cannot write, `core`'s is called
                            // instead (ADR 0076).
                            _ if ty.bits() == 64 && !self.div64 => {
                                Ok(self.divide64(*op, signed, l, r))
                            }
                            (BinOp::Div, true) => b.build_int_signed_div(l, r, ""),
                            (BinOp::Div, false) => b.build_int_unsigned_div(l, r, ""),
                            (_, true) => b.build_int_signed_rem(l, r, ""),
                            (_, false) => b.build_int_unsigned_rem(l, r, ""),
                        }
                    }
                    BinOp::BitAnd => b.build_and(l, r, ""),
                    BinOp::BitOr => b.build_or(l, r, ""),
                    BinOp::BitXor => b.build_xor(l, r, ""),
                    BinOp::Shl | BinOp::Shr => {
                        let ty = self.int_of(lhs);
                        let amount = self.shift_amount(r, ty);
                        match (op, ty.is_signed()) {
                            (BinOp::Shl, _) => b.build_left_shift(l, amount, ""),
                            (_, signed) => b.build_right_shift(l, amount, signed, ""),
                        }
                    }
                    _ => unreachable!("comparisons are handled above"),
                }
            }
            Rvalue::Cast(operand, to) => return self.cast(operand, *to),
            Rvalue::AddressOf { place, .. } | Rvalue::Ref { place, .. } => {
                return self.address(*place).ptr.into();
            }
            Rvalue::SliceAddress(place) => return self.read_slice_part(*place, 0),
            Rvalue::SliceLen(place) => return self.read_slice_part(*place, 1),
            Rvalue::Slice { .. }
            | Rvalue::MakeType(..)
            | Rvalue::TypeQuery(..)
            | Rvalue::MemberQuery { .. } => {
                unreachable!(
                    "a slice is written to its place whole, and a type is never built or asked"
                )
            }
        };
        built.expect("builder is positioned").into()
    }

    /// `lhs / rhs` or `lhs % rhs` on 64-bit integers as a call to `core`'s
    /// function of that name, with the C ABI (ADR 0076). The function is the
    /// module's, found by its symbol (ADR 0051); when the module has none,
    /// as in a dump that leaves `core` out (ADR 0052), it is declared with
    /// the same signature, for the linker to resolve.
    fn divide64(
        &self,
        op: BinOp,
        signed: bool,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> IntValue<'ctx> {
        let symbol = match (op, signed) {
            (BinOp::Div, false) => "__udivdi3",
            (BinOp::Div, true) => "__divdi3",
            (_, false) => "__umoddi3",
            (_, true) => "__moddi3",
        };
        let function = self.module.get_function(symbol).unwrap_or_else(|| {
            let i64 = self.context.i64_type();
            let function = self.module.add_function(
                symbol,
                i64.fn_type(&[i64.into(), i64.into()], false),
                None,
            );
            add_attribute(self.context, function, AttributeLoc::Function, "nounwind");
            function
        });
        let call = self
            .builder
            .build_call(function, &[lhs.into(), rhs.into()], "")
            .expect("builder is positioned");
        match call.try_as_basic_value() {
            ValueKind::Basic(value) => value.into_int_value(),
            _ => unreachable!("the division functions return a value"),
        }
    }

    /// Integers compare by their signedness; `bool` and pointers compare as
    /// unsigned values (pointers by address).
    fn compare(&self, op: BinOp, lhs: &Operand, rhs: &Operand) -> IntValue<'ctx> {
        let signed = matches!(self.body.operand_ty(lhs), Ty::Int(int) if int.is_signed());
        let predicate = match (op, signed) {
            (BinOp::Eq, _) => IntPredicate::EQ,
            (BinOp::Ne, _) => IntPredicate::NE,
            (BinOp::Lt, true) => IntPredicate::SLT,
            (BinOp::Lt, false) => IntPredicate::ULT,
            (BinOp::Le, true) => IntPredicate::SLE,
            (BinOp::Le, false) => IntPredicate::ULE,
            (BinOp::Gt, true) => IntPredicate::SGT,
            (BinOp::Gt, false) => IntPredicate::UGT,
            (BinOp::Ge, true) => IntPredicate::SGE,
            (BinOp::Ge, false) => IntPredicate::UGE,
            _ => unreachable!("`{}` is not a comparison", op.symbol()),
        };
        let as_int = |operand: &Operand| match self.operand(operand) {
            BasicValueEnum::PointerValue(ptr) => self
                .builder
                .build_ptr_to_int(ptr, int_type(self.context, IntTy::Usize), "")
                .expect("builder is positioned"),
            value => value.into_int_value(),
        };
        self.builder
            .build_int_compare(predicate, as_int(lhs), as_int(rhs), "")
            .expect("builder is positioned")
    }

    fn cast(&self, operand: &Operand, to: Ty) -> BasicValueEnum<'ctx> {
        let value = self.operand(operand);
        let b = &self.builder;
        let ptr_type = self.context.ptr_type(AddressSpace::default());
        let cast = match (self.body.operand_ty(operand), to) {
            (Ty::Int(from), Ty::Int(to)) => b
                .build_int_cast_sign_flag(
                    value.into_int_value(),
                    int_type(self.context, to),
                    from.is_signed(),
                    "",
                )
                .map(Into::into),
            // `true as u8 == 1`
            (Ty::Bool, Ty::Int(to)) => b
                .build_int_cast_sign_flag(
                    value.into_int_value(),
                    int_type(self.context, to),
                    false,
                    "",
                )
                .map(Into::into),
            // inttoptr/ptrtoint zero-extend or truncate as needed.
            (Ty::Int(_), Ty::Ptr(_)) => b
                .build_int_to_ptr(value.into_int_value(), ptr_type, "")
                .map(Into::into),
            (Ty::Ptr(_), Ty::Int(to)) => b
                .build_ptr_to_int(value.into_pointer_value(), int_type(self.context, to), "")
                .map(Into::into),
            // All pointers share one LLVM type; mutability, volatility and
            // pointee only matter to the type checker and to accesses.
            (Ty::Ptr(_), Ty::Ptr(_)) => return value,
            // A reference casts to the raw pointer to its referent (ADR 0105).
            (Ty::Ref(_), Ty::Ptr(_)) => return value,
            (from, to) => unreachable!("cast from `{from}` to `{to}`"),
        };
        cast.expect("builder is positioned")
    }

    /// Shift amounts are masked to the shifted type's width (ADR 0007), which
    /// also keeps LLVM's shifts defined.
    fn shift_amount(&self, amount: IntValue<'ctx>, shifted: IntTy) -> IntValue<'ctx> {
        let ty = int_type(self.context, shifted);
        let amount = self
            .builder
            .build_int_cast_sign_flag(amount, ty, false, "")
            .expect("builder is positioned");
        let mask = ty.const_int(u64::from(shifted.bits() - 1), false);
        self.builder
            .build_and(amount, mask, "")
            .expect("builder is positioned")
    }

    fn int_of(&self, operand: &Operand) -> IntTy {
        match self.body.operand_ty(operand) {
            Ty::Int(int) => int,
            ty => unreachable!("integer operation on `{ty}`"),
        }
    }

    fn operand(&self, operand: &Operand) -> BasicValueEnum<'ctx> {
        match operand {
            // A move reads as a copy: the machine operation is the same
            // (ADR 0098).
            Operand::Copy(place) | Operand::Move(place, _) => self.read(*place),
            Operand::Const(Const::Int(value, int)) => {
                int_type(self.context, *int).const_int(*value, false).into()
            }
            Operand::Const(Const::Bool(value)) => self
                .context
                .bool_type()
                .const_int(u64::from(*value), false)
                .into(),
            Operand::Const(Const::Unit | Const::Type(..)) => {
                unreachable!("`()` and a type have no value to use")
            }
            Operand::Const(Const::Static(s)) => self.statics[s.def().id.0 as usize].into(),
            // A constant pointer made from the integer: nothing is emitted
            // for a peripheral (ADR 0058).
            Operand::Const(Const::Peripheral(p)) => int_type(self.context, IntTy::Usize)
                .const_int(p.def().address, false)
                .const_to_pointer(self.context.ptr_type(AddressSpace::default()))
                .into(),
        }
    }

    fn terminator(&self, terminator: Terminator) {
        let b = &self.builder;
        let result = match terminator {
            Terminator::Goto(target) => {
                b.build_unconditional_branch(self.blocks[target.0 as usize])
            }
            Terminator::If { cond, then, else_ } => b.build_conditional_branch(
                self.operand(&cond).into_int_value(),
                self.blocks[then.0 as usize],
                self.blocks[else_.0 as usize],
            ),
            // The values are masked to the width of what is switched on.
            Terminator::Switch {
                discr,
                cases,
                otherwise,
            } => {
                let value = self.operand(&discr).into_int_value();
                let cases: Vec<_> = cases
                    .iter()
                    .map(|&(bits, target)| {
                        (
                            value.get_type().const_int(bits, false),
                            self.blocks[target.0 as usize],
                        )
                    })
                    .collect();
                b.build_switch(value, self.blocks[otherwise.0 as usize], &cases)
            }
            Terminator::Return => match self.abi.ret_mode {
                PassMode::Direct => {
                    let value = self.read(Place::local(Local::RETURN));
                    b.build_return(Some(&value))
                }
                PassMode::Cast(cast) => {
                    let result = self.address(Place::local(Local::RETURN));
                    let value = self.load_cast(result, self.abi.ret, cast);
                    b.build_return(Some(&value))
                }
                // Written through the hidden pointer already.
                PassMode::Ignore | PassMode::Indirect | PassMode::ByVal { .. } => {
                    b.build_return(None)
                }
            },
            Terminator::Unreachable => b.build_unreachable(),
            // Only `noreturn` ends a block with one (ADR 0079).
            Terminator::InlineAsm(inline) => {
                self.inline_asm(inline);
                b.build_unreachable()
            }
            // With the address of the check's information, in read-only data
            // or in a local, when the panic function takes it (ADR 0053).
            Terminator::Panic(_, site) => {
                let args: Vec<_> = site
                    .map(|site| match site.info {
                        PanicInfoAt::Data(data) => self.data[data.0 as usize].into(),
                        PanicInfoAt::Local(local) => self.address(Place::local(local)).ptr.into(),
                    })
                    .into_iter()
                    .collect();
                b.build_call(self.function(self.panic), &args, "")
                    .expect("builder is positioned");
                b.build_unreachable()
            }
        };
        result.expect("builder is positioned");
    }
}

/// The section of the reset entry, `core`'s `_start` (ADR 0083): the linker
/// script places it alone, at the origin of the code's region (ADR 0057).
const RESET_SECTION: &str = ".text.start";

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::OptLevel;
    use crate::driver::{self, Stage};
    use crate::target::{RISCV32IMAC, THUMBV7M, Target};

    /// riscv32's description, but for LLVM's 64-bit division: the code path
    /// of a target whose `div64` is false (ADR 0076), which no target
    /// reaches before thumbv7m.
    fn without_div64() -> &'static Target {
        Box::leak(Box::new(Target {
            div64: false,
            ..RISCV32IMAC
        }))
    }

    /// The four 64-bit operations, and the 32-bit ones, which stay LLVM's.
    const DIVISIONS: &str = "\
fn udiv(a: u64, b: u64) -> u64 { a / b }
fn urem(a: u64, b: u64) -> u64 { a % b }
fn sdiv(a: i64, b: i64) -> i64 { a / b }
fn srem(a: i64, b: i64) -> i64 { a % b }
fn udiv32(a: u32, b: u32) -> u32 { a / b }
fn srem32(a: i32, b: i32) -> i32 { a % b }
entry fn main() -> ! { loop {} }
panic fn on_panic() -> ! { loop {} }
";

    fn ir(target: &'static Target, opt: OptLevel) -> String {
        ir_of(DIVISIONS, target, opt)
    }

    fn ir_of(source: &str, target: &'static Target, opt: OptLevel) -> String {
        driver::dump(
            Path::new("main.ers"),
            source,
            Stage::LlvmIr,
            target,
            opt,
            false,
        )
        .expect("the program compiles")
    }

    fn calls(ir: &str, symbol: &str) -> usize {
        // `tail call` at `-O`.
        ir.matches(&format!("call i64 @{symbol}(i64 ")).count()
    }

    /// Where `div64` is false, `/` and `%` on 64 bits are calls to the four
    /// functions of ADR 0076, declared when `core` is left out of the
    /// dump, and 32-bit divisions stay instructions.
    #[test]
    fn div64_false_calls_the_four_functions() {
        for opt in [OptLevel::None, OptLevel::Speed] {
            let ir = ir(without_div64(), opt);
            for symbol in ["__udivdi3", "__umoddi3", "__divdi3", "__moddi3"] {
                assert_eq!(calls(&ir, symbol), 1, "{symbol} at {opt:?}:\n{ir}");
                assert!(
                    ir.contains(&format!("declare i64 @{symbol}(i64, i64)")),
                    "{symbol} at {opt:?}:\n{ir}"
                );
            }
            for instruction in ["udiv i64", "sdiv i64", "urem i64", "srem i64"] {
                assert!(!ir.contains(instruction), "{instruction}:\n{ir}");
            }
            assert!(ir.contains("udiv i32"), "{ir}");
            assert!(ir.contains("srem i32"), "{ir}");
        }
    }

    /// Where `div64` is true, as on riscv32, nothing changes: LLVM's
    /// instructions, and no call.
    #[test]
    fn div64_true_keeps_llvms_division() {
        for opt in [OptLevel::None, OptLevel::Speed] {
            let ir = ir(&RISCV32IMAC, opt);
            for instruction in ["udiv i64", "sdiv i64", "urem i64", "srem i64"] {
                assert!(ir.contains(instruction), "{instruction}:\n{ir}");
            }
            assert!(!ir.contains("divdi3") && !ir.contains("moddi3"), "{ir}");
        }
    }

    /// With `core` in the module, the calls reach its functions: the
    /// program builds and links, with no undefined symbol.
    #[test]
    fn div64_false_links_with_core() {
        let dir = std::env::temp_dir().join("erebos-codegen-div64");
        std::fs::create_dir_all(&dir).expect("the temporary directory is writable");
        let input = dir.join("main.ers");
        let output = dir.join("main.elf");
        let memory = "
memory {
    region ROM { origin: 0x8000_0000, size: 0x0001_0000 }
    region RAM { origin: 0x8100_0000, size: 0x0001_0000 }
    code in ROM;
    data in RAM;
    stack in RAM { size: 0x1000 }
}
";
        std::fs::write(&input, format!("{DIVISIONS}{memory}")).expect("the file is writable");
        for opt in [OptLevel::None, OptLevel::Speed] {
            driver::build(&input, &output, &[], without_div64(), opt, false)
                .unwrap_or_else(|e| panic!("{opt:?}: {e}"));
        }
    }

    /// A program with a function whose frame holds a 40-byte array
    /// (`buffer`), one without a frame (`leaf`), a naked one (`stub`, whose
    /// template is `ret`, given per target) and a handler, so that the
    /// vector table has default handlers. The functions are not inlined
    /// away for the test: they are `#[export]`, which keeps them defined.
    fn frames_program(ret: &str, vector: &str) -> &'static str {
        Box::leak(
            format!(
                "\
use core::arch::Vector;
extern fn sink(s: &[u8]);
#[export]
fn leaf(a: u32) -> u32 {{ a + 1 }}
#[export]
fn buffer(k: u8) {{
    let a: [u8; 40] = [k; 40];
    unsafe {{ sink(&a); }}
}}
#[naked]
#[export]
fn stub() -> ! {{ asm(\"{ret}\", options(noreturn)); }}
interrupt fn tick() at Vector::{vector} {{ loop {{}} }}
entry fn main() -> ! {{ buffer(leaf(1) as u8); loop {{}} }}
panic fn on_panic() -> ! {{ loop {{}} }}
"
            )
            .into_boxed_str(),
        )
    }

    fn frame_named(mir: &crate::mir::Mir, frames: &super::Frames, name: &str) -> u64 {
        let (id, _) = mir
            .bodies()
            .find(|(_, body)| body.name == name)
            .unwrap_or_else(|| panic!("no body named {name}"));
        frames.bodies[id.0 as usize]
    }

    /// A function with a 40-byte array local reports a frame of at least 40,
    /// a leaf without locals and a naked function report none (ADR 0123), on
    /// both targets at both levels. The program has a handler, so that the
    /// table's default handlers are compiled too, and none is a name the
    /// bound does not know.
    #[test]
    fn frames_are_measured_per_function() {
        let programs = [
            (&RISCV32IMAC, frames_program("ret", "MachineTimer")),
            (&THUMBV7M, frames_program("bx lr", "SysTick")),
        ];
        for (target, source) in programs {
            let mir = crate::driver::whole_mir_of(target, source).expect("the program compiles");
            for opt in [OptLevel::None, OptLevel::Speed] {
                let frames = super::emit_frames(&mir, target, opt)
                    .unwrap_or_else(|e| panic!("{} at {opt:?}: {e:?}", target.name));
                let at = format!("{} at {opt:?}: {frames:?}", target.name);
                assert_eq!(frames.bodies.len(), mir.bodies().count(), "{at}");
                assert!(frame_named(&mir, &frames, "buffer") >= 40, "{at}");
                assert_eq!(frame_named(&mir, &frames, "leaf"), 0, "{at}");
                assert_eq!(frame_named(&mir, &frames, "stub"), 0, "{at}");
            }
        }
    }

    /// The same compilation writes the object file, and gives the same
    /// frames as the one in memory.
    #[test]
    fn an_object_file_and_a_buffer_give_the_same_frames() {
        let source = frames_program("ret", "MachineTimer");
        let mir = crate::driver::whole_mir_of(&RISCV32IMAC, source).expect("the program compiles");
        let path = std::env::temp_dir().join("erebos-codegen-frames.o");
        for opt in [OptLevel::None, OptLevel::Speed] {
            let on_disk = super::emit_object(&mir, &RISCV32IMAC, opt, &path)
                .unwrap_or_else(|e| panic!("{opt:?}: {e:?}"));
            let in_memory = super::emit_frames(&mir, &RISCV32IMAC, opt)
                .unwrap_or_else(|e| panic!("{opt:?}: {e:?}"));
            assert_eq!(on_disk, in_memory, "{opt:?}");
            assert!(path.exists());
        }
        let _ = std::fs::remove_file(&path);
    }

    /// `--emit=llvm-ir` does not ask for frames: the attribute is not in the
    /// text (ADR 0123).
    #[test]
    fn the_ir_does_not_ask_for_frames() {
        let ir = ir_of(
            frames_program("ret", "MachineTimer"),
            &RISCV32IMAC,
            OptLevel::None,
        );
        assert!(!ir.contains("warn-stack-size"), "{ir}");
    }

    /// A default handler's frame is the one of the handlers, not a body's:
    /// the symbols of the table are known to `frames_of`.
    #[test]
    fn default_handlers_are_known_and_a_name_llvm_made_is_reported() {
        let source = frames_program("bx lr", "SysTick");
        let mir = crate::driver::whole_mir_of(&THUMBV7M, source).expect("the program compiles");
        let defaults = super::vectors::symbols(&mir);
        assert!(!defaults.is_empty(), "the table has default handlers");
        let buffer = mir
            .bodies()
            .position(|(_, body)| body.name == "buffer")
            .expect("`buffer` is a body");

        let reported = vec![
            ("buffer".to_owned(), 48),
            (defaults[0].to_owned(), 8),
            (defaults[defaults.len() - 1].to_owned(), 16),
            ("buffer".to_owned(), 40),
        ];
        let frames = super::frames_of(&mir, reported).expect("the names are known");
        assert_eq!(frames.bodies[buffer], 48);
        assert_eq!(frames.default_handlers, 16);
        assert_eq!(frames.bodies.iter().filter(|&&bytes| bytes != 0).count(), 1);

        // A copy LLVM made is not attributed to its original, whatever its
        // suffix; each is its own error, in the order reported.
        let reported = vec![
            ("buffer".to_owned(), 48),
            ("buffer.1".to_owned(), 16),
            ("uart.init".to_owned(), 8),
        ];
        let errors = super::frames_of(&mir, reported).expect_err("two names are unknown");
        let messages: Vec<&str> = errors.iter().map(|e| e.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "LLVM made the function `buffer.1`, which the stack bound does not know",
                "LLVM made the function `uart.init`, which the stack bound does not know",
            ]
        );
        assert!(errors.iter().all(|e| e.code == "codegen::llvm"));
    }

    /// A struct returned through memory, by a call with an argument of a
    /// reference type: the callee is handed a slot of its own for the result,
    /// copied to the destination after the call, so that it never gets one
    /// address as both its result and its argument (ADR 0107). A call with no
    /// reference argument writes into the destination, as before.
    #[test]
    fn a_call_lending_a_reference_returns_through_a_slot_of_its_own() {
        const SOURCE: &str = "\
struct Big { a: u32, b: u32, c: u32, d: u32 }
fn grow(p: &Big) -> Big { Big { a: (*p).a, b: (*p).b, c: (*p).c, d: (*p).d } }
fn fresh(n: u32) -> Big { Big { a: n, b: n, c: n, d: n } }
fn again(x: Big) -> Big {
    let mut y: Big = x;
    y = grow(&y);
    y = fresh(1);
    y
}
entry fn main() -> ! { loop {} }
panic fn on_panic() -> ! { loop {} }
";
        for target in [&RISCV32IMAC, &THUMBV7M] {
            let ir = ir_of(SOURCE, target, OptLevel::None);
            let lines: Vec<&str> = ir.lines().collect();
            // The pointer a call passes as its result, and the line after.
            let sret = |callee: &str| -> (String, String) {
                let at = lines
                    .iter()
                    .position(|line| line.contains(&format!("call void @{callee}(ptr sret")))
                    .unwrap_or_else(|| panic!("no call of {callee}:\n{ir}"));
                let result = lines[at]
                    .split("align 4 ")
                    .nth(1)
                    .and_then(|rest| rest.split([',', ')']).next())
                    .expect("a result pointer")
                    .to_owned();
                (result, lines[at + 1].to_owned())
            };
            // `grow` takes a borrow of `y`: its result is an anonymous slot,
            // copied to the destination by the next instruction.
            let (slot, next) = sret("grow");
            assert!(
                !slot.starts_with("%_"),
                "{}: the result of `grow` is a local:\n{ir}",
                target.name
            );
            assert!(
                next.contains("llvm.memcpy") && next.contains(&format!("ptr align 4 {slot},")),
                "{}: the result of `grow` is not copied from its slot:\n{ir}",
                target.name
            );
            // `fresh` borrows nothing: it writes into the destination, a
            // local of the function.
            let (destination, _) = sret("fresh");
            assert!(
                destination.starts_with("%_"),
                "{}: the result of `fresh` is not a local:\n{ir}",
                target.name
            );
        }
    }
}
