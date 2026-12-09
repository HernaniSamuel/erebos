//! High-level IR: the AST after name resolution. Names become ids, written
//! types become resolved [`Ty`]s, and every expression gets an [`ExprId`]
//! that later layers use as a key.

pub mod literal;
mod lower;

pub use lower::lower;

use std::collections::{HashMap, HashSet};
use std::fmt;

pub use crate::int::IntTy;
pub use crate::ops::{BinOp, LogicalOp, MemberQuery, TypeQuery, UnOp};
use crate::span::Span;
pub use crate::syntax::ast::{
    AccessMode, AsmOption, AsmOptionKind, ReadEffect, ReceiverKind, StrLit, WriteAction,
    WriteEffect,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FnId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExprId(pub u32);

/// A pattern that type checking resolves, `.Variant` (ADR 0044): one per
/// such pattern in the program, under which the variant it names is
/// recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PatternId(pub u32);

/// A constant, indexing [`Hir::consts`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ConstId(pub u32);

/// A static, indexing [`Hir::statics`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StaticId(pub u32);

/// A struct, indexing [`Hir::structs`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StructId(pub u32);

/// A bit-field struct, indexing [`Hir::bit_structs`] (ADR 0059).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BitStructId(pub u32);

/// An enum, indexing [`Hir::enums`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EnumId(pub u32);

/// A made type expression, indexing [`Hir::made_types`] (ADR 0129).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MadeTypeId(pub u32);

/// A peripheral type, indexing [`Hir::peripheral_types`] (ADR 0058).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PeripheralTypeId(pub u32);

/// A peripheral, indexing [`Hir::peripherals`] (ADR 0058).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PeripheralId(pub u32);

/// A module, indexing [`Hir::modules`]; the root module is `ModuleId(0)`
/// (ADR 0049).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ModuleId(pub u32);

impl ModuleId {
    pub const ROOT: ModuleId = ModuleId(0);

    /// Whether the module is in `core` and not in the program: `core`'s
    /// modules are numbered after the program's, from `core_root` on (ADR
    /// 0052).
    pub fn in_core(self, core_root: ModuleId) -> bool {
        self.0 >= core_root.0
    }
}

/// Where an item is visible: in its module and the modules inside it, or,
/// with `pub`, wherever its module is (ADR 0050).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Private,
    Pub,
}

/// A local variable, indexing [`Fn::locals`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LocalId(pub u32);

/// The program, then `core` (ADR 0052): in each list, the items of `core`
/// follow the program's, so that the ids of the program's items, and the
/// dumps that leave `core` out, are those of the program alone.
#[derive(Debug)]
pub struct Hir {
    /// The module tree, the root first, then each module in the order its
    /// `mod` is met, depth first (ADR 0049); then `core`'s tree, likewise.
    pub modules: Vec<ModuleDef>,
    pub structs: Vec<StructDef>,
    pub bit_structs: Vec<BitStructDef>,
    pub enums: Vec<EnumDef>,
    /// The type expressions of the program, then `core`'s, in the order their
    /// functions are lowered (ADR 0129): one for each function that makes a
    /// type, whose members are lowered once, for every instance.
    pub made_types: Vec<MadeTypeDef>,
    /// The program's functions, then its bodies that run at compile time:
    /// one for each constant, each static with an initializer (not an
    /// `extern static`) and each `comptime` block, in source order, then
    /// one for each variant of each enum. Then `core`'s, in the same order.
    /// Then one for each value computed at compile time, the program's
    /// first.
    pub fns: Vec<Fn>,
    pub consts: Vec<ConstDef>,
    pub statics: Vec<StaticDef>,
    /// The bodies of `comptime { ... }` items.
    pub comptime_blocks: Vec<FnId>,
    /// The program's `memory` block (ADR 0057); `None` without one, or when
    /// its placements could not be resolved, which was reported.
    pub memory: Option<MemoryMap>,
    pub peripheral_types: Vec<PeripheralTypeDef>,
    pub peripherals: Vec<PeripheralDef>,
    /// Each `!` written where it would be the type of memory, whose type
    /// was lowered as `{error}`; the type checker reports them (ADR 0034).
    pub never_in_memory: Vec<NeverInMemory>,
    /// Each `type` written where memory would have its type, or a type
    /// computed at compile time written there, which the type checker finds
    /// to be `type` (ADR 0125). A `type` written is lowered as `{error}`.
    pub types_in_memory: Vec<TypeInMemory>,
    /// Each type computed at compile time (`Ty::Computed`) with the position
    /// it is written at: the type checker finds whether its value fits it, as
    /// the types written do (ADR 0031, 0034, 0125).
    pub computed_uses: Vec<ComputedUse>,
    /// Each `[T]` written where a size is needed, whose type was lowered
    /// as `{error}`; the type checker reports them (ADR 0031).
    pub unsized_types: Vec<UnsizedType>,
    /// Each peripheral type written where a value would have it, whose
    /// type was lowered as `{error}`; the type checker reports them
    /// (ADR 0058).
    pub peripherals_by_value: Vec<PeripheralByValue>,
    /// Each pointer to a peripheral type written `volatile`, lowered as the
    /// pointer without it; the type checker reports them (ADR 0058).
    pub volatile_peripherals: Vec<VolatilePeripheral>,
    /// Each `Option(T)` and `Result(T, E)` written, with its span: one too
    /// large for the target is reported at each, having no declaration to
    /// be reported at (ADR 0045).
    pub applications: Vec<(Span, Ty)>,
    /// Each array type written, `[T; N]`, and each slice type written behind a
    /// pointer, `[T]`, with its span and its type as lowered: the type checker
    /// reports those whose elements are linear, at the type (ADR 0101). The
    /// dump of the HIR leaves it out: nothing in it is a fact about the
    /// program that its other lists do not say.
    pub array_types: Vec<(Span, Ty)>,
    /// Each reference type written where none may be, `core`'s included
    /// (ADR 0105): the type checker reports them. Left out of the dump, like
    /// `array_types`.
    pub reference_types: Vec<ReferenceType>,
    /// The span of the type written for each parameter, by the span of its
    /// name, none for a receiver: what a signature reports the rules on
    /// positions over, for a `comptime` parameter (ADR 0136) and for one that
    /// a query asks the type of (ADR 0148). Left out of the dump, like
    /// `array_types`.
    pub param_type_spans: HashMap<Span, Span>,
    /// The branches of each `if comptime`, in the order of the functions
    /// whose bodies hold the `if`s (ADR 0143): what is written in one is
    /// left out of the work done, and the reports made, over the code around
    /// it. No type is made inside one (`resolve::made-type-position`), and
    /// so no function is written in one: whatever else holds a branch holds
    /// all that the branch holds. Left out of the dump, which shows each
    /// `if comptime`.
    pub comptime_branches: Vec<ComptimeBranch>,
    pub entry: FnId,
    pub panic: FnId,
    /// `core::arch::_start`, the reset entry, which the compiler places by
    /// path (ADR 0083).
    pub reset: FnId,
    /// `core::arch::__critical_enter` and `__critical_exit`, which the code
    /// of a `critical` block calls, found by path as `reset` is (ADR 0086).
    pub critical_enter: FnId,
    pub critical_exit: FnId,
    /// `core::Option` and `core::Result`, the functions that make the types
    /// of the same names (ADR 0139): a name that resolves to one of them is
    /// the built-in type, whatever it is spelled.
    pub option_fn: FnId,
    pub result_fn: FnId,
    /// Expression ids are `0..expr_count`.
    pub expr_count: u32,
    /// Where `core` starts.
    pub core: CoreStart,
    /// `core::PanicInfo` and `core::PanicReason`, which the panic function
    /// and the compiler's checks use (ADR 0052, 0053).
    pub panic_info: StructId,
    pub panic_reason: EnumId,
    /// `core::arch::Vector`, the enum whose variants name the vectors a
    /// handler serves, found by path as `reset` is (ADR 0084).
    pub vector: EnumId,
    /// The enum with `#[interrupts]`, which lists the chip's interrupts
    /// (ADR 0089): the first in the order of the enums' ids, and `None` for a
    /// program without one.
    pub chip_interrupts: Option<EnumId>,
    /// The interrupt handlers, in the order of their ids; a vector has at
    /// most one. Their `kind` holds the vector.
    pub handlers: Vec<FnId>,
    /// Every source file, indexed by its id: the program's in the order of
    /// ADR 0049, then `core`'s (ADR 0052).
    pub files: Vec<FileDef>,
}

/// A branch of an `if comptime` (ADR 0143): the block after the condition,
/// or what follows `else`.
#[derive(Clone, Copy, Debug)]
pub struct ComptimeBranch {
    /// The function whose body holds the `if`: for one written in a length
    /// or a type computed at compile time, the body that computes it.
    pub fn_id: FnId,
    pub span: Span,
    /// The `if` it is a branch of.
    pub if_id: ExprId,
    /// The value of the condition that takes it: `true` for the block after
    /// the condition, `false` for what follows `else`.
    pub value: bool,
}

/// A source file, as panic locations name it (ADR 0053), with what turns
/// a span into a line and a column without the source text.
#[derive(Debug)]
pub struct FileDef {
    /// Relative to the root file's directory, with `/` between names
    /// (ADR 0049): `main.ers`, `uart/regs.ers`; `rt/core.ers` for `core`'s
    /// root (ADR 0052).
    pub name: String,
    /// The offset of the first byte of each line, the first line's 0.
    pub lines: Vec<u32>,
}

impl FileDef {
    /// The file named `name`, holding `text`.
    pub fn new(name: &str, text: &str) -> FileDef {
        let starts = text
            .bytes()
            .enumerate()
            .filter(|&(_, byte)| byte == b'\n')
            .map(|(i, _)| u32::try_from(i + 1).expect("source files are limited to 4 GiB"));
        FileDef {
            name: name.to_owned(),
            lines: std::iter::once(0).chain(starts).collect(),
        }
    }

    /// The line and the column of the byte at `offset`, both counted from
    /// 1, the column in bytes (ADR 0053).
    pub fn line_column(&self, offset: u32) -> (u32, u32) {
        let line = self.lines.partition_point(|&start| start <= offset);
        let column = offset - self.lines[line - 1] + 1;
        (line as u32, column)
    }
}

/// Where `core`'s part starts in the lists of the HIR, whose items are
/// lowered after the program's (ADR 0052).
#[derive(Clone, Copy, Debug)]
pub struct CoreStart {
    /// The root of `core`: every module from it on is `core`'s.
    pub module: ModuleId,
    /// The first expression id of `core`.
    pub expr: u32,
    pub never_in_memory: usize,
    pub types_in_memory: usize,
    pub computed_uses: usize,
    pub unsized_types: usize,
    pub peripherals_by_value: usize,
    pub volatile_peripherals: usize,
    pub applications: usize,
    /// The index of `core`'s root file in `Hir::files`: every file from it
    /// on is `core`'s.
    pub file: usize,
}

impl Hir {
    /// Whether `module` is a module of `core` (ADR 0052).
    pub fn in_core(&self, module: ModuleId) -> bool {
        module.0 >= self.core.module.0
    }

    /// The function of `core` that makes the types of `builtin` (ADR 0139).
    pub fn builtin_fn(&self, builtin: BuiltinEnum) -> FnId {
        match builtin {
            BuiltinEnum::Option => self.option_fn,
            BuiltinEnum::Result => self.result_fn,
        }
    }

    /// The type expression of the function that makes `builtin`: the
    /// definition that every instance of it is made from (ADR 0139). `None`
    /// if `core` does not write one, which the unit test of `core`'s
    /// declarations rules out.
    pub fn builtin_made(&self, builtin: BuiltinEnum) -> Option<MadeTypeId> {
        let maker = self.builtin_fn(builtin);
        let found = self
            .made_types
            .iter()
            .position(|made| made.maker == maker)?;
        Some(MadeTypeId(found as u32))
    }

    /// Where the first byte of `span` is: its file, its line and its
    /// column, both counted from 1, the column in bytes (ADR 0053).
    pub fn location(&self, span: Span) -> (&FileDef, u32, u32) {
        let file = &self.files[span.file.index()];
        let (line, column) = file.line_column(span.lo);
        (file, line, column)
    }

