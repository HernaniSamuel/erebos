//! Type checking (ADR 0008): every type is written or fixed by the
//! construct, so this pass only checks; it never infers.
//!
//! Checking is bidirectional: an expression may receive the type expected
//! where it appears. That is how literals get their types (`let x: u8 = 1`)
//! and why `x + 1` works: the `1` is checked against the type of `x`.
//!
//! The result is a side table from [`ExprId`] to [`Ty`]; HIR plus this table
//! is the "typed HIR" that MIR building consumes. Functions are checked one
//! at a time, on demand (ADR 0028).

use std::collections::{HashMap, HashSet};

use crate::diag::Diagnostic;
use crate::hir::{
    self, AccessMode, BinOp, BitStructId, BitStructTy, Block, EnumId, EnumTy, Expr, ExprId,
    ExprKind, Fn, FnId, FnKind, HandlerVector, Hir, IntTy, LocalId, ModuleId, NeverPosition,
    PatternId, PeripheralTypeId, Ptr, Ref, StaticId, Stmt, TakenBranches, Ty, UnsizedPosition,
};
use crate::layout;
use crate::query::{InstanceId, Queries, ReportScope};
use crate::span::Span;

pub use asm::{AsmChecked, AsmPiece};
pub use copy::{
    copy_declaration_fails, copy_value, is_copy, report_copy_fields, report_enum_copy_fields,
    report_struct_copy_fields, suggest_copy,
};
pub use dump::dump;
pub use linear::{
    LinearArrays, has_linear_elements, is_linear, report_computed_arrays, report_linear_arrays,
    report_linear_statics,
};
use place::{Unmovable, is_place};
use reference::is_reference;
pub use reference::report_reference_types;
use type_path::Through;
pub use type_query::type_query;
pub use types::{
    MAX_TYPE_DEPTH, MAX_TYPE_SIZE, MadeTypeFailure, made_type_failure, report_computed_uses,
    report_computed_uses_in, report_instance_computed_uses, report_member_branches,
    report_member_types, report_types_in_memory,
};
pub use unsafety::UnsafeBlocks;

mod asm;
mod branch;
mod compile_error;
mod copy;
mod dump;
mod expr;
mod generic;
mod linear;
mod method;
mod pattern;
mod place;
mod reference;
mod requirement;
mod type_path;
mod type_query;
mod types;
mod unsafety;
mod usefulness;

/// What type checking found out about the expressions of one instance
/// (ADR 0126): an expression of a function is typed once for each instance
/// of it, so each instance has its own tables.
#[derive(Default)]
pub struct Tables {
    /// The type of each expression checked; one not checked has none.
    expr_types: HashMap<ExprId, Ty>,
    /// The field index of each field access, or the register index of
    /// each register access (ADR 0058).
    fields: HashMap<ExprId, u32>,
    /// The field accesses that name a register array, a cluster or a cluster
    /// array, and the indexes into a register array or a cluster array
    /// (ADR 0064). MIR building finds them here: they step by the entry's
    /// step, not by the size of an element.
    entry_accesses: HashSet<ExprId>,
    /// The bases of a field, an index or a range in an index that are of a
    /// reference type, and are dereferenced there: `r.f` is `(*r).f`
    /// (ADR 0114). MIR building finds them here, and writes the `Deref`.
    derefed: HashSet<ExprId>,
    /// The function each method call `x.f(args)` calls (ADR 0114). Its
    /// receiver is made from `x` as that function's receiver says, and from
    /// `*x` when `x` is in `derefed`. A call `A::f(args)` through a type value
    /// has its function here too, with no receiver of its own (ADR 0130).
    methods: HashMap<ExprId, FnId>,
    /// The index of the field that each field written in a literal `A { .. }`
    /// through a type value gives, in the order written (ADR 0130).
    literal_fields: HashMap<ExprId, Vec<u32>>,
    /// The bit-field struct and the field index of each access to a bit
    /// field, read or written (ADR 0059).
    bit_fields: HashMap<ExprId, (BitStructId, u32)>,
    /// The slice type each pointer to an array is converted to, where it
    /// is (ADR 0031): unlike the other conversion (ADR 0024), it changes
    /// the representation.
    coercions: HashMap<ExprId, Ty>,
    /// The enum and variant index each `.V` names (ADR 0044).
    variants: HashMap<ExprId, (EnumId, u32)>,
    /// Likewise for each `.V` pattern.
    pattern_variants: HashMap<PatternId, (EnumId, u32)>,
    /// The template and the registers of each `asm` expression, checked
    /// (ADR 0079).
    asms: HashMap<ExprId, AsmChecked>,
    /// The instance each call of a generic function calls, by the call or
    /// method call expression (ADR 0126). A call of any other function is
    /// not here: it calls the function's own instance.
    call_instances: HashMap<ExprId, InstanceId>,
    /// The arguments of `comptime` parameters: values required at compile
    /// time, evaluated where the call is written (ADR 0126).
    comptime_args: HashSet<ExprId>,
    /// The branch each `if comptime` takes in this instance (ADR 0143). Every
    /// pass over its body with these tables, MIR building among them, walks
    /// the code that was checked, which these give.
    taken: TakenBranches,
}

impl Tables {
    /// The branches the instance takes, for the walks of the code that was
    /// checked.
    pub fn taken(&self) -> &TakenBranches {
        &self.taken
    }

    /// Records the value of the condition of the `if comptime` `id`, `None`
    /// for one that failed (`TakenBranches::record`).
    pub fn record_branch(&mut self, id: ExprId, condition: Option<bool>) {
        self.taken.record(id, condition);
    }

    /// The instance that the call `id` calls, if the function is generic.
    pub fn call_instance(&self, id: ExprId) -> Option<InstanceId> {
        self.call_instances.get(&id).copied()
    }

    /// Whether `id` is the argument of a `comptime` parameter.
    pub fn is_comptime_arg(&self, id: ExprId) -> bool {
        self.comptime_args.contains(&id)
    }

    /// The type of the expression `id`; `{error}` for one not checked.
    pub fn expr_ty(&self, id: ExprId) -> Ty {
        self.expr_types.get(&id).copied().unwrap_or(Ty::Error)
    }

    /// The index of the field that the field access `id` reads, or of the
    /// register it reaches when its base is of a peripheral type.
    pub fn field(&self, id: ExprId) -> u32 {
        self.fields[&id]
    }

    /// Whether `id` is a field access that names a register array, a cluster
    /// or a cluster array of a peripheral type, or an index into a register
    /// array or a cluster array (ADR 0064).
    pub fn is_entry_access(&self, id: ExprId) -> bool {
        self.entry_accesses.contains(&id)
    }

    /// Whether `id`, the base of a field, an index or a range in an index,
    /// is a reference that is dereferenced there (ADR 0114): its type is the
    /// reference's, and the place the base stands for is what it refers to.
    pub fn is_derefed(&self, id: ExprId) -> bool {
        self.derefed.contains(&id)
    }

    /// The function that the method call `id` calls (ADR 0114).
    pub fn method(&self, id: ExprId) -> FnId {
        self.methods[&id]
    }

    /// The function that the call `id` through a type value, `A::f(args)`,
    /// calls, if it names one and not a variant (ADR 0130).
    pub fn type_path_fn(&self, id: ExprId) -> Option<FnId> {
        self.methods.get(&id).copied()
    }

    /// The enum and the variant that the expression `id` through a type value,
    /// `A::V` or `A::V(args)`, names, if it names one (ADR 0130).
    pub fn type_path_variant(&self, id: ExprId) -> Option<(EnumId, u32)> {
        self.variants.get(&id).copied()
    }

    /// The index of the field that each field written in the literal `id`
    /// through a type value gives, in the order written (ADR 0130).
    pub fn literal_fields(&self, id: ExprId) -> &[u32] {
        self.literal_fields.get(&id).map_or(&[], Vec::as_slice)
    }

    /// The type of the place that the base `id` of a field, an index or a
    /// range in an index stands for: what a dereferenced reference refers
    /// to, or else the type of the expression.
    pub fn base_ty(&self, id: ExprId) -> Ty {
        match self.expr_ty(id) {
            Ty::Ref(r) if self.is_derefed(id) => *r.referent,
            ty => ty,
        }
    }

    /// The bit-field struct and the index of the field that the field
    /// access `id` reads or writes, if its base is of a bit-field struct
    /// type (ADR 0059).
    pub fn bit_field(&self, id: ExprId) -> Option<(BitStructId, u32)> {
        self.bit_fields.get(&id).copied()
    }

    /// The slice type that the value of `id`, a pointer to an array, is
    /// converted to, if it is (ADR 0031).
    pub fn coercion(&self, id: ExprId) -> Option<Ty> {
        self.coercions.get(&id).copied()
    }

    /// The enum and the index of the variant that the `.V` `id` names,
    /// resolved against its expected type (ADR 0044).
    pub fn variant(&self, id: ExprId) -> (EnumId, u32) {
        self.variants[&id]
    }

    /// The enum and the index of the variant that the `.V` pattern `id`
    /// names, resolved against the type of its position (ADR 0044).
    pub fn pattern_variant(&self, id: PatternId) -> (EnumId, u32) {
        self.pattern_variants[&id]
    }

    /// What type checking found out about the `asm` expression `id`.
    pub fn asm(&self, id: ExprId) -> &AsmChecked {
        &self.asms[&id]
    }
}

/// Reports, in the instance of the generic function `generic` being checked,
/// what lowering recorded over the types written in it (ADR 0126): the same
/// reports as for any function, made when an instance exists, since a generic
/// function never instantiated gets name resolution only.
pub fn report_instance_written_types(q: &mut Queries, generic: hir::FnId) {
    // A linear array fails nothing here: no body that has one is lowered.
    report_written_types(q, ReportScope::Within(generic));
}

/// Reports, in the signature being computed, what the rules on where a type
/// may be written find in `part` of the signature of `generic`: the type of a
/// `comptime` parameter, computed from the arguments before it (ADR 0136),
/// or a requirement (ADR 0149); in the types computed there and in those
/// written out. They are the reports an instance makes of every type it
/// writes, and both are judged by them before an instance exists, since one
/// is never made of a parameter or a requirement that breaks them. Returns
/// whether one of them is broken there, also by an array of linear elements
/// that is reported elsewhere.
pub fn report_signature_types(q: &mut Queries, generic: hir::FnId, part: Span) -> bool {
    let reach = ReportScope::InSignature(part);
    let before = q.diags.len();
    report_computed_uses_in(q, generic, reach);
    let linear = report_written_types(q, reach);
    linear || q.diags.len() > before
}

