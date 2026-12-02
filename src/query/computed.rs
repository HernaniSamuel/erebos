//! Types computed at compile time (ADR 0125): what the parameters of an
//! instance give, normalization, the numbers of types, the types that code
//! makes while it is evaluated, and `core`'s `Option` and `Result`.

use crate::eval::{self, Origin};
use crate::hir::{self, BuiltinEnum, EnumDef, EnumId, ExprKind, FnId, VariantValue};
use crate::mir;
use crate::span::Span;
use crate::ty;

use super::needs::Need;
use super::{
    EnumMaker, InstanceArg, InstanceId, Item, MadeEnum, Queries, State, TYPE_BYTES, describe,
};

/// A call of a query on a member of a type (ADR 0148), as MIR building and
/// the evaluator ask it, but for the type and the number of a parameter.
pub struct MemberCall<'a> {
    pub query: hir::MemberQuery,
    pub name: &'a str,
    /// The module the call is written in, which says what it sees (ADR 0050).
    pub module: hir::ModuleId,
    /// The instance whose body the call is in, and where it is written: what
    /// the edge to a signature that computes a type of a function is made of.
    pub caller: InstanceId,
    pub at: Span,
}

/// Why a query on a member of a type has no answer (ADR 0148).
pub enum NoAnswer {
    /// The type has not what was asked for: `eval::member-query`, with this
    /// message and this label, which says what to ask first, and which only
    /// an evaluation that runs the query reports.
    NoMember {
        message: String,
        guard: &'static str,
    },
    /// A failed value, reported where it failed: the type, or a part of it
    /// that was asked for.
    Failed,
}

/// The label of `eval::member-query` for a field that `has_field` is false
/// for.
const NO_FIELD: &str = "`has_field` is false here: ask it first, with `&&` or, for a type or a `comptime` argument, `if comptime`";

impl<'h> Queries<'h> {
    /// The parameter that the body `id` reads and nothing else, if it is
    /// part of a generic function: a type or a length that is a `comptime`
    /// parameter, the common case, needs no body of its own (ADR 0126).
    fn parameter_body(&self, id: FnId) -> Option<(hir::Ty, &InstanceArg)> {
        let (generic, index) = self.parameter_index(id)?;
        let declared = generic
            .local(*generic.comptime_params.get(index as usize)?)
            .ty;
        Some((declared, self.context_arg(index)?))
    }

    /// The generic function that the body `id` is part of, and the number of
    /// its `comptime` parameter, if the body is no more than that parameter.
    fn parameter_index(&self, id: FnId) -> Option<(&'h hir::Fn, u32)> {
        let f = self.hir.fn_(id);
        let body = f.body.as_ref()?;
        if !body.stmts.is_empty() {
            return None;
        }
        let ExprKind::ComptimeParam(index) = body.tail.as_deref()?.kind else {
            return None;
        };
        Some((self.hir.fn_(f.generic_of?), index))
    }

    /// The value of the length `id` if it is a `usize` parameter.
    pub(super) fn length_parameter(&self, id: FnId) -> Option<u64> {
        match self.parameter_body(id)? {
            (hir::Ty::Int(hir::IntTy::Usize), InstanceArg::Int(value)) => {
                u64::try_from(*value).ok()
            }
            _ => None,
        }
    }

    /// The type that the body `id` computes if it is a parameter of type
    /// `type`.
    fn type_parameter(&self, id: FnId) -> Option<hir::Ty> {
        match self.parameter_body(id)? {
            (hir::Ty::Type, InstanceArg::Type(number)) => Some(self.type_of_value(*number)),
            _ => None,
        }
    }