    /// The HIR of the program, as `--emit=hir` shows it: `core` left out
    /// (ADR 0052). Its fields are those of `Hir`, in its order, but for
    /// those about `core` (where it starts, the ids of `PanicInfo` and
    /// `PanicReason`, `Vector`, `chip_interrupts`), the table of files, which
    /// only turns the spans shown into lines and columns, `handlers`, which
    /// the `kind` of each function says, `array_types`, `reference_types`,
    /// `param_type_spans` and `comptime_branches`.
    pub fn dump(&self) -> String {
        struct Hir<'a> {
            modules: &'a [ModuleDef],
            structs: Vec<&'a StructDef>,
            bit_structs: Vec<&'a BitStructDef>,
            enums: Vec<&'a EnumDef>,
            made_types: Vec<&'a MadeTypeDef>,
            fns: Vec<&'a Fn>,
            consts: Vec<&'a ConstDef>,
            statics: Vec<&'a StaticDef>,
            comptime_blocks: Vec<FnId>,
            memory: Option<&'a MemoryMap>,
            peripheral_types: Vec<&'a PeripheralTypeDef>,
            peripherals: Vec<&'a PeripheralDef>,
            never_in_memory: &'a [NeverInMemory],
            types_in_memory: &'a [TypeInMemory],
            computed_uses: &'a [ComputedUse],
            unsized_types: &'a [UnsizedType],
            peripherals_by_value: &'a [PeripheralByValue],
            volatile_peripherals: &'a [VolatilePeripheral],
            applications: &'a [(Span, Ty)],
            entry: FnId,
            panic: FnId,
            expr_count: u32,
        }
        // `made_types` is left out of a program without one, so that the
        // dumps of programs that make no type are those they were before
        // ADR 0129.
        impl fmt::Debug for Hir<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                let mut dump = f.debug_struct("Hir");
                dump.field("modules", &self.modules)
                    .field("structs", &self.structs)
                    .field("bit_structs", &self.bit_structs)
                    .field("enums", &self.enums);
                if !self.made_types.is_empty() {
                    dump.field("made_types", &self.made_types);
                }
                dump.field("fns", &self.fns)
                    .field("consts", &self.consts)
                    .field("statics", &self.statics)
                    .field("comptime_blocks", &self.comptime_blocks)
                    .field("memory", &self.memory)
                    .field("peripheral_types", &self.peripheral_types)
                    .field("peripherals", &self.peripherals)
                    .field("never_in_memory", &self.never_in_memory)
                    .field("types_in_memory", &self.types_in_memory)
                    .field("computed_uses", &self.computed_uses)
                    .field("unsized_types", &self.unsized_types)
                    .field("peripherals_by_value", &self.peripherals_by_value)
                    .field("volatile_peripherals", &self.volatile_peripherals)
                    .field("applications", &self.applications)
                    .field("entry", &self.entry)
                    .field("panic", &self.panic)
                    .field("expr_count", &self.expr_count)
                    .finish()
            }
        }
        let core = self.core;
        let program = Hir {
            modules: &self.modules[..core.module.0 as usize],
            structs: (self.structs.iter())
                .filter(|s| !self.in_core(s.module))
                .collect(),
            bit_structs: (self.bit_structs.iter())
                .filter(|s| !self.in_core(s.module))
                .collect(),
            enums: (self.enums.iter())
                .filter(|e| !self.in_core(e.module))
                .collect(),
            made_types: (self.made_types.iter())
                .filter(|m| !self.in_core(m.module))
                .collect(),
            fns: (self.fns.iter())
                .filter(|f| !self.in_core(f.module))
                .collect(),
            consts: (self.consts.iter())
                .filter(|c| !self.in_core(c.module))
                .collect(),
            statics: (self.statics.iter())
                .filter(|s| !self.in_core(s.module))
                .collect(),
            comptime_blocks: (self.comptime_blocks.iter().copied())
                .filter(|&id| !self.in_core(self.fn_(id).module))
                .collect(),
            memory: self.memory.as_ref(),
            peripheral_types: (self.peripheral_types.iter())
                .filter(|p| !self.in_core(p.module))
                .collect(),
            peripherals: (self.peripherals.iter())
                .filter(|p| !self.in_core(p.module))
                .collect(),
            never_in_memory: &self.never_in_memory[..core.never_in_memory],
            types_in_memory: &self.types_in_memory[..core.types_in_memory],
            computed_uses: &self.computed_uses[..core.computed_uses],
            unsized_types: &self.unsized_types[..core.unsized_types],
            peripherals_by_value: &self.peripherals_by_value[..core.peripherals_by_value],
            volatile_peripherals: &self.volatile_peripherals[..core.volatile_peripherals],
            applications: &self.applications[..core.applications],
            entry: self.entry,
            panic: self.panic,
            expr_count: core.expr,
        };
        format!("{program:#?}\n")
    }

    pub fn fns(&self) -> impl Iterator<Item = (FnId, &Fn)> {
        self.fns
            .iter()
            .enumerate()
            .map(|(i, f)| (FnId(i as u32), f))
    }

    pub fn module(&self, id: ModuleId) -> &ModuleDef {
        &self.modules[id.0 as usize]
    }

    pub fn fn_(&self, id: FnId) -> &Fn {
        &self.fns[id.0 as usize]
    }

    /// Whether `f` is a requirement of a generic function or a body written
    /// in one, which belongs to the function's signature with all its
    /// `comptime` arguments (`Fn::signature_args`, ADR 0149).
    pub fn is_part_of_requirement(&self, f: &Fn) -> bool {
        f.generic_of.is_some_and(|generic| {
            f.signature_args == Some(self.fn_(generic).comptime_params.len())
        })
    }

    /// How many of the `comptime` parameters of `f`, a function written in a
    /// made type, come from its type: those of the function that makes it,
    /// which are the first of `f`'s, before its receiver and its own (ADR
    /// 0130). 0 for any other function.
    pub fn made_prefix(&self, f: &Fn) -> usize {
        f.made_type().map_or(0, |made| {
            self.fn_(self.made_types[made.0 as usize].maker)
                .comptime_params
                .len()
        })
    }

    /// The name of the variant that `vector` is, of `core::arch::Vector` or of
    /// the chip's list.
    pub fn vector_name(&self, vector: HandlerVector) -> &str {
        &self.enums[vector.enum_id.0 as usize].variants[vector.variant as usize].name
    }

    /// Whether `vector` is a variant of `core::arch::Vector`, which the target
    /// describes (`Target::vector`), and not one of the chip's list, which
    /// only its value describes (ADR 0089).
    pub fn is_core_vector(&self, vector: HandlerVector) -> bool {
        vector.enum_id == self.vector
    }

    /// How dumps write `vector` after `at` (ADR 0089): a variant of `Vector`
    /// by its name, as ADR 0084 has it, and one of the chip's list with its
    /// enum's path, since a vector is told by its enum and variant.
    pub fn vector_path(&self, vector: HandlerVector) -> String {
        let name = self.vector_name(vector);
        if self.is_core_vector(vector) {
            name.to_owned()
        } else {
            format!("{}::{name}", self.enums[vector.enum_id.0 as usize].name)
        }
    }

    pub fn struct_(&self, id: StructId) -> &StructDef {
        &self.structs[id.0 as usize]
    }

    pub fn bit_struct(&self, id: BitStructId) -> &BitStructDef {
        &self.bit_structs[id.0 as usize]
    }

    pub fn const_(&self, id: ConstId) -> &ConstDef {
        &self.consts[id.0 as usize]
    }

    pub fn static_(&self, id: StaticId) -> &StaticDef {
        &self.statics[id.0 as usize]
    }

    pub fn peripheral_type(&self, id: PeripheralTypeId) -> &PeripheralTypeDef {
        &self.peripheral_types[id.0 as usize]
    }

    pub fn peripheral(&self, id: PeripheralId) -> &PeripheralDef {
        &self.peripherals[id.0 as usize]
    }

    /// Whether the field `index` of the struct `def` is visible from
    /// `module`: a private one where a private item of the struct's module
    /// would be, a `pub` one wherever the struct is reachable (ADR 0050).
    /// The definition comes from `Queries::struct_def`.
    pub fn field_visible(&self, def: &StructDef, index: usize, module: ModuleId) -> bool {
        self.field_visible_as(def, def.fields[index].vis, module)
    }

    /// `field_visible` for a field of `def` written with `vis`: what is
    /// asked of a made struct whose members are not computed, whose names and
    /// visibilities are those of its expression (ADR 0148).
    pub fn field_visible_as(&self, def: &StructDef, vis: Visibility, module: ModuleId) -> bool {
        match vis {
            Visibility::Private => is_within(&self.modules, module, def.module),
            Visibility::Pub => def.reachable_from(module),
        }
    }

    /// Whether the field `index` of the bit-field struct `id` is visible
    /// from `module`, by the rule of a struct's fields (ADR 0050, 0059).
    pub fn bit_field_visible(&self, id: BitStructId, index: usize, module: ModuleId) -> bool {
        let def = self.bit_struct(id);
        match def.fields[index].vis {
            Visibility::Private => is_within(&self.modules, module, def.module),
            Visibility::Pub => def.reachable_from(module),
        }
    }

    /// Whether the register `index` of the peripheral type `id` is visible
    /// from `module`, by the rule of fields: a private one where a private
    /// item of the type's module would be, a `pub` one wherever the type is
    /// reachable, whatever peripheral it is seen through (ADR 0050, 0058).
    pub fn register_visible(&self, id: PeripheralTypeId, index: usize, module: ModuleId) -> bool {
        let def = self.peripheral_type(id);
        match def.entries[index].vis {
            Visibility::Private => is_within(&self.modules, module, def.module),
            Visibility::Pub => def.reachable_from(module),
        }
    }
}

/// Whether `inner` is `outer` or a module inside it, in the module tree
/// `modules`: where the private items of `outer` are visible (ADR 0050).
pub(crate) fn is_within(modules: &[ModuleDef], inner: ModuleId, outer: ModuleId) -> bool {
    let mut at = Some(inner);
    while let Some(module) = at {
        if module == outer {
            return true;
        }
        at = modules[module.0 as usize].parent;
    }
    false
}

/// A module: the root, one declared with `mod` (ADR 0049), or the root of
/// `core` (ADR 0052), which has no parent either.
#[derive(Debug)]
pub struct ModuleDef {
    /// Empty for the root module; `core` for the root of `core`.
    pub name: String,
    /// Its path, as diagnostics show it: `uart::regs`; empty for the root
    /// module. The modules of `core` start with `core`, as every module
    /// names them (`core::builtins`).
    pub path: String,
    /// `None` for the root module and the root of `core`.
    pub name_span: Option<Span>,
    /// `None` for the root module and the root of `core`.
    pub parent: Option<ModuleId>,
    /// `Pub` for the root module, which every module is inside, and for
    /// the root of `core`.
    pub vis: Visibility,
}

impl ModuleDef {
    /// How diagnostics name it: "module `uart::regs`", "module `core`", or
    /// "the root module".
    pub fn describe(&self) -> String {
        if self.path.is_empty() {
            "the root module".to_owned()
        } else {
            format!("module `{}`", self.path)
        }
    }
}

/// `const NAME: Type = value;` (ADR 0029). The value is computed by running
/// `init`, a body of its own whose return value is the constant.
#[derive(Debug)]
pub struct ConstDef {
    pub name: String,
    /// Its path from the root module, as diagnostics and dumps show it:
    /// `uart::BASE`, or its name in the root module (ADR 0049).
    pub path: String,
    pub name_span: Span,
    pub module: ModuleId,
    pub vis: Visibility,
    pub ty: Ty,
    pub init: FnId,
}

/// `static NAME: Type = value;` or `static mut` (ADR 0030): one object in
/// memory, whose initial value is computed by running `init`. An `extern
/// static` is defined outside the program, and has no `init`.
#[derive(Debug)]
pub struct StaticDef {
    pub name: String,
    /// Its path from the root module, as diagnostics and dumps show it
    /// (ADR 0049).
    pub path: String,
    /// Its symbol (ADR 0051): its path joined by dots, or its own name in
    /// the root module, with `#[export]` or for an `extern static`.
    pub symbol: String,
    pub name_span: Span,
    pub module: ModuleId,
    pub vis: Visibility,
    pub mutable: bool,
    pub ty: Ty,
    pub ty_span: Span,
    /// `None` exactly for an `extern static`.
    pub init: Option<FnId>,
    /// `#[align(N)]`, with the span of `N` (ADR 0030).
    pub align: Option<(ArrayLen, Span)>,
}

/// The `memory` block (ADR 0057): the regions of the address space, and
/// the region each of the code, the data and the stack is placed in. Its
/// values are computed at compile time in the scope of the block's module,
/// as `#[align(N)]` arguments are.
#[derive(Debug)]
pub struct MemoryMap {
    /// From `memory` to its `}`.
    pub span: Span,
    /// In source order, each name once.
    pub regions: Vec<RegionDef>,
    pub code: Placement,
    pub data: Placement,
    pub stack: Placement,
    /// The stack's size, with the span of its expression.
    pub stack_size: (ArrayLen, Span),
}

/// `region NAME { origin: E, size: E }` (ADR 0057), each value with the
/// span of its expression.
#[derive(Debug)]
pub struct RegionDef {
    pub name: String,
    pub name_span: Span,
    pub origin: (ArrayLen, Span),
    pub size: (ArrayLen, Span),
    /// From `region` to its `}`.
    pub span: Span,
}

/// Where `code`, `data` or `stack` is placed (ADR 0057).
#[derive(Clone, Copy, Debug)]
pub struct Placement {
    /// Indexes [`MemoryMap::regions`].
    pub region: usize,
    /// From the placement's word to the region's name: `stack in RAM`.
    pub span: Span,
}

/// `peripheral NAME { registers }` (ADR 0058): a device's registers, a
/// type that only a peripheral and the pointee of a pointer have. Its
/// values are computed at compile time in the scope of its module, as
/// those of the `memory` block are.
#[derive(Debug)]
pub struct PeripheralTypeDef {
    /// Its path from the root module, as diagnostics and dumps show the
    /// type (ADR 0049).
    pub path: String,
    pub name_span: Span,
    pub module: ModuleId,
    pub vis: Visibility,
    /// The modules it is reachable from, in id order, as a struct's
    /// (ADR 0050): its `pub` registers are visible there.
    pub reachable: Vec<ModuleId>,
    /// Registers, register arrays and clusters, in source order; a name
    /// declared twice was reported (ADR 0064).
    pub entries: Vec<EntryDef>,
    /// The functions of the type, in the order of its `impl` blocks and, within
    /// one, as written (ADR 0113).
    pub fns: Vec<FnId>,
}

impl PeripheralTypeDef {
    /// Whether a path written in `module` can name it (ADR 0050).
    pub fn reachable_from(&self, module: ModuleId) -> bool {
        self.reachable.contains(&module)
    }
}