/// The reports that lowering records over written types, for `reach`.
/// Returns what `report_linear_arrays` does.
fn report_written_types(q: &mut Queries, reach: ReportScope) -> bool {
    report_never_in_memory(q, reach);
    report_types_in_memory(q, reach);
    report_unsized_types(q, reach);
    report_peripherals_by_value(q, reach);
    report_volatile_peripherals(q, reach);
    let linear = report_linear_arrays(q, reach);
    report_reference_types(q, reach);
    q.report_too_large_applications(reach);
    linear
}

/// Reports each `!` written where memory would have its type, which HIR
/// lowering made `{error}` (ADR 0034).
pub fn report_never_in_memory(q: &mut Queries, reach: ReportScope) {
    let hir = q.hir;
    for never in &hir.never_in_memory {
        if !q.reaches(never.span, reach) {
            continue;
        }
        let help = match never.position {
            NeverPosition::Static => NeverHelp::Static,
            NeverPosition::Register => NeverHelp::Register,
            NeverPosition::BitField => NeverHelp::BitField,
            _ => NeverHelp::Unit,
        };
        q.diags.push(never_in_memory(
            never.span,
            &memory_position(never.position),
            help,
        ));
    }
}

/// Reports each `[T]` written where a size is needed, which HIR lowering
/// made `{error}` (ADR 0031).
pub fn report_unsized_types(q: &mut Queries, reach: ReportScope) {
    let hir = q.hir;
    for found in &hir.unsized_types {
        if !q.reaches(found.span, reach) {
            continue;
        }
        let what = position(found.position);
        // A length that failed was reported; the type shows it as `_`.
        let ty = match q.normalize(found.ty) {
            Ty::Error => found.ty,
            ty => ty,
        };
        q.diags.push(
            unsized_ty(ty)
                .label(found.span, format!("`{ty}` as {what}"))
                .help("its length is known only at run time, so it exists only behind a pointer, as a slice: `*const [T]` or `*mut [T]` (ADR 0031)"),
        );
    }
}

/// Reports each peripheral type written where a value would have it, which
/// HIR lowering made `{error}` (ADR 0058).
pub fn report_peripherals_by_value(q: &mut Queries, reach: ReportScope) {
    let hir = q.hir;
    for found in &hir.peripherals_by_value {
        if !q.reaches(found.span, reach) {
            continue;
        }
        let ty = found.ty;
        q.diags.push(
            peripheral_by_value(ty)
                .label(found.span, format!("`{ty}` as {}", position(found.position)))
                .help(format!(
                    "a peripheral type describes a device's registers, reached one at a time from a peripheral or through a pointer, such as `*mut {ty}` (ADR 0058)"
                )),
        );
    }
}

/// Reports each pointer or reference to a peripheral type written `volatile`,
/// which HIR lowering made the pointer or reference without it (ADR 0058,
/// 0110).
pub fn report_volatile_peripherals(q: &mut Queries, reach: ReportScope) {
    let hir = q.hir;
    for found in &hir.volatile_peripherals {
        if !q.reaches(found.span, reach) {
            continue;
        }
        let (what, pointee, adr) = match found.ty {
            Ty::Ptr(ptr) => ("pointer", ptr.pointee, "ADR 0058"),
            Ty::Ref(r) => ("reference", r.referent, "ADR 0058, 0110"),
            _ => unreachable!("lowered as a pointer or a reference to a peripheral type"),
        };
        q.diags.push(
            Diagnostic::error(
                "ty::volatile-peripheral",
                format!("a {what} to the peripheral type `{pointee}` cannot be `volatile`"),
            )
            .label(found.span, "its accesses are volatile without the word")
            .help(format!(
                "accesses through a {what} to a peripheral type reach its registers, which are always accessed volatile: write `{}` ({adr})",
                found.ty
            )),
        );
    }
}

/// How diagnostics name a position where `[T]` would need a size, or a
/// peripheral type would be the type of a value.
fn position(position: UnsizedPosition) -> String {
    match position {
        UnsizedPosition::Memory(position) => memory_position(position),
        UnsizedPosition::Variable => "the type of a variable".to_owned(),
        UnsizedPosition::Parameter => "the type of a parameter".to_owned(),
        UnsizedPosition::Return => "a return type".to_owned(),
        UnsizedPosition::Cast => "the target of a cast".to_owned(),
    }
}

/// How diagnostics name a position of memory.
fn memory_position(position: NeverPosition) -> String {
    match position {
        NeverPosition::Pointee => "the pointee of a pointer".to_owned(),
        NeverPosition::Referent => "the referent of a reference".to_owned(),
        NeverPosition::SliceElement => "the element type of a slice".to_owned(),
        NeverPosition::Element => "an array element".to_owned(),
        NeverPosition::Field => "the type of a field".to_owned(),
        NeverPosition::Payload => "a payload type".to_owned(),
        NeverPosition::TypeArgument => "a type argument".to_owned(),
        NeverPosition::Static => "the type of a static".to_owned(),
        NeverPosition::Const => "the type of a constant".to_owned(),
        NeverPosition::Register => "the type of a register".to_owned(),
        NeverPosition::BitField => "the type of a bit field".to_owned(),
        NeverPosition::LayoutQuery(name) => format!("the operand of `{name}`"),
    }
}

/// `ty::unsized` for `ty`, a `[T]` (ADR 0031), without labels.
fn unsized_ty(ty: Ty) -> Diagnostic {
    Diagnostic::error(
        "ty::unsized",
        format!("`{ty}` has no size known at compile time"),
    )
}

/// `ty::unsized` for `place`, the `[T]` of type `ty` a slice points to or a
/// range of an array or a slice, `accessed` whole: it can only be indexed,
/// borrowed or passed to `&raw` (ADR 0031, 0108).
fn whole_slice(ty: Ty, place: &Expr, accessed: &str) -> Diagnostic {
    // A range is part of an array or of a slice (ADR 0108).
    let what = if matches!(place.kind, ExprKind::Subslice { .. }) {
        "part of an array or a slice"
    } else {
        "what a slice points to"
    };
    unsized_ty(ty)
        .label(place.span, format!("{what}, {accessed} whole"))
        .help("it can only be indexed, as in `(*s)[i]`, borrowed, as in `&*s`, or passed to `&raw`; its length, known only at run time, is `len(s)` (ADR 0031, 0108)")
}

/// `ty::peripheral-by-value` for `ty`, a peripheral type (ADR 0058),
/// without labels.
fn peripheral_by_value(ty: Ty) -> Diagnostic {
    Diagnostic::error(
        "ty::peripheral-by-value",
        format!("`{ty}` is a peripheral type, which no value has"),
    )
}

/// `ty::peripheral-by-value` for `place`, a peripheral or what a pointer to
/// the peripheral type `ty` points to, `accessed` whole: a device is reached
/// one register at a time (ADR 0058).
fn whole_peripheral(ty: Ty, place: Span, accessed: &str) -> Diagnostic {
    peripheral_by_value(ty)
        .label(place, format!("a device, {accessed} as a whole"))
        .help(format!(
            "its registers are read and written one at a time, as in `P.NAME` or `(*u).NAME`; a function is given the device as a `*mut {ty}`, such as `&raw mut P` (ADR 0058)"
        ))
}

/// What `ty::never-in-memory` suggests instead.
#[derive(Clone, Copy)]
enum NeverHelp {
    Unit,
    /// A static's address must be a real one.
    Static,
    /// A register holds an integer of its width (ADR 0058).
    Register,
    /// A bit field holds a value of a few bits (ADR 0059).
    BitField,
}

fn never_in_memory(span: Span, what: &str, help: NeverHelp) -> Diagnostic {
    let instead = match help {
        NeverHelp::Unit => "for a type without data, use `()` (ADR 0034)",
        NeverHelp::Static => {
            "use a type of non-zero size, such as `u8`, whose address is a real one (ADR 0022, 0034)"
        }
        NeverHelp::Register => "a register is a `u8`, a `u16` or a `u32` (ADR 0058)",
        NeverHelp::BitField => {
            "a bit field is a `bool`, an integer type or an enum without payloads (ADR 0059)"
        }
    };
    Diagnostic::error("ty::never-in-memory", "`!` is not a type of memory")
        .label(span, format!("`!` as {what}"))
        .help(format!(
            "`!` is the type of expressions that do not finish, so no memory holds one; {instead}"
        ))
}

/// Checks one function; `query` decides when. Returns how many of the
/// diagnostics pushed meanwhile come from evaluating the constants its
/// patterns use: they are errors of those constants, not of the function
/// (ADR 0032, 0037).
pub fn check_fn(q: &mut Queries, instance: InstanceId, f: &Fn) -> usize {
    let hir = q.hir;
    let mut checker = Checker {
        q,
        instance,
        hir,
        ret: Ty::Error,
        loops: Vec::new(),
        equality: None,
        elsewhere: 0,
        unread: HashSet::new(),
        scrutinee: None,
        payload_depth: 0,
        nested_or: None,
        assert_message: Vec::new(),
        comptime_depth: 0,
        compile_errors: 0,
        type_lets: HashSet::new(),
    };
    checker.fn_(f);
    checker.elsewhere
}

/// Whether a value of type `from` may be used where `to` is expected.
/// `!` has no values, so it fits anywhere; `{error}` was already reported.
/// The conversions are from `*mut T` to `*const T` (ADR 0024), from a
/// pointer to an array to a slice of its elements (ADR 0031), both of the
/// outermost pointer only and keeping volatility, and from `&mut T` to `&T`
/// and from `&mut volatile T` to `&volatile T` (ADR 0105, 0110). A volatile
/// reference never converts to one that is not, nor the other way.
fn coerces(from: Ty, to: Ty) -> bool {
    from == to
        || matches!(from, Ty::Never | Ty::Error)
        || to == Ty::Error
        || matches!((from, to), (Ty::Ptr(from_ptr), Ty::Ptr(to_ptr))
            if (from_ptr.mutable || !to_ptr.mutable)
                && from_ptr.volatile == to_ptr.volatile
                && from_ptr.pointee == to_ptr.pointee)
        || unsizes(from, to)
        || shares(from, to)
}

