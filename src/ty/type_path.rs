//! Paths through type values (ADR 0130): `A::f(..)`, `A::V`, `A::V(..)` and
//! `A { .. }`, where `A` is a constant or a `comptime` parameter of type
//! `type`. What the path names is found here, in each instance, since the
//! type is known only once its value is computed; an error has the code it
//! has for a declared type named directly.

use crate::diag::Diagnostic;
use crate::hir::{Expr, Fn, Ty, literal};
use crate::span::Span;

use super::{Checker, unknown_variant};

/// A path `A::name` through a type value: `A`, the type it is computed to be,
/// and where it is written, and the last name.
pub(super) struct Through<'a> {
    pub(super) ty: Ty,
    pub(super) ty_span: Span,
    pub(super) name: &'a str,
    pub(super) name_span: Span,
}

impl Checker<'_, '_> {
    /// `A::name(args)`, or `A::name` when `args` is `None`: the function
    /// `name` of the type `ty`, which `A` is, called as any function is, or
    /// the variant `name` of the enum it is, checked as `E::V` is. A call and a
    /// variant never share a name (ADR 0113).
    pub(super) fn type_path(
        &mut self,
        f: &Fn,
        expr: &Expr,
        path: Through<'_>,
        args: Option<&[Expr]>,
    ) -> Ty {
        let Through {
            ty,
            ty_span,
            name,
            name_span,
        } = path;
        let hir = self.hir;
        let ty = self.norm(ty);
        if ty == Ty::Error || self.q.is_erroneous(ty) {
            self.unchecked_args(f, args.unwrap_or_default());
            return Ty::Error;
        }
        if let Ty::Enum(e) = ty {
            let def = self.q.enum_def(e.id);
            if let Some(index) = def.variants.iter().position(|v| v.name == name) {
                self.reachable_variant(f, e.id, &format!("{ty}::{name}"), name_span, false);
                self.q.tables[self.instance]
                    .variants
                    .insert(expr.id, (e.id, index as u32));
                return self.variant(f, expr, e.id, index as u32, args);
            }
        }
        let found = self
            .q
            .type_fns(ty, f.module)
            .and_then(|t| (t.fns.iter().copied()).find(|&id| hir.fn_(id).name == name));
        let Some(callee) = found else {
            let diag = match args {
                Some(_) => self.unknown_function(ty, ty_span, name, name_span),
                None => self.unknown_path_variant(f, ty, ty_span, name, name_span, false),
            };
            self.q.diags.push(diag);
            self.unchecked_args(f, args.unwrap_or_default());
            return Ty::Error;
        };
        let Some(args) = args else {
            // A function is no value: it is called.
            let diag = self.unknown_path_variant(f, ty, ty_span, name, name_span, true);
            self.q.diags.push(diag);
            return Ty::Error;
        };
        let target = hir.fn_(callee);
        if !self.q.fn_visible(target, ty, f.module) {
            self.private_method(target, ty, name_span, f.module);
            self.unchecked_args(f, args);
            return Ty::Error;
        }
        self.q.tables[self.instance].methods.insert(expr.id, callee);
        self.comptime_call(f, expr, target);
        if target.is_generic() {
            // A function of a made type takes its type's arguments first, which
            // the type gives (ADR 0130).
            let Some(type_args) = self.callee_type_args(target, Some(ty)) else {
                self.unchecked_args(f, args);
                return Ty::Error;
            };
            return self.generic_call(f, expr, callee, 0, type_args, args);
        }
        self.call_args(f, expr, target, 0, args);
        self.norm(target.ret)
    }

