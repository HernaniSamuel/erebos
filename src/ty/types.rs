//! Types as values (ADR 0125): the expressions that write a type, the rules
//! that keep `type` out of memory and out of the code compiled for the
//! target, and the diagnostics of both.

use std::borrow::Cow;
use std::collections::HashSet;

use crate::diag::Diagnostic;
use crate::hir::{
    ArrayLen, Block, Comptime, ComputedUse, Expr, ExprId, ExprKind, Fn, FnId, LocalId, MadeTypeId,
    NeverPosition, Ty, TypeInMemory, UnsizedPosition,
};
use crate::query::{Queries, ReportScope};
use crate::span::Span;

use super::linear::report_computed_arrays;
use super::reference::{held_reference, reference_held, reference_position};
use super::{Checker, NeverHelp, memory_position, never_in_memory, unsized_ty};

/// Reports each `type` written where memory would have its type, which HIR
/// lowering made `{error}`, and each type computed at compile time written
/// there whose value is `type` (ADR 0125).
pub fn report_types_in_memory(q: &mut Queries, reach: ReportScope) {
    let hir = q.hir;
    for found in &hir.types_in_memory {
        let TypeInMemory { span, position } = *found;
        if !q.reaches(span, reach) {
            continue;
        }
        q.diags
            .push(type_in_memory(span, &memory_position(position)));
    }
}

/// Reports each type computed at compile time whose value its position does
/// not take: `type` in memory, `!` in memory, `[T]` where a size is needed.
/// The type is then `{error}` (`Queries::computed_type`), as when the type is
/// written out (ADR 0031, 0034, 0125).
pub fn report_computed_uses(q: &mut Queries) {
    let hir = q.hir;
    for found in &hir.computed_uses {
        // Those of a generic function are reported by each instance, those
        // in the members of a made type by the instance that made it
        // (ADR 0129), and those in a branch of an `if comptime` by the check
        // of the body that holds the `if` (ADR 0143).
        if let Ty::Computed(id) = found.ty
            && hir.fn_(id).generic_of.is_some()
        {
            continue;
        }
        if q.made_members_at(found.span).is_some() || q.comptime_branch_at(found.span).is_some() {
            continue;
        }
        report_computed_use(q, found);
    }
}

/// [`report_computed_uses`] for the types computed from the parameters of
/// the generic function `generic`, in the instance being checked
/// (ADR 0126): `id(type, u8)` has a parameter of type `type`, and `[T; 4]` is
/// an array of `type` with `T = type`.
pub fn report_instance_computed_uses(q: &mut Queries, generic: FnId) {
    let hir = q.hir;
    let uses = q.generic_computed_uses(generic).to_vec();
    for index in uses {
        // Those in the members of a made type are the type's (ADR 0129),
        // those in a branch of an `if comptime` the branch's (ADR 0143), and
        // those in a requirement its signature's (ADR 0149).
        let span = hir.computed_uses[index].span;
        if q.made_members_at(span).is_some()
            || q.comptime_branch_at(span).is_some()
            || q.is_in_requirement(generic, span)
        {
            continue;
        }
        report_computed_use(q, &hir.computed_uses[index]);
    }
}

/// [`report_instance_computed_uses`] for those of `generic` that `reach`
/// takes: what a signature reports of the type of one of its parameters
/// (ADR 0136), with the arguments before it bound, or of one of its
/// requirements (ADR 0149).
pub fn report_computed_uses_in(q: &mut Queries, generic: FnId, reach: ReportScope) {
    let hir = q.hir;
    let uses = q.generic_computed_uses(generic).to_vec();
    for index in uses {
        if q.reaches(hir.computed_uses[index].span, reach) {
            report_computed_use(q, &hir.computed_uses[index]);
        }
    }
}

/// What lowering recorded over the types written in the members of the made
/// type `made` (ADR 0129), reported when its instance computes them, with the
/// `comptime` parameters bound: the reports of a function's written types
/// (ADR 0126), over the members alone, but for what is in their branches
/// (`report_member_branches`).
pub fn report_member_types(q: &mut Queries, made: MadeTypeId) {
    report_types_of(q, ReportScope::Members(made));
}

