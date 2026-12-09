//! The structs and enums that functions make (ADR 0129, 0139): their
//! definitions, found with those of the declared ones, their members, and
//! the order their outputs show them in.

use std::collections::HashSet;

use crate::diag::Diagnostic;
use crate::hir::{
    self, ArrayLen, BuiltinEnum, EnumDef, EnumId, FnId, PatternKind, StructDef, StructId,
};
use crate::layout::{Composite, MAX_SIZE};
use crate::mir;
use crate::ty;

use super::needs::Need;
use super::{
    EnumInstance, EnumMaker, Instance, InstanceArg, InstanceId, Item, MAX_NESTING, Made, MadeEnum,
    MadeStruct, Queries, ReportScope, State,
};

impl<'h> Queries<'h> {
    /// Adds the enum `def`, the `made`th of the made enums, numbered after the
    /// others, with the room for its layout, its MIR type and the values of
    /// its `variants` variants.
    pub(super) fn push_enum(&mut self, made: usize, def: &'static EnumDef, variants: usize) {
        self.instances.push(EnumInstance { made, def });
        self.enum_layouts.push(State::NotStarted);
        self.mir_enums.push(None);
        self.discriminants.push(vec![State::NotStarted; variants]);
        self.enums_ok.push(None);
        self.enum_copies.push(State::NotStarted);
    }

