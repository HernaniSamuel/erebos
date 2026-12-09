//! The check of `unsafe` (ADR 0119): an unsafe operation is allowed only
//! directly inside an `unsafe` block, and every `unsafe` block holds one, or
//! has code that was not checked, which might (ADR 0143).
//!
//! The pass runs on a body once it is typed, and reads the typed body only:
//! whether an operation is unsafe can depend on a type or on the function a
//! method call resolves to, and the blocks are the structure of HIR, which
//! MIR does not keep. Nothing after type checking sees `unsafe`.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use crate::diag::Diagnostic;
use crate::hir::{
    Asm, AsmOperandKind, Block, Expr, ExprKind, Fn, FnId, FnKind, ReceiverKind, StaticId, Stmt,
    TakenBranches, Ty,
};
use crate::query::{InstanceId, Queries};
use crate::span::Span;

/// The unsafe operations an expression can be.
enum Operation {
    /// A call to an `unsafe fn`, by its path (ADR 0119, operation 5).
    CallsUnsafeFn(String),
    /// An `asm` expression outside the body of a `#[naked]` function
    /// (ADR 0119, operation 2).
    Asm,
    /// A call to an `extern fn`, by its path (ADR 0119, operation 3).
    CallsExternFn(String),
    /// A call to a `#[naked]` function, by its path (ADR 0119, operation 3).
    CallsNakedFn(String),
    /// A read, write or borrow of an `extern static`, or of a part of one,
    /// by its path (ADR 0119, operation 4).
    ExternStatic(String, Access),
    /// A read, write or borrow of a place reached through a raw pointer
    /// (ADR 0119, operation 1).
    RawPointer(Access),
}

/// How the expression around a place touches it. A place that only has its
/// address taken (`&raw const`, `&raw mut`) is not touched, and is visited
/// with no `Access`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Read,
    Write,
    /// A compound assignment: both.
    Update,
    /// `&` and `&mut`, and a method call whose receiver is a reference.
    Borrow,
}

impl Access {
    fn gerund(self) -> &'static str {
        match self {
            Access::Read => "reading",
            Access::Write => "writing",
            Access::Update => "reading and writing",
            Access::Borrow => "borrowing",
        }
    }

    /// The verb of "this ... a place", in the present tense.
    fn verb(self) -> &'static str {
        match self {
            Access::Read => "reads",
            Access::Write => "writes",
            Access::Update => "reads and writes",
            Access::Borrow => "borrows",
        }
    }
}

impl Operation {
    /// What the diagnostic says is wrong.
    fn message(&self) -> String {
        match self {
            Operation::CallsUnsafeFn(path) => {
                format!("calling `unsafe fn {path}` needs an `unsafe` block")
            }
            Operation::Asm => "`asm` needs an `unsafe` block".to_owned(),
            Operation::CallsExternFn(path) => {
                format!("calling `extern fn {path}` needs an `unsafe` block")
            }
            Operation::CallsNakedFn(path) => {
                format!("calling the `#[naked]` function `{path}` needs an `unsafe` block")
            }
            Operation::ExternStatic(path, how) => {
                format!(
                    "{} `extern static {path}` needs an `unsafe` block",
                    how.gerund()
                )
            }
            Operation::RawPointer(how) => {
                format!(
                    "{} through a raw pointer needs an `unsafe` block",
                    how.gerund()
                )
            }
        }
    }

    /// What the label at the operation says it is.
    fn label(&self) -> String {
        match self {
            Operation::CallsUnsafeFn(path) => format!("this calls `unsafe fn {path}`"),
            Operation::Asm => "this `asm`".to_owned(),
            Operation::CallsExternFn(_) => "this calls an `extern fn`".to_owned(),
            Operation::CallsNakedFn(_) => "this calls a naked function".to_owned(),
            Operation::ExternStatic(_, how) => {
                format!("this {} an `extern static`", how.verb())
            }
            Operation::RawPointer(_) => "this dereferences a raw pointer".to_owned(),
        }
    }