    /// `ty::unknown-method` for the call `A::name(..)`, where `ty` is `A`,
    /// written at `ty_span`, and has no function `name`, nor, for an enum, a
    /// variant of that name.
    fn unknown_function(&self, ty: Ty, ty_span: Span, name: &str, name_span: Span) -> Diagnostic {
        let enum_ = matches!(ty, Ty::Enum(_));
        let what = if enum_ {
            "function or variant"
        } else {
            "function"
        };
        let diag = Diagnostic::error(
            "ty::unknown-method",
            format!("`{ty}` has no {what} `{name}`"),
        )
        .label(name_span, format!("no such {what}"))
        .label(ty_span, format!("`{ty}`, named here"));
        let (functions, variants) = self.names_of(ty);
        let help = if self.has_field(ty, name) {
            format!(
                "`{name}` is a field of `{ty}`, not a function, and a field is not called; read it as `x.{name}` (ADR 0114)"
            )
        } else if self.type_fns_exist(ty) {
            let mut listed = Vec::new();
            if !functions.is_empty() {
                listed.push(format!("its functions are {}", functions.join(", ")));
            }
            if !variants.is_empty() {
                listed.push(format!("its variants are {}", variants.join(", ")));
            }
            if listed.is_empty() {
                format!("`{ty}` has no functions")
            } else {
                listed.join("; ")
            }
        } else {
            "only a struct, a bit-field struct, an enum or a peripheral type has functions, declared in an `impl` block or written in a made type (ADR 0113, 0130)".to_owned()
        };
        diag.help(help)
    }

    /// `ty::unknown-variant` for `A::name`, where `ty` is `A`, written at
    /// `ty_span`, and has no variant `name`; `function` when it has a function
    /// of that name, which is not a value.
    fn unknown_path_variant(
        &mut self,
        f: &Fn,
        ty: Ty,
        ty_span: Span,
        name: &str,
        name_span: Span,
        function: bool,
    ) -> Diagnostic {
        if !function && let Ty::Enum(e) = ty {
            return unknown_variant(self.q.enum_def(e.id), name, name_span, f.module)
                .label(ty_span, format!("`{ty}`, named here"));
        }
        let diag = Diagnostic::error(
            "ty::unknown-variant",
            format!("`{ty}` has no variant `{name}`"),
        )
        .label(name_span, "unknown variant")
        .label(ty_span, format!("`{ty}`, named here"));
        diag.help(if function {
            format!(
                "`{name}` is a function of `{ty}`, which is not a value: call it, `A::{name}(...)` (ADR 0130)"
            )
        } else {
            format!("`{ty}` is not an enum, so it has no variants (ADR 0130)")
        })
    }

    /// Whether `ty` is a type that can have functions.
    fn type_fns_exist(&self, ty: Ty) -> bool {
        self.q.type_fns(ty, crate::hir::ModuleId::ROOT).is_some()
    }

    /// The names of the functions and of the variants of `ty`, each once,
    /// written "`a`".
    fn names_of(&self, ty: Ty) -> (Vec<String>, Vec<String>) {
        let hir = self.hir;
        let mut functions: Vec<String> = Vec::new();
        if let Some(type_fns) = self.q.type_fns(ty, crate::hir::ModuleId::ROOT) {
            for &id in type_fns.fns {
                let listed = format!("`{}`", hir.fn_(id).name);
                if !functions.contains(&listed) {
                    functions.push(listed);
                }
            }
        }
        let mut variants: Vec<String> = Vec::new();
        if let Ty::Enum(e) = ty {
            for variant in self.q.enum_def(e.id).variants.iter() {
                let listed = format!("`{}`", variant.name);
                if !variants.contains(&listed) {
                    variants.push(listed);
                }
            }
        }
        (functions, variants)
    }