/// An entry of a peripheral type (ADR 0058, 0064): a register, which is a
/// register array when its type is an array, or a cluster, which is a
/// cluster array when its type is an array.
#[derive(Debug)]
pub struct EntryDef {
    pub name: String,
    /// The span of its name.
    pub span: Span,
    /// Private unless written `pub`, as a field (ADR 0050, 0058).
    pub vis: Visibility,
    pub kind: EntryKind,
    /// A register's type, or an array of one; a cluster's type, a
    /// `Ty::Peripheral`, or an array of one. `{error}` when what is written
    /// is no such type, which was reported.
    pub ty: Ty,
    pub ty_span: Span,
    /// From the start of its peripheral, with the span of its expression.
    pub offset: (ArrayLen, Span),
    /// The distance between the elements of an entry that is an array, with
    /// the span of its expression; written on no other (ADR 0064).
    pub step: Option<(ArrayLen, Span)>,
    /// The alternate group named after `in`, with the span of its name: a
    /// label of the peripheral type, which names no item (ADR 0061).
    pub group: Option<(String, Span)>,
}

/// What an entry of a peripheral type is (ADR 0064).
#[derive(Debug)]
pub enum EntryKind {
    /// `[pub] ACCESS NAME: Type at OFFSET [step STEP] [READ_EFFECT]`.
    Register {
        access: AccessMode,
        /// What a read of it does, with the span of its words (ADR 0060).
        read_effect: Option<(ReadEffect, Span)>,
    },
    /// `[pub] NAME: Type at OFFSET [step STEP]`: it has no access mode or
    /// read effect, its registers have theirs.
    Cluster,
}

impl EntryDef {
    /// The register's access mode; `None` for a cluster.
    pub fn access(&self) -> Option<AccessMode> {
        match self.kind {
            EntryKind::Register { access, .. } => Some(access),
            EntryKind::Cluster => None,
        }
    }

    /// The register's read effect, with the span of its words; `None` for a
    /// cluster.
    pub fn read_effect(&self) -> Option<(ReadEffect, Span)> {
        match self.kind {
            EntryKind::Register { read_effect, .. } => read_effect,
            EntryKind::Cluster => None,
        }
    }

    /// Whether it is a cluster or a cluster array.
    pub fn is_cluster(&self) -> bool {
        matches!(self.kind, EntryKind::Cluster)
    }
}

/// `peripheral NAME: Type at ADDRESS;` (ADR 0058): an instance of a
/// peripheral type at an address, a place named like a static, with no
/// storage of its own.
#[derive(Debug)]
pub struct PeripheralDef {
    /// Its path from the root module, as diagnostics and dumps show it
    /// (ADR 0049).
    pub path: String,
    pub name_span: Span,
    pub module: ModuleId,
    pub vis: Visibility,
    /// The peripheral type it is of, `Ty::Peripheral`; `{error}` when what
    /// is written is no peripheral type, which was reported.
    pub ty: Ty,
    pub ty_span: Span,
    /// With the span of its expression.
    pub address: (ArrayLen, Span),
    /// The peripheral named after `over`, whose device this one is another
    /// view of, with the span of its path (ADR 0066); `None` without it,
    /// or when the path names no peripheral, which was reported.
    pub over: Option<(PeripheralId, Span)>,
}

/// A peripheral type written where a value would have it (ADR 0058), at
/// one of the positions where `[T]` would need a size (ADR 0031).
#[derive(Clone, Copy, Debug)]
pub struct PeripheralByValue {
    /// The span of the type's path.
    pub span: Span,
    /// The peripheral type written.
    pub ty: Ty,
    pub position: UnsizedPosition,
}

/// `*mut volatile T`, `*const volatile T`, `&volatile T` or `&mut volatile T`
/// with `T` a peripheral type (ADR 0058, 0110).
#[derive(Clone, Copy, Debug)]
pub struct VolatilePeripheral {
    /// The span of the pointer type.
    pub span: Span,
    /// The pointer or reference type, as lowered: without `volatile`.
    pub ty: Ty,
}

/// A `!` written where memory would have its type (ADR 0034).
#[derive(Clone, Copy, Debug)]
pub struct NeverInMemory {
    /// The span of the `!`.
    pub span: Span,
    pub position: NeverPosition,
}

/// A `type` written where memory would have its type: `type` is no type of
/// memory (ADR 0125).
#[derive(Clone, Copy, Debug)]
pub struct TypeInMemory {
    /// The span of the type written.
    pub span: Span,
    pub position: NeverPosition,
}

/// A type computed at compile time (`Ty::Computed`), written at `position`:
/// its value is `type`, `!` or `[T]` there only if the position allows it,
/// which type checking finds out (ADR 0031, 0034, 0125).
#[derive(Clone, Copy, Debug)]
pub struct ComputedUse {
    /// The span of the type written.
    pub span: Span,
    /// The `Ty::Computed`.
    pub ty: Ty,
    pub position: UnsizedPosition,
    /// Where a reference may not be, if the position is one: what
    /// `Lowerer::ref_with` records for a reference written there (ADR 0105),
    /// so that a type computed to be a reference is judged as the one written
    /// is (ADR 0132). `None` where a reference may be, and inside a reference
    /// type written where none may be, which is reported once, whole.
    pub reference: Option<ReferencePosition>,
}

/// Where a `!` would be the type of memory (ADR 0034).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NeverPosition {
    Pointee,
    /// The referent of a reference (ADR 0105).
    Referent,
    /// The element type of a slice, `[T]` (ADR 0031).
    SliceElement,
    Element,
    Field,
    /// A type of a variant's payload (ADR 0039); `!` is one (ADR 0138).
    Payload,
    /// A type argument of `Option` or `Result`, which is a payload type
    /// (ADR 0045); `!` is one (ADR 0138).
    TypeArgument,
    /// The type of a `static` or `extern static`.
    Static,
    Const,
    /// The type of a register of a peripheral type (ADR 0058).
    Register,
    /// The type of a field of a bit-field struct (ADR 0059).
    BitField,
    /// The operand of `size_of`, `align_of` or `offset_of`, named.
    LayoutQuery(&'static str),
}

impl NeverPosition {
    /// Whether `!` is a type at this position: a payload type, written as
    /// such or as a type argument of `Option` or `Result` (ADR 0138).
    pub fn is_payload_type(self) -> bool {
        matches!(self, NeverPosition::Payload | NeverPosition::TypeArgument)
    }
}

/// A reference type written where none may be (ADR 0105, "Where a
/// reference may be"): the outermost reference of a written type that is in
/// such a position, so a type written once is recorded once.
#[derive(Clone, Copy, Debug)]
pub struct ReferenceType {
    /// The span of the reference type.
    pub span: Span,
    /// The reference type, as lowered.
    pub ty: Ty,
    pub position: ReferencePosition,
}

/// Where a reference type may not be written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReferencePosition {
    /// Any position of memory: a field, an element, a static, a pointee.
    Memory(NeverPosition),
    /// The type of a `mut` parameter: a reference is bound once (ADR 0094).
    MutParameter,
    /// The type of a `let mut`, or of a `mut` binding in a pattern.
    MutVariable,
}

/// A `[T]` written where a size is needed (ADR 0031).
#[derive(Clone, Copy, Debug)]
pub struct UnsizedType {
    /// The span of the `[T]`.
    pub span: Span,
    /// The type written, `[T]`.
    pub ty: Ty,
    pub position: UnsizedPosition,
}

/// Where a `[T]` would need a size (ADR 0031): any position of memory but
/// the pointee of a pointer, or the type of a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnsizedPosition {
    Memory(NeverPosition),
    Variable,
    Parameter,
    Return,
    Cast,
}

/// What a body that runs at compile time computes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comptime {
    /// The value of a constant.
    Const(ConstId),
    /// The initial value of a static.
    Static(StaticId),
    /// A `comptime { ... }` item.
    Block,
    /// The value of a variant, by index, of the enum's integer type
    /// (ADR 0035).
    Discriminant(EnumId, u32),
    /// An end of the bits of a field, by index, of a bit-field struct, a
    /// `u32` (ADR 0059).
    Bits(BitStructId, u32),
    /// The default of a field, by index, of a bit-field struct, of the
    /// field's type (ADR 0059).
    Default(BitStructId, u32),
    /// A `usize` the program needs at compile time: an array length, a
    /// repeat count, the argument of `#[align]`, a value of the `memory`
    /// block (ADR 0057), a register's offset or a peripheral's address
    /// (ADR 0058).
    Value,
    /// A type written with a part computed at compile time: a path to a
    /// constant, a call (ADR 0125). Its value is of type `type`.
    Type,
    /// The condition of a `#[copy(e)]`, a `bool` (ADR 0131).
    Copy,
    /// A requirement of a generic function, a `bool` (ADR 0149).
    Requirement,
}

/// `#[copy]` or `#[copy(e)]` on a struct or an enum with payloads (ADR 0096,
/// 0131).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CopyAttr {
    /// The span of the attribute.
    pub span: Span,
    pub cond: CopyCond,
}

/// The condition of `#[copy]`: a `bool` required at compile time (ADR 0029,
/// 0131), known when it is `true` or `false` written, or when the attribute has
/// no argument (`true`), else computed by a body of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyCond {
    Known(bool),
    /// A body of type `bool`; for a made type, part of the function that makes
    /// it, evaluated in each instance.
    Comptime(FnId),
}

/// `struct Name { field: Type, ... }` (ADR 0021)
#[derive(Debug)]
pub struct StructDef {
    /// Its path from the root module, `uart::Config`, or its name in the
    /// root module: how diagnostics and dumps show the type (ADR 0049).
    pub name: String,
    pub name_span: Span,
    pub module: ModuleId,
    pub vis: Visibility,
    /// The modules it is reachable from, in id order: those where a path
    /// written would name it and be usable, through a `pub use` too
    /// (ADR 0050). Its `pub` fields are visible there.
    pub reachable: Vec<ModuleId>,
    /// Set when the struct is lowered; for a made struct, once its members are
    /// computed (ADR 0129).
    pub fields: FieldDefs,
    /// `#[packed]`: alignment 1, no padding (ADR 0022).
    pub packed: bool,
    /// `#[align(N)]`, with the span of `N` (ADR 0022).
    pub align: Option<(ArrayLen, Span)>,
    /// `#[copy]` or `#[copy(e)]` (ADR 0096, 0131): its values are copy when the
    /// condition is true, which `ty::copy-field-not-copy` makes true.
    pub copy: Option<CopyAttr>,
    /// `#[linear]`, with the span of the attribute: its values must be
    /// consumed (ADR 0101).
    pub linear: Option<Span>,
    /// The functions of the type, in the order of its `impl` blocks and, within
    /// one, as written (ADR 0113).
    pub fns: Vec<FnId>,
}

/// A struct or an enum written as an expression, the final expression of the
/// function that makes it (ADR 0129). Its members are lowered once, whatever
/// the instances of the function: its field and payload types, the bodies of
/// its variants' values and of whatever its members compute name the
/// function's `comptime` parameters, which an instance binds, and `Self`, a
/// `Ty::Computed` whose body is the expression itself. The members see the
/// items of the module and no variable of the function.
#[derive(Debug)]
pub struct MadeTypeDef {
    /// The function whose final expression it is.
    pub maker: FnId,
    /// The span of `struct` or `enum`, where the diagnostics about the type
    /// are located.
    pub keyword: Span,
    /// The span of the whole expression: what is written in it is the type's
    /// members, which are checked when they are computed (ADR 0129).
    pub span: Span,
    /// The module of the function, where the names of its members are looked
    /// up and its visibility is judged.
    pub module: ModuleId,
    /// The modules it is reachable from, in id order: where its function is
    /// visible, `pub use` and `pub` modules included (ADR 0129, 0050). Its
    /// `pub` fields are visible there.
    pub reachable: Vec<ModuleId>,
    pub kind: MadeTypeKind,
    /// The functions written in it, in order (ADR 0130): lowered once, as
    /// the members are, and checked only in the instances a call makes.
    pub fns: Vec<FnId>,
    /// The span of each of `fns` from its first attribute to the end of its
    /// body: what is written there is the function's, not a member of the type.
    pub fn_spans: Vec<Span>,
}

#[derive(Debug)]
pub enum MadeTypeKind {
    /// `struct { field: Type, ... }`, with the attributes written before it,
    /// as a declared struct has them (`StructDef`). An `#[align(N)]` is a body
    /// of the function that makes the type: it is evaluated in each instance.
    Struct {
        fields: Vec<FieldDef>,
        packed: bool,
        align: Option<(ArrayLen, Span)>,
        copy: Option<CopyAttr>,
        linear: Option<Span>,
    },
    /// `enum: Int { Variant = value, ... }`: each variant's value is a body
    /// of type `Int`, part of the function that makes the type. `copy` is
    /// `#[copy]`, if written (an enum with payloads only).
    Enum {
        int: IntTy,
        int_span: Span,
        variants: Vec<VariantDef>,
        copy: Option<CopyAttr>,
    },
}

impl StructDef {
    /// Whether a path written in `module` can name it (ADR 0050).
    pub fn reachable_from(&self, module: ModuleId) -> bool {
        self.reachable.contains(&module)
    }
}

/// The fields of a struct, read as a slice. A declared struct has them from
/// its lowering. A made struct exists, with its number, before its members
/// are computed (ADR 0129), and `Queries` sets them once, when they are: the
/// definition is shared by everything that holds the type, so the cell is set
/// through a shared reference. Until it is set it reads as no fields, which no
/// reader meets: the queries that give a type to a reader compute its members
/// first (a read before that fails a `debug_assert`). A reader that walks
/// types it was not given, through pointers, may meet one whose members are
/// being computed: it reads them with `computed`, which is `None` until they
/// are set.
#[derive(Default)]
pub struct FieldDefs(std::sync::OnceLock<Vec<FieldDef>>);