    /// What the caller does about it.
    fn help(&self) -> &'static str {
        match self {
            Operation::CallsUnsafeFn(_) => {
                "the caller vouches for the contract of an `unsafe fn`: call it inside an `unsafe { }` block, after checking that its contract holds (ADR 0119)"
            }
            Operation::Asm => {
                "`asm` can write any register or any memory, and the compiler checks none of it: put it inside an `unsafe { }` block, after checking that it is sound where it is (ADR 0119); the body of a `#[naked]` function needs no block"
            }
            Operation::CallsExternFn(_) => {
                "the compiler checks nothing of what an `extern fn` does, or of whether its declaration matches its definition: call it inside an `unsafe { }` block, after checking that it is sound (ADR 0119)"
            }
            Operation::CallsNakedFn(_) => {
                "the compiler checks nothing of what a `#[naked]` function does, since its body is one `asm`: call it inside an `unsafe { }` block, after checking that it is sound (ADR 0119)"
            }
            Operation::ExternStatic(..) => {
                "the compiler does not see what defines an `extern static`, or who else writes it: access it inside an `unsafe { }` block, after checking that it is sound; `&raw const` of it needs no block (ADR 0119)"
            }
            Operation::RawPointer(_) => {
                "the compiler cannot check that a raw pointer is valid, aligned and in bounds: access through it inside an `unsafe { }` block, after checking that it is; `&raw` of the place, `len`, `slice` and casts need no block (ADR 0119)"
            }
        }
    }
}

/// An `unsafe` block around the expression being visited.
struct Open {
    /// Its `unsafe` keyword.
    keyword: Span,
    /// An unsafe operation is directly inside it.
    used: bool,
}

/// What the instances that checked an `unsafe` block say of it: those of a
/// generic function, joined, or the one instance of any other function.
struct UnsafeBlock {
    /// Its `unsafe` keyword.
    keyword: Span,
    /// The `unsafe` keyword of the block around it, if any.
    outer: Option<Span>,
    /// Some instance has an unsafe operation directly inside it.
    used: bool,
    /// The branches of the `if comptime`s inside it that no instance has
    /// checked (ADR 0143): an operation in one might use the block.
    unchecked: Vec<Span>,
}

impl UnsafeBlock {
    /// Adds what `other`, another instance, says of the same block: a branch
    /// stays unchecked only if neither of the two checked it.
    fn join(&mut self, other: UnsafeBlock) {
        self.used |= other.used;
        self.unchecked
            .retain(|branch| other.unchecked.contains(branch));
    }

    /// `ty::unused-unsafe` for the block, once these are all the instances
    /// that check it: if none uses it and every branch inside it was checked
    /// by one of them (ADR 0143).
    fn unused(&self) -> Option<Diagnostic> {
        (!self.used && self.unchecked.is_empty())
            .then(|| unused_diagnostic(self.keyword, self.outer))
    }
}

/// The `unsafe` blocks of the generic functions, with what the instances
/// checked so far say of each (ADR 0127, 0143). A block is added when an
/// instance's body is visited, so a generic function with no checked instance
/// has none here and reports nothing, nor does a block in a branch that no
/// instance takes.
#[derive(Default)]
pub struct UnsafeBlocks {
    blocks: Vec<JoinedBlock>,
    /// The index in `blocks` of the block whose `unsafe` keyword is at the
    /// span.
    index: HashMap<Span, usize>,
}

struct JoinedBlock {
    /// The generic function the block is in, or is part of.
    owner: FnId,
    block: UnsafeBlock,
}

impl UnsafeBlocks {
    /// Notes that an instance visited a block, and what it saw of it.
    fn record(&mut self, owner: FnId, seen: UnsafeBlock) {
        match self.index.entry(seen.keyword) {
            Entry::Occupied(at) => self.blocks[*at.get()].block.join(seen),
            Entry::Vacant(at) => {
                at.insert(self.blocks.len());
                self.blocks.push(JoinedBlock { owner, block: seen });
            }
        }
    }