    /// `ty` with every array length known, and every `Option(T)` and
    /// `Result(T, E)` the enum it is for its arguments, or `{error}` if a
    /// length failed (reported).
    pub fn normalize(&mut self, ty: hir::Ty) -> hir::Ty {
        if ty.is_normal() {
            return ty;
        }
        // `type` is no type of memory: a part computed to be `type` is a
        // mistake reported where it is written (ADR 0125), and the type
        // holding it is `{error}`.
        match ty {
            hir::Ty::Array(elem, len) => {
                let elem = self.normalize(*elem);
                match (self.array_len(len), elem) {
                    (_, hir::Ty::Error | hir::Ty::Type) | (None, _) => hir::Ty::Error,
                    (Some(len), elem) => hir::Ty::array(elem, len),
                }
            }
            hir::Ty::Ptr(ptr) => match self.normalize(*ptr.pointee) {
                hir::Ty::Error | hir::Ty::Type => hir::Ty::Error,
                pointee => hir::Ty::ptr(ptr.mutable, ptr.volatile, pointee),
            },
            hir::Ty::Ref(r) => match self.normalize(*r.referent) {
                hir::Ty::Error | hir::Ty::Type => hir::Ty::Error,
                referent => hir::Ty::reference(r.mutable, r.volatile, referent),
            },
            hir::Ty::Slice(elem) => match self.normalize(*elem) {
                hir::Ty::Error | hir::Ty::Type => hir::Ty::Error,
                elem => hir::Ty::slice(elem),
            },
            hir::Ty::Applied(applied) => {
                let args: Vec<hir::Ty> = applied
                    .args
                    .iter()
                    .map(|&arg| self.normalize(arg))
                    .collect();
                if args.contains(&hir::Ty::Error) || args.contains(&hir::Ty::Type) {
                    return hir::Ty::Error;
                }
                self.core_enum(applied.builtin, args)
            }
            hir::Ty::Computed(id) => self.computed_type(id),
            ty => ty,
        }
    }

    /// The type that the body `id` computes, of type `type`, normalized, or
    /// `{error}` if it failed (reported) (ADR 0125).
    pub fn computed_type(&mut self, id: FnId) -> hir::Ty {
        let ty = self.computed_type_raw(id);
        self.fits_position(id, ty)
    }

    /// `ty`, the value of the type computed by `id`, as its position takes
    /// it: `{error}` where it may not be `type`, `!` or `[T]`, which was
    /// reported where the type is written (`ty::report_computed_uses`), as
    /// these are when written out (ADR 0031, 0034, 0125).
    fn fits_position(&self, id: FnId, ty: hir::Ty) -> hir::Ty {
        use hir::{NeverPosition as N, UnsizedPosition as P};
        let found = self.computed_positions.get(&id);
        match (ty, found.map(|found| found.position)) {
            // A constant is a value, not memory (ADR 0029).
            (hir::Ty::Type, Some(P::Memory(position))) if position != N::Const => hir::Ty::Error,
            // A payload type may be `!`, written as a type argument too
            // (ADR 0138).
            (hir::Ty::Never, Some(P::Memory(position))) if !position.is_payload_type() => {
                hir::Ty::Error
            }
            // Behind a pointer or a reference it is a slice's pointee.
            (hir::Ty::Slice(_), Some(P::Memory(N::Pointee | N::Referent))) => ty,
            (hir::Ty::Slice(_), Some(_)) => hir::Ty::Error,
            // A reference where none may be (ADR 0105, 0132).
            (hir::Ty::Ref(_), _) if found.is_some_and(|found| found.reference.is_some()) => {
                hir::Ty::Error
            }
            _ => ty,
        }
    }