impl FieldDefs {
    /// Fields not computed yet, those of a made struct.
    pub fn unset() -> FieldDefs {
        FieldDefs::default()
    }

    /// Sets the fields, once; a second call changes nothing.
    pub fn set(&self, fields: Vec<FieldDef>) {
        let _ = self.0.set(fields);
    }

    /// The fields, or `None` while they are not computed: for a reader that
    /// can be handed a type whose members are being computed, a made type
    /// that holds a pointer to itself, through the types that point back.
    pub fn computed(&self) -> Option<&[FieldDef]> {
        self.0.get().map(Vec::as_slice)
    }
}

impl From<Vec<FieldDef>> for FieldDefs {
    fn from(fields: Vec<FieldDef>) -> FieldDefs {
        FieldDefs(std::sync::OnceLock::from(fields))
    }
}

impl std::ops::Deref for FieldDefs {
    type Target = [FieldDef];

    fn deref(&self) -> &[FieldDef] {
        // Read before the members were computed: a reader that was handed the
        // type too early would see a struct without fields, silently.
        debug_assert!(
            self.0.get().is_some(),
            "the fields of a made struct are read before its members are computed"
        );
        self.0.get().map_or(&[], Vec::as_slice)
    }
}

/// Printed as the list of fields, as a `Vec` is.
impl fmt::Debug for FieldDefs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.0.get().map_or(&[][..], Vec::as_slice), f)
    }
}

/// `struct Name: Int { field: Type at BITS, ... }` (ADR 0059): fields at
/// bits of an integer type, which it is stored as. Its values, the bits
/// and the defaults of its fields, are computed at compile time in the
/// scope of its module, as a peripheral type's are.
#[derive(Debug)]
pub struct BitStructDef {
    /// Its path from the root module, as diagnostics and dumps show the
    /// type (ADR 0049).
    pub path: String,
    pub name_span: Span,
    pub module: ModuleId,
    pub vis: Visibility,
    /// The modules it is reachable from, in id order, as a struct's
    /// (ADR 0050): its `pub` fields are visible there.
    pub reachable: Vec<ModuleId>,
    /// Its type, with the integer type written after `:`; `u8` when that
    /// is no `u8`, `u16`, `u32` or `u64`, which was reported.
    pub ty: BitStructTy,
    /// The span of the type written after `:`.
    pub int_span: Span,
    /// In source order; a name declared twice was reported.
    pub fields: Vec<BitFieldDef>,
    /// The functions of the type, in the order of its `impl` blocks and, within
    /// one, as written (ADR 0113).
    pub fns: Vec<FnId>,
}

impl BitStructDef {
    /// Whether a path written in `module` can name it (ADR 0050).
    pub fn reachable_from(&self, module: ModuleId) -> bool {
        self.reachable.contains(&module)
    }
}

/// `[pub] name: Type at BITS [READ_EFFECT] [WRITE_EFFECT] [= default]`, a
/// field of a bit-field struct (ADR 0059, 0060).
#[derive(Debug)]
pub struct BitFieldDef {
    pub name: String,
    /// The span of its name.
    pub span: Span,
    /// Private unless written `pub`, as a struct's field (ADR 0050).
    pub vis: Visibility,
    pub ty: Ty,
    pub ty_span: Span,
    /// Its lowest bit, or its only one, with the span of its expression: a
    /// `u32` known for a literal, or else computed by a body of its own
    /// (`Comptime::Bits`).
    pub low: (ArrayLen, Span),
    /// Its highest bit, written after `..=`, likewise.
    pub high: Option<(ArrayLen, Span)>,
    /// With the span of its words.
    pub read_effect: Option<(ReadEffect, Span)>,
    /// With the span of its words.
    pub write_effect: Option<(WriteEffect, Span)>,
    /// `read` or `write` written before its name, with the span of the
    /// word; never `ReadWrite` (ADR 0065).
    pub access: Option<(AccessMode, Span)>,
    /// The body computing its default, a value of its type
    /// (`Comptime::Default`), with the span of the default's expression.
    pub default: Option<(FnId, Span)>,
}

impl BitFieldDef {
    /// The span of its bits, from its low end to its high one.
    pub fn bits_span(&self) -> Span {
        match self.high {
            Some((_, high)) => self.low.1.to(high),
            None => self.low.1,
        }
    }
}

/// `enum Name: Type { Variant = value, ... }` (ADR 0035): named values of
/// an integer type, which the enum is stored as; or, if a variant carries a
/// payload, an aggregate of a tag of that type and the values of the
/// variant it holds (ADR 0039). Also an `Option(T)` or `Result(T, E)`, made
/// from the definition in `core` (ADR 0139), which points nowhere: its spans
/// are `None`.
#[derive(Debug)]
pub struct EnumDef {
    /// Its path from the root module, or its name in the root module, as
    /// a struct's (ADR 0049).
    pub name: String,
    /// `None` for an instance of `core::Option` or `core::Result` and for
    /// no other enum (`of_core`).
    pub name_span: Option<Span>,
    /// The root module and `pub` for an enum of `core`'s two functions,
    /// whose name is in every module (ADR 0049).
    pub module: ModuleId,
    pub vis: Visibility,
    /// The modules it is reachable from, in id order, as a struct's
    /// (ADR 0050): its variants are visible there. Empty for an enum of
    /// `core`'s two functions, which is reachable from every module.
    pub reachable: Vec<ModuleId>,
    /// Whether a function made it, `Option(T)` and `Result(T, E)` included, and
    /// not a declaration (ADR 0129, 0139): no path names its variants, only
    /// `.V` does (ADR 0140, `variant_to_write`).
    pub made: bool,
    pub ty: EnumTy,
    /// Set when the enum is lowered; for a made enum, once its members are
    /// computed (ADR 0129).
    pub variants: Variants,
    /// `#[copy]` or `#[copy(e)]` on an enum with payloads (ADR 0096, 0131).
    /// `None` for an `Option(T)` or a `Result(T, E)`, which are copy when their
    /// arguments are (their condition is not read yet), and for an enum without
    /// payloads, which is copy whatever this says.
    pub copy: Option<CopyAttr>,
    /// The functions of the enum, in the order of its `impl` blocks and,
    /// within one, as written; they share its namespace with its variants
    /// (ADR 0113). None for an `Option(T)` or a `Result(T, E)`.
    pub fns: Vec<FnId>,
}

/// The variants of an enum, read as a slice. A declared enum has them from its
/// lowering. A made enum exists, with its number, before its members are
/// computed (ADR 0129), and `Queries` sets them once, when they are: the
/// definition is shared by everything that holds the type, as a made struct's
/// (`FieldDefs`). Until it is set it reads as no variants, which no reader
/// meets: the queries that give a type to a reader compute its members first (a
/// read before that fails a `debug_assert`). A reader that walks types it was
/// not given, through pointers, may meet one whose members are being computed:
/// it reads them with `computed`, which is `None` until they are set.
#[derive(Default)]
pub struct Variants(std::sync::OnceLock<Vec<VariantDef>>);

impl Variants {
    /// Variants not computed yet, those of a made enum.
    pub fn unset() -> Variants {
        Variants::default()
    }

    /// Sets the variants, once; a second call changes nothing.
    pub fn set(&self, variants: Vec<VariantDef>) {
        let _ = self.0.set(variants);
    }

    /// The variants, or `None` while they are not computed (`FieldDefs::computed`).
    pub fn computed(&self) -> Option<&[VariantDef]> {
        self.0.get().map(Vec::as_slice)
    }
}

impl From<Vec<VariantDef>> for Variants {
    fn from(variants: Vec<VariantDef>) -> Variants {
        Variants(std::sync::OnceLock::from(variants))
    }
}

impl std::ops::Deref for Variants {
    type Target = [VariantDef];

    fn deref(&self) -> &[VariantDef] {
        debug_assert!(
            self.0.get().is_some(),
            "the variants of a made enum are read before its members are computed"
        );
        self.0.get().map_or(&[], Vec::as_slice)
    }
}

/// Printed as the list of variants, as a `Vec` is.
impl fmt::Debug for Variants {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.0.get().map_or(&[][..], Vec::as_slice), f)
    }
}

impl EnumDef {
    /// Whether it is an instance of `core::Option` or `core::Result`
    /// (ADR 0139), made from their definitions in `core`: no diagnostic points
    /// into `core`, so it has no span of its own, its variants are shown as `.V`
    /// and its values are known. Every other enum, declared or made by a function of
    /// the program, has the span of its name or of its `enum` keyword.
    pub fn of_core(&self) -> bool {
        self.name_span.is_none()
    }

    /// Whether a path written in `module` can name it, so that `.V` may
    /// name its variants there (ADR 0050).
    pub fn reachable_from(&self, module: ModuleId) -> bool {
        self.of_core() || self.reachable.contains(&module)
    }

    /// How diagnostics and dumps name its variant `index` where they identify
    /// it: `E::V`, `Slot(u8)::V` for a made enum, or `.V` for a variant of
    /// `Option` or `Result` (ADR 0044, 0139, 0140).
    pub fn variant_path(&self, index: usize) -> String {
        let variant = &self.variants[index].name;
        if self.of_core() {
            format!(".{variant}")
        } else {
            format!("{}::{variant}", self.name)
        }
    }

    /// How a diagnostic shows variant `index` where it shows what to write, in
    /// a pattern or an example: `E::V` for a declared enum, `.V` for one a
    /// function made, which no path names in a pattern (ADR 0140).
    pub fn variant_to_write(&self, index: usize) -> String {
        if self.made {
            format!(".{}", self.variants[index].name)
        } else {
            self.variant_path(index)
        }
    }
}

#[derive(Debug)]
pub struct VariantDef {
    pub name: String,
    /// The span of its name; `None` in an instance of `core`'s two functions.
    pub span: Option<Span>,
    /// The types of its payload values, in order; empty without payload
    /// (ADR 0039).
    pub payload: Vec<PayloadDef>,
    pub value: VariantValue,
}

/// The value of a variant (ADR 0035).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VariantValue {
    /// Computed by a body of its own.
    Comptime(FnId),
    /// Known without evaluation, as those of `Option` and `Result` are
    /// (ADR 0045).
    Known(u64),
}

/// One value of a variant's payload (ADR 0039).
#[derive(Debug)]
pub struct PayloadDef {
    /// The span of its written type; `None` in an instance of `core`'s two
    /// functions.
    pub span: Option<Span>,
    pub ty: Ty,
}

/// An enum with type arguments, known to the compiler (ADR 0045).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinEnum {
    /// `Option(T)`: `None = 0`, `Some(T) = 1`.
    Option,
    /// `Result(T, E)`: `Ok(T) = 0`, `Err(E) = 1`.
    Result,
}

impl BuiltinEnum {
    pub fn from_name(name: &str) -> Option<BuiltinEnum> {
        match name {
            "Option" => Some(BuiltinEnum::Option),
            "Result" => Some(BuiltinEnum::Result),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            BuiltinEnum::Option => "Option",
            BuiltinEnum::Result => "Result",
        }
    }

    /// How it is written with its type arguments, named as ADR 0045 does.
    pub fn written(self) -> &'static str {
        match self {
            BuiltinEnum::Option => "Option(T)",
            BuiltinEnum::Result => "Result(T, E)",
        }
    }

    /// How many type arguments it takes.
    pub fn arity(self) -> usize {
        match self {
            BuiltinEnum::Option => 1,
            BuiltinEnum::Result => 2,
        }
    }

    /// The names of the variant whose payload `?` gives, `Some` or `Ok`, and
    /// of the one it returns, `None` or `Err` (ADR 0046): `?` finds them by
    /// name in the definition in `core` (ADR 0139).
    fn try_names(self) -> (&'static str, &'static str) {
        match self {
            BuiltinEnum::Option => ("Some", "None"),
            BuiltinEnum::Result => ("Ok", "Err"),
        }
    }

    /// The indices, among the `variants` of an enum it made, of the variant
    /// whose payload `?` gives and of the one it returns; `None` if one is
    /// missing, which the unit test of `core`'s declarations rules out.
    pub fn try_variants(self, variants: &[VariantDef]) -> Option<(u32, u32)> {
        let (success, failure) = self.try_names();
        let index = |name: &str| variants.iter().position(|variant| variant.name == name);
        Some((index(success)? as u32, index(failure)? as u32))
    }
}

#[derive(Debug)]
pub struct FieldDef {
    pub name: String,
    pub span: Span,
    /// Private unless written `pub` (ADR 0050).
    pub vis: Visibility,
    pub ty: Ty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FnKind {
    Plain,
    Entry,
    Panic,
    /// `#[naked]` (ADR 0079): no code of the compiler's, its body is one
    /// `asm` expression.
    Naked,
    /// `interrupt fn ... at VECTOR` (ADR 0084), which the hardware runs.
    Interrupt(HandlerVector),
}

/// The vector an interrupt handler serves (ADR 0084).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandlerVector {
    /// The enum the path after `at` names a variant of: `core::arch::Vector`
    /// or an enum with `#[interrupts]` (ADR 0089).
    pub enum_id: EnumId,
    /// The index of that variant in the enum.
    pub variant: u32,
    /// The path after `at`.
    pub span: Span,
}