    /// `ty::unused-unsafe` for each block that is unused when its instances
    /// are joined, once, with no note of an instance (ADR 0127), in the order
    /// the blocks were first visited. The blocks of the functions in
    /// `unknown` are left out: an instance of theirs was not checked, so what
    /// their instances use and check is not all known.
    pub fn unused(&self, unknown: &HashSet<FnId>) -> Vec<Diagnostic> {
        (self.blocks.iter())
            .filter(|joined| !unknown.contains(&joined.owner))
            .filter_map(|joined| joined.block.unused())
            .collect()
    }
}

struct Unsafety<'a, 'h> {
    q: &'a mut Queries<'h>,
    /// The instance whose body is checked, whose tables hold its types.
    instance: InstanceId,
    /// The `unsafe` blocks around the expression being visited, innermost
    /// last.
    open: Vec<Open>,
    /// The body is the body of an `unsafe fn`, which is not an `unsafe`
    /// block (ADR 0119).
    in_unsafe_fn: bool,
    /// The body is a generic function's, or a body computed inside one: a
    /// block no operation of this instance uses may be used by another, so
    /// the blocks are joined across the instances and `ty::unused-unsafe` is
    /// reported when all have been checked (ADR 0127).
    generic: bool,
}

/// Checks the typed body of `f`, of the code that was checked: reports each
/// unsafe operation outside an `unsafe` block as `ty::unsafe-required` and
/// each `unsafe` block with no unsafe operation directly inside it as
/// `ty::unused-unsafe`, unless a branch of an `if comptime` inside it was not
/// checked (ADR 0143). Every body of HIR is a root, checked on its own; a
/// `comptime(..)` operand is an expression of the body it is written in, so
/// it is visited from there under the blocks around it (ADR 0119).
pub(super) fn check(q: &mut Queries, instance: InstanceId, f: &Fn, body: &Block) {
    let mut pass = Unsafety {
        q,
        instance,
        open: Vec::new(),
        in_unsafe_fn: f.is_unsafe,
        generic: f.has_instances(),
    };
    if f.kind == FnKind::Naked {
        // The `asm` that is the body of a naked function is the one `asm`
        // that needs no block (ADR 0119): `#[naked]` is the mark, at its
        // calls. Only the body's own statements and tail are exempt; the
        // rest of a malformed body is `ty::naked-body`'s.
        let mut roots = Vec::new();
        block_exprs(body, &mut roots);
        for root in roots {
            if let ExprKind::Asm(asm) = &root.kind {
                pass.asm_operands(asm);
            } else {
                pass.expr(root);
            }
        }
    } else {
        pass.block(body);
    }
}

impl Unsafety<'_, '_> {
    fn block(&mut self, block: &Block) {
        for stmt in &block.stmts {
            match stmt {
                Stmt::Let { init, .. } => self.expr(init),
                Stmt::Expr { expr, .. } => self.expr(expr),
            }
        }
        if let Some(tail) = &block.tail {
            self.expr(tail);
        }
    }

    /// Visits `expr`, whose value is read.
    fn expr(&mut self, expr: &Expr) {
        self.visit(expr, Some(Access::Read));
    }

