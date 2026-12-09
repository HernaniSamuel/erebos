//! Which types are linear (ADR 0094, 0101), and where a linear value may not
//! be held: a static, an array or slice, a place reached through a pointer.

use std::collections::HashSet;

use crate::diag::Diagnostic;
use crate::hir::{self, Block, EnumId, Expr, ExprKind, Fn, Stmt, StructId, TakenBranches, Ty};
use crate::query::{Queries, ReportScope};
use crate::span::Span;

use super::Checker;
use super::place::Through;

/// The arrays and slices of linear elements reported so far, normalized:
/// those written and those an expression made (ADR 0101). Each is reported
/// once, at the first place. Its number here numbers the report among the
/// candidates for it (`Diagnostics::push_candidate`).
#[derive(Default)]
pub struct LinearArrays(Vec<LinearArray>);

/// One of [`LinearArrays`], with the first of the places found for its report
/// so far, and whether that is one checked on demand: in a branch of an `if
/// comptime`, in a requirement or in a type that a query may compute.
struct LinearArray {
    ty: Ty,
    place: Place,
    on_demand: bool,
}

/// A place of a `ty::linear-array`, in the order of "the first place": written
/// in code that no instance has, then written in the code of instances, each
/// by its number in `Hir::array_types`, the order lowering met them in; then
/// made by an expression.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Outside(usize),
    Instance(usize),
    Made,
}

impl Place {
    fn rank(self) -> (u8, usize) {
        match self {
            Place::Outside(index) => (0, index),
            Place::Instance(index) => (1, index),
            Place::Made => (2, 0),
        }
    }
}

impl LinearArrays {
    /// Whether to report `ty` at `place`, `on_demand` if it is written in a
    /// branch of an `if comptime`, in a requirement or in a type that a query
    /// may compute; if so, the number of the report. The first call for a
    /// type reports it. A later one reports it too if its place comes
    /// earlier than the one kept, or the same and its place or the one kept is
    /// on demand: a branch is reported when its body is checked, a requirement
    /// when a call asks for its verdict and a queried type when a query or an
    /// instance does, which depends on what is needed first (ADR 0143, 0148,
    /// 0149), so the order of the calls says nothing of the order of the
    /// places. Nor does it within the members of a made type, where the types
    /// that its members compute are reported before the arrays written in
    /// them (`report_types_of`): an array in a ring of made types is made
    /// from a use before it is written. Two instances of one branch both
    /// report it, and the final pass keeps the one of the first chain.
    fn candidate(&mut self, ty: Ty, place: Place, on_demand: bool) -> Option<usize> {
        let found = (self.0.iter_mut().enumerate()).find(|(_, array)| array.ty == ty);
        let Some((report, array)) = found else {
            self.0.push(LinearArray {
                ty,
                place,
                on_demand,
            });
            return Some(self.0.len() - 1);
        };
        if place > array.place || (place == array.place && !(on_demand || array.on_demand)) {
            return None;
        }
        array.place = place;
        array.on_demand = on_demand;
        Some(report)
    }
}

/// Whether the values of `ty` are linear (ADR 0101): a struct declared
/// `#[linear]`, or a type that holds one by value, as a field of a struct,
/// a payload value of an enum (`Option(T)` and `Result(T, E)` included, as
/// written or normalized), or the element of an array or of a slice. A
/// pointer is not linear, whatever it points to. Computed from the parts,
/// unlike copy: nothing but `#[linear]` is declared.
///
/// A type whose layout is a cycle is `ty::cycle`, reported where the layout
/// is asked for; here a struct or an enum met again while its own parts are
/// looked into counts for nothing, so that the walk ends.
pub fn is_linear(q: &Queries, ty: Ty) -> bool {
    Walk {
        q,
        arrays: true,
        seen: HashSet::new(),
    }
    .linear(ty)
}

/// `is_linear`, but an array or a slice never makes a type linear: one with
/// linear elements is `ty::linear-array`, reported where it is written or
/// made, so the types that hold it are not reported again (ADR 0101). It
/// decides which arrays are in error, and which statics and writes through a
/// pointer: `[Transfer; 2]` is one error, not also a static of a linear type.
fn is_linear_outside_arrays(q: &Queries, ty: Ty) -> bool {
    Walk {
        q,
        arrays: false,
        seen: HashSet::new(),
    }
    .linear(ty)
}

/// A struct or an enum whose parts are being looked into, or were.
#[derive(PartialEq, Eq, Hash)]
enum Open {
    Struct(StructId),
    Enum(EnumId),
}

struct Walk<'q, 'h> {
    q: &'q Queries<'h>,
    /// Whether an array or a slice of a linear type is linear.
    arrays: bool,
    /// The structs and enums looked into already, each once.
    seen: HashSet<Open>,
}