#[derive(Debug)]
pub struct Fn {
    /// The function's name as declared; for a body run at compile time,
    /// what it computes.
    pub name: String,
    /// Its path from the root module, as diagnostics and dumps show it
    /// (ADR 0049).
    pub path: String,
    /// Its symbol (ADR 0051): its path joined by dots, or its own name in
    /// the root module, with `#[export]` or for an `extern fn`. `None` for
    /// a body run at compile time, which is never emitted.
    pub symbol: Option<String>,
    pub name_span: Span,
    /// The module its code is written in, where its names are looked up.
    pub module: ModuleId,
    /// Private for a body run at compile time, which nothing names.
    pub vis: Visibility,
    pub kind: FnKind,
    /// `unsafe fn` (ADR 0119): a call to it is an unsafe operation. Only a
    /// plain function with a body is; its body is not an `unsafe` block.
    pub is_unsafe: bool,
    /// Declared `comptime fn` (ADR 0147): it runs only in the evaluator, as
    /// its instances do.
    pub is_comptime_fn: bool,
    pub ret: Ty,
    /// Span of the written return type; `None` when it was omitted.
    pub ret_span: Option<Span>,
    /// Parameters are the first `param_count` locals, in order.
    pub param_count: usize,
    pub locals: Vec<Local>,
    /// `None` for an `extern fn`, defined outside the program (ADR 0026).
    pub body: Option<Block>,
    pub span: Span,
    /// A function of `core` (ADR 0052), which holds the runtime support
    /// functions (ADR 0020): LLVM must not turn its code into calls to
    /// them.
    pub runtime: bool,
    /// A body run only at compile time, never part of the program.
    pub comptime: Option<Comptime>,
    /// `#[align(N)]` (ADR 0087), with the span of `N`.
    pub align: Option<(ArrayLen, Span)>,
    /// `#[stack(N)]` (ADR 0122), with the span of `N`.
    pub stack: Option<(ArrayLen, Span)>,
    /// The type a function of a type belongs to, and the form of its
    /// receiver (ADR 0113). `None` for any other function.
    pub owner: Option<FnOwner>,
    /// The parameters written `comptime`, in order (ADR 0126): the locals
    /// whose values an instance is given. A function with one is generic.
    pub comptime_params: Vec<LocalId>,
    /// The requirements written after `where` (ADR 0149), in order. Only a
    /// generic function has any.
    pub requirements: Vec<Requirement>,
    /// For a body run at compile time that is part of a generic function
    /// (a type computed from its parameters, a length, a value): that
    /// function. Its instance is that of the function it is part of, and
    /// has the same arguments (ADR 0126).
    pub generic_of: Option<FnId>,
    /// For a body run at compile time that is lowered inside the type of a
    /// `comptime` parameter of a generic function, nested bodies too: how
    /// many `comptime` parameters come before that parameter, a maker's
    /// first ones among them. The body depends on that many arguments and no
    /// more, so its instance has those and the same key at a call, in an
    /// instance and in a function of a made type (ADR 0136). A requirement,
    /// nested bodies too, has the number of all the `comptime` parameters:
    /// it belongs to the signature with all of them (ADR 0149). `None` for
    /// any other body.
    pub signature_args: Option<usize>,
}

/// One requirement of a generic function (ADR 0149).
#[derive(Clone, Debug)]
pub struct Requirement {
    /// The body that computes it, a `bool` of kind
    /// [`Comptime::Requirement`], which is part of the function.
    pub body: FnId,
    /// Its source, as `ty::requirement-not-met` quotes it.
    pub text: String,
}

/// What makes a function a function of a type (ADR 0113).
#[derive(Clone, Copy, Debug)]
pub struct FnOwner {
    /// The type of its `impl`, `Self` in its signature and body. For a
    /// function of a made type, the body that computes the type in the
    /// instance (`Ty::Computed`, ADR 0130).
    pub ty: Ty,
    /// How the first parameter is written, if it is a receiver: that
    /// parameter is then a local named `self`.
    pub receiver: Option<ReceiverKind>,
    /// The made type the function is written in, if it is one of those
    /// (ADR 0130): then its first locals are the `comptime` parameters of the
    /// function that makes the type, in order, which an instance holds with
    /// the type's arguments, and `comptime_params` begins with them.
    pub made: Option<MadeTypeId>,
}

impl Fn {
    /// Whether this is a type function: a function whose declared return type
    /// is `type` (ADR 0125). It runs only in the evaluator.
    pub fn is_type_fn(&self) -> bool {
        self.comptime.is_none() && self.body.is_some() && self.ret == Ty::Type
    }

    /// Whether the body runs only at compile time: a constant's, a static's,
    /// a `comptime` block's, a value's, a type function's (ADR 0125), or
    /// that of a function declared `comptime fn` (ADR 0147).
    pub fn is_compile_time(&self) -> bool {
        self.comptime.is_some() || self.is_comptime_fn || self.is_type_fn()
    }

    /// Whether the function has `comptime` parameters: it is checked and
    /// built only in its instances (ADR 0126). So is a function of a made
    /// type, whatever its parameters: its instances hold the arguments of its
    /// type, and only a call makes one (ADR 0130).
    pub fn is_generic(&self) -> bool {
        !self.comptime_params.is_empty() || self.made_type().is_some()
    }

    /// The made type the function is written in (ADR 0130).
    pub fn made_type(&self) -> Option<MadeTypeId> {
        self.owner.and_then(|owner| owner.made)
    }

    /// Whether the function, or the function it is part of, is generic: its
    /// instances carry the values of `comptime` arguments.
    pub fn has_instances(&self) -> bool {
        self.is_generic() || self.generic_of.is_some()
    }

    /// The made type this body computes if it is `Self` in the members of
    /// one: a body of a type whose only expression is the made type's own
    /// (ADR 0129).
    pub fn made_self(&self) -> Option<MadeTypeId> {
        let body = self.body.as_ref()?;
        match body.tail.as_deref()?.kind {
            ExprKind::MadeType(id) if self.comptime == Some(Comptime::Type) => {
                body.stmts.is_empty().then_some(id)
            }
            _ => None,
        }
    }

    pub fn local(&self, id: LocalId) -> &Local {
        &self.locals[id.0 as usize]
    }

    pub fn params(&self) -> &[Local] {
        &self.locals[..self.param_count]
    }

    /// The variables of the function that are in the code that was checked
    /// (ADR 0143), in the order of `locals`: all of them, but those declared
    /// in the branches that `taken` leaves out.
    pub fn checked_locals<'a>(&'a self, taken: &TakenBranches) -> Vec<(LocalId, &'a Local)> {
        let mut left_out = HashSet::new();
        if let Some(body) = &self.body {
            left_out = body.checked_declared_locals(&TakenBranches::default());
            for id in body.checked_declared_locals(taken) {
                left_out.remove(&id);
            }
        }
        (self.locals.iter().enumerate())
            .map(|(index, local)| (LocalId(index as u32), local))
            .filter(|(id, _)| !left_out.contains(id))
            .collect()
    }

    /// The variables that the MIR of the body has locals for, those declared
    /// in the code built (ADR 0143): `checked_locals`, without those declared
    /// in code that is evaluated in a body of its own, a `comptime` operand,
    /// the condition of an `if comptime` being one, and the argument of a
    /// `comptime` parameter. `is_argument` says which expressions are such
    /// arguments, which type checking records.
    pub fn built_locals(
        &self,
        taken: &TakenBranches,
        is_argument: impl std::ops::Fn(ExprId) -> bool,
    ) -> HashSet<LocalId> {
        let mut built: HashSet<LocalId> = (self.checked_locals(taken).into_iter())
            .map(|(id, _)| id)
            .collect();
        if let Some(body) = &self.body {
            body.walk_checked(taken, &mut |e| {
                e.remove_locals_built_apart(is_argument(e.id), taken, &mut built);
            });
        }
        built
    }
}

#[derive(Debug)]
pub struct Local {
    pub name: String,
    pub ty: Ty,
    pub mutable: bool,
    /// Span of the name where it is declared.
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ty {
    Unit,
    Never,
    Bool,
    Int(IntTy),
    Ptr(Ptr),
    /// `&T` or `&mut T` (ADR 0105); the referent is leaked like pointees.
    Ref(Ref),
    /// `[T; N]`; the element type is leaked like pointee types.
    Array(&'static Ty, ArrayLen),
    /// `[T]`, of a length known only at run time; only the pointee of a
    /// pointer, which is then a slice (ADR 0031). Leaked likewise.
    Slice(&'static Ty),
    Struct(StructTy),
    /// A bit-field struct (ADR 0059): a scalar, stored as its integer
    /// type.
    BitStruct(BitStructTy),
    Enum(EnumTy),
    /// `Option(T)` or `Result(T, E)` as written (ADR 0045); normalizing it
    /// makes it the enum it is for its arguments.
    Applied(Applied),
    /// A peripheral type (ADR 0058): the type of a peripheral, or the
    /// pointee of a pointer, never the type of a value.
    Peripheral(PeripheralTy),
    /// `type`, the type of types (ADR 0125): its values exist only at
    /// compile time.
    Type,
    /// A type written with a part computed at compile time (ADR 0125): the
    /// value of the body of this function, of type `type`. Normalizing it
    /// gives the type it denotes, as it does for an array length.
    Computed(FnId),
    /// Produced only by the type checker after reporting an error, so one
    /// mistake does not cascade into more. Compatible with every type.
    Error,
}

/// `Option(T)` or `Result(T, E)` before normalization; the arguments are
/// leaked like pointee types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Applied {
    pub builtin: BuiltinEnum,
    pub args: &'static [Ty],
}

/// The length of an array: known, or computed at compile time by a body of
/// its own (ADR 0029). Types are normalized before use, so that only known
/// lengths are compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrayLen {
    Known(u64),
    Comptime(FnId),
}

impl ArrayLen {
    /// The length of a normalized type.
    pub fn known(self) -> u64 {
        match self {
            ArrayLen::Known(len) => len,
            ArrayLen::Comptime(_) => unreachable!("types are normalized before use"),
        }
    }
}

impl fmt::Display for ArrayLen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArrayLen::Known(len) => write!(f, "{len}"),
            ArrayLen::Comptime(_) => f.write_str("_"),
        }
    }
}

/// A struct type. The name is carried along (leaked, like pointee types)
/// so that types display on their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StructTy {
    pub id: StructId,
    pub name: &'static str,
}

/// A bit-field struct type (ADR 0059), with the integer type it is stored
/// as; its name is carried along like a struct's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BitStructTy {
    pub id: BitStructId,
    pub name: &'static str,
    pub int: IntTy,
}

/// A peripheral type (ADR 0058), its name carried along like a struct's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeripheralTy {
    pub id: PeripheralTypeId,
    pub name: &'static str,
}

/// An enum type (ADR 0035), with its integer type, which it is stored as,
/// or which is its tag's when it has payloads (ADR 0039). The name is
/// carried along like a struct's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnumTy {
    pub id: EnumId,
    pub name: &'static str,
    pub int: IntTy,
    /// A variant carries a payload: the enum is an aggregate, not its
    /// integer type (ADR 0039).
    pub payloads: bool,
}

/// A raw pointer type (ADR 0013).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ptr {
    pub mutable: bool,
    pub volatile: bool,
    pub pointee: &'static Ty,
}

/// A reference type (ADR 0105), volatile or not (ADR 0110).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ref {
    pub mutable: bool,
    pub volatile: bool,
    pub referent: &'static Ty,
}

impl Ty {
    /// `&referent`, `&mut referent`, `&volatile referent` or `&mut volatile
    /// referent`; leaked like `ptr`.
    pub fn reference(mutable: bool, volatile: bool, referent: Ty) -> Ty {
        Ty::Ref(Ref {
            mutable,
            volatile,
            referent: Box::leak(Box::new(referent)),
        })
    }

    /// Pointee types are leaked so that `Ty` stays `Copy`; a compiler run is
    /// short and the number of distinct pointer types is tiny.
    pub fn ptr(mutable: bool, volatile: bool, pointee: Ty) -> Ty {
        Ty::Ptr(Ptr {
            mutable,
            volatile,
            pointee: Box::leak(Box::new(pointee)),
        })
    }

    pub fn array(elem: Ty, len: u64) -> Ty {
        Ty::array_of(elem, ArrayLen::Known(len))
    }

    pub fn array_of(elem: Ty, len: ArrayLen) -> Ty {
        Ty::Array(Box::leak(Box::new(elem)), len)
    }

    /// `[elem]`, the pointee of a slice.
    pub fn slice(elem: Ty) -> Ty {
        Ty::Slice(Box::leak(Box::new(elem)))
    }

    /// The element type of a slice, `*const [T]` or `*mut [T]` (ADR 0031).
    pub fn slice_elem(self) -> Option<Ty> {
        match self {
            Ty::Ptr(Ptr {
                pointee: Ty::Slice(elem),
                ..
            }) => Some(**elem),
            _ => None,
        }
    }

    /// `Option(T)` or `Result(T, E)`, as written.
    pub fn applied(builtin: BuiltinEnum, args: Vec<Ty>) -> Ty {
        Ty::Applied(Applied {
            builtin,
            args: Box::leak(args.into_boxed_slice()),
        })
    }

    /// Whether every array length in the type is known, and every
    /// `Option(T)` and `Result(T, E)` is the enum it is (ADR 0045).
    pub fn is_normal(self) -> bool {
        match self {
            Ty::Array(elem, len) => matches!(len, ArrayLen::Known(_)) && elem.is_normal(),
            Ty::Slice(elem) => elem.is_normal(),
            Ty::Ptr(ptr) => ptr.pointee.is_normal(),
            Ty::Ref(r) => r.referent.is_normal(),
            Ty::Applied(_) | Ty::Computed(_) => false,
            _ => true,
        }
    }

    /// Arrays, structs, slices and enums with payloads: values made of
    /// other values. A slice is an address and a length (ADR 0031); an
    /// enum with payloads, a tag and the values of a variant (ADR 0039),
    /// as `Option(T)` and `Result(T, E)` are (ADR 0045).
    pub fn is_aggregate(self) -> bool {
        matches!(
            self,
            Ty::Array(..)
                | Ty::Struct(_)
                | Ty::Enum(EnumTy { payloads: true, .. })
                | Ty::Applied(_)
        ) || self.slice_elem().is_some()
    }
}