/// Whether `from` is a `&mut T` that converts to the `&T` `to`, both volatile
/// or neither (ADR 0105, 0110): the one conversion that is not free, since it
/// is a borrow of `*from` that MIR building writes (ADR 0107).
fn shares(from: Ty, to: Ty) -> bool {
    matches!((from, to), (Ty::Ref(from), Ty::Ref(to))
        if from.mutable && !to.mutable && from.volatile == to.volatile
            && from.referent == to.referent)
}

/// Whether `from` is a pointer or a reference to an array that converts to
/// the slice `to`: of the same elements, mutability and volatility, or from
/// `*mut` to `*const` (ADR 0031); from `&[T; N]` to `&[T]` and from `&mut [T;
/// N]` to `&mut [T]` or `&[T]` (ADR 0108), of the same volatility (ADR 0110).
fn unsizes(from: Ty, to: Ty) -> bool {
    match (from, to) {
        (Ty::Ptr(from), Ty::Ptr(to)) => {
            matches!((*from.pointee, *to.pointee), (Ty::Array(elem, _), Ty::Slice(want)) if elem == want)
                && (from.mutable || !to.mutable)
                && from.volatile == to.volatile
        }
        (Ty::Ref(from), Ty::Ref(to)) => {
            matches!((*from.referent, *to.referent), (Ty::Array(elem, _), Ty::Slice(want)) if elem == want)
                && (from.mutable || !to.mutable)
                && from.volatile == to.volatile
        }
        _ => false,
    }
}

/// The type that accepts `ty` and, if it is a pointer, the pointer with the
/// other mutability: the type a comparison expects of its second operand.
fn comparable(ty: Ty) -> Ty {
    match ty {
        Ty::Ptr(ptr) => Ty::Ptr(Ptr {
            mutable: false,
            ..ptr
        }),
        ty => ty,
    }
}

/// Expressions that cannot be typed on their own: integer literals,
/// variants named by the expected type (ADR 0044), and operators applied
/// only to them.
fn needs_expected_type(expr: &Expr) -> bool {
    untyped(expr, true)
}

/// Whether the operand of `as` takes the type a literal there takes
/// (ADR 0017): as `needs_expected_type`, but a `.V` takes none, since
/// nothing converts to an enum (ADR 0044).
fn takes_literal_type(expr: &Expr) -> bool {
    untyped(expr, false)
}

/// `needs_expected_type`, where `.V` counts only with `variants`.
fn untyped(expr: &Expr, variants: bool) -> bool {
    match &expr.kind {
        ExprKind::Int(_) => true,
        ExprKind::ContextVariant(..) => variants,
        ExprKind::Unary(_, operand) | ExprKind::Comptime(operand) => untyped(operand, variants),
        // A comparison is a `bool` whatever its operands are.
        ExprKind::Binary(op, _, _, _) if op.is_comparison() => false,
        ExprKind::Binary(op, lhs, _, _) if op.is_shift() => untyped(lhs, variants),
        ExprKind::Binary(_, lhs, rhs, _) => untyped(lhs, variants) && untyped(rhs, variants),
        _ => false,
    }
}

/// The ids of the expressions that give the value of `expr`: `expr`
/// itself, and the tail of a block, the branches of an `if` and the arms of
/// a `match` that it is, recursively.
fn value_tails(expr: &Expr, out: &mut Vec<ExprId>) {
    out.push(expr.id);
    match &expr.kind {
        ExprKind::Block(block) | ExprKind::Critical(block) | ExprKind::Unsafe(block) => {
            if let Some(tail) = &block.tail {
                value_tails(tail, out);
            }
        }
        ExprKind::If {
            then,
            else_: Some(else_),
            ..
        } => {
            if let Some(tail) = &then.tail {
                value_tails(tail, out);
            }
            value_tails(else_, out);
        }
        ExprKind::Match { arms, .. } => {
            for arm in arms {
                value_tails(&arm.body, out);
            }
        }
        _ => {}
    }
}

/// The element type an expected array type asks for.
fn element_of(expected: Option<Ty>) -> Option<Ty> {
    match expected {
        Some(Ty::Array(elem, _)) => Some(*elem),
        Some(Ty::Error) => Some(Ty::Error),
        _ => None,
    }
}

struct Checker<'a, 'h> {
    q: &'a mut Queries<'h>,
    /// The instance being checked, whose tables are filled.
    instance: InstanceId,
    hir: &'h Hir,
    /// The return type of the function being checked, normalized.
    ret: Ty,
    /// Enclosing `loop`/`while` expressions, innermost last.
    loops: Vec<LoopCtx>,
    /// The `==` or `!=` whose operands are being checked: a literal there
    /// compared with an enum gets a help converting the enum (ADR 0035).
    equality: Option<Equality>,
    /// The diagnostics pushed while evaluating the constants of patterns,
    /// which belong to those constants.
    elsewhere: usize,
    /// The place expressions that are named but not read as a whole value:
    /// a discarded place (`a;`, `{ a };`) and a `match` scrutinee, which
    /// moves nothing by itself (ADR 0097).
    unread: HashSet<ExprId>,
    /// While the patterns of a `match` are checked, why the non-copy
    /// values its bindings bind cannot be moved out of the scrutinee, and
    /// the scrutinee's span; `None` when they can, or it is no place.
    scrutinee: Option<(Unmovable, Span)>,
    /// How many payload patterns enclose the pattern being checked.
    payload_depth: u32,
    /// The outermost or-pattern nested in a payload that encloses the
    /// pattern being checked.
    nested_or: Option<Span>,
    /// The message of the `assert` being checked, and the tails of it that
    /// are blocks, branches of an `if` or arms of a `match`: a mismatch of
    /// one of them that is a raw byte slice gets the help of ADR 0116.
    assert_message: Vec<ExprId>,
    /// How many `comptime` operands enclose the expression being checked.
    comptime_depth: u32,
    /// How many calls of `compile_error` this check has reported, whatever
    /// their messages: one more after a `comptime` operand than before it
    /// says that its check reported one (ADR 0144).
    compile_errors: usize,
    /// The initializers of the variables of type `type` reported in code
    /// compiled for the target: reported there, not again (ADR 0125).
    type_lets: HashSet<ExprId>,
}

/// A `==` or `!=`: its operator and the ids of its operands, in order.
#[derive(Clone, Copy)]
struct Equality {
    op: BinOp,
    lhs: ExprId,
    rhs: ExprId,
}

/// What the type checker knows about a place expression.
#[derive(Clone, Copy)]
struct PlaceInfo {
    ty: Ty,
    /// Why the place cannot be written, if it cannot.
    immutable: Option<Immutable>,
    /// The last pointer or reference on the path to the place is a pointer.
    via_ptr: bool,
    /// The last pointer or reference on the path to the place is volatile,
    /// which decides whether accesses are volatile (ADR 0023, 0110).
    volatile: bool,
    /// The path from that pointer goes through a field of a `#[packed]`
    /// struct, so the place may be misaligned (ADR 0022).
    misaligned: bool,
    /// Part of a constant's value, which has no address (ADR 0029): it
    /// can be read, but `&raw` of it is not a place.
    constant: bool,
    /// The register the place is, or is part of (ADR 0058): its access
    /// mode decides whether it may be read and written, and `&raw` of it
    /// is an error.
    register: Option<Register>,
    /// The place is a bit field of a value of this bit-field struct type
    /// (ADR 0059): it has no address, and is read and written with the
    /// whole value, which volatile accesses are checked as.
    bit_field: Option<BitStructTy>,
    /// The path to the place goes through the `*` of a reference (ADR 0105):
    /// a value is not moved out of it, and a linear value not written to it.
    via_ref: bool,
}

/// The register `index` of the peripheral type `id`.
#[derive(Clone, Copy)]
struct Register {
    id: PeripheralTypeId,
    index: usize,
}

impl PlaceInfo {
    /// The place of an expression that failed to type; already reported.
    const ERROR: PlaceInfo = PlaceInfo {
        ty: Ty::Error,
        immutable: None,
        via_ptr: false,
        volatile: false,
        misaligned: false,
        constant: false,
        register: None,
        bit_field: None,
        via_ref: false,
    };

    /// The value of `base`, which is not a place expression, indexed or
    /// projected where it is.
    fn temporary(ty: Ty, base: &Expr) -> PlaceInfo {
        PlaceInfo {
            ty,
            immutable: Some(Immutable::Temporary(base.span)),
            via_ptr: false,
            volatile: false,
            misaligned: false,
            constant: matches!(base.kind, ExprKind::Const(_)),
            register: None,
            bit_field: None,
            via_ref: false,
        }
    }

    /// The place a pointer points to; `pointer` is the pointer's expression.
    fn through(ptr: Ptr, pointer: Span) -> PlaceInfo {
        PlaceInfo {
            ty: *ptr.pointee,
            immutable: (!ptr.mutable).then_some(Immutable::ConstPointer(ptr, pointer)),
            via_ptr: true,
            volatile: ptr.volatile,
            // Pointers are assumed aligned (ADR 0019).
            misaligned: false,
            constant: false,
            register: None,
            bit_field: None,
            via_ref: false,
        }
    }

    /// The place a reference refers to; `reference` is the reference's
    /// expression. It is volatile when the reference is (ADR 0110), and
    /// written only through a `&mut`.
    fn through_ref(r: Ref, reference: Span) -> PlaceInfo {
        PlaceInfo {
            ty: *r.referent,
            immutable: (!r.mutable).then_some(Immutable::SharedRef(r, reference)),
            via_ptr: false,
            volatile: r.volatile,
            misaligned: false,
            constant: false,
            register: None,
            bit_field: None,
            via_ref: true,
        }
    }
}

