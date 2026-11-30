//! Which types are copy, and the check of `#[copy]` (ADR 0094, 0096).

use crate::diag::Diagnostic;
use crate::hir::{Comptime, EnumId, Expr, ExprKind, Fn, StructId, Ty, VariantDef};
use crate::layout::Composite;
use crate::query::Queries;
use crate::span::Span;

use super::{Checker, is_linear};

/// Whether the values of `ty` are copied rather than moved (ADR 0096): an
/// integer, `bool`, `()`, an enum without payloads, a bit-field struct, a
/// raw pointer, a shared reference, an array of a copy type, `Option(T)` and
/// `Result(T, E)` of copy arguments, and a struct or an enum with payloads
/// whose `#[copy]` condition is true (ADR 0131). What declares itself is not
/// looked into: the check of `#[copy]` makes the declaration true. `type` is
/// copy: a type is a value with nothing to own (ADR 0125). `!`, peripheral
/// types, `[T]` and `{error}` have no values to move, and are copy here so
/// that they report nothing more, as is a type whose condition failed
/// (reported).
///
/// A struct or an enum is asked of `query` (`Queries::copy_of`, ADR 0131),
/// which may have to evaluate to answer: hence `&mut`.
pub fn is_copy(q: &mut Queries, ty: Ty) -> bool {
    copy_value(q, ty).unwrap_or(true)
}

/// `is_copy`, but `None` where a condition of `#[copy]` that the answer needs
/// failed (reported): such a type has no answer (ADR 0131).
pub fn copy_value(q: &mut Queries, ty: Ty) -> Option<bool> {
    match ty {
        Ty::Unit
        | Ty::Never
        | Ty::Bool
        | Ty::Int(_)
        | Ty::Ptr(_)
        | Ty::Slice(_)
        | Ty::BitStruct(_)
        | Ty::Peripheral(_)
        // A type is a value with nothing to own (ADR 0125).
        | Ty::Type
        | Ty::Error => Some(true),
        // A type computed at compile time is the type it denotes; one that
        // failed was reported (ADR 0125).
        Ty::Computed(id) => match q.computed_type_if_known(id) {
            Some(computed) => copy_value(q, computed),
            None => Some(true),
        },
        // A shared reference is copy, a mutable one is not (ADR 0105).
        Ty::Ref(r) => Some(!r.mutable),
        Ty::Array(elem, _) => copy_value(q, *elem),
        Ty::Struct(s) => q.copy_value(Composite::Struct(s.id)),
        // `Option(T)` and `Result(T, E)` as written, not yet the enum they
        // make: what their condition says of the arguments, which are read
        // without computing anything (a type computed at compile time that is
        // not known yet counts as copy, above).
        Ty::Applied(applied) => {
            let mut all = Some(true);
            for &arg in applied.args {
                all = match (all, copy_value(q, arg)) {
                    (Some(all), Some(this)) => Some(all && this),
                    _ => None,
                };
            }
            all
        }
        Ty::Enum(e) if !e.payloads => Some(true),
        // By its `#[copy]` condition, that of `Option(T)` and `Result(T, E)`
        // included: they are enums made by functions of `core` (ADR 0139).
        Ty::Enum(e) => q.copy_value(Composite::Enum(e.id)),
    }
}

/// What `is_copy(t)` answers for the type `ty` (ADR 0131), which `type_query`
/// asks for it: the answer of `copy_value`, except that a peripheral type and
/// a slice `[T]` are not copy, which no value of them could be, and that
/// `{error}` has no answer. `!` is copy, as in `copy_value`: it has no value
/// to duplicate (ADR 0138).
pub fn type_is_copy(q: &mut Queries, ty: Ty) -> Option<bool> {
    match ty {
        Ty::Error => None,
        Ty::Peripheral(_) | Ty::Slice(_) => Some(false),
        _ => copy_value(q, ty),
    }
}

fn payload_types(variants: &[VariantDef]) -> impl Iterator<Item = Ty> {
    variants
        .iter()
        .flat_map(|variant| variant.payload.iter().map(|payload| payload.ty))
}

/// The type to mark `#[copy]` so that `ty`, which is not copy, becomes copy:
/// the first struct or enum with payloads of the program that makes it
/// non-copy, skipping what is copy already (ADR 0096).
fn culprit(q: &mut Queries, ty: Ty) -> Option<Ty> {
    if is_copy(q, ty) {
        return None;
    }
    match ty {
        Ty::Struct(_) => Some(ty),
        Ty::Array(elem, _) => culprit(q, *elem),
        Ty::Applied(applied) => applied.args.iter().find_map(|&arg| culprit(q, arg)),
        Ty::Computed(id) => q
            .computed_type_if_known(id)
            .and_then(|computed| culprit(q, computed)),
        Ty::Enum(e) if !e.payloads => None,
        Ty::Enum(e) => match q.builtin_enum(e.id) {
            Some(_) => payload_types(&q.enum_def(e.id).variants).find_map(|ty| culprit(q, ty)),
            None => Some(ty),
        },
        _ => None,
    }
}