    /// Visits `expr`, a place touched as `access` says, or whose address
    /// only is taken (`None`). Only the places that make up a place pass
    /// the access on to what they are made of (a field, an index, a range
    /// of a place); every other expression reads its operands.
    fn visit(&mut self, expr: &Expr, access: Option<Access>) {
        match &expr.kind {
            ExprKind::Unsafe(block) => {
                // `unsafe` starts the expression.
                let keyword = Span {
                    hi: expr.span.lo + "unsafe".len() as u32,
                    ..expr.span
                };
                self.open.push(Open {
                    keyword,
                    used: false,
                });
                self.block(block);
                if let Some(closed) = self.open.pop() {
                    self.close(expr.span, closed);
                }
            }
            // The argument of a `compile_error` that is no literal message is
            // dropped (ADR 0144): what it held that needed `unsafe` is not
            // known, so the block around it is not reported as unused.
            ExprKind::CompileError { message: None, .. } => {
                self.mark_used();
            }
            ExprKind::Static(id) => self.static_(expr, *id, access),
            ExprKind::Deref(pointer) => {
                match self.q.tables[self.instance].expr_ty(pointer.id) {
                    Ty::Ptr(_) => {
                        let in_error = self.q.tables[self.instance].expr_ty(expr.id) == Ty::Error;
                        self.raw_pointer(expr, access, in_error);
                    }
                    // A pointer already in error may or may not be raw:
                    // the dereference counts as unsafe, even for `&raw`.
                    Ty::Error => {
                        self.mark_used();
                    }
                    // A reference is safe to dereference.
                    _ => {}
                }
                self.expr(pointer);
            }
            ExprKind::Field(base, ..) => self.place_base(base, access, false),
            ExprKind::Index(base, index, _) => {
                match self.q.tables[self.instance].expr_ty(base.id) {
                    // `p[i]` reads `p` and touches the place it leads to,
                    // the address of which depends on `p` and on `i`.
                    Ty::Ptr(_) => {
                        let in_error = self.q.tables[self.instance].expr_ty(expr.id) == Ty::Error
                            || self.q.tables[self.instance].expr_ty(index.id) == Ty::Error;
                        self.raw_pointer(expr, access, in_error);
                        self.expr(base);
                    }
                    _ => self.place_base(base, access, true),
                }
                self.expr(index);
            }
            ExprKind::Subslice { base, from, to, .. } => {
                self.place_base(base, access, true);
                for bound in [from, to].into_iter().flatten() {
                    self.expr(bound);
                }
            }
            ExprKind::Assign(to, value) => {
                self.visit(to, Some(Access::Write));
                self.expr(value);
            }
            ExprKind::CompoundAssign(_, to, value, _) => {
                self.visit(to, Some(Access::Update));
                self.expr(value);
            }
            ExprKind::AddrOf { place, .. } => self.visit(place, None),
            ExprKind::Asm(asm) => {
                self.operation(expr);
                self.asm_operands(asm);
            }
            ExprKind::Ref { place, .. } => self.visit(place, Some(Access::Borrow)),
            ExprKind::MethodCall { receiver, args, .. } => {
                self.operation(expr);
                // The receiver is borrowed when the method takes `&self` or
                // `&mut self`, and read otherwise.
                let borrowed = self.q.tables[self.instance]
                    .methods
                    .get(&expr.id)
                    .and_then(|&callee| self.q.hir.fn_(callee).owner)
                    .and_then(|owner| owner.receiver)
                    .is_some_and(|kind| matches!(kind, ReceiverKind::Ref | ReceiverKind::RefMut));
                self.visit(
                    receiver,
                    Some(if borrowed {
                        Access::Borrow
                    } else {
                        Access::Read
                    }),
                );
                for arg in args {
                    self.expr(arg);
                }
            }
            _ => {
                self.operation(expr);
                self.children(expr);
            }
        }
    }

    /// A place reached through a raw pointer, `expr`, touched as `access`
    /// says: an unsafe operation, unless only its address is taken (`None`).
    /// `in_error`: it was reported, and counts as unsafe for the block around
    /// it without being reported again.
    fn raw_pointer(&mut self, expr: &Expr, access: Option<Access>, in_error: bool) {
        if let Some(access) = access {
            self.report(Operation::RawPointer(access), expr.span, in_error);
        } else if in_error {
            self.mark_used();
        }
    }