/// [`report_member_types`] for what is written in the branches of the `if
/// comptime`s in the members of `made` that the instance in context takes,
/// asked once every body that computes a part of the members is checked, so
/// that each has recorded what it takes (ADR 0143). A body there that nothing
/// checks takes no branch.
pub fn report_member_branches(q: &mut Queries, made: MadeTypeId) {
    let hir = q.hir;
    for branch in &hir.comptime_branches {
        if q.made_members_at(branch.span) == Some(made) && q.in_checked_code(branch.span) {
            report_types_of(q, ReportScope::Branch(branch.span));
        }
    }
}

/// Every report that lowering records over the written types that `reach`
/// takes, those on the types computed there among them, which computes them:
/// in the order `check_all` makes them. The check of a body asks it for each
/// branch it takes (`Checker::if_comptime`).
pub(super) fn report_types_of(q: &mut Queries, reach: ReportScope) {
    let hir = q.hir;
    super::report_never_in_memory(q, reach);
    report_types_in_memory(q, reach);
    for found in &hir.computed_uses {
        if q.reaches(found.span, reach) {
            report_computed_use(q, found);
        }
    }
    super::report_unsized_types(q, reach);
    super::report_peripherals_by_value(q, reach);
    super::report_volatile_peripherals(q, reach);
    super::linear::report_linear_arrays(q, reach);
    super::reference::report_reference_types(q, reach);
    q.report_too_large_applications(reach);
}

fn report_computed_use(q: &mut Queries, found: &ComputedUse) {
    let Ty::Computed(id) = found.ty else {
        return;
    };
    let ty = q.computed_type_raw(id);
    let span = found.span;
    match (ty, found.position) {
        (Ty::Type, UnsizedPosition::Memory(position)) if position != NeverPosition::Const => {
            q.diags
                .push(type_in_memory(span, &memory_position(position)));
        }
        (Ty::Never, UnsizedPosition::Memory(position)) if !position.is_payload_type() => {
            let help = match position {
                NeverPosition::Static => NeverHelp::Static,
                NeverPosition::Register => NeverHelp::Register,
                NeverPosition::BitField => NeverHelp::BitField,
                _ => NeverHelp::Unit,
            };
            q.diags
                .push(never_in_memory(span, &memory_position(position), help));
        }
        (
            Ty::Slice(_),
            UnsizedPosition::Memory(NeverPosition::Pointee | NeverPosition::Referent),
        ) => {}
        (Ty::Slice(_), position) => {
            let what = super::position(position);
            q.diags.push(
                unsized_ty(ty)
                    .label(span, format!("`{ty}` as {what}"))
                    .help("its length is known only at run time, so it exists only behind a pointer, as a slice: `*const [T]` or `*mut [T]` (ADR 0031)"),
            );
        }
        // A reference where none may be, as a written one is (ADR 0105, 0132).
        (Ty::Ref(_), _) if let Some(position) = found.reference => {
            q.diags.push(reference_position(span, ty, position));
        }
        _ => {
            // A type that holds a reference below its top, or an array of
            // linear elements, where nothing wrote it as such: it came as a
            // value, `of([&u8; 2])`, and what uses it needs its layout, which
            // it has none of (ADR 0101, 0105, 0132).
            if let Some((what, inner)) = held_reference(q, ty) {
                q.diags.push(reference_held(span, ty, &what, inner));
            }
            report_computed_arrays(q, ty, span);
        }
    }
}

/// Why a type could not be made of the types it is made of (ADR 0125).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MadeTypeFailure {
    /// A part is `type`, which no memory holds.
    Type,
    /// A part is `!`, which no memory holds either.
    Never,
    /// A part is `[T]` where a size is needed: the slice type.
    Unsized(Ty),
    /// A part failed, which was reported.
    Failed,
    /// The type would nest more than [`MAX_TYPE_DEPTH`] levels (ADR 0128).
    TooDeep,
    /// The type would be written with more than [`MAX_TYPE_SIZE`] names
    /// (ADR 0133).
    TooLarge,
}

/// How many levels a type made at compile time may nest (ADR 0128): the
/// constructors on its longest path, an `Option` or a `Result` counting as
/// one, a named type as none.
pub const MAX_TYPE_DEPTH: u32 = 64;