#[derive(Clone, Copy)]
enum Immutable {
    /// A local declared without `mut`.
    Local(LocalId),
    /// A place reached through a `*const` pointer, written at the span.
    ConstPointer(Ptr, Span),
    /// Part of a value that lives in no variable, written at the span.
    Temporary(Span),
    /// A `static`, which never changes (ADR 0030).
    Static(StaticId),
    /// A byte string, in read-only memory (ADR 0031), written at the span.
    ByteString(Span),
    /// A place reached through a `&T`, written at the span (ADR 0105).
    SharedRef(Ref, Span),
}

struct LoopCtx {
    id: ExprId,
    /// The type expected of the loop's value, if any.
    expected: Option<Ty>,
    /// The type of the first `break`, which later ones must match.
    break_ty: Option<Ty>,
}

impl Checker<'_, '_> {
    fn fn_(&mut self, f: &Fn) {
        let special = match f.kind {
            FnKind::Entry => Some((
                "ty::entry-returns",
                "entry",
                "there is nothing to return to on bare metal",
            )),
            FnKind::Panic => Some((
                "ty::panic-returns",
                "panic",
                "execution cannot continue after a panic (ADR 0014)",
            )),
            FnKind::Plain | FnKind::Naked | FnKind::Interrupt(_) => None,
        };
        self.ret = self.norm(f.ret);
        self.check_constant_copy(f);
        if let Some((code, what, why)) = special
            && f.ret != Ty::Never
        {
            self.q.diags.push(
                Diagnostic::error(code, format!("the {what} function must never return"))
                    .label(
                        f.ret_span.unwrap_or(f.name_span),
                        format!("return type is `{}`", f.ret),
                    )
                    .help(format!("{why}; declare it `-> !` and end it with a `loop`")),
            );
        }

        if f.body.is_none() && self.ret == Ty::Type {
            self.type_result_of_extern(f.ret_span.unwrap_or(f.name_span));
        }
        self.params(f);
        // What an instance's arguments make of the types written in the
        // function (ADR 0125, 0126).
        if f.is_generic() {
            let generic = self.q.instance_fn(self.instance);
            report_instance_computed_uses(self.q, generic);
            report_instance_written_types(self.q, generic);
        }
        self.reference_return(f);
        if let FnKind::Interrupt(vector) = f.kind {
            self.interrupt_vector(vector);
            self.interrupt_return(f, vector);
        }
        // A constant's type is not a return type.
        let because = if f.comptime.is_some() {
            None
        } else {
            f.ret_span
        };
        if let Some(body) = &f.body {
            if types::is_type_body(f) {
                self.type_body(f, body);
            } else {
                self.checked_block(f, body, self.ret, because);
            }
        }
        // After the body, whose check records which of the variables are in
        // the code it checks (ADR 0143).
        for (_, local) in f.checked_locals(self.q.tables[self.instance].taken()) {
            if self.q.layout_of(local.ty).is_none() {
                self.too_large(local.ty, local.span, "does not fit in the address space");
            }
        }
        if let Some(body) = &f.body {
            self.types_at_run_time(f, body);
            self.report_made_arrays(body);
            self.report_made_references(body);
            unsafety::check(self.q, self.instance, f, body);
            if f.kind == FnKind::Naked {
                self.naked_body(f, body);
            }
        }
    }

    /// A type as written, with its array lengths computed (ADR 0029).
    fn norm(&mut self, ty: Ty) -> Ty {
        self.q.normalize(ty)
    }

    fn local_ty(&mut self, f: &Fn, id: LocalId) -> Ty {
        self.norm(f.local(id).ty)
    }

    /// The type queried by `size_of`, `align_of` or `offset_of` must have a
    /// layout (ADR 0022).
    fn queried_layout(&mut self, ty: Ty, span: Span) {
        if self.q.layout_of(ty).is_none() {
            self.too_large(ty, span, "larger than any object can be");
        }
    }

    fn too_large(&mut self, ty: Ty, span: Span, label: &str) {
        // Shown as the type it denotes (ADR 0125).
        let ty = self.norm(ty);
        self.q.diags.push(
            Diagnostic::error("ty::too-large", format!("`{ty}` is too large"))
                .label(span, label)
                .help(format!(
                    "objects are limited to {} bytes on this target",
                    layout::MAX_SIZE
                )),
        );
    }

    /// Checks a block against an expected type. A tail expression reports its
    /// own mismatch; without a tail, the block itself is reported here.
    /// `because` points at what set the expectation, such as a return type.
    fn checked_block(&mut self, f: &Fn, block: &Block, expected: Ty, because: Option<Span>) -> Ty {
        let ty = self.block(f, block, Some(expected));
        if block.tail.is_none() && !coerces(ty, expected) {
            self.report_block_mismatch(block, expected, ty, because);
        }
        ty
    }

    /// Parameters carry values, so `()` and `!` make no sense there; the entry
    /// function is called by no one and takes none, and the panic function
    /// takes none or one `&core::PanicInfo` (ADR 0053, 0116).
    fn params(&mut self, f: &Fn) {
        if f.kind == FnKind::Entry
            && let Some(first) = f.params().first()
        {
            self.q.diags.push(
                Diagnostic::error(
                    "ty::special-fn-params",
                    "the entry function takes no parameters",
                )
                .label(first.span, "parameter here"),
            );
        }
        if f.kind == FnKind::Panic {
            self.panic_params(f);
        }
        if matches!(f.kind, FnKind::Interrupt(_))
            && let Some(first) = f.params().first()
        {
            self.q.diags.push(
                Diagnostic::error(
                    "ty::interrupt-params",
                    "an interrupt handler takes no parameters",
                )
                .label(first.span, "parameter here")
                .help("the hardware gives a handler nothing: it reads what it needs from the device and from statics (ADR 0084)"),
            );
        }
        for (index, param) in f.params().iter().enumerate() {
            // A parameter of type `type` is `comptime` (ADR 0125, 0126).
            if self.norm(param.ty) == Ty::Type
                && !f.comptime_params.contains(&LocalId(index as u32))
            {
                self.type_param(param.span);
            }
            let param_ty = self.norm(param.ty);
            if matches!(param_ty, Ty::Unit | Ty::Never) {
                self.q.diags.push(
                    Diagnostic::error(
                        "ty::param-type",
                        format!("a parameter cannot have type `{param_ty}`"),
                    )
                    .label(param.span, "has no value to pass"),
                );
            }
        }
    }

    /// A handler at a variant of the chip's list needs a target whose
    /// interrupts are vectors; on the others they arrive at one cause, which
    /// the program dispatches (ADR 0089). Lowering does not know the target,
    /// so this is reported here.
    fn interrupt_vector(&mut self, vector: HandlerVector) {
        if self.hir.is_core_vector(vector) || self.q.target().external_vectors.is_some() {
            return;
        }
        let path = self.hir.vector_path(vector);
        self.q.diags.push(
            Diagnostic::error(
                "ty::interrupt-not-a-vector",
                format!(
                    "`{path}` is not a vector on {}",
                    self.q.target().name
                ),
            )
            .label(vector.span, "an interrupt of the chip, not a vector")
            .help("on this target every external interrupt arrives at `Vector::MachineExternal`: serve that vector, and tell the source with the chip's controller (ADR 0089, 0091)"),
        );
    }

    /// An interrupt handler returns `()` or `!`, and `!` where `vector` must
    /// not return: the instruction that trapped would run again with nothing
    /// changed, since a handler cannot see the frame (ADR 0084). Only a
    /// variant of `core::arch::Vector` can be one that must not: a chip's
    /// variant called `HardFault` is a line (ADR 0089).
    fn interrupt_return(&mut self, f: &Fn, vector: HandlerVector) {
        let at = f.ret_span.unwrap_or(f.name_span);
        match self.ret {
            // Reported where the type is written.
            Ty::Never | Ty::Error => {}
            Ty::Unit => {
                let name = self.hir.vector_name(vector);
                if self.hir.is_core_vector(vector)
                    && self.q.target().vector(name).is_some_and(|v| v.diverges)
                {
                    self.q.diags.push(
                        Diagnostic::error(
                            "ty::interrupt-return",
                            format!("the handler of `{name}` must never return"),
                        )
                        .label(at, "returns `()`")
                        .label(vector.span, format!("`{name}` must diverge"))
                        .help("returning would run the instruction that trapped again, with nothing changed; declare it `-> !` and end it with a `loop` (ADR 0084)"),
                    );
                }
            }
            ty => self.q.diags.push(
                Diagnostic::error(
                    "ty::interrupt-return",
                    "an interrupt handler returns `()` or `!`",
                )
                .label(at, format!("return type is `{ty}`"))
                .help("nothing receives a handler's value; declare it with no return type, or `-> !` where the vector must not return (ADR 0084)"),
            ),
        }
    }

    /// The panic function takes no parameter, or one through which it
    /// learns where and why the program panicked: exactly a
    /// `&core::PanicInfo`, since the information is read-only (ADR 0053,
    /// 0116).
    fn panic_params(&mut self, f: &Fn) {
        let label = match f.params() {
            [] => return,
            [param] => {
                let ty = self.norm(param.ty);
                let info = self.q.hir.panic_info;
                match ty {
                    Ty::Ref(Ref {
                        mutable: false,
                        volatile: false,
                        referent: Ty::Struct(s),
                    }) if s.id == info => return,
                    // Reported where the type is written, or as a
                    // parameter's type below.
                    Ty::Error | Ty::Unit | Ty::Never => return,
                    _ => (param.span, format!("has type `{ty}`")),
                }
            }
            [_, second, ..] => (second.span, "a second parameter".to_owned()),
        };
        self.q.diags.push(
            Diagnostic::error(
                "ty::panic-param",
                "the panic function takes no parameter or one `&core::PanicInfo`",
            )
            .label(label.0, label.1)
            .help(
                "declare it `panic fn on_panic() -> !`, or `panic fn on_panic(info: &core::PanicInfo) -> !` to learn where and why the program panicked, from read-only data (ADR 0053, 0116)",
            ),
        );
    }