    /// The base of a field, an index or a range, touched as `access` says.
    /// A reference is read to reach what it refers to, which is not an
    /// access through a raw pointer (ADR 0114). A base that is a pointer
    /// (a field of one is `ty::no-fields`, a range of one an error too) counts
    /// as an operation in error for the block around it, as does a base in
    /// error of an index or a range (`indexed`): the type checker reported
    /// them.
    fn place_base(&mut self, base: &Expr, access: Option<Access>, indexed: bool) {
        match self.q.tables[self.instance].expr_ty(base.id) {
            Ty::Ref(_) => self.expr(base),
            Ty::Ptr(_) => {
                self.mark_used();
                self.expr(base);
            }
            Ty::Error if indexed => {
                self.mark_used();
                self.visit(base, access);
            }
            _ => self.visit(base, access),
        }
    }

    /// The operands of an `asm`, each touched as it says (ADR 0079): `in` and
    /// `const` are read, `out` and `lateout` places are written, `inout`
    /// without `=>` is read and written, and with `=>` its value is read and
    /// its place written. `sym` and `clobber_abi` hold no expression.
    fn asm_operands(&mut self, asm: &Asm) {
        for operand in &asm.operands {
            match &operand.kind {
                AsmOperandKind::In { expr, .. } | AsmOperandKind::Const(expr) => self.expr(expr),
                AsmOperandKind::Out { place, .. } => {
                    if let Some(place) = place {
                        self.visit(place, Some(Access::Write));
                    }
                }
                AsmOperandKind::InOut {
                    expr, out: None, ..
                } => {
                    self.visit(expr, Some(Access::Update));
                }
                AsmOperandKind::InOut {
                    expr,
                    out: Some(out),
                    ..
                } => {
                    self.expr(expr);
                    if let Some(place) = out {
                        self.visit(place, Some(Access::Write));
                    }
                }
                AsmOperandKind::Sym(_) | AsmOperandKind::ClobberAbi(_) => {}
            }
        }
    }

    /// A use of the static `id`, written as `expr`: an unsafe operation if
    /// it is an `extern static` and more than its address is taken.
    fn static_(&mut self, expr: &Expr, id: StaticId, access: Option<Access>) {
        let def = self.q.hir.static_(id);
        let (Some(access), None) = (access, def.init) else {
            return;
        };
        let operation = Operation::ExternStatic(def.path.clone(), access);
        // A static whose type was reported (a reference) is in error itself.
        let in_error = self.q.tables[self.instance].expr_ty(expr.id) == Ty::Error;
        self.report(operation, expr.span, in_error);
    }

    /// The expressions directly inside `expr`.
    fn children(&mut self, expr: &Expr) {
        let mut children = Vec::new();
        children_of(expr, self.q.tables[self.instance].taken(), &mut children);
        for child in children {
            self.expr(child);
        }
    }

    /// Handles `expr` if it is an unsafe operation.
    fn operation(&mut self, expr: &Expr) {
        let tables = &self.q.tables[self.instance];
        let in_error = |e: &Expr| tables.expr_ty(e.id) == Ty::Error;
        let (operation, at, operand_in_error) = match &expr.kind {
            ExprKind::Call { callee, args } => {
                let Some(operation) = call_operation(self.q.hir.fn_(*callee)) else {
                    return;
                };
                (operation, expr.span, args.iter().any(in_error))
            }
            ExprKind::MethodCall {
                receiver,
                args,
                name_span,
                ..
            } => {
                // A call that found no method was reported: it counts as
                // unsafe for the blocks around it, and is not reported
                // again.
                let Some(&callee) = self.q.tables[self.instance].methods.get(&expr.id) else {
                    self.mark_used();
                    return;
                };
                let Some(operation) = call_operation(self.q.hir.fn_(callee)) else {
                    return;
                };
                (
                    operation,
                    *name_span,
                    in_error(receiver) || args.iter().any(in_error),
                )
            }
            // A call through a type value: the function it names, which an
            // unsafe one makes an unsafe operation. A variant, the other thing
            // it may name, is not one.
            ExprKind::TypePath {
                args: Some(args),
                name_span,
                ..
            } => {
                let tables = &self.q.tables[self.instance];
                let Some(callee) = tables.type_path_fn(expr.id) else {
                    // Found nothing, which was reported: it counts as unsafe
                    // for the blocks around it, as a method call that found
                    // no method does.
                    if tables.type_path_variant(expr.id).is_none() {
                        self.mark_used();
                    }
                    return;
                };
                let Some(operation) = call_operation(self.q.hir.fn_(callee)) else {
                    return;
                };
                (operation, *name_span, args.iter().any(in_error))
            }
            ExprKind::Asm(_) => {
                let mut operands = Vec::new();
                children_of(expr, tables.taken(), &mut operands);
                (
                    Operation::Asm,
                    expr.span,
                    operands.into_iter().any(in_error),
                )
            }
            _ => return,
        };
        self.report(operation, at, operand_in_error);
    }