/// How many names a type made at compile time may have when written out in
/// full (ADR 0133): one for a leaf, one more than its operands' for a type
/// made of others. It bounds a type whose arguments repeat a type, as
/// `Result(t, t)`, which doubles at each level.
pub const MAX_TYPE_SIZE: u32 = 1024;

/// The diagnostic for `failure` of a type made at `span` with the part
/// `what` (such as "the pointee of a pointer") (ADR 0125); none for a part
/// that failed, which was reported where it failed.
pub fn made_type_failure(failure: MadeTypeFailure, what: &str, span: Span) -> Option<Diagnostic> {
    match failure {
        MadeTypeFailure::Type => Some(type_in_memory(span, what)),
        MadeTypeFailure::Never => Some(never_in_memory(span, what, NeverHelp::Unit)),
        MadeTypeFailure::Unsized(ty) => Some(
            unsized_ty(ty)
                .label(span, format!("`{ty}` as {what}"))
                .help("its length is known only at run time, so it exists only behind a pointer, as a slice: `*const [T]` or `*mut [T]` (ADR 0031)"),
        ),
        MadeTypeFailure::Failed => None,
        MadeTypeFailure::TooDeep => Some(type_depth(span)),
        MadeTypeFailure::TooLarge => Some(type_size(span)),
    }
}

/// `ty::type-size` for a type made at `span` that would be written with more
/// than [`MAX_TYPE_SIZE`] names (ADR 0133). As for the depth, a type that
/// fails is always past the limit, so the diagnostic carries no size.
fn type_size(span: Span) -> Diagnostic {
    Diagnostic::error(
        "ty::type-size",
        format!("a type written with more than {MAX_TYPE_SIZE} names"),
    )
    .label(
        span,
        format!("this type has more than {MAX_TYPE_SIZE} names written out in full"),
    )
    .help("a type whose arguments repeat a type, as `Result(t, t)` built again and again, doubles at each level; the limit keeps its name and symbols small (ADR 0133)")
}

/// `ty::type-depth` for a type made at `span` that would nest more than
/// [`MAX_TYPE_DEPTH`] levels (ADR 0128). A type that fails is always one
/// level past the limit, so the diagnostic carries no depth.
fn type_depth(span: Span) -> Diagnostic {
    Diagnostic::error(
        "ty::type-depth",
        format!("a type nested more than {MAX_TYPE_DEPTH} levels"),
    )
    .label(
        span,
        format!("this type is more than {MAX_TYPE_DEPTH} levels deep"),
    )
    .help("a type nests to a fixed depth, which catches a type function that wraps a type without end, as `t = *const t` in a loop does; a struct holding the type is a name and starts again at 0 (ADR 0128)")
}

/// `ty::type-in-memory` for a type written at `span` as `what`.
fn type_in_memory(span: Span, what: &str) -> Diagnostic {
    Diagnostic::error("ty::type-in-memory", "`type` is not a type of memory")
        .label(span, format!("`type` as {what}"))
        .help("a value of type `type` exists only while the program is compiled, so no field, element, payload, pointee or static holds one; a constant, a `comptime` parameter and a variable of a type function or of a compile-time function may be one (ADR 0125, 0147)")
}

impl Checker<'_, '_> {
    /// Whether `expr` is a type written as an expression, which its form and
    /// what it names decide (ADR 0125): a type name, a pointer type, a
    /// constant or a variable of type `type`, a call of a function returning
    /// `type`; and `&e`, `[e; n]` and `[e]` when `e` is one. `()` is the unit
    /// type where `expected` is `type`.
    pub(super) fn is_type_expr(&mut self, f: &Fn, expr: &Expr, expected: Option<Ty>) -> bool {
        match &expr.kind {
            ExprKind::TypeValue(_)
            | ExprKind::PtrTy { .. }
            | ExprKind::AppliedTy(..)
            | ExprKind::MadeType(_) => true,
            ExprKind::Unit => expected == Some(Ty::Type),
            ExprKind::Const(id) => self.norm(self.hir.const_(*id).ty) == Ty::Type,
            ExprKind::Local(id) => self.local_ty(f, *id) == Ty::Type,
            ExprKind::ComptimeParam(index) => self.comptime_param_ty(f, *index) == Ty::Type,
            ExprKind::Call { callee, .. } => self.norm(self.hir.fn_(*callee).ret) == Ty::Type,
            ExprKind::Comptime(inner) => self.is_type_expr(f, inner, expected),
            ExprKind::Ref { place: inner, .. } | ExprKind::Repeat(inner, _) => {
                self.is_type_expr(f, inner, expected.filter(|&want| want == Ty::Type))
            }
            ExprKind::Array(elems) => match elems.first() {
                Some(first) => {
                    self.is_type_expr(f, first, expected.filter(|&want| want == Ty::Type))
                }
                None => false,
            },
            _ => false,
        }
    }