impl Walk<'_, '_> {
    /// Whether a `#[linear]` struct is reached from `ty` by value. The
    /// types to look at are on a list of their own, not one call of Rust
    /// for each, so a chain of structs holding structs is walked in the
    /// stack of one call (ADR 0129).
    fn linear(&mut self, ty: Ty) -> bool {
        let mut todo = vec![ty];
        while let Some(ty) = todo.pop() {
            match ty {
                Ty::Struct(s) => {
                    let def = self.q.struct_def(s.id);
                    if def.linear.is_some() {
                        return true;
                    }
                    if self.seen.insert(Open::Struct(s.id)) {
                        todo.extend(def.fields.iter().map(|field| field.ty));
                    }
                }
                Ty::Enum(e) if e.payloads => {
                    if self.seen.insert(Open::Enum(e.id)) {
                        let def = self.q.enum_def(e.id);
                        let payloads = def.variants.iter().flat_map(|variant| &variant.payload);
                        todo.extend(payloads.map(|payload| payload.ty));
                    }
                }
                Ty::Applied(applied) => todo.extend(applied.args.iter().copied()),
                Ty::Computed(id) => todo.extend(self.q.computed_type_if_known(id)),
                Ty::Array(elem, _) | Ty::Slice(elem) => {
                    if self.arrays {
                        todo.push(*elem);
                    }
                }
                Ty::Unit
                | Ty::Never
                | Ty::Bool
                | Ty::Int(_)
                | Ty::Ptr(_)
                | Ty::Ref(_)
                | Ty::BitStruct(_)
                | Ty::Enum(_)
                | Ty::Peripheral(_)
                | Ty::Type
                | Ty::Error => {}
            }
        }
        false
    }
}

/// The element type of `ty`, if it is an array or a slice whose elements are
/// linear, apart from arrays (`is_linear_outside_arrays`): the types
/// `ty::linear-array` is about.
fn linear_elements(q: &Queries, ty: Ty) -> Option<Ty> {
    match ty {
        Ty::Array(elem, _) | Ty::Slice(elem) if is_linear_outside_arrays(q, *elem) => Some(*elem),
        _ => None,
    }
}

/// Whether `ty` is an array or a slice whose elements are linear, apart from
/// arrays: the type `ty::linear-array` rejects. A body whose types reach one
/// is not lowered to MIR, where rule L3 would not hold (ADR 0103).
pub fn has_linear_elements(q: &Queries, ty: Ty) -> bool {
    linear_elements(q, ty).is_some()
}

/// Appends to `out`, once each, the arrays and slices of linear elements in
/// `ty` and in the types it reaches: through arrays, fields, payload values
/// and pointees (ADR 0101). Types are normalized on the way.
fn arrays_reached(q: &mut Queries, ty: Ty, out: &mut Vec<Ty>) {
    Reach {
        q,
        seen: HashSet::new(),
        out,
    }
    .visit(ty);
}

struct Reach<'q, 'h, 'o> {
    q: &'q mut Queries<'h>,
    /// The structs and enums looked into already, each once: what they
    /// reach is in `out` after the first time.
    seen: HashSet<Open>,
    out: &'o mut Vec<Ty>,
}

/// What `Reach::visit` has still to do.
enum Reached {
    /// Look into a type.
    Visit(Ty),
    /// An array or a slice, once its element was looked into: it is in `out`
    /// after the arrays it holds.
    Array(Ty),
}

impl Reach<'_, '_, '_> {
    /// The types to look into are on a list of their own, not one call of
    /// Rust for each, so a chain of structs holding structs is walked in the
    /// stack of one call (ADR 0129); their parts are pushed in reverse, so
    /// that `out` is in the order a call for each would give.
    fn visit(&mut self, ty: Ty) {
        let mut todo = vec![Reached::Visit(ty)];
        while let Some(next) = todo.pop() {
            let ty = match next {
                Reached::Visit(ty) => self.q.normalize(ty),
                Reached::Array(ty) => {
                    if linear_elements(self.q, ty).is_some() && !self.out.contains(&ty) {
                        self.out.push(ty);
                    }
                    continue;
                }
            };
            match ty {
                Ty::Array(elem, _) | Ty::Slice(elem) => {
                    todo.push(Reached::Array(ty));
                    todo.push(Reached::Visit(*elem));
                }
                Ty::Ptr(ptr) => todo.push(Reached::Visit(*ptr.pointee)),
                Ty::Struct(s) if self.seen.insert(Open::Struct(s.id)) => {
                    // A made struct whose members are being computed has no
                    // fields yet: the walk got to it through a pointer from
                    // one of its own parts (`*const Self` through the types
                    // that point back). Its members are reported when they
                    // are done, which reaches what it reaches.
                    let Some(fields) = self.q.struct_def(s.id).fields.computed() else {
                        continue;
                    };
                    todo.extend(fields.iter().rev().map(|field| Reached::Visit(field.ty)));
                }
                Ty::Enum(e) if e.payloads && self.seen.insert(Open::Enum(e.id)) => {
                    // A made enum being computed, as a struct is above.
                    let Some(variants) = self.q.enum_def(e.id).variants.computed() else {
                        continue;
                    };
                    let payloads = variants.iter().flat_map(|variant| &variant.payload);
                    let payloads: Vec<_> = payloads.collect();
                    todo.extend(payloads.iter().rev().map(|p| Reached::Visit(p.ty)));
                }
                _ => {}
            }
        }
    }
}

