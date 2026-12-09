//! AST -> HIR lowering with name resolution.

use std::collections::HashMap;

use crate::diag::{Diagnostic, Diagnostics};
use crate::hir::{
    self, BitStructDef, BitStructId, BitStructTy, BuiltinEnum, ComptimeBranch, ComputedUse,
    ConstId, CoreStart, EnumDef, EnumId, EnumTy, ExprId, ExprKind, FileDef, Fn, FnId, FnKind, Hir,
    IntTy, Local, LocalId, MadeTypeDef, MemberQuery, ModuleDef, ModuleId, NeverInMemory,
    PeripheralByValue, PeripheralId, PeripheralTy, PeripheralTypeDef, PeripheralTypeId,
    ReferenceType, StaticDef, StaticId, StructDef, StructId, StructTy, Ty, TypeInMemory, TypeQuery,
    UnsizedType, Visibility, VolatilePeripheral,
};
use crate::span::Span;
use crate::syntax::ast;

use hardware::memory_map;

mod expr;
mod hardware;
mod item;
mod pattern;
mod resolve;
mod types;

/// Lowers a program, together with `core` (ADR 0052), whose root file is
/// `core_file`. `files` are the source files, by id, `core`'s from index
/// `core_files` on. Returns `None` only when no HIR can be built at all (no
/// entry or panic function); other errors are reported and lowering
/// continues.
pub fn lower(
    program: &ast::File,
    core_file: &ast::File,
    files: Vec<FileDef>,
    core_files: usize,
    diags: &mut Diagnostics,
) -> Option<Hir> {
    // Every item of every module is known before any is lowered, so that
    // items refer to each other in any order. `core` is a module tree of its
    // own, after the program's.
    let mut items = Items {
        modules: vec![ModuleDef {
            name: String::new(),
            path: String::new(),
            name_span: None,
            parent: None,
            vis: Visibility::Pub,
        }],
        namespaces: vec![HashMap::new()],
        core_fns: usize::MAX,
        core_fn_base: 0,
        fns: Vec::new(),
        fn_owners: Vec::new(),
        made_fns: HashMap::new(),
        impls: Vec::new(),
        type_namespaces: HashMap::new(),
        type_fns: HashMap::new(),
        structs: Vec::new(),
        bit_structs: Vec::new(),
        enums: Vec::new(),
        consts: Vec::new(),
        statics: Vec::new(),
        comptimes: Vec::new(),
        memories: Vec::new(),
        peripheral_types: Vec::new(),
        peripherals: Vec::new(),
        mods: Vec::new(),
        use_decls: Vec::new(),
        uses: Vec::new(),
        duplicates: Vec::new(),
    };
    items.collect(&program.items, ModuleId::ROOT, false, diags);
    items.collect_made_fns(0);
    let program_end = items.counts();
    let core_root = ModuleId(items.modules.len() as u32);
    items.modules.push(ModuleDef {
        name: "core".to_owned(),
        path: "core".to_owned(),
        name_span: None,
        parent: None,
        vis: Visibility::Pub,
    });
    items.namespaces.push(HashMap::new());
    // Every body of the program, those run at compile time included, comes
    // before `core`'s, so that the program's ids are its own.
    items.core_fns = program_end.fns;
    items.core_fn_base = items.bodies(Counts::default(), program_end);
    items.collect(&core_file.items, core_root, true, diags);
    items.collect_made_fns(program_end.fns);
    let core_end = items.counts();
    // Values computed at compile time get bodies after every other.
    let value_base = items.core_fn_base + items.bodies(program_end, core_end);
    items.declare_uses(diags);
    items.resolve_impls(diags);
    let Items {
        modules,
        namespaces,
        core_fns,
        core_fn_base,
        fns: fn_decls,
        fn_owners,
        made_fns,
        impls,
        type_namespaces,
        type_fns,
        structs: struct_decls,
        bit_structs: bit_struct_decls,
        enums: enum_decls,
        consts: const_decls,
        statics: static_decls,
        comptimes: comptime_decls,
        memories: memory_decls,
        peripheral_types: peripheral_type_decls,
        peripherals: peripheral_decls,
        mods: mod_decls,
        use_decls,
        uses,
        duplicates,
    } = items;

    // Structs are types, shown by their path (ADR 0049).
    let struct_tys = struct_decls
        .iter()
        .enumerate()
        .map(|(i, &(decl, module))| StructTy {
            id: StructId(i as u32),
            name: Box::leak(item_path(&modules, module, &decl.name.name).into_boxed_str()),
        })
        .collect();

    // Bit-field structs too, each with the integer type it is stored as
    // (ADR 0059).
    let mut bit_struct_tys = Vec::new();
    for (i, &(decl, module)) in bit_struct_decls.iter().enumerate() {
        let int = match &decl.ty.kind {
            ast::TyKind::Named(path)
                if let Some(int) = path.as_single().and_then(|ty| IntTy::from_name(&ty.name))
                    && matches!(int, IntTy::U8 | IntTy::U16 | IntTy::U32 | IntTy::U64) =>
            {
                int
            }
            _ => {
                diags.push(
                    Diagnostic::error(
                        "resolve::bit-struct-type",
                        "the type of a bit-field struct must be `u8`, `u16`, `u32` or `u64`",
                    )
                    .label(decl.ty.span, "not `u8`, `u16`, `u32` or `u64`")
                    .help("a bit-field struct is stored as an unsigned integer type of a fixed width, whose bits its fields occupy (ADR 0059)"),
                );
                // Reported; any placeholder works since lowering errors
                // stop the pipeline.
                IntTy::U8
            }
        };
        bit_struct_tys.push(BitStructTy {
            id: BitStructId(i as u32),
            name: Box::leak(item_path(&modules, module, &decl.name.name).into_boxed_str()),
            int,
        });
    }

    // Enums too, each with the integer type it is stored as (ADR 0035), or
    // its tag's, and whether a variant carries a payload (ADR 0039).
    let mut enum_tys = Vec::new();
    for (i, &(decl, module)) in enum_decls.iter().enumerate() {
        let int = enum_int_type(&decl.ty, diags);
        enum_tys.push(EnumTy {
            id: EnumId(i as u32),
            name: Box::leak(item_path(&modules, module, &decl.name.name).into_boxed_str()),
            int,
            payloads: decl.variants.iter().any(|v| !v.payload.is_empty()),
        });
    }

    // The enum that lists the chip's interrupts (ADR 0089): a program has at
    // most one, in any module, as it has one `memory` block, and each further
    // one is reported with the first. `core` declares none, so only the
    // program's enums are looked at; `#[interrupts]` given twice on one enum
    // is reported where the enum is lowered.
    let mut chip_interrupts: Option<EnumId> = None;
    for (i, &(decl, module)) in enum_decls[..program_end.enums].iter().enumerate() {
        if !decl.attrs.iter().any(|attr| attr.name.name == "interrupts") {
            continue;
        }
        let Some(first) = chip_interrupts else {
            chip_interrupts = Some(EnumId(i as u32));
            continue;
        };
        let (first_decl, first_module) = enum_decls[first.0 as usize];
        diags.push(
            Diagnostic::error(
                "resolve::duplicate-interrupts",
                format!(
                    "`{}` is a second enum with `#[interrupts]`",
                    item_path(&modules, module, &decl.name.name)
                ),
            )
            .label(decl.name.span, "a second list of the chip's interrupts")
            .label(
                first_decl.name.span,
                format!(
                    "`{}` is the first",
                    item_path(&modules, first_module, &first_decl.name.name)
                ),
            )
            .help("a program has one list of the chip's interrupts, as it has one `memory` block: put them in one enum, or leave the other without `#[interrupts]` (ADR 0089)"),
        );
    }

    // Peripheral types too (ADR 0058).
    let peripheral_tys = peripheral_type_decls
        .iter()
        .enumerate()
        .map(|(i, &(decl, module))| PeripheralTy {
            id: PeripheralTypeId(i as u32),
            name: Box::leak(item_path(&modules, module, &decl.name.name).into_boxed_str()),
        })
        .collect();

    // The items of `core`'s root that the compiler knows (ADR 0052).
    let core_item = |name: &str| match namespaces[core_root.0 as usize].get(name) {
        Some(Entry {
            binding: Binding::Def(def),
            ..
        }) => *def,
        _ => unreachable!("`core` declares `{name}` in its root"),
    };
    let Def::Struct(panic_info) = core_item("PanicInfo") else {
        unreachable!("`core::PanicInfo` is a struct")
    };
    let Def::Enum(panic_reason) = core_item("PanicReason") else {
        unreachable!("`core::PanicReason` is an enum")
    };
    // The functions that make `Option` and `Result` (ADR 0139): a name that
    // resolves to one of them is the built-in type.
    let (Def::Fn(option_fn), Def::Fn(result_fn)) = (core_item("Option"), core_item("Result"))
    else {
        unreachable!("`core::Option` and `core::Result` are functions")
    };
    // The reset entry, `core::arch::_start`, which every file of `core::arch`
    // defines (ADR 0083): found through the namespace of `arch`.
    let Def::Module(arch) = core_item("arch") else {
        unreachable!("`core::arch` is a module")
    };
    let arch_fn = |name: &str| match namespaces[arch.0 as usize].get(name) {
        Some(Entry {
            binding: Binding::Def(Def::Fn(f)),
            ..
        }) => *f,
        _ => unreachable!("`core::arch` defines `{name}`"),
    };
    let reset = arch_fn("_start");
    // What a `critical` block calls (ADR 0086), likewise in every file.
    let critical_enter = arch_fn("__critical_enter");
    let critical_exit = arch_fn("__critical_exit");

    // The enum a handler's vector is a variant of (ADR 0084), in every file.
    let vector = match namespaces[arch.0 as usize].get("Vector") {
        Some(Entry {
            binding: Binding::Def(Def::Enum(e)),
            ..
        }) => *e,
        _ => unreachable!("`core::arch` defines the enum `Vector`"),
    };

    let mut lowerer = Lowerer {
        modules,
        namespaces,
        module: ModuleId::ROOT,
        core_root,
        vector,
        option_fn,
        result_fn,
        fn_decls: &fn_decls,
        type_namespaces,
        self_ty: None,
        core_fns,
        core_fn_base,
        value_base,
        values: Vec::new(),
        comptime_floor: None,
        in_comptime: false,
        generic: None,
        signature_args: None,
        made_types: Vec::new(),
        made_infos: Vec::new(),
        made_fns,
        made_type_site: None,
        made_self: None,
        made_fn: None,
        hidden_scopes: Vec::new(),
        current_fn: FnId(0),
        current_path: String::new(),
        struct_tys,
        struct_decls: &struct_decls,
        bit_struct_tys,
        bit_struct_decls: &bit_struct_decls,
        enum_tys,
        enum_decls: &enum_decls,
        const_decls: &const_decls,
        static_decls: &static_decls,
        peripheral_tys,
        peripheral_type_decls: &peripheral_type_decls,
        peripheral_decls: &peripheral_decls,
        uses,
        use_stack: Vec::new(),
        never_in_memory: Vec::new(),
        types_in_memory: Vec::new(),
        computed_uses: Vec::new(),
        unsized_types: Vec::new(),
        peripherals_by_value: Vec::new(),
        volatile_peripherals: Vec::new(),
        applications: Vec::new(),
        array_types: Vec::new(),
        reference_types: Vec::new(),
        param_type_spans: HashMap::new(),
        reference_reported: 0,
        mut_binding: None,
        next_expr: 0,
        next_pattern: 0,
        diags,
        locals: Vec::new(),
        scopes: Vec::new(),
        loops: Vec::new(),
    };
    for &(decl, parent) in &mod_decls {
        lowerer.module = parent;
        lowerer.mod_decl(decl);
    }
    lowerer.use_decls(&use_decls);
    for impl_item in &impls {
        lowerer.module = impl_item.module;
        lowerer.impl_decl(impl_item.decl);
    }

    // The program's items, then `core`'s, each part lowered whole, so that
    // the program's expression ids are those of the program alone.
    let mut structs = Vec::new();
    let mut bit_structs = Vec::new();
    let mut fns = Vec::new();
    let mut consts = Vec::new();
    let mut statics = Vec::new();
    let mut comptime_blocks = Vec::new();
    let mut enums = Vec::new();
    let mut maps = Vec::new();
    let mut peripheral_types = Vec::new();
    let mut peripherals = Vec::new();
    let mut core = None;
    for (from, to, in_core) in [
        (Counts::default(), program_end, false),
        (program_end, core_end, true),
    ] {
        if in_core {
            debug_assert_eq!(fns.len() as u32, core_fn_base);
            core = Some(CoreStart {
                module: core_root,
                expr: lowerer.next_expr,
                never_in_memory: lowerer.never_in_memory.len(),
                types_in_memory: lowerer.types_in_memory.len(),
                computed_uses: lowerer.computed_uses.len(),
                unsized_types: lowerer.unsized_types.len(),
                peripherals_by_value: lowerer.peripherals_by_value.len(),
                volatile_peripherals: lowerer.volatile_peripherals.len(),
                applications: lowerer.applications.len(),
                file: core_files,
            });
        }
        for &(decl, module) in &struct_decls[from.structs..to.structs] {
            lowerer.module = module;
            structs.push(lowerer.struct_decl(decl));
        }
        for (i, &(decl, module)) in bit_struct_decls
            .iter()
            .enumerate()
            .take(to.bit_structs)
            .skip(from.bit_structs)
        {
            lowerer.module = module;
            bit_structs.push(lowerer.bit_struct_decl(decl, BitStructId(i as u32)));
        }
        for (i, &(decl, module)) in fn_decls.iter().enumerate().take(to.fns).skip(from.fns) {
            lowerer.module = module;
            lowerer.current_fn = FnId(fns.len() as u32);
            let mut f = lowerer.fn_decl(decl, fn_owners[i]);
            // LLVM must not turn the loops of `core` into calls to `core`
            // (ADR 0020).
            f.runtime = in_core;
            fns.push(f);
        }
        // Bodies run at compile time follow the functions, so function ids
        // stay those of the declarations.
        for (i, &(decl, module)) in const_decls
            .iter()
            .enumerate()
            .take(to.consts)
            .skip(from.consts)
        {
            lowerer.module = module;
            let init = FnId(fns.len() as u32);
            let (def, body) = lowerer.const_decl(decl, ConstId(i as u32), init);
            consts.push(def);
            fns.push(body);
        }
        for (i, &(decl, module)) in static_decls
            .iter()
            .enumerate()
            .take(to.statics)
            .skip(from.statics)
        {
            lowerer.module = module;
            let init = FnId(fns.len() as u32);
            let (def, body) = lowerer.static_decl(decl, StaticId(i as u32), init);
            statics.push(def);
            fns.extend(body);
        }
        for &(decl, module) in &comptime_decls[from.comptimes..to.comptimes] {
            lowerer.module = module;
            comptime_blocks.push(FnId(fns.len() as u32));
            fns.push(lowerer.comptime_decl(decl));
        }
        for (i, &(decl, module)) in enum_decls
            .iter()
            .enumerate()
            .take(to.enums)
            .skip(from.enums)
        {
            lowerer.module = module;
            let (def, bodies) = lowerer.enum_decl(decl, EnumId(i as u32), fns.len() as u32);
            enums.push(def);
            fns.extend(bodies);
        }
        for &(decl, module) in &memory_decls[from.memories..to.memories] {
            lowerer.module = module;
            maps.push((decl.span, lowerer.memory_decl(decl)));
        }
        for &(decl, module) in &peripheral_type_decls[from.peripheral_types..to.peripheral_types] {
            lowerer.module = module;
            peripheral_types.push(lowerer.peripheral_type_decl(decl));
        }
        for (i, &(decl, module)) in peripheral_decls
            .iter()
            .enumerate()
            .take(to.peripherals)
            .skip(from.peripherals)
        {
            lowerer.module = module;
            peripherals.push(lowerer.peripheral_decl(decl, PeripheralId(i as u32)));
        }
    }
    debug_assert_eq!(fns.len() as u32, lowerer.value_base);
    fns.append(&mut lowerer.values);
    let expr_count = lowerer.next_expr;
    let never_in_memory = lowerer.never_in_memory;
    let types_in_memory = lowerer.types_in_memory;
    let computed_uses = lowerer.computed_uses;
    let unsized_types = lowerer.unsized_types;
    let peripherals_by_value = lowerer.peripherals_by_value;
    let volatile_peripherals = lowerer.volatile_peripherals;
    let applications = lowerer.applications;
    let mut made_types = lowerer.made_types;
    let array_types = lowerer.array_types;
    let reference_types = lowerer.reference_types;
    let param_type_spans = lowerer.param_type_spans;
    let modules = lowerer.modules;
    let namespaces = lowerer.namespaces;
    let type_namespaces = lowerer.type_namespaces;
    let uses = lowerer.uses;
    // The functions of each type, in the order of its `impl` blocks.
    for (def, ids) in type_fns {
        match def {
            Def::Struct(id) => structs[id.0 as usize].fns = ids,
            Def::BitStruct(id) => bit_structs[id.0 as usize].fns = ids,
            Def::Enum(id) => enums[id.0 as usize].fns = ids,
            Def::PeripheralType(id) => peripheral_types[id.0 as usize].fns = ids,
            _ => unreachable!("only a type has functions"),
        }
    }
    reachability(
        &modules,
        &namespaces,
        &uses,
        &fns,
        core_root,
        Reachable {
            structs: &mut structs,
            bit_structs: &mut bit_structs,
            enums: &mut enums,
            peripheral_types: &mut peripheral_types,
            made_types: &mut made_types,
        },
    );

    for diag in duplicates {
        diags.push(diag);
    }
    let memory = memory_map(maps, diags);
    check_start(&fns, &statics, core_root, diags);
    check_symbols(
        &fns,
        &statics,
        &namespaces,
        &type_namespaces,
        &uses,
        core_root,
        diags,
    );
    // In any module, whatever their visibility (ADR 0049, 0050).
    let entry = find_unique(&fns, FnKind::Entry, diags);
    let panic = find_unique(&fns, FnKind::Panic, diags);
    let handlers = find_handlers(&fns, &enums, diags);
    let comptime_branches = comptime_branches(&fns);
    Some(Hir {
        modules,
        structs,
        bit_structs,
        enums,
        made_types,
        fns,
        consts,
        statics,
        comptime_blocks,
        memory,
        peripheral_types,
        peripherals,
        never_in_memory,
        types_in_memory,
        computed_uses,
        unsized_types,
        peripherals_by_value,
        volatile_peripherals,
        applications,
        array_types,
        reference_types,
        param_type_spans,
        comptime_branches,
        entry: entry?,
        panic: panic?,
        reset,
        critical_enter,
        critical_exit,
        option_fn,
        result_fn,
        expr_count,
        core: core.expect("`core` is lowered after the program"),
        panic_info,
        panic_reason,
        vector,
        chip_interrupts,
        handlers,
        files,
    })
}