    /// A block without a tail whose type is not the expected one.
    fn report_block_mismatch(
        &mut self,
        block: &Block,
        expected: Ty,
        found: Ty,
        because: Option<Span>,
    ) {
        let found_at = match block.stmts.last() {
            Some(Stmt::Expr { expr, .. }) => expr.span,
            _ => block.span,
        };
        let mut diag = Diagnostic::error("ty::mismatched-types", "mismatched types")
            .label(found_at, format!("expected `{expected}`, found `{found}`"));
        if let Some(because) = because {
            diag = diag.label(because, "expected because of this return type");
        }
        // ADR 0015: a value followed by `;` by habit.
        if let Some(Stmt::Expr {
            expr,
            semi: Some(semi),
        }) = block.stmts.last()
            && coerces(self.q.tables[self.instance].expr_ty(expr.id), expected)
        {
            diag = diag
                .label(*semi, "remove this semicolon to return the value")
                .help("a block's value is its last expression without `;`");
        }
        self.q.diags.push(diag);
    }

    /// Marks the place `expr`, an expression statement, or the tail of a
    /// block that is one, recursively, as discarded: it is computed, and
    /// neither moved nor used (ADR 0097).
    fn discard(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::Block(block) | ExprKind::Critical(block) | ExprKind::Unsafe(block) => {
                if let Some(tail) = &block.tail {
                    self.discard(tail);
                }
            }
            _ if is_place(expr) => {
                self.unread.insert(expr.id);
            }
            _ => {}
        }
    }

    /// A block's type is its tail's, or `()` without one; a block that cannot
    /// reach its end has type `!`.
    fn block(&mut self, f: &Fn, block: &Block, expected: Option<Ty>) -> Ty {
        let mut diverges = false;
        for stmt in &block.stmts {
            let ty = match stmt {
                Stmt::Let { local, init } => {
                    let ty = self.local_ty(f, *local);
                    if ty == Ty::Type {
                        self.type_let(f, *local, init);
                    }
                    self.check(f, init, Some(ty))
                }
                // A statement without `;` (`if`, `loop`, ...) must not
                // silently drop a value (ADR 0015).
                Stmt::Expr { expr, semi: None } => {
                    self.discard(expr);
                    self.check(f, expr, Some(Ty::Unit))
                }
                Stmt::Expr { expr, .. } => {
                    self.discard(expr);
                    self.check(f, expr, None)
                }
            };
            diverges |= ty == Ty::Never;
        }
        match &block.tail {
            Some(tail) => self.check(f, tail, expected),
            None if diverges => Ty::Never,
            None => Ty::Unit,
        }
    }

    /// Types `expr`, records the type, and reports a mismatch with
    /// `expected` if there is one. Returns the expression's own type.
    fn check(&mut self, f: &Fn, expr: &Expr, expected: Option<Ty>) -> Ty {
        let mut ty = self.expr_kind(f, expr, expected);
        // A block passes the expected type to its tail, and `comptime` to
        // its operand, which report any mismatch themselves.
        let reported_inside = matches!(
            &expr.kind,
            ExprKind::Block(b) | ExprKind::Critical(b) | ExprKind::Unsafe(b) if b.tail.is_some()
        ) || matches!(expr.kind, ExprKind::Comptime(_));
        if let Some(expected) = expected
            && (unsizes(ty, expected) || shares(ty, expected))
        {
            if reported_inside {
                // Converted inside, so this value is the slice.
                ty = expected;
            } else {
                self.q.tables[self.instance]
                    .coercions
                    .insert(expr.id, expected);
            }
        }
        self.q.tables[self.instance].expr_types.insert(expr.id, ty);
        // Variables were checked where they are declared; any other
        // aggregate value needs a temporary of its size.
        if ty.is_aggregate()
            && !matches!(expr.kind, ExprKind::Local(_))
            && self.q.layout_of(ty).is_none()
        {
            self.too_large(
                ty,
                expr.span,
                "this value does not fit in the address space",
            );
        }
        if let Some(expected) = expected
            && !coerces(ty, expected)
            && !reported_inside
        {
            match &expr.kind {
                ExprKind::Block(block) | ExprKind::Critical(block) | ExprKind::Unsafe(block) => {
                    self.report_block_mismatch(block, expected, ty, None);
                }
                _ => self.mismatch(expr, expected, ty),
            }
        }
        ty
    }

    fn mismatch(&mut self, expr: &Expr, expected: Ty, found: Ty) {
        let mut diag = Diagnostic::error("ty::mismatched-types", "mismatched types")
            .label(expr.span, format!("expected `{expected}`, found `{found}`"));
        if matches!((expected, found), (Ty::Int(_), Ty::Int(_))) {
            diag = diag.help(format!(
                "integer types never convert implicitly; use `as {expected}` (ADR 0008)"
            ));
        }
        if expected == Ty::Unit && !matches!(found, Ty::Unit | Ty::Never | Ty::Error) {
            diag = diag.help("this value would be discarded; add `;` after it if that is intended");
        }
        if let (Ty::Ptr(want), Ty::Ptr(have)) = (expected, found)
            && want.mutable
            && !have.mutable
        {
            diag = diag.help(
                "a `*const` pointer never becomes `*mut` implicitly; cast with `as` if writing through it is allowed",
            );
        }
        if let (Ty::Ref(want), Ty::Ref(have)) = (expected, found) {
            if want.volatile != have.volatile {
                diag = diag.help(
                    "a volatile reference never becomes one that is not, nor the other way: it would hide whether accesses are volatile (ADR 0110)",
                );
            } else if want.mutable
                && !have.mutable
                && (want.referent == have.referent
                    || matches!((*want.referent, *have.referent),
                        (Ty::Slice(slice), Ty::Array(elem, _)) if slice == elem))
            {
                // The referents are the same, or an array that becomes a
                // slice (ADR 0108): a `&mut` borrow would do.
                diag = diag.help(
                    "a `&` reference never becomes `&mut`; borrow the place with `&mut` if it may be written",
                );
            }
        }
        if self.assert_message.contains(&expr.id)
            && let Ty::Ptr(have) = found
            && !have.volatile
            && matches!(*have.pointee, Ty::Slice(elem) | Ty::Array(elem, _) if *elem == Ty::Int(IntTy::U8))
        {
            diag = diag.help(match &expr.kind {
                ExprKind::AddrOf { place, .. } if matches!(place.kind, ExprKind::ByteString(_)) => {
                    "an `assert` message is a `&[u8]`: write `&b\"...\"` for `&raw const b\"...\"` (ADR 0116)"
                }
                ExprKind::AddrOf { .. } => {
                    "an `assert` message is a `&[u8]`: borrow the place with `&p` instead of `&raw const p` or `&raw mut p` (ADR 0116)"
                }
                _ => {
                    "an `assert` message is a `&[u8]`: make a reference from it with `&*msg`, which a raw slice or a pointer to an array that is not volatile allows (ADR 0108, 0116)"
                }
            });
        }
        if expected == Ty::Never && matches!(expr.kind, ExprKind::While { .. }) {
            diag =
                diag.help("a `while` loop can finish even with `true`; use `loop` to run forever");
        }
        if expected == Ty::Never && matches!(expr.kind, ExprKind::For { .. }) {
            diag = diag.help("a `for` loop finishes; use `loop` to run forever");
        }
        self.q.diags.push(diag);
    }

    fn expr_kind(&mut self, f: &Fn, expr: &Expr, expected: Option<Ty>) -> Ty {
        match &expr.kind {
            ExprKind::Int(value) => self.int_literal(f, expr, *value, false, expected),
            ExprKind::Byte(_) => Ty::Int(IntTy::U8),
            ExprKind::Bool(_) => Ty::Bool,
            // The unit type, where a type is expected (ADR 0125).
            ExprKind::Unit if expected == Some(Ty::Type) => Ty::Type,
            ExprKind::Unit => Ty::Unit,
            ExprKind::TypeValue(Ty::Error) => Ty::Error,
            ExprKind::TypeValue(_) => Ty::Type,
            ExprKind::NotAType(what) => self.not_a_type_path(expr, what),
            // A struct or an enum made when the function that holds the
            // expression runs (ADR 0129).
            ExprKind::MadeType(_) => Ty::Type,
            // Written in a function of a made type, which is checked in the
            // instances a call makes: of the type of the instance (ADR 0130).
            ExprKind::MadeStructLit(made, fields) => self.made_struct_lit(f, *made, fields),
            ExprKind::MadeVariant(made, index, args) => {
                self.made_variant(f, expr, *made, *index, args.as_deref())
            }
            // Through a constant or a `comptime` parameter of type `type`:
            // what it names is found in the instance (ADR 0130).
            ExprKind::TypePath {
                ty,
                ty_span,
                name,
                name_span,
                args,
            } => {
                let path = Through {
                    ty: *ty,
                    ty_span: *ty_span,
                    name,
                    name_span: *name_span,
                };
                self.type_path(f, expr, path, args.as_deref())
            }
            ExprKind::TypeLit {
                ty,
                ty_span,
                fields,
                rest,
            } => self.type_lit(f, expr, *ty, *ty_span, fields, *rest),
            ExprKind::PtrTy { pointee, .. } => self.ptr_type(f, pointee),
            ExprKind::AppliedTy(_, args) => self.applied_type(f, args),
            ExprKind::Array(elems)
                if elems.first().is_some_and(|first| {
                    self.is_type_expr(f, first, expected.filter(|&want| want == Ty::Type))
                }) =>
            {
                self.type_array(f, expr, elems)
            }
            ExprKind::Array(elems) => self.array(f, expr, elems, expected),
            ExprKind::Repeat(value, len)
                if self.is_type_expr(f, value, expected.filter(|&want| want == Ty::Type)) =>
            {
                self.array_type(f, value, *len)
            }
            ExprKind::Repeat(value, len) => {
                let want = element_of(expected);
                let ty = self.check(f, value, want);
                self.check_repeat_copy(value, ty);
                match (ty, self.q.array_len(*len)) {
                    (Ty::Error, _) | (_, None) => Ty::Error,
                    // Like a block that does not finish (ADR 0034).
                    (Ty::Never, _) => Ty::Never,
                    // The operand converts once, before it is copied, like
                    // each element of an array literal (ADR 0024, 0031).
                    (ty, Some(len)) => match want {
                        Some(want) if want != Ty::Error && coerces(ty, want) => {
                            Ty::array(want, len)
                        }
                        _ => Ty::array(ty, len),
                    },
                }
            }
            ExprKind::Local(local) => self.local_ty(f, *local),
            ExprKind::ComptimeParam(index) => self.comptime_param_ty(f, *index),
            // A constant of a reference type was reported at its type; its
            // uses report nothing more (ADR 0105).
            ExprKind::Const(id) => match self.norm(self.hir.const_(*id).ty) {
                ty if is_reference(ty) => Ty::Error,
                ty => ty,
            },
            ExprKind::Variant(id, index, args) => {
                self.variant(f, expr, *id, *index, args.as_deref())
            }
            ExprKind::ContextVariant(name, name_span, args) => {
                self.context_variant(f, expr, name, *name_span, args.as_deref(), expected)
            }
            // The value is computed later; its type is checked here, with
            // the expected type passed through (ADR 0029).
            ExprKind::Comptime(inner) => {
                self.comptime_depth += 1;
                let rejected = self.compile_errors;
                let inner_ty = self.check(f, inner, expected);
                self.comptime_depth -= 1;
                match inner_ty {
                    // The code around a `compile_error` reports nothing
                    // because of its type (ADR 0144): the operand's `!` goes
                    // on, as a block's does.
                    Ty::Never if self.compile_errors > rejected => Ty::Never,
                    // A value computed at compile time is data (ADR 0034).
                    Ty::Never => {
                        self.q.diags.push(never_in_memory(
                            expr.span,
                            "the value of a `comptime` expression",
                            NeverHelp::Unit,
                        ));
                        Ty::Error
                    }
                    ty => {
                        self.check_comptime_copy(expr, ty);
                        ty
                    }
                }
            }
            ExprKind::SizeOf(ty) | ExprKind::AlignOf(ty) => {
                self.queried_layout(*ty, expr.span);
                Ty::Int(IntTy::Usize)
            }
            ExprKind::OffsetOf(ty, name, name_span) => {
                self.queried_layout(*ty, expr.span);
                // An `Option(T)` is the enum it is (ADR 0045).
                match self.norm(*ty) {
                    // The struct is not accessed: any place will do.
                    ty @ Ty::Struct(_) => {
                        self.field(f, expr, ty, PlaceInfo::ERROR, name, *name_span);
                    }
                    Ty::Error => {}
                    Ty::BitStruct(s) => self.bit_field_offset(f, s, name, *name_span),
                    other => {
                        let diag =
                            Diagnostic::error("ty::no-fields", format!("`{other}` has no fields"))
                                .label(*name_span, "no such field");
                        self.q.diags.push(payload_values_help(diag, other));
                    }
                }
                Ty::Int(IntTy::Usize)
            }
            ExprKind::StructLit(s, fields) => {
                let def = self.q.struct_def(s.id);
                for (index, value) in fields {
                    let ty = self.norm(def.fields[*index as usize].ty);
                    self.check(f, value, Some(ty));
                }
                Ty::Struct(*s)
            }
            // Each value is one of its field's type, so a literal and `.V`
            // take that type (ADR 0059); the fields left out by `..` were
            // filled in by name resolution.
            ExprKind::BitStructLit(s, fields, _) => {
                let hir = self.hir;
                let def = hir.bit_struct(s.id);
                for (index, _, value) in fields {
                    let ty = self.norm(def.fields[*index as usize].ty);
                    self.check(f, value, Some(ty));
                }
                Ty::BitStruct(*s)
            }
            ExprKind::Call { callee, args } => self.call(f, expr, *callee, args),
            ExprKind::MethodCall {
                receiver,
                name,
                name_span,
                args,
            } => self.method_call(f, expr, receiver, name, *name_span, args),
            ExprKind::Unary(op, operand) => self.unary(f, expr, *op, operand, expected),
            ExprKind::Binary(op, lhs, rhs, _) if op.is_shift() => {
                let lhs_ty = self.check(f, lhs, expected);
                self.require(lhs, lhs_ty, op.symbol(), Operands::Int);
                self.shift_amount(f, rhs, lhs_ty, op.symbol());
                lhs_ty
            }
            ExprKind::Binary(op, lhs, rhs, _) if op.is_comparison() => {
                // Both sides have one type, never converted (ADR 0008),
                // except that pointers may differ in mutability (ADR 0024).
                let equality = matches!(op, BinOp::Eq | BinOp::Ne).then_some(Equality {
                    op: *op,
                    lhs: lhs.id,
                    rhs: rhs.id,
                });
                let outer = std::mem::replace(&mut self.equality, equality);
                let ty = self.same_type_operands(f, lhs, rhs, None, comparable);
                self.equality = outer;
                let allowed = if matches!(op, BinOp::Eq | BinOp::Ne) {
                    Operands::Equatable
                } else {
                    Operands::Ordered
                };
                self.require(expr, ty, op.symbol(), allowed);
                Ty::Bool
            }
            ExprKind::Binary(op, lhs, rhs, _) => {
                let ty = self.same_type_operands(f, lhs, rhs, expected, |ty| ty);
                let allowed = if op.is_bitwise() {
                    Operands::IntOrBool
                } else {
                    Operands::Int
                };
                self.require(expr, ty, op.symbol(), allowed);
                ty
            }
            ExprKind::Logical(_, lhs, rhs) => {
                self.check(f, lhs, Some(Ty::Bool));
                self.check(f, rhs, Some(Ty::Bool));
                Ty::Bool
            }
            ExprKind::Cast(operand, target, target_span) => {
                let target = self.norm(*target);
                self.cast(f, operand, target, *target_span)
            }
            ExprKind::Deref(_)
            | ExprKind::Index(..)
            | ExprKind::Subslice { .. }
            | ExprKind::Field(..)
            | ExprKind::Static(_)
            | ExprKind::Peripheral(_)
            | ExprKind::ByteString(_) => {
                let info = self.place_info(f, expr).expect(
                    "dereferences, indexing, fields, statics, peripherals and byte strings are places",
                );
                if let Ty::Slice(_) = info.ty {
                    self.q.diags.push(whole_slice(info.ty, expr, "read"));
                    return Ty::Error;
                }
                if let (Some(register), Ty::Array(..)) = (info.register, info.ty) {
                    let diag = self.whole_entry(register, expr.span, "read");
                    self.q.diags.push(diag);
                    return Ty::Error;
                }
                if let Ty::Peripheral(_) = info.ty {
                    self.q
                        .diags
                        .push(whole_peripheral(info.ty, expr.span, "read"));
                    return Ty::Error;
                }
                self.access(&info, expr, AccessMode::Read);
                // Reading the whole value moves it (ADR 0097), unless the
                // place is only named.
                if !self.unread.contains(&expr.id)
                    && !is_copy(self.q, info.ty)
                    && let Some(why) = self.unmovable(expr)
                {
                    self.report_unmovable(info.ty, expr.span, why, None);
                }
                info.ty
            }
            ExprKind::AddrOf { mutable, place } => self.addr_of(f, *mutable, place),
            // The reference type, where the operand is a type (ADR 0125).
            ExprKind::Ref { place, .. }
                if self.is_type_expr(f, place, expected.filter(|&want| want == Ty::Type)) =>
            {
                self.ref_type(f, place)
            }
            ExprKind::Ref {
                volatile: true,
                place,
                ..
            } => self.volatile_borrow(f, expr, place),
            ExprKind::Ref { mutable, place, .. } => {
                // A literal under `&` takes the referent type expected,
                // except a slice, which no value has: the array under it is
                // typed on its own, and converts (ADR 0108).
                let want = match expected {
                    Some(Ty::Ref(r)) if !matches!(r.referent, Ty::Slice(_)) => Some(*r.referent),
                    _ => None,
                };
                self.borrow(f, *mutable, place, want)
            }
            ExprKind::Try(operand, _) => self.try_(f, expr, operand),
            ExprKind::Assign(place, value) => {
                let (place_ty, through) = self.place_via(f, place, AccessMode::Write);
                let value_ty = self.check(f, value, Some(place_ty));
                self.check_linear_write(expr, through, value_ty);
                Ty::Unit
            }
            ExprKind::CompoundAssign(op, place, value, _) => {
                // Read, then written (ADR 0023, 0058).
                let place_ty = self.place(f, place, AccessMode::ReadWrite);
                let allowed = if op.is_bitwise() {
                    Operands::IntOrBool
                } else {
                    Operands::Int
                };
                self.require(place, place_ty, op.symbol(), allowed);
                if op.is_shift() {
                    self.shift_amount(f, value, place_ty, op.symbol());
                } else {
                    self.check(f, value, Some(place_ty));
                }
                Ty::Unit
            }
            ExprKind::Assert(cond, message, _) => {
                self.check(f, cond, Some(Ty::Bool));
                // Any `&[u8]`, or what converts to one (ADR 0116).
                if let Some(message) = message {
                    let bytes = Ty::reference(false, false, Ty::slice(Ty::Int(IntTy::U8)));
                    let mut tails = Vec::new();
                    value_tails(message, &mut tails);
                    let outer = std::mem::replace(&mut self.assert_message, tails);
                    self.check(f, message, Some(bytes));
                    self.assert_message = outer;
                }
                Ty::Unit
            }
            ExprKind::Len(slice) => {
                self.len(f, slice);
                Ty::Int(IntTy::Usize)
            }
            ExprKind::End(operand) => {
                self.end(f, expr, operand);
                Ty::Unit
            }
            // A type, whatever its form; the answer is known at compile time
            // (ADR 0131, 0145).
            ExprKind::TypeQuery(_, operand) => {
                self.check(f, operand, Some(Ty::Type));
                Ty::Bool
            }
            ExprKind::MemberQuery {
                query, ty, index, ..
            } => self.member_query(f, *query, ty, index.as_deref()),
            ExprKind::Slice(pointer, len) => self.make_slice(f, pointer, len),
            ExprKind::CompileError { message, argument } => {
                self.compile_error(expr.span, message.as_deref(), *argument)
            }
            // The block's type, as any block's: the mask changes no type
            // (ADR 0086).
            ExprKind::Block(block) | ExprKind::Critical(block) | ExprKind::Unsafe(block) => {
                self.block(f, block, expected)
            }
            ExprKind::If {
                comptime: true,
                cond,
                then,
                else_,
            } => self.if_comptime(f, expr, cond, then, else_.as_deref(), expected),
            ExprKind::If {
                cond, then, else_, ..
            } => {
                self.check(f, cond, Some(Ty::Bool));
                let Some(else_) = else_ else {
                    // Without `else`, the missing branch has type `()`.
                    if let Some(want) = expected
                        && !coerces(Ty::Unit, want)
                    {
                        self.if_without_else(expr, want);
                        self.block(f, then, Some(want));
                        return Ty::Error;
                    }
                    self.block(f, then, Some(Ty::Unit));
                    return Ty::Unit;
                };
                match expected {
                    Some(expected) => {
                        let then_ty = self.checked_block(f, then, expected, None);
                        let else_ty = self.check(f, else_, Some(expected));
                        // If neither branch finishes, neither does the `if`,
                        // so the code after it is unreachable.
                        if then_ty == Ty::Never && else_ty == Ty::Never {
                            Ty::Never
                        } else {
                            expected
                        }
                    }
                    None => {
                        // The first branch that can finish gives the type.
                        let then_ty = self.block(f, then, None);
                        let else_expected = (then_ty != Ty::Never).then_some(then_ty);
                        let else_ty = self.check(f, else_, else_expected);
                        if then_ty == Ty::Never {
                            else_ty
                        } else {
                            then_ty
                        }
                    }
                }
            }
            ExprKind::While {
                cond,
                variant,
                body,
            } => {
                self.check(f, cond, Some(Ty::Bool));
                if let Some(variant) = variant {
                    self.loop_variant(f, variant);
                }
                self.in_loop(expr.id, None, |this| this.block(f, body, Some(Ty::Unit)));
                // The condition is not evaluated at compile time, so even
                // `while true` may finish.
                Ty::Unit
            }
            // The bounds are checked against the variable's type, an integer;
            // outside the loop, so a `break` there names the loop around
            // (ADR 0152).
            ExprKind::For {
                local,
                ty_span,
                start,
                end,
                body,
            } => {
                let ty = self.local_ty(f, *local);
                let bound = match ty {
                    Ty::Int(_) | Ty::Error => ty,
                    other => {
                        self.q.diags.push(
                            Diagnostic::error(
                                "ty::for-variable-type",
                                format!("the variable of a `for` needs an integer type, found `{other}`"),
                            )
                            .label(*ty_span, "not an integer type")
                            .help("a `for` counts over a range of integers: write `u8`, `u16`, `u32`, `u64`, `usize`, `i8`, `i16`, `i32`, `i64` or `isize` (ADR 0152)"),
                        );
                        // The bounds are not reported again.
                        Ty::Error
                    }
                };
                self.check(f, start, Some(bound));
                self.check(f, end, Some(bound));
                self.in_loop(expr.id, None, |this| this.block(f, body, Some(Ty::Unit)));
                // The bounds are not evaluated at compile time: a `for` ends,
                // but the compiler does not use that.
                Ty::Unit
            }
            ExprKind::Loop { variant, body } => {
                if let Some(variant) = variant {
                    self.loop_variant(f, variant);
                }
                let ctx = self.in_loop(expr.id, expected, |this| {
                    this.block(f, body, Some(Ty::Unit))
                });
                // Without a `break`, a loop never finishes.
                ctx.break_ty.unwrap_or(Ty::Never)
            }
            ExprKind::Match {
                scrutinee, arms, ..
            } => self.match_(f, scrutinee, arms, expected),
            ExprKind::Break { target, value } => {
                self.break_(f, expr, *target, value.as_deref());
                Ty::Never
            }
            ExprKind::Continue { .. } => Ty::Never,
            ExprKind::Asm(asm) => self.asm(f, expr, asm),
            ExprKind::Return(value) => {
                match value {
                    Some(value) => {
                        self.check(f, value, Some(self.ret));
                    }
                    None if !coerces(Ty::Unit, self.ret) => self.mismatch(expr, self.ret, Ty::Unit),
                    None => {}
                }
                Ty::Never
            }
        }
    }

    fn require(&mut self, expr: &Expr, ty: Ty, op: &str, allowed: Operands) {
        let ok = match ty {
            Ty::Error | Ty::Never => true,
            Ty::Int(_) => true,
            Ty::Bool => matches!(allowed, Operands::IntOrBool | Operands::Equatable),
            // A slice is an address and a length (ADR 0031).
            Ty::Ptr(_) if ty.slice_elem().is_some() => false,
            Ty::Ptr(_) => matches!(allowed, Operands::Equatable | Operands::Ordered),
            // An aggregate, compared with a `match` (ADR 0039).
            Ty::Enum(EnumTy { payloads: true, .. }) => false,
            // Only told apart, never ordered or computed with (ADR 0035).
            Ty::Enum(_) => matches!(allowed, Operands::Equatable),
            // Aggregates compare part by part (ADR 0021); an `Option(T)`
            // is checked as the enum it is (ADR 0045).
            Ty::Unit | Ty::Array(..) | Ty::Slice(_) | Ty::Struct(_) | Ty::Applied(_) => false,
            // Neither the values nor the addresses are meant (ADR 0105).
            Ty::Ref(_) => false,
            // A device, reached one register at a time (ADR 0058).
            Ty::Peripheral(_) => false,
            // Types are told apart, never ordered or computed with
            // (ADR 0125).
            Ty::Type => matches!(allowed, Operands::Equatable),
            // Normalized before use.
            Ty::Computed(_) => false,
            // Compared field by field, or as an integer made with `as`
            // (ADR 0059).
            Ty::BitStruct(_) => false,
        };
        if !ok {
            let payloads = matches!(ty, Ty::Enum(EnumTy { payloads: true, .. }));
            let what = match allowed {
                Operands::Int => "an integer",
                Operands::IntOrBool => "an integer or `bool`",
                Operands::Equatable if payloads => {
                    "integers, pointers, `bool` or enums without payloads"
                }
                Operands::Equatable => "integers, pointers, `bool` or enums",
                Operands::Ordered => "integers or pointers",
            };
            let mut diag = Diagnostic::error(
                "ty::invalid-operand",
                format!("`{op}` needs {what}, found `{ty}`"),
            )
            .label(expr.span, format!("has type `{ty}`"));
            if ty.slice_elem().is_some() {
                diag = diag.help(
                    "a slice is an address and a length; compare those: `s as *const T` and `len(s)` (ADR 0031)",
                );
            }
            match ty {
                Ty::Ref(r) => {
                    diag = diag.help(format!(
                        "neither meaning is implied: compare the values with `*a == *b`, or the addresses with `a as *const {} == b as *const {}` (ADR 0105)",
                        r.referent, r.referent
                    ));
                }
                Ty::Enum(EnumTy { payloads: true, .. }) => {
                    diag = diag.help(
                        "an enum with payloads is an aggregate, which operators do not apply to; tell its variants apart with a `match` (ADR 0039)",
                    );
                }
                Ty::Enum(e) => {
                    diag = diag.help(format!(
                        "an enum only compares with `==` and `!=`; for anything else, convert it to its integer first, as in `x as {}` (ADR 0035)",
                        e.int
                    ));
                }
                Ty::BitStruct(s) => {
                    diag = diag.help(format!(
                        "operators do not apply to a bit-field struct: use them on its fields, or on its integer made with `as`, as in `x as {}`, which its reserved bits are part of (ADR 0059)",
                        s.int
                    ));
                }
                _ => {}
            }
            self.q.diags.push(diag);
        }
    }
}