impl fmt::Display for Ptr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mutability = if self.mutable { "mut" } else { "const" };
        let volatile = if self.volatile { " volatile" } else { "" };
        write!(f, "*{mutability}{volatile} {}", self.pointee)
    }
}

impl fmt::Display for Ref {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mutability = if self.mutable { "mut " } else { "" };
        let volatile = if self.volatile { "volatile " } else { "" };
        write!(f, "&{mutability}{volatile}{}", self.referent)
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ty::Unit => f.write_str("()"),
            Ty::Never => f.write_str("!"),
            Ty::Bool => f.write_str("bool"),
            Ty::Int(int) => write!(f, "{int}"),
            Ty::Ptr(ptr) => write!(f, "{ptr}"),
            Ty::Ref(r) => write!(f, "{r}"),
            Ty::Array(elem, len) => write!(f, "[{elem}; {len}]"),
            Ty::Slice(elem) => write!(f, "[{elem}]"),
            Ty::Struct(s) => f.write_str(s.name),
            Ty::BitStruct(s) => f.write_str(s.name),
            Ty::Enum(e) => f.write_str(e.name),
            Ty::Peripheral(p) => f.write_str(p.name),
            Ty::Type => f.write_str("type"),
            // Shown as an unknown length is: not yet computed.
            Ty::Computed(_) => f.write_str("_"),
            Ty::Applied(applied) => {
                let args: Vec<String> = applied.args.iter().map(Ty::to_string).collect();
                write!(f, "{}({})", applied.builtin.name(), args.join(", "))
            }
            Ty::Error => f.write_str("{error}"),
        }
    }
}

#[derive(Debug)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub tail: Option<Box<Expr>>,
    pub span: Span,
}

#[derive(Debug)]
pub enum Stmt {
    Let {
        local: LocalId,
        init: Expr,
    },
    /// `semi` is the span of the statement's `;`, if written.
    Expr {
        expr: Expr,
        semi: Option<Span>,
    },
}

#[derive(Debug)]
pub struct Expr {
    pub id: ExprId,
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug)]
pub enum ExprKind {
    Int(u64),
    Byte(u8),
    /// `b"..."` (ADR 0031): a place in read-only memory, holding its bytes.
    ByteString(Vec<u8>),
    Bool(bool),
    Unit,
    /// A constant (ADR 0029): a value, not a place.
    Const(ConstId),
    /// A static (ADR 0030): a place.
    Static(StaticId),
    /// A peripheral (ADR 0058): a place of its peripheral type.
    Peripheral(PeripheralId),
    /// `Enum::Variant`, by index (ADR 0035): a value, not a place, like a
    /// constant. With its arguments, `Enum::Variant(args)`, if written with
    /// parentheses: the values of its payload, in order (ADR 0039).
    Variant(EnumId, u32, Option<Vec<Expr>>),
    /// `.Variant`, with the span of its name, or `.Variant(args)`: a
    /// variant of the enum that is the expected type, which the type
    /// checker resolves (ADR 0044). Otherwise as `Variant`.
    ContextVariant(String, Span, Option<Vec<Expr>>),
    /// `comptime expr`, evaluated at compile time (ADR 0029).
    Comptime(Box<Expr>),
    /// `[a, b, c]`
    Array(Vec<Expr>),
    /// `[value; N]`
    Repeat(Box<Expr>, ArrayLen),
    Local(LocalId),
    /// The value of the `comptime` parameter number `n` (in the order of
    /// the function's `comptime` parameters) of the instance being checked or
    /// built (ADR 0126): a constant of the instance, in the generic function
    /// and in the bodies computed at compile time that are part of it.
    ComptimeParam(u32),
    Call {
        callee: FnId,
        args: Vec<Expr>,
    },
    /// `Name { field: value, ... }`: field indices with their values, in
    /// the order written, which is the order they are evaluated in.
    StructLit(StructTy, Vec<(u32, Expr)>),
    /// `Name { field: value, ... }` or `Name { field: value, .. }` of a
    /// bit-field struct (ADR 0059), as `StructLit` with the span of each
    /// field's name, where the check of its value is located, and the span
    /// of `..` if written: the fields it leaves out take their defaults, or
    /// for a field with a write effect the value whose write has no effect.
    BitStructLit(BitStructTy, Vec<(u32, Span, Expr)>, Option<Span>),
    /// `base.field`; the type checker resolves the field.
    Field(Box<Expr>, String, Span),
    /// `receiver.name(args)` (ADR 0114): the type checker finds the function
    /// `name` of the type of `receiver` and makes the receiver its first
    /// argument; `name_span` is the span of the name.
    MethodCall {
        receiver: Box<Expr>,
        name: String,
        name_span: Span,
        args: Vec<Expr>,
    },
    /// `assert(cond)` or `assert(cond, msg)`, built in (ADR 0029, 0031),
    /// with the span of `assert`, where its check is located (ADR 0053).
    Assert(Box<Expr>, Option<Box<Expr>>, Span),
    /// `len(s)`, built in (ADR 0031): the length of a slice.
    Len(Box<Expr>),
    /// `end(e)`, built in (ADR 0102): ends the value of a `#[linear]` struct.
    End(Box<Expr>),
    /// `is_copy(t)` (ADR 0131), `is_integer(t)` or another query on a type
    /// (ADR 0145), built in: what the query answers for the type `t`, a
    /// `bool` known at compile time.
    TypeQuery(TypeQuery, Box<Expr>),
    /// `has_field(t, name)` or another query on a member of the type `t`
    /// (ADR 0148), built in: known at compile time. `name` is the identifier
    /// as written, which is not resolved: only the type says what it names,
    /// as seen from the module of the function whose body this is.
    MemberQuery {
        query: MemberQuery,
        ty: Box<Expr>,
        name: String,
        /// The number of the parameter that `fn_param` asks for, a `usize`;
        /// `None` for every other query.
        index: Option<Box<Expr>>,
    },
    /// `slice(p, n)`, built in (ADR 0031): a slice of `n` elements from `p`.
    Slice(Box<Expr>, Box<Expr>),
    /// `compile_error(msg)`, built in (ADR 0144): checking it is an error,
    /// and its type is `!`. The argument, written at `argument`, is read by
    /// HIR lowering and is no code: it is neither checked nor evaluated.
    /// `message` is its bytes if it is a borrowed byte string literal,
    /// `&b"..."`, and `None` for anything else, which type checking reports.
    CompileError {
        message: Option<Vec<u8>>,
        argument: Span,
    },
    /// `size_of(T)`, a `usize` constant.
    SizeOf(Ty),
    /// `align_of(T)`, a `usize` constant.
    AlignOf(Ty),
    /// `offset_of(T, field)`, a `usize` constant; the type checker resolves
    /// the field.
    OffsetOf(Ty, String, Span),
    Unary(UnOp, Box<Expr>),
    /// `*ptr`
    Deref(Box<Expr>),
    /// `base[index]`, with the span of the `[`, where the bounds check is
    /// located (ADR 0053).
    Index(Box<Expr>, Box<Expr>, Span),
    /// `base[from..to]`, `base[from..]` or `base[..to]` (ADR 0108), a place of
    /// type `[T]`; `open` is the span of the `[`, where the checks are
    /// located (ADR 0053).
    Subslice {
        base: Box<Expr>,
        from: Option<Box<Expr>>,
        to: Option<Box<Expr>>,
        open: Span,
    },
    /// `operand?` (ADR 0046): the payload of an `Option`'s `Some` or a
    /// `Result`'s `Ok`, or else a return of its `.None` or `.Err(x)`; with
    /// the span of the `?`, where the check of its tag is located
    /// (ADR 0053).
    Try(Box<Expr>, Span),
    /// `&raw const place` or `&raw mut place`
    AddrOf {
        mutable: bool,
        place: Box<Expr>,
    },
    /// `&place` or `&mut place` (ADR 0105); with `volatile`, `&volatile e` or
    /// `&mut volatile e`, which only the type of a reference is (ADR 0125).
    /// With `place` a type, the reference type: type checking decides.
    Ref {
        mutable: bool,
        volatile: bool,
        place: Box<Expr>,
    },
    /// A type written where a value is expected, whose parts are all known
    /// when names are resolved: a struct, a bit-field struct, an enum, a
    /// peripheral type, a built-in type name, `type`, `!` (ADR 0125). Its
    /// value is the type, perhaps with array lengths still to compute.
    TypeValue(Ty),
    /// `*const e`, `*mut e`, `*const volatile e` or `*mut volatile e`, with
    /// `e` a type (ADR 0125).
    PtrTy {
        mutable: bool,
        volatile: bool,
        pointee: Box<Expr>,
    },
    /// `Option(e)` or `Result(e, f)` with expressions as arguments
    /// (ADR 0045, 0125): the built-in enum those types make.
    AppliedTy(BuiltinEnum, Vec<Expr>),
    /// The path of a type position that names a function or a static, which
    /// is no type (ADR 0125): the type checker reports it, saying what the
    /// path names.
    NotAType(&'static str),
    /// `lhs op rhs`, with the span of the operator, where a division's
    /// check is located (ADR 0053).
    Binary(BinOp, Box<Expr>, Box<Expr>, Span),
    Logical(LogicalOp, Box<Expr>, Box<Expr>),
    /// `expr as ty`; the span is the written type's.
    Cast(Box<Expr>, Ty, Span),
    Assign(Box<Expr>, Box<Expr>),
    /// `place op= value`, with the span of the operator, as `Binary`.
    CompoundAssign(BinOp, Box<Expr>, Box<Expr>, Span),
    Block(Block),
    /// `critical { .. }`: the block, run with interrupts masked (ADR 0078,
    /// 0086).
    Critical(Block),
    /// `unsafe { .. }`: a block in which unsafe operations are allowed
    /// (ADR 0119). Typed, evaluated and built as `Block` is.
    Unsafe(Block),
    If {
        /// Whether it is an `if comptime`, as the parser marked it
        /// (ADR 0143): no later layer looks at the form of `cond`.
        comptime: bool,
        cond: Box<Expr>,
        then: Block,
        else_: Option<Box<Expr>>,
    },
    /// `while cond decreases variant { body }`; the variant is optional
    /// (ADR 0154).
    While {
        cond: Box<Expr>,
        variant: Option<Box<LoopVariant>>,
        body: Block,
    },
    /// `loop decreases variant { body }`; the variant is optional
    /// (ADR 0154).
    Loop {
        variant: Option<Box<LoopVariant>>,
        body: Block,
    },
    /// `for NAME: TYPE in start..end { body }` (ADR 0152): `local` is the
    /// variable, declared for the body only, and the bounds are checked
    /// against its type, written at `ty_span`. Its value is `()`.
    For {
        local: LocalId,
        ty_span: Span,
        start: Box<Expr>,
        end: Box<Expr>,
        body: Block,
    },
    /// `match scrutinee { arms }` (ADR 0037), with the span of the keyword,
    /// where the check of an enum's value is located (ADR 0053).
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<Arm>,
        keyword: Span,
    },
    /// Leaves the loop expression `target` (a `loop`, `while` or `for`).
    Break {
        target: ExprId,
        value: Option<Box<Expr>>,
    },
    Continue {
        target: ExprId,
    },
    Return(Option<Box<Expr>>),
    /// `asm("template", operands, options(...))` (ADR 0079).
    Asm(Box<Asm>),
    /// The type that the made type expression `id` makes in the instance
    /// being checked or built (ADR 0129): the final expression of its
    /// function, and the body `Self` computes in its members.
    MadeType(MadeTypeId),
    /// `Self { field: value, ... }` in a function of the made struct `id`
    /// (ADR 0130): field indices among its fields, with their values, in the
    /// order written, as `StructLit`. The struct is the one the instance's
    /// type is, which type checking finds.
    MadeStructLit(MadeTypeId, Vec<(u32, Expr)>),
    /// `Self::Variant` in a function of the made enum `id`, by index, with its
    /// arguments if written with parentheses (ADR 0130): as `Variant`, of the
    /// enum the instance's type is.
    MadeVariant(MadeTypeId, u32, Option<Vec<Expr>>),
    /// `A::name(args)`, or `A::name` without parentheses, where `A` is a
    /// constant of type `type` or a `comptime` parameter of type `type`, alone
    /// or behind a path of modules (ADR 0130). `ty` is the body computing the
    /// type value, written at `ty_span`; what `name` is, a function of the
    /// type, or a variant of the enum it is, is found by type checking in each
    /// instance, which records it.
    TypePath {
        ty: Ty,
        ty_span: Span,
        name: String,
        name_span: Span,
        args: Option<Vec<Expr>>,
    },
    /// `A { field: value, ... }`, with `A` as in `TypePath` (ADR 0130): each
    /// field by its name, with the span of the name, in the order written;
    /// type checking finds the struct and the index of each field. `rest` is
    /// the span of a `..` ending the literal.
    TypeLit {
        ty: Ty,
        ty_span: Span,
        fields: Vec<(String, Span, Expr)>,
        rest: Option<Span>,
    },
}

/// An `asm` expression (ADR 0079), with its names resolved: the type
/// checker checks the rest.
#[derive(Debug)]
pub struct Asm {
    /// The strings of the template, in order; the compiler joins them with
    /// line breaks.
    pub templates: Vec<StrLit>,
    /// In the order written: operands without a name, then named ones, then
    /// those with an explicit register and `clobber_abi` (ADR 0079).
    pub operands: Vec<AsmOperand>,
    pub options: Vec<AsmOption>,
}