    /// Reports `operation`, at `at`, unless an `unsafe` block is around it,
    /// which it then marks used. An operand in error was reported: the
    /// operation counts as unsafe for the block around it, and is not
    /// reported on top of that.
    fn report(&mut self, operation: Operation, at: Span, operand_in_error: bool) {
        if self.mark_used() || operand_in_error {
            return;
        }
        let mut help = operation.help().to_owned();
        if self.in_unsafe_fn {
            help += "; the body of an `unsafe fn` is not an `unsafe` block, so it needs its own";
        }
        self.q.diags.push(
            Diagnostic::error("ty::unsafe-required", operation.message())
                .label(at, operation.label())
                .help(help),
        );
    }

    /// Marks the innermost `unsafe` block used; returns whether there is one.
    fn mark_used(&mut self) -> bool {
        match self.open.last_mut() {
            Some(block) => {
                block.used = true;
                true
            }
            None => false,
        }
    }

    /// What this instance saw of the block just closed, the expression at
    /// `span`. In a generic function it joins what the others saw; elsewhere
    /// it is all there will be, and the block is reported now if it is unused.
    fn close(&mut self, span: Span, closed: Open) {
        let body = self.q.instance_fn(self.instance);
        let taken = self.q.tables[self.instance].taken();
        let seen = UnsafeBlock {
            keyword: closed.keyword,
            outer: self.open.last().map(|outer| outer.keyword),
            used: closed.used,
            unchecked: (self.q.comptime_branches_within(body, span))
                .filter(|branch| taken.condition(branch.if_id) != Some(Some(branch.value)))
                .map(|branch| branch.span)
                .collect(),
        };
        if self.generic {
            let owner = self.q.generic_function(self.instance);
            self.q.unsafe_blocks.record(owner, seen);
        } else if let Some(diag) = seen.unused() {
            self.q.diags.push(diag);
        }
    }
}

/// `ty::unused-unsafe` for the block whose `unsafe` keyword is `keyword`,
/// inside the block whose keyword is `outer`, if any.
fn unused_diagnostic(keyword: Span, outer: Option<Span>) -> Diagnostic {
    let mut diag = Diagnostic::error(
        "ty::unused-unsafe",
        "this `unsafe` block holds no unsafe operation",
    )
    .label(keyword, "nothing in it needs `unsafe`");
    if let Some(outer) = outer {
        diag = diag.label(outer, "inside this `unsafe` block");
    }
    diag.help(
        "an `unsafe` block marks where the program relies on its own reasoning: remove it, or move into it what needs it (ADR 0119)",
    )
}

/// The unsafe operation a call to `callee` is, if it is one: the function is
/// an `unsafe fn`, an `extern fn` (it has no body) or a `#[naked]` function
/// (ADR 0119, operations 3 and 5). A function that is more than one of them
/// is reported as the first of that list.
fn call_operation(callee: &Fn) -> Option<Operation> {
    let path = || callee.path.clone();
    if callee.is_unsafe {
        Some(Operation::CallsUnsafeFn(path()))
    } else if callee.body.is_none() {
        Some(Operation::CallsExternFn(path()))
    } else if callee.kind == FnKind::Naked {
        Some(Operation::CallsNakedFn(path()))
    } else {
        None
    }
}

