//! Lowering written types.

use crate::diag::Diagnostic;
use crate::hir::{
    self, BuiltinEnum, Comptime, ComputedUse, ExprKind, IntTy, MemberQuery, NeverInMemory,
    NeverPosition, PeripheralByValue, ReferencePosition, ReferenceType, Ty, TypeInMemory,
    UnsizedPosition, UnsizedType, VolatilePeripheral,
};
use crate::span::Span;
use crate::syntax::ast;

use super::resolve::{MadeName, MadeUse};
use super::{Def, Lowerer, Named, last_segment, plain_name, written};

impl Lowerer<'_> {
    /// A type that memory has: `!` there is `{error}`, recorded for the
    /// type checker (ADR 0034).
    pub(super) fn memory_ty(&mut self, ty: &ast::Ty, position: NeverPosition) -> Ty {
        if let ast::TyKind::Never = ty.kind {
            // A payload type may be `!` (ADR 0138).
            if position.is_payload_type() {
                return Ty::Never;
            }
            self.never_in_memory.push(NeverInMemory {
                span: ty.span,
                position,
            });
            return Ty::Error;
        }
        let lowered = self.ty(ty, UnsizedPosition::Memory(position));
        self.in_memory(lowered, ty.span, position)
    }

    /// `lowered`, written at `span` where memory holds a value of the type at
    /// `position`: `type` there is `{error}` (ADR 0125). A constant may be of
    /// type `type`: a constant is a value, not memory (ADR 0029). A type
    /// computed at compile time is recorded by `ty` and `expr_ty`.
    fn in_memory(&mut self, lowered: Ty, span: Span, position: NeverPosition) -> Ty {
        if position == NeverPosition::Const {
            return lowered;
        }
        match lowered {
            Ty::Type => {
                self.types_in_memory.push(TypeInMemory { span, position });
                Ty::Error
            }
            lowered => lowered,
        }
    }

    /// [`Lowerer::memory_ty`] for a type written as an expression: an
    /// argument of `Option` or `Result` (ADR 0045, 0125).
    fn memory_expr_ty(&mut self, expr: &ast::Expr, position: NeverPosition) -> Ty {
        if let ast::ExprKind::NeverTy = expr.kind {
            // A type argument of `Option` or `Result` is a payload type
            // (ADR 0138).
            if position.is_payload_type() {
                return Ty::Never;
            }
            self.never_in_memory.push(NeverInMemory {
                span: expr.span,
                position,
            });
            return Ty::Error;
        }
        let lowered = self.expr_ty(expr, UnsizedPosition::Memory(position));
        self.in_memory(lowered, expr.span, position)
    }

    /// The type of a parameter or a variable, `mutable` or not. A reference
    /// may be bound only without `mut`: it is bound once (ADR 0094, 0105).
    pub(super) fn binding_ty(
        &mut self,
        ty: &ast::Ty,
        position: UnsizedPosition,
        mutable: bool,
    ) -> Ty {
        if mutable && let ast::TyKind::Ref { .. } = ty.kind {
            self.mut_binding = Some(match position {
                UnsizedPosition::Parameter => ReferencePosition::MutParameter,
                _ => ReferencePosition::MutVariable,
            });
        }
        let lowered = self.ty(ty, position);
        self.mut_binding = None;
        // A type computed at compile time may be a reference: a `mut` binding
        // of it is judged per instance, as a written one is (ADR 0132). `ty`
        // recorded it last.
        if mutable
            && let Ty::Computed(_) = lowered
            && let Some(found) = self.computed_uses.last_mut()
            && found.ty == lowered
        {
            found.reference = Some(match position {
                UnsizedPosition::Parameter => ReferencePosition::MutParameter,
                _ => ReferencePosition::MutVariable,
            });
        }
        lowered
    }

    /// `[elem]` written behind a pointer or a reference: the slice type,
    /// which the type checker is given to judge its element (ADR 0031,
    /// 0108), or `{error}` when the element type failed already.
    fn slice_ty(&mut self, span: Span, elem: &ast::Ty) -> Ty {
        match self.memory_ty(elem, NeverPosition::SliceElement) {
            Ty::Error => Ty::Error,
            elem => {
                let slice = Ty::slice(elem);
                self.array_types.push((span, slice));
                slice
            }
        }
    }

    /// `[elem]` written where a size is needed, at `position`: `{error}`,
    /// recorded for the type checker unless its element type failed
    /// already, which was reported (ADR 0031, 0034).
    fn unsized_ty(&mut self, span: Span, elem: &ast::Ty, position: UnsizedPosition) -> Ty {
        let elem = self.memory_ty(elem, NeverPosition::SliceElement);
        if elem != Ty::Error {
            self.unsized_types.push(UnsizedType {
                span,
                ty: Ty::slice(elem),
                position,
            });
        }
        Ty::Error
    }

    /// A written type, at `position`. Each of these is recorded for the
    /// type checker: `[T]`, which has no size there, and a peripheral
    /// type outside a pointee or a register, are `{error}`; `volatile`
    /// written on a pointer to a peripheral type is dropped (ADR 0031,
    /// 0058). One containing `{error}` is `{error}` as a whole.
    pub(super) fn ty(&mut self, ty: &ast::Ty, position: UnsizedPosition) -> Ty {
        let lowered = self.ty_written(ty, position);
        self.computed_use(lowered, ty.span, position)
    }

    /// Records `lowered`, written at `span` at `position`, if it is a type
    /// computed at compile time: whether its value fits the position is for
    /// the type checker to find (ADR 0125).
    fn computed_use(&mut self, lowered: Ty, span: Span, position: UnsizedPosition) -> Ty {
        if let Ty::Computed(_) = lowered {
            // As `ref_with` decides for a reference written here.
            let reference = match position {
                UnsizedPosition::Memory(position) => Some(ReferencePosition::Memory(position)),
                _ => None,
            }
            .filter(|_| self.reference_reported == 0);
            self.computed_uses.push(ComputedUse {
                span,
                ty: lowered,
                position,
                reference,
            });
        }
        lowered
    }

    fn ty_written(&mut self, ty: &ast::Ty, position: UnsizedPosition) -> Ty {
        match &ty.kind {
            ast::TyKind::Never => Ty::Never,
            ast::TyKind::Unit => Ty::Unit,
            ast::TyKind::Slice(elem) => self.unsized_ty(ty.span, elem, position),
            // Behind a pointer, `[T]` is the pointee of a slice (ADR 0031).
            ast::TyKind::Ptr {
                mutable,
                volatile,
                pointee,
            } => self.ptr_with(ty.span, *mutable, *volatile, |this| match &pointee.kind {
                ast::TyKind::Slice(elem) => this.slice_ty(pointee.span, elem),
                _ => this.memory_ty(pointee, NeverPosition::Pointee),
            }),
            ast::TyKind::Ref {
                mutable,
                volatile,
                referent,
            } => self.ref_with(ty.span, *mutable, *volatile, position, |this| {
                // Behind a reference, `[T]` is the referent of a slice
                // (ADR 0108).
                match &referent.kind {
                    ast::TyKind::Slice(elem) => this.slice_ty(referent.span, elem),
                    _ => this.memory_ty(referent, NeverPosition::Referent),
                }
            }),
            ast::TyKind::Array { elem, len } => {
                let elem = self.memory_ty(elem, NeverPosition::Element);
                let len = self.array_len(len);
                self.array_with(ty.span, elem, len)
            }
            ast::TyKind::Type => Ty::Type,
            ast::TyKind::Applied(path, args) => self.applied_ty(ty, path, args),
            ast::TyKind::CallChain(call) => self.type_call(call).0,
            ast::TyKind::Named(path) => self.path_ty(path, ty.span, position),
        }
    }

    /// A type written by its path, at `position`.
    fn path_ty(&mut self, path: &ast::Path, span: Span, position: UnsizedPosition) -> Ty {
        match self.named_ty(path) {
            // Only behind a pointer or a reference, or as a register's
            // type, which is checked once types are computed (ADR 0058,
            // 0110).
            peripheral @ Ty::Peripheral(_)
                if !matches!(
                    position,
                    UnsizedPosition::Memory(
                        NeverPosition::Pointee | NeverPosition::Referent | NeverPosition::Register
                    )
                ) =>
            {
                self.peripherals_by_value.push(PeripheralByValue {
                    span,
                    ty: peripheral,
                    position,
                });
                Ty::Error
            }
            lowered => lowered,
        }
    }

    /// A raw pointer type written at `span`, to the type `pointee` lowers.
    fn ptr_with(
        &mut self,
        span: Span,
        mutable: bool,
        volatile: bool,
        pointee: impl FnOnce(&mut Self) -> Ty,
    ) -> Ty {
        match pointee(self) {
            Ty::Error => Ty::Error,
            // Accesses through it are volatile already (ADR 0058): reported,
            // and lowered as written without the word.
            pointee @ Ty::Peripheral(_) if volatile => {
                let lowered = Ty::ptr(mutable, false, pointee);
                self.volatile_peripherals
                    .push(VolatilePeripheral { span, ty: lowered });
                lowered
            }
            pointee => Ty::ptr(mutable, volatile, pointee),
        }
    }

    /// A reference type written at `span`, to the type `referent` lowers,
    /// at `position`.
    fn ref_with(
        &mut self,
        span: Span,
        mutable: bool,
        volatile_written: bool,
        position: UnsizedPosition,
        referent: impl FnOnce(&mut Self) -> Ty,
    ) -> Ty {
        // Where none may be (ADR 0105), once per written type: what is
        // inside a reference recorded is not recorded again. A return type is
        // a position of one, at its top (ADR 0118): the signature rule judges
        // it (`ty::reference-return`), and what is inside it is a referent, a
        // type argument, an element or a pointee, and is recorded as such.
        let forbidden = match position {
            UnsizedPosition::Memory(position) => Some(ReferencePosition::Memory(position)),
            UnsizedPosition::Return
            | UnsizedPosition::Variable
            | UnsizedPosition::Parameter
            | UnsizedPosition::Cast => None,
        }
        .or(self.mut_binding.take())
        .filter(|_| self.reference_reported == 0);
        self.reference_reported += u32::from(forbidden.is_some());
        let referent = referent(self);
        self.reference_reported -= u32::from(forbidden.is_some());
        match referent {
            Ty::Error => Ty::Error,
            referent => {
                // The accesses through a reference to a peripheral type reach
                // registers, which are volatile already (ADR 0110): reported,
                // and lowered as written without the word.
                let peripheral = matches!(referent, Ty::Peripheral(_));
                let lowered = Ty::reference(mutable, volatile_written && !peripheral, referent);
                if volatile_written && peripheral {
                    self.volatile_peripherals
                        .push(VolatilePeripheral { span, ty: lowered });
                }
                if let Some(position) = forbidden {
                    self.reference_types.push(ReferenceType {
                        span,
                        ty: lowered,
                        position,
                    });
                }
                lowered
            }
        }
    }

    /// The array type of `elem` and `len` written at `span`.
    fn array_with(&mut self, span: Span, elem: Ty, len: hir::ArrayLen) -> Ty {
        match elem {
            Ty::Error => Ty::Error,
            elem => {
                let lowered = Ty::array_of(elem, len);
                self.array_types.push((span, lowered));
                lowered
            }
        }
    }

    /// A type written as an expression, at `position` (ADR 0125): an
    /// argument of `Option` or `Result`. What cannot be read as a type
    /// without computing it is a type computed at compile time.
    fn expr_ty(&mut self, expr: &ast::Expr, position: UnsizedPosition) -> Ty {
        let lowered = self.expr_ty_written(expr, position);
        self.computed_use(lowered, expr.span, position)
    }

    fn expr_ty_written(&mut self, expr: &ast::Expr, position: UnsizedPosition) -> Ty {
        match &expr.kind {
            ast::ExprKind::Name(path) => self.path_ty(path, expr.span, position),
            ast::ExprKind::Unit => Ty::Unit,
            ast::ExprKind::NeverTy => Ty::Never,
            ast::ExprKind::TypeKw => Ty::Type,
            ast::ExprKind::PtrTy {
                mutable,
                volatile,
                pointee,
            } => self.ptr_with(expr.span, *mutable, *volatile, |this| {
                this.pointee_expr(pointee, NeverPosition::Pointee)
            }),
            ast::ExprKind::Ref {
                mutable,
                volatile,
                expr: referent,
            } => self.ref_with(expr.span, *mutable, *volatile, position, |this| {
                this.pointee_expr(referent, NeverPosition::Referent)
            }),
            ast::ExprKind::Repeat(elem, len) => {
                let elem = self.memory_expr_ty(elem, NeverPosition::Element);
                let len = self.array_len(len);
                self.array_with(expr.span, elem, len)
            }
            // `[T]`, which has no size here (ADR 0031).
            ast::ExprKind::Array(elems) if let [elem] = elems.as_slice() => {
                let elem = self.memory_expr_ty(elem, NeverPosition::SliceElement);
                if elem != Ty::Error {
                    self.unsized_types.push(UnsizedType {
                        span: expr.span,
                        ty: Ty::slice(elem),
                        position,
                    });
                }
                Ty::Error
            }
            ast::ExprKind::Call(path, args) => self.applied_at(expr.span, path, args),
            _ => Ty::Computed(self.comptime_value(expr, "type", Ty::Type, Comptime::Type)),
        }
    }

    /// The pointee of a pointer or the referent of a reference written as an
    /// expression: `[T]` there is the slice (ADR 0031, 0108).
    fn pointee_expr(&mut self, expr: &ast::Expr, position: NeverPosition) -> Ty {
        match &expr.kind {
            ast::ExprKind::Array(elems) if let [elem] = elems.as_slice() => {
                match self.memory_expr_ty(elem, NeverPosition::SliceElement) {
                    Ty::Error => Ty::Error,
                    elem => {
                        let slice = Ty::slice(elem);
                        self.array_types.push((expr.span, slice));
                        slice
                    }
                }
            }
            _ => self.memory_expr_ty(expr, position),
        }
    }

    /// A type written by its path, without type arguments; a peripheral
    /// type whatever the position, which the caller judges.
    pub(super) fn named_ty(&mut self, path: &ast::Path) -> Ty {
        self.named_ty_in(path, true)
    }

    /// [`Lowerer::named_ty`]; with `computed` false, a path to a constant, a
    /// function or a static is `resolve::unknown-type`, where a type computed
    /// at compile time (ADR 0125) has no place: the type of a peripheral.
    pub(super) fn named_ty_in(&mut self, path: &ast::Path, computed: bool) -> Ty {
        // A `comptime` parameter of type `type` is the type it is given: type
        // checking finds out whether it is one (ADR 0125, 0126).
        if computed
            && let Some(name) = plain_name(path)
            && let Some(index) = self.comptime_param_named(&name.name)
        {
            return self.computed_path(path, ExprKind::ComptimeParam(index));
        }
        // In the members of a made type, `Self` is the type, which the body
        // computing it makes in the instance (ADR 0129).
        if computed
            && let Some(name) = plain_name(path)
            && name.name == "Self"
            && let Some(id) = self.made_self
        {
            return self.computed_path(path, ExprKind::MadeType(id));
        }
        if let Some(name) = plain_name(path) {
            if name.name == "bool" {
                return Ty::Bool;
            }
            if let Some(builtin) = BuiltinEnum::from_name(&name.name) {
                self.without_arguments(name.span, &name.name, builtin);
                return Ty::Error;
            }
            if let Some(int) = IntTy::from_name(&name.name) {
                return Ty::Int(int);
            }
        }
        match self.lookup_path(path) {
            // `core::Option` and `use core::Result as R;` name the same
            // functions as the built-in names do (ADR 0139).
            Named::Item(Def::Fn(id)) if let Some(builtin) = self.builtin_enum_of(id) => {
                self.without_arguments(path.span, &written(path), builtin);
                Ty::Error
            }
            Named::Item(Def::Struct(id)) => Ty::Struct(self.struct_tys[id.0 as usize]),
            Named::Item(Def::BitStruct(id)) => Ty::BitStruct(self.bit_struct_tys[id.0 as usize]),
            Named::Item(Def::Enum(id)) => Ty::Enum(self.enum_tys[id.0 as usize]),
            Named::Item(Def::PeripheralType(id)) => {
                Ty::Peripheral(self.peripheral_tys[id.0 as usize])
            }
            // The value of a constant of type `type` is the type, which the
            // type checker finds out; one of another type is no type, and
            // neither is a function or a static (ADR 0125).
            Named::Item(Def::Const(id)) if computed => {
                self.computed_path(path, ExprKind::Const(id))
            }
            Named::Item(Def::Fn(_)) if computed => {
                self.computed_path(path, ExprKind::NotAType("a function"))
            }
            Named::Item(Def::Static(_)) if computed => {
                self.computed_path(path, ExprKind::NotAType("a static"))
            }
            named @ Named::Missing(_) if computed => {
                // A variable of the function is no name in a made type
                // (ADR 0129).
                match self.hidden_local(path) {
                    Some(name) => self.hidden_local_error(&name),
                    None => self.not_a_type(path, named),
                }
                Ty::Error
            }
            named => {
                self.not_a_type(path, named);
                Ty::Error
            }
        }
    }

    /// The built-in enum that the function `id` makes, if it is `core::Option`
    /// or `core::Result`: what a path to either names, as the plain name does
    /// (ADR 0139).
    pub(super) fn builtin_enum_of(&self, id: hir::FnId) -> Option<BuiltinEnum> {
        if id == self.option_fn {
            Some(BuiltinEnum::Option)
        } else if id == self.result_fn {
            Some(BuiltinEnum::Result)
        } else {
            None
        }
    }

    /// `resolve::type-argument-count` for `builtin`, named `name` at `span`
    /// where a type is written, with no arguments: `Option`, `core::Result`.
    fn without_arguments(&mut self, span: Span, name: &str, builtin: BuiltinEnum) {
        self.diags.push(
            Diagnostic::error(
                "resolve::type-argument-count",
                format!(
                    "`{name}` takes {}, written in parentheses",
                    type_arguments(builtin.arity())
                ),
            )
            .label(span, "written without them")
            .help(format!(
                "write the types it holds, as in `{}` (ADR 0045)",
                builtin.written()
            )),
        );
    }

    /// The type that the body computing `kind`, written at `path`, is the
    /// value of (ADR 0125).
    fn computed_path(&mut self, path: &ast::Path, kind: ExprKind) -> Ty {
        self.computed_value(path.span, kind)
    }

    /// The type that the body computing `kind`, written at `span`, is the value
    /// of (ADR 0125): the type a path through a type value names (ADR 0130).
    pub(super) fn computed_value(&mut self, span: Span, kind: ExprKind) -> Ty {
        let id = self.computed_body(span, "type", Ty::Type, Comptime::Type, |this| {
            this.new_expr(kind, span)
        });
        Ty::Computed(id)
    }

    /// `name(args)`, written as `ty`: `Option(T)` or `Result(T, E)`, with
    /// as many type arguments as it takes, each a type of memory, as a
    /// payload type is (ADR 0045), or a call of a function returning `type`
    /// (ADR 0125). Any other type takes none. One whose arguments are in
    /// error, reported, is `{error}` as a whole.
    pub(super) fn applied_ty(&mut self, ty: &ast::Ty, path: &ast::Path, args: &[ast::Expr]) -> Ty {
        self.applied_at(ty.span, path, args)
    }

    /// [`Lowerer::applied_ty`] for the type written at `span`.
    pub(super) fn applied_at(&mut self, span: Span, path: &ast::Path, args: &[ast::Expr]) -> Ty {
        let builtin = match self.applied_enum(span, path, args) {
            Ok(builtin) => builtin,
            Err(ty) => return ty,
        };
        let lowered: Vec<Ty> = args
            .iter()
            .map(|arg| self.memory_expr_ty(arg, NeverPosition::TypeArgument))
            .collect();
        if args.len() != builtin.arity() {
            self.type_argument_count(span, path, Some(builtin), args.len());
            return Ty::Error;
        }
        if lowered.contains(&Ty::Error) {
            return Ty::Error;
        }
        let applied = Ty::applied(builtin, lowered);
        self.applications.push((span, applied));
        applied
    }

    /// What `path`, called with `args` in a type position, makes: the built-in
    /// enum it names, by its name or by a path to the function of `core` that
    /// makes it (ADR 0139), or else the type that the call computes, or
    /// `{error}`, reported, as `Err`.
    fn applied_enum(
        &mut self,
        span: Span,
        path: &ast::Path,
        args: &[ast::Expr],
    ) -> Result<BuiltinEnum, Ty> {
        if let Some(builtin) = plain_name(path).and_then(|name| BuiltinEnum::from_name(&name.name))
        {
            return Ok(builtin);
        }
        // A query that gives a type, as `field_type(T, regs)` (ADR 0148),
        // is built in whatever else has the name.
        if let Some(query) = plain_name(path)
            .and_then(|name| MemberQuery::from_name(&name.name))
            .filter(|query| query.gives_type())
        {
            let body = self.computed_body(span, "type", Ty::Type, Comptime::Type, |this| {
                let kind = this.member_query(query, span, args);
                this.new_expr(kind, span)
            });
            return Err(Ty::Computed(body));
        }
        if let Some(ty) = self.type_value_call(span, path, args) {
            return Err(ty);
        }
        let named_type = match plain_name(path) {
            Some(name) if name.name == "bool" || IntTy::from_name(&name.name).is_some() => true,
            _ => match self.lookup_path_in_type(path) {
                Named::Item(Def::Fn(id)) if let Some(builtin) = self.builtin_enum_of(id) => {
                    return Ok(builtin);
                }
                Named::Item(Def::Fn(id)) | Named::TypeFn(_, id) => {
                    return Err(self.call_ty(span, id, args));
                }
                Named::Item(
                    Def::Struct(_) | Def::BitStruct(_) | Def::Enum(_) | Def::PeripheralType(_),
                ) => true,
                named => {
                    self.not_a_type(path, named);
                    false
                }
            },
        };
        // The arguments are types of memory, whatever the name is, so that
        // their own errors are reported.
        self.type_arguments_read(args);
        if named_type {
            self.type_argument_count(span, path, None, args.len());
        }
        Err(Ty::Error)
    }

    /// [`Lowerer::lookup_path`] for a path written in a type position, with the
    /// help of ADR 0137 on what it reports if it goes through a constant or a
    /// `comptime` parameter whose type needs computing.
    fn lookup_path_in_type(&mut self, path: &ast::Path) -> Named {
        let reported = self.diags.len();
        let named = self.lookup_path(path);
        self.computed_type_help_since(path, reported);
        named
    }

    /// `path(args)` in a type position where `path` goes through a type value:
    /// `P::First()` with `P` a constant or a `comptime` parameter written `type`
    /// (ADR 0137), and `Self::First()` in a function of a made type (ADR 0140).
    /// The type that the call computes, found in each instance by type
    /// checking, as a path through such a value is in an expression (ADR 0130);
    /// `{error}` if it was reported. `None` for any other path, for the caller
    /// to look up.
    fn type_value_call(&mut self, span: Span, path: &ast::Path, args: &[ast::Expr]) -> Option<Ty> {
        if let Some(found) = self.made_self_path(path, MadeUse::Call) {
            return Some(match found {
                Some(MadeName::Fn(id)) => self.call_ty(span, id, args),
                Some(MadeName::Variant(_)) => {
                    // The arguments are types of memory, as when any other
                    // name that is no type is called.
                    self.diags.push(
                        Diagnostic::error(
                            "resolve::unknown-type",
                            format!("unknown type `{}`", written(path)),
                        )
                        .label(path.span, "a variant, not a type"),
                    );
                    self.type_arguments_read(args);
                    Ty::Error
                }
                None => {
                    self.type_arguments_read(args);
                    Ty::Error
                }
            });
        }
        let (ty, ty_span, name) = self.type_value_path(path)?;
        let body = self.computed_body(span, "type", Ty::Type, Comptime::Type, |this| {
            let args = args.iter().map(|arg| this.expr(arg)).collect();
            let kind = ExprKind::TypePath {
                ty,
                ty_span,
                name: name.name.clone(),
                name_span: name.span,
                args: Some(args),
            };
            this.new_expr(kind, span)
        });
        Some(Ty::Computed(body))
    }

    /// Reads `args` as the types of memory they are where a type is applied,
    /// for their own errors.
    fn type_arguments_read(&mut self, args: &[ast::Expr]) {
        for arg in args {
            self.memory_expr_ty(arg, NeverPosition::TypeArgument);
        }
    }

    /// A call of the function `callee` returning `type`, written as a type
    /// at `span` (ADR 0125): the type that its body computes.
    fn call_ty(&mut self, span: Span, callee: hir::FnId, args: &[ast::Expr]) -> Ty {
        let id = self.computed_body(span, "type", Ty::Type, Comptime::Type, |this| {
            let args = args.iter().map(|arg| this.expr(arg)).collect();
            this.new_expr(ExprKind::Call { callee, args }, span)
        });
        Ty::Computed(id)
    }

    /// `resolve::type-argument-count` for `name(args)` written at `span`
    /// with `given` arguments, where `builtin` is `Option` or `Result` if
    /// the name is one (ADR 0045).
    pub(super) fn type_argument_count(
        &mut self,
        span: Span,
        path: &ast::Path,
        builtin: Option<BuiltinEnum>,
        given: usize,
    ) {
        let name = written(path);
        let takes = builtin.map_or(0, BuiltinEnum::arity);
        let given_text = match given {
            0 => "none were given".to_owned(),
            1 => "1 was given".to_owned(),
            n => format!("{n} were given"),
        };
        let help = match builtin {
            Some(builtin) => format!("it is written `{}` (ADR 0045)", builtin.written()),
            None => "only `Option(T)` and `Result(T, E)` take type arguments (ADR 0045)".to_owned(),
        };
        // `u32()`: no arguments, but parentheses all the same.
        let message = if builtin.is_none() && given == 0 {
            format!("`{name}` takes no type arguments, and is written without parentheses")
        } else {
            format!("`{name}` takes {}, but {given_text}", type_arguments(takes))
        };
        self.diags.push(
            Diagnostic::error("resolve::type-argument-count", message)
                .label(span, "in this type")
                .help(help),
        );
    }

    /// Reports `path`, which `named` shows not to be a type, unless that
    /// was reported.
    fn not_a_type(&mut self, path: &ast::Path, named: Named) {
        let diag = Diagnostic::error(
            "resolve::unknown-type",
            format!("unknown type `{}`", written(path)),
        );
        let diag = match named {
            Named::Failed => return,
            Named::Item(Def::Module(_)) => return self.misused_module(path, "a type"),
            Named::Missing(module) => self.missing(diag, path, module, "not a type"),
            Named::Item(def) => diag.label(path.span, format!("{}, not a type", def.what())),
            Named::Variant(..) => diag.label(path.span, "a variant, not a type"),
            Named::TypeFn(def, _) => {
                diag.label(path.span, format!("{}, not a type", self.type_fn_what(def)))
            }
            Named::NoFunction(def) => {
                return self.no_function(Some(diag), def, last_segment(path));
            }
        };
        self.diags.push(diag);
    }
}

/// "1 type argument", or as many, or "no type arguments".
fn type_arguments(count: usize) -> String {
    match count {
        0 => "no type arguments".to_owned(),
        1 => "1 type argument".to_owned(),
        n => format!("{n} type arguments"),
    }
}