/// The branches of each `if comptime` in the bodies of `fns`
/// (`Hir::comptime_branches`). Each `if` is in the body of one function: a
/// body computed at compile time written inside another is one of its own.
fn comptime_branches(fns: &[Fn]) -> Vec<ComptimeBranch> {
    let mut found = Vec::new();
    for (index, f) in fns.iter().enumerate() {
        let Some(body) = &f.body else {
            continue;
        };
        let fn_id = FnId(index as u32);
        body.walk(&mut |expr| {
            if let ExprKind::If {
                comptime: true,
                then,
                else_,
                ..
            } = &expr.kind
            {
                let else_ = else_.as_deref().map(|else_| (false, else_.span));
                let spans = std::iter::once((true, then.span)).chain(else_);
                found.extend(spans.map(|(value, span)| ComptimeBranch {
                    fn_id,
                    span,
                    if_id: expr.id,
                    value,
                }));
            }
        });
    }
    found
}

/// The integer type that an enum, declared or made, is stored as (ADR 0035,
/// 0129): `ty` as written after its `:`. One that is not an integer type is
/// reported.
fn enum_int_type(ty: &ast::Ty, diags: &mut Diagnostics) -> IntTy {
    match &ty.kind {
        ast::TyKind::Named(path)
            if let Some(int) = path.as_single().and_then(|ty| IntTy::from_name(&ty.name)) =>
        {
            int
        }
        _ => {
            diags.push(
                Diagnostic::error(
                    "resolve::enum-type",
                    "the type of an enum must be an integer type",
                )
                .label(ty.span, "not an integer type")
                .help("an enum is stored as one of `u8 u16 u32 u64 usize i8 i16 i32 i64 isize` (ADR 0035)"),
            );
            // Reported; any placeholder works since lowering errors stop the
            // pipeline.
            IntTy::U8
        }
    }
}