/// `ty::linear-array` for `ty`, an array or a slice of `elem`, without
/// labels.
fn array_diag(ty: Ty, elem: Ty) -> Diagnostic {
    Diagnostic::error(
        "ty::linear-array",
        format!("`{ty}` has elements of the linear type `{elem}`"),
    )
}

/// What `ty::linear-array` suggests instead.
const ARRAY_HELP: &str = "no element of an array or a slice is ever moved out (ADR 0097, 0100), so none could be consumed, only forgotten; keep each linear value in a variable of its own, or in a field of a struct (ADR 0101)";

/// Reports, once per type, at the first place it is written, the arrays and the slices behind a
/// pointer whose elements are linear, which HIR lowering recorded
/// (ADR 0101). A type with such an array inside is reported at the array
/// only: `[[Transfer; 2]; 2]` once. The types are remembered, with where
/// each was reported (`LinearArrays`), so that no expression is reported for
/// making one of them (`report_made_arrays`). Returns whether `reach` takes
/// one, reported by this call or not.
pub fn report_linear_arrays(q: &mut Queries, reach: ReportScope) -> bool {
    let hir = q.hir;
    let mut found = false;
    for (index, &(span, written)) in hir.array_types.iter().enumerate() {
        if !q.reaches(span, reach) {
            continue;
        }
        // Not normalized before it is known to be an error: evaluating the
        // lengths of every array written would change when, and where, a
        // length that cycles is reported.
        if linear_elements(q, written).is_none() {
            continue;
        }
        let ty = q.normalize(written);
        let Some(elem) = linear_elements(q, ty) else {
            continue;
        };
        found = true;
        // Once per type, at the first place it is written (ADR 0101).
        let place = if q.is_outside_instances(span) {
            Place::Outside(index)
        } else {
            Place::Instance(index)
        };
        let on_demand = q.comptime_branch_at(span).is_some()
            || q.is_written_in_requirement(span)
            || q.is_written_in_queried_type(span);
        let Some(report) = q.linear_arrays.candidate(ty, place, on_demand) else {
            continue;
        };
        let diag = array_diag(ty, elem)
            .label(span, format!("its elements are linear, of type `{elem}`"))
            .help(ARRAY_HELP);
        q.diags.push_candidate(diag, report, place.rank());
    }
    found
}

/// Reports each array or slice of linear elements that `ty`, the type
/// computed at `span` that its use needs a layout of, is or reaches, unless it
/// was reported at another place: `size_of(T)` with `T = [L; 2]`, where nothing
/// wrote the array as a type (ADR 0101). Once per type, as the arrays that are
/// written or made by an expression are.
pub fn report_computed_arrays(q: &mut Queries, ty: Ty, span: Span) {
    // An array of linear elements needs a linear struct.
    if !(0..q.struct_count()).any(|id| q.struct_def(StructId(id as u32)).linear.is_some()) {
        return;
    }
    let mut reached = Vec::new();
    arrays_reached(q, ty, &mut reached);
    for array in reached {
        // Every type reached has linear elements.
        let Some(elem) = linear_elements(q, array) else {
            continue;
        };
        let Some(report) = q.linear_arrays.candidate(array, Place::Made, false) else {
            continue;
        };
        let diag = array_diag(array, elem)
            .label(span, format!("its elements are linear, of type `{elem}`"))
            .help(ARRAY_HELP);
        q.diags.push_candidate(diag, report, Place::Made.rank());
    }
}