/// `ty::wrong-payload-count` for the variant `index` of `def`, written at
/// `span` with `given` values, or patterns if `pattern`, or without
/// parentheses for `None`; `None` if their number is the payload's
/// (ADR 0039, 0040).
fn payload_count(
    def: &hir::EnumDef,
    index: u32,
    given: Option<usize>,
    span: Span,
    pattern: bool,
) -> Option<Diagnostic> {
    let variant = &def.variants[index as usize];
    let carried = variant.payload.len();
    let counted = match given {
        None => carried == 0,
        Some(given) => carried > 0 && given == carried,
    };
    if counted {
        return None;
    }
    let name = def.variant_path(index as usize);
    let carries = match carried {
        0 => "no values".to_owned(),
        1 => "1 value".to_owned(),
        n => format!("{n} values"),
    };
    let were_given = |n: usize| match n {
        0 => "none were given".to_owned(),
        1 => "1 was given".to_owned(),
        n => format!("{n} were given"),
    };
    let (label, adr) = if pattern {
        ("in this pattern", "ADR 0040")
    } else {
        ("in this variant", "ADR 0039")
    };
    let wildcards = vec!["_"; carried].join(", ");
    // The help of a pattern shows what can be pasted into one: no path names a
    // made enum's variant there, so `.V` (ADR 0140). The message and the
    // labels keep `name`, which identifies.
    let to_write = if pattern {
        def.variant_to_write(index as usize)
    } else {
        name.clone()
    };
    let diag = match given {
        // There are no function values (ADR 0039).
        None if !pattern => {
            let values = vec!["..."; carried].join(", ");
            Diagnostic::error(
                "ty::wrong-payload-count",
                format!("`{name}` carries {carries}, but none are given"),
            )
            .label(span, "built without its values")
            .help(format!(
                "a variant with a payload is built with its values, as in `{name}({values})`; it is not a function (ADR 0039)"
            ))
        }
        None => Diagnostic::error(
            "ty::wrong-payload-count",
            format!("`{name}` carries {carries}, but no patterns are given for them"),
        )
        .label(span, "matched without its values")
        .help(format!(
            "a variant with a payload is matched with a pattern for each value, as in `{to_write}({wildcards})` (ADR 0040)"
        )),
        Some(given) if carried == 0 => {
            let message = if given == 0 {
                format!("`{name}` carries no values, but is written with parentheses")
            } else {
                format!("`{name}` carries no values, but {}", were_given(given))
            };
            let named = if pattern { "matched" } else { "named" };
            Diagnostic::error("ty::wrong-payload-count", message)
                .label(span, label)
                .help(format!(
                    "a variant without payload is {named} without parentheses: `{to_write}` ({adr})"
                ))
        }
        Some(given) => {
            let diag = Diagnostic::error(
                "ty::wrong-payload-count",
                format!("`{name}` carries {carries}, but {}", were_given(given)),
            )
            .label(span, label);
            if pattern {
                diag.help(format!(
                    "a pattern is written for each value, `_` for one not tested, as in `{to_write}({wildcards})`; there is no `..` (ADR 0040)"
                ))
            } else {
                diag
            }
        }
    };
    // `Option` and `Result` are declared nowhere (ADR 0045).
    Some(match variant.span {
        Some(span) => diag.label(span, "declared here"),
        None => diag,
    })
}

