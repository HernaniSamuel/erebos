//! Values computed at compile time: constants, statics, `comptime`
//! expressions and arguments, array lengths, the discriminants of enums
//! and alignments.

use crate::analysis;
use crate::diag::Diagnostic;
use crate::eval::{self, ConstValue, Origin};
use crate::hir::{self, ArrayLen, ConstId, EnumId, FnId, StaticId, VariantValue};
use crate::layout::{MAX_ALIGN, MAX_SIZE};
use crate::mir;
use crate::span::Span;
use crate::target;
use std::rc::Rc;

use super::needs::Need;
use super::{
    EnumMaker, InstanceArg, InstanceId, Item, Queries, State, TYPE_BYTES, describe, variant_name,
};

impl Queries<'_> {
    /// The value of a constant (ADR 0029), computed once.
    pub fn const_value(&mut self, id: ConstId) -> Option<ConstValue> {
        self.needs.need(Need::Item(Item::Const(id)));
        match &self.consts[id.0 as usize] {
            State::Done(value) => return value.clone(),
            State::InProgress | State::NotStarted => {}
        }
        let hir = self.hir;
        let def = hir.const_(id);
        let what = format!("the constant `{}`", def.path);
        if !self.start(Item::Const(id), def.name_span, what.clone()) {
            return None;
        }
        self.consts[id.0 as usize] = State::InProgress;
        let value = self.mir_body(def.init).and_then(|body| {
            let origin = Origin {
                what,
                span: def.name_span,
                found_in: None,
            };
            eval::evaluate(self, body, origin)
        });
        self.finish(Item::Const(id));
        self.consts[id.0 as usize] = State::Done(value.clone());
        value
    }

    /// The value of a variant (ADR 0035), computed once, as the bits of the
    /// enum's integer type.
    pub fn discriminant(&mut self, id: EnumId, index: u32) -> Option<u64> {
        // The variants of an enum that a function made are there once its
        // members are computed (ADR 0129).
        if !self.enum_members(id) {
            return None;
        }
        let def = self.enum_def(id);
        let variant = &def.variants[index as usize];
        let body = match variant.value {
            VariantValue::Known(value) => return Some(value),
            VariantValue::Comptime(body) => body,
        };
        let slot = (id.0 as usize, index as usize);
        self.needs.need(Need::Item(Item::Discriminant(id, index)));
        if let State::Done(value) = self.discriminants[slot.0][slot.1] {
            return value;
        }
        let span = variant
            .span
            .expect("a variant computed at compile time is declared");
        let what = variant_name(def, index);
        if !self.start(Item::Discriminant(id, index), span, what.clone()) {
            return None;
        }
        self.discriminants[slot.0][slot.1] = State::InProgress;
        // The body of a variant of a made enum is part of the function that
        // makes it, in the instance that made the type (ADR 0129).
        let body = match self.made_enum_index(id) {
            None => self.mir_body(body),
            Some(made) => {
                let args = match self.made_enums[made].maker {
                    EnumMaker::Instance(instance) => self.instance_def(instance).args.clone(),
                    EnumMaker::Core(..) => Vec::new(),
                };
                self.with_args(args, |q| {
                    let key = q.body_key(body)?;
                    q.mir_instance(key)
                })
            }
        };
        let value = body.and_then(|body| {
            let origin = Origin {
                what,
                span,
                found_in: None,
            };
            eval::evaluate(self, body, origin)
        });
        self.finish(Item::Discriminant(id, index));
        let value = value.map(|value| value.int(def.ty.int.bytes() as usize));
        self.discriminants[slot.0][slot.1] = State::Done(value);
        // The MIR type of the enum stores the value once it is known
        // (ADR 0104); it may not exist yet, and then takes it when it does.
        if let (Some(value), Some(e)) = (value, self.mir_enums[id.0 as usize]) {
            e.def().set_value(index, value);
        }
        value
    }

    /// The value of a variant if it is known without evaluating anything: a
    /// literal or implicit one, or one already computed.
    pub(super) fn known_discriminant(&self, id: EnumId, index: u32) -> Option<u64> {
        let variant = self.enum_def(id).variants.get(index as usize)?;
        match variant.value {
            VariantValue::Known(value) => Some(value),
            VariantValue::Comptime(_) => {
                match self.discriminants.get(id.0 as usize)?.get(index as usize)? {
                    State::Done(value) => *value,
                    State::InProgress | State::NotStarted => None,
                }
            }
        }
    }

    /// Computes the value of every variant of an enum, once, and reports
    /// two variants with one value (ADR 0035). Returns whether every value
    /// was computed and none repeats: an enum with a value that failed or
    /// repeats was reported, and uses of it report nothing more.
    pub fn enum_ok(&mut self, id: EnumId) -> bool {
        let def = self.enum_def(id);
        // Its values are known, and differ (ADR 0045).
        if def.of_core() {
            return true;
        }
        self.needs.need(Need::EnumOk(id));
        if let Some(ok) = self.enums_ok[id.0 as usize] {
            return ok;
        }
        self.computing(Need::EnumOk(id), |q| q.compute_enum_ok(id))
    }

    /// `enum_ok` of an enum that has not been computed.
    fn compute_enum_ok(&mut self, id: EnumId) -> bool {
        let def = self.enum_def(id);
        // A made enum's variants are there once its members are computed; if
        // they cannot be, nothing is said here (ADR 0129).
        if !self.enum_members(id) {
            return false;
        }
        let mut ok = true;
        let mut seen: Vec<(u64, usize)> = Vec::new();
        for (index, variant) in def.variants.iter().enumerate() {
            let Some(value) = self.discriminant(id, index as u32) else {
                ok = false;
                continue;
            };
            match seen.iter().find(|(seen, _)| *seen == value) {
                Some(&(_, first)) => {
                    ok = false;
                    let first = &def.variants[first];
                    let shown = def.ty.int.display_bits(value);
                    let declared = "a declared enum's variants have spans";
                    self.diags.push(
                        Diagnostic::error(
                            "ty::duplicate-discriminant",
                            format!(
                                "`{0}::{1}` has the same value as `{0}::{2}`",
                                def.name, variant.name, first.name
                            ),
                        )
                        .label(variant.span.expect(declared), format!("is {shown}"))
                        .label(first.span.expect(declared), format!("is {shown} too"))
                        .help("each variant names a value of its own, so that a `match` can tell them apart (ADR 0035)"),
                    );
                }
                None => seen.push((value, index)),
            }
        }
        self.enums_ok[id.0 as usize] = Some(ok);
        ok
    }

    /// Whether a variant has a value (ADR 0138): none of its payload types,
    /// normalized, is `!` itself. One whose payload has a value of type `!`
    /// has none, since no expression of that type finishes. Type checking
    /// and MIR building ask this one question.
    pub fn variant_has_value(&mut self, id: EnumId, index: u32) -> bool {
        let def = self.enum_def(id);
        def.variants[index as usize].payload.iter().all(|value| {
            // Only a type computed at compile time may normalize to `!`.
            match value.ty {
                hir::Ty::Computed(_) => self.normalize(value.ty) != hir::Ty::Never,
                ty => ty != hir::Ty::Never,
            }
        })
    }

    /// The initial value of a static (ADR 0030), computed once. An `extern
    /// static` has none, and evaluation never asks for it: it refuses to
    /// read one first.
    pub fn static_value(&mut self, id: StaticId) -> Option<ConstValue> {
        let hir = self.hir;
        if hir.static_(id).init.is_some() {
            self.needs.need(Need::Item(Item::Static(id)));
        }
        match &self.statics[id.0 as usize] {
            State::Done(value) => return value.clone(),
            State::InProgress | State::NotStarted => {}
        }
        let hir = self.hir;
        let def = hir.static_(id);
        let init = def.init?;
        let what = format!("the static `{}`", def.path);
        if !self.start(Item::Static(id), def.name_span, what.clone()) {
            return None;
        }
        self.statics[id.0 as usize] = State::InProgress;
        let value = self.mir_body(init).and_then(|body| {
            let origin = Origin {
                what,
                span: def.name_span,
                found_in: None,
            };
            eval::evaluate(self, body, origin)
        });
        self.finish(Item::Static(id));
        self.statics[id.0 as usize] = State::Done(value.clone());
        value
    }

    /// The alignment of a static: its type's, raised by `#[align(N)]`,
    /// which does not change its size (ADR 0030). `None` if its type has no
    /// layout, reported once. An `#[align(N)]` in error, reported once,
    /// leaves its type's alignment: it is part of no type, so nothing else
    /// is affected (ADR 0048).
    pub fn static_align(&mut self, id: StaticId) -> Option<u64> {
        self.needs.need(Need::StaticAlign(id));
        if let Some(align) = self.static_aligns[id.0 as usize] {
            return align;
        }
        self.computing(Need::StaticAlign(id), |q| q.compute_static_align(id))
    }

    /// `static_align` of a static whose alignment has not been computed.
    fn compute_static_align(&mut self, id: StaticId) -> Option<u64> {
        let hir = self.hir;
        let def = hir.static_(id);
        let ty = self.normalize(def.ty);
        let align = match self.layout_of(ty) {
            None if ty == hir::Ty::Error => None,
            None => {
                self.diags.push(
                    Diagnostic::error("ty::too-large", format!("`{ty}` is too large"))
                        .label(def.ty_span, "does not fit in the address space")
                        .help(format!(
                            "objects are limited to {MAX_SIZE} bytes on this target"
                        )),
                );
                None
            }
            Some(layout) => Some(match def.align {
                Some((len, span)) => self
                    .array_len(len)
                    .and_then(|wanted| {
                        self.checked_align(wanted, span, layout.align, &format!("`{ty}`"))
                    })
                    .unwrap_or(layout.align),
                None => layout.align,
            }),
        };
        self.static_aligns[id.0 as usize] = Some(align);
        align
    }

    /// The alignment a function asks for with `#[align(N)]` (ADR 0087), or
    /// `None` if it has none, or if it is invalid, reported once. A function
    /// has no natural alignment in the language, so the rule of ADR 0022
    /// asks nothing more than a power of two up to `MAX_ALIGN`.
    pub fn fn_align(&mut self, id: FnId) -> Option<u64> {
        // Without the attribute there is nothing to compute, and no result.
        let (len, span) = self.hir.fn_(id).align?;
        self.needs.need(Need::FnAlign(id));
        if let Some(align) = self.fn_aligns[id.0 as usize] {
            return align;
        }
        self.computing(Need::FnAlign(id), |q| {
            let align = q
                .array_len(len)
                .and_then(|wanted| q.checked_align(wanted, span, 1, "a function"));
            q.fn_aligns[id.0 as usize] = Some(align);
            align
        })
    }

    /// The bytes a function declares with `#[stack(N)]` (ADR 0122), or `None`
    /// if it has none or the computation failed (reported once, by
    /// `array_len`). Any value is valid.
    pub fn fn_stack(&mut self, id: FnId) -> Option<u64> {
        let (len, _) = self.hir.fn_(id).stack?;
        self.array_len(len)
    }

    /// `#[align(N)]` with `N` computed as `wanted`, for something whose
    /// natural alignment is `natural` (ADR 0022, 0030): `N` if it is a
    /// power of two, at most `MAX_ALIGN` and not below `natural`, else
    /// `None`, reported.
    pub(super) fn checked_align(
        &mut self,
        wanted: u64,
        span: Span,
        natural: u64,
        subject: &str,
    ) -> Option<u64> {
        let problem = if !wanted.is_power_of_two() {
            "an alignment is a power of two".to_owned()
        } else if wanted > MAX_ALIGN {
            format!("alignments go up to {MAX_ALIGN}")
        } else if wanted < natural {
            format!("{subject} already needs alignment {natural}; `#[align]` only raises it")
        } else {
            return Some(wanted);
        };
        self.diags.push(
            Diagnostic::error("ty::invalid-align", format!("invalid alignment {wanted}"))
                .label(span, problem)
                .help(
                    "`#[align(N)]` takes a power of two not below the natural alignment (ADR 0022)",
                ),
        );
        None
    }

    /// Runs a `comptime { ... }` item.
    pub(super) fn comptime_block(&mut self, id: FnId) {
        let f = self.hir.fn_(id);
        let span = f.name_span;
        let what = "this `comptime` block".to_owned();
        // Nothing asks for a block, so it is never in progress already: it
        // is an item for what it needs (ADR 0141).
        if !self.start(Item::Block(id), span, what.clone()) {
            return;
        }
        if let Some(body) = self.mir_body(id) {
            let origin = Origin {
                what,
                span,
                found_in: None,
            };
            eval::evaluate(self, body, origin);
        }
        self.finish(Item::Block(id));
    }

    /// The value of `comptime expr` (ADR 0029), where `expr` is part of
    /// instance `instance`, which has a value of its own for it.
    pub fn comptime_value(&mut self, instance: InstanceId, expr: &hir::Expr) -> Option<ConstValue> {
        self.needs
            .need(Need::Item(Item::Comptime(instance, expr.id)));
        if let Some(State::Done(value)) = self.comptime.get(&(instance, expr.id)) {
            return value.clone();
        }
        let what = "this `comptime` expression".to_owned();
        if !self.start(Item::Comptime(instance, expr.id), expr.span, what.clone()) {
            return None;
        }
        self.comptime.insert((instance, expr.id), State::InProgress);
        let before = self.diags.len();
        // A body the analyses reject is not evaluated (ADR 0099).
        let body = self.in_instance(instance, |q| {
            mir::build_expr_body(q, instance, expr)
                .filter(|body| analysis::check_body(body, &mut q.diags))
        });
        let value = body.and_then(|body| {
            let origin = Origin {
                what,
                span: expr.span,
                found_in: self.requirement_symbol(instance),
            };
            eval::evaluate(self, Rc::new(body), origin)
        });
        self.annotate(before, instance);
        self.finish(Item::Comptime(instance, expr.id));
        self.comptime
            .insert((instance, expr.id), State::Done(value.clone()));
        value
    }

    /// `comptime_value` of `expr`, which type checking asks for while it
    /// still checks the body around it: the argument of a `comptime` parameter
    /// and the condition of an `if comptime`, whose own check passed. `None`
    /// too if what building it needs is missing, whose error is reported by
    /// the end of `check_all` if it was not yet.
    pub fn value_while_checking(
        &mut self,
        instance: InstanceId,
        expr: &hir::Expr,
    ) -> Option<ConstValue> {
        // The code around it is still being checked, so nothing has asked
        // what building it needs: a type that failed, or that a rule on a type
        // as written rejects, cannot be built.
        if self.in_instance(instance, |q| q.expr_needs_missing_layout(instance, expr)) {
            return None;
        }
        self.comptime_value(instance, expr)
    }

    /// The value of the argument `expr` of a `comptime` parameter of type
    /// `declared` in instance `instance` (ADR 0126), evaluated where the call
    /// is written; `None` if it failed, which was reported, if it was refused
    /// for the nesting of evaluations (ADR 0141), reported when nothing is left
    /// to check, so that no instance is made, if the type it gave could not
    /// have its members, which only the nesting of evaluations refuses
    /// (`force_members_in`), or if what building it needs is missing, whose
    /// error is reported by the end of `check_all` if it was not yet.
    pub fn comptime_argument(
        &mut self,
        instance: InstanceId,
        expr: &hir::Expr,
        declared: hir::Ty,
    ) -> Option<InstanceArg> {
        let value = self.value_while_checking(instance, expr)?;
        match declared {
            hir::Ty::Type => {
                let number = value.int(TYPE_BYTES);
                if !self.force_members_in(self.type_of_value(number)) {
                    return None;
                }
                Some(InstanceArg::Type(number))
            }
            hir::Ty::Bool => Some(InstanceArg::Bool(*value.bytes.first()? != 0)),
            hir::Ty::Int(int) => {
                let bits = value.int(int.bytes() as usize);
                let value = if int.is_signed() {
                    let shift = 64 - int.bits();
                    i128::from(((bits << shift) as i64) >> shift)
                } else {
                    i128::from(bits)
                };
                Some(InstanceArg::Int(value))
            }
            hir::Ty::Enum(e) if !e.payloads => {
                let bits = value.int(e.int.bytes() as usize);
                let variants = self.enum_def(e.id).variants.len();
                (0..variants)
                    .find(|&index| self.discriminant(e.id, index as u32) == Some(bits))
                    .map(|index| InstanceArg::Enum(e.id, index as u32))
            }
            _ => None,
        }
    }

    /// The value of an array length, repeat count, `#[align]` or `#[stack]`
    /// argument, or `None` if it failed (reported).
    pub fn array_len(&mut self, len: ArrayLen) -> Option<u64> {
        self.comptime_int(len, target::POINTER_BYTES)
    }

    /// The value of `len`, an integer of `bytes` bytes computed at compile
    /// time, or `None` if it failed (reported).
    pub(super) fn comptime_int(&mut self, len: ArrayLen, bytes: u64) -> Option<u64> {
        let id = match len {
            ArrayLen::Known(len) => return Some(len),
            ArrayLen::Comptime(id) => id,
        };
        // A length that is a `usize` parameter is its argument.
        if bytes == target::POINTER_BYTES
            && let Some(value) = self.length_parameter(id)
        {
            return Some(value);
        }
        // Outside the instance of a generic function a length that is part of
        // one has no value; nothing asks for it.
        let key = self.body_key(id)?;
        self.needs.need(Need::Item(Item::Value(key)));
        if let Some(value) = self.values.get(&key) {
            return *value;
        }
        let f = self.hir.fn_(id);
        let span = f.span;
        let what = describe(self, f);
        if !self.start(Item::Value(key), span, what.clone()) {
            return None;
        }
        let value = self.mir_instance(key).and_then(|body| {
            let origin = Origin {
                what,
                span,
                found_in: self.requirement_symbol(key),
            };
            eval::evaluate(self, body, origin)
        });
        self.finish(Item::Value(key));
        let value = value.map(|value| value.int(bytes as usize));
        self.values.insert(key, value);
        value
    }
}