/// Whether `ty` is a struct or an enum with payloads that has a `#[copy]`
/// written, whatever its condition says (ADR 0131). `Option` and `Result` have
/// one, written in `core`, which the program cannot change: the help names
/// what they hold instead (`culprit`).
fn has_copy_attr(q: &Queries, ty: Ty) -> bool {
    match ty {
        Ty::Struct(s) => q.struct_def(s.id).copy.is_some(),
        Ty::Enum(e) => q.builtin_enum(e.id).is_none() && q.enum_def(e.id).copy.is_some(),
        _ => false,
    }
}

/// A help saying what to do instead of copying a value of the non-copy
/// `ty`: mark the type that makes it non-copy `#[copy]`, or `instead`. A
/// linear type is never copy, so the mark is not offered for it (ADR 0101).
fn copy_help(q: &mut Queries, ty: Ty, instead: &str) -> String {
    // Whatever is not copy holds a struct or an enum with payloads of the
    // program, which `#[copy]` would make copy.
    let inner = culprit(q, ty).unwrap_or(ty);
    if is_linear(q, inner) {
        return format!("`{inner}` is linear, so it cannot be copy: {instead}");
    }
    // The attribute is there already, with a condition that is false: marking
    // the type again would change nothing (ADR 0131).
    if has_copy_attr(q, inner) {
        return format!(
            "the `#[copy]` condition of `{inner}` is false, so its values are moved: {instead}"
        );
    }
    format!("mark `{inner}` with `#[copy]` if its values may be duplicated, or {instead}")
}

/// The help of a use that would duplicate a value of the non-copy `ty`
/// (ADR 0097): `#[copy]` on `ty` if it is a struct or an enum with payloads of
/// the program whose fields are all copy and that is not linear, so that the
/// attribute would be accepted; `None` for any other type.
pub fn suggest_copy(q: &mut Queries, ty: Ty) -> Option<String> {
    if is_linear(q, ty) || has_copy_attr(q, ty) {
        return None;
    }
    let fields: Vec<Ty> = match ty {
        Ty::Struct(s) => q.struct_def(s.id).fields.iter().map(|f| f.ty).collect(),
        Ty::Enum(e) if e.payloads && q.builtin_enum(e.id).is_none() => {
            payload_types(&q.enum_def(e.id).variants).collect()
        }
        _ => return None,
    };
    let all_copy = fields.into_iter().all(|field| {
        let field = q.normalize(field);
        is_copy(q, field)
    });
    all_copy.then(|| format!("mark `{ty}` with `#[copy]` if its values may be duplicated"))
}

impl Checker<'_, '_> {
    /// A `const` of a non-copy type: its value would be evaluated at each
    /// use, which forges what the type stands for (ADR 0096). `f` is the
    /// body of the constant, whose return type is the constant's type; a
    /// static's initializer is not checked.
    pub(super) fn check_constant_copy(&mut self, f: &Fn) {
        if !matches!(f.comptime, Some(Comptime::Const(_))) || is_copy(self.q, self.ret) {
            return;
        }
        let ty = self.ret;
        let help = copy_help(
            self.q,
            ty,
            "declare a `static`, whose initializer may be of any type (ADR 0096)",
        );
        self.q.diags.push(
            Diagnostic::error(
                "ty::non-copy-constant",
                format!("the constant `{}` is of the non-copy type `{ty}`", f.name),
            )
            .label(
                f.ret_span.unwrap_or(f.name_span),
                format!("`{ty}` is not copy"),
            )
            .help(help),
        );
    }

    /// A `comptime` expression of a non-copy type, which would leave
    /// evaluation as a constant to be copied (ADR 0096). What its operand
    /// does while it runs is not checked.
    pub(super) fn check_comptime_copy(&mut self, expr: &Expr, ty: Ty) {
        if is_copy(self.q, ty) {
            return;
        }
        let help = copy_help(self.q, ty, "build the value at run time (ADR 0096)");
        self.q.diags.push(
            Diagnostic::error(
                "ty::non-copy-constant",
                format!("a `comptime` expression cannot be of the non-copy type `{ty}`"),
            )
            .label(expr.span, format!("`{ty}` is not copy"))
            .help(help),
        );
    }