/// `ty::unknown-variant` for `.name`, written at `span` in `module`, where
/// a value of the enum `def` is expected (ADR 0044). The help lists its
/// variants only where they may be named (ADR 0050).
fn unknown_variant(def: &hir::EnumDef, name: &str, span: Span, module: ModuleId) -> Diagnostic {
    // A variant declared twice was reported, and is listed once.
    let mut names: Vec<String> = Vec::new();
    for variant in def.variants.iter() {
        let listed = format!("`{}`", variant.name);
        if !names.contains(&listed) {
            names.push(listed);
        }
    }
    let mut diag = Diagnostic::error(
        "ty::unknown-variant",
        format!("`{}` has no variant `{name}`", def.name),
    )
    .label(span, "unknown variant");
    // `Option` and `Result` are declared nowhere (ADR 0045).
    if let Some(name_span) = def.name_span {
        diag = diag.label(name_span, format!("`{}` is declared here", def.name));
    }
    if !def.reachable_from(module) {
        diag.help(format!(
            "`{}` is not reachable here, so none of its variants can be named (ADR 0050)",
            def.name
        ))
    } else if names.is_empty() {
        diag.help(format!("`{}` has no variants", def.name))
    } else {
        diag.help(format!("its variants are {}", names.join(", ")))
    }
}