/// How many items of each kind `Items` holds: where the program's end and
/// `core`'s start, or where `core`'s end.
#[derive(Clone, Copy, Default)]
struct Counts {
    structs: usize,
    bit_structs: usize,
    enums: usize,
    fns: usize,
    consts: usize,
    statics: usize,
    comptimes: usize,
    memories: usize,
    peripheral_types: usize,
    peripherals: usize,
}

/// The items whose `reachable` `reachability` fills in: structs, bit-field
/// structs, enums, peripheral types and the types that functions make.
struct Reachable<'r> {
    structs: &'r mut [StructDef],
    bit_structs: &'r mut [BitStructDef],
    enums: &'r mut [EnumDef],
    peripheral_types: &'r mut [PeripheralTypeDef],
    made_types: &'r mut [MadeTypeDef],
}

impl Reachable<'_> {
    /// The `reachable` of `def`, if it has one. A function has one if it makes
    /// a type, `makers` telling which: the function is reachable where the
    /// type it makes is (ADR 0129).
    fn of(&mut self, def: Def, makers: &HashMap<FnId, usize>) -> Option<&mut Vec<ModuleId>> {
        Some(match def {
            Def::Struct(id) => &mut self.structs[id.0 as usize].reachable,
            Def::BitStruct(id) => &mut self.bit_structs[id.0 as usize].reachable,
            Def::Enum(id) => &mut self.enums[id.0 as usize].reachable,
            Def::PeripheralType(id) => &mut self.peripheral_types[id.0 as usize].reachable,
            Def::Fn(id) => &mut self.made_types[*makers.get(&id)?].reachable,
            Def::Const(_) | Def::Static(_) | Def::Peripheral(_) | Def::Module(_) => {
                return None;
            }
        })
    }

    /// The module that declares the type `ty` of an `impl` and the modules it
    /// is reachable from, if it is a type that can have functions.
    fn owner(&self, ty: Ty) -> Option<(ModuleId, &[ModuleId])> {
        Some(match ty {
            Ty::Struct(s) => {
                let def = &self.structs[s.id.0 as usize];
                (def.module, &def.reachable)
            }
            Ty::BitStruct(s) => {
                let def = &self.bit_structs[s.id.0 as usize];
                (def.module, &def.reachable)
            }
            Ty::Enum(e) => {
                let def = &self.enums[e.id.0 as usize];
                (def.module, &def.reachable)
            }
            Ty::Peripheral(p) => {
                let def = &self.peripheral_types[p.id.0 as usize];
                (def.module, &def.reachable)
            }
            _ => return None,
        })
    }
}

/// Fills in the `reachable` of every struct, bit-field struct, enum and
/// peripheral type, and of every type a function makes: the modules where a
/// path written would name it and be usable (ADR 0050, 0058, 0059, 0129). Any
/// path can be written from the root module, through `crate`, and a segment
/// is usable from a module if it is `pub` or that module is within the one
/// holding it. So what is reachable from a module is what a walk of the
/// namespaces from the root finds through the names visible from there,
/// `use`s included; a made type is reachable where its function is named.
/// Every `use` is resolved by now; one that failed was reported. Every
/// module of the program also writes paths from `core`'s root, `core_root`,
/// and a module of `core` writes them from there only: `crate` is `core`'s
/// root there, and `core` cannot name the program (ADR 0052).
///
/// A function of a type is in no namespace: it is visible as a method is
/// (ADR 0113), a private one in its type's module and below, a `pub` one
/// wherever the type is reachable, and so is the type it makes.
fn reachability(
    modules: &[ModuleDef],
    namespaces: &[HashMap<String, Entry>],
    uses: &[Use],
    fns: &[Fn],
    core_root: ModuleId,
    mut items: Reachable,
) {
    let makers: HashMap<FnId, usize> = (items.made_types.iter().enumerate())
        .map(|(index, made)| (made.maker, index))
        .collect();
    for from in 0..modules.len() {
        let from = ModuleId(from as u32);
        let mut seen = vec![false; modules.len()];
        let mut pending = if from.in_core(core_root) {
            vec![core_root]
        } else {
            vec![core_root, ModuleId::ROOT]
        };
        for root in &pending {
            seen[root.0 as usize] = true;
        }
        while let Some(module) = pending.pop() {
            for entry in namespaces[module.0 as usize].values() {
                if entry.vis == Visibility::Private && !hir::is_within(modules, from, module) {
                    continue;
                }
                let def = match entry.binding {
                    Binding::Def(def) => def,
                    Binding::Use(id) => match uses[id].state {
                        UseState::Resolved(def) => def,
                        _ => continue,
                    },
                };
                if let Def::Module(id) = def
                    && !seen[id.0 as usize]
                {
                    seen[id.0 as usize] = true;
                    pending.push(id);
                }
                // `from` goes in id order, so each list stays in order; a
                // second path to an item adds nothing.
                if let Some(reachable) = items.of(def, &makers)
                    && reachable.last() != Some(&from)
                {
                    reachable.push(from);
                }
            }
        }
    }
    // The types made by the functions of a type, once the types are done.
    for index in 0..items.made_types.len() {
        let maker = &fns[items.made_types[index].maker.0 as usize];
        let Some(owner) = maker.owner else {
            continue;
        };
        // A function written in a made type makes a type reachable where the
        // type it is written in is (ADR 0130).
        let found = match owner.made {
            Some(outer) => {
                let outer = &items.made_types[outer.0 as usize];
                Some((outer.module, outer.reachable.as_slice()))
            }
            None => items.owner(owner.ty),
        };
        let Some((module, owner_reachable)) = found else {
            continue;
        };
        let reachable = match maker.vis {
            Visibility::Pub => owner_reachable.to_vec(),
            Visibility::Private => (0..modules.len())
                .map(|inner| ModuleId(inner as u32))
                .filter(|&inner| hir::is_within(modules, inner, module))
                .collect(),
        };
        items.made_types[index].reachable = reachable;
    }
}

/// What a name in a module's namespace is (ADR 0049).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Def {
    Fn(FnId),
    Struct(StructId),
    BitStruct(BitStructId),
    Enum(EnumId),
    Const(ConstId),
    Static(StaticId),
    PeripheralType(PeripheralTypeId),
    Peripheral(PeripheralId),
    Module(ModuleId),
}

impl Def {
    /// How diagnostics name what it is.
    fn what(self) -> &'static str {
        match self {
            Def::Fn(_) => "a function",
            Def::Struct(_) => "a struct",
            Def::BitStruct(_) => "a bit-field struct",
            Def::Enum(_) => "an enum",
            Def::Const(_) => "a constant",
            Def::Static(_) => "a static",
            Def::PeripheralType(_) => "a peripheral type",
            Def::Peripheral(_) => "a peripheral",
            Def::Module(_) => "a module",
        }
    }
}

/// What a name in a module's namespace stands for: an item or a child
/// module, or what a `use` names, resolved when first needed (ADR 0049).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Binding {
    Def(Def),
    /// The index of the `use` in `Lowerer::uses`.
    Use(usize),
}

/// A name in a module's namespace: an item, a child module or a name a
/// `use` brings in.
#[derive(Clone, Copy, Debug)]
struct Entry {
    binding: Binding,
    vis: Visibility,
    /// The span of its name where it is declared.
    span: Span,
}

/// What a function declared in the program is: one of a module, or one of a
/// type (ADR 0113).
#[derive(Clone, Copy)]
enum Owner {
    /// A function of a module.
    Free,
    /// A function of the type of its `impl`.
    Type(Def),
    /// A function of an `impl` whose type was reported: not lowered.
    Skipped,
    /// A function written inside the made type of the function with this id
    /// (ADR 0130).
    Made(FnId),
}

/// An `impl` block, in the module it is written in.
#[derive(Clone, Copy)]
struct ImplItem<'a> {
    decl: &'a ast::ImplDecl,
    module: ModuleId,
    /// The index in `Items::fns` of its first function.
    first_fn: usize,
    /// Written in `core` (ADR 0052).
    in_core: bool,
}

/// The type expression that `decl` makes, if it is the final expression of a
/// function whose return type is written `type`: the one place a type is made
/// (ADR 0129).
fn made_type_of(decl: &ast::FnDecl) -> Option<&ast::MadeType> {
    let returns_type = (decl.ret.as_ref()).is_some_and(|ret| matches!(ret.kind, ast::TyKind::Type));
    match &decl.body.as_ref()?.tail.as_ref()?.kind {
        ast::ExprKind::MadeType(made) if returns_type => Some(made),
        _ => None,
    }
}

/// `resolve::reserved-name` for the function `name`, at `span`: a name that
/// starts with `__` is the runtime support's (ADR 0020).
fn reserved_name(name: &str, span: Span) -> Diagnostic {
    Diagnostic::error(
        "resolve::reserved-name",
        format!("`{name}` is a reserved name"),
    )
    .label(span, "names starting with `__` are reserved")
    .help("the runtime support functions of `core` use them (ADR 0020, 0052)")
}

/// `resolve::duplicate-item` for the function `name` of a type, written at
/// `span` where the type has a name at `first` already: the later of the two
/// is the one reported (ADR 0113).
fn duplicate_item(name: &str, span: Span, first: Span) -> Diagnostic {
    let (again, before) = if (span.file, span.lo) < (first.file, first.lo) {
        (first, span)
    } else {
        (span, first)
    };
    Diagnostic::error(
        "resolve::duplicate-item",
        format!("`{name}` is defined more than once"),
    )
    .label(again, "redefined here")
    .label(before, "first defined here")
    .help("the functions of a type, and the variants of an enum, share one namespace (ADR 0113)")
}

/// What the functions written inside a made type see of it (ADR 0130).
struct MadeInfo {
    /// The function that makes the type, as its path shows it: the start of
    /// the paths of its functions.
    path: String,
    /// The `comptime` parameters of the function that makes the type, in
    /// order, with the span of each name: the first parameters of the
    /// functions written inside it, constants of their instances.
    params: Vec<(String, Ty, Span)>,
    /// Its functions, with its variants if it is an enum (ADR 0113, 0130).
    names: HashMap<String, TypeName>,
    /// The scopes of the function that makes it, which its functions do not
    /// see: a name found there is reported as a variable they do not see.
    hidden: Vec<HashMap<String, LocalId>>,
}

/// A name in the namespace of a type (ADR 0113).
#[derive(Clone, Copy)]
enum TypeName {
    Fn(TypeFn),
    /// A variant of an enum, with the span of its name.
    Variant(Span),
}