    /// The definition of the enum `id`: a declared one, or one that a
    /// function made, `Option(T)` and `Result(T, E)` included (ADR 0129, 0139).
    pub fn enum_def(&self, id: EnumId) -> &'h EnumDef {
        let hir = self.hir;
        match (id.0 as usize).checked_sub(hir.enums.len()) {
            Some(index) => self.instances[index].def,
            None => &hir.enums[id.0 as usize],
        }
    }

    /// The definition of the struct `id`. Every read of a struct's
    /// definition that can meet a type goes through here, as for enums, so
    /// that a struct made by a function (ADR 0129) is found as a declared
    /// one is. A made struct's fields are there once its members are computed
    /// (`struct_members`).
    pub fn struct_def(&self, id: StructId) -> &'h StructDef {
        match (id.0 as usize).checked_sub(self.hir.structs.len()) {
            Some(index) => self.made_structs[index].def,
            None => self.hir.struct_(id),
        }
    }

    /// How many structs exist: ids `0..struct_count()` are valid. The
    /// declared ones come first, then those that functions made.
    pub fn struct_count(&self) -> usize {
        self.hir.structs.len() + self.made_structs.len()
    }

    /// The index of `id` among the made structs, if a function made it.
    pub(super) fn made_index(&self, id: StructId) -> Option<usize> {
        (id.0 as usize).checked_sub(self.hir.structs.len())
    }

    /// The structs that the function `maker` made, by how they are shown
    /// (ADR 0129): no output lists them in the order they were made.
    pub fn made_structs_of(&self, maker: FnId) -> Vec<StructId> {
        let mut found: Vec<StructId> = (self.made_structs.iter().enumerate())
            .filter(|(_, made)| self.hir.made_types[made.made.0 as usize].maker == maker)
            .map(|(index, _)| StructId((self.hir.structs.len() + index) as u32))
            .collect();
        found.sort_by(|&a, &b| self.struct_def(a).name.cmp(&self.struct_def(b).name));
        found
    }

    /// The structs the MIR lists: the declared ones, then those made that
    /// have a layout, by how they are shown (ADR 0129). A made struct that no
    /// type checked or no code used has none, and is no part of the program.
    pub(super) fn mir_struct_order(&self) -> Vec<StructId> {
        let declared = self.hir.structs.len();
        let mut made: Vec<StructId> = (self.made_structs.iter().enumerate())
            .filter(|(index, _)| matches!(self.layouts[declared + index], State::Done(Some(_))))
            .map(|(index, _)| StructId((declared + index) as u32))
            .collect();
        made.sort_by(|&a, &b| self.struct_def(a).name.cmp(&self.struct_def(b).name));
        (0..declared)
            .map(|id| StructId(id as u32))
            .chain(made)
            .collect()
    }

    /// The instance of the function that makes the type of `made`, with the
    /// arguments of the context if the function is generic: the one whose
    /// evaluation makes the type, and that the type is keyed by (ADR 0129).
    /// A function without `comptime` parameters has the one instance it has.
    pub fn made_type_instance(&mut self, made: hir::MadeTypeId) -> InstanceId {
        let maker = self.hir.made_types[made.0 as usize].maker;
        let args = self.maker_args(maker);
        self.intern_instance(Instance {
            fn_id: maker,
            args,
            queried: false,
        })
    }

    /// The bodies computed at compile time that are written in the members of
    /// a type that no instance of its function made: the value of a variant,
    /// the argument of `#[align(N)]`, the condition of `#[copy(e)]`, the
    /// length of an array in a field. A function that makes a type but that
    /// nothing evaluates makes no type, so it reports nothing of its members
    /// (ADR 0129): these bodies are not built either, since one that fails
    /// would fail with no report. A generic function has no body of its own
    /// for them, so it is silent already.
    pub(super) fn members_of_unmade_types(&self) -> HashSet<FnId> {
        if self.hir.made_types.is_empty() {
            return HashSet::new();
        }
        let made: HashSet<FnId> = (self.made_by_instance.keys())
            .map(|&instance| self.instance_def(instance).fn_id)
            .collect();
        let mut bodies = HashSet::new();
        for (id, f) in self.hir.fns() {
            if f.comptime.is_none() {
                continue;
            }
            let unmade = self
                .made_members_at(f.span)
                .is_some_and(|found| !made.contains(&self.hir.made_types[found.0 as usize].maker));
            if unmade {
                bodies.insert(id);
            }
        }
        bodies
    }

    /// The arguments of the instance of `maker`, the function that makes a
    /// type, in the context: the context's first ones, as many as `maker` has
    /// `comptime` parameters. The context is longer than that in a function
    /// written in the type, whose instance holds the type's arguments and then
    /// its own (ADR 0130). Fewer than that, in a context of the first arguments
    /// only, are all there are.
    fn maker_args(&self, maker: FnId) -> Vec<InstanceArg> {
        let function = self.hir.fn_(maker);
        if !function.has_instances() {
            return Vec::new();
        }
        let count = function.comptime_params.len().min(self.context.len());
        self.context[..count].to_vec()
    }

    /// The first `count` arguments of the context: the arguments of the type
    /// of a function written in a made type, which `Self::f(..)` repeats for
    /// the function it calls (ADR 0130). `None` if there are fewer.
    pub fn type_args_in_context(&self, count: usize) -> Option<Vec<InstanceArg>> {
        self.context.get(..count).map(<[InstanceArg]>::to_vec)
    }

    /// The made type and the arguments of the instance that made it, if a
    /// function made the struct or enum `ty` (ADR 0129): what a function of
    /// that type takes first in its instance (ADR 0130).
    pub fn made_type_args(&self, ty: hir::Ty) -> Option<Vec<InstanceArg>> {
        let made = match ty {
            hir::Ty::Struct(s) => Made::Struct(self.made_index(s.id)?),
            hir::Ty::Enum(e) => Made::Enum(self.made_enum_index(e.id)?),
            _ => return None,
        };
        Some(self.instance_def(self.made_instance(made)?).args.clone())
    }

    /// What the expression of the type `made` evaluates to, in the context.
    pub fn made_type_form(&mut self, made: hir::MadeTypeId) -> mir::TypeForm {
        let instance = self.made_type_instance(made);
        let name: &'static str = self.made_type_name(instance).leak();
        mir::TypeForm::Made {
            made: made.0,
            instance: instance.0,
            name,
        }
    }

    /// How diagnostics and dumps show the type that instance `id` makes: the
    /// function as it is shown, then its arguments in parentheses, empty
    /// ones too, so that `Point3()` reads as made (ADR 0129).
    fn made_type_name(&self, id: InstanceId) -> String {
        let instance = self.instance_def(id);
        self.type_name_of(instance.fn_id, &instance.args)
    }

    /// The type that the maker of `made` makes in the context, if its
    /// instance made it: what `Self` is in its members (ADR 0129). Evaluating
    /// the expression would make the type whether or not the function got as
    /// far as writing it, past an `assert` that failed.
    pub fn self_type(&self, made: hir::MadeTypeId) -> Option<hir::Ty> {
        let maker = self.hir.made_types[made.0 as usize].maker;
        let args = self.maker_args(maker);
        let maker = Instance {
            fn_id: maker,
            args,
            queried: false,
        };
        let instance = *self.fn_instance_ids.get(&maker)?;
        let found = *self.made_by_instance.get(&instance)?;
        Some(self.made_ty(found))
    }

    /// The type of a struct or enum that a function made.
    fn made_ty(&self, made: Made) -> hir::Ty {
        match made {
            Made::Struct(index) => {
                let def: &'static StructDef = self.made_structs[index].def;
                hir::Ty::Struct(hir::StructTy {
                    id: StructId((self.hir.structs.len() + index) as u32),
                    name: def.name.as_str(),
                })
            }
            Made::Enum(index) => hir::Ty::Enum(self.made_enums[index].def.ty),
        }
    }

    /// The progress of the members of a type that a function made.
    pub(super) fn made_members(&self, made: Made) -> State<()> {
        match made {
            Made::Struct(index) => self.made_structs[index].members,
            Made::Enum(index) => self.made_enums[index].members,
        }
    }

    fn set_made_members(&mut self, made: Made, state: State<()>) {
        match made {
            Made::Struct(index) => self.made_structs[index].members = state,
            Made::Enum(index) => self.made_enums[index].members = state,
        }
    }

    /// The instance of the function that made the type; none for an
    /// `Option(T)` or a `Result(T, E)`, which no instance made (ADR 0139).
    pub(super) fn made_instance(&self, made: Made) -> Option<InstanceId> {
        match made {
            Made::Struct(index) => Some(self.made_structs[index].instance),
            Made::Enum(index) => match self.made_enums[index].maker {
                EnumMaker::Instance(instance) => Some(instance),
                EnumMaker::Core(..) => None,
            },
        }
    }

    /// The type expression that made the type.
    fn made_expr(&self, made: Made) -> hir::MadeTypeId {
        match made {
            Made::Struct(index) => self.made_structs[index].made,
            Made::Enum(index) => self.made_enums[index].made,
        }
    }

    /// How the type is shown.
    fn made_name(&self, made: Made) -> &'static str {
        match made {
            Made::Struct(index) => self.made_structs[index].def.name.as_str(),
            Made::Enum(index) => self.made_enums[index].def.name.as_str(),
        }
    }

    /// The value of the argument `len` of the `#[align(N)]` of the struct `id`
    /// (`array_len`): computed in the instance that made the struct, if a
    /// function made it, since it may name the function's `comptime`
    /// parameters (ADR 0129).
    pub fn struct_align_arg(&mut self, id: StructId, len: ArrayLen) -> Option<u64> {
        match self.made_index(id) {
            Some(index) => {
                let instance = self.made_structs[index].instance;
                self.in_instance(instance, |q| q.array_len(len))
            }
            None => self.array_len(len),
        }
    }

    /// The members of the struct `id`, computed once if a function made it
    /// (ADR 0129; see `members_of`). A declared struct has its members.
    pub(super) fn struct_members(&mut self, id: StructId) -> bool {
        match self.made_index(id) {
            Some(index) => self.members_of(Made::Struct(index)),
            None => true,
        }
    }

    /// `struct_members`, for an enum.
    pub(super) fn enum_members(&mut self, id: EnumId) -> bool {
        match self.made_enum_index(id) {
            Some(index) => self.members_of(Made::Enum(index)),
            None => true,
        }
    }

    /// The members of a type that a function made, computed once (ADR 0129):
    /// its field types or its payload types normalized in the instance that
    /// made it, the `comptime` parameters bound to its arguments and `Self`
    /// the type. `false` if they are being computed already, a cycle reported
    /// by `start`: a reader that needs them cannot have them.
    fn members_of(&mut self, made: Made) -> bool {
        self.need_members(made);
        match self.made_members(made) {
            State::Done(()) => true,
            State::NotStarted => self.try_compute_members(made),
            State::InProgress => {
                let span = self.hir.made_types[self.made_expr(made).0 as usize].keyword;
                let what = format!("the type `{}`", self.made_name(made));
                self.start(Item::Members(made), span, what);
                false
            }
        }
    }

    /// `members_of`, for a type that is only being handed on: those being
    /// computed are left alone, as the type may be one of their own parts
    /// (`*const Self`). `false` if the members of a type are wanted and
    /// cannot be had (`try_compute_members`). Without `compute`, none is
    /// computed: they are only recorded as needed (`note_members_in`).
    fn force_made_members(&mut self, made: Made, compute: bool) -> bool {
        self.need_members(made);
        match self.made_members(made) {
            State::NotStarted if compute => self.try_compute_members(made),
            _ => true,
        }
    }

    /// Records that what is being computed needs the members of `made`, which
    /// are computed or not yet (ADR 0141). The members of an `Option(T)` or a
    /// `Result(T, E)` are no evaluation: they are there when the type is made.
    fn need_members(&mut self, made: Made) {
        if self.made_instance(made).is_some() {
            self.needs.need(Need::Item(Item::Members(made)));
        }
    }

    /// The members of the structs and enums that `ty` is made of, computed,
    /// for a type that comes out of a computation (`computed_type_raw`,
    /// `comptime_argument`): a made type is numbered when its function
    /// evaluates the expression, never with members, and what receives the
    /// type reads them. A struct or an enum is not looked into: its own parts
    /// were computed with it. `false` if some could not be computed: the type
    /// is then a failed value, and no reader gets a type without members.
    pub(super) fn force_members_in(&mut self, ty: hir::Ty) -> bool {
        self.members_in(ty, true)
    }

    /// `force_members_in` for a type whose members were forced when it was
    /// computed: they are only recorded as needed by whatever asks for the
    /// type now, and none is computed (ADR 0141).
    pub(super) fn note_members_in(&mut self, ty: hir::Ty) {
        self.members_in(ty, false);
    }

    /// The walk of `force_members_in`, which computes the members that are not
    /// there if `compute`; each one it meets is needed by what asks.
    fn members_in(&mut self, ty: hir::Ty, compute: bool) -> bool {
        if self.made_order.is_empty() {
            return true;
        }
        match ty {
            hir::Ty::Struct(s) => match self.made_index(s.id) {
                Some(index) => self.force_made_members(Made::Struct(index), compute),
                None => true,
            },
            hir::Ty::Ptr(ptr) => self.members_in(*ptr.pointee, compute),
            hir::Ty::Ref(r) => self.members_in(*r.referent, compute),
            hir::Ty::Array(elem, _) | hir::Ty::Slice(elem) => self.members_in(*elem, compute),
            hir::Ty::Enum(e) => {
                if let Some(index) = self.made_enum_index(e.id) {
                    return self.force_made_members(Made::Enum(index), compute);
                }
                // An `Option(T)` or `Result(T, E)` has its members, and holds
                // its arguments.
                if self.builtin_enum(e.id).is_none() {
                    return true;
                }
                let parts: Vec<hir::Ty> = (self.enum_def(e.id).variants.iter())
                    .flat_map(|variant| &variant.payload)
                    .map(|value| value.ty)
                    .collect();
                parts.into_iter().all(|part| self.members_in(part, compute))
            }
            _ => true,
        }
    }

    /// Computes the members of the made type `made`, which has not been, if
    /// it may be now (ADR 0129). Whether the instance that made the type is
    /// held is not asked: holding only delays (ADR 0142), and what stops an
    /// endless chain of types is the nesting of evaluations. Not when the
    /// evaluation of the members would be refused for it (ADR 0141): they stay
    /// not computed, and the one that asked has a failed value.
    pub(super) fn try_compute_members(&mut self, made: Made) -> bool {
        self.need_members(made);
        if self
            .needs
            .refuses(Need::Item(Item::Members(made)), MAX_NESTING)
        {
            return false;
        }
        self.compute_members(made);
        true
    }

    /// Computes the members of the made type `made`, which has not been.
    /// Evaluating a field or payload type may need other made types' members,
    /// which are computed inside this one, to the height that evaluations may
    /// have (`try_compute_members`, ADR 0141).
    pub(super) fn compute_members(&mut self, made: Made) {
        // The members of an `Option(T)` or a `Result(T, E)` are set when it is
        // made (`core_enum`), so this is never asked for one.
        let Some(instance) = self.made_instance(made) else {
            debug_assert!(false, "the members of `core`'s enums are there when made");
            return;
        };
        let hir = self.hir;
        let expr = &hir.made_types[self.made_expr(made).0 as usize];
        let what = format!("the type `{}`", self.made_name(made));
        let started = self.start(Item::Members(made), expr.keyword, what);
        debug_assert!(started, "members not started are not in progress");
        self.set_made_members(made, State::InProgress);
        let args = self.instance_def(instance).args.clone();
        let before = self.diags.len();
        match (made, &expr.kind) {
            (Made::Struct(index), hir::MadeTypeKind::Struct { fields, .. }) => {
                let normalized: Vec<hir::FieldDef> = self.with_args(args.clone(), |q| {
                    fields
                        .iter()
                        .map(|field| hir::FieldDef {
                            name: field.name.clone(),
                            span: field.span,
                            vis: field.vis,
                            ty: q.normalize(field.ty),
                        })
                        .collect()
                });
                self.made_structs[index].def.fields.set(normalized);
            }
            (Made::Enum(index), hir::MadeTypeKind::Enum { variants, .. }) => {
                let normalized: Vec<hir::VariantDef> = self.with_args(args.clone(), |q| {
                    variants
                        .iter()
                        .map(|variant| hir::VariantDef {
                            name: variant.name.clone(),
                            span: variant.span,
                            payload: (variant.payload.iter())
                                .map(|value| hir::PayloadDef {
                                    span: value.span,
                                    ty: q.normalize(value.ty),
                                })
                                .collect(),
                            value: variant.value,
                        })
                        .collect()
                });
                self.made_enums[index].def.variants.set(normalized);
            }
            // `new_made` makes a struct of a struct expression and an enum of an
            // enum expression.
            _ => debug_assert!(false, "a made type has the members of its kind"),
        }
        // The node of the members is the one asking until the end of this
        // function: the condition, the alignment and the values it computes
        // are needed by it (ADR 0141).
        self.leave_in_progress(Item::Members(made));
        self.set_made_members(made, State::Done(()));
        // What is written in the members is reported here, in the instance,
        // once the type has its members: not when the function is checked,
        // which would have to evaluate the type it makes (`*const Ring(T,
        // N)`).
        let made_expr = self.made_expr(made);
        self.with_args(args.clone(), |q| ty::report_member_types(q, made_expr));
        // The condition of `#[copy]` is computed with the members, in the
        // instance, so that a failure of the expression is told used or not
        // (ADR 0131).
        let composite = match made {
            Made::Struct(index) => {
                Composite::Struct(StructId((self.hir.structs.len() + index) as u32))
            }
            Made::Enum(index) => Composite::Enum(self.made_enums[index].id),
        };
        self.copy_value(composite);
        // A `#[copy]` whose fields are not all copy, in this instance (ADR
        // 0096, 0129): what the declared types' check does for each, run for
        // the instance now that it has its members, when its condition is true.
        match composite {
            Composite::Struct(id) => ty::report_struct_copy_fields(self, id),
            Composite::Enum(id) => ty::report_enum_copy_fields(self, id),
        }
        // The argument of `#[align(N)]` is computed with the members, in the
        // instance, so that a failure of the expression is told used or not;
        // whether the alignment is valid is told when the struct is laid out,
        // which needs its natural alignment (ADR 0022, 0048, 0129).
        if let Made::Struct(index) = made
            && let Some((len, _)) = self.made_structs[index].def.align
        {
            self.with_args(args.clone(), |q| q.array_len(len));
        }
        // The values of a made enum's variants are computed with it, each in
        // the instance, and the ones that repeat are told (ADR 0035, 0129).
        if let Made::Enum(index) = made {
            let id = self.made_enums[index].id;
            let def = self.made_enums[index].def;
            for variant in 0..def.variants.len() {
                self.discriminant(id, variant as u32);
            }
            self.enum_ok(id);
        }
        // What is written in the branches of the members' `if comptime`s that
        // are taken, now that every body that computes a part of them was
        // checked, and so says what it takes (ADR 0143).
        self.with_args(args, |q| ty::report_member_branches(q, made_expr));
        self.needs.leave(Need::Item(Item::Members(made)));
        self.annotate(before, instance);
    }

    /// Adds to `diag`, found in the struct or enum `composite`, the instance
    /// that made it, if a function made it: what the chain of the diagnostic
    /// is told by (ADR 0126, 0129).
    pub(super) fn in_made_instance(&self, diag: Diagnostic, composite: Composite) -> Diagnostic {
        let made = match composite {
            Composite::Struct(id) => self.made_index(id).map(Made::Struct),
            Composite::Enum(id) => self.made_enum_index(id).map(Made::Enum),
        };
        match made.and_then(|made| self.made_instance(made)) {
            Some(instance) => diag.in_instance(self.instance_symbol(instance)),
            None => diag,
        }
    }

    /// The type that the expression `made` makes in `instance`, or why it
    /// makes none: its depth and size are those of the instance's type
    /// arguments (ADR 0129, 0133), known now, before the members.
    pub(super) fn make_made(
        &mut self,
        made: hir::MadeTypeId,
        instance: InstanceId,
    ) -> Result<u64, ty::MadeTypeFailure> {
        let (mut depth, mut size) = (0, 1u32);
        for arg in &self.instance_def(instance).args {
            if let InstanceArg::Type(number) = arg {
                depth = depth.max(self.type_depths[*number as usize]);
                size = size.saturating_add(self.type_sizes[*number as usize]);
            }
        }
        // One more than the deepest argument that is a type, and one when it
        // has none (ADR 0129). A number's size may be past `MAX_TYPE_SIZE`,
        // as for `make_type`, so the sum saturates.
        let depth = 1 + depth;
        if depth > ty::MAX_TYPE_DEPTH {
            return Err(ty::MadeTypeFailure::TooDeep);
        }
        if size > ty::MAX_TYPE_SIZE {
            return Err(ty::MadeTypeFailure::TooLarge);
        }
        let found = match self.made_by_instance.get(&instance) {
            Some(&found) => found,
            None => self.new_made(made, instance),
        };
        Ok(self.type_value(self.made_ty(found), depth, size))
    }

    /// Makes the type of `made` in `instance`: its number, its definition
    /// without members, and the room for its layout and MIR type.
    fn new_made(&mut self, made: hir::MadeTypeId, instance: InstanceId) -> Made {
        let hir = self.hir;
        let definition = &hir.made_types[made.0 as usize];
        // Leaked, as the definitions of `Option(T)` and `Result(T, E)` are:
        // the name travels in every `hir::Ty` of the type.
        let name: &'static str = self.made_type_name(instance).leak();
        let vis = hir.fn_(definition.maker).vis;
        let found = match &definition.kind {
            hir::MadeTypeKind::Struct {
                packed,
                align,
                copy,
                linear,
                ..
            } => {
                let def: &'static StructDef = Box::leak(Box::new(StructDef {
                    name: name.to_owned(),
                    name_span: definition.keyword,
                    module: definition.module,
                    vis,
                    // Where its function is visible (ADR 0129).
                    reachable: definition.reachable.clone(),
                    fields: hir::FieldDefs::unset(),
                    // The attributes are those written, for every instance; an
                    // `#[align(N)]` is evaluated in the instance that made the
                    // type (`struct_align_arg`).
                    packed: *packed,
                    align: *align,
                    copy: *copy,
                    linear: *linear,
                    // Its functions are those written in the expression,
                    // whatever the instance (ADR 0130).
                    fns: definition.fns.clone(),
                }));
                let index = self.made_structs.len();
                self.made_structs.push(MadeStruct {
                    made,
                    instance,
                    def,
                    members: State::NotStarted,
                });
                self.layouts.push(State::NotStarted);
                self.struct_copies.push(State::NotStarted);
                self.mir_structs.push(None);
                Made::Struct(index)
            }
            hir::MadeTypeKind::Enum {
                int,
                variants,
                copy,
                ..
            } => {
                let id = EnumId((hir.enums.len() + self.instances.len()) as u32);
                let ty = hir::EnumTy {
                    id,
                    name,
                    int: *int,
                    payloads: variants.iter().any(|variant| !variant.payload.is_empty()),
                };
                let def: &'static EnumDef = Box::leak(Box::new(EnumDef {
                    name: name.to_owned(),
                    name_span: Some(definition.keyword),
                    module: definition.module,
                    vis,
                    reachable: definition.reachable.clone(),
                    made: true,
                    ty,
                    variants: hir::Variants::unset(),
                    copy: *copy,
                    fns: definition.fns.clone(),
                }));
                let index = self.made_enums.len();
                self.made_enums.push(MadeEnum {
                    made,
                    maker: EnumMaker::Instance(instance),
                    id,
                    def,
                    members: State::NotStarted,
                });
                self.push_enum(index, def, variants.len());
                Made::Enum(index)
            }
        };
        self.made_by_instance.insert(instance, found);
        self.made_order.push(found);
        found
    }

    /// Which of `Option` and `Result` the enum `id` is an instance of, if
    /// it is one (ADR 0045, 0139).
    pub fn builtin_enum(&self, id: EnumId) -> Option<BuiltinEnum> {
        let index = (id.0 as usize).checked_sub(self.hir.enums.len())?;
        match &self.made_enums[self.instances[index].made].maker {
            EnumMaker::Core(builtin, _) => Some(*builtin),
            EnumMaker::Instance(_) => None,
        }
    }

    /// The indices of the variant of the enum `id` whose payload `?` gives and
    /// of the one it returns, found by name in the definition of `core`'s
    /// function that made it (ADR 0046, 0139); `None` if `id` is not an
    /// `Option(T)` or a `Result(T, E)`.
    pub fn try_variants(&self, id: EnumId) -> Option<(BuiltinEnum, u32, u32)> {
        let builtin = self.builtin_enum(id)?;
        let (success, failure) = builtin.try_variants(&self.enum_def(id).variants)?;
        Some((builtin, success, failure))
    }

    /// The index among the made enums of the enum `id`, if an instance of a
    /// function of the program made it (ADR 0129): not an `Option(T)` or a
    /// `Result(T, E)`, which no instance made (ADR 0139).
    pub(super) fn made_enum_index(&self, id: EnumId) -> Option<usize> {
        let index = (id.0 as usize).checked_sub(self.hir.enums.len())?;
        let made = self.instances[index].made;
        match self.made_enums[made].maker {
            EnumMaker::Instance(_) => Some(made),
            EnumMaker::Core(..) => None,
        }
    }

    /// The enums whose values a `match` on a value of type `scrutinee`
    /// with these arms needs, each once, in the order first needed
    /// (ADR 0038, 0040): the type of each position at which some
    /// alternative is a variant or a constant, whatever its own type, and
    /// the scrutinee's for a `match` without arms. The positions inside a
    /// variant pattern have the types its declaration gives, those inside
    /// a `.V` pattern the types its position's enum gives them (ADR 0044),
    /// normalized, so that an `Option(T)` there is the enum it is
    /// (ADR 0045).
    pub fn enums_needed(&mut self, scrutinee: hir::Ty, arms: &[hir::Arm]) -> Vec<EnumId> {
        fn walk(
            q: &mut Queries,
            pattern: &hir::Pattern,
            ty: Option<hir::Ty>,
            out: &mut Vec<EnumId>,
        ) {
            let need = |out: &mut Vec<EnumId>| {
                if let Some(hir::Ty::Enum(e)) = ty
                    && !out.contains(&e.id)
                {
                    out.push(e.id);
                }
            };
            match &pattern.kind {
                PatternKind::Or(alternatives) => {
                    for alternative in alternatives {
                        walk(q, alternative, ty, out);
                    }
                }
                PatternKind::Const(_) => need(out),
                PatternKind::Variant(id, index, subs) => {
                    need(out);
                    let payload = &q.enum_def(*id).variants[*index as usize].payload;
                    payload_positions(q, Some(payload), subs.as_deref(), out);
                }
                // The enum of its position, whose variant `name`, if it
                // has one, gives its payload positions their types; without
                // it they have none, and need nothing (ADR 0044).
                PatternKind::ContextVariant(_, name, _, subs) => {
                    need(out);
                    let payload = match ty {
                        Some(hir::Ty::Enum(e)) => q
                            .enum_def(e.id)
                            .variants
                            .iter()
                            .find(|variant| variant.name == *name)
                            .map(|variant| variant.payload.as_slice()),
                        _ => None,
                    };
                    payload_positions(q, payload, subs.as_deref(), out);
                }
                _ => {}
            }
        }
        /// The patterns `subs` at the positions of the values `payload`
        /// types, if any.
        fn payload_positions(
            q: &mut Queries,
            payload: Option<&[hir::PayloadDef]>,
            subs: Option<&[hir::Pattern]>,
            out: &mut Vec<EnumId>,
        ) {
            for (i, sub) in subs.unwrap_or_default().iter().enumerate() {
                let value = payload.and_then(|payload| payload.get(i));
                let sub_ty = value.map(|value| q.normalize(value.ty));
                walk(q, sub, sub_ty, out);
            }
        }
        let mut out = Vec::new();
        if arms.is_empty()
            && let hir::Ty::Enum(e) = scrutinee
        {
            out.push(e.id);
        }
        for arm in arms {
            walk(self, &arm.pattern, Some(scrutinee), &mut out);
        }
        out
    }

    /// The `Option(T)` and `Result(T, E)` made so far, by their names, as
    /// dumps list them: the order they are made in follows the schedule
    /// (ADR 0028, 0045).
    pub fn instances_by_name(&self) -> Vec<EnumId> {
        let mut instances: Vec<&EnumDef> = (self.instances.iter())
            .filter(|found| matches!(self.made_enums[found.made].maker, EnumMaker::Core(..)))
            .map(|found| found.def)
            .collect();
        instances.sort_by(|a, b| a.name.cmp(&b.name));
        instances.into_iter().map(|def| def.ty.id).collect()
    }

    /// The enums the MIR lists: the declared ones, then the `Option(T)` and
    /// `Result(T, E)` and the enums that functions made, with their members
    /// computed, by how they are shown (ADR 0045, 0129).
    pub(super) fn mir_enum_order(&self) -> Vec<EnumId> {
        let mut others: Vec<&EnumDef> = (self.instances.iter())
            .filter(|found| matches!(self.made_enums[found.made].members, State::Done(())))
            .map(|found| found.def)
            .collect();
        others.sort_by(|a, b| a.name.cmp(&b.name));
        (0..self.hir.enums.len())
            .map(|id| EnumId(id as u32))
            .chain(others.into_iter().map(|def| def.ty.id))
            .collect()
    }

    /// The enums that the function `maker` made with their members computed,
    /// by how they are shown (ADR 0129): no output lists them in the order
    /// they were made.
    pub fn made_enums_of(&self, maker: FnId) -> Vec<EnumId> {
        let mut found: Vec<&EnumDef> = (self.made_enums.iter())
            .filter(|made| {
                self.hir.made_types[made.made.0 as usize].maker == maker
                    && matches!(made.maker, EnumMaker::Instance(_))
                    && matches!(made.members, State::Done(()))
            })
            .map(|made| made.def)
            .collect();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        found.into_iter().map(|def| def.ty.id).collect()
    }

    /// Reports each `Option(T)` and `Result(T, E)` written that is too
    /// large for the target while its arguments have layouts, where it is
    /// written: it has no declaration (ADR 0045). One whose argument has no
    /// layout reports nothing more, that argument having been reported.
    pub fn report_too_large_applications(&mut self, reach: ReportScope) {
        let hir = self.hir;
        for &(span, ty) in &hir.applications {
            if !self.reaches(span, reach) {
                continue;
            }
            let hir::Ty::Enum(e) = self.normalize(ty) else {
                continue;
            };
            if self.enum_layout(e.id).is_none() && self.too_large_instances.contains(&e.id) {
                self.diags.push(
                    Diagnostic::error("ty::too-large", format!("`{}` is too large", e.name))
                        .label(span, "does not fit in the address space")
                        .help(format!(
                            "objects are limited to {MAX_SIZE} bytes on this target; an enum is as large as its largest variant, with its tag, rounded up to its alignment (ADR 0039, 0045)"
                        )),
                );
            }
        }
    }
}