/// Reports each static, `extern static` included, whose type is linear, at
/// its type (ADR 0101). An array of linear elements, alone or inside the
/// type, is `ty::linear-array`.
pub fn report_linear_statics(q: &mut Queries) {
    let hir = q.hir;
    for def in &hir.statics {
        if !is_linear_outside_arrays(q, def.ty) {
            continue;
        }
        let ty = q.normalize(def.ty);
        let what = if def.mutable { "static mut" } else { "static" };
        q.diags.push(
            Diagnostic::error(
                "ty::linear-static",
                format!("the {what} `{}` is of the linear type `{ty}`", def.path),
            )
            .label(def.ty_span, format!("`{ty}` is linear"))
            .help("the value a static holds is never moved out (ADR 0094), so it could only be overwritten, which forgets it; keep it in a variable and pass it on; a context owns a static's value by being the only one to reach it, and nothing moves out of a static (ADR 0094, 0115)"),
        );
    }
}

impl Checker<'_, '_> {
    /// `end(operand)`, built in (ADR 0102): of type `()`. The operand is read
    /// whole, so it is moved as any value is (`ty::move-out-of-place` for a
    /// place it cannot be moved out of), and must be a value of a `#[linear]`
    /// struct (`ty::end-type`) whose fields are all visible in the module of
    /// `f`, as for a struct literal (`ty::end-private-field`, ADR 0050).
    pub(super) fn end(&mut self, f: &Fn, expr: &Expr, operand: &Expr) {
        let ty = self.check(f, operand, None);
        if matches!(ty, Ty::Never | Ty::Error) {
            return;
        }
        let hir = self.hir;
        let linear_struct = match ty {
            Ty::Struct(s) if self.q.struct_def(s.id).linear.is_some() => s,
            _ => {
                let help = if is_linear(self.q, ty) {
                    format!(
                        "`{ty}` holds a linear value but is not a `#[linear]` struct itself: take the value out of it, with `match` or by moving the field, and end that; only a `#[linear]` struct is ended (ADR 0102)"
                    )
                } else if let Ty::Struct(_) = ty {
                    format!(
                        "`{ty}` is not marked `#[linear]`, so its values need no ending: they can be let go; mark the struct `#[linear]` if each value must be consumed (ADR 0101, 0102)"
                    )
                } else {
                    "`end(e)` ends a value of a `#[linear]` struct, the only values that must be consumed (ADR 0101, 0102)".to_owned()
                };
                self.q.diags.push(
                    Diagnostic::error(
                        "ty::end-type",
                        format!("`end` takes a value of a `#[linear]` struct, found `{ty}`"),
                    )
                    .label(operand.span, format!("`{ty}` is not a `#[linear]` struct"))
                    .help(help),
                );
                return;
            }
        };
        let def = self.q.struct_def(linear_struct.id);
        let hidden = (def.fields.iter().enumerate())
            .find(|(index, _)| !hir.field_visible(def, *index, f.module));
        let Some((_, field)) = hidden else {
            return;
        };
        let mut diag = Diagnostic::error(
            "ty::end-private-field",
            format!(
                "cannot end a `{ty}` here: its field `{}` is not visible",
                field.name
            ),
        )
        .label(expr.span, "cannot end it here");
        diag = match field.vis {
            hir::Visibility::Private => diag
                .label(field.span, "declared here without `pub`")
                .help(format!(
                    "whoever may build a value may end it (ADR 0102), and a private field is visible only in {} and the modules inside it: end it there, with a function that takes the value, or declare the field `pub` (ADR 0050)",
                    hir.module(def.module).describe()
                )),
            hir::Visibility::Pub => diag
                .label(def.name_span, format!("`{ty}` is declared here"))
                .help(format!(
                    "a `pub` field is visible wherever a path can name its struct, and none written in {} can name `{ty}`; whoever may build a value may end it (ADR 0050, 0102)",
                    hir.module(f.module).describe()
                )),
        };
        self.q.diags.push(diag);
    }

    /// `ty::linear-through-pointer` for the assignment `expr`, if it moves a
    /// value of the linear type `value` into a place reached through a pointer
    /// or a reference (`*p = v`, `p[i] = v`, `(*p).f = v`, `*r = v`): the
    /// value could never be moved back out (ADR 0097, 0101, 0105). An array of
    /// linear elements was reported at its type, and does not count here.
    pub(super) fn check_linear_write(&mut self, expr: &Expr, through: Option<Through>, value: Ty) {
        let Some(through) = through else { return };
        if !is_linear_outside_arrays(self.q, value) {
            return;
        }
        let (through, the) = match through {
            Through::Pointer => ("a pointer", "the pointer"),
            Through::Reference => ("a reference", "the reference"),
        };
        self.q.diags.push(
            Diagnostic::error(
                "ty::linear-through-pointer",
                format!("cannot move a value of the linear type `{value}` into a place reached through {through}"),
            )
            .label(expr.span, format!("`{value}` is linear"))
            .help(format!("a value put there could never be moved out again (ADR 0097), so it would be forgotten; keep the value in a variable, or write its copy fields through {the} (ADR 0101)")),
        );
    }