/// The expressions of the statements of `block` and its tail, in source order.
fn block_exprs<'a>(block: &'a Block, out: &mut Vec<&'a Expr>) {
    for stmt in &block.stmts {
        match stmt {
            Stmt::Let { init, .. } => out.push(init),
            Stmt::Expr { expr, .. } => out.push(expr),
        }
    }
    out.extend(block.tail.as_deref());
}

/// The expressions directly inside `expr`, in source order; the statements
/// of its blocks are among them. Of an `if comptime`, those of the code that
/// was checked, as `taken` says.
fn children_of<'a>(expr: &'a Expr, taken: &TakenBranches, out: &mut Vec<&'a Expr>) {
    let block = block_exprs;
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
        | ExprKind::Ref { place: e, .. } => out.push(e),
        ExprKind::MemberQuery { ty, index, .. } => {
            out.push(ty);
            out.extend(index.as_deref());
        }
        ExprKind::Call { args, .. }
        | ExprKind::Array(args)
        | ExprKind::AppliedTy(_, args)
        | ExprKind::Variant(_, _, Some(args))
        | ExprKind::MadeVariant(_, _, Some(args))
        | ExprKind::TypePath {
            args: Some(args), ..
        }
        | ExprKind::ContextVariant(_, _, Some(args)) => out.extend(args),
        ExprKind::TypeLit { fields, .. } => {
            out.extend(fields.iter().map(|(_, _, value)| value));
        }
        ExprKind::MethodCall { receiver, args, .. } => {
            out.push(receiver);
            out.extend(args);
        }
        ExprKind::StructLit(_, fields) | ExprKind::MadeStructLit(_, fields) => {
            out.extend(fields.iter().map(|(_, value)| value));
        }
        ExprKind::BitStructLit(_, fields, _) => {
            out.extend(fields.iter().map(|(_, _, value)| value));
        }
        ExprKind::Subslice { base, from, to, .. } => {
            out.push(base);
            out.extend(from.as_deref());
            out.extend(to.as_deref());
        }
        ExprKind::Binary(_, a, b, _)
        | ExprKind::Index(a, b, _)
        | ExprKind::Slice(a, b)
        | ExprKind::Assert(a, Some(b), _)
        | ExprKind::Logical(_, a, b)
        | ExprKind::Assign(a, b)
        | ExprKind::CompoundAssign(_, a, b, _) => {
            out.push(a);
            out.push(b);
        }
        // `Unsafe` is handled by the visit itself, which keeps its stack.
        ExprKind::Block(b) | ExprKind::Critical(b) | ExprKind::Unsafe(b) => {
            block(b, out);
        }
        ExprKind::Loop { variant, body } => {
            out.extend(variant.iter().map(|v| &v.expr));
            block(body, out);
        }
        ExprKind::Asm(asm) => {
            for operand in &asm.operands {
                match &operand.kind {
                    AsmOperandKind::In { expr, .. } | AsmOperandKind::Const(expr) => {
                        out.push(expr);
                    }
                    AsmOperandKind::Out { place, .. } => out.extend(place),
                    AsmOperandKind::InOut { expr, out: to, .. } => {
                        out.push(expr);
                        out.extend(to.iter().flatten());
                    }
                    AsmOperandKind::Sym(_) | AsmOperandKind::ClobberAbi(_) => {}
                }
            }
        }
        ExprKind::If {
            cond, then, else_, ..
        } => {
            out.push(cond);
            let (then, else_) = taken.branches(expr.id, then, else_.as_deref());
            if let Some(then) = then {
                block(then, out);
            }
            out.extend(else_);
        }
        ExprKind::While {
            cond,
            variant,
            body,
        } => {
            out.push(cond);
            out.extend(variant.iter().map(|v| &v.expr));
            block(body, out);
        }
        ExprKind::For {
            start, end, body, ..
        } => {
            out.push(start);
            out.push(end);
            block(body, out);
        }
        ExprKind::Match {
            scrutinee, arms, ..
        } => {
            out.push(scrutinee);
            out.extend(arms.iter().map(|arm| &arm.body));
        }
    }
}
