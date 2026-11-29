//! The layout of any type, the report of a type that contains itself, and
//! which types and instances have a part with no layout (ADR 0048). The
//! layouts of structs and enums themselves are in `composite`.

use crate::diag::Diagnostic;
use crate::hir::{self, Expr, ExprKind};
use crate::layout::{self, Composite, Layout};
use crate::ty;

use super::{InstanceId, LayoutVisit, PeripheralFailures, Queries, State};

impl Queries<'_> {
    /// The layout of `ty`, or `None` if it is larger than the target can
    /// hold. A struct or an enum with payloads without a layout, already
    /// reported, counts as empty.
    pub fn layout_of(&mut self, ty: hir::Ty) -> Option<Layout> {
        let ty = self.normalize(ty);
        let empty = Layout { size: 0, align: 1 };
        layout::of(ty, &mut |composite| {
            Some(self.composite_layout(composite).unwrap_or(empty))
        })
    }

    /// Whether `ty` contains a struct with `#[align(N)]`, among the structs
    /// and enums with payloads already laid out.
    pub(super) fn over_aligned(&self, ty: hir::Ty) -> bool {
        match ty {
            hir::Ty::Struct(s) => matches!(
                &self.layouts[s.id.0 as usize],
                State::Done(Some(layout)) if layout.over_aligned
            ),
            hir::Ty::Enum(e) if e.payloads => matches!(
                &self.enum_layouts[e.id.0 as usize],
                State::Done(Some(layout)) if layout.over_aligned
            ),
            hir::Ty::Array(elem, _) => self.over_aligned(*elem),
            _ => false,
        }
    }

    /// Structs and enums with payloads found while laying themselves out
    /// contain each other by value; the first is the one found again. The
    /// cycle is shown from the first of them that is declared, which it is
    /// labelled at: an `Option(T)` or `Result(T, E)` is declared nowhere,
    /// and a cycle always goes through a struct or enum that is, its type
    /// arguments alone being finite (ADR 0045).
    pub(super) fn report_containment_cycle(&mut self, cycle: &[Composite]) {
        let name = |composite: &Composite| match *composite {
            Composite::Struct(id) => (
                self.struct_def(id).name.as_str(),
                Some(self.struct_def(id).name_span),
            ),
            Composite::Enum(id) => {
                let def = self.enum_def(id);
                (def.name.as_str(), def.name_span)
            }
        };
        let start = cycle
            .iter()
            .position(|composite| name(composite).1.is_some())
            .expect("a cycle goes through a declared struct or enum");
        let cycle = [&cycle[start..], &cycle[..start]].concat();
        let (first, first_span) = name(&cycle[0]);
        let first_span = first_span.expect("the cycle starts at a declared type");
        let message = if cycle.len() == 1 {
            format!("`{first}` contains itself")
        } else {
            let mut path: Vec<&str> = cycle.iter().map(|c| name(c).0).collect();
            path.push(first);
            let what = if cycle.iter().all(|c| matches!(c, Composite::Struct(_))) {
                "structs"
            } else {
                "types"
            };
            format!("these {what} contain each other: {}", path.join(" -> "))
        };
        let adrs = if cycle.iter().any(|c| name(c).1.is_none()) {
            "ADR 0021, 0039, 0045"
        } else if cycle.iter().any(|c| matches!(c, Composite::Enum(_))) {
            "ADR 0021, 0039"
        } else {
            "ADR 0021"
        };
        let mut diag = Diagnostic::error("ty::infinite-size", message)
            .label(first_span, "would have infinite size")
            .help(format!(
                "contain a pointer instead, such as `*mut {first}` ({adrs})"
            ));
        for other in &cycle[1..] {
            if let Some(span) = name(other).1 {
                diag = diag.label(span, "part of the cycle");
            }
        }
        // A cycle through a struct or an enum a function made is found in the
        // instance that made it (ADR 0126, 0129).
        let made = cycle.iter().find(|c| match **c {
            Composite::Struct(id) => self.made_index(id).is_some(),
            Composite::Enum(id) => self.made_enum_index(id).is_some(),
        });
        if let Some(&composite) = made {
            diag = self.in_made_instance(diag, composite);
        }
        self.diags.push(diag);
    }

    /// Whether lowering instance `id` needs the layout of a struct that has
    /// none, or of a type that failed, both reported where they failed, or
    /// names an erroneous peripheral (ADR 0058), or a reference where none may
    /// be (ADR 0105). Like a body that does not
    /// type check, it is then left out without a new diagnostic.
    pub(super) fn needs_missing_layout(&mut self, id: InstanceId) -> bool {
        let f = self.hir.fn_(self.instance_fn(id));
        // A reference held by a constant or a static is reported at its type
        // (ADR 0105). The type of a function's result is not one at its top
        // (ADR 0118); below it, `lacks_layout` finds it.
        let held = f.comptime.is_some() && matches!(f.ret, hir::Ty::Ref(_));
        // Of the code that was checked, the one that is lowered (ADR 0143).
        let taken = self.tables[id].taken();
        let locals: Vec<&hir::Local> = (f.checked_locals(taken).into_iter())
            .map(|(_, local)| local)
            .collect();
        let mut exprs = Vec::new();
        if let Some(body) = &f.body {
            body.walk_checked(taken, &mut |e| exprs.push(e));
        }
        self.code_needs_missing_layout(id, vec![f.ret], held, &locals, &exprs)
    }

    /// `needs_missing_layout` for `expr`, a part of instance `id` that is
    /// built and evaluated alone: of the variables, it looks at those that
    /// `expr` declares, and at no other (ADR 0143).
    pub(super) fn expr_needs_missing_layout(&mut self, id: InstanceId, expr: &Expr) -> bool {
        let f = self.hir.fn_(self.instance_fn(id));
        let taken = self.tables[id].taken();
        let declared = expr.checked_declared_locals(taken);
        let locals: Vec<&hir::Local> = (f.locals.iter().enumerate())
            .filter(|&(index, _)| declared.contains(&hir::LocalId(index as u32)))
            .map(|(_, local)| local)
            .collect();
        let mut exprs = Vec::new();
        expr.walk_checked(taken, &mut |e| exprs.push(e));
        self.code_needs_missing_layout(id, Vec::new(), false, &locals, &exprs)
    }

    /// Whether lowering code of instance `id`, which has the variables
    /// `locals` and the expressions `exprs`, and needs the types `types`
    /// besides theirs, needs what `needs_missing_layout` lists;
    /// `references` says that it has a reference where none may be already.
    fn code_needs_missing_layout(
        &mut self,
        id: InstanceId,
        mut types: Vec<hir::Ty>,
        mut references: bool,
        locals: &[&hir::Local],
        exprs: &[&Expr],
    ) -> bool {
        // A reference bound `mut` or asked the layout of is reported at its
        // type (ADR 0105): MIR holds none (rules R1, R5).
        for local in locals {
            references |= local.mutable && matches!(local.ty, hir::Ty::Ref(_));
            types.push(local.ty);
        }
        let mut peripherals = Vec::new();
        for e in exprs {
            types.push(self.tables[id].expr_ty(e.id));
            match &e.kind {
                ExprKind::SizeOf(ty) | ExprKind::AlignOf(ty) | ExprKind::OffsetOf(ty, _, _) => {
                    references |= matches!(ty, hir::Ty::Ref(_));
                    types.push(*ty);
                }
                ExprKind::Peripheral(id) => peripherals.push(*id),
                _ => {}
            }
        }
        let mut seen = Vec::new();
        references
            || types
                .into_iter()
                .any(|ty| self.lacks_layout(ty, &mut seen, PeripheralFailures::All))
            || (peripherals.into_iter()).any(|id| self.peripheral_erroneous(id))
    }

    /// Whether `ty` needs a struct or an enum with payloads without a
    /// layout, or a type that failed, as a payload of type `!` is
    /// (ADR 0034, 0039), or reaches a peripheral type or a bit-field struct
    /// that reaches a failed value (ADR 0058, 0059): all reported, so its
    /// uses report nothing more.
    pub fn is_erroneous(&mut self, ty: hir::Ty) -> bool {
        self.lacks_layout(ty, &mut Vec::new(), PeripheralFailures::All)
    }

    /// Whether the MIR type of `ty` needs a struct or an enum with payloads
    /// without a layout, or a type that failed, or a reference below its top
    /// (a part is looked at as such); the types in `seen` were
    /// looked at already. The types of fields and payload values are not
    /// normalized, so an array length that failed is found here: `ty` is
    /// in error wherever `normalize` would make it `{error}`. So is a
    /// struct whose `#[align(N)]` failed (ADR 0048), a peripheral type
    /// that `peripherals` counts (ADR 0058), and a bit-field struct that
    /// reaches a failed value (ADR 0059).
    pub(super) fn lacks_layout(
        &mut self,
        ty: hir::Ty,
        seen: &mut Vec<Composite>,
        peripherals: PeripheralFailures,
    ) -> bool {
        // The types still to look at, the next one on top: a struct holding a
        // struct holding a struct is walked from this list, not by one call
        // of Rust for each (ADR 0129). Each type's parts are pushed in
        // reverse, so that they are looked at in order, as a call for each
        // would, and the walk ends at the first that lacks a layout.
        let mut todo = vec![LayoutVisit::Whole(ty)];
        while let Some(next) = todo.pop() {
            let found = match next {
                LayoutVisit::Whole(ty) => self.lacks_layout_of(ty, seen, peripherals, &mut todo),
                // A reference there was reported where it is written or made,
                // and MIR has none (ADR 0105, 0107, rule R1).
                LayoutVisit::Part(ty) => {
                    matches!(ty, hir::Ty::Ref(_))
                        || self.lacks_layout_of(ty, seen, peripherals, &mut todo)
                }
                LayoutVisit::Elements(ty) => match ty {
                    hir::Ty::Array(_, len) => {
                        self.array_len(len).is_none() || ty::has_linear_elements(self, ty)
                    }
                    _ => ty::has_linear_elements(self, ty),
                },
            };
            if found {
                return true;
            }
        }
        false
    }

    /// `lacks_layout` for one type: whether it lacks a layout itself, and
    /// the parts it needs looked at after it, pushed on `todo`.
    fn lacks_layout_of(
        &mut self,
        ty: hir::Ty,
        seen: &mut Vec<Composite>,
        peripherals: PeripheralFailures,
        todo: &mut Vec<LayoutVisit>,
    ) -> bool {
        match ty {
            hir::Ty::Ptr(ptr) => todo.push(LayoutVisit::Part(*ptr.pointee)),
            hir::Ty::Ref(r) => todo.push(LayoutVisit::Part(*r.referent)),
            // A struct or enum lays out a field whose length failed as
            // empty, keeping its own layout (see `layout::of`), so a
            // length is checked wherever it is reached, behind pointers
            // too. The element comes first, then the length.
            hir::Ty::Array(elem, _) | hir::Ty::Slice(elem) => {
                todo.push(LayoutVisit::Elements(ty));
                todo.push(LayoutVisit::Part(*elem));
            }
            hir::Ty::Struct(s) => {
                if seen.contains(&Composite::Struct(s.id)) {
                    return false;
                }
                seen.push(Composite::Struct(s.id));
                // Its own `#[align(N)]` failed: it keeps a layout, like a
                // struct with a field whose length failed.
                match self.struct_layout(s.id) {
                    None => return true,
                    Some(layout) if layout.align_failed => return true,
                    Some(_) => {}
                }
                let def = self.struct_def(s.id);
                // A condition of `#[copy]` that failed is a failed value
                // (ADR 0048, 0131); one that `ty::copy-field-not-copy`
                // rejected would make MIR mark the type copy with a part that
                // is not.
                let fields = def.fields.iter().map(|field| field.ty).collect();
                let Some(copy) = self.copy_value(Composite::Struct(s.id)) else {
                    return true;
                };
                if ty::copy_declaration_fails(self, copy, fields) {
                    return true;
                }
                (def.fields.iter().rev()).for_each(|field| todo.push(LayoutVisit::Part(field.ty)));
            }
            hir::Ty::Enum(e) if e.payloads => {
                if seen.contains(&Composite::Enum(e.id)) {
                    return false;
                }
                seen.push(Composite::Enum(e.id));
                if self.enum_layout(e.id).is_none() {
                    return true;
                }
                let def = self.enum_def(e.id);
                let values: Vec<hir::Ty> = (def.variants.iter())
                    .flat_map(|variant| &variant.payload)
                    .map(|value| value.ty)
                    .collect();
                // As for a struct: a `#[copy]` that was rejected. The
                // condition of `Option` and `Result` reports nothing and
                // fails only when one of their arguments' failed, which the
                // walk of the payloads below finds in that argument (ADR
                // 0131, 0139); it is not evaluated for it.
                let copy = if self.builtin_enum(e.id).is_some() {
                    false
                } else {
                    let Some(copy) = self.copy_value(Composite::Enum(e.id)) else {
                        return true;
                    };
                    copy
                };
                if ty::copy_declaration_fails(self, copy, values.clone()) {
                    return true;
                }
                (values.into_iter().rev()).for_each(|value| todo.push(LayoutVisit::Part(value)));
            }
            hir::Ty::Applied(_) | hir::Ty::Computed(_) => {
                let ty = self.normalize(ty);
                todo.push(LayoutVisit::Whole(ty));
            }
            hir::Ty::Peripheral(p) => {
                return match peripherals {
                    PeripheralFailures::All => self.peripheral_type_failed(p.id),
                    PeripheralFailures::Explained => self.peripheral_explained(p.id),
                    PeripheralFailures::Ignored => false,
                };
            }
            hir::Ty::BitStruct(s) => return self.bit_struct_failed(s.id),
            // Reported, such as a field of type `!` (ADR 0034).
            hir::Ty::Error => return true,
            _ => {}
        }
        false
    }
}