    /// The type that the body `id` computes, whatever its position allows.
    pub fn computed_type_raw(&mut self, id: FnId) -> hir::Ty {
        if let Some(ty) = self.type_parameter(id) {
            if !self.force_members_in(ty) {
                return hir::Ty::Error;
            }
            return ty;
        }
        // `Self` in the members of a made type is that type, which exists
        // when its members are looked at (ADR 0129): found, not evaluated.
        if let Some(made) = self.hir.fn_(id).made_self() {
            return self.self_type(made).unwrap_or(hir::Ty::Error);
        }
        let Some(key) = self.body_key(id) else {
            return hir::Ty::Error;
        };
        self.needs.need(Need::Item(Item::Value(key)));
        if let Some(&ty) = self.computed_types.get(&key) {
            // The members of the made types in it, which were forced when it
            // was computed, are needed by whatever asks for it now as well
            // (ADR 0141).
            self.note_members_in(ty);
            return ty;
        }
        let f = self.hir.fn_(id);
        let span = f.span;
        let what = describe(self, f);
        if !self.start(Item::Value(key), span, what.clone()) {
            return hir::Ty::Error;
        }
        let value = self.mir_instance(key).and_then(|body| {
            let origin = Origin {
                what,
                span,
                found_in: self.found_in_symbol(key),
            };
            eval::evaluate(self, body, origin)
        });
        self.finish(Item::Value(key));
        let ty = match value {
            Some(value) => self.type_of_value(value.int(TYPE_BYTES)),
            None => hir::Ty::Error,
        };
        // The members of the made types in it, now that it is out of the
        // evaluation that may have made them (ADR 0129). One that cannot be
        // had makes the type a failed value, kept as it is: a type is never
        // handed on with a made struct that has no members.
        self.computed_types.insert(key, ty);
        if self.force_members_in(ty) {
            return ty;
        }
        self.computed_types.insert(key, hir::Ty::Error);
        hir::Ty::Error
    }

    /// The type that the body `id` computes, if it was computed already:
    /// for the checks that read types without computing any (`is_copy`,
    /// `is_linear`), which take one not known to be copy and not linear.
    /// `check_all` computes, before it checks anything, every one that is
    /// neither part of a generic function nor written in a branch of an `if
    /// comptime`. Those of a generic function are computed by its instances,
    /// and those in a branch by the reports over the branch, before what they
    /// look at in it, and by the check of the code that has them (ADR 0143).
    pub fn computed_type_if_known(&self, id: FnId) -> Option<hir::Ty> {
        let ty = match self.type_parameter(id) {
            Some(ty) => ty,
            None => {
                let key = self.known_body_key(id)?;
                self.computed_types.get(&key).copied()?
            }
        };
        Some(self.fits_position(id, ty))
    }

    /// The number that a value of type `type` holds for `ty`, normalized
    /// first: two types that are the same type have one number (ADR 0125).
    /// `depth` is the type's depth (ADR 0128): 0 for a leaf, which is what
    /// the callers that write a type name pass; `make_type` passes the depth
    /// it computed. `size` is its size (ADR 0133): 1 for a leaf, likewise.
    /// Two ways to one type give one depth and one size, so a type that is
    /// numbered already keeps its own.
    pub fn type_value(&mut self, ty: hir::Ty, depth: u32, size: u32) -> u64 {
        let ty = self.normalize(ty);
        match self.type_values.iter().position(|&known| known == ty) {
            Some(index) => index as u64,
            None => {
                // Only a leaf has depth 0 and size 1 (ADR 0128, 0133): a type
                // made of others is numbered by `make_type`, and a made type
                // (ADR 0129) with the depth and size of its arguments, when
                // its function makes it.
                debug_assert!(
                    (depth == 0 && size == 1) == self.is_leaf_type(ty) || (depth > 0 && size > 1),
                    "`{ty}` is numbered with depth {depth} and size {size}"
                );
                self.type_values.push(ty);
                self.type_depths.push(depth);
                self.type_sizes.push(size);
                self.type_values.len() as u64 - 1
            }
        }
    }

    /// The arguments of the `Option(T)` or `Result(T, E)` that is the enum
    /// `id`, as the `comptime` arguments of `core`'s function that made it
    /// (ADR 0139): the numbers of the types, which they are numbered with if
    /// they are not yet. Empty for any other enum.
    pub(super) fn core_enum_args(&mut self, id: EnumId) -> Vec<InstanceArg> {
        let args = self.core_type_args(id).unwrap_or_default();
        args.into_iter()
            .map(|ty| InstanceArg::Type(self.number_of(ty)))
            .collect()
    }