    /// Reports the arrays and slices of linear elements that the type of an
    /// expression of `body` reaches and that nothing else wrote or made
    /// already: the expression is where the type arises, and is reported once
    /// per type (ADR 0101). The operands come first, so an expression whose
    /// type came from an operand is not reported, nor one whose type came
    /// from a declaration (a variable, a call): it was written, and reported
    /// at the type.
    pub(super) fn report_made_arrays(&mut self, body: &Block) {
        // An array of linear elements needs a linear struct.
        let q = &*self.q;
        if !(0..q.struct_count()).any(|id| q.struct_def(StructId(id as u32)).linear.is_some()) {
            return;
        }
        self.made_in_block(body);
    }

    fn made_in_block(&mut self, block: &Block) {
        for stmt in &block.stmts {
            match stmt {
                Stmt::Let { init, .. } => self.made(init),
                Stmt::Expr { expr, .. } => self.made(expr),
            }
        }
        if let Some(tail) = &block.tail {
            self.made(tail);
        }
    }

    fn made(&mut self, expr: &Expr) {
        let mut operands: Vec<&Expr> = Vec::new();
        let mut blocks: Vec<&Block> = Vec::new();
        let taken = self.q.tables[self.instance].taken();
        operands_of(expr, taken, &mut operands, &mut blocks);
        for operand in operands {
            self.made(operand);
        }
        for block in blocks {
            self.made_in_block(block);
        }
        let ty = self.q.tables[self.instance].expr_ty(expr.id);
        let mut reached = Vec::new();
        arrays_reached(self.q, ty, &mut reached);
        for array in reached {
            // Every type reached has linear elements.
            let Some(elem) = linear_elements(self.q, array) else {
                continue;
            };
            let Some(report) = self.q.linear_arrays.candidate(array, Place::Made, false) else {
                continue;
            };
            let diag = array_diag(array, elem)
                .label(
                    expr.span,
                    format!("makes `{array}`, whose elements are linear"),
                )
                .help(ARRAY_HELP);
            self.q
                .diags
                .push_candidate(diag, report, Place::Made.rank());
        }
    }
}

