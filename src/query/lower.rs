//! The lowering to MIR: the constant data, the MIR types, the statics and
//! byte strings, what a check's `core::PanicInfo` holds, and the body of
//! each instance.

use crate::analysis;
use crate::eval::ConstValue;
use crate::hir::{self, EnumId, ExprId, FnId, PeripheralId, PeripheralTypeId, StaticId, StructId};
use crate::layout::{self, Composite};
use crate::mir::{
    self, ConstData, DataId, EnumRef, Field, PanicCause, PanicInfoAt, PanicSite, PeripheralRef,
    PeripheralTypeRef, Ptr, StaticRef, StructRef,
};
use crate::span::Span;
use crate::target;
use crate::ty;
use std::rc::Rc;
use std::sync::OnceLock;

use super::needs::Need;
use super::{DataSource, EnumMaker, InstanceId, Item, PanicFields, Queries, State};

impl Queries<'_> {
    /// Whether the panic function takes a parameter, through which the
    /// compiler's checks pass a `&core::PanicInfo` (ADR 0053); one of
    /// another type was reported.
    pub fn takes_panic_info(&self) -> bool {
        self.hir.fn_(self.hir.panic).param_count == 1
    }

    /// Read-only data for a value computed at compile time, stored once
    /// per source.
    pub fn const_data(&mut self, source: DataSource, value: &ConstValue, align: u64) -> DataId {
        if let Some(&id) = self.data_ids.get(&source) {
            return id;
        }
        let id = DataId(self.data.len() as u32);
        self.data.push(ConstData {
            bytes: value.bytes.clone(),
            align,
            relocations: value.relocations.clone(),
        });
        self.data_ids.insert(source, id);
        id
    }

    pub fn data(&self, id: DataId) -> &ConstData {
        &self.data[id.0 as usize]
    }

    /// The MIR type of a struct, with its layout. Its fields are set after
    /// it exists, since they may point back to it.
    pub fn mir_struct(&mut self, id: StructId) -> StructRef {
        self.needs.need(Need::MirStruct(id));
        if let Some(s) = self.mir_structs[id.0 as usize] {
            return s;
        }
        self.computing(Need::MirStruct(id), |q| q.build_mir_struct(id))
    }

    /// `mir_struct` of a struct whose MIR type does not exist yet.
    fn build_mir_struct(&mut self, id: StructId) -> StructRef {
        let def = self.struct_def(id);
        let layout = self
            .struct_layout(id)
            .expect("MIR is only built for well-typed programs");
        // The kind is what type checking reads (`ty::is_copy`, ADR 0098), and
        // whether the struct is `#[linear]` (ADR 0103).
        let copy = self.copy_of(Composite::Struct(id));
        let s = StructRef::new(
            def.name.clone(),
            layout.layout,
            def.packed,
            copy,
            def.linear.is_some(),
        );
        self.mir_structs[id.0 as usize] = Some(s);
        let fields = def
            .fields
            .iter()
            .zip(&layout.offsets)
            .map(|(field, &offset)| Field {
                name: field.name.clone(),
                ty: self.mir_ty(field.ty),
                offset,
            })
            .collect();
        s.def().set_fields(fields);
        s
    }

    /// The MIR type of an enum with payloads, with its layout (ADR 0039).
    /// The payload values of its variants are set after it exists, since
    /// they may point back to it. The type never waits for the values of its
    /// variants (ADR 0038): it stores those known when it is made, and
    /// `discriminant` stores the others when it computes them (ADR 0104).
    pub fn mir_enum(&mut self, id: EnumId) -> EnumRef {
        self.needs.need(Need::MirEnum(id));
        if let Some(e) = self.mir_enums[id.0 as usize] {
            return e;
        }
        self.computing(Need::MirEnum(id), |q| q.build_mir_enum(id))
    }

    /// `mir_enum` of an enum whose MIR type does not exist yet.
    fn build_mir_enum(&mut self, id: EnumId) -> EnumRef {
        let def = self.enum_def(id);
        let layout = self
            .enum_layout(id)
            .expect("MIR is only built for well-typed programs");
        // `Option(T)` and `Result(T, E)` are copy when their arguments are,
        // which `ty::is_copy` reads from their payload types (ADR 0098).
        let copy = ty::is_copy(self, hir::Ty::Enum(def.ty));
        let e = EnumRef::new(
            mir::EnumId(id.0),
            def.name.clone(),
            def.ty.int,
            layout.layout,
            copy,
        );
        self.mir_enums[id.0 as usize] = Some(e);
        let variants = def
            .variants
            .iter()
            .zip(&layout.offsets)
            .map(|(variant, offsets)| mir::Variant {
                name: variant.name.clone(),
                value: OnceLock::new(),
                payload: variant
                    .payload
                    .iter()
                    .zip(offsets)
                    .enumerate()
                    .map(|(index, (value, &offset))| Field {
                        name: index.to_string(),
                        ty: self.mir_ty(value.ty),
                        offset,
                    })
                    .collect(),
            })
            .collect();
        e.def().set_variants(variants);
        // The values the type does not wait for (ADR 0038, 0104): those known
        // now. The others are stored when `discriminant` computes them.
        for index in 0..def.variants.len() as u32 {
            if let Some(value) = self.known_discriminant(id, index) {
                e.def().set_value(index, value);
            }
        }
        e
    }

    /// The MIR type of a peripheral type (ADR 0058), with its registers'
    /// types. Its layout is set once it is computed, which may be after the
    /// type exists, and is never asked for here: the type may be made for a
    /// struct's field or a static's type while its layout is not computed,
    /// or is being computed, and asking would start that computation, or
    /// report a cycle, from wherever the type is first needed. Only a
    /// register's offset needs the layout, and a body reaching a register
    /// has an expression of the peripheral type, whose layout
    /// `needs_missing_layout` computes before the body is built. `into_mir`
    /// asks for every layout, so that code generation and dumps find them
    /// all.
    pub fn mir_peripheral_type(&mut self, id: PeripheralTypeId) -> PeripheralTypeRef {
        self.needs.need(Need::MirPeripheralType(id));
        if let Some(p) = self.mir_peripheral_types[id.0 as usize] {
            return p;
        }
        self.computing(Need::MirPeripheralType(id), |q| {
            q.build_mir_peripheral_type(id)
        })
    }

    /// `mir_peripheral_type` of a type whose MIR type does not exist yet.
    fn build_mir_peripheral_type(&mut self, id: PeripheralTypeId) -> PeripheralTypeRef {
        let hir = self.hir;
        let def = hir.peripheral_type(id);
        // A register type is written as `u8`, `u16` or `u32`, or as a
        // bit-field struct or an enum without payloads on one of them, which
        // MIR sees as that integer (ADR 0060). Any other was reported, and
        // leaves the layout failed; no body that is kept reaches it, so it
        // stands as `()`, without being computed. An entry that is an array
        // has the type of its element, and its length and step are in the
        // layout; a cluster's is its peripheral type (ADR 0064), except in a
        // cycle of clusters, which was reported and has no layout, where it
        // stands as `()` so that making the type ends.
        let cycle = self.in_cluster_cycle(id);
        let registers = (def.entries.iter())
            .map(|register| {
                let elem = match register.ty {
                    hir::Ty::Array(elem, _) => *elem,
                    ty => ty,
                };
                let elem = self.normalize(elem);
                mir::Register {
                    name: register.name.clone(),
                    ty: match elem {
                        hir::Ty::Int(int)
                        | hir::Ty::BitStruct(hir::BitStructTy { int, .. })
                        | hir::Ty::Enum(hir::EnumTy { int, .. })
                            if !register.is_cluster() && layout::register_width(elem).is_some() =>
                        {
                            mir::Ty::Int(int)
                        }
                        hir::Ty::Peripheral(p) if register.is_cluster() && !cycle => {
                            mir::Ty::Peripheral(self.mir_peripheral_type(p.id))
                        }
                        _ => mir::Ty::Unit,
                    },
                    group: (register.group.as_ref()).map(|(group, _)| group.clone()),
                }
            })
            .collect();
        let p = PeripheralTypeRef::new(def.path.clone(), registers);
        self.mir_peripheral_types[id.0 as usize] = Some(p);
        // Otherwise `peripheral_layout` sets it when it is computed.
        if let State::Done(Some(layout)) = &self.peripheral_layouts[id.0 as usize] {
            p.def().set_layout(layout.clone());
        }
        p
    }

    /// The MIR view of a peripheral (ADR 0058): its address, computed at
    /// compile time, and its type. MIR is built only for bodies that name
    /// no erroneous peripheral, so both exist.
    pub fn mir_peripheral(&mut self, id: PeripheralId) -> PeripheralRef {
        self.needs.need(Need::MirPeripheral(id));
        if let Some(p) = self.mir_peripherals[id.0 as usize] {
            return p;
        }
        self.computing(Need::MirPeripheral(id), |q| q.build_mir_peripheral(id))
    }

    /// `mir_peripheral` of a peripheral whose MIR view does not exist yet.
    fn build_mir_peripheral(&mut self, id: PeripheralId) -> PeripheralRef {
        let hir = self.hir;
        let def = hir.peripheral(id);
        let hir::Ty::Peripheral(ty) = def.ty else {
            unreachable!("MIR is only built for bodies naming no erroneous peripheral")
        };
        let address = self
            .array_len(def.address.0)
            .expect("MIR is only built for bodies naming no erroneous peripheral");
        let ty = self.mir_peripheral_type(ty.id);
        let p = PeripheralRef::new(def.path.clone(), address, ty);
        self.mir_peripherals[id.0 as usize] = Some(p);
        p
    }

    /// The MIR view of a static.
    pub fn mir_static(&mut self, id: StaticId) -> StaticRef {
        self.needs.need(Need::MirStatic(id));
        if let Some(s) = self.mir_statics[id.0 as usize] {
            return s;
        }
        self.computing(Need::MirStatic(id), |q| q.build_mir_static(id))
    }

    /// `mir_static` of a static whose MIR view does not exist yet. It asks for
    /// the MIR type of the static's type and for no value (ADR 0030, 0141).
    fn build_mir_static(&mut self, id: StaticId) -> StaticRef {
        let hir = self.hir;
        let def = hir.static_(id);
        let ty = self.mir_ty(def.ty);
        let s = StaticRef::new(
            mir::StaticId(id.0),
            def.symbol.clone(),
            ty,
            def.mutable,
            def.init.is_none(),
        );
        self.mir_statics[id.0 as usize] = Some(s);
        s
    }

    /// The byte string at `expr`, holding `bytes`: one object per
    /// occurrence (ADR 0031).
    pub fn mir_byte_string(&mut self, expr: ExprId, bytes: &[u8]) -> StaticRef {
        if let Some(&index) = self.byte_string_ids.get(&expr) {
            return self.byte_strings[index];
        }
        let index = self.byte_strings.len();
        let s = self.new_byte_string(bytes, expr.0 >= self.hir.core.expr);
        self.byte_string_ids.insert(expr, index);
        s
    }

    /// A new byte string holding `bytes`, of `core` or not (ADR 0052).
    pub(super) fn new_byte_string(&mut self, bytes: &[u8], in_core: bool) -> StaticRef {
        let index = self.byte_strings.len();
        let id = mir::StaticId((self.hir.statics.len() + index) as u32);
        let s = StaticRef::byte_string(id, bytes.to_vec());
        self.byte_strings.push(s);
        self.byte_strings_in_core.push(in_core);
        s
    }

    /// The fields of the `core::PanicInfo` of the check that `cause` names,
    /// located at the first byte of `at`, but its message (ADR 0053).
    pub fn panic_fields(&mut self, cause: PanicCause, at: Span) -> PanicFields {
        let hir = self.hir;
        let (_, line, column) = hir.location(at);
        let (reason, reason_ty) = self.panic_reason(cause.reason());
        PanicFields {
            file: self.file_names[at.file.index()],
            line,
            column,
            reason,
            reason_ty,
        }
    }

    /// The bits of the variant `name` of `core::PanicReason`, and the
    /// integer type they have.
    fn panic_reason(&mut self, name: &str) -> (u64, hir::IntTy) {
        let hir = self.hir;
        let reason = self.enum_def(hir.panic_reason);
        let index = reason.variants.iter().position(|v| v.name == name);
        let index = index.expect("a variant of `core::PanicReason`") as u32;
        let tag = self
            .discriminant(hir.panic_reason, index)
            .expect("the variants of `core::PanicReason` have values");
        (tag, reason.ty.int)
    }

    /// Where the check that `cause` names is, located at the first byte of
    /// `at`, as the panic function learns it (ADR 0053): a `PanicInfo` in
    /// read-only data of its own, its `file` pointing to the byte string
    /// naming the file, its `message` empty, address 0 and length 0.
    pub fn panic_site(&mut self, cause: PanicCause, at: Span) -> PanicSite {
        let fields = self.panic_fields(cause, at);
        let info = self.panic_info_data(
            Some(fields.file),
            fields.line,
            fields.column,
            (fields.reason, fields.reason_ty),
            None,
        );
        PanicSite {
            info: PanicInfoAt::Data(info),
            file: fields.file,
            line: fields.line,
            column: fields.column,
        }
    }

    /// A `core::PanicInfo` in read-only data: `file` and `message` point to
    /// the byte strings given, or are empty (address 0, length 0) without
    /// one.
    fn panic_info_data(
        &mut self,
        file: Option<StaticRef>,
        line: u32,
        column: u32,
        (reason, reason_ty): (u64, hir::IntTy),
        message: Option<StaticRef>,
    ) -> DataId {
        let hir = self.hir;
        let def = self.struct_def(hir.panic_info);
        let layout = self
            .struct_layout(hir.panic_info)
            .expect("`core::PanicInfo` has a layout");
        let offset = |name: &str| {
            let index = def.fields.iter().position(|field| field.name == name);
            layout.offsets[index.expect("a field of `core::PanicInfo`")] as usize
        };
        let tag_bytes = reason_ty.bytes() as usize;

        let mut bytes = vec![0; layout.layout.size as usize];
        let mut put = |at: usize, value: &[u8]| bytes[at..at + value.len()].copy_from_slice(value);
        // A slice is its address, then its length (ADR 0031); the address
        // of a byte string is the linker's to fill in (ADR 0030).
        let mut relocations = Vec::new();
        for (name, string) in [("file", file), ("message", message)] {
            let Some(string) = string else { continue };
            let len = string.def().byte_string.as_ref().map_or(0, Vec::len);
            let len = u32::try_from(len).expect("file and vector names are short");
            put(
                offset(name) + target::POINTER_BYTES as usize,
                &len.to_le_bytes(),
            );
            relocations.push(mir::Relocation {
                offset: offset(name) as u32,
                target: string.def().id,
                addend: 0,
            });
        }
        put(offset("line"), &line.to_le_bytes());
        put(offset("column"), &column.to_le_bytes());
        put(offset("reason"), &reason.to_le_bytes()[..tag_bytes]);
        let info = DataId(self.data.len() as u32);
        self.data.push(ConstData {
            bytes,
            align: layout.layout.align,
            relocations,
        });
        info
    }

    /// The information a default handler passes for the vector `vector`
    /// (ADR 0085): the reason `UnhandledVector`, the vector's name as the
    /// message, no file and no position.
    pub(super) fn unhandled_info(&mut self, vector: &str) -> DataId {
        let reason = self.panic_reason("UnhandledVector");
        // In `core`'s part of the numbering, like the file names of `core`: a
        // dump leaves it out with the table that uses it.
        let name = self.new_byte_string(vector.as_bytes(), true);
        self.panic_info_data(None, 0, 0, reason, Some(name))
    }

    /// The static numbered `id` in MIR: a static, or a byte string.
    pub fn mir_static_by_id(&mut self, id: mir::StaticId) -> StaticRef {
        let statics = self.hir.statics.len();
        match (id.0 as usize).checked_sub(statics) {
            Some(index) => self.byte_strings[index],
            None => self.mir_static(StaticId(id.0)),
        }
    }

    pub fn mir_ty(&mut self, ty: hir::Ty) -> mir::Ty {
        match ty {
            hir::Ty::Unit => mir::Ty::Unit,
            hir::Ty::Never => mir::Ty::Never,
            hir::Ty::Bool => mir::Ty::Bool,
            hir::Ty::Int(int) => mir::Ty::Int(int),
            hir::Ty::Ptr(ptr) => mir::Ty::Ptr(Ptr {
                mutable: ptr.mutable,
                volatile: ptr.volatile,
                // Leaked like HIR pointee types; see `hir::Ty::ptr`.
                pointee: Box::leak(Box::new(self.mir_ty(*ptr.pointee))),
            }),
            hir::Ty::Ref(r) => mir::Ty::Ref(mir::Ref {
                mutable: r.mutable,
                volatile: r.volatile,
                referent: Box::leak(Box::new(self.mir_ty(*r.referent))),
            }),
            hir::Ty::Array(elem, len) => {
                let len = self
                    .array_len(len)
                    .expect("MIR is only built for well-typed programs");
                mir::Ty::Array(Box::leak(Box::new(self.mir_ty(*elem))), len)
            }
            hir::Ty::Slice(elem) => mir::Ty::Slice(Box::leak(Box::new(self.mir_ty(*elem)))),
            hir::Ty::Struct(s) => mir::Ty::Struct(self.mir_struct(s.id)),
            hir::Ty::Enum(e) if e.payloads => mir::Ty::Enum(self.mir_enum(e.id)),
            // Stored as its integer type, which is all MIR sees (ADR 0035).
            hir::Ty::Enum(e) => mir::Ty::Int(e.int),
            // Stored as its integer type, which is all MIR sees: its fields
            // are shifts and masks of it (ADR 0059).
            hir::Ty::BitStruct(s) => mir::Ty::Int(s.int),
            hir::Ty::Applied(_) | hir::Ty::Computed(_) => {
                let ty = self.normalize(ty);
                self.mir_ty(ty)
            }
            hir::Ty::Type => mir::Ty::Type,
            hir::Ty::Peripheral(p) => mir::Ty::Peripheral(self.mir_peripheral_type(p.id)),
            hir::Ty::Error => unreachable!("MIR is only built for well-typed programs"),
        }
    }

    /// The MIR of a function, built from its checked HIR; `None` if it
    /// had errors, a check of ADR 0032 failed, or it needs a value that
    /// failed (all reported).
    pub fn mir_body(&mut self, id: FnId) -> Option<Rc<mir::Body>> {
        self.mir_instance(self.own_instance(id))
    }

    /// `mir_body` for an instance.
    pub fn mir_instance(&mut self, id: InstanceId) -> Option<Rc<mir::Body>> {
        // The body of a function is a result of its own, which needs what
        // checking it and building it do; that of a constant, a length or the
        // like is built for whatever evaluates it, which needs it (ADR 0141).
        if self.hir.fn_(self.instance_fn(id)).comptime.is_some() {
            return self.mir_instance_of(id);
        }
        self.needs.need(Need::Item(Item::Body(id)));
        if let State::Done(body) = &self.bodies[id] {
            return body.clone();
        }
        self.computing(Need::Item(Item::Body(id)), |q| q.mir_instance_of(id))
    }

    /// `mir_instance`, as part of what asks for it.
    fn mir_instance_of(&mut self, id: InstanceId) -> Option<Rc<mir::Body>> {
        match &self.bodies[id] {
            State::Done(body) => return body.clone(),
            State::InProgress | State::NotStarted => {}
        }
        if !self.typeck_instance(id) {
            // Asked for while its own type checking is in progress, which
            // needed a constant that calls it: a cycle, reported. Once
            // checked, it is built like any other (ADR 0032).
            if let State::InProgress = self.checked[id] {
                return None;
            }
            self.bodies[id] = State::Done(None);
            return None;
        }
        self.in_instance(id, |q| q.build_instance(id))
    }

    /// `mir_instance` of an instance that type checked, in the context of its
    /// arguments.
    fn build_instance(&mut self, id: InstanceId) -> Option<Rc<mir::Body>> {
        if self.needs_missing_layout(id) {
            self.bodies[id] = State::Done(None);
            return None;
        }
        // A function's body may need a `comptime` value that needs the
        // function itself. A constant's body is only built for the constant,
        // which catches its own cycles.
        let f = self.hir.fn_(self.instance_fn(id));
        let tracked = f.comptime.is_none();
        if tracked {
            let what = self.describe_instance(id);
            if !self.start(Item::Body(id), f.name_span, what) {
                return None;
            }
        }
        self.bodies[id] = State::InProgress;
        let before = self.diags.len();
        // A body the analyses reject is stored as one that failed to build
        // (ADR 0099).
        let body = mir::build_body(self, id)
            .filter(|body| analysis::check_body(body, &mut self.diags))
            .map(Rc::new);
        self.annotate(before, id);
        if tracked {
            self.finish(Item::Body(id));
        }
        self.bodies[id] = State::Done(body.clone());
        body
    }

    /// How many instances are of functions or bodies that are not `core`'s.
    fn program_instances(&self) -> usize {
        (self.fn_instances.iter())
            .filter(|instance| !self.hir.in_core(self.hir.fn_(instance.fn_id).module))
            .count()
    }

    /// Lowers every instance that type checks to MIR, which checks the
    /// values known at compile time (ADR 0032), whatever errors other
    /// functions have.
    pub fn lower_all(&mut self) {
        let instances = self.program_instances();
        for id in self.canonical_order() {
            self.mir_instance(id);
        }
        // Instances are made by type checking alone, which has joined the
        // uses of the `unsafe` blocks of each generic function (ADR 0127).
        // Those of `core`'s are no part of it: the first question about the
        // copy of an `Option(T)` or a `Result(T, E)` may come with MIR
        // building, which makes the instance of the body of their condition
        // (ADR 0139), a body that holds no `unsafe` block.
        debug_assert_eq!(
            instances,
            self.program_instances(),
            "lowering made an instance after type checking joined the `unsafe` blocks"
        );
        // The MIR type of each `Option(T)` and `Result(T, E)` holds whether it
        // is copy, which `into_mir` asks of those that no body used: the
        // instances of their conditions (ADR 0139) must exist before
        // `core_parts` numbers the bodies it leaves out.
        // The length is read each time: the condition of one may make another
        // `Option` or `Result`, which is asked too.
        let mut index = 0;
        while index < self.made_enums.len() {
            if matches!(self.made_enums[index].maker, EnumMaker::Core(..)) {
                self.copy_value(Composite::Enum(self.made_enums[index].id));
            }
            index += 1;
        }
        // Values that only building MIR needed are in the records now
        // (ADR 0141).
        let too_deep = self.instances_too_deep();
        self.conclude_nesting(&too_deep);
        // The table's byte strings follow every other one, and must exist
        // before `core_parts`, whose mask covers the byte strings made so far.
        if !self.diags.has_errors() {
            self.vector_table = Some(self.make_vector_table());
        }
    }
}