    /// The normalized type arguments of the enum `id` if it is an `Option(T)`
    /// or a `Result(T, E)`.
    fn core_type_args(&self, id: EnumId) -> Option<Vec<hir::Ty>> {
        let index = (id.0 as usize).checked_sub(self.hir.enums.len())?;
        match &self.made_enums[self.instances[index].made].maker {
            EnumMaker::Core(_, args) => Some(args.clone()),
            EnumMaker::Instance(_) => None,
        }
    }

    /// The number of the normalized type `ty`, which it gets, if it has none
    /// yet, with the depth and size that `make_type` gives a type of its form
    /// (ADR 0128, 0133): a type written out as `Option([u8; 4])` was never made
    /// by one. A type that a function made is numbered when it is made.
    fn number_of(&mut self, ty: hir::Ty) -> u64 {
        if let Some(index) = self.type_values.iter().position(|&known| known == ty) {
            return index as u64;
        }
        let parts: Vec<hir::Ty> = match ty {
            hir::Ty::Ptr(ptr) => vec![*ptr.pointee],
            hir::Ty::Ref(r) => vec![*r.referent],
            hir::Ty::Array(elem, _) | hir::Ty::Slice(elem) => vec![*elem],
            hir::Ty::Enum(e) => self.core_type_args(e.id).unwrap_or_default(),
            _ => Vec::new(),
        };
        let numbers: Vec<u64> = parts.into_iter().map(|part| self.number_of(part)).collect();
        if numbers.is_empty() {
            return self.type_value(ty, 0, 1);
        }
        let depth = 1 + numbers
            .iter()
            .map(|&n| self.type_depths[n as usize])
            .max()
            .unwrap_or(0);
        let size = numbers.iter().fold(1u32, |sum, &n| {
            sum.saturating_add(self.type_sizes[n as usize])
        });
        self.type_value(ty, depth, size)
    }

    /// Whether `ty` is a name that is no made type and holds no other: what
    /// a written type is, and the only types of depth 0 and size 1.
    fn is_leaf_type(&self, ty: hir::Ty) -> bool {
        match ty {
            hir::Ty::Ptr(_) | hir::Ty::Ref(_) | hir::Ty::Array(..) | hir::Ty::Slice(_) => false,
            hir::Ty::Struct(s) => self.made_index(s.id).is_none(),
            hir::Ty::Enum(e) => {
                self.builtin_enum(e.id).is_none() && self.made_enum_index(e.id).is_none()
            }
            _ => true,
        }
    }

    /// The type that the number `value` names, as a value of type `type`
    /// holds it. A number no type has is never made.
    pub fn type_of_value(&self, value: u64) -> hir::Ty {
        self.type_values[value as usize]
    }

    /// What the query `query` answers for the type that the number `value`
    /// names (ADR 0131, 0145); `None` if it has no answer (`ty::type_query`).
    pub fn type_query(&mut self, query: hir::TypeQuery, value: u64) -> Option<bool> {
        let ty = self.type_of_value(value);
        ty::type_query(self, query, ty)
    }

    /// What the query of `call` answers for its member of the type that the
    /// number `value` names, as seen from the module where the call is written
    /// (ADR 0148, 0050): the number that a value of the query's type holds, 0
    /// or 1 for a `bool`. `index` is the number of the parameter that
    /// `fn_param` asks for, and `None` for the others.
    pub fn member_query(
        &mut self,
        call: &MemberCall,
        value: u64,
        index: Option<u64>,
    ) -> Result<u64, NoAnswer> {
        let ty = self.type_of_value(value);
        if ty == hir::Ty::Error {
            return Err(NoAnswer::Failed);
        }
        match call.query {
            hir::MemberQuery::HasField | hir::MemberQuery::FieldType => self.field_query(call, ty),
            hir::MemberQuery::HasFn
            | hir::MemberQuery::IsGenericFn
            | hir::MemberQuery::FnParams
            | hir::MemberQuery::FnParam
            | hir::MemberQuery::FnReturn => self.function_query(call, ty, index),
        }
    }