/// `, such as `E::V``, naming the first variant of `def` as it is
/// written (`.V` for a made enum, ADR 0140), with `(...)` if it has a payload;
/// empty without variants.
fn such_as_variant(def: &hir::EnumDef) -> String {
    match def.variants.first() {
        Some(variant) if variant.payload.is_empty() => {
            format!(", such as `{}`", def.variant_to_write(0))
        }
        Some(_) => format!(", such as `{}(...)`", def.variant_to_write(0)),
        None => String::new(),
    }
}

/// `diag`, a `ty::no-fields` for a value of type `ty`, with a help on
/// payload values if `ty` is an enum with payloads (ADR 0039).
fn payload_values_help(diag: Diagnostic, ty: Ty) -> Diagnostic {
    match ty {
        Ty::Enum(EnumTy { payloads: true, .. }) => diag.help(
            "the values of an enum's payload have no names, and are reached only by patterns (ADR 0039, 0040)",
        ),
        _ => diag,
    }
}

/// The types an operator accepts.
#[derive(Clone, Copy)]
enum Operands {
    Int,
    IntOrBool,
    /// `==` and `!=`
    Equatable,
    /// `<`, `<=`, `>`, `>=`
    Ordered,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_and_error_coerce_to_anything() {
        let u8_ = Ty::Int(IntTy::U8);
        assert!(coerces(Ty::Never, u8_));
        assert!(coerces(Ty::Error, Ty::Unit));
        assert!(coerces(u8_, Ty::Error));
        assert!(!coerces(Ty::Int(IntTy::U32), u8_));
        assert!(!coerces(Ty::Unit, Ty::Never));
    }

    #[test]
    fn mut_pointers_coerce_to_const() {
        let u8_ = Ty::Int(IntTy::U8);
        let mut_ = Ty::ptr(true, false, u8_);
        let const_ = Ty::ptr(false, false, u8_);
        assert!(coerces(mut_, const_));
        assert!(!coerces(const_, mut_));
        // Volatility never changes implicitly.
        assert!(!coerces(mut_, Ty::ptr(false, true, u8_)));
        // Only the outermost pointer converts.
        assert!(coerces(
            Ty::ptr(true, false, mut_),
            Ty::ptr(false, false, mut_)
        ));
        assert!(!coerces(
            Ty::ptr(true, false, mut_),
            Ty::ptr(true, false, const_)
        ));
    }

    #[test]
    fn mut_references_coerce_to_shared() {
        let u8_ = Ty::Int(IntTy::U8);
        let mut_ = Ty::reference(true, false, u8_);
        let shared = Ty::reference(false, false, u8_);
        assert!(coerces(mut_, shared));
        assert!(shares(mut_, shared));
        // Never the other way, and a reference is not its own conversion.
        assert!(!coerces(shared, mut_));
        assert!(!shares(shared, shared));
        assert!(!shares(mut_, mut_));
        // Not to another referent, nor to or from a raw pointer.
        assert!(!coerces(
            mut_,
            Ty::reference(false, false, Ty::Int(IntTy::I8))
        ));
        assert!(!coerces(mut_, Ty::ptr(false, false, u8_)));
        assert!(!coerces(Ty::ptr(true, false, u8_), shared));
        // Only the outermost reference converts.
        assert!(coerces(
            Ty::reference(true, false, mut_),
            Ty::reference(false, false, mut_)
        ));
        assert!(!coerces(
            Ty::reference(true, false, mut_),
            Ty::reference(false, false, shared)
        ));
    }

    /// A volatile reference converts as one that is not does, and only to a
    /// volatile one (ADR 0110): `&mut volatile T` to `&volatile T`, never the
    /// other way round in volatility.
    #[test]
    fn volatile_references_coerce_as_the_others_do() {
        let u8_ = Ty::Int(IntTy::U8);
        let reference = Ty::reference;
        let mut_ = reference(true, true, u8_);
        let shared = reference(false, true, u8_);
        assert!(coerces(mut_, shared));
        assert!(shares(mut_, shared));
        assert!(!coerces(shared, mut_));
        assert!(!shares(shared, shared));
        // Volatility is never added or removed, in either direction, shared or
        // mutable.
        for (from, to) in [
            (reference(false, false, u8_), shared),
            (shared, reference(false, false, u8_)),
            (reference(true, false, u8_), mut_),
            (mut_, reference(true, false, u8_)),
            (reference(true, false, u8_), shared),
            (mut_, reference(false, false, u8_)),
        ] {
            assert!(!coerces(from, to), "{from} to {to}");
        }
        // Nor from or to a volatile pointer.
        assert!(!coerces(mut_, Ty::ptr(false, true, u8_)));
        assert!(!coerces(Ty::ptr(true, true, u8_), shared));
    }

    #[test]
    fn array_pointers_coerce_to_slices() {
        let u8_ = Ty::Int(IntTy::U8);
        let array = Ty::array(u8_, 4);
        let slice = Ty::slice(u8_);
        let ptr = |mutable, volatile, pointee| Ty::ptr(mutable, volatile, pointee);
        assert!(coerces(ptr(false, false, array), ptr(false, false, slice)));
        assert!(coerces(ptr(true, false, array), ptr(true, false, slice)));
        assert!(coerces(ptr(true, false, array), ptr(false, false, slice)));
        assert!(coerces(ptr(true, true, array), ptr(false, true, slice)));
        assert!(coerces(ptr(true, false, slice), ptr(false, false, slice)));
        // Never to `*mut`, nor changing volatility or the elements.
        assert!(!coerces(ptr(false, false, array), ptr(true, false, slice)));
        assert!(!coerces(ptr(false, true, array), ptr(false, false, slice)));
        assert!(!coerces(ptr(false, false, array), ptr(false, true, slice)));
        let u16_slice = Ty::slice(Ty::Int(IntTy::U16));
        assert!(!coerces(
            ptr(false, false, array),
            ptr(false, false, u16_slice)
        ));
        // Only the outermost pointer converts, and never back.
        assert!(!coerces(
            ptr(false, false, ptr(false, false, array)),
            ptr(false, false, ptr(false, false, slice))
        ));
        assert!(!coerces(ptr(false, false, slice), ptr(false, false, array)));
    }

    #[test]
    fn array_references_coerce_to_slice_references() {
        let u8_ = Ty::Int(IntTy::U8);
        let array = Ty::array(u8_, 4);
        let slice = Ty::slice(u8_);
        let reference = |mutable, referent| Ty::reference(mutable, false, referent);
        assert!(unsizes(reference(false, array), reference(false, slice)));
        assert!(unsizes(reference(true, array), reference(true, slice)));
        assert!(unsizes(reference(true, array), reference(false, slice)));
        assert!(coerces(reference(true, array), reference(false, slice)));
        // Never to `&mut` from `&`, nor to another element, nor back.
        assert!(!coerces(reference(false, array), reference(true, slice)));
        let u16_slice = Ty::slice(Ty::Int(IntTy::U16));
        assert!(!coerces(
            reference(false, array),
            reference(false, u16_slice)
        ));
        assert!(!coerces(reference(false, slice), reference(false, array)));
        // Not to or from a raw pointer, and only the outermost converts.
        assert!(!coerces(
            reference(false, array),
            Ty::ptr(false, false, slice)
        ));
        assert!(!coerces(
            Ty::ptr(false, false, array),
            reference(false, slice)
        ));
        assert!(!coerces(
            reference(false, reference(false, array)),
            reference(false, reference(false, slice))
        ));
    }

    /// A volatile reference to an array converts to the volatile reference to
    /// the slice of its elements, of the same volatility only (ADR 0110).
    #[test]
    fn volatile_array_references_coerce_to_volatile_slice_references() {
        let u8_ = Ty::Int(IntTy::U8);
        let array = Ty::array(u8_, 4);
        let slice = Ty::slice(u8_);
        let reference = Ty::reference;
        assert!(coerces(
            reference(false, true, array),
            reference(false, true, slice)
        ));
        assert!(coerces(
            reference(true, true, array),
            reference(true, true, slice)
        ));
        assert!(coerces(
            reference(true, true, array),
            reference(false, true, slice)
        ));
        // Never changing volatility, nor to `&mut` from `&`.
        assert!(!coerces(
            reference(false, true, array),
            reference(false, false, slice)
        ));
        assert!(!coerces(
            reference(false, false, array),
            reference(false, true, slice)
        ));
        assert!(!coerces(
            reference(true, true, array),
            reference(false, false, slice)
        ));
        assert!(!coerces(
            reference(false, true, array),
            reference(true, true, slice)
        ));
    }
}