impl TypeName {
    fn name_span(self) -> Span {
        match self {
            TypeName::Fn(f) => f.name_span,
            TypeName::Variant(span) => span,
        }
    }
}

/// A function of a type, as the namespace of the type holds it.
#[derive(Clone, Copy)]
struct TypeFn {
    id: FnId,
    vis: Visibility,
    name_span: Span,
}

/// A name a `use` brings in (ADR 0049): one per path of the declaration.
struct Use {
    /// The path from the module of the `use`, the prefix before braces
    /// included.
    path: ast::Path,
    /// The path as written: between the braces, without the prefix.
    span: Span,
    /// The name it brings in: the one after `as`, or the path's last.
    name: ast::Ident,
    module: ModuleId,
    vis: Visibility,
    /// Declared in `core` (ADR 0052).
    in_core: bool,
    state: UseState,
}

/// How far a `use` is resolved; each is resolved once, when first needed
/// (ADR 0049).
#[derive(Clone, Copy)]
enum UseState {
    Unresolved,
    /// Being resolved: met again then, it is in a cycle.
    Resolving,
    Resolved(Def),
    /// Reported, or naming what was.
    Failed,
}

/// The items of every module, each with the module it is declared in, and
/// each module's namespace (ADR 0049), gathered before any item is lowered.
struct Items<'a> {
    modules: Vec<ModuleDef>,
    namespaces: Vec<HashMap<String, Entry>>,
    /// The index in `fns` of `core`'s first function, and its id: every
    /// body of the program comes before `core`'s (ADR 0052), those run at
    /// compile time included, so `core`'s functions are not numbered by
    /// their index.
    core_fns: usize,
    core_fn_base: u32,
    /// The functions of modules and, at the position of their `impl` block,
    /// the functions of types (ADR 0113), so that ids follow the source.
    fns: Vec<(&'a ast::FnDecl, ModuleId)>,
    /// What each of `fns` is: a function of a module, or of a type, once its
    /// `impl` is resolved (`resolve_impls`).
    fn_owners: Vec<Owner>,
    /// The functions written inside the type that each function makes, by the
    /// id of the maker, in order (ADR 0130). They follow every function of
    /// the module tree they are in, so that the ids of the others are those
    /// they have without made types.
    made_fns: HashMap<FnId, Vec<FnId>>,
    impls: Vec<ImplItem<'a>>,
    /// The namespace of the functions of each type, with an enum's variants
    /// (ADR 0113).
    type_namespaces: HashMap<Def, HashMap<String, TypeName>>,
    /// The functions of each type, in the order of its `impl` blocks.
    type_fns: HashMap<Def, Vec<FnId>>,
    structs: Vec<(&'a ast::StructDecl, ModuleId)>,
    bit_structs: Vec<(&'a ast::BitStructDecl, ModuleId)>,
    enums: Vec<(&'a ast::EnumDecl, ModuleId)>,
    consts: Vec<(&'a ast::ConstDecl, ModuleId)>,
    statics: Vec<(&'a ast::StaticDecl, ModuleId)>,
    comptimes: Vec<(&'a ast::ComptimeDecl, ModuleId)>,
    memories: Vec<(&'a ast::MemoryDecl, ModuleId)>,
    peripheral_types: Vec<(&'a ast::PeripheralTypeDecl, ModuleId)>,
    peripherals: Vec<(&'a ast::PeripheralDecl, ModuleId)>,
    /// Each `mod`, with the module that declares it.
    mods: Vec<(&'a ast::ModDecl, ModuleId)>,
    /// Each `use` declaration, with its module, and each name they bring in.
    use_decls: Vec<(&'a ast::UseDecl, ModuleId)>,
    uses: Vec<Use>,
    /// Each `resolve::duplicate-item`, reported after the items are
    /// lowered, as they were with one namespace.
    duplicates: Vec<Diagnostic>,
}

impl<'a> Items<'a> {
    /// How many items of each kind are gathered so far.
    fn counts(&self) -> Counts {
        Counts {
            structs: self.structs.len(),
            bit_structs: self.bit_structs.len(),
            enums: self.enums.len(),
            fns: self.fns.len(),
            consts: self.consts.len(),
            statics: self.statics.len(),
            comptimes: self.comptimes.len(),
            memories: self.memories.len(),
            peripheral_types: self.peripheral_types.len(),
            peripherals: self.peripherals.len(),
        }
    }

    /// How many bodies the items from `from` to `to` have: one per
    /// function, constant, static with an initializer, `comptime` block
    /// and variant.
    fn bodies(&self, from: Counts, to: Counts) -> u32 {
        let statics = self.statics[from.statics..to.statics]
            .iter()
            .filter(|(decl, _)| !decl.external)
            .count();
        let variants: usize = self.enums[from.enums..to.enums]
            .iter()
            .map(|(decl, _)| decl.variants.len())
            .sum();
        let count = (to.fns - from.fns)
            + (to.consts - from.consts)
            + statics
            + (to.comptimes - from.comptimes)
            + variants;
        count as u32
    }

    /// Gathers `items`, declared in `module`, and those of the modules
    /// among them, depth first in the order written; `in_core` if they are
    /// `core`'s (ADR 0052).
    fn collect(
        &mut self,
        items: &'a [ast::Item],
        module: ModuleId,
        in_core: bool,
        diags: &mut Diagnostics,
    ) {
        for item in items {
            let (name, vis, def) = match item {
                ast::Item::Use(decl) => {
                    self.use_decl(decl, module, in_core);
                    continue;
                }
                ast::Item::Fn(decl) => {
                    self.fns.push((decl, module));
                    self.fn_owners.push(Owner::Free);
                    let id = self.fn_id(self.fns.len() - 1);
                    (&decl.name, decl.vis, Def::Fn(id))
                }
                ast::Item::Impl(decl) => {
                    self.impls.push(ImplItem {
                        decl,
                        module,
                        first_fn: self.fns.len(),
                        in_core,
                    });
                    for f in &decl.fns {
                        self.fns.push((f, module));
                        // Until the type of the `impl` is resolved.
                        self.fn_owners.push(Owner::Skipped);
                    }
                    continue;
                }
                ast::Item::Struct(decl) => {
                    self.structs.push((decl, module));
                    let id = StructId(self.structs.len() as u32 - 1);
                    (&decl.name, decl.vis, Def::Struct(id))
                }
                ast::Item::BitStruct(decl) => {
                    self.bit_structs.push((decl, module));
                    let id = BitStructId(self.bit_structs.len() as u32 - 1);
                    (&decl.name, decl.vis, Def::BitStruct(id))
                }
                ast::Item::Enum(decl) => {
                    self.enums.push((decl, module));
                    let id = EnumId(self.enums.len() as u32 - 1);
                    (&decl.name, decl.vis, Def::Enum(id))
                }
                ast::Item::Const(decl) => {
                    self.consts.push((decl, module));
                    let id = ConstId(self.consts.len() as u32 - 1);
                    (&decl.name, decl.vis, Def::Const(id))
                }
                ast::Item::Static(decl) => {
                    self.statics.push((decl, module));
                    let id = StaticId(self.statics.len() as u32 - 1);
                    (&decl.name, decl.vis, Def::Static(id))
                }
                ast::Item::Comptime(decl) => {
                    self.comptimes.push((decl, module));
                    continue;
                }
                ast::Item::Memory(decl) => {
                    self.memories.push((decl, module));
                    continue;
                }
                ast::Item::PeripheralType(decl) => {
                    self.peripheral_types.push((decl, module));
                    let id = PeripheralTypeId(self.peripheral_types.len() as u32 - 1);
                    (&decl.name, decl.vis, Def::PeripheralType(id))
                }
                ast::Item::Peripheral(decl) => {
                    self.peripherals.push((decl, module));
                    let id = PeripheralId(self.peripherals.len() as u32 - 1);
                    (&decl.name, decl.vis, Def::Peripheral(id))
                }
                ast::Item::Mod(decl) => {
                    let id = ModuleId(self.modules.len() as u32);
                    self.modules.push(ModuleDef {
                        name: decl.name.name.clone(),
                        path: item_path(&self.modules, module, &decl.name.name),
                        name_span: Some(decl.name.span),
                        parent: Some(module),
                        vis: visibility(decl.vis),
                    });
                    self.namespaces.push(HashMap::new());
                    self.mods.push((decl, module));
                    self.declare(
                        module,
                        &decl.name,
                        visibility(decl.vis),
                        Binding::Def(Def::Module(id)),
                        in_core,
                        diags,
                    );
                    if let Some(items) = &decl.items {
                        self.collect(items, id, in_core, diags);
                    }
                    continue;
                }
            };
            self.declare(
                module,
                name,
                visibility(vis),
                Binding::Def(def),
                in_core,
                diags,
            );
        }
    }

    /// Gathers the functions written inside the made types of the functions
    /// `fns[from..]`, and of those they make in turn, at the end of `fns`
    /// (ADR 0130): they come after the function that makes their type, which
    /// is lowered first, and no id of a function without them changes.
    fn collect_made_fns(&mut self, from: usize) {
        let mut index = from;
        while index < self.fns.len() {
            let (decl, module) = self.fns[index];
            if let Some(made) = made_type_of(decl)
                && !made.fns.is_empty()
            {
                let maker = self.fn_id(index);
                let mut ids = Vec::new();
                for f in &made.fns {
                    self.fns.push((f, module));
                    self.fn_owners.push(Owner::Made(maker));
                    ids.push(self.fn_id(self.fns.len() - 1));
                }
                self.made_fns.insert(maker, ids);
            }
            index += 1;
        }
    }

    /// The id of the function at `index` of `fns`: its index, but for
    /// `core`'s, which come after every body of the program.
    fn fn_id(&self, index: usize) -> FnId {
        match index.checked_sub(self.core_fns) {
            Some(i) => FnId(self.core_fn_base + i as u32),
            None => FnId(index as u32),
        }
    }

    /// Resolves the type of each `impl` and gives its functions the
    /// namespace of that type, once every item is declared (ADR 0113). The
    /// type is a struct, a bit-field struct, an enum or a peripheral type
    /// declared in the module of the `impl`, not one a `use` brings in; any
    /// other name is reported once, at the name, and the functions of the
    /// block are skipped, so that their `Self` and `self` give no further
    /// errors.
    fn resolve_impls(&mut self, diags: &mut Diagnostics) {
        for i in 0..self.impls.len() {
            let ImplItem {
                decl,
                module,
                first_fn,
                in_core,
            } = self.impls[i];
            let Some(def) = self.impl_type(&decl.name, module, diags) else {
                continue;
            };
            for (j, f) in decl.fns.iter().enumerate() {
                let index = first_fn + j;
                self.fn_owners[index] = Owner::Type(def);
                let id = self.fn_id(index);
                self.type_fns.entry(def).or_default().push(id);
                self.declare_type_fn(def, f, id, in_core, diags);
            }
        }
    }

    /// The type that the `impl` of `name`, in `module`, is for, or `None`
    /// once reported (`resolve::impl-type`, `resolve::unknown-type`).
    fn impl_type(
        &self,
        name: &ast::Ident,
        module: ModuleId,
        diags: &mut Diagnostics,
    ) -> Option<Def> {
        let what = if is_builtin_type(&name.name) {
            "a built-in type".to_owned()
        } else if name.name == "core" {
            "a module".to_owned()
        } else {
            match self.namespaces[module.0 as usize].get(&name.name) {
                None => {
                    diags.push(
                        Diagnostic::error(
                            "resolve::unknown-type",
                            format!("unknown type `{}`", name.name),
                        )
                        .label(
                            name.span,
                            format!(
                                "not found in {}",
                                self.modules[module.0 as usize].describe()
                            ),
                        )
                        .help("an `impl` block is written in the module that declares its type (ADR 0113)"),
                    );
                    return None;
                }
                Some(Entry {
                    binding:
                        Binding::Def(
                            def @ (Def::Struct(_)
                            | Def::BitStruct(_)
                            | Def::Enum(_)
                            | Def::PeripheralType(_)),
                        ),
                    ..
                }) => return Some(*def),
                Some(Entry {
                    binding: Binding::Use(_),
                    ..
                }) => "brought in by a `use`, not declared here".to_owned(),
                Some(Entry {
                    binding: Binding::Def(def),
                    ..
                }) => format!("{}, not a type declared here", def.what()),
            }
        };
        diags.push(
            Diagnostic::error(
                "resolve::impl-type",
                format!(
                    "`{}` is not a struct, an enum or a peripheral type declared in this module",
                    name.name
                ),
            )
            .label(name.span, what)
            .help("an `impl` block gives functions to a struct, a bit-field struct, an enum or a peripheral type declared in the module it is written in: not to a built-in type, nor to a type brought in with `use`, nor to a peripheral (ADR 0113)"),
        );
        None
    }

    /// Adds the function `f`, whose id is `id`, to the namespace of the
    /// type `def`: an enum's variants are in it too, so a function named
    /// like one, or like another function, is a duplicate (ADR 0113). A
    /// name starting with `__` is reserved in the program (ADR 0020); a
    /// function of a type may otherwise have any name, a built-in one
    /// included.
    fn declare_type_fn(
        &mut self,
        def: Def,
        f: &ast::FnDecl,
        id: FnId,
        in_core: bool,
        diags: &mut Diagnostics,
    ) {
        let name = f.name.name.as_str();
        if !in_core && name.starts_with("__") {
            diags.push(reserved_name(name, f.name.span));
        }
        let namespace = self.type_namespaces.entry(def).or_insert_with(|| {
            let mut names = HashMap::new();
            if let Def::Enum(e) = def {
                for variant in &self.enums[e.0 as usize].0.variants {
                    names
                        .entry(variant.name.name.clone())
                        .or_insert(TypeName::Variant(variant.name.span));
                }
            }
            names
        });
        let entry = TypeName::Fn(TypeFn {
            id,
            vis: visibility(f.vis),
            name_span: f.name.span,
        });
        let Some(first) = namespace.get(name) else {
            namespace.insert(name.to_owned(), entry);
            return;
        };
        let first = first.name_span();
        self.duplicates
            .push(duplicate_item(name, f.name.span, first));
    }

    /// Gathers the names the `use` declaration `decl`, of `module`, brings
    /// in; they are declared after every item (`declare_uses`).
    fn use_decl(&mut self, decl: &'a ast::UseDecl, module: ModuleId, in_core: bool) {
        self.use_decls.push((decl, module));
        for name in &decl.names {
            let path = match &decl.prefix {
                Some(prefix) => ast::Path {
                    segments: prefix
                        .segments
                        .iter()
                        .chain(&name.path.segments)
                        .cloned()
                        .collect(),
                    span: prefix.span.to(name.path.span),
                },
                None => name.path.clone(),
            };
            let last = &name.path.segments[name.path.segments.len() - 1];
            self.uses.push(Use {
                path,
                span: name.path.span,
                name: name.alias.as_ref().unwrap_or(last).clone(),
                module,
                vis: visibility(decl.vis),
                in_core,
                state: UseState::Unresolved,
            });
        }
    }

    /// Adds the name of each `use` to the namespace of its module, after
    /// every item, so that an item keeps its name against a `use` whichever
    /// is written first (ADR 0049).
    fn declare_uses(&mut self, diags: &mut Diagnostics) {
        for id in 0..self.uses.len() {
            let u = &self.uses[id];
            let (module, name, vis, in_core) = (u.module, u.name.clone(), u.vis, u.in_core);
            self.declare(module, &name, vis, Binding::Use(id), in_core, diags);
        }
    }

    /// Adds `name` to the namespace of `module`, unless it is taken: one
    /// name per module for items, modules and `use`s alike (ADR 0029,
    /// 0049). No item, module or `use` of the program takes a built-in
    /// name, a name starting with `__` (ADR 0020) or `core` (ADR 0052), in
    /// any module; no module of the root is named `llvm` (ADR 0051). The
    /// items of `core` (`in_core`) are not checked: they are the compiler's.
    fn declare(
        &mut self,
        module: ModuleId,
        ident: &ast::Ident,
        vis: Visibility,
        binding: Binding,
        in_core: bool,
        diags: &mut Diagnostics,
    ) {
        let name = ident.name.as_str();
        let is_use = matches!(binding, Binding::Use(_));
        // `use u8;` names a built-in by its own name: it brings nothing in,
        // and is reported once, as naming a built-in (`resolve_use`).
        if let Binding::Use(id) = binding
            && plain_name(&self.uses[id].path).is_some_and(|single| single.name == name)
            && builtin_what(name).is_some()
        {
            return;
        }
        if !in_core {
            let reserved = if let Some(help) = builtin_fn(name) {
                Some((
                    "a built-in function has this name".to_owned(),
                    help.to_owned(),
                ))
            } else if name.starts_with("__") {
                Some((
                    "names starting with `__` are reserved".to_owned(),
                    "the runtime support functions of `core` use them (ADR 0020, 0052)".to_owned(),
                ))
            } else if name == "core" {
                Some((
                    "the name of the module `core`".to_owned(),
                    "every module names the module `core`, shipped with the compiler, by this name, as in `core::memcpy`, so no item, module or `use` of the program can take it (ADR 0052)".to_owned(),
                ))
            } else if name == "llvm"
                && module == ModuleId::ROOT
                && matches!(binding, Binding::Def(Def::Module(_)))
            {
                Some((
                    "reserved for LLVM in the root module".to_owned(),
                    "the symbols of its items would start with `llvm.`, which LLVM reserves for its intrinsics (ADR 0051)".to_owned(),
                ))
            } else if name == "llvm"
                && module == ModuleId::ROOT
                && matches!(
                    binding,
                    Binding::Def(
                        Def::Struct(_) | Def::BitStruct(_) | Def::Enum(_) | Def::PeripheralType(_)
                    )
                )
            {
                Some((
                    "reserved for LLVM in the root module".to_owned(),
                    "the symbols of the functions of a type start with its name, so those of `llvm` would start with `llvm.`, which LLVM reserves for its intrinsics (ADR 0051, 0113)".to_owned(),
                ))
            } else if name == "rt"
                && module == ModuleId::ROOT
                && matches!(binding, Binding::Def(Def::Module(_)))
            {
                Some((
                    "reserved for `core` in the root module".to_owned(),
                    "the files of `core` are named `rt/core.ers` and `rt/builtins.ers`, so the files of this module could be named like them: give it another name, or put it inside another module (ADR 0056)".to_owned(),
                ))
            } else {
                None
            };
            if let Some((label, help)) = reserved {
                diags.push(
                    Diagnostic::error(
                        "resolve::reserved-name",
                        format!("`{name}` is a reserved name"),
                    )
                    .label(ident.span, label)
                    .help(help),
                );
            }
        }
        // The built-in types are in every module (ADR 0029, 0049): in M6,
        // `Option(u32)` is a call resolved there (ADR 0045). `core` declares
        // the functions `Option` and `Result` (ADR 0139), the only items that
        // have the name of a built-in type.
        if is_builtin_type(name) && !(in_core && BuiltinEnum::from_name(name).is_some()) {
            diags.push(
                Diagnostic::error(
                    "resolve::duplicate-type",
                    format!("`{name}` is a built-in type"),
                )
                .label(ident.span, "cannot be redefined"),
            );
        }
        let entry = Entry {
            binding,
            vis,
            span: ident.span,
        };
        let namespace = &mut self.namespaces[module.0 as usize];
        let Some(first) = namespace.get(name) else {
            namespace.insert(name.to_owned(), entry);
            return;
        };
        let help = if matches!(first.binding, Binding::Use(_)) || is_use {
            "a module's items, its modules and the names its `use` declarations bring in share one namespace (ADR 0049)"
        } else if matches!(first.binding, Binding::Def(Def::Module(_)))
            || matches!(binding, Binding::Def(Def::Module(_)))
        {
            "the items and modules of a module share one namespace (ADR 0049)"
        } else {
            "functions, structs, enums, constants, statics, peripheral types and peripherals share one namespace (ADR 0029, 0030, 0035, 0058)"
        };
        // A repeated name keeps its first definition, but an item keeps it
        // against a `use`, even one written before it: the labels follow
        // the source.
        let (again, before) = if (ident.span.file, ident.span.lo) < (first.span.file, first.span.lo)
        {
            (first.span, ident.span)
        } else {
            (ident.span, first.span)
        };
        self.duplicates.push(
            Diagnostic::error(
                "resolve::duplicate-item",
                format!("`{name}` is defined more than once"),
            )
            .label(again, "redefined here")
            .label(before, "first defined here")
            .help(help),
        );
    }
}

fn visibility(vis: ast::Visibility) -> Visibility {
    match vis {
        ast::Visibility::Private => Visibility::Private,
        ast::Visibility::Pub => Visibility::Pub,
    }
}

/// The path of the item `name` of `module`, as diagnostics and dumps show
/// it: from the root module, and only its name in the root (ADR 0049).
fn item_path(modules: &[ModuleDef], module: ModuleId, name: &str) -> String {
    let prefix = &modules[module.0 as usize].path;
    if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}::{name}")
    }
}

/// Whether `name` is a built-in type: `bool`, an integer type, `Option`
/// or `Result` (ADR 0029, 0045).
fn is_builtin_type(name: &str) -> bool {
    name == "bool" || IntTy::from_name(name).is_some() || BuiltinEnum::from_name(name).is_some()
}

/// What the built-in name `name` is, as diagnostics say it, if it is one.
fn builtin_what(name: &str) -> Option<&'static str> {
    if is_builtin_type(name) {
        Some("a built-in type")
    } else if builtin_fn(name).is_some() {
        Some("a built-in function")
    } else {
        None
    }
}

/// The built-in function named `name`, as a help saying how it is called
/// and which ADRs define it. A call by that name is always the built-in,
/// so no item can have it.
fn builtin_fn(name: &str) -> Option<&'static str> {
    match name {
        "assert" => Some("`assert(cond)` and `assert(cond, msg)` are built in (ADR 0029, 0031)"),
        "len" => Some("`len(s)` is built in (ADR 0031)"),
        "slice" => Some("`slice(p, n)` is built in (ADR 0031)"),
        "end" => Some("`end(e)` is built in (ADR 0102)"),
        "compile_error" => Some("`compile_error(msg)` is built in (ADR 0144)"),
        _ => TypeQuery::from_name(name)
            .map(query_is_built_in)
            .or_else(|| MemberQuery::from_name(name).map(member_query_is_built_in)),
    }
}

/// The help of `builtin_fn` for the function that asks `query` of a member.
fn member_query_is_built_in(query: MemberQuery) -> &'static str {
    match query {
        MemberQuery::HasField => "`has_field(t, name)` is built in (ADR 0148)",
        MemberQuery::FieldType => "`field_type(t, name)` is built in (ADR 0148)",
        MemberQuery::HasFn => "`has_fn(t, name)` is built in (ADR 0148)",
        MemberQuery::IsGenericFn => "`is_generic_fn(t, name)` is built in (ADR 0148)",
        MemberQuery::FnParams => "`fn_params(t, name)` is built in (ADR 0148)",
        MemberQuery::FnParam => "`fn_param(t, name, i)` is built in (ADR 0148)",
        MemberQuery::FnReturn => "`fn_return(t, name)` is built in (ADR 0148)",
    }
}

/// The help of `builtin_fn` for the function that asks `query`.
fn query_is_built_in(query: TypeQuery) -> &'static str {
    match query {
        TypeQuery::Copy => "`is_copy(t)` is built in (ADR 0131)",
        TypeQuery::Integer => "`is_integer(t)` is built in (ADR 0145)",
        TypeQuery::Signed => "`is_signed(t)` is built in (ADR 0145)",
        TypeQuery::Pointer => "`is_pointer(t)` is built in (ADR 0145)",
        TypeQuery::Reference => "`is_reference(t)` is built in (ADR 0145)",
        TypeQuery::Array => "`is_array(t)` is built in (ADR 0145)",
        TypeQuery::Slice => "`is_slice(t)` is built in (ADR 0145)",
        TypeQuery::Struct => "`is_struct(t)` is built in (ADR 0145)",
        TypeQuery::Enum => "`is_enum(t)` is built in (ADR 0145)",
    }
}

/// A path as written, `uart::Mode::Run`.
fn written(path: &ast::Path) -> String {
    written_segments(&path.segments)
}

/// Segments of a path as written, separated by `::`.
fn written_segments(segments: &[ast::Ident]) -> String {
    let names: Vec<&str> = segments.iter().map(|s| s.name.as_str()).collect();
    names.join("::")
}

/// The name a path is, if it is one name other than `crate` and `super`:
/// one that may be a local, a built-in or an item of the current module.
fn plain_name(path: &ast::Path) -> Option<&ast::Ident> {
    path.as_single()
        .filter(|name| !matches!(name.name.as_str(), "crate" | "super"))
}

/// The struct, bit-field struct, enum or peripheral type that `ty` is, if it
/// is one: what has functions (ADR 0113).
fn type_def(ty: Ty) -> Option<Def> {
    match ty {
        Ty::Struct(s) => Some(Def::Struct(s.id)),
        Ty::BitStruct(s) => Some(Def::BitStruct(s.id)),
        Ty::Enum(e) => Some(Def::Enum(e.id)),
        Ty::Peripheral(p) => Some(Def::PeripheralType(p.id)),
        _ => None,
    }
}

/// The last segment of `path`, which names what the path does.
fn last_segment(path: &ast::Path) -> &ast::Ident {
    &path.segments[path.segments.len() - 1]
}

/// What a path names (ADR 0049).
enum Named {
    Item(Def),
    Variant(EnumId, u32),
    /// A function of the type, which the last segment names (ADR 0113).
    TypeFn(Def, FnId),
    /// The last segment names nothing in this module; the caller reports
    /// it, as the error of its position.
    Missing(ModuleId),
    /// The last segment names no function of the type, nor, for an enum, a
    /// variant; the caller reports it, as the error of its position
    /// (`Lowerer::no_function`).
    NoFunction(Def),
    /// Reported.
    Failed,
}

/// What a name is in a module's namespace, a `use` resolved to what it
/// names.
enum Lookup {
    Found(Def),
    Missing,
    /// A `use` that failed, which was reported.
    Failed,
}

/// `core::arch` defines `_start` (ADR 0083), so a program may not: an item of
/// the program named `_start` is reserved, `core`'s own is exempt. The bodies
/// include those computing constants and statics, named after them.
fn check_start(fns: &[Fn], statics: &[StaticDef], core_root: ModuleId, diags: &mut Diagnostics) {
    let in_program = |module: ModuleId| !module.in_core(core_root);
    let bodies = (fns.iter())
        .filter(|f| in_program(f.module))
        .map(|f| (f.name.as_str(), f.name_span));
    // An `extern static` has no body.
    let externs = statics
        .iter()
        .filter(|s| in_program(s.module) && s.init.is_none())
        .map(|s| (s.name.as_str(), s.name_span));
    for (_, span) in bodies.chain(externs).filter(|(name, _)| *name == "_start") {
        diags.push(
            Diagnostic::error("resolve::reserved-name", "`_start` is a reserved name")
                .label(span, "reserved for the startup code")
                .help("`core::arch` defines `_start`, which sets up the stack and jumps to the entry function (ADR 0083)"),
        );
    }
}

/// A function or static with a symbol, as `check_symbols` compares them.
struct Symbol<'a> {
    symbol: &'a str,
    path: &'a str,
    span: Span,
    external: bool,
    def: Def,
    /// An item of `core` (ADR 0052).
    in_core: bool,
}

/// Every symbol of the program and of `core` is unique (ADR 0051, 0052):
/// two functions or statics with one, in any modules, are
/// `resolve::duplicate-symbol`, each later one reported against the first.
/// A `comptime fn` and a type function are left out: they have no symbol
/// (ADR 0147).
/// An item that did not get its name in its module's namespace was reported
/// as `resolve::duplicate-item`, and an item of the program named with `__`
/// as `resolve::reserved-name` (ADR 0020): both are left out, the latter
/// since `core` gives such names as symbols; so is an item of the program
/// named `_start`, reported by `check_start`, which `core`'s private `_start`
/// would otherwise collide with (ADR 0083). `core`'s files come after the
/// program's, so an item of the program taking a symbol of `core` is
/// reported at the program's item, with a help naming what to call instead
/// (ADR 0052).
fn check_symbols(
    fns: &[Fn],
    statics: &[StaticDef],
    namespaces: &[HashMap<String, Entry>],
    type_namespaces: &HashMap<Def, HashMap<String, TypeName>>,
    uses: &[Use],
    core_root: ModuleId,
    diags: &mut Diagnostics,
) {
    let in_core = |module: ModuleId| module.in_core(core_root);
    // Whether the item holds its name in its module, and is not an item of
    // the program with a reserved name.
    let checked = |module: ModuleId, name: &str, def: Def| {
        (in_core(module) || !(name.starts_with("__") || name == "_start"))
            && namespaces[module.0 as usize]
                .get(name)
                .is_some_and(|entry| entry.binding == Binding::Def(def))
    };
    // A function of a type holds its name in the namespace of the type.
    let type_checked = |f: &Fn, owner: hir::FnOwner, id: FnId| {
        (in_core(f.module) || !(f.name.starts_with("__") || f.name == "_start"))
            && type_def(owner.ty)
                .and_then(|def| type_namespaces.get(&def))
                .and_then(|names| names.get(&f.name))
                .is_some_and(|name| matches!(name, TypeName::Fn(held) if held.id == id))
    };
    let mut items: Vec<Symbol> = Vec::new();
    for (i, f) in fns.iter().enumerate() {
        let Some(symbol) = &f.symbol else { continue };
        // A compile-time function and a type function have no symbol: nothing
        // is compiled for the target (ADR 0147).
        if f.is_comptime_fn || f.is_type_fn() {
            continue;
        }
        let def = Def::Fn(FnId(i as u32));
        let held = match f.owner {
            Some(owner) => type_checked(f, owner, FnId(i as u32)),
            None => checked(f.module, &f.name, def),
        };
        if held {
            let item = Symbol {
                symbol,
                path: &f.path,
                span: f.name_span,
                external: f.body.is_none(),
                def,
                in_core: in_core(f.module),
            };
            items.push(item);
        }
    }
    for (i, s) in statics.iter().enumerate() {
        let def = Def::Static(StaticId(i as u32));
        if checked(s.module, &s.name, def) {
            let item = Symbol {
                symbol: &s.symbol,
                path: &s.path,
                span: s.name_span,
                external: s.init.is_none(),
                def,
                in_core: in_core(s.module),
            };
            items.push(item);
        }
    }
    // In source order, so that the first is the one declared first.
    items.sort_by_key(|item| (item.span.file, item.span.lo));

    let mut firsts: HashMap<&str, &Symbol> = HashMap::new();
    for again in &items {
        let Some(&first) = firsts.get(again.symbol) else {
            firsts.insert(again.symbol, again);
            continue;
        };
        let symbol = again.symbol;
        let diag = Diagnostic::error(
            "resolve::duplicate-symbol",
            format!("the symbol `{symbol}` is given to more than one item"),
        );
        let diag = if again.in_core || first.in_core {
            let (item, core_item) = if again.in_core {
                (first, again)
            } else {
                (again, first)
            };
            let call = core_path(namespaces, uses, core_root, core_item);
            diag.label(item.span, format!("given here, to `{}`", item.path))
                .label(
                    core_item.span,
                    format!("and here, in `core`, to `{}`", core_item.path),
                )
                .help(format!(
                    "`{call}` has this symbol (ADR 0052): call it rather than declaring another, or give this item another name (ADR 0051)"
                ))
        } else {
            let help = if again.external && first.external {
                "an `extern` item has its own name as its symbol in any module: declare it in one module, and bring it into the others with `use` or name it by its path (ADR 0049, 0051)"
            } else {
                "an item of the root module, an `#[export]` item and an `extern` item each have their own name as their symbol: rename one of the two (ADR 0051)"
            };
            diag.label(again.span, format!("given again here, to `{}`", again.path))
                .label(first.span, format!("first given here, to `{}`", first.path))
                .help(help)
        };
        diags.push(diag);
    }
}

/// How a program names `item`, an item of `core`: by the `pub` name of
/// `core`'s root that stands for it, such as `core::memcpy`, which a `pub
/// use` offers, or else by its path (ADR 0052).
fn core_path(
    namespaces: &[HashMap<String, Entry>],
    uses: &[Use],
    core_root: ModuleId,
    item: &Symbol,
) -> String {
    namespaces[core_root.0 as usize]
        .iter()
        .filter(|(_, entry)| entry.vis == Visibility::Pub)
        .filter(|(_, entry)| match entry.binding {
            Binding::Def(def) => def == item.def,
            Binding::Use(id) => {
                matches!(uses[id].state, UseState::Resolved(def) if def == item.def)
            }
        })
        .map(|(name, _)| format!("core::{name}"))
        .min()
        .unwrap_or_else(|| item.path.to_owned())
}

/// Finds the single function of a special kind (entry or panic), reporting
/// a missing or repeated one.
fn find_unique(fns: &[Fn], kind: FnKind, diags: &mut Diagnostics) -> Option<FnId> {
    let (what, example) = match kind {
        FnKind::Entry => ("entry", "entry fn main() -> ! { ... }"),
        FnKind::Panic => ("panic", "panic fn on_panic() -> ! { loop {} }"),
        FnKind::Plain | FnKind::Naked | FnKind::Interrupt(_) => {
            unreachable!("these functions are not unique")
        }
    };
    let mut found = fns
        .iter()
        .enumerate()
        .filter(|(_, f)| f.kind == kind)
        .map(|(i, f)| (FnId(i as u32), f));

    let Some((id, first)) = found.next() else {
        diags.push(
            Diagnostic::error(
                if kind == FnKind::Entry {
                    "resolve::missing-entry"
                } else {
                    "resolve::missing-panic"
                },
                format!("no {what} function"),
            )
            .help(format!("every program declares exactly one: `{example}`")),
        );
        return None;
    };
    for (_, extra) in found {
        diags.push(
            Diagnostic::error(
                if kind == FnKind::Entry {
                    "resolve::multiple-entries"
                } else {
                    "resolve::multiple-panics"
                },
                format!("a program has exactly one {what} function"),
            )
            .label(extra.name_span, format!("second {what} function"))
            .label(first.name_span, format!("first {what} function")),
        );
    }
    Some(id)
}

/// Finds the interrupt handlers, in the order of the functions' ids, which
/// follows the source (ADR 0084). A vector, told by its enum and its variant
/// (ADR 0089), has one: each further handler of a vector is reported, with
/// the first.
fn find_handlers(fns: &[Fn], enums: &[EnumDef], diags: &mut Diagnostics) -> Vec<FnId> {
    let mut first: HashMap<(EnumId, u32), Span> = HashMap::new();
    let mut handlers = Vec::new();
    for (i, f) in fns.iter().enumerate() {
        let FnKind::Interrupt(at) = f.kind else {
            continue;
        };
        handlers.push(FnId(i as u32));
        let Some(&earlier) = first.get(&(at.enum_id, at.variant)) else {
            first.insert((at.enum_id, at.variant), at.span);
            continue;
        };
        let vector = &enums[at.enum_id.0 as usize];
        diags.push(
            Diagnostic::error(
                "resolve::duplicate-vector",
                format!(
                    "`{}` has more than one handler",
                    vector.variant_path(at.variant as usize)
                ),
            )
            .label(at.span, "served again here")
            .label(earlier, "first served here")
            .help("a vector has one handler: serve the vector in one function, or remove one (ADR 0084)"),
        );
    }
    handlers
}

/// A variable a pattern binds, as lowering collects them (ADR 0040, 0041).
#[derive(Clone)]
struct Bound {
    name: String,
    local: LocalId,
    mutable: bool,
    /// Its name, for `resolve::duplicate-binding`.
    name_span: Span,
    /// Its whole `let`, for `resolve::inconsistent-binding`.
    let_span: Span,
    /// Whether an or-pattern reported it as `resolve::inconsistent-binding`:
    /// the or-patterns around it report nothing more about it.
    reported: bool,
}

/// An or-pattern around a pattern that is in one of its alternatives
/// after the first (ADR 0041).
#[derive(Clone, Copy)]
struct Later<'b> {
    /// How many variables the arm's pattern binds before the or-pattern.
    before: usize,
    /// The variables its first alternative binds. A later alternative's
    /// `let` of one of these names is that variable. The first alternative
    /// was compared with the variables bound before the or-pattern, so a
    /// `let` of such a name repeating one of those was reported there as
    /// `resolve::duplicate-binding`, and is not reported again.
    first: &'b [Bound],
}

/// The `comptime` parameters of the generic function being lowered
/// (ADR 0126): in the scope of the function's parameters, they are constants
/// of its instance, visible to the bodies computed at compile time inside it.
struct GenericScope {
    fn_id: FnId,
    /// The locals of its `comptime` parameters declared so far, in order.
    params: Vec<LocalId>,
    /// The type of each of `params`, which the bodies computed inside the
    /// function cannot read from its locals (ADR 0130).
    types: Vec<Ty>,
}

/// How much of what lowering records of the code it lowers was recorded at a
/// moment (`Lowerer::recorded`): the bodies of the values computed at compile
/// time, and the reports over the types written.
struct Recorded {
    values: usize,
    never_in_memory: usize,
    types_in_memory: usize,
    computed_uses: usize,
    unsized_types: usize,
    peripherals_by_value: usize,
    volatile_peripherals: usize,
    applications: usize,
    array_types: usize,
    reference_types: usize,
}

impl Lowerer<'_> {
    /// What has been recorded so far.
    fn recorded(&self) -> Recorded {
        Recorded {
            values: self.values.len(),
            never_in_memory: self.never_in_memory.len(),
            types_in_memory: self.types_in_memory.len(),
            computed_uses: self.computed_uses.len(),
            unsized_types: self.unsized_types.len(),
            peripherals_by_value: self.peripherals_by_value.len(),
            volatile_peripherals: self.volatile_peripherals.len(),
            applications: self.applications.len(),
            array_types: self.array_types.len(),
            reference_types: self.reference_types.len(),
        }
    }

    /// Forgets what was recorded after `kept`: for code that is lowered to
    /// resolve its names and then dropped, so that nothing that it wrote is
    /// checked or evaluated.
    fn forget_recorded_since(&mut self, kept: Recorded) {
        self.values.truncate(kept.values);
        self.never_in_memory.truncate(kept.never_in_memory);
        self.types_in_memory.truncate(kept.types_in_memory);
        self.computed_uses.truncate(kept.computed_uses);
        self.unsized_types.truncate(kept.unsized_types);
        self.peripherals_by_value
            .truncate(kept.peripherals_by_value);
        self.volatile_peripherals
            .truncate(kept.volatile_peripherals);
        self.applications.truncate(kept.applications);
        self.array_types.truncate(kept.array_types);
        self.reference_types.truncate(kept.reference_types);
    }
}

struct Lowerer<'a> {
    /// The module tree (ADR 0049).
    modules: Vec<ModuleDef>,
    /// Each module's namespace, by module id.
    namespaces: Vec<HashMap<String, Entry>>,
    /// The module of the item being lowered, where its names are looked up
    /// and from which visibility is judged (ADR 0049, 0050).
    module: ModuleId,
    /// The root of `core` (ADR 0052); the modules from it on are `core`'s.
    core_root: ModuleId,
    /// `core::arch::Vector`, which the path after an `interrupt fn`'s `at`
    /// must name a variant of (ADR 0084).
    vector: EnumId,
    /// Every function's declaration, the program's then `core`'s, with its
    /// module; `fn_decl` finds one by id.
    fn_decls: &'a [(&'a ast::FnDecl, ModuleId)],
    /// The namespace of the functions of each type (ADR 0113).
    type_namespaces: HashMap<Def, HashMap<String, TypeName>>,
    /// Inside a function of a type, its type: what `Self` names.
    self_ty: Option<Def>,
    /// `core::Option` and `core::Result` (ADR 0139).
    option_fn: FnId,
    result_fn: FnId,
    /// The index in `fn_decls` of `core`'s first function, and its id.
    core_fns: usize,
    core_fn_base: u32,
    /// Inside `comptime expr`, the number of scopes outside it: their
    /// variables exist only at run time (ADR 0029).
    comptime_floor: Option<usize>,
    /// Lowering code that runs at compile time, where `return` has no
    /// function to leave.
    in_comptime: bool,
    /// The generic function being lowered, if it is one: what its bodies
    /// computed at compile time are part of (ADR 0126).
    generic: Option<GenericScope>,
    /// While the type of a `comptime` parameter is lowered: how many `comptime`
    /// parameters come before it, which the bodies computed in it are marked
    /// with (`Fn::signature_args`, ADR 0136).
    signature_args: Option<usize>,
    /// The type expressions lowered so far (ADR 0129).
    made_types: Vec<MadeTypeDef>,
    /// What the functions written in each of `made_types` see of it, by id
    /// (ADR 0130).
    made_infos: Vec<MadeInfo>,
    /// The functions written inside the type that each function makes
    /// (`Items::made_fns`).
    made_fns: HashMap<FnId, Vec<FnId>>,
    /// The span of the expression that may make a type in the function being
    /// lowered: its final expression, if its return type is written `type`
    /// and the final expression is a made type. `None` once it is lowered.
    made_type_site: Option<Span>,
    /// While the members of a made type are lowered, the type: what `Self`
    /// names there, whatever the function is a function of (ADR 0129).
    made_self: Option<hir::MadeTypeId>,
    /// While a function written inside a made type is lowered, the type: where
    /// `Self::name` and `Self { .. }` are resolved (ADR 0130). Not while the
    /// members of a type that such a function makes are lowered, where
    /// `made_self` is that other type.
    made_fn: Option<hir::MadeTypeId>,
    /// While the members of a made type, or a function written in it, are
    /// lowered, the scopes of the function that makes the type, which they do
    /// not see: a name found there is reported as a variable a made type does
    /// not see (ADR 0129, 0130).
    hidden_scopes: Vec<HashMap<String, LocalId>>,
    /// The id of the function `fn_decl` is lowering.
    current_fn: FnId,
    /// Its path, as diagnostics show it: where the path of a function written
    /// in the type it makes starts (ADR 0130).
    current_path: String,
    /// The id of the first body of a value computed at compile time, and
    /// those bodies.
    value_base: u32,
    values: Vec<Fn>,
    struct_tys: Vec<StructTy>,
    struct_decls: &'a [(&'a ast::StructDecl, ModuleId)],
    bit_struct_tys: Vec<BitStructTy>,
    bit_struct_decls: &'a [(&'a ast::BitStructDecl, ModuleId)],
    enum_tys: Vec<EnumTy>,
    enum_decls: &'a [(&'a ast::EnumDecl, ModuleId)],
    const_decls: &'a [(&'a ast::ConstDecl, ModuleId)],
    static_decls: &'a [(&'a ast::StaticDecl, ModuleId)],
    peripheral_tys: Vec<PeripheralTy>,
    peripheral_type_decls: &'a [(&'a ast::PeripheralTypeDecl, ModuleId)],
    peripheral_decls: &'a [(&'a ast::PeripheralDecl, ModuleId)],
    /// Each name a `use` brings in (ADR 0049).
    uses: Vec<Use>,
    /// The `use`s being resolved, each through the next.
    use_stack: Vec<usize>,
    /// Each `!` written where memory would have its type (ADR 0034).
    never_in_memory: Vec<NeverInMemory>,
    /// Each `type` written where memory would have its type, and each type
    /// computed at compile time written there (ADR 0125).
    types_in_memory: Vec<TypeInMemory>,
    /// Each type computed at compile time, where it is written (ADR 0125).
    computed_uses: Vec<ComputedUse>,
    /// Each `[T]` written where a size is needed (ADR 0031).
    unsized_types: Vec<UnsizedType>,
    /// Each peripheral type written where a value would have it, and each
    /// pointer to one written `volatile` (ADR 0058).
    peripherals_by_value: Vec<PeripheralByValue>,
    volatile_peripherals: Vec<VolatilePeripheral>,
    /// Each `Option(T)` and `Result(T, E)` written (ADR 0045).
    applications: Vec<(Span, Ty)>,
    /// Each array type written, and each slice type written behind a
    /// pointer (ADR 0101).
    array_types: Vec<(Span, Ty)>,
    /// Each reference type written where none may be (ADR 0105).
    reference_types: Vec<ReferenceType>,
    /// The span of the type of each parameter, by its name's
    /// (`Hir::param_type_spans`).
    param_type_spans: HashMap<Span, Span>,
    /// How many references recorded in `reference_types` enclose the type
    /// being lowered: what is inside one is not recorded again.
    reference_reported: u32,
    /// Where a reference type about to be lowered is bound `mut`, if its
    /// type is the outermost of a binding (`binding_ty`).
    mut_binding: Option<hir::ReferencePosition>,
    next_expr: u32,
    /// The next `.V` pattern's id (ADR 0044).
    next_pattern: u32,
    diags: &'a mut Diagnostics,
    /// Locals of the function being lowered.
    locals: Vec<Local>,
    /// Innermost scope last. A `let` shadows earlier names, as in Rust.
    scopes: Vec<HashMap<String, LocalId>>,
    /// Enclosing loops, innermost last. A `comptime` expression or block
    /// starts with none, labels included (ADR 0153).
    loops: Vec<EnclosingLoop>,
}