    /// `member_query` for the queries on the fields of the type `ty`.
    fn field_query(&mut self, call: &MemberCall, ty: hir::Ty) -> Result<u64, NoAnswer> {
        let field = match ty {
            hir::Ty::Struct(s) => self
                .visible_field(s.id, call.name, call.module)
                .map(|index| (s.id, index)),
            _ => None,
        };
        if call.query == hir::MemberQuery::HasField {
            return Ok(u64::from(field.is_some()));
        }
        let Some((id, index)) = field else {
            return Err(NoAnswer::NoMember {
                message: format!("`{ty}` has no field `{}` visible here", call.name),
                guard: NO_FIELD,
            });
        };
        // A made struct's types are there once its members are: asked of it
        // by one of them, they are a cycle (ADR 0129).
        if !self.struct_members(id) {
            return Err(NoAnswer::Failed);
        }
        let field_ty = self.normalize(self.struct_def(id).fields[index].ty);
        self.type_answer(field_ty)
    }

    /// The answer of a query that gives the type `ty`, normalized: its
    /// number, or no answer if it failed.
    pub(super) fn type_answer(&mut self, ty: hir::Ty) -> Result<u64, NoAnswer> {
        match ty {
            hir::Ty::Error => Err(NoAnswer::Failed),
            ty => Ok(self.number_of(ty)),
        }
    }

    /// The field `name` of the struct `id` that `module` sees (ADR 0050).
    /// It reads the names and visibilities as written, those of a made struct
    /// from its expression, so no members are computed and it is never part
    /// of a cycle (ADR 0148).
    fn visible_field(&self, id: hir::StructId, name: &str, module: hir::ModuleId) -> Option<usize> {
        let def = self.struct_def(id);
        let written: &[hir::FieldDef] = match self.made_index(id) {
            Some(index) => {
                let made = self.made_structs[index].made;
                match &self.hir.made_types[made.0 as usize].kind {
                    hir::MadeTypeKind::Struct { fields, .. } => fields,
                    // A struct is made by a struct expression.
                    hir::MadeTypeKind::Enum { .. } => &[],
                }
            }
            None => &def.fields,
        };
        let index = written.iter().position(|field| field.name == name)?;
        (self.hir.field_visible_as(def, written[index].vis, module)).then_some(index)
    }