    /// A part of a type written as an expression: an expression of type
    /// `type`, or `ty::not-a-type`. `{error}` when it is not one.
    pub(super) fn type_operand(&mut self, f: &Fn, expr: &Expr) -> Ty {
        let want = matches!(expr.kind, ExprKind::Unit).then_some(Ty::Type);
        match self.check(f, expr, want) {
            Ty::Type => Ty::Type,
            Ty::Error | Ty::Never => Ty::Error,
            ty => {
                self.q.diags.push(
                    Diagnostic::error("ty::not-a-type", format!("expected a type, found `{ty}`"))
                        .label(expr.span, format!("has type `{ty}`, not `type`"))
                        .help("this takes a type: a type name, a constant of type `type`, or a call of a function that returns `type` (ADR 0125)"),
                );
                Ty::Error
            }
        }
    }

    /// [`Checker::type_operand`] for a part of a type that memory holds, at
    /// `position`: the type `type` written there is `ty::type-in-memory`.
    pub(super) fn memory_type_operand(
        &mut self,
        f: &Fn,
        expr: &Expr,
        position: NeverPosition,
    ) -> Ty {
        let ty = self.type_operand(f, expr);
        if matches!(expr.kind, ExprKind::TypeValue(Ty::Type)) {
            self.q
                .diags
                .push(type_in_memory(expr.span, &memory_position(position)));
            return Ty::Error;
        }
        ty
    }

    /// `&e`, `&mut e`, `&volatile e` or `&mut volatile e` with `e` a type
    /// (ADR 0125).
    pub(super) fn ref_type(&mut self, f: &Fn, place: &Expr) -> Ty {
        match self.memory_type_operand(f, place, NeverPosition::Referent) {
            Ty::Error => Ty::Error,
            _ => Ty::Type,
        }
    }

    /// `*const e`, `*mut e` and their `volatile` forms (ADR 0125).
    pub(super) fn ptr_type(&mut self, f: &Fn, pointee: &Expr) -> Ty {
        match self.memory_type_operand(f, pointee, NeverPosition::Pointee) {
            Ty::Error => Ty::Error,
            _ => Ty::Type,
        }
    }

    /// `[e; n]` with `e` a type (ADR 0125): `n` is required at compile time
    /// as any length is.
    pub(super) fn array_type(&mut self, f: &Fn, elem: &Expr, len: ArrayLen) -> Ty {
        let elem = self.memory_type_operand(f, elem, NeverPosition::Element);
        match (elem, self.q.array_len(len)) {
            (Ty::Error, _) | (_, None) => Ty::Error,
            _ => Ty::Type,
        }
    }

    /// `[e]` with `e` a type, the slice type, or `[a, b, ..]` of several
    /// types, which no memory could hold (ADR 0125).
    pub(super) fn type_array(&mut self, f: &Fn, expr: &Expr, elems: &[Expr]) -> Ty {
        if let [elem] = elems {
            return match self.memory_type_operand(f, elem, NeverPosition::SliceElement) {
                Ty::Error => Ty::Error,
                _ => Ty::Type,
            };
        }
        for elem in elems {
            self.type_operand(f, elem);
        }
        self.q.diags.push(
            Diagnostic::error("ty::type-in-memory", "`type` is not a type of memory")
                .label(expr.span, "an array of types")
                .help("a value of type `type` exists only while the program is compiled, so no array holds one; `[T]` is the slice type, and `[T; N]` the array type (ADR 0125)"),
        );
        Ty::Error
    }

    /// `Option(e)` and `Result(e, f)` with types as arguments (ADR 0045,
    /// 0125).
    pub(super) fn applied_type(&mut self, f: &Fn, args: &[Expr]) -> Ty {
        let mut ok = true;
        for arg in args {
            ok &= self.memory_type_operand(f, arg, NeverPosition::TypeArgument) != Ty::Error;
        }
        if ok { Ty::Type } else { Ty::Error }
    }