/// The expressions directly inside `expr`, and its blocks, in source order:
/// of an `if comptime`, those of the code that was checked, as `taken` says.
fn operands_of<'a>(
    expr: &'a Expr,
    taken: &TakenBranches,
    operands: &mut Vec<&'a Expr>,
    blocks: &mut Vec<&'a Block>,
) {
    match &expr.kind {
        ExprKind::Int(_)
        | ExprKind::Byte(_)
        | ExprKind::ByteString(_)
        | ExprKind::Bool(_)
        | ExprKind::Unit
        | ExprKind::TypeValue(_)
        | ExprKind::NotAType(_)
        | ExprKind::SizeOf(_)
        | ExprKind::AlignOf(_)
        | ExprKind::OffsetOf(..)
        | ExprKind::CompileError { .. }
        | ExprKind::Const(_)
        | ExprKind::Static(_)
        | ExprKind::Peripheral(_)
        | ExprKind::Variant(_, _, None)
        | ExprKind::ContextVariant(_, _, None)
        | ExprKind::MadeVariant(_, _, None)
        | ExprKind::TypePath { args: None, .. }
        | ExprKind::Local(_)
        | ExprKind::ComptimeParam(_)
        | ExprKind::MadeType(_)
        | ExprKind::Continue { .. }
        | ExprKind::Break { value: None, .. }
        | ExprKind::Return(None) => {}
        ExprKind::Break { value: Some(e), .. }
        | ExprKind::Return(Some(e))
        | ExprKind::Repeat(e, _)
        | ExprKind::Field(e, _, _)
        | ExprKind::Assert(e, None, _)
        | ExprKind::Len(e)
        | ExprKind::End(e)
        | ExprKind::TypeQuery(_, e)
        | ExprKind::Comptime(e)
        | ExprKind::PtrTy { pointee: e, .. }
        | ExprKind::Try(e, _)
        | ExprKind::Unary(_, e)
        | ExprKind::Deref(e)
        | ExprKind::Cast(e, _, _)
        | ExprKind::AddrOf { place: e, .. }
        | ExprKind::Ref { place: e, .. } => operands.push(e),
        ExprKind::MemberQuery { ty, index, .. } => {
            operands.push(ty);
            operands.extend(index.as_deref());
        }
        ExprKind::Call { args, .. }
        | ExprKind::Array(args)
        | ExprKind::AppliedTy(_, args)
        | ExprKind::Variant(_, _, Some(args))
        | ExprKind::MadeVariant(_, _, Some(args))
        | ExprKind::TypePath {
            args: Some(args), ..
        }
        | ExprKind::ContextVariant(_, _, Some(args)) => operands.extend(args),
        ExprKind::TypeLit { fields, .. } => {
            operands.extend(fields.iter().map(|(_, _, value)| value));
        }
        ExprKind::MethodCall { receiver, args, .. } => {
            operands.push(receiver);
            operands.extend(args);
        }
        ExprKind::StructLit(_, fields) | ExprKind::MadeStructLit(_, fields) => {
            operands.extend(fields.iter().map(|(_, value)| value));
        }
        ExprKind::BitStructLit(_, fields, _) => {
            operands.extend(fields.iter().map(|(_, _, value)| value));
        }
        ExprKind::Subslice { base, from, to, .. } => {
            operands.push(base);
            operands.extend(from.as_deref());
            operands.extend(to.as_deref());
        }
        ExprKind::Binary(_, a, b, _)
        | ExprKind::Index(a, b, _)
        | ExprKind::Slice(a, b)
        | ExprKind::Assert(a, Some(b), _)
        | ExprKind::Logical(_, a, b)
        | ExprKind::Assign(a, b)
        | ExprKind::CompoundAssign(_, a, b, _) => {
            operands.push(a);
            operands.push(b);
        }
        ExprKind::Block(b) | ExprKind::Critical(b) | ExprKind::Unsafe(b) => {
            blocks.push(b);
        }
        ExprKind::Loop { variant, body } => {
            operands.extend(variant.iter().map(|v| &v.expr));
            blocks.push(body);
        }
        // Each expression inside an operand, however deep: the operands of
        // `asm` have no types of their own to look at.
        ExprKind::Asm(asm) => {
            for operand in &asm.operands {
                operand.walk_checked(taken, &mut |e| operands.push(e));
            }
        }
        ExprKind::If {
            cond, then, else_, ..
        } => {
            operands.push(cond);
            let (then, else_) = taken.branches(expr.id, then, else_.as_deref());
            blocks.extend(then);
            operands.extend(else_);
        }
        ExprKind::While {
            cond,
            variant,
            body,
        } => {
            operands.push(cond);
            operands.extend(variant.iter().map(|v| &v.expr));
            blocks.push(body);
        }
        ExprKind::For {
            start, end, body, ..
        } => {
            operands.push(start);
            operands.push(end);
            blocks.push(body);
        }
        ExprKind::Match {
            scrutinee, arms, ..
        } => {
            operands.push(scrutinee);
            operands.extend(arms.iter().map(|arm| &arm.body));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::{Applied, BuiltinEnum, Hir, IntTy, StructTy};
    use crate::target::DEFAULT;

    /// The program the tests ask about: `Transfer` is the marked struct.
    const SOURCE: &str = "\
#[linear]
pub struct Transfer { channel: u32 }
#[linear]
struct Token {}
struct Plain { a: u8 }
struct Holder { n: u8, t: Transfer }
struct Outer { inner: Holder }
enum Slot: u8 { Full(u8, Transfer) = 0, Empty = 1 }
enum Free: u8 { Value(u8) = 0, Nothing = 1 }
struct InSlot { slot: Slot }
struct Loop { again: Loop, n: u8 }
struct LoopHolding { again: LoopHolding, t: Transfer }
struct Ring { next: Link }
struct Link { back: Ring }
struct Aim { to: *const Transfer, many: *const [Transfer] }
struct Table { slots: [Transfer; 2], n: u8 }
struct Rows { grid: [[Transfer; 2]; 3] }
struct Chain { next: *const Chain, again: [Transfer; 4] }
enum Cell: u8 { Row([Transfer; 5]) = 0, Gap = 1 }
entry fn main() -> ! { loop {} }
panic fn on_panic() -> ! { loop {} }
";

    fn hir() -> Hir {
        crate::driver::hir_of(SOURCE).expect("the program is well formed")
    }

    fn struct_ty(hir: &Hir, name: &str) -> Ty {
        let (index, def) = (hir.structs.iter().enumerate())
            .find(|(_, def)| def.name == name)
            .unwrap_or_else(|| panic!("no struct {name}"));
        Ty::Struct(StructTy {
            id: StructId(index as u32),
            name: Box::leak(def.name.clone().into_boxed_str()),
        })
    }

    fn enum_ty(hir: &Hir, name: &str) -> Ty {
        let def = hir
            .enums
            .iter()
            .find(|def| def.name == name)
            .unwrap_or_else(|| panic!("no enum {name}"));
        Ty::Enum(def.ty)
    }

    fn applied(builtin: BuiltinEnum, args: &[Ty]) -> Ty {
        Ty::Applied(Applied {
            builtin,
            args: Box::leak(args.to_vec().into_boxed_slice()),
        })
    }

    #[test]
    fn a_marked_struct_is_linear_and_a_plain_one_is_not() {
        let hir = hir();
        let q = Queries::new(&hir, DEFAULT);
        assert!(is_linear(&q, struct_ty(&hir, "Transfer")));
        assert!(!is_linear(&q, struct_ty(&hir, "Plain")));
        assert!(!is_linear(&q, Ty::Int(IntTy::U32)));
        assert!(!is_linear(&q, Ty::Unit));
    }

    #[test]
    fn a_marked_struct_without_fields_is_linear() {
        let hir = hir();
        let q = Queries::new(&hir, DEFAULT);
        assert!(is_linear(&q, struct_ty(&hir, "Token")));
    }

    #[test]
    fn a_struct_or_an_enum_holding_a_linear_value_is_linear() {
        let hir = hir();
        let q = Queries::new(&hir, DEFAULT);
        assert!(is_linear(&q, struct_ty(&hir, "Holder")));
        // Through two structs.
        assert!(is_linear(&q, struct_ty(&hir, "Outer")));
        // An enum with a linear payload value, and a struct holding it.
        assert!(is_linear(&q, enum_ty(&hir, "Slot")));
        assert!(is_linear(&q, struct_ty(&hir, "InSlot")));
        // An enum without a linear payload value.
        assert!(!is_linear(&q, enum_ty(&hir, "Free")));
    }

    #[test]
    fn option_and_result_of_a_linear_type_are_linear() {
        let hir = hir();
        let mut q = Queries::new(&hir, DEFAULT);
        let transfer = struct_ty(&hir, "Transfer");
        let plain = struct_ty(&hir, "Plain");
        let u8_ty = Ty::Int(IntTy::U8);
        let cases = [
            (applied(BuiltinEnum::Option, &[transfer]), true),
            (applied(BuiltinEnum::Option, &[plain]), false),
            (applied(BuiltinEnum::Result, &[transfer, u8_ty]), true),
            (applied(BuiltinEnum::Result, &[u8_ty, transfer]), true),
            (applied(BuiltinEnum::Result, &[u8_ty, plain]), false),
            // Nested.
            (
                applied(
                    BuiltinEnum::Option,
                    &[applied(BuiltinEnum::Option, &[transfer])],
                ),
                true,
            ),
        ];
        for (ty, linear) in cases {
            // As written, and as the enum it is once normalized.
            assert_eq!(is_linear(&q, ty), linear, "{ty}");
            let normal = q.normalize(ty);
            assert_eq!(is_linear(&q, normal), linear, "{normal}");
        }
    }

    #[test]
    fn an_array_or_a_slice_of_a_linear_type_is_linear() {
        let hir = hir();
        let q = Queries::new(&hir, DEFAULT);
        let transfer = struct_ty(&hir, "Transfer");
        let plain = struct_ty(&hir, "Plain");
        assert!(is_linear(&q, Ty::array(transfer, 2)));
        assert!(is_linear(&q, Ty::array(Ty::array(transfer, 2), 2)));
        assert!(is_linear(&q, Ty::slice(transfer)));
        assert!(!is_linear(&q, Ty::array(plain, 2)));
        assert!(!is_linear(&q, Ty::slice(plain)));
    }

    #[test]
    fn a_pointer_to_a_linear_type_is_not_linear() {
        let hir = hir();
        let q = Queries::new(&hir, DEFAULT);
        let transfer = struct_ty(&hir, "Transfer");
        assert!(!is_linear(&q, Ty::ptr(false, false, transfer)));
        assert!(!is_linear(&q, Ty::ptr(true, true, transfer)));
        assert!(!is_linear(
            &q,
            Ty::ptr(false, false, Ty::array(transfer, 4))
        ));
        assert!(!is_linear(&q, Ty::ptr(false, false, Ty::slice(transfer))));
        assert!(!is_linear(&q, struct_ty(&hir, "Aim")));
    }

    #[test]
    fn a_cycle_of_containment_ends() {
        let hir = hir();
        let q = Queries::new(&hir, DEFAULT);
        assert!(!is_linear(&q, struct_ty(&hir, "Loop")));
        assert!(is_linear(&q, struct_ty(&hir, "LoopHolding")));
        assert!(!is_linear(&q, struct_ty(&hir, "Ring")));
        assert!(!is_linear(&q, struct_ty(&hir, "Link")));
    }

    #[test]
    fn an_array_of_linear_elements_does_not_make_a_type_linear_outside_arrays() {
        let hir = hir();
        let q = Queries::new(&hir, DEFAULT);
        let transfer = struct_ty(&hir, "Transfer");
        // As `is_linear` counts them, except for arrays and slices.
        assert!(is_linear_outside_arrays(&q, transfer));
        assert!(is_linear_outside_arrays(&q, struct_ty(&hir, "Holder")));
        assert!(is_linear_outside_arrays(
            &q,
            applied(BuiltinEnum::Option, &[transfer])
        ));
        assert!(!is_linear_outside_arrays(&q, Ty::array(transfer, 2)));
        assert!(!is_linear_outside_arrays(&q, Ty::slice(transfer)));
        assert!(!is_linear_outside_arrays(&q, struct_ty(&hir, "Table")));
        assert!(!is_linear_outside_arrays(&q, enum_ty(&hir, "Cell")));
        assert!(!is_linear_outside_arrays(&q, struct_ty(&hir, "Plain")));
    }

    #[test]
    fn the_elements_of_an_array_are_linear_without_counting_arrays() {
        let hir = hir();
        let q = Queries::new(&hir, DEFAULT);
        let transfer = struct_ty(&hir, "Transfer");
        let holder = struct_ty(&hir, "Holder");
        assert_eq!(linear_elements(&q, Ty::array(transfer, 2)), Some(transfer));
        assert_eq!(linear_elements(&q, Ty::slice(holder)), Some(holder));
        // The inner array is the one in error, not the outer one.
        assert_eq!(
            linear_elements(&q, Ty::array(Ty::array(transfer, 2), 2)),
            None
        );
        assert_eq!(
            linear_elements(&q, Ty::array(struct_ty(&hir, "Plain"), 2)),
            None
        );
        assert_eq!(linear_elements(&q, transfer), None);
    }

    fn reached(q: &mut Queries, ty: Ty) -> Vec<Ty> {
        let mut out = Vec::new();
        arrays_reached(q, ty, &mut out);
        out
    }

    #[test]
    fn the_arrays_a_type_reaches_are_found_through_fields_payloads_and_pointees() {
        let hir = hir();
        let mut q = Queries::new(&hir, DEFAULT);
        let transfer = struct_ty(&hir, "Transfer");
        let two = Ty::array(transfer, 2);
        assert_eq!(reached(&mut q, two), [two]);
        assert_eq!(reached(&mut q, Ty::ptr(false, false, two)), [two]);
        assert_eq!(reached(&mut q, Ty::slice(transfer)), [Ty::slice(transfer)]);
        // A field, and a payload value.
        assert_eq!(reached(&mut q, struct_ty(&hir, "Table")), [two]);
        assert_eq!(
            reached(&mut q, enum_ty(&hir, "Cell")),
            [Ty::array(transfer, 5)]
        );
        // `Option` of one, as written and normalized.
        let option = applied(BuiltinEnum::Option, &[two]);
        assert_eq!(reached(&mut q, option), [two]);
        // Only the innermost array of a nested one.
        assert_eq!(reached(&mut q, struct_ty(&hir, "Rows")), [two]);
        // Types that reach none.
        assert!(reached(&mut q, transfer).is_empty());
        assert!(reached(&mut q, Ty::array(Ty::Int(IntTy::U8), 2)).is_empty());
        assert!(reached(&mut q, struct_ty(&hir, "Holder")).is_empty());
    }

    #[test]
    fn the_walk_through_pointers_to_the_struct_itself_ends() {
        let hir = hir();
        let mut q = Queries::new(&hir, DEFAULT);
        let transfer = struct_ty(&hir, "Transfer");
        let found = reached(&mut q, struct_ty(&hir, "Chain"));
        assert_eq!(found, [Ty::array(transfer, 4)]);
    }

    /// A chain of structs each holding the previous one, with an array of
    /// linear elements at its start, is walked from its end without a call
    /// of Rust for each link (ADR 0129).
    #[test]
    fn a_long_chain_of_structs_is_walked() {
        const LINKS: usize = 4000;
        let mut source = String::from(
            "#[linear]
struct Transfer { channel: u32 }
",
        );
        source += "struct S0 { slots: [Transfer; 2] }
";
        for i in 1..LINKS {
            source += &format!(
                "struct S{i} {{ inner: S{}, tag: u8 }}
",
                i - 1
            );
        }
        source += "entry fn main() -> ! { loop {} }
panic fn on_panic() -> ! { loop {} }
";
        let hir = crate::driver::hir_of(Box::leak(source.into_boxed_str()))
            .expect("the program is well formed");
        let mut q = Queries::new(&hir, DEFAULT);
        let last = struct_ty(&hir, &format!("S{}", LINKS - 1));
        let transfer = struct_ty(&hir, "Transfer");
        // It holds an array of linear values, which is linear only counting arrays.
        assert!(is_linear(&q, last));
        assert!(!is_linear_outside_arrays(&q, last));
        assert_eq!(reached(&mut q, last), [Ty::array(transfer, 2)]);
    }
}