    /// The number of the type that `form` makes of the types numbered
    /// `operands` (ADR 0125), the array's length being in `form`; or why it
    /// makes none: a part that no memory could hold, or one that failed
    /// (`ty::made_type_failure` says it).
    pub fn make_type(
        &mut self,
        form: mir::TypeForm,
        operands: &[u64],
    ) -> Result<u64, ty::MadeTypeFailure> {
        for &operand in operands {
            // Behind a pointer or a reference `[T]` is a slice's pointee.
            let behind = matches!(form, mir::TypeForm::Ptr { .. } | mir::TypeForm::Ref { .. });
            match self.type_of_value(operand) {
                hir::Ty::Type => return Err(ty::MadeTypeFailure::Type),
                // An `Option` or a `Result` holds payload values, whose type
                // may be `!` (ADR 0138).
                hir::Ty::Never
                    if !matches!(form, mir::TypeForm::Option | mir::TypeForm::Result) =>
                {
                    return Err(ty::MadeTypeFailure::Never);
                }
                slice @ hir::Ty::Slice(_) if !behind => {
                    return Err(ty::MadeTypeFailure::Unsized(slice));
                }
                hir::Ty::Error => return Err(ty::MadeTypeFailure::Failed),
                _ => {}
            }
        }
        // One more than the deepest operand (ADR 0128): a number's depth was
        // given with the number, so no type is walked here.
        let depth = 1 + operands
            .iter()
            .map(|&operand| self.type_depths[operand as usize])
            .max()
            .unwrap_or(0);
        if depth > ty::MAX_TYPE_DEPTH {
            return Err(ty::MadeTypeFailure::TooDeep);
        }
        // One more than the sum of the operands' sizes (ADR 0133), kept with
        // the numbers like the depths. A number's size is not always within
        // `MAX_TYPE_SIZE`: `number_of` numbers a type written out in full,
        // such as the type of a field, with no limit, and saturates. So the
        // sum saturates too, which is past the limit.
        let size = operands.iter().fold(1u32, |sum, &operand| {
            sum.saturating_add(self.type_sizes[operand as usize])
        });
        if size > ty::MAX_TYPE_SIZE {
            return Err(ty::MadeTypeFailure::TooLarge);
        }
        let arg = |q: &Self, i: usize| q.type_of_value(operands[i]);
        let ty = match form {
            mir::TypeForm::Ptr { mutable, volatile } => {
                hir::Ty::ptr(mutable, volatile, arg(self, 0))
            }
            mir::TypeForm::Ref { mutable, volatile } => {
                hir::Ty::reference(mutable, volatile, arg(self, 0))
            }
            mir::TypeForm::Array(len) => hir::Ty::array(arg(self, 0), len),
            mir::TypeForm::Slice => hir::Ty::slice(arg(self, 0)),
            mir::TypeForm::Option => hir::Ty::applied(BuiltinEnum::Option, vec![arg(self, 0)]),
            mir::TypeForm::Result => {
                hir::Ty::applied(BuiltinEnum::Result, vec![arg(self, 0), arg(self, 1)])
            }
            // No operand: its depth and size are those of the instance's
            // arguments (ADR 0129).
            mir::TypeForm::Made { made, instance, .. } => {
                return self.make_made(hir::MadeTypeId(made), InstanceId(instance));
            }
        };
        Ok(self.type_value(ty, depth, size))
    }

    /// Reports why `form` could make no type of its operands, at `span`,
    /// unless it was reported already (`make_type`).
    pub fn report_made_type(
        &mut self,
        failure: ty::MadeTypeFailure,
        form: mir::TypeForm,
        span: Span,
    ) {
        let what = match form {
            mir::TypeForm::Ptr { .. } => "the pointee of a pointer",
            mir::TypeForm::Ref { .. } => "the referent of a reference",
            mir::TypeForm::Array(_) => "an array element",
            mir::TypeForm::Slice => "the element type of a slice",
            mir::TypeForm::Option | mir::TypeForm::Result => "a type argument",
            mir::TypeForm::Made { .. } => "a made type",
        };
        // A made type is reported at the keyword of its expression, as a
        // diagnostic of the instance that made it (ADR 0129).
        let (span, instance) = match form {
            mir::TypeForm::Made { made, instance, .. } => (
                self.hir.made_types[made as usize].keyword,
                self.generic_symbol(InstanceId(instance)),
            ),
            _ => (span, None),
        };
        if let Some(diag) = ty::made_type_failure(failure, what, span) {
            self.diags.push(match instance {
                Some(symbol) => diag.in_instance(symbol),
                None => diag,
            });
        }
    }