    /// `&volatile e` and `&mut volatile e` with `e` not a type: a volatile
    /// reference is made by borrowing a volatile place with `&` (ADR 0110,
    /// 0125).
    pub(super) fn volatile_borrow(&mut self, f: &Fn, expr: &Expr, place: &Expr) -> Ty {
        self.check(f, place, None);
        self.q.diags.push(
            Diagnostic::error("ty::not-a-type", "`&volatile` writes a reference type")
                .label(expr.span, "its operand is not a type")
                .help("a volatile reference is made by borrowing a volatile place with `&`, such as `&*p` with `p` a `*volatile` pointer; `&volatile T` is only the type of one (ADR 0110, 0125)"),
        );
        Ty::Error
    }

    /// The body of a type computed at compile time (`Comptime::Type`): the
    /// expression `tail` must be of type `type`, or it names something that
    /// is not one: a constant of another type, a function, a static, a call
    /// of a function that does not return `type` (ADR 0125).
    pub(super) fn type_body(&mut self, f: &Fn, block: &Block) {
        let Some(tail) = block.tail.as_deref() else {
            return;
        };
        match self.check(f, tail, None) {
            Ty::Type | Ty::Error | Ty::Never => {}
            ty => {
                let (what, label) = match &tail.kind {
                    ExprKind::Const(id) => (
                        format!("`{}`", self.hir.const_(*id).path),
                        format!("a constant of type `{ty}`, not `type`"),
                    ),
                    ExprKind::Call { callee, .. } => (
                        format!("`{}(..)`", self.hir.fn_(*callee).path),
                        format!("returns `{ty}`, not `type`"),
                    ),
                    // `Pair(u8, u16)::Count()`, `P::Count()`: a function of a
                    // type that is found in the instance (ADR 0140).
                    ExprKind::TypePath {
                        name,
                        args: Some(_),
                        ..
                    } => (
                        format!("`{name}(..)`"),
                        format!("returns `{ty}`, not `type`"),
                    ),
                    _ => ("this".to_owned(), format!("has type `{ty}`, not `type`")),
                };
                self.q.diags.push(
                    Diagnostic::error("ty::not-a-type", format!("{what} is not a type"))
                        .label(tail.span, label)
                        .help("a type position takes a type, a constant of type `type`, or a call of a function that returns `type` (ADR 0125)"),
                );
            }
        }
    }

    /// Where a type is written that is not a type: a path naming a function
    /// or a static.
    pub(super) fn not_a_type_path(&mut self, expr: &Expr, what: &str) -> Ty {
        self.q.diags.push(
            Diagnostic::error("ty::not-a-type", format!("{what} is not a type"))
                .label(expr.span, format!("{what}, not a type"))
                .help("a type position takes a type, a constant of type `type`, or a call of a function that returns `type` (ADR 0125)"),
        );
        Ty::Error
    }

    /// Whether the code being checked runs at compile time only: the body of
    /// a constant, a type function and the like, or the operand of
    /// `comptime`.
    fn compile_time(&self, f: &Fn) -> bool {
        f.is_compile_time() || self.comptime_depth > 0
    }

    /// `ty::comptime-fn-at-run-time` for the call `expr` of `target`, a
    /// function declared `comptime fn`, in code compiled for the target
    /// outside a place required at compile time: where a query on types may
    /// not be called either (ADR 0147). A function whose declared return type
    /// is `type` is a type function, with or without the keyword, and keeps
    /// the rules of ADR 0125.
    pub(super) fn comptime_call(&mut self, f: &Fn, expr: &Expr, target: &Fn) {
        if !target.is_comptime_fn || target.is_type_fn() || self.compile_time(f) {
            return;
        }
        self.q.diags.push(
            Diagnostic::error(
                "ty::comptime-fn-at-run-time",
                format!("`{}` is a compile-time function, called at run time", target.path),
            )
            .label(expr.span, "this call would run on the target")
            .label(target.name_span, "declared `comptime fn` here")
            .help("a compile-time function is never compiled for the target: write `comptime` before the call, as in `comptime f(..)`, if its arguments are known at compile time; a function that the program calls at run time is declared without `comptime` (ADR 0147)"),
        );
    }