/// `[name =] direction(where) ...`, `sym path`, `const expr` or
/// `clobber_abi("C")`, with its span, which starts at the name.
#[derive(Debug)]
pub struct AsmOperand {
    /// The name a template places the operand by, with its span.
    pub name: Option<(String, Span)>,
    pub kind: AsmOperandKind,
    pub span: Span,
}

#[derive(Debug)]
pub enum AsmOperandKind {
    /// `in(where) expr`
    In { reg: AsmReg, expr: Expr },
    /// `out(where) place` or `lateout(where) place`; `None` for `_`, which
    /// drops the value.
    Out {
        reg: AsmReg,
        late: bool,
        place: Option<Expr>,
    },
    /// `inout(where) expr`, and `=> place` or `=> _` after it: `out` is
    /// `None` when absent, `Some(None)` for `=> _`, `Some(Some(place))` for
    /// `=> place`. Without `=>`, `expr` is the place written back.
    InOut {
        reg: AsmReg,
        expr: Expr,
        out: Option<Option<Expr>>,
    },
    /// `sym path` or `sym entry`
    Sym(AsmSym),
    /// `const expr`: the expression is a `comptime` expression, whose value
    /// the operand is, as `comptime` gives it (ADR 0029).
    Const(Expr),
    /// `clobber_abi("C")`: the name of the ABI.
    ClobberAbi(StrLit),
}

/// Where an operand lives: `reg`, with the span of the word, a register the
/// compiler chooses, or the name of one, a string literal (ADR 0079).
#[derive(Debug)]
pub enum AsmReg {
    Class(Span),
    Explicit(StrLit),
}

/// What `sym` names (ADR 0079), by the path as an item is looked up.
#[derive(Clone, Copy, Debug)]
pub enum AsmSym {
    Fn(FnId),
    Static(StaticId),
    /// `entry`: the entry function (ADR 0083), which `Hir::entry` names once
    /// every function is lowered.
    Entry,
    /// An item that is neither: what it is, as a diagnostic says it, and the
    /// span of its path. The type checker reports it (`ty::asm-sym`).
    Other(&'static str, Span),
}

/// The variant of a `while` or a `loop` (ADR 0154): the expression, and the
/// span of the word `decreases`, where a failed check is located.
#[derive(Debug)]
pub struct LoopVariant {
    pub keyword: Span,
    pub expr: Expr,
}

/// `pattern => body`, an arm of a `match` (ADR 0037). A variable the
/// pattern binds exists in `body` only.
#[derive(Debug)]
pub struct Arm {
    pub pattern: Pattern,
    pub body: Expr,
}

#[derive(Debug)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

/// What a pattern matches (ADR 0037). Patterns run no code: a constant is
/// a value computed at compile time.
#[derive(Debug)]
pub enum PatternKind {
    /// `_`: every value.
    Wildcard,
    /// `let [mut] name: T`: every value, copied into `local`. `ty` is the
    /// type written at `ty_span`, the local's own unless an earlier
    /// alternative of an or-pattern declared it (ADR 0041).
    Binding {
        local: LocalId,
        ty: Ty,
        ty_span: Span,
    },
    /// An integer literal, or `-` and one: its magnitude.
    Int {
        value: u64,
        negated: bool,
    },
    /// `b'x'`, a `u8`.
    Byte(u8),
    Bool(bool),
    /// A constant, matching its value.
    Const(ConstId),
    /// `Enum::Variant`, by index, matching its value (ADR 0035, 0037), and
    /// the patterns of its payload values if written with parentheses,
    /// whatever their number (ADR 0040).
    Variant(EnumId, u32, Option<Vec<Pattern>>),
    /// `.Variant`, with the span of its name, or `.Variant(p, ...)`: a
    /// variant of the enum that is the type of its position, which the
    /// type checker resolves (ADR 0044). Otherwise as `Variant`.
    ContextVariant(PatternId, String, Span, Option<Vec<Pattern>>),
    /// `p | q | ...`, at any position; no alternative is an `Or`. Every
    /// alternative binds the same variables (ADR 0041).
    Or(Vec<Pattern>),
}

/// From a position holding a value of an enum with payloads, to one of the
/// payload values of its variant `variant` (ADR 0040).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PayloadStep {
    pub variant: u32,
    pub index: u32,
}

impl Pattern {
    /// The alternatives of an or-pattern, or the pattern itself.
    pub fn alternatives(&self) -> &[Pattern] {
        match &self.kind {
            PatternKind::Or(alternatives) => alternatives,
            _ => std::slice::from_ref(self),
        }
    }
}

/// The branch that each `if comptime` of one instance takes, by the id of
/// the `if` (ADR 0143), as type checking records it. The code that was
/// checked is all of a body but the branches not taken, and the walks of it
/// are given this. An `if` with nothing recorded, as every ordinary `if` is,
/// has both its branches in that code, so with nothing recorded the walk is
/// of the whole body.
#[derive(Default)]
pub struct TakenBranches {
    /// The value of the condition of each, which selects the branch, or
    /// `None` for a condition that failed, which selects none.
    conditions: HashMap<ExprId, Option<bool>>,
}

impl TakenBranches {
    /// Records that the condition of the `if comptime` `id` has the value
    /// `condition`, or, with `None`, that it failed.
    pub fn record(&mut self, id: ExprId, condition: Option<bool>) {
        self.conditions.insert(id, condition);
    }

    /// What is recorded of the condition of the `if` `id`, if anything is.
    pub fn condition(&self, id: ExprId) -> Option<Option<bool>> {
        self.conditions.get(&id).copied()
    }

    /// Of `then` and `else_`, the branches of the `if` `id`, those that are
    /// in the code that was checked.
    pub fn branches<'a>(
        &self,
        id: ExprId,
        then: &'a Block,
        else_: Option<&'a Expr>,
    ) -> (Option<&'a Block>, Option<&'a Expr>) {
        match self.condition(id) {
            None => (Some(then), else_),
            Some(Some(true)) => (Some(then), None),
            Some(Some(false)) => (None, else_),
            Some(None) => (None, None),
        }
    }
}

impl Expr {
    /// Calls `f` on this expression and every expression inside it, in
    /// source order. A pass with the tables of an instance wants
    /// `walk_checked`.
    pub fn walk<'a>(&'a self, f: &mut impl FnMut(&'a Expr)) {
        self.walk_checked(&TakenBranches::default(), f);
    }

    /// The expressions inside this one that are in a branch of an `if
    /// comptime` that `taken` does not record as taken (ADR 0143): the one
    /// the value of the condition leaves out, and both with a condition that
    /// failed or with nothing recorded, which no check reached.
    pub fn in_branches_not_taken(&self, taken: &TakenBranches) -> HashSet<ExprId> {
        let mut not_taken = HashSet::new();
        self.walk(&mut |e| {
            // One inside a branch not taken is in the set with all it holds,
            // as the walk comes to it after what holds it.
            if not_taken.contains(&e.id) {
                return;
            }
            let ExprKind::If {
                then,
                else_,
                comptime: true,
                ..
            } = &e.kind
            else {
                return;
            };
            let condition = taken.condition(e.id).flatten();
            let mut leave_out = |inner: &Expr| {
                not_taken.insert(inner.id);
            };
            if condition != Some(true) {
                then.walk(&mut leave_out);
            }
            if condition != Some(false)
                && let Some(else_) = else_
            {
                else_.walk(&mut leave_out);
            }
        });
        not_taken
    }

    /// `walk`, of the code that was checked: without what is in the branches
    /// that `taken` leaves out (ADR 0143).
    pub fn walk_checked<'a>(&'a self, taken: &TakenBranches, f: &mut impl FnMut(&'a Expr)) {
        f(self);
        match &self.kind {
            ExprKind::Int(_)
            | ExprKind::Byte(_)
            | ExprKind::ByteString(_)
            | ExprKind::Bool(_)
            | ExprKind::Unit
            | ExprKind::TypeValue(_)
            | ExprKind::NotAType(_)
            | ExprKind::SizeOf(_)
            | ExprKind::AlignOf(_)
            | ExprKind::OffsetOf(..)
            | ExprKind::CompileError { .. }
            | ExprKind::Const(_)
            | ExprKind::Static(_)
            | ExprKind::Peripheral(_)
            | ExprKind::Variant(_, _, None)
            | ExprKind::ContextVariant(_, _, None)
            | ExprKind::MadeVariant(_, _, None)
            | ExprKind::TypePath { args: None, .. }
            | ExprKind::Local(_)
            | ExprKind::ComptimeParam(_)
            | ExprKind::MadeType(_)
            | ExprKind::Continue { .. }
            | ExprKind::Break { value: None, .. }
            | ExprKind::Return(None) => {}
            ExprKind::Break { value: Some(e), .. } | ExprKind::Return(Some(e)) => {
                e.walk_checked(taken, f);
            }
            ExprKind::MethodCall { receiver, args, .. } => {
                receiver.walk_checked(taken, f);
                for arg in args {
                    arg.walk_checked(taken, f);
                }
            }
            ExprKind::Call { args, .. }
            | ExprKind::Array(args)
            | ExprKind::AppliedTy(_, args)
            | ExprKind::Variant(_, _, Some(args))
            | ExprKind::MadeVariant(_, _, Some(args))
            | ExprKind::TypePath {
                args: Some(args), ..
            }
            | ExprKind::ContextVariant(_, _, Some(args)) => {
                for arg in args {
                    arg.walk_checked(taken, f);
                }
            }
            ExprKind::TypeLit { fields, .. } => {
                for (_, _, value) in fields {
                    value.walk_checked(taken, f);
                }
            }
            ExprKind::Repeat(e, _)
            | ExprKind::Field(e, _, _)
            | ExprKind::Assert(e, None, _)
            | ExprKind::Len(e)
            | ExprKind::End(e)
            | ExprKind::TypeQuery(_, e)
            | ExprKind::Comptime(e)
            | ExprKind::PtrTy { pointee: e, .. }
            | ExprKind::Try(e, _) => e.walk_checked(taken, f),
            ExprKind::MemberQuery { ty, index, .. } => {
                ty.walk_checked(taken, f);
                if let Some(index) = index {
                    index.walk_checked(taken, f);
                }
            }
            ExprKind::Subslice { base, from, to, .. } => {
                base.walk_checked(taken, f);
                for bound in [from, to].into_iter().flatten() {
                    bound.walk_checked(taken, f);
                }
            }
            ExprKind::StructLit(_, fields) | ExprKind::MadeStructLit(_, fields) => {
                for (_, value) in fields {
                    value.walk_checked(taken, f);
                }
            }
            ExprKind::BitStructLit(_, fields, _) => {
                for (_, _, value) in fields {
                    value.walk_checked(taken, f);
                }
            }
            ExprKind::Unary(_, e)
            | ExprKind::Deref(e)
            | ExprKind::Cast(e, _, _)
            | ExprKind::AddrOf { place: e, .. }
            | ExprKind::Ref { place: e, .. } => e.walk_checked(taken, f),
            ExprKind::Binary(_, a, b, _)
            | ExprKind::Index(a, b, _)
            | ExprKind::Slice(a, b)
            | ExprKind::Assert(a, Some(b), _)
            | ExprKind::Logical(_, a, b)
            | ExprKind::Assign(a, b)
            | ExprKind::CompoundAssign(_, a, b, _) => {
                a.walk_checked(taken, f);
                b.walk_checked(taken, f);
            }
            ExprKind::Block(block) | ExprKind::Critical(block) | ExprKind::Unsafe(block) => {
                block.walk_checked(taken, f);
            }
            ExprKind::Loop { variant, body } => {
                if let Some(variant) = variant {
                    variant.expr.walk_checked(taken, f);
                }
                body.walk_checked(taken, f);
            }
            ExprKind::Asm(asm) => {
                for operand in &asm.operands {
                    operand.walk_checked(taken, f);
                }
            }
            ExprKind::If {
                cond, then, else_, ..
            } => {
                cond.walk_checked(taken, f);
                let (then, else_) = taken.branches(self.id, then, else_.as_deref());
                if let Some(then) = then {
                    then.walk_checked(taken, f);
                }
                if let Some(else_) = else_ {
                    else_.walk_checked(taken, f);
                }
            }
            ExprKind::While {
                cond,
                variant,
                body,
            } => {
                cond.walk_checked(taken, f);
                if let Some(variant) = variant {
                    variant.expr.walk_checked(taken, f);
                }
                body.walk_checked(taken, f);
            }
            ExprKind::For {
                start, end, body, ..
            } => {
                start.walk_checked(taken, f);
                end.walk_checked(taken, f);
                body.walk_checked(taken, f);
            }
            ExprKind::Match {
                scrutinee, arms, ..
            } => {
                scrutinee.walk_checked(taken, f);
                for arm in arms {
                    arm.body.walk_checked(taken, f);
                }
            }
        }
    }

    /// The variables declared in this expression: by the `let`s of the
    /// blocks in it and by the patterns of its `match`es. Code evaluated at
    /// compile time alone, a `comptime` operand or the argument of a
    /// `comptime` parameter, can name no other (ADR 0029, 0126, 0143).
    pub fn declared_locals(&self) -> HashSet<LocalId> {
        self.checked_declared_locals(&TakenBranches::default())
    }

    /// `declared_locals`, in the code that was checked (ADR 0143).
    pub fn checked_declared_locals(&self, taken: &TakenBranches) -> HashSet<LocalId> {
        let mut declared = HashSet::new();
        self.walk_checked(taken, &mut |e| e.declare_own(taken, &mut declared));
        declared
    }