    /// The type `builtin` makes of the normalized type arguments `args`, made
    /// the first time they are given (ADR 0045): two are one type when their
    /// arguments are. It is an enum made from the definition that `core`
    /// writes (ADR 0139): the tag type, the variants and their order and
    /// values are those written there, and the payload types are the
    /// arguments the definition names, so its members are there as soon as the
    /// type is, with nothing evaluated. It is no instance of the function
    /// (`EnumMaker::Core`): no edge, depth or count. `{error}` if `core` has
    /// no such definition, which its unit test rules out.
    fn core_enum(&mut self, builtin: BuiltinEnum, args: Vec<hir::Ty>) -> hir::Ty {
        if let Some(found) = self.made_enums.iter().find(|found| {
            matches!(&found.maker, EnumMaker::Core(made, made_args)
                if *made == builtin && *made_args == args)
        }) {
            return hir::Ty::Enum(found.def.ty);
        }
        let hir = self.hir;
        let Some(made) = hir.builtin_made(builtin) else {
            debug_assert!(false, "`core` makes the enum `{}`", builtin.name());
            return hir::Ty::Error;
        };
        let definition = &hir.made_types[made.0 as usize];
        let hir::MadeTypeKind::Enum {
            int,
            variants,
            copy,
            ..
        } = &definition.kind
        else {
            debug_assert!(false, "`core::{}` makes an enum", builtin.name());
            return hir::Ty::Error;
        };
        let shown: Vec<String> = args.iter().map(ToString::to_string).collect();
        let name: &'static str =
            Box::leak(format!("{}({})", builtin.name(), shown.join(", ")).into_boxed_str());
        let id = EnumId((hir.enums.len() + self.instances.len()) as u32);
        let ty = hir::EnumTy {
            id,
            name,
            int: *int,
            payloads: variants.iter().any(|variant| !variant.payload.is_empty()),
        };
        let members: Vec<hir::VariantDef> = variants
            .iter()
            .enumerate()
            .map(|(index, variant)| hir::VariantDef {
                name: variant.name.clone(),
                span: None,
                payload: (variant.payload.iter())
                    .map(|value| hir::PayloadDef {
                        span: None,
                        ty: self.core_argument(value.ty, &args),
                    })
                    .collect(),
                value: hir::VariantValue::Known(self.core_value(variant.value, index)),
            })
            .collect();
        let count = members.len();
        let def: &'static EnumDef = Box::leak(Box::new(EnumDef {
            name: name.to_owned(),
            name_span: None,
            module: hir::ModuleId::ROOT,
            vis: hir::Visibility::Pub,
            reachable: Vec::new(),
            made: true,
            ty,
            variants: members.into(),
            // The condition written in `core`, evaluated with the arguments
            // when something asks (`copy_value`).
            copy: *copy,
            fns: definition.fns.clone(),
        }));
        let index = self.made_enums.len();
        self.made_enums.push(MadeEnum {
            made,
            maker: EnumMaker::Core(builtin, args),
            id,
            def,
            members: State::Done(()),
        });
        self.push_enum(index, def, count);
        hir::Ty::Enum(ty)
    }

    /// The type argument that the payload type `ty`, written in the definition
    /// of one of `core`'s two functions, names: its `comptime` parameter's
    /// (`core_enum`).
    fn core_argument(&self, ty: hir::Ty, args: &[hir::Ty]) -> hir::Ty {
        let argument = match ty {
            hir::Ty::Computed(id) => self.parameter_index(id),
            _ => None,
        }
        .and_then(|(_, index)| args.get(index as usize));
        debug_assert!(
            argument.is_some(),
            "a payload type of `core`'s definitions is a parameter"
        );
        argument.copied().unwrap_or(hir::Ty::Error)
    }

    /// The value of a variant of one of `core`'s definitions, a literal there
    /// (`core_enum`); its position if it is not.
    fn core_value(&self, value: VariantValue, index: usize) -> u64 {
        let literal = match value {
            VariantValue::Known(value) => Some(value),
            VariantValue::Comptime(body) => {
                let tail = self.hir.fn_(body).body.as_ref();
                match tail.and_then(|body| body.tail.as_deref()) {
                    Some(hir::Expr {
                        kind: ExprKind::Int(value),
                        ..
                    }) => Some(*value),
                    _ => None,
                }
            }
        };
        debug_assert!(
            literal.is_some(),
            "the values of `core`'s enums are literals"
        );
        literal.unwrap_or(index as u64)
    }
}