    /// `[v; N]` with `v` of a non-copy type, whatever `N` is, unless `v` is a
    /// variant written without payload values, which holds no value to
    /// duplicate (ADR 0096).
    pub(super) fn check_repeat_copy(&mut self, value: &Expr, ty: Ty) {
        if is_copy(self.q, ty) {
            return;
        }
        if let ExprKind::Variant(_, _, args)
        | ExprKind::ContextVariant(_, _, args)
        | ExprKind::MadeVariant(_, _, args) = &value.kind
            && args.as_ref().is_none_or(Vec::is_empty)
        {
            return;
        }
        // `A::V` through a type value, when it names a variant (ADR 0130).
        if let ExprKind::TypePath { args, .. } = &value.kind
            && args.as_ref().is_none_or(Vec::is_empty)
            && self.q.tables[self.instance]
                .type_path_variant(value.id)
                .is_some()
        {
            return;
        }
        let help = copy_help(
            self.q,
            ty,
            "list each element in an array literal (ADR 0096)",
        );
        self.q.diags.push(
            Diagnostic::error(
                "ty::non-copy-repeat",
                format!("`[v; N]` would copy a value of the non-copy type `{ty}`"),
            )
            .label(value.span, format!("`{ty}` is not copy"))
            .help(help),
        );
    }
}

/// Whether a type declared `#[copy]`, with `fields` as its field types or its
/// payload values, breaks its declaration: one of them is not copy. That is
/// reported by `report_copy_fields`; the type then counts as one that failed,
/// since MIR would hold a copy type with a part that is not (ADR 0095, M4).
pub fn copy_declaration_fails(q: &mut Queries, copy: bool, fields: Vec<Ty>) -> bool {
    copy && fields.into_iter().any(|field| {
        let field = q.normalize(field);
        !is_copy(q, field)
    })
}

/// Reports, once per field or payload value, the types declared `#[copy]`
/// that hold one which is not copy (ADR 0096). The structs and enums that
/// functions make are not here: each is reported in its instance, when its
/// members are computed (`report_struct_copy_fields`, ADR 0129).
pub fn report_copy_fields(q: &mut Queries) {
    let hir = q.hir;
    for id in 0..hir.structs.len() {
        report_struct_copy_fields(q, StructId(id as u32));
    }
    for id in 0..hir.enums.len() {
        report_enum_copy_fields(q, EnumId(id as u32));
    }
}

/// `report_copy_fields` for the struct `id`, whose fields are set.
pub fn report_struct_copy_fields(q: &mut Queries, id: StructId) {
    let def = q.struct_def(id);
    let Some(attr) = def.copy else {
        return;
    };
    // Only a condition that is true declares the type copy (ADR 0131).
    if q.copy_value(Composite::Struct(id)) != Some(true) {
        return;
    }
    for field in def.fields.iter() {
        let what = format!("the field `{}`", field.name);
        report(q, attr.span, &def.name, &what, field.span, field.ty);
    }
}

/// `report_copy_fields` for the enum `id`, whose variants are set.
pub fn report_enum_copy_fields(q: &mut Queries, id: EnumId) {
    let def = q.enum_def(id);
    let Some(attr) = def.copy else {
        return;
    };
    if q.copy_value(Composite::Enum(id)) != Some(true) {
        return;
    }
    let attr = attr.span;
    for variant in def.variants.iter() {
        let many = variant.payload.len() > 1;
        for (index, payload) in variant.payload.iter().enumerate() {
            let value = if many {
                format!("payload value {} of", index + 1)
            } else {
                "the payload value of".to_owned()
            };
            let what = format!("{value} `{}::{}`", def.name, variant.name);
            let span = payload.span.unwrap_or(attr);
            report(q, attr, &def.name, &what, span, payload.ty);
        }
    }
}

/// `ty::copy-field-not-copy` for the field or payload value `what`, at
/// `span`, of the type `declared` of `name`, if `ty` is not copy.
fn report(q: &mut Queries, attr: Span, name: &str, what: &str, span: Span, declared: Ty) {
    let ty = q.normalize(declared);
    if is_copy(q, ty) {
        return;
    }
    let help = copy_help(q, ty, &format!("remove `#[copy]` from `{name}` (ADR 0096)"));
    q.diags.push(
        Diagnostic::error(
            "ty::copy-field-not-copy",
            format!("`{name}` is `#[copy]`, but {what} is not copy"),
        )
        .label(attr, "declared copy here")
        .label(span, format!("`{ty}` is not copy"))
        .help(help),
    );
}