/// A loop around the expression being lowered.
#[derive(Clone)]
struct EnclosingLoop {
    id: ExprId,
    /// Says whether its `break` carries a value.
    kind: LoopKind,
    /// Its label (ADR 0153): the name without the `'`, the span with it.
    label: Option<ast::Label>,
}

/// The kind of an enclosing loop: only a `loop` has a value to `break` with
/// (ADR 0152).
#[derive(Clone, Copy, PartialEq, Eq)]
enum LoopKind {
    Loop,
    While,
    For,
}

/// Name resolution: paths (ADR 0049) and visibility (ADR 0050).
#[cfg(test)]
mod tests {
    use super::*;
    use crate::span::SourceMap;
    use crate::syntax::{lexer, parser};

    /// The codes `program` reports when lowered with `core` as its `core`.
    fn lower_codes(program: &str, core: &str) -> Vec<&'static str> {
        lowered(program, core).iter().map(|d| d.code).collect()
    }

    /// What `program` reports when lowered with `core` as its `core`.
    fn lowered(program: &str, core: &str) -> Vec<Diagnostic> {
        let mut sources = SourceMap::default();
        let mut diags = Diagnostics::default();
        let mut parse = |name: &str, text: &str, diags: &mut Diagnostics| {
            let file = sources.add(name, text);
            let tokens = lexer::lex(file, text, diags);
            (file, parser::parse(text, &tokens, diags))
        };
        let (_, program) = parse("main.ers", program, &mut diags);
        let (core_file, core) = parse("rt/core.ers", core, &mut diags);
        let files = sources
            .files()
            .map(|file| FileDef::new(&file.name, &file.text))
            .collect();
        lower(&program, &core, files, core_file.index(), &mut diags);
        diags.into_vec()
    }

    /// Inside `core`, at its root and in its modules, `crate` is `core`'s
    /// root, not the program's (ADR 0049, 0052): the program has no `LIMIT`.
    #[test]
    fn crate_in_core_is_core() {
        let core = "
            pub struct PanicInfo { pub line: u32 }
            pub enum PanicReason: u8 { DivisionByZero = 0 }
            pub fn Option(comptime T: type) -> type { enum: u8 { None = 0, Some(T) = 1 } }
            pub fn Result(comptime T: type, comptime E: type) -> type {
                enum: u8 { Ok(T) = 0, Err(E) = 1 }
            }
            const LIMIT: u32 = 3;
            pub fn limit() -> u32 { crate::LIMIT }
            mod inner {
                fn limit() -> u32 { crate::LIMIT }
            }
            mod arch {
                pub enum Vector: u32 { Tick = 1 }
                fn _start() -> ! { loop {} }
                fn __critical_enter() -> u32 { 0 }
                fn __critical_exit(was: u32) {}
            }
        ";
        let program = "
            entry fn main() -> ! { loop {} }
            panic fn on_panic() -> ! { loop {} }
        ";
        assert_eq!(lower_codes(program, core), Vec::<&str>::new());
        // The same paths in the program are reported.
        let program = "
            entry fn main() -> ! { loop {} }
            panic fn on_panic() -> ! { loop {} }
            fn limit() -> u32 { crate::LIMIT }
        ";
        assert_eq!(lower_codes(program, core), ["resolve::unknown-name"]);
    }

    /// A path through a constant whose type has an array length the lexer
    /// rejected has no help of ADR 0137, which says the type is computed: the
    /// length is lowered as a known one, and the lexer reported it alone.
    #[test]
    fn a_rejected_array_length_is_not_a_computed_type() {
        let core = "
            pub struct PanicInfo { pub line: u32 }
            pub enum PanicReason: u8 { DivisionByZero = 0 }
            pub fn Option(comptime T: type) -> type { enum: u8 { None = 0, Some(T) = 1 } }
            pub fn Result(comptime T: type, comptime E: type) -> type {
                enum: u8 { Ok(T) = 0, Err(E) = 1 }
            }
            mod arch {
                pub enum Vector: u32 { Tick = 1 }
                fn _start() -> ! { loop {} }
                fn __critical_enter() -> u32 { 0 }
                fn __critical_exit(was: u32) {}
            }
        ";
        let program = "
            entry fn main() -> ! { loop {} }
            panic fn on_panic() -> ! { loop {} }
            const Rejected: [u8; 99999999999999999999] = [0; 4];
            fn f() { let a: Rejected::Element() = 0; }
        ";
        let diags = lowered(program, core);
        let codes: Vec<_> = diags.iter().map(|d| d.code).collect();
        assert_eq!(codes, ["lexer::int-too-large", "resolve::not-an-enum"]);
        assert!(
            !diags[1]
                .help
                .as_deref()
                .unwrap_or_default()
                .contains("ADR 0137")
        );
        // A length that is not a literal is computed, and has the help.
        let program = program.replace("99999999999999999999", "Len");
        let program = program.replace("const Rejected", "const Len: usize = 4; const Rejected");
        let diags = lowered(&program, core);
        assert!(
            diags
                .iter()
                .any(|d| d.help.as_deref().is_some_and(|h| h.contains("ADR 0137")))
        );
    }

    /// `core` declares `Option` and `Result` (ADR 0139), and no other name of
    /// a built-in type: a `core` that gave one is `resolve::duplicate-type`
    /// as a program that did.
    #[test]
    fn core_declares_no_built_in_type_but_option_and_result() {
        let core = "
            pub struct PanicInfo { pub line: u32 }
            pub enum PanicReason: u8 { DivisionByZero = 0 }
            pub fn Option(comptime T: type) -> type { enum: u8 { None = 0, Some(T) = 1 } }
            pub fn Result(comptime T: type, comptime E: type) -> type {
                enum: u8 { Ok(T) = 0, Err(E) = 1 }
            }
            mod arch {
                pub enum Vector: u32 { Tick = 1 }
                fn _start() -> ! { loop {} }
                fn __critical_enter() -> u32 { 0 }
                fn __critical_exit(was: u32) {}
            }
        ";
        let program = "
            entry fn main() -> ! { loop {} }
            panic fn on_panic() -> ! { loop {} }
        ";
        assert_eq!(lower_codes(program, core), Vec::<&str>::new());
        let core = core.to_owned() + "pub struct u8 { pub a: u32 }";
        assert_eq!(lower_codes(program, &core), ["resolve::duplicate-type"]);
    }
}