    /// The variables declared in this expression that the MIR built from it
    /// alone has locals for: `Fn::built_locals`, of a body that evaluates
    /// this expression. It keeps its own where it is itself an argument that
    /// `is_argument` names.
    pub fn built_declared_locals(
        &self,
        taken: &TakenBranches,
        is_argument: impl std::ops::Fn(ExprId) -> bool,
    ) -> HashSet<LocalId> {
        let mut built = self.checked_declared_locals(taken);
        self.walk_checked(taken, &mut |e| {
            let argument = e.id != self.id && is_argument(e.id);
            e.remove_locals_built_apart(argument, taken, &mut built);
        });
        built
    }

    /// Removes from `locals` the variables declared in what is evaluated in
    /// a body of its own, so that MIR built from the code around it does not
    /// hold it: all of this expression if it is an `argument` of a `comptime`
    /// parameter, and otherwise its operand if it is a `comptime` expression.
    fn remove_locals_built_apart(
        &self,
        argument: bool,
        taken: &TakenBranches,
        locals: &mut HashSet<LocalId>,
    ) {
        let apart = match &self.kind {
            _ if argument => self,
            ExprKind::Comptime(operand) => operand,
            _ => return,
        };
        for local in apart.checked_declared_locals(taken) {
            locals.remove(&local);
        }
    }

    /// Adds to `declared` the variables that this expression declares itself,
    /// and not through an expression inside it: by the `let`s of its blocks,
    /// those that `taken` leaves out apart, and by its patterns.
    fn declare_own(&self, taken: &TakenBranches, declared: &mut HashSet<LocalId>) {
        match &self.kind {
            ExprKind::Block(block)
            | ExprKind::Critical(block)
            | ExprKind::Unsafe(block)
            | ExprKind::Loop { body: block, .. }
            | ExprKind::While { body: block, .. } => block.declare_into(declared),
            // The variable is declared for the body, and is a local of the
            // function like those of a `let`.
            ExprKind::For { local, body, .. } => {
                declared.insert(*local);
                body.declare_into(declared);
            }
            // An `else` block is an expression of its own.
            ExprKind::If { then, else_, .. } => {
                if let (Some(then), _) = taken.branches(self.id, then, else_.as_deref()) {
                    then.declare_into(declared);
                }
            }
            ExprKind::Match { arms, .. } => {
                for arm in arms {
                    arm.pattern.bind_into(declared);
                }
            }
            _ => {}
        }
    }
}

impl Pattern {
    /// Adds the variables that the pattern binds to `bound`.
    fn bind_into(&self, bound: &mut HashSet<LocalId>) {
        match &self.kind {
            PatternKind::Binding { local, .. } => {
                bound.insert(*local);
            }
            PatternKind::Or(patterns)
            | PatternKind::Variant(_, _, Some(patterns))
            | PatternKind::ContextVariant(_, _, _, Some(patterns)) => {
                for pattern in patterns {
                    pattern.bind_into(bound);
                }
            }
            _ => {}
        }
    }
}

impl AsmOperand {
    /// Calls `f` on every expression inside the operand that is in the code
    /// that was checked (`Expr::walk_checked`), in source order.
    pub fn walk_checked<'a>(&'a self, taken: &TakenBranches, f: &mut impl FnMut(&'a Expr)) {
        match &self.kind {
            AsmOperandKind::In { expr, .. } | AsmOperandKind::Const(expr) => {
                expr.walk_checked(taken, f);
            }
            AsmOperandKind::Out { place, .. } => {
                if let Some(place) = place {
                    place.walk_checked(taken, f);
                }
            }
            AsmOperandKind::InOut { expr, out, .. } => {
                expr.walk_checked(taken, f);
                if let Some(Some(place)) = out {
                    place.walk_checked(taken, f);
                }
            }
            AsmOperandKind::Sym(_) | AsmOperandKind::ClobberAbi(_) => {}
        }
    }
}

impl Block {
    /// Adds the variables that the block's own `let`s declare to
    /// `declared`.
    fn declare_into(&self, declared: &mut HashSet<LocalId>) {
        for stmt in &self.stmts {
            if let Stmt::Let { local, .. } = stmt {
                declared.insert(*local);
            }
        }
    }

    /// `Expr::walk` of the expressions of the block.
    pub fn walk<'a>(&'a self, f: &mut impl FnMut(&'a Expr)) {
        self.walk_checked(&TakenBranches::default(), f);
    }

    /// `Expr::walk_checked` of the expressions of the block.
    pub fn walk_checked<'a>(&'a self, taken: &TakenBranches, f: &mut impl FnMut(&'a Expr)) {
        for stmt in &self.stmts {
            match stmt {
                Stmt::Let { init, .. } => init.walk_checked(taken, f),
                Stmt::Expr { expr, .. } => expr.walk_checked(taken, f),
            }
        }
        if let Some(tail) = &self.tail {
            tail.walk_checked(taken, f);
        }
    }

    /// The variables declared in the block, by its own `let`s and in its
    /// expressions, in the code that was checked.
    fn checked_declared_locals(&self, taken: &TakenBranches) -> HashSet<LocalId> {
        let mut declared = HashSet::new();
        self.declare_into(&mut declared);
        self.walk_checked(taken, &mut |e| e.declare_own(taken, &mut declared));
        declared
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines and columns count from 1, the column in bytes, whatever ends
    /// the lines before (ADR 0053).
    #[test]
    fn locations_count_lines_and_byte_columns_from_one() {
        let file = FileDef::new("main.ers", "ab\n\r\nx / y\nb\"é\" / z");
        assert_eq!(file.lines, [0, 3, 5, 11]);
        assert_eq!(file.line_column(0), (1, 1));
        assert_eq!(file.line_column(2), (1, 3));
        assert_eq!(file.line_column(3), (2, 1));
        assert_eq!(file.line_column(7), (3, 3));
        // `é` takes two bytes.
        assert_eq!(file.line_column(17), (4, 7));
    }

    /// `core` declares the two functions that make `Option` and `Result`
    /// (ADR 0139), `Hir` keeps their ids, and the variants `?` takes
    /// (ADR 0046) are in the enums they make, by name.
    #[test]
    fn core_declares_the_functions_of_option_and_result() {
        let hir = crate::driver::hir_of(
            "entry fn main() -> ! { loop {} }
panic fn on_panic() -> ! { loop {} }
",
        )
        .expect("the program is well formed");
        for (id, builtin, name, takes) in [
            (hir.option_fn, BuiltinEnum::Option, "Option", 1),
            (hir.result_fn, BuiltinEnum::Result, "Result", 2),
        ] {
            let function = hir.fn_(id);
            assert_eq!(function.name, name);
            assert!(hir.in_core(function.module), "`{name}` is in `core`");
            assert_eq!(function.vis, Visibility::Pub);
            assert_eq!(builtin.name(), name);
            assert_eq!(builtin.arity(), takes);
            let made = hir
                .made_types
                .iter()
                .find(|made| made.maker == id)
                .expect("the function makes a type");
            let MadeTypeKind::Enum { variants, .. } = &made.kind else {
                panic!("`{name}` makes an enum");
            };
            assert_eq!(hir.builtin_fn(builtin), id);
            assert_eq!(hir.builtin_made(builtin).map(|made| made.0 as usize), {
                hir.made_types.iter().position(|made| made.maker == id)
            });
            let (success, failure) = builtin
                .try_variants(variants)
                .expect("the variants `?` uses are written in the definition");
            let (success, failure) = (&variants[success as usize], &variants[failure as usize]);
            let (success_name, failure_name) = match builtin {
                BuiltinEnum::Option => ("Some", "None"),
                BuiltinEnum::Result => ("Ok", "Err"),
            };
            assert_eq!(success.name, success_name);
            assert_eq!(failure.name, failure_name);
            assert_eq!(
                success.payload.len(),
                1,
                "`?` takes the value of `Some` and `Ok`"
            );
        }
        assert_ne!(hir.option_fn, hir.result_fn);
    }

    /// With a branch recorded, the walk of the checked code is the whole
    /// walk without what is in the branch not taken, in the same order, and
    /// so are the variables: of the function, and of an expression (ADR
    /// 0143).
    #[test]
    fn the_walk_of_the_checked_code_leaves_out_the_branches_not_taken() {
        let hir = crate::driver::hir_of(
            "const C: bool = true;
fn f(p: u32) -> u32 {
    let before: u32 = p;
    if comptime C {
        let in_then: u32 = before;
        match in_then { let in_arm: u32 => in_arm }
    } else if comptime C {
        let in_chain: u32 = { let nested: u32 = 1; nested };
        in_chain
    } else {
        let in_else: u32 = 2;
        in_else
    }
}
entry fn main() -> ! { loop {} }
panic fn on_panic() -> ! { loop {} }
",
        )
        .expect("the program is well formed");
        let (_, f) = hir
            .fns()
            .find(|(_, f)| f.path == "f")
            .expect("the function `f`");
        let body = f.body.as_ref().expect("`f` has a body");
        let ids = |expr: &Expr| {
            let mut ids = Vec::new();
            expr.walk(&mut |e| ids.push(e.id));
            ids
        };
        let mut ifs = Vec::new();
        body.walk(&mut |e| {
            if matches!(e.kind, ExprKind::If { comptime: true, .. }) {
                ifs.push(e);
            }
        });
        let [outer, chain] = ifs[..] else {
            panic!("`f` has two `if comptime`s");
        };
        let mut whole = Vec::new();
        body.walk(&mut |e| whole.push(e.id));
        let names = |locals: &HashSet<LocalId>| {
            let mut ids: Vec<u32> = locals.iter().map(|id| id.0).collect();
            ids.sort_unstable();
            (ids.into_iter())
                .map(|id| f.local(LocalId(id)).name.as_str())
                .collect::<Vec<_>>()
        };
        let checked_names = |taken: &TakenBranches| {
            names(&(f.checked_locals(taken).into_iter().map(|(id, _)| id)).collect())
        };
        let all = [
            "p", "before", "in_then", "in_arm", "nested", "in_chain", "in_else",
        ];
        assert_eq!(checked_names(&TakenBranches::default()), all);

        // The `if` recorded, its condition, the branches left out and the
        // variables left, those of the function and, after the parameter and
        // `before`, those of the outer `if`.
        type Case<'a> = (&'a Expr, Option<bool>, &'a [bool], &'a [&'a str]);
        let cases: [Case; 6] = [
            (
                outer,
                Some(true),
                &[false, true],
                &["p", "before", "in_then", "in_arm"],
            ),
            (
                outer,
                Some(false),
                &[true, false],
                &["p", "before", "nested", "in_chain", "in_else"],
            ),
            (outer, None, &[true, true], &["p", "before"]),
            (
                chain,
                Some(true),
                &[false, true],
                &["p", "before", "in_then", "in_arm", "nested", "in_chain"],
            ),
            (
                chain,
                Some(false),
                &[true, false],
                &["p", "before", "in_then", "in_arm", "in_else"],
            ),
            (
                chain,
                None,
                &[true, true],
                &["p", "before", "in_then", "in_arm"],
            ),
        ];
        for (at, condition, left_out, variables) in cases {
            let ExprKind::If { then, else_, .. } = &at.kind else {
                panic!("an `if`");
            };
            let mut not_taken = HashSet::new();
            if left_out[0] {
                then.walk(&mut |e| {
                    not_taken.insert(e.id);
                });
            }
            if left_out[1] {
                let else_ = else_.as_deref().expect("each has an `else`");
                not_taken.extend(ids(else_));
            }
            let mut taken = TakenBranches::default();
            taken.record(at.id, condition);

            let mut checked = Vec::new();
            body.walk_checked(&taken, &mut |e| checked.push(e.id));
            let expected: Vec<ExprId> = (whole.iter().copied())
                .filter(|id| !not_taken.contains(id))
                .collect();
            assert!(!not_taken.is_empty());
            assert_eq!(checked, expected, "{condition:?} at {:?}", at.span);

            assert_eq!(checked_names(&taken), variables);
            let of_the_if: Vec<&str> = (variables.iter().copied())
                .filter(|name| !["p", "before"].contains(name))
                .collect();
            assert_eq!(names(&outer.checked_declared_locals(&taken)), of_the_if);
        }
        assert_eq!(names(&outer.declared_locals()), all[2..]);

        // A branch is in the branches not taken unless it is recorded as
        // taken: with a condition that failed, and with nothing recorded,
        // both are, where the walk of the checked code goes through both.
        let branches = |at: &Expr| {
            let ExprKind::If { then, else_, .. } = &at.kind else {
                panic!("an `if`");
            };
            let mut then_ids = HashSet::new();
            then.walk(&mut |e| {
                then_ids.insert(e.id);
            });
            let else_ = else_.as_deref().expect("each has an `else`");
            let else_ids: HashSet<ExprId> = ids(else_).into_iter().collect();
            (then_ids, else_ids)
        };
        let (outer_then, outer_else) = branches(outer);
        let (chain_then, chain_else) = branches(chain);
        let both: HashSet<ExprId> = &outer_then | &outer_else;
        assert_eq!(outer.in_branches_not_taken(&TakenBranches::default()), both);
        let mut taken = TakenBranches::default();
        taken.record(outer.id, None);
        assert_eq!(outer.in_branches_not_taken(&taken), both);
        taken.record(outer.id, Some(true));
        assert_eq!(outer.in_branches_not_taken(&taken), outer_else);
        // The `else` is an `if comptime` with nothing recorded.
        taken.record(outer.id, Some(false));
        assert_eq!(
            outer.in_branches_not_taken(&taken),
            &outer_then | &(&chain_then | &chain_else)
        );
        taken.record(chain.id, Some(true));
        assert_eq!(
            outer.in_branches_not_taken(&taken),
            &outer_then | &chain_else
        );
    }
}