    /// `ty::type-at-run-time` for a `let` of type `type` in code compiled for
    /// the target, at the variable (ADR 0125). Its initializer is then not
    /// reported again.
    pub(super) fn type_let(&mut self, f: &Fn, local: LocalId, init: &Expr) {
        if self.compile_time(f) {
            return;
        }
        self.type_lets.insert(init.id);
        let span = f.local(local).span;
        self.q
            .diags
            .push(type_at_run_time(span, "a variable of type `type`"));
    }

    /// `ty::type-at-run-time` for an `extern fn` that returns `type`: the
    /// target's code could not return one (ADR 0125).
    pub(super) fn type_result_of_extern(&mut self, span: Span) {
        self.q.diags.push(type_at_run_time(
            span,
            "the result of an `extern fn`, defined outside the program",
        ));
    }

    /// `ty::type-at-run-time` for a parameter of type `type` that is not
    /// `comptime`, in any function (ADR 0125).
    pub(super) fn type_param(&mut self, span: Span) {
        self.q.diags.push(
            Diagnostic::error(
                "ty::type-at-run-time",
                "a parameter of type `type` must be `comptime`",
            )
            .label(span, "its value would exist at run time")
            .help("a type is a value only at compile time: make the parameter `comptime`, as in `comptime T: type` (ADR 0125, 0126)"),
        );
    }

    /// `ty::type-at-run-time` for each expression of type `type`, each call
    /// of a type function, each query on a type or on a member of one and
    /// each comparison of types in a body compiled for the target, outside a
    /// place required at compile time: the operand of `comptime` (ADR 0125,
    /// 0131, 0145, 0148).
    pub(super) fn types_at_run_time(&mut self, f: &Fn, body: &Block) {
        if self.compile_time(f) {
            return;
        }
        let hir = self.hir;
        let tables = &self.q.tables[self.instance];
        let mut found: Vec<(Span, Cow<'static, str>)> = Vec::new();
        let mut skip: HashSet<ExprId> = HashSet::new();
        let lets = &self.type_lets;
        body.walk_checked(tables.taken(), &mut |e| {
            if skip.contains(&e.id) {
                return;
            }
            let what = match &e.kind {
                // A place required at compile time: what is inside it is not
                // reported, and its own value is, if it is a type.
                ExprKind::Comptime(_) if tables.expr_ty(e.id) == Ty::Type => {
                    Cow::Borrowed("a value of type `type`")
                }
                ExprKind::Comptime(_) => "".into(),
                // The argument of a `comptime` parameter is a place required
                // at compile time too (ADR 0126).
                _ if tables.is_comptime_arg(e.id) => "".into(),
                _ if lets.contains(&e.id) => "".into(),
                ExprKind::Binary(_, lhs, _, _) if tables.expr_ty(lhs.id) == Ty::Type => {
                    "a comparison of types".into()
                }
                ExprKind::TypeQuery(query, _) => format!("a call of `{}`", query.name()).into(),
                ExprKind::MemberQuery { query, .. } => {
                    format!("a call of `{}`", query.name()).into()
                }
                ExprKind::Call { callee, .. }
                    if tables.expr_ty(e.id) == Ty::Type && hir.fn_(*callee).is_type_fn() =>
                {
                    "a call of a type function".into()
                }
                _ if tables.expr_ty(e.id) == Ty::Type => "a value of type `type`".into(),
                _ => return,
            };
            if !what.is_empty() {
                found.push((e.span, what));
            }
            e.walk_checked(tables.taken(), &mut |inner| {
                skip.insert(inner.id);
            });
        });
        for (span, what) in found {
            self.q.diags.push(type_at_run_time(span, &what));
        }
    }
}

/// `ty::type-at-run-time` for `what` at `span`.
fn type_at_run_time(span: Span, what: &str) -> Diagnostic {
    Diagnostic::error(
        "ty::type-at-run-time",
        "a type is a value only at compile time",
    )
    .label(span, what.to_owned())
    .help("the program that runs holds no types: use one where it is required at compile time, in a type position, in `comptime`, in a constant, in a type function or in a compile-time function (ADR 0125, 0147)")
}

/// The kind of body that computes a type.
pub(super) fn is_type_body(f: &Fn) -> bool {
    f.comptime == Some(Comptime::Type)
}