    /// `A { field: value, .. }`: a literal of the struct `ty`, which `A` is,
    /// checked as the literal of a declared struct is (ADR 0021, 0050), with
    /// the codes it has (ADR 0130). `ty::not-a-struct` if `ty` is no struct.
    pub(super) fn type_lit(
        &mut self,
        f: &Fn,
        expr: &Expr,
        ty: Ty,
        ty_span: Span,
        fields: &[(String, Span, Expr)],
        rest: Option<Span>,
    ) -> Ty {
        let ty = self.norm(ty);
        let s = match ty {
            Ty::Struct(s) => s,
            Ty::Error => {
                self.unchecked_fields(f, fields);
                return Ty::Error;
            }
            _ if self.q.is_erroneous(ty) => {
                self.unchecked_fields(f, fields);
                return Ty::Error;
            }
            other => {
                self.not_a_struct(other, ty_span);
                self.unchecked_fields(f, fields);
                return Ty::Error;
            }
        };
        let def = self.q.struct_def(s.id);
        let name = s.name;
        // Each value is checked against the type of its field, if it names one.
        let indices: Vec<Option<usize>> = fields
            .iter()
            .map(|(field, _, _)| def.fields.iter().position(|d| d.name == *field))
            .collect();
        for ((_, _, value), index) in fields.iter().zip(&indices) {
            let want = match index {
                Some(index) => self.norm(def.fields[*index].ty),
                None => Ty::Error,
            };
            self.check(f, value, Some(want));
        }
        let mut given: Vec<Option<Span>> = vec![None; def.fields.len()];
        for ((field, span, _), index) in fields.iter().zip(&indices) {
            match index {
                None => {
                    self.q
                        .diags
                        .push(literal::unknown_field(name, field, *span, def.name_span))
                }
                Some(i) => match given[*i] {
                    Some(first) => self
                        .q
                        .diags
                        .push(literal::duplicate_field(field, *span, first)),
                    None => given[*i] = Some(*span),
                },
            }
        }
        if let Some(rest) = rest {
            self.q.diags.push(literal::no_defaults(name, rest));
        }
        // A field declared twice was reported; only its first counts.
        let first = |i: usize| def.fields[..i].iter().all(|e| e.name != def.fields[i].name);
        // Without `..`, a literal gives every field (ADR 0021), so where a
        // field is not visible it cannot be written, whether the literal gives
        // it or not (ADR 0050); what it misses is not reported then.
        let hidden: Vec<literal::PrivateField> = (0..def.fields.len())
            .filter(|&i| first(i) && !self.hir.field_visible(def, i, f.module))
            .map(|i| literal::PrivateField {
                name: &def.fields[i].name,
                declared: def.fields[i].span,
                given: given[i],
                public: def.fields[i].vis == crate::hir::Visibility::Pub,
            })
            .collect();
        if !hidden.is_empty() {
            let module = self.hir.module(def.module).describe();
            self.q.diags.push(literal::private_fields(
                name, &module, expr.span, &hidden, false, rest,
            ));
            return Ty::Struct(s);
        }
        let missing: Vec<String> = (0..def.fields.len())
            .filter(|&i| given[i].is_none() && first(i))
            .map(|i| format!("`{}`", def.fields[i].name))
            .collect();
        if !missing.is_empty() && rest.is_none() {
            self.q
                .diags
                .push(literal::missing_fields(name, &missing, expr.span));
        }
        if indices.iter().all(Option::is_some) {
            let indices = indices.iter().flatten().map(|&i| i as u32).collect();
            self.q.tables[self.instance]
                .literal_fields
                .insert(expr.id, indices);
        }
        Ty::Struct(s)
    }

    /// Checks the values of a literal that builds nothing against `{error}`,
    /// which keeps them quiet.
    fn unchecked_fields(&mut self, f: &Fn, fields: &[(String, Span, Expr)]) {
        for (_, _, value) in fields {
            self.check(f, value, Some(Ty::Error));
        }
    }

    /// `ty::not-a-struct`: the literal `A { .. }` names `A`, written at
    /// `ty_span`, which is `ty`, no struct.
    fn not_a_struct(&mut self, ty: Ty, ty_span: Span) {
        let (what, help) = match ty {
            Ty::Enum(_) => (
                Some("an enum"),
                "the values of an enum are its variants, written `A::V` or `A::V(...)` (ADR 0130)",
            ),
            Ty::BitStruct(_) => (
                Some("a bit-field struct"),
                "a literal of a bit-field struct is written with its own name, not through a constant or a `comptime` parameter (ADR 0059, 0130)",
            ),
            _ => (
                None,
                "only a struct has a literal `A { .. }` (ADR 0021, 0130)",
            ),
        };
        let label = match what {
            Some(what) => format!("`{ty}`, which is {what}, not a struct"),
            None => format!("`{ty}`, which is not a struct"),
        };
        self.q.diags.push(
            Diagnostic::error("ty::not-a-struct", format!("`{ty}` is not a struct"))
                .label(ty_span, label)
                .help(help),
        );
    }
}
