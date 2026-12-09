//! Typed HIR -> MIR, one function at a time (ADR 0028).

use std::collections::{HashMap, HashSet};

use crate::eval::ConstValue;
use crate::hir;
use crate::mir::validate;
use crate::mir::{
    BasicBlock, BasicBlockData, BinOp, Body, BodyId, Const, DataId, Local, LocalDecl, MemberAnswer,
    MemberQuery, Operand, PanicCause, PanicInfoAt, PanicSite, Place, PlaceElem, Ptr, Ref, Rvalue,
    Statement, StaticRef, Terminator, Ty, TypeForm, UnOp,
};
use crate::query::{
    DataSource, InstanceArg, InstanceId, MemberCall, NoAnswer, Queries, TYPE_BYTES,
};
use crate::span::Span;

use known::Known;

mod asm;
mod bit_struct;
mod known;

/// The MIR of a function that passed type checking, or `None` if a value
/// it needs from compile-time evaluation failed, or a check on a value
/// known at compile time failed (ADR 0032), both reported.
pub fn build_body(q: &mut Queries, instance: InstanceId) -> Option<Body> {
    let hir = q.hir;
    let f = hir.fn_(q.instance_fn(instance));
    // In the context of the instance's arguments, which give the types of
    // a generic function their values (ADR 0126).
    q.in_instance(instance, |q| build_instance_body(q, instance, f))
}

/// `build_body`, in the context of the arguments of `instance`, an
/// instance of `f` or of the function `f` is part of.
fn build_instance_body(q: &mut Queries, instance: InstanceId, f: &hir::Fn) -> Option<Body> {
    let ret = q.mir_ty(f.ret);
    // A variable that is not in the code built has no local (ADR 0143).
    let tables = &q.tables[instance];
    let variables = f.built_locals(tables.taken(), |id| tables.is_comptime_arg(id));
    let mut builder = Builder::new(q, instance, ret, &variables);
    if let Some(body) = &f.body {
        let start = builder.new_block();
        builder.current = Some(start);
        let value = builder.block(body);
        if ret != Ty::Unit {
            // The write is at the value it writes, so that the borrow
            // analysis points at it as "returned here" (ADR 0118).
            let at = body.tail.as_ref().map_or(body.span, |tail| tail.span);
            builder.assign_at(at, Place::local(Local::RETURN), Rvalue::Use(value));
        }
        if builder.current.is_some() {
            builder.terminate(Terminator::Return);
        }
    }
    // A body run at compile time has no symbol, and is shown by what it
    // computes (ADR 0049, 0051).
    // A type function is a compile-time body too, but takes its parameters
    // (ADR 0125).
    // The parameters of an instance are those that are not `comptime`
    // (ADR 0126).
    let param_count = if f.comptime.is_some() {
        0
    } else {
        f.param_count - f.comptime_params.len()
    };
    let name = builder.q.instance_symbol(instance);
    builder.finish(
        name,
        f.span,
        f.is_compile_time(),
        param_count,
        f.runtime,
        f.body.is_none(),
    )
}

/// A body that computes `expr`, part of instance `instance`, alone: the MIR
/// that `comptime expr` runs (ADR 0029).
pub fn build_expr_body(q: &mut Queries, instance: InstanceId, expr: &hir::Expr) -> Option<Body> {
    q.in_instance(instance, |q| build_expr_in_instance(q, instance, expr))
}

/// `build_expr_body`, in the context of the arguments of `instance`.
fn build_expr_in_instance(q: &mut Queries, instance: InstanceId, expr: &hir::Expr) -> Option<Body> {
    // Its value is converted where it is, if it is (ADR 0031).
    let tables = &q.tables[instance];
    let ty = tables
        .coercion(expr.id)
        .unwrap_or_else(|| tables.expr_ty(expr.id));
    let ret = q.mir_ty(ty);
    // It can name no variable of the code around it, and has none (ADR
    // 0143).
    let tables = &q.tables[instance];
    let declared = expr.built_declared_locals(tables.taken(), |id| tables.is_comptime_arg(id));
    let mut builder = Builder::new(q, instance, ret, &declared);
    builder.span = expr.span;
    builder.located = false;
    let start = builder.new_block();
    builder.current = Some(start);
    let value = builder.expr(expr);
    if !matches!(ret, Ty::Unit | Ty::Never) {
        builder.assign(Place::local(Local::RETURN), Rvalue::Use(value));
    }
    if builder.current.is_some() {
        builder.terminate(Terminator::Return);
    }
    builder.finish("comptime".to_owned(), expr.span, true, 0, false, false)
}

struct PartialBlock {
    statements: Vec<Statement>,
    spans: Vec<Span>,
    terminator: Option<(Terminator, Span)>,
}

struct Builder<'a, 'h> {
    q: &'a mut Queries<'h>,
    /// The instance being built, or containing the expression being built.
    instance: InstanceId,
    /// Its function.
    fn_id: hir::FnId,
    /// The source of the code being built, for statements' spans.
    span: Span,
    /// A value from compile-time evaluation was missing, or a check
    /// failed; the body cannot be used.
    failed: bool,
    /// Whether the checks of ADR 0032 apply: off in code that cannot run.
    checks: bool,
    /// Whether the compiler's checks pass where they are to the panic
    /// function: when it takes the information, in code that runs on the
    /// target, `core` included; code run at compile time never calls it
    /// (ADR 0053).
    located: bool,
    /// Values known at compile time, by expression.
    known: HashMap<hir::ExprId, Known>,
    /// The values of the constants and `comptime` expressions used, asked
    /// once: asking again for one being computed would report its cycle
    /// again.
    const_values: HashMap<hir::ConstId, Option<ConstValue>>,
    comptime_values: HashMap<hir::ExprId, Option<ConstValue>>,
    /// The values of the variants used, likewise (ADR 0035).
    discriminants: HashMap<(hir::EnumId, u32), Option<u64>>,
    /// The local bound to each piece of constant data used.
    const_locals: HashMap<DataId, Local>,
    locals: Vec<LocalDecl>,
    /// MIR local of each HIR local that has one.
    hir_locals: HashMap<hir::LocalId, Local>,
    blocks: Vec<PartialBlock>,
    /// The block code is currently appended to; `None` after control flow
    /// has diverged, so following code is unreachable and not emitted.
    current: Option<BasicBlock>,
    /// Enclosing loops, innermost last.
    loops: Vec<LoopScope>,
    /// The hidden local of each enclosing `critical` block, innermost last:
    /// what a jump out of the blocks puts back (ADR 0086).
    criticals: Vec<Local>,
    /// The bindings of a non-copy type of the alternative being tested: the
    /// variable, the place it takes the value from and the span of the
    /// binding. The alternative moves them when it has all matched.
    moves: Vec<(Local, Place, Span)>,
}

/// Whether `pattern` names one value of its position, as a literal, a
/// constant or a variant written without a payload: consecutive
/// alternatives of this kind are one switch (ADR 0042).
fn is_value(pattern: &hir::Pattern) -> bool {
    matches!(
        pattern.kind,
        hir::PatternKind::Int { .. }
            | hir::PatternKind::Byte(_)
            | hir::PatternKind::Bool(_)
            | hir::PatternKind::Const(_)
            | hir::PatternKind::Variant(_, _, None)
            | hir::PatternKind::ContextVariant(_, _, _, None)
    )
}

/// The place of the value at `position` in `scrutinee`.
fn position_place(scrutinee: Place, position: &[hir::PayloadStep]) -> Place {
    position.iter().fold(scrutinee, |place, step| {
        place.project(PlaceElem::Payload {
            variant: step.variant,
            index: step.index,
        })
    })
}

/// The place a test reads at `position` in `scrutinee`, whose type is
/// `ty`, and the type of what it reads: an integer, a `bool`, the integer
/// of an enum without payloads, or the tag of one with payloads.
fn test_place(scrutinee: Place, position: &[hir::PayloadStep], ty: hir::Ty) -> (Place, Ty) {
    let place = position_place(scrutinee, position);
    match ty {
        hir::Ty::Enum(e) if e.payloads => (place.project(PlaceElem::Tag), Ty::Int(e.int)),
        hir::Ty::Enum(e) => (place, Ty::Int(e.int)),
        hir::Ty::Int(int) => (place, Ty::Int(int)),
        hir::Ty::Bool => (place, Ty::Bool),
        _ => unreachable!("only integers, `bool` and enums are tested"),
    }
}

/// The unnamed locals of a loop with a variant (ADR 0154, "Meaning"):
/// whether the iteration is the first of this entry, the variant of the
/// iteration before, and the variant of this one.
struct VariantState {
    first: Place,
    last: Place,
    now: Place,
}

struct LoopScope {
    /// The HIR expression of the loop, which `break`/`continue` name.
    id: hir::ExprId,
    /// Where `continue` jumps.
    continue_to: BasicBlock,
    /// Where `break` jumps; created by the first `break`.
    break_to: Option<BasicBlock>,
    /// Where `break value` stores the value, for loops with a value.
    result: Option<Place>,
    /// How many `critical` blocks enclosed the loop where it started: the
    /// ones a `break` or `continue` of this loop crosses are the later ones.
    criticals: usize,
}

impl<'a, 'h> Builder<'a, 'h> {
    /// A builder of a body of `instance` that returns `ret`, with a local
    /// for each of `variables`, variables of its function: those in the code
    /// that the body is built from.
    fn new(
        q: &'a mut Queries<'h>,
        instance: InstanceId,
        ret: Ty,
        variables: &HashSet<hir::LocalId>,
    ) -> Builder<'a, 'h> {
        let hir = q.hir;
        let fn_id = q.instance_fn(instance);
        let f = hir.fn_(fn_id);
        let located = !f.is_compile_time() && q.takes_panic_info();
        let mut builder = Builder {
            q,
            instance,
            fn_id,
            span: f.span,
            failed: false,
            checks: true,
            located,
            known: HashMap::new(),
            const_values: HashMap::new(),
            comptime_values: HashMap::new(),
            discriminants: HashMap::new(),
            const_locals: HashMap::new(),
            locals: vec![LocalDecl {
                ty: ret,
                name: None,
                constant: None,
            }],
            hir_locals: HashMap::new(),
            blocks: Vec::new(),
            current: None,
            loops: Vec::new(),
            criticals: Vec::new(),
            moves: Vec::new(),
        };
        // HIR locals become MIR locals `_1..`, in declaration order. A
        // `comptime` parameter is a constant of the instance, not a local
        // (ADR 0126): nothing reads it, so it has none.
        for (index, local) in f.locals.iter().enumerate() {
            let id = hir::LocalId(index as u32);
            if f.comptime_params.contains(&id) || !variables.contains(&id) {
                continue;
            }
            let ty = builder.q.mir_ty(local.ty);
            let mir_local = builder.new_local(ty, Some(local.name.clone()));
            builder.hir_locals.insert(id, mir_local);
        }
        builder
    }

    fn finish(
        self,
        name: String,
        span: Span,
        comptime: bool,
        param_count: usize,
        runtime: bool,
        external: bool,
    ) -> Option<Body> {
        if self.failed {
            return None;
        }
        // A `const` operand's value is a body of its own, not the function's.
        let naked = !comptime && self.q.hir.fn_(self.fn_id).kind == hir::FnKind::Naked;
        let align = if comptime || external {
            None
        } else {
            self.q.fn_align(self.fn_id)
        };
        let stack = if comptime {
            None
        } else {
            self.q.fn_stack(self.fn_id)
        };
        let body = Body {
            name,
            span,
            comptime,
            runtime,
            external,
            naked,
            align,
            stack,
            ret: self.locals[0].ty,
            param_count,
            locals: self.locals,
            blocks: self
                .blocks
                .into_iter()
                .map(|b| {
                    let (terminator, terminator_span) =
                        b.terminator.expect("every block is terminated");
                    BasicBlockData {
                        statements: b.statements,
                        spans: b.spans,
                        terminator,
                        terminator_span,
                    }
                })
                .collect(),
        };
        // Before the body is stored or evaluated (ADR 0095, point 1).
        validate::assert_valid_body(&body);
        Some(body)
    }
}

impl Builder<'_, '_> {
    fn new_local(&mut self, ty: Ty, name: Option<String>) -> Local {
        self.locals.push(LocalDecl {
            ty,
            name,
            constant: None,
        });
        Local(self.locals.len() as u32 - 1)
    }

    fn new_block(&mut self) -> BasicBlock {
        self.blocks.push(PartialBlock {
            statements: Vec::new(),
            spans: Vec::new(),
            terminator: None,
        });
        BasicBlock(self.blocks.len() as u32 - 1)
    }

    fn assign(&mut self, place: Place, rvalue: Rvalue) {
        self.push(Statement::Assign(place, rvalue));
    }

    /// `assign`, with the statement at `span`.
    fn assign_at(&mut self, span: Span, place: Place, rvalue: Rvalue) {
        let outer = std::mem::replace(&mut self.span, span);
        self.assign(place, rvalue);
        self.span = outer;
    }

    fn push(&mut self, statement: Statement) {
        if let Some(bb) = self.current {
            let block = &mut self.blocks[bb.0 as usize];
            block.statements.push(statement);
            block.spans.push(self.span);
        }
    }

    /// Ends the current block. In unreachable code there is none, and
    /// nothing is emitted.
    fn terminate(&mut self, terminator: Terminator) {
        if let Some(bb) = self.current.take() {
            self.blocks[bb.0 as usize].terminator = Some((terminator, self.span));
        }
    }

    /// The local bound to a value computed at compile time, for an
    /// aggregate, which is read from read-only data in place (ADR 0029).
    fn const_local(&mut self, ty: Ty, source: DataSource, value: &ConstValue) -> Local {
        let data = self.q.const_data(source, value, ty.layout().align);
        if let Some(&local) = self.const_locals.get(&data) {
            return local;
        }
        self.locals.push(LocalDecl {
            ty,
            name: None,
            constant: Some(data),
        });
        let local = Local(self.locals.len() as u32 - 1);
        self.const_locals.insert(data, local);
        local
    }

    /// A value computed at compile time, as an operand of type `ty`.
    fn const_operand(&mut self, ty: Ty, source: DataSource, value: Option<ConstValue>) -> Operand {
        let Some(value) = value else {
            // Reported where it failed; the body is not used.
            self.failed = true;
            return match ty {
                Ty::Int(int) => Operand::Const(Const::Int(0, int)),
                Ty::Bool => Operand::Const(Const::Bool(false)),
                Ty::Unit | Ty::Never => Operand::Const(Const::Unit),
                ty => {
                    let place = Place::local(self.new_local(ty, None));
                    self.read(place)
                }
            };
        };
        match ty {
            Ty::Int(int) => Operand::Const(Const::Int(value.int(int.bytes() as usize), int)),
            Ty::Bool => Operand::Const(Const::Bool(value.bytes[0] != 0)),
            Ty::Unit | Ty::Never => Operand::Const(Const::Unit),
            // A pointer to a static: its address only exists after linking,
            // so it is data the linker completes (ADR 0030). A slice is an
            // aggregate, read from its data likewise (ADR 0031).
            Ty::Ptr(_) if !value.relocations.is_empty() || ty.is_aggregate() => {
                let place = Place::local(self.const_local(ty, source, &value));
                self.read(place)
            }
            // Made from an integer.
            Ty::Ptr(_) => {
                let usize_ty = hir::IntTy::Usize;
                let address =
                    Operand::Const(Const::Int(value.int(usize_ty.bytes() as usize), usize_ty));
                self.temp(ty, Rvalue::Cast(address, ty))
            }
            Ty::Array(..) | Ty::Struct(_) | Ty::Enum(_) => {
                let place = Place::local(self.const_local(ty, source, &value));
                self.read(place)
            }
            Ty::Slice(_) | Ty::Ref(_) => {
                unreachable!(
                    "`{ty}` is unsized or a reference, and no constant has it (ADR 0031, 0105)"
                )
            }
            Ty::Peripheral(_) => unreachable!("no value has a peripheral type (ADR 0058)"),
            // The number of the type the value names (ADR 0125).
            Ty::Type => self.type_operand(value.int(TYPE_BYTES)),
        }
    }

    /// The constant that names the type numbered `number` (ADR 0125), shown
    /// in dumps as the type.
    fn type_operand(&mut self, number: u64) -> Operand {
        let text: &'static str = self.q.type_of_value(number).to_string().leak();
        Operand::Const(Const::Type(number as u32, text))
    }

    /// The call of `query` on the member `name` of the type that `operand`
    /// names, a value of type `ty` (ADR 0148), with the number `index` of a
    /// parameter if the query takes one: the answer if the type, and the
    /// number, are constants and have one, else the operation, asked when the
    /// body runs. One that has no answer stays an operation too, so that it
    /// is an error only if an evaluation runs it, and a guard with `&&` holds
    /// in every body.
    fn member_query(
        &mut self,
        query: MemberQuery,
        operand: Operand,
        index: Option<Operand>,
        name: &str,
        ty: Ty,
    ) -> Operand {
        let call = MemberCall {
            query,
            name,
            module: self.q.hir.fn_(self.fn_id).module,
            caller: self.instance,
            at: self.span,
        };
        // What stands where no value is: the body is not used, or nothing
        // gets here.
        let nothing = Operand::Const(match query.answer() {
            MemberAnswer::Bool => Const::Bool(false),
            MemberAnswer::Type => Const::Unit,
            MemberAnswer::Count => Const::Int(0, hir::IntTy::Usize),
        });
        // The number of the parameter, if the query takes none or it is a
        // constant.
        let known_index = match index {
            None => Some(None),
            Some(Operand::Const(Const::Int(index, _))) => Some(Some(index)),
            Some(_) => None,
        };
        if let Operand::Const(Const::Type(number, _)) = operand
            && let Some(known_index) = known_index
        {
            match self.q.member_query(&call, u64::from(number), known_index) {
                Ok(answer) => {
                    return match query.answer() {
                        MemberAnswer::Bool => Operand::Const(Const::Bool(answer != 0)),
                        MemberAnswer::Type => self.type_operand(answer),
                        MemberAnswer::Count => {
                            Operand::Const(Const::Int(answer, hir::IntTy::Usize))
                        }
                    };
                }
                Err(NoAnswer::NoMember { .. }) => {}
                // A failure reported where it is: the body is not used.
                Err(NoAnswer::Failed) => {
                    self.failed = true;
                    return nothing;
                }
            }
        }
        if self.current.is_none() {
            // The operand did not finish, and nothing follows.
            return nothing;
        }
        let asked = Rvalue::MemberQuery {
            query,
            ty: operand,
            index,
            name: name.to_owned().leak(),
            module: call.module.0,
            caller: call.caller.0,
        };
        self.temp(ty, asked)
    }

    /// The constant that names the type `ty`.
    fn type_const(&mut self, ty: hir::Ty) -> Operand {
        // Every type written as a name is a leaf: depth 0 (ADR 0128), size 1
        // (ADR 0133).
        let number = self.q.type_value(ty, 0, 1);
        self.type_operand(number)
    }

    /// The type that `form` makes of the types `operands` name: a constant
    /// when each is one, else a value made when the body runs (ADR 0125).
    fn make_type(&mut self, form: TypeForm, operands: Vec<Operand>) -> Operand {
        let numbers: Option<Vec<u64>> = operands
            .iter()
            .map(|operand| match operand {
                Operand::Const(Const::Type(number, _)) => Some(u64::from(*number)),
                _ => None,
            })
            .collect();
        match numbers {
            Some(numbers) => match self.q.make_type(form, &numbers) {
                Ok(number) => self.type_operand(number),
                // Reported where the type is written; the body is not used.
                Err(failure) => {
                    self.q.report_made_type(failure, form, self.span);
                    self.failed = true;
                    Operand::Const(Const::Unit)
                }
            },
            None => self.temp(Ty::Type, Rvalue::MakeType(form, operands)),
        }
    }

    /// An expression of type `type` that writes a type (ADR 0125), if it is
    /// one of the forms that do; `None` for any other expression, a call or
    /// a variable, for instance.
    fn type_expr(&mut self, expr: &hir::Expr) -> Option<Operand> {
        match &expr.kind {
            hir::ExprKind::Unit => Some(self.type_const(hir::Ty::Unit)),
            hir::ExprKind::TypeValue(ty) => Some(self.type_const(*ty)),
            hir::ExprKind::ComptimeParam(index) => match self.q.context_arg(*index).cloned() {
                Some(InstanceArg::Type(number)) => Some(self.type_operand(number)),
                _ => None,
            },
            hir::ExprKind::PtrTy {
                mutable,
                volatile,
                pointee,
            } => {
                let pointee = self.expr(pointee);
                let form = TypeForm::Ptr {
                    mutable: *mutable,
                    volatile: *volatile,
                };
                Some(self.make_type(form, vec![pointee]))
            }
            hir::ExprKind::Ref {
                mutable,
                volatile,
                place,
            } => {
                let referent = self.expr(place);
                let form = TypeForm::Ref {
                    mutable: *mutable,
                    volatile: *volatile,
                };
                Some(self.make_type(form, vec![referent]))
            }
            hir::ExprKind::Repeat(elem, len) => {
                let elem = self.expr(elem);
                // The type checker found the length; one that failed was
                // reported, and the body is not used.
                let Some(len) = self.q.array_len(*len) else {
                    self.failed = true;
                    return Some(elem);
                };
                Some(self.make_type(TypeForm::Array(len), vec![elem]))
            }
            hir::ExprKind::Array(elems) if let [elem] = elems.as_slice() => {
                let elem = self.expr(elem);
                Some(self.make_type(TypeForm::Slice, vec![elem]))
            }
            hir::ExprKind::AppliedTy(builtin, args) => {
                let args = self.operands(args);
                let form = match builtin {
                    hir::BuiltinEnum::Option => TypeForm::Option,
                    hir::BuiltinEnum::Result => TypeForm::Result,
                };
                Some(self.make_type(form, args))
            }
            // The type the function makes, or `Self` in its members: made
            // when the body runs, by the instance that is being built
            // (ADR 0129).
            hir::ExprKind::MadeType(id) => {
                let form = self.q.made_type_form(*id);
                Some(self.temp(Ty::Type, Rvalue::MakeType(form, Vec::new())))
            }
            _ => None,
        }
    }

    /// Stores `rvalue` in a new temporary and returns a read of it.
    fn temp(&mut self, ty: Ty, rvalue: Rvalue) -> Operand {
        let place = self.temp_place(ty, rvalue);
        self.read(place)
    }

    /// Stores `rvalue` in a new temporary and returns its place.
    fn temp_place(&mut self, ty: Ty, rvalue: Rvalue) -> Place {
        let place = Place::local(self.new_local(ty, None));
        self.assign(place, rvalue);
        place
    }

    /// An operand reading the whole value in `place`, by `move` if its type
    /// is not copy and by `copy` otherwise, the one place where MIR building
    /// chooses (ADR 0098). A move carries the span of the expression being
    /// built.
    fn read(&self, place: Place) -> Operand {
        self.read_at(place, self.span)
    }

    /// [`Builder::read`], with the span of the expression whose value is
    /// moved.
    fn read_at(&self, place: Place, span: Span) -> Operand {
        // The place of code that cannot run may have no type, as `*p` with
        // `p` of type `!`; it is read as a copy, and nothing runs it.
        let ty = (place.projection.iter())
            .try_fold(self.locals[place.local.0 as usize].ty, |ty, elem| {
                try_projected_ty(ty, elem)
            });
        if ty.is_none_or(Ty::is_copy) {
            Operand::Copy(place)
        } else {
            Operand::Move(place, span)
        }
    }

    /// Stores the value of `operand` in a new temporary and returns a read
    /// of it, which keeps the span of the operand if it moves.
    fn spill(&mut self, operand: Operand) -> Operand {
        let ty = self.operand_ty(operand);
        let span = match operand {
            Operand::Move(_, span) => span,
            Operand::Copy(_) | Operand::Const(_) => self.span,
        };
        let place = self.temp_place(ty, Rvalue::Use(operand));
        self.read_at(place, span)
    }

    fn block(&mut self, block: &hir::Block) -> Operand {
        self.block_then(block, false)
    }

    /// A block's statements and its value. With `discarded`, its tail is a
    /// discarded place (ADR 0097), computed and not read.
    fn block_then(&mut self, block: &hir::Block, discarded: bool) -> Operand {
        for stmt in &block.stmts {
            if self.current.is_none() {
                // Unreachable code: nothing to emit.
                break;
            }
            match stmt {
                hir::Stmt::Let { local, init } => {
                    let value = self.expr(init);
                    let local = self.hir_locals[local];
                    // The write is at the initializer, not at the block: a
                    // read of a variable has no statement of its own, and the
                    // analyses that name the access point at this one.
                    let outer = std::mem::replace(&mut self.span, init.span);
                    self.assign(Place::local(local), Rvalue::Use(value));
                    self.span = outer;
                }
                hir::Stmt::Expr { expr, .. } => {
                    if self.is_discarded(expr) {
                        self.discard(expr);
                    } else {
                        self.expr(expr);
                    }
                }
            }
        }
        match &block.tail {
            Some(tail) if self.current.is_some() && discarded => {
                self.discard(tail);
                Operand::Const(Const::Unit)
            }
            Some(tail) if self.current.is_some() => self.expr(tail),
            _ => Operand::Const(Const::Unit),
        }
    }

    /// Whether `expr`, an expression statement, is a discarded place
    /// (ADR 0097): a place of a non-copy type, or a block, `critical` block
    /// included, whose tail is one. A place of a copy type is read as any
    /// expression, so that a volatile read written as a statement happens.
    fn is_discarded(&mut self, expr: &hir::Expr) -> bool {
        match &expr.kind {
            hir::ExprKind::Block(block)
            | hir::ExprKind::Critical(block)
            | hir::ExprKind::Unsafe(block) => block
                .tail
                .as_ref()
                .is_some_and(|tail| self.is_discarded(tail)),
            _ => is_place_expr(expr) && !self.ty_of(expr).is_copy(),
        }
    }

    /// Computes the discarded place `expr` and reads nothing (ADR 0098): an
    /// index in it is evaluated and checked, and no operand is made.
    fn discard(&mut self, expr: &hir::Expr) {
        if self.current.is_none() {
            return;
        }
        let outer = std::mem::replace(&mut self.span, expr.span);
        match &expr.kind {
            hir::ExprKind::Block(block) | hir::ExprKind::Unsafe(block) => {
                self.block_then(block, true);
            }
            hir::ExprKind::Critical(block) => {
                self.critical(block, true);
            }
            _ => {
                self.place(expr);
            }
        }
        self.span = outer;
    }

    /// A `critical` block: masks where it starts and puts back what it
    /// recorded where it ends (ADR 0086). The value is an operand read
    /// before the exit: a static is read into a temporary where it is
    /// written, and a local is no one else's. With `discarded`, the block's
    /// tail is a discarded place.
    fn critical(&mut self, block: &hir::Block, discarded: bool) -> Operand {
        let was = self.new_local(Ty::Int(hir::IntTy::U32), None);
        self.push(Statement::CriticalEnter(was));
        self.criticals.push(was);
        let value = self.block_then(block, discarded);
        self.criticals.pop();
        self.push(Statement::CriticalExit(was));
        value
    }

    /// Lowers an expression and returns its value. Expressions of type `()`
    /// and `!` return `const ()`.
    fn expr(&mut self, expr: &hir::Expr) -> Operand {
        // Unreachable code emits nothing. Lowering it anyway could open
        // blocks that look reachable, and use the `()` that stands for the
        // value of what diverged.
        if self.current.is_none() {
            return Operand::Const(Const::Unit);
        }
        let outer = std::mem::replace(&mut self.span, expr.span);
        let coercion = self.q.tables[self.instance].coercion(expr.id);
        let target = coercion.map(|target| self.q.mir_ty(target));
        // A reference to an array converted to a reference to a slice is a
        // borrow of the elements, made in place of the reference
        // (ADR 0108, 0109).
        if let Some(target @ Ty::Ref(to)) = target
            && let Ty::Slice(_) = to.referent
            && let Some(len) = reference_array_len(self.ty_of(expr))
        {
            let value = self.unsize_reference(expr, target, to.mutable, len);
            self.span = outer;
            return value;
        }
        let mut value = self.expr_kind(expr);
        // A pointer to an array converted to a slice, with its length
        // (ADR 0031), or a `&mut T` to a `&T` (ADR 0105).
        if let Some(target) = target
            && self.current.is_some()
        {
            value = match target {
                Ty::Ref(_) => self.share(value, target),
                _ => self.array_slice(value, target),
            };
        }
        self.span = outer;
        value
    }

    /// The reference to a slice of type `target` that the reference to an
    /// array of `len` elements `expr` converts to (ADR 0108, 0109): a borrow
    /// of `ConstSubslice(0, len)`. Of `place[0..len]` when `expr` is `&place`
    /// or `&mut place`, so that the conversion adds no borrow; else of
    /// `(*q)[0..len]`, with `q` the place holding the reference, which is not
    /// moved: a `&mut` is lent (ADR 0106).
    fn unsize_reference(
        &mut self,
        expr: &hir::Expr,
        target: Ty,
        mutable: bool,
        len: u64,
    ) -> Operand {
        let elements = PlaceElem::ConstSubslice(0, len);
        let place = if let hir::ExprKind::Ref { place, .. } = &expr.kind {
            match self.borrowed_place(place) {
                Some(place) => place.project(elements),
                // The value did not finish, and nothing follows.
                None => return Operand::Const(Const::Unit),
            }
        } else {
            let reference_ty = self.ty_of(expr);
            let value = self.expr_kind(expr);
            if self.current.is_none() {
                return Operand::Const(Const::Unit);
            }
            let q = match value.place() {
                Some(place) => place,
                None => self.temp_place(reference_ty, Rvalue::Use(value)),
            };
            q.project(PlaceElem::Deref).project(elements)
        };
        self.temp(target, Rvalue::Ref { mutable, place })
    }

    /// The place `&place` or `&mut place` borrows (ADR 0105, 0107): the place
    /// itself, or a variable of its own holding the value when `place` is not
    /// one. `None` when the value did not finish.
    fn borrowed_place(&mut self, place: &hir::Expr) -> Option<Place> {
        if is_borrowed_place(place) {
            return Some(self.place_then(place, false, true));
        }
        let referent = self.ty_of(place);
        let value = self.expr(place);
        // The value did not finish, and nothing follows.
        self.current?;
        // Never a temporary that is written again: the analysis would report
        // the compiler's own write while the borrow is in use.
        let local = Place::local(self.new_local(referent, None));
        self.assign(local, Rvalue::Use(value));
        Some(local)
    }

    /// The `&T` of type `ty` that a `&mut T` converts to: a shared borrow of
    /// `*q`, with `q` the place holding the `&mut` (the variable or parameter,
    /// or the temporary holding the value converted), which is not moved
    /// (ADR 0105, 0107).
    fn share(&mut self, mutable: Operand, ty: Ty) -> Operand {
        // A `&mut` is never a constant: a body that breaks this is caught by
        // the validator (T5), not here.
        let Some(q) = mutable.place() else {
            return mutable;
        };
        self.temp(
            ty,
            Rvalue::Ref {
                mutable: false,
                place: q.project(PlaceElem::Deref),
            },
        )
    }

    /// An argument of a call. A variable or a parameter `r` of type `&mut T`
    /// is lent to the call, not moved (ADR 0094, 0106): the call receives a
    /// reborrow `&mut *r`, and `r` is usable again after it (ADR 0107). Any
    /// other `&mut` is a value, moved as any value is.
    fn argument(&mut self, arg: &hir::Expr) -> Operand {
        match &arg.kind {
            hir::ExprKind::Local(local)
                if self.is_mut_variable(arg)
                    && self.q.tables[self.instance].coercion(arg.id).is_none()
                    // An earlier argument that does not finish (`f(return, r)`)
                    // leaves no block: nothing is lent then, and no dead
                    // temporary is declared.
                    && self.current.is_some() =>
            {
                let outer = std::mem::replace(&mut self.span, arg.span);
                let r = self.local(*local);
                let ty = self.ty_of(arg);
                let lent = self.temp(
                    ty,
                    Rvalue::Ref {
                        mutable: true,
                        place: r.project(PlaceElem::Deref),
                    },
                );
                self.span = outer;
                lent
            }
            _ => self.expr(arg),
        }
    }

    /// Whether `arg` is a variable or a parameter of type `&mut T`: as an
    /// argument it is borrowed (lent to the call, or converted to a `&T`), so
    /// it is a fresh temporary that nothing else writes, and it is not a
    /// simple expression (ADR 0107). A `&mut [T; N]` variable converted to a
    /// slice is borrowed the same way (ADR 0109).
    fn is_mut_variable(&mut self, arg: &hir::Expr) -> bool {
        matches!(arg.kind, hir::ExprKind::Local(_))
            && matches!(self.ty_of(arg), Ty::Ref(r) if r.mutable)
    }

    /// The slice of type `slice_ty` of the whole array `pointer` points to.
    fn array_slice(&mut self, pointer: Operand, slice_ty: Ty) -> Operand {
        let Ty::Ptr(ptr) = self.operand_ty(pointer) else {
            unreachable!("only pointers to arrays convert to slices")
        };
        let Ty::Array(_, len) = *ptr.pointee else {
            unreachable!("only pointers to arrays convert to slices")
        };
        self.temp(
            slice_ty,
            Rvalue::Slice {
                ptr: pointer,
                len: usize_const(len),
            },
        )
    }

    fn expr_kind(&mut self, expr: &hir::Expr) -> Operand {
        let ty = self.ty_of(expr);
        if ty == Ty::Type
            && let Some(value) = self.type_expr(expr)
        {
            return value;
        }
        let value = match &expr.kind {
            hir::ExprKind::Int(value) => {
                let Ty::Int(int) = ty else {
                    unreachable!("integer literals have integer types")
                };
                Operand::Const(Const::Int(*value, int))
            }
            hir::ExprKind::Byte(value) => Operand::Const(Const::Int(*value as u64, hir::IntTy::U8)),
            hir::ExprKind::Bool(value) => Operand::Const(Const::Bool(*value)),
            hir::ExprKind::Unit => Operand::Const(Const::Unit),
            hir::ExprKind::Const(id) => {
                let value = self.const_value(*id);
                self.const_operand(ty, DataSource::Const(*id), value)
            }
            hir::ExprKind::Comptime(inner) => {
                let value = self.comptime_value(inner);
                self.const_operand(ty, DataSource::Comptime(self.instance, inner.id), value)
            }
            hir::ExprKind::ComptimeParam(index) => self.comptime_param(ty, *index),
            hir::ExprKind::Variant(id, index, args) => self.variant(ty, *id, *index, args),
            // A device is read one register at a time: the type checker
            // rejects reading one whole (ADR 0058), and its registers are
            // places reached through `place`.
            hir::ExprKind::Peripheral(_)
            | hir::ExprKind::TypeValue(_)
            | hir::ExprKind::PtrTy { .. }
            | hir::ExprKind::AppliedTy(..)
            | hir::ExprKind::MadeType(_)
            | hir::ExprKind::NotAType(_) => {
                unreachable!(
                    "a peripheral is only reached through its registers, and a type is built by `type_expr`"
                )
            }
            // `Self::V` in a function of a made type, resolved by type
            // checking in the instance, as a `.V` is (ADR 0130).
            hir::ExprKind::MadeVariant(_, _, args) => {
                let (id, index) = self.q.tables[self.instance].variant(expr.id);
                self.variant(ty, id, index, args)
            }
            // `A::f(..)` and `A::V(..)` through a type value: a call of the
            // function type checking found in the instance, or the variant
            // (ADR 0130).
            hir::ExprKind::TypePath { args, .. } => {
                match self.q.tables[self.instance].type_path_fn(expr.id) {
                    Some(function) => {
                        let args = args.as_deref().unwrap_or_default();
                        let (callee, runtime) = self.callee_of(expr, function, 0, args);
                        let args = self.operands_of(&runtime);
                        let dest = self.result_place(ty);
                        self.call(dest, callee, args);
                        self.read_result(dest)
                    }
                    None => {
                        let (id, index) = self.q.tables[self.instance].variant(expr.id);
                        self.variant(ty, id, index, args)
                    }
                }
            }
            // `A { .. }` through a type value: the literal of the struct it
            // is in the instance, each field at the index type checking found
            // (ADR 0130).
            hir::ExprKind::TypeLit { fields, .. } => {
                let value = Place::local(self.new_local(ty, None));
                let indices = self.q.tables[self.instance]
                    .literal_fields(expr.id)
                    .to_vec();
                for (index, (_, _, init)) in indices.iter().zip(fields) {
                    let init = self.expr(init);
                    self.assign(value.project(PlaceElem::Field(*index)), Rvalue::Use(init));
                }
                if let Ty::Struct(s) = ty
                    && s.def().linear
                {
                    self.push(Statement::New(value, self.span));
                }
                self.read(value)
            }
            // Resolved by type checking, as `E::V` is by name (ADR 0044).
            hir::ExprKind::ContextVariant(_, _, args) => {
                let (id, index) = self.q.tables[self.instance].variant(expr.id);
                self.variant(ty, id, index, args)
            }
            hir::ExprKind::SizeOf(_) | hir::ExprKind::AlignOf(_) | hir::ExprKind::OffsetOf(..) => {
                usize_const(self.layout_query(expr))
            }
            // An element does not finish, so there is no array: the
            // elements run, and nothing is stored (ADR 0034).
            hir::ExprKind::Array(elems) if ty == Ty::Never => {
                for elem in elems {
                    self.expr(elem);
                }
                Operand::Const(Const::Unit)
            }
            hir::ExprKind::Repeat(value, _) if ty == Ty::Never => {
                self.expr(value);
                Operand::Const(Const::Unit)
            }
            hir::ExprKind::Array(elems) => {
                let array = Place::local(self.new_local(ty, None));
                // Each element is stored as soon as it is evaluated, so a
                // later element cannot change it (ADR 0018).
                for (i, elem) in elems.iter().enumerate() {
                    let value = self.expr(elem);
                    let place = array.project(PlaceElem::ConstIndex(i as u64));
                    self.assign(place, Rvalue::Use(value));
                }
                self.read(array)
            }
            hir::ExprKind::Repeat(value, len) => {
                let len = &self
                    .q
                    .array_len(*len)
                    .expect("well-typed programs have their lengths");
                // A non-copy element is a variant written without payload
                // values (ADR 0096): each element gets its tag, and no value
                // is evaluated or copied (ADR 0098).
                let tagged = match ty {
                    Ty::Array(Ty::Enum(e), _) if !e.def().copy => self
                        .payload_free_variant(value)
                        .map(|(id, index)| (id, index, e.def().int)),
                    _ => None,
                };
                if let Some((id, index, int)) = tagged {
                    let tag = match self.discriminant(id, index) {
                        Some(value) => Operand::Const(Const::Int(value, int)),
                        None => {
                            // Reported where it failed; the body is not used.
                            self.failed = true;
                            Operand::Const(Const::Int(0, int))
                        }
                    };
                    let array = Place::local(self.new_local(ty, None));
                    self.fill_with(array, *len, |this, elem| {
                        this.assign(elem.project(PlaceElem::Tag), Rvalue::Use(tag));
                    });
                    self.read(array)
                } else {
                    // Evaluated exactly once, whatever the length (ADR 0021).
                    let value = self.expr(value);
                    let array = Place::local(self.new_local(ty, None));
                    self.fill_with(array, *len, |this, elem| {
                        this.assign(elem, Rvalue::Use(value));
                    });
                    self.read(array)
                }
            }
            hir::ExprKind::Local(local) => {
                let place = self.local(*local);
                self.read(place)
            }
            hir::ExprKind::Call { callee, args } => {
                let (callee, runtime) = self.callee_of(expr, *callee, 0, args);
                let args = self.operands_of(&runtime);
                let dest = self.result_place(ty);
                self.call(dest, callee, args);
                self.read_result(dest)
            }
            // The call as written with the receiver explicit, first
            // (ADR 0114). A receiver that does not finish ends the value, and
            // the arguments never run.
            hir::ExprKind::MethodCall { receiver, args, .. } => {
                if self.ty_of(receiver) == Ty::Never {
                    self.expr(receiver);
                    return Operand::Const(Const::Unit);
                }
                let function = self.q.tables[self.instance].method(expr.id);
                let receiver = self.receiver(receiver, function);
                let (callee, runtime) = self.callee_of(expr, function, 1, args);
                let args = self.method_operands(receiver, &runtime);
                let dest = self.result_place(ty);
                self.call(dest, callee, args);
                self.read_result(dest)
            }
            // `Self { .. }` in a function of a made type is the literal of the
            // type of the instance, the type of the expression (ADR 0130).
            hir::ExprKind::StructLit(_, fields) | hir::ExprKind::MadeStructLit(_, fields) => {
                let value = Place::local(self.new_local(ty, None));
                // In the order written, each stored as soon as it is
                // evaluated (ADR 0018).
                for (index, init) in fields {
                    let init = self.expr(init);
                    self.assign(value.project(PlaceElem::Field(*index)), Rvalue::Use(init));
                }
                // The value is complete after its last field, and before it
                // is moved: a `?` among the fields returns before it exists
                // (ADR 0103).
                if let Ty::Struct(s) = ty
                    && s.def().linear
                {
                    self.push(Statement::New(value, self.span));
                }
                self.read(value)
            }
            hir::ExprKind::BitStructLit(s, fields, rest) => self.bit_struct_lit(*s, fields, *rest),
            // A bit field is no place in memory: the whole value is read,
            // and the field taken from it (ADR 0059).
            hir::ExprKind::Field(base, _, _)
                if let Some((id, index)) = self.q.tables[self.instance].bit_field(expr.id) =>
            {
                self.read_bit_field(base, id, index)
            }
            hir::ExprKind::Deref(_)
            | hir::ExprKind::Index(..)
            | hir::ExprKind::Subslice { .. }
            | hir::ExprKind::Field(..)
            | hir::ExprKind::Static(_)
            | hir::ExprKind::ByteString(_) => {
                let place = self.place(expr);
                if matches!(ty, Ty::Unit | Ty::Never) {
                    // Read all the same, to check it at compile time: it
                    // may be a static that cannot be read (ADR 0030).
                    let read = self.read(place);
                    self.temp(ty, Rvalue::Use(read));
                    Operand::Const(Const::Unit)
                } else {
                    // Read now: a volatile read must happen exactly here, and
                    // a later write must not change what was read.
                    let read = self.read(place);
                    self.temp(ty, Rvalue::Use(read))
                }
            }
            // A negative literal is a constant, so `x / -1` is known to divide
            // by -1 (two's complement: `-v` is `0 - v`, wrapped).
            hir::ExprKind::Unary(UnOp::Neg, operand)
                if let hir::ExprKind::Int(value) = operand.kind
                    && let Ty::Int(int) = ty =>
            {
                Operand::Const(Const::Int(value.wrapping_neg() & int.mask(), int))
            }
            hir::ExprKind::Unary(op, operand) => {
                let operand = self.expr(operand);
                self.temp(ty, Rvalue::Unary(*op, operand))
            }
            hir::ExprKind::Binary(op, lhs, rhs, op_span) => {
                let mut lhs_value = self.expr(lhs);
                // Reading a local is deferred to where its operand is used;
                // if evaluating the right side could assign it, read now.
                if lhs_value.place().is_some() && !is_simple(rhs) {
                    lhs_value = self.spill(lhs_value);
                }
                let lhs_ty = self.operand_ty(lhs_value);
                let lhs = lhs_value;
                let rhs_value = self.expr(rhs);
                if op.is_shift() {
                    self.check_shift(lhs_ty, rhs);
                }
                // After a reported zero divisor the body is not used, but
                // the code after it is built, to check it too.
                let reported = self.check_divisor(*op, rhs);
                let rhs = rhs_value;
                if matches!(op, BinOp::Div | BinOp::Rem) && !reported {
                    self.divide(*op, lhs, rhs, ty, *op_span)
                } else {
                    self.temp(ty, Rvalue::Binary(*op, lhs, rhs))
                }
            }
            // What a raw slice points to has no address of its own: `&raw` of
            // it is the slice, with the mutability asked for (ADR 0031). What
            // a reference to a slice refers to is a place of type `[T]`
            // (ADR 0109), below.
            hir::ExprKind::AddrOf { place, .. }
                if let hir::ExprKind::Deref(pointer) = &place.kind
                    && let Ty::Ptr(_) = self.ty_of(pointer)
                    && self.ty_of(pointer).slice_elem().is_some() =>
            {
                let slice = self.expr(pointer);
                if self.current.is_none() {
                    // The slice did not finish, and nothing follows.
                    return Operand::Const(Const::Unit);
                }
                // The slice may be `*mut` or volatile, and the result not:
                // both types have one representation, so it is a copy.
                self.temp(ty, Rvalue::Use(slice))
            }
            // The peripheral's address, with the mutability asked for: a
            // peripheral is not `mut`, and both pointers have one
            // representation (ADR 0058).
            hir::ExprKind::AddrOf { place, .. }
                if let hir::ExprKind::Peripheral(id) = &place.kind =>
            {
                let p = self.q.mir_peripheral(*id);
                self.temp(ty, Rvalue::Use(Operand::Const(Const::Peripheral(p))))
            }
            hir::ExprKind::AddrOf { mutable, place } => {
                let place = self.place_then(place, false, true);
                self.temp(
                    ty,
                    Rvalue::AddressOf {
                        mutable: *mutable,
                        place,
                    },
                )
            }
            // A reference to a place, or to the value in a variable of its own
            // (ADR 0105, 0107).
            hir::ExprKind::Ref { mutable, place, .. } => {
                let Some(place) = self.borrowed_place(place) else {
                    // The value did not finish, and nothing follows.
                    return Operand::Const(Const::Unit);
                };
                self.temp(
                    ty,
                    Rvalue::Ref {
                        mutable: *mutable,
                        place,
                    },
                )
            }
            hir::ExprKind::Cast(operand, _, _) => {
                let operand = self.expr(operand);
                self.cast(operand, ty)
            }
            // The length of a reference to an array is the array's: the
            // reference is evaluated, and not moved (ADR 0109).
            hir::ExprKind::Len(slice) if let Some(len) = reference_array_len(self.ty_of(slice)) => {
                self.expr(slice);
                usize_const(if self.current.is_some() { len } else { 0 })
            }
            // Reads the slice, never what it points to (ADR 0031).
            hir::ExprKind::Len(slice) => match self.expr(slice).place() {
                Some(place) if self.current.is_some() => self.temp(ty, Rvalue::SliceLen(place)),
                // The slice did not finish, and nothing follows.
                _ => usize_const(0),
            },
            // The place of the value ended: a local or a field of one, or the
            // temporary that holds a value computed here (ADR 0103).
            hir::ExprKind::End(operand) => {
                if self.ty_of(operand) == Ty::Never {
                    self.expr(operand);
                } else {
                    let place = self.place(operand);
                    self.push(Statement::End(place, operand.span));
                }
                Operand::Const(Const::Unit)
            }
            // The answer for a type that is a constant, known now; asked when
            // the body runs for one computed by it (ADR 0131, 0145).
            hir::ExprKind::TypeQuery(query, operand) => match self.expr(operand) {
                Operand::Const(Const::Type(number, _)) => {
                    match self.q.type_query(*query, u64::from(number)) {
                        Some(answer) => Operand::Const(Const::Bool(answer)),
                        // A failure reported where it is: the body is not
                        // used.
                        None => {
                            self.failed = true;
                            Operand::Const(Const::Bool(false))
                        }
                    }
                }
                operand if self.current.is_some() => {
                    self.temp(ty, Rvalue::TypeQuery(*query, operand))
                }
                _ => Operand::Const(Const::Bool(false)),
            },
            hir::ExprKind::MemberQuery {
                query,
                ty: operand,
                name,
                index,
            } => {
                let exprs: Vec<&hir::Expr> = std::iter::once(&**operand)
                    .chain(index.as_deref())
                    .collect();
                let mut operands = self.operands_of(&exprs).into_iter();
                match operands.next() {
                    Some(operand) => self.member_query(*query, operand, operands.next(), name, ty),
                    None => Operand::Const(Const::Unit),
                }
            }
            // Checking it is an error, reported then, so the body did not
            // check and is not used (ADR 0144).
            hir::ExprKind::CompileError { .. } => {
                self.failed = true;
                Operand::Const(Const::Unit)
            }
            hir::ExprKind::Slice(pointer, len) => {
                let mut ptr = self.expr(pointer);
                // Read now if evaluating the length could assign it.
                if ptr.place().is_some() && !is_simple(len) {
                    ptr = self.spill(ptr);
                }
                let len = self.expr(len);
                if ty == Ty::Never {
                    Operand::Const(Const::Unit)
                } else {
                    self.temp(ty, Rvalue::Slice { ptr, len })
                }
            }
            hir::ExprKind::Assign(place, value)
                if let hir::ExprKind::Field(base, _, name) = &place.kind
                    && let Some((id, index)) = self.q.tables[self.instance].bit_field(place.id) =>
            {
                self.assign_bit_field(base, id, index, *name, value);
                Operand::Const(Const::Unit)
            }
            hir::ExprKind::Assign(place, value) => {
                // The value is evaluated before the place, as in Rust.
                let value = self.expr(value);
                let place = self.place(place);
                self.assign(place, Rvalue::Use(value));
                Operand::Const(Const::Unit)
            }
            hir::ExprKind::CompoundAssign(op, place, value, op_span)
                if let hir::ExprKind::Field(base, _, name) = &place.kind
                    && let Some((id, index)) = self.q.tables[self.instance].bit_field(place.id) =>
            {
                self.compound_assign_bit_field(*op, base, id, index, *name, value, *op_span);
                Operand::Const(Const::Unit)
            }
            hir::ExprKind::CompoundAssign(op, place, value_expr, op_span) => {
                let value = self.expr(value_expr);
                let place = self.place(place);
                if op.is_shift() {
                    let shifted = self.place_ty(place);
                    self.check_shift(shifted, value_expr);
                }
                let reported = self.check_divisor(*op, value_expr);
                if matches!(op, BinOp::Div | BinOp::Rem) && !reported {
                    let ty = self.place_ty(place);
                    let quotient = self.divide(*op, Operand::Copy(place), value, ty, *op_span);
                    self.assign(place, Rvalue::Use(quotient));
                } else {
                    self.assign(place, Rvalue::Binary(*op, Operand::Copy(place), value));
                }
                Operand::Const(Const::Unit)
            }
            hir::ExprKind::Assert(cond, None, keyword) => {
                let cond = self.expr(cond);
                self.panic_unless(cond, PanicCause::AssertionFailed(None), *keyword);
                Operand::Const(Const::Unit)
            }
            hir::ExprKind::Assert(cond_expr, Some(message), keyword) => {
                let cond = self.expr(cond_expr);
                // Like the right operand of `||`: the message is evaluated
                // only if the assertion fails (ADR 0031), so it cannot run
                // when the condition is known to hold (ADR 0032).
                let holds = self.known_condition(cond_expr) == Some(true);
                if self.current.is_some() {
                    let ok_bb = self.new_block();
                    let fail_bb = self.new_block();
                    self.terminate(Terminator::If {
                        cond,
                        then: ok_bb,
                        else_: fail_bb,
                    });
                    self.current = Some(fail_bb);
                    let value = self.checked_if(!holds, |this| this.expr(message));
                    // A message that diverges, as `return 4`, leaves no
                    // block to fill and call from.
                    if self.current.is_some() {
                        let panic = self.assert_panic(value, message.span, *keyword);
                        self.terminate(panic);
                    }
                    self.current = Some(ok_bb);
                }
                Operand::Const(Const::Unit)
            }
            hir::ExprKind::Block(block) | hir::ExprKind::Unsafe(block) => self.block(block),
            // Puts back what it recorded before each jump that leaves it too
            // (ADR 0086).
            hir::ExprKind::Critical(block) => self.critical(block, false),
            hir::ExprKind::Logical(op, lhs, rhs) => self.logical(*op, lhs, rhs),
            hir::ExprKind::If {
                cond, then, else_, ..
            } => {
                // An `if` whose branch type checking chose has no condition
                // and no branch here (ADR 0143).
                match self.q.tables[self.instance].taken().condition(expr.id) {
                    Some(condition) => self.taken_branch(ty, condition, then, else_.as_deref()),
                    None => self.if_(ty, cond, then, else_.as_deref()),
                }
            }
            hir::ExprKind::While {
                cond,
                variant,
                body,
            } => {
                let state = variant.as_deref().and_then(|v| self.variant_enter(v));
                let head = self.new_block();
                self.terminate(Terminator::Goto(head));
                self.current = Some(head);
                let cond_expr = cond;
                let cond = self.expr(cond_expr);
                let known = self.known_condition(cond_expr);
                let body_bb = self.new_block();
                let exit = self.new_block();
                self.terminate(Terminator::If {
                    cond,
                    then: body_bb,
                    else_: exit,
                });
                self.current = Some(body_bb);
                self.checked_if(known != Some(false), |this| {
                    if let (Some(variant), Some(state)) = (variant.as_deref(), &state) {
                        this.variant_check(variant, state);
                    }
                    this.in_loop(expr.id, head, Some(exit), None, |this| {
                        this.block(body);
                    })
                });
                if self.current.is_some() {
                    self.terminate(Terminator::Goto(head));
                }
                self.current = Some(exit);
                Operand::Const(Const::Unit)
            }
            // The blocks of ADR 0152, "Meaning": `next` and `end` are locals
            // that no name reaches; the step comes before the body, so a
            // `continue`, which goes to the head, never skips it.
            hir::ExprKind::For {
                local,
                start,
                end,
                body,
                ..
            } => {
                let variable = Place::local(self.hir_locals[local]);
                let Ty::Int(int) = self.place_ty(variable) else {
                    // Type checking rejected any other type.
                    return Operand::Const(Const::Unit);
                };
                let next = Place::local(self.new_local(Ty::Int(int), None));
                let last = Place::local(self.new_local(Ty::Int(int), None));
                // `START` is stored before `END` is evaluated, as in the
                // block the loop stands for.
                let first_value = self.expr(start);
                self.assign(next, Rvalue::Use(first_value));
                let last_value = self.expr(end);
                self.assign(last, Rvalue::Use(last_value));
                if self.current.is_none() {
                    return Operand::Const(Const::Unit);
                }
                let can_run = self.for_can_run(start, end);
                let head = self.new_block();
                self.terminate(Terminator::Goto(head));
                self.current = Some(head);
                let more = self.temp(
                    Ty::Bool,
                    Rvalue::Binary(BinOp::Lt, Operand::Copy(next), Operand::Copy(last)),
                );
                let body_bb = self.new_block();
                let exit = self.new_block();
                self.terminate(Terminator::If {
                    cond: more,
                    then: body_bb,
                    else_: exit,
                });
                self.current = Some(body_bb);
                self.checked_if(can_run, |this| {
                    this.assign(variable, Rvalue::Use(Operand::Copy(next)));
                    // `next < end`, so the step does not wrap.
                    this.assign(
                        next,
                        Rvalue::Binary(
                            BinOp::Add,
                            Operand::Copy(next),
                            Operand::Const(Const::Int(1, int)),
                        ),
                    );
                    this.in_loop(expr.id, head, Some(exit), None, |this| {
                        this.block(body);
                    })
                });
                if self.current.is_some() {
                    self.terminate(Terminator::Goto(head));
                }
                self.current = Some(exit);
                Operand::Const(Const::Unit)
            }
            hir::ExprKind::Loop { variant, body } => {
                let result = self.result_place(ty);
                let state = variant.as_deref().and_then(|v| self.variant_enter(v));
                let head = self.new_block();
                self.terminate(Terminator::Goto(head));
                self.current = Some(head);
                if let (Some(variant), Some(state)) = (variant.as_deref(), &state) {
                    self.variant_check(variant, state);
                }
                let scope = self.in_loop(expr.id, head, None, result, |this| {
                    this.block(body);
                });
                if self.current.is_some() {
                    self.terminate(Terminator::Goto(head));
                }
                // Without a `break`, nothing follows the loop.
                self.current = scope.break_to;
                self.read_result(result)
            }
            hir::ExprKind::Match {
                scrutinee,
                arms,
                keyword,
            } => self.match_(ty, scrutinee, arms, *keyword),
            hir::ExprKind::Try(operand, question) => self.try_(ty, operand, *question),
            hir::ExprKind::Break { target, value } => {
                let value = value.as_ref().map(|v| self.expr(v));
                let index = self.loop_index(*target);
                if let (Some(place), Some(value)) = (self.loops[index].result, value) {
                    self.assign(place, Rvalue::Use(value));
                }
                if self.current.is_some() {
                    self.leave_criticals(self.loops[index].criticals);
                    let exit = match self.loops[index].break_to {
                        Some(exit) => exit,
                        None => {
                            let exit = self.new_block();
                            self.loops[index].break_to = Some(exit);
                            exit
                        }
                    };
                    self.terminate(Terminator::Goto(exit));
                }
                Operand::Const(Const::Unit)
            }
            hir::ExprKind::Continue { target } => {
                let scope = &self.loops[self.loop_index(*target)];
                let (head, depth) = (scope.continue_to, scope.criticals);
                if self.current.is_some() {
                    self.leave_criticals(depth);
                    self.terminate(Terminator::Goto(head));
                }
                Operand::Const(Const::Unit)
            }
            hir::ExprKind::Asm(asm) => self.asm(expr, asm),
            hir::ExprKind::Return(value) => {
                let value = value.as_ref().map(|v| (self.expr(v), v.span));
                if let Some((value, at)) = value
                    && self.locals[0].ty != Ty::Unit
                {
                    // At the operand, as the write of a body's tail is
                    // (ADR 0118).
                    self.assign_at(at, Place::local(Local::RETURN), Rvalue::Use(value));
                }
                if self.current.is_some() {
                    self.leave_criticals(0);
                    self.terminate(Terminator::Return);
                }
                Operand::Const(Const::Unit)
            }
        };

        // Control cannot continue past an expression of type `!`.
        if ty == Ty::Never && self.current.is_some() {
            self.terminate(Terminator::Unreachable);
        }
        value
    }

    /// `match` (ADR 0037, 0040), of type `ty`: the scrutinee is read once,
    /// before any arm. On an integer, a `bool` or an enum without
    /// payloads, a switch on it jumps to the first arm whose pattern
    /// matches. The catch-all arm is the default. Without one, every value
    /// of an integer or `bool` is listed, so the default cannot be reached,
    /// while an enum may hold a value that is no variant, for which the
    /// default calls the panic function (ADR 0036). With a known scrutinee,
    /// only the arm it takes is checked (ADR 0032). On an enum with
    /// payloads, a switch on the tag starts, for each variant the arms
    /// name, the chain of the alternatives naming it, tested in arm order
    /// (ADR 0042). Either way, each arm's expression is built once. The
    /// call to the panic function is located at `keyword`, the `match`
    /// (ADR 0053).
    fn match_(
        &mut self,
        ty: Ty,
        scrutinee: &hir::Expr,
        arms: &[hir::Arm],
        keyword: Span,
    ) -> Operand {
        let scrutinee_ty = self.ty_of(scrutinee);
        let hir_ty = self.q.tables[self.instance].expr_ty(scrutinee.id);
        let chains = matches!(hir_ty, hir::Ty::Enum(e) if e.payloads);
        // A place of a non-copy type is tested where it is, with no copy of
        // it, and its bindings move out of it (ADR 0098). Type checking has
        // rejected a `match` on a struct or an array, so it is an enum with
        // payloads.
        let in_place = (chains && !scrutinee_ty.is_copy() && is_place_expr(scrutinee))
            .then(|| self.place_at(scrutinee));
        let value = match in_place {
            Some(_) => Operand::Const(Const::Unit),
            None => self.expr(scrutinee),
        };
        if self.current.is_none() {
            // The scrutinee did not finish, and nothing follows.
            return Operand::Const(Const::Unit);
        }
        // On an enum the `match` needs the values of, one of which failed
        // or repeats, which was reported, exhaustiveness was not checked,
        // so a variant may lack an arm at some position, and the `match`
        // would panic on it as if it were no variant. The body is not used,
        // so nothing more is reported (ADR 0040). Type checking asked about
        // the same enums.
        let needed = self.q.enums_needed(hir_ty, arms);
        if needed.into_iter().any(|id| !self.q.enum_ok(id)) {
            self.failed = true;
        }
        // Read where it is written (ADR 0018), into a temporary that the
        // tests and the variables the arms bind share, unless it is one.
        let discr = match value.place() {
            Some(place)
                if !place.projection.is_empty()
                    || self.locals[place.local.0 as usize].name.is_some() =>
            {
                self.spill(value)
            }
            _ => value,
        };
        // An arm none of whose alternatives matches a value has no block: it
        // is no code (ADR 0138). Only on an enum with payloads can there be one.
        let mut blocks: Vec<Option<BasicBlock>> = Vec::with_capacity(arms.len());
        for arm in arms {
            let runs = !chains || !self.matches_no_value(&arm.pattern);
            blocks.push(runs.then(|| self.new_block()));
        }
        let taken = if chains {
            let Some(place) = in_place.or(discr.place()) else {
                unreachable!("an enum with payloads is an aggregate, read from a place")
            };
            self.chains(place, hir_ty, arms, &blocks, keyword);
            // No value of an enum with payloads is known (ADR 0039).
            None
        } else {
            // Every arm has its block here.
            let blocks: Vec<BasicBlock> = blocks.iter().flatten().copied().collect();
            self.switch(scrutinee, scrutinee_ty, discr, arms, &blocks, keyword)
        };

        let result = self.result_place(ty);
        let mut ends = Vec::with_capacity(arms.len());
        for (i, (arm, &block)) in arms.iter().zip(&blocks).enumerate() {
            // With no block, nothing of the arm is built and none of its
            // checks is made: it is type checked only (ADR 0138).
            self.current = block;
            // After a switch, a `let` arm copies the scrutinee; no
            // alternative of an or-pattern binds a variable there, since a
            // `let` alternative is dead or binds a name the others do not.
            // The chains copied what their alternatives bind on their way
            // (ADR 0042).
            if !chains && let hir::PatternKind::Binding { local, .. } = arm.pattern.kind {
                let local = self.hir_locals[&local];
                self.assign(Place::local(local), Rvalue::Use(discr));
            }
            let can_run = block.is_some() && taken.is_none_or(|taken| taken == Some(i));
            let value = self.checked_if(can_run, |this| this.expr(&arm.body));
            self.store_result(result, value);
            ends.push(self.current.take());
        }
        self.join(&ends);
        self.read_result(result)
    }

    /// `operand?` (ADR 0046), of type `ty`: the operand is read once, into
    /// a temporary unless it is one, and a switch on its tag goes, for
    /// `Some` or `Ok`, to a block that copies the payload into the result;
    /// for `None` or `Err`, to one that builds `.None` or `.Err(x)` in the
    /// return place and returns; and for a tag that is no variant, to the
    /// panic function, as a `match` without a catch-all arm does
    /// (ADR 0036, 0040), located at `question`, the `?` (ADR 0053).
    fn try_(&mut self, ty: Ty, operand: &hir::Expr, question: Span) -> Operand {
        let operand_ty = self.ty_of(operand);
        let hir::Ty::Enum(e) = self.q.tables[self.instance].expr_ty(operand.id) else {
            // `!`: nothing follows the operand.
            self.expr(operand);
            return Operand::Const(Const::Unit);
        };
        let value = self.expr(operand);
        if self.current.is_none() {
            return Operand::Const(Const::Unit);
        }
        let place = match value.place() {
            Some(place)
                if place.projection.is_empty()
                    && self.locals[place.local.0 as usize].name.is_none() =>
            {
                place
            }
            _ => {
                let temp = Place::local(self.new_local(operand_ty, None));
                self.assign(temp, Rvalue::Use(value));
                temp
            }
        };
        let (builtin, success, failure) = self
            .q
            .try_variants(e.id)
            .expect("`?` takes an `Option` or a `Result`");
        // Neither case is taken when its variant has no value, as a `match`
        // takes no arm for it: its payload would be a `!` read from memory
        // (ADR 0138).
        let success_bb = self
            .q
            .variant_has_value(e.id, success)
            .then(|| self.new_block());
        let failure_bb = self
            .q
            .variant_has_value(e.id, failure)
            .then(|| self.new_block());
        let panic_bb = self.panic_block(question);
        // Known without evaluation (ADR 0045).
        let tag = |this: &mut Self, id: hir::EnumId, index: u32| {
            this.discriminant(id, index)
                .expect("the values of `Option` and `Result` are known")
        };
        let mut cases = Vec::with_capacity(2);
        if let Some(block) = success_bb {
            cases.push((tag(self, e.id, success), block));
        }
        if let Some(block) = failure_bb {
            cases.push((tag(self, e.id, failure), block));
        }
        self.terminate(Terminator::Switch {
            discr: Operand::Copy(place.project(PlaceElem::Tag)),
            cases: cases.leak(),
            otherwise: panic_bb,
        });

        // The function returns the same kind of enum, with the operand's
        // error type for a `Result` (ADR 0046).
        if let Some(failure_bb) = failure_bb {
            self.current = Some(failure_bb);
            let hir = self.q.hir;
            let ret_ty = hir.fn_(self.fn_id).ret;
            let hir::Ty::Enum(r) = self.q.normalize(ret_ty) else {
                unreachable!("`?` is in a function returning an `Option` or a `Result`")
            };
            let ret = Place::local(Local::RETURN);
            let Ty::Enum(ret_enum) = self.locals[Local::RETURN.0 as usize].ty else {
                unreachable!("an `Option` or a `Result` is an enum with payloads")
            };
            if builtin == hir::BuiltinEnum::Result {
                let error = place.project(PlaceElem::Payload {
                    variant: failure,
                    index: 0,
                });
                let returned = ret.project(PlaceElem::Payload {
                    variant: failure,
                    index: 0,
                });
                let error = self.read(error);
                self.assign(returned, Rvalue::Use(error));
            }
            let ret_tag = tag(self, r.id, failure);
            self.assign(
                ret.project(PlaceElem::Tag),
                Rvalue::Use(Operand::Const(Const::Int(ret_tag, ret_enum.def().int))),
            );
            self.leave_criticals(0);
            self.terminate(Terminator::Return);
        }

        // With no success case, nothing follows: the value has type `!`.
        self.current = success_bb;
        let payload = place.project(PlaceElem::Payload {
            variant: success,
            index: 0,
        });
        if success_bb.is_none() || matches!(ty, Ty::Unit) {
            Operand::Const(Const::Unit)
        } else {
            let payload = self.read(payload);
            self.temp(ty, Rvalue::Use(payload))
        }
    }

    /// The switch of a `match` on `discr`, an integer, `bool` or enum
    /// without payloads, of type `ty`, to the `blocks` of its arms; returns
    /// the arm a known scrutinee takes, as `known_arm` does. A call to the
    /// panic function is located at `at` (ADR 0053).
    fn switch(
        &mut self,
        scrutinee: &hir::Expr,
        ty: Ty,
        discr: Operand,
        arms: &[hir::Arm],
        blocks: &[BasicBlock],
        at: Span,
    ) -> Option<Option<usize>> {
        let is_enum = matches!(
            self.q.tables[self.instance].expr_ty(scrutinee.id),
            hir::Ty::Enum(_)
        );
        // For each arm, the values its alternatives match, `None` for every
        // value. Type checking rejects an arm after a catch-all, and a value
        // listed twice, except on an enum two of whose variants have one
        // value, which was reported (ADR 0035, 0037). The arms keep their
        // order all the same: a value goes to the first arm that lists it,
        // and nothing after a catch-all is a case, so that the switch never
        // holds a value twice.
        let mut values = Vec::with_capacity(arms.len());
        let mut cases = Vec::new();
        let mut otherwise = None;
        for (arm, &block) in arms.iter().zip(blocks) {
            let arm_values: Vec<Option<u64>> = arm
                .pattern
                .alternatives()
                .iter()
                .map(|alternative| self.pattern_value(alternative, ty))
                .collect();
            if arm_values.contains(&None) {
                otherwise = otherwise.or(Some(block));
            } else if otherwise.is_none() {
                for &value in arm_values.iter().flatten() {
                    if !cases.iter().any(|&(case, _)| case == value) {
                        cases.push((value, block));
                    }
                }
            }
            values.push(arm_values);
        }
        let taken = self.known_arm(scrutinee, &values);
        let unlisted = otherwise.is_none().then(|| self.new_block());
        self.terminate(Terminator::Switch {
            discr,
            cases: cases.leak(),
            otherwise: otherwise.or(unlisted).expect("a default block exists"),
        });
        if let Some(block) = unlisted {
            self.current = Some(block);
            // Never assumed to hold a variant (ADR 0036).
            let end = if is_enum {
                self.panic(PanicCause::NoVariant, at)
            } else {
                Terminator::Unreachable
            };
            self.terminate(end);
        }
        taken
    }

    /// The tests of a `match` on an enum with payloads, held in
    /// `scrutinee`, of type `ty`, from the current block to the `blocks`
    /// of its arms (ADR 0042). A switch on the tag has a case for each
    /// variant that an alternative at the top names, in the order first
    /// named, leading to the variant's chain: each alternative naming it,
    /// in arm order, tested in turn, a failed test going to the next, and
    /// then the first catch-all arm, or else the call to the panic
    /// function. The default goes to the catch-all arm, or calls the panic
    /// function, for the variants no arm names and the tags that are no
    /// variant. Without a catch-all arm, the default and every chain share
    /// one block calling the panic function. A `let` catch-all arm is
    /// entered at one block, which copies the scrutinee into its variable.
    /// The call to the panic function is located at `at` (ADR 0053).
    fn chains(
        &mut self,
        scrutinee: Place,
        ty: hir::Ty,
        arms: &[hir::Arm],
        blocks: &[Option<BasicBlock>],
        at: Span,
    ) {
        let hir::Ty::Enum(e) = ty else {
            unreachable!("chains test enums with payloads")
        };
        let head = self.current;
        // The alternatives naming each variant, with the blocks of their
        // arms, up to the first `_` or `let` alternative, which makes its arm
        // the catch-all one: an arm after it is dead, which is an error
        // (ADR 0037). An alternative that matches no value is in no chain, and
        // an arm with only such alternatives has no block (ADR 0138).
        let mut chains: Vec<(u32, Vec<(BasicBlock, &hir::Pattern)>)> = Vec::new();
        let mut catch_all = None;
        'arms: for (arm, &block) in arms.iter().zip(blocks) {
            let Some(block) = block else {
                continue;
            };
            for alternative in arm.pattern.alternatives() {
                if self.matches_no_value(alternative) {
                    continue;
                }
                let Some((_, variant, _)) = self.variant_pattern(alternative) else {
                    catch_all = Some((block, alternative));
                    break 'arms;
                };
                match chains.iter_mut().find(|(named, _)| *named == variant) {
                    Some((_, chain)) => chain.push((block, alternative)),
                    None => chains.push((variant, vec![(block, alternative)])),
                }
            }
        }
        let entry = catch_all.map(|(arm, alternative)| match alternative.kind {
            hir::PatternKind::Binding { local, .. } => {
                let block = self.new_block();
                self.current = Some(block);
                let local = self.hir_locals[&local];
                // A non-copy scrutinee moves whole into the variable where the
                // arm is entered (ADR 0098).
                let value = self.read_at(scrutinee, alternative.span);
                self.assign(Place::local(local), Rvalue::Use(value));
                self.terminate(Terminator::Goto(arm));
                block
            }
            _ => arm,
        });
        // Without a catch-all arm, the default and the end of every chain
        // are one block calling the panic function.
        let end = entry.unwrap_or_else(|| self.panic_block(at));
        let mut cases = Vec::with_capacity(chains.len());
        for (_, chain) in chains {
            let value = self
                .pattern_value(chain[0].1, Ty::Int(e.int))
                .expect("a variant names a value");
            let start = self.chain(scrutinee, &chain, end);
            // Two variants with one value were reported; the body is not
            // used, and the switch holds each value once all the same.
            if !cases.iter().any(|&(case, _)| case == value) {
                cases.push((value, start));
            }
        }
        self.current = head;
        self.terminate(Terminator::Switch {
            discr: Operand::Copy(scrutinee.project(PlaceElem::Tag)),
            cases: cases.leak(),
            otherwise: end,
        });
    }

    /// The chain of a variant: its alternatives at the top, with their
    /// arms, each tested in turn, one that fails going to the next, the
    /// last to `end`. Returns the block where it starts. An alternative
    /// that tests and binds nothing, such as `Msg::Nop` or
    /// `Msg::Wide(_)`, is its arm's block itself.
    fn chain(
        &mut self,
        scrutinee: Place,
        chain: &[(BasicBlock, &hir::Pattern)],
        end: BasicBlock,
    ) -> BasicBlock {
        // The block where an alternative starts, and whether it tests or
        // binds anything there: one that does neither starts at its arm's
        // block.
        let start = |this: &mut Self, (arm, alternative): (BasicBlock, &hir::Pattern)| {
            let Some((_, _, patterns)) = this.variant_pattern(alternative) else {
                unreachable!("a chain holds variants")
            };
            let wildcards = patterns
                .unwrap_or_default()
                .iter()
                .all(|pattern| matches!(pattern.kind, hir::PatternKind::Wildcard));
            if wildcards {
                (arm, false)
            } else {
                (this.new_block(), true)
            }
        };
        let (mut block, mut tests) = start(self, chain[0]);
        let first = block;
        for (k, &(arm, alternative)) in chain.iter().enumerate() {
            let next = chain.get(k + 1).map(|&next| start(self, next));
            if tests {
                let Some((id, variant, Some(patterns))) = self.variant_pattern(alternative) else {
                    unreachable!("an alternative that tests something has a payload")
                };
                self.current = Some(block);
                let fail = next.map_or(end, |(next, _)| next);
                // The tag was switched on already.
                self.payload(scrutinee, id, variant, patterns, &[], fail);
                // The alternative has matched: what it binds of a non-copy
                // type moves now, and not before (ADR 0098).
                for (local, place, span) in std::mem::take(&mut self.moves) {
                    let value = self.read_at(place, span);
                    self.assign(Place::local(local), Rvalue::Use(value));
                }
                self.terminate(Terminator::Goto(arm));
            }
            if let Some(next) = next {
                (block, tests) = next;
            }
        }
        first
    }

    /// Tests the payload values of `variant` of enum `id`, held at
    /// `position` of `scrutinee`, against `patterns`, in order, from the
    /// current block, which continues where they all passed.
    fn payload(
        &mut self,
        scrutinee: Place,
        id: hir::EnumId,
        variant: u32,
        patterns: &[hir::Pattern],
        position: &[hir::PayloadStep],
        fail: BasicBlock,
    ) {
        let values = &self.q.enum_def(id).variants[variant as usize].payload;
        for (index, (pattern, value)) in patterns.iter().zip(values).enumerate() {
            let mut at = position.to_vec();
            at.push(hir::PayloadStep {
                variant,
                index: index as u32,
            });
            // An `Option(T)` there is tested as the enum it is (ADR 0045).
            let ty = self.q.normalize(value.ty);
            self.test(scrutinee, pattern, &at, ty, fail);
        }
    }

    /// Tests `pattern` at `position` of `scrutinee`, whose type is `ty`,
    /// from the current block, which continues where it passed; where it
    /// fails, it goes to `fail` (ADR 0042). `_` tests nothing; a `let`
    /// copies its position where it is reached, before the tests after it.
    fn test(
        &mut self,
        scrutinee: Place,
        pattern: &hir::Pattern,
        position: &[hir::PayloadStep],
        ty: hir::Ty,
        fail: BasicBlock,
    ) {
        match &pattern.kind {
            hir::PatternKind::Wildcard => {}
            hir::PatternKind::Binding { local, .. } => {
                let local = self.hir_locals[local];
                let place = position_place(scrutinee, position);
                if self.place_ty(place).is_copy() {
                    self.assign(Place::local(local), Rvalue::Use(Operand::Copy(place)));
                } else {
                    // Moved at the end of its alternative, once all of it has
                    // matched (ADR 0098).
                    self.moves.push((local, place, pattern.span));
                }
            }
            hir::PatternKind::Or(alternatives) => {
                self.or_pattern(scrutinee, alternatives, position, ty, fail)
            }
            _ => {
                // A value, or a variant's tag, then its payload.
                let pass = self.new_block();
                self.switch_values(scrutinee, &[pattern], position, ty, pass, fail);
                self.current = Some(pass);
                if let Some((id, variant, Some(patterns))) = self.variant_pattern(pattern) {
                    self.payload(scrutinee, id, variant, patterns, position, fail);
                }
            }
        }
    }

    /// An or-pattern at `position`: each alternative is tested in turn,
    /// one that fails going to the next, the last to `fail`, and every one
    /// that passes to one block, which continues, so that the positions
    /// after the or-pattern are tested once. Consecutive alternatives that
    /// each name one value are one switch.
    fn or_pattern(
        &mut self,
        scrutinee: Place,
        alternatives: &[hir::Pattern],
        position: &[hir::PayloadStep],
        ty: hir::Ty,
        fail: BasicBlock,
    ) {
        let join = self.new_block();
        // The alternatives that match no value are not tested (ADR 0138).
        let mut left = Vec::with_capacity(alternatives.len());
        for alternative in alternatives {
            if !self.matches_no_value(alternative) {
                left.push(alternative);
            }
        }
        let mut rest = left.as_slice();
        while let Some(&first) = rest.first() {
            let count = if is_value(first) {
                rest.iter()
                    .take_while(|alternative| is_value(alternative))
                    .count()
            } else {
                1
            };
            let (group, after) = rest.split_at(count);
            let next = if after.is_empty() {
                fail
            } else {
                self.new_block()
            };
            if is_value(first) {
                self.switch_values(scrutinee, group, position, ty, join, next);
            } else {
                self.test(scrutinee, first, position, ty, next);
                self.terminate(Terminator::Goto(join));
            }
            if !after.is_empty() {
                self.current = Some(next);
            }
            rest = after;
        }
        self.current = Some(join);
    }

    /// A switch on `position` of `scrutinee`, whose type is `ty`, ending
    /// the current block: the values `patterns` name go to `to`, every
    /// other value to `otherwise`.
    fn switch_values(
        &mut self,
        scrutinee: Place,
        patterns: &[&hir::Pattern],
        position: &[hir::PayloadStep],
        ty: hir::Ty,
        to: BasicBlock,
        otherwise: BasicBlock,
    ) {
        let (place, value_ty) = test_place(scrutinee, position, ty);
        let mut cases = Vec::with_capacity(patterns.len());
        for pattern in patterns {
            let value = self
                .pattern_value(pattern, value_ty)
                .expect("a test names a value");
            // A value named twice was reported as dead; the switch holds
            // it once all the same.
            if !cases.iter().any(|&(case, _)| case == value) {
                cases.push((value, to));
            }
        }
        self.terminate(Terminator::Switch {
            discr: Operand::Copy(place),
            cases: cases.leak(),
            otherwise,
        });
    }

    /// A new block that calls the panic function for a value that is no
    /// variant (ADR 0036), located at `at` (ADR 0053), leaving the current
    /// block as it is.
    fn panic_block(&mut self, at: Span) -> BasicBlock {
        let block = self.new_block();
        let panic = self.panic(PanicCause::NoVariant, at);
        self.blocks[block.0 as usize].terminator = Some((panic, self.span));
        block
    }

    /// The call to the panic function for `cause`, from the check located
    /// at the first byte of `at`: with its information when the panic
    /// function takes it (ADR 0053).
    fn panic(&mut self, cause: PanicCause, at: Span) -> Terminator {
        let site = self.located.then(|| self.q.panic_site(cause, at));
        Terminator::Panic(cause, site)
    }

    /// The call to the panic function for an `assert` located at `at`,
    /// whose `message`, from the expression at `message_span`, the current
    /// block has computed. When the panic function takes the information,
    /// the current block also fills a new local `core::PanicInfo` with the
    /// fields known at compile time and the message, a `&[u8]` cast to the
    /// field's `*const [u8]`, in declaration order, and the call passes its
    /// address (ADR 0053, 0116).
    fn assert_panic(&mut self, message: Operand, message_span: Span, at: Span) -> Terminator {
        let cause = PanicCause::AssertionFailed(Some((message, message_span)));
        if !self.located {
            return Terminator::Panic(cause, None);
        }
        let hir = self.q.hir;
        let s = self.q.mir_struct(hir.panic_info);
        let info = self.new_local(Ty::Struct(s), None);
        let fields = self.q.panic_fields(cause, at);
        let int = |value: u64, ty: Ty| match ty {
            Ty::Int(int) => Rvalue::Use(Operand::Const(Const::Int(value, int))),
            ty => unreachable!("`core::PanicInfo` has an integer here, not `{ty}`"),
        };
        for (index, field) in s.def().fields().iter().enumerate() {
            let value = match field.name.as_str() {
                // A slice of the whole name (ADR 0031).
                "file" => Rvalue::Slice {
                    ptr: Operand::Const(Const::Static(fields.file)),
                    len: usize_const(fields.name_len() as u64),
                },
                "line" => int(u64::from(fields.line), field.ty),
                "column" => int(u64::from(fields.column), field.ty),
                // Its type is the one read-only data takes, `reason_ty`.
                "reason" => {
                    Rvalue::Use(Operand::Const(Const::Int(fields.reason, fields.reason_ty)))
                }
                // The `&[u8]` of the message, cast to the field's
                // `*const [u8]` (ADR 0116, 0105).
                "message" => Rvalue::Use(self.cast(message, field.ty)),
                name => unreachable!("`core::PanicInfo` has no field `{name}`"),
            };
            let place = Place::local(info).project(PlaceElem::Field(index as u32));
            self.assign(place, value);
        }
        let site = PanicSite {
            info: PanicInfoAt::Local(info),
            file: fields.file,
            line: fields.line,
            column: fields.column,
        };
        Terminator::Panic(cause, Some(site))
    }

    /// `Enum::Variant` or `Enum::Variant(args)`, of type `ty`. Without
    /// payloads, its integer, which is all MIR sees of the enum (ADR 0035).
    /// With payloads, a new value: the arguments are evaluated left to
    /// right, then each payload value and the tag are written; the other
    /// bytes are left as they are (ADR 0039).
    fn variant(
        &mut self,
        ty: Ty,
        id: hir::EnumId,
        index: u32,
        args: &Option<Vec<hir::Expr>>,
    ) -> Operand {
        let int = match ty {
            Ty::Int(int) => int,
            Ty::Enum(e) => e.def().int,
            _ => unreachable!("an enum is its integer type, or an enum with payloads"),
        };
        let tag = match self.discriminant(id, index) {
            Some(value) => Operand::Const(Const::Int(value, int)),
            None => {
                // Reported where it failed; the body is not used.
                self.failed = true;
                Operand::Const(Const::Int(0, int))
            }
        };
        let Ty::Enum(_) = ty else {
            return tag;
        };
        let values = match args {
            Some(args) => self.operands(args),
            None => Vec::new(),
        };
        let value = Place::local(self.new_local(ty, None));
        for (i, payload) in values.into_iter().enumerate() {
            let place = value.project(PlaceElem::Payload {
                variant: index,
                index: i as u32,
            });
            self.assign(place, Rvalue::Use(payload));
        }
        self.assign(value.project(PlaceElem::Tag), Rvalue::Use(tag));
        self.read(value)
    }

    /// The enum and the variant a variant pattern names, by its path or,
    /// for `.V`, as type checking resolved it (ADR 0044), and its payload
    /// patterns if written with parentheses; `None` for any other pattern.
    fn variant_pattern<'p>(
        &self,
        pattern: &'p hir::Pattern,
    ) -> Option<(hir::EnumId, u32, Option<&'p [hir::Pattern]>)> {
        match &pattern.kind {
            hir::PatternKind::Variant(id, index, patterns) => {
                Some((*id, *index, patterns.as_deref()))
            }
            hir::PatternKind::ContextVariant(id, _, _, patterns) => {
                let (enum_id, index) = self.q.tables[self.instance].pattern_variant(*id);
                Some((enum_id, index, patterns.as_deref()))
            }
            _ => None,
        }
    }

    /// Whether `pattern` matches no value (ADR 0138): it names a variant
    /// without a value, or has one at a payload position, at any depth, or is
    /// an or-pattern none of whose alternatives matches one. The same
    /// question type checking asks of the patterns of a `match`
    /// (`Queries::variant_has_value`).
    fn matches_no_value(&mut self, pattern: &hir::Pattern) -> bool {
        if let hir::PatternKind::Or(alternatives) = &pattern.kind {
            return alternatives
                .iter()
                .all(|alternative| self.matches_no_value(alternative));
        }
        let Some((id, index, patterns)) = self.variant_pattern(pattern) else {
            return false;
        };
        !self.q.variant_has_value(id, index)
            || patterns
                .unwrap_or_default()
                .iter()
                .any(|pattern| self.matches_no_value(pattern))
    }

    /// The bits a pattern matches, masked to the width of `ty`, the type
    /// matched (`bool` is 0 or 1); `None` for every value.
    fn pattern_value(&mut self, pattern: &hir::Pattern, ty: Ty) -> Option<u64> {
        let int = match ty {
            Ty::Int(int) => Some(int),
            _ => None,
        };
        let mask = int.map_or(1, |int| int.mask());
        Some(match &pattern.kind {
            hir::PatternKind::Wildcard | hir::PatternKind::Binding { .. } => return None,
            hir::PatternKind::Int { value, negated } => {
                let bits = if *negated {
                    value.wrapping_neg()
                } else {
                    *value
                };
                bits & mask
            }
            hir::PatternKind::Byte(value) => u64::from(*value),
            hir::PatternKind::Bool(value) => u64::from(*value),
            hir::PatternKind::Const(id) => match (self.const_value(*id), int) {
                (Some(value), Some(int)) => value.int(int.bytes() as usize),
                (Some(value), None) => u64::from(value.bytes[0] != 0),
                (None, _) => {
                    // Reported where it failed; the body is not used.
                    self.failed = true;
                    0
                }
            },
            // Its value, masked already as `Const::Int` holds it.
            hir::PatternKind::Variant(..) | hir::PatternKind::ContextVariant(..) => {
                let (id, index, _) = self
                    .variant_pattern(pattern)
                    .expect("a variant pattern names a variant");
                match self.discriminant(id, index) {
                    Some(value) => value,
                    None => {
                        // Reported where it failed; the body is not used.
                        self.failed = true;
                        0
                    }
                }
            }
            hir::PatternKind::Or(_) => unreachable!("an alternative is not an or-pattern"),
        })
    }

    /// Division and remainder with the checks of ADR 0007, so that the
    /// `Div`/`Rem` left in MIR always have a valid divisor:
    ///
    /// - a zero divisor calls the panic function;
    /// - for signed types, a divisor of -1 gives `-lhs` (so `MIN / -1` wraps
    ///   to `MIN`) and a remainder of 0, never reaching the division.
    ///
    /// Checks that a constant divisor makes pointless are left out. The
    /// check is located at `at`, the operator (ADR 0053).
    fn divide(&mut self, op: BinOp, lhs: Operand, rhs: Operand, ty: Ty, at: Span) -> Operand {
        let Ty::Int(int) = ty else {
            unreachable!("division of `{ty}`")
        };
        if self.current.is_none() {
            return Operand::Const(Const::Int(0, int));
        }
        let constant = match rhs {
            Operand::Const(Const::Int(value, _)) => Some(value & int.mask()),
            _ => None,
        };

        // A known zero divisor is rejected where it can run (ADR 0032); in
        // code that cannot, this keeps the `Div`/`Rem` left in MIR valid.
        if constant == Some(0) {
            let panic = self.panic(PanicCause::DivisionByZero, at);
            self.terminate(panic);
            return Operand::Const(Const::Int(0, int));
        }
        if constant.is_none() {
            let zero = Operand::Const(Const::Int(0, int));
            let is_zero = self.temp(Ty::Bool, Rvalue::Binary(BinOp::Eq, rhs, zero));
            let panic_bb = self.new_block();
            let ok_bb = self.new_block();
            self.terminate(Terminator::If {
                cond: is_zero,
                then: panic_bb,
                else_: ok_bb,
            });
            self.current = Some(panic_bb);
            let panic = self.panic(PanicCause::DivisionByZero, at);
            self.terminate(panic);
            self.current = Some(ok_bb);
        }

        let minus_one = int.mask();
        let by_minus_one = || match op {
            BinOp::Div => Rvalue::Unary(UnOp::Neg, lhs),
            _ => Rvalue::Use(Operand::Const(Const::Int(0, int))),
        };
        match constant {
            _ if !int.is_signed() => self.temp(ty, Rvalue::Binary(op, lhs, rhs)),
            Some(value) if value == minus_one => self.temp(ty, by_minus_one()),
            Some(_) => self.temp(ty, Rvalue::Binary(op, lhs, rhs)),
            None => {
                let result = Place::local(self.new_local(ty, None));
                let m1 = Operand::Const(Const::Int(minus_one, int));
                let is_m1 = self.temp(Ty::Bool, Rvalue::Binary(BinOp::Eq, rhs, m1));
                let m1_bb = self.new_block();
                let div_bb = self.new_block();
                self.terminate(Terminator::If {
                    cond: is_m1,
                    then: m1_bb,
                    else_: div_bb,
                });

                self.current = Some(m1_bb);
                self.assign(result, by_minus_one());
                let m1_end = self.current.take();

                self.current = Some(div_bb);
                self.assign(result, Rvalue::Binary(op, lhs, rhs));
                let div_end = self.current.take();

                self.join(&[m1_end, div_end]);
                Operand::Copy(result)
            }
        }
    }

    /// `operand as ty` (ADR 0019, 0031, 0105): a slice converts to the
    /// address of its first element, or to a slice of other mutability or
    /// volatility; a pointer to an array to a slice of its elements.
    fn cast(&mut self, operand: Operand, ty: Ty) -> Operand {
        // The operand did not finish, and nothing follows.
        if self.current.is_none() {
            return Operand::Const(Const::Unit);
        }
        let mut from = self.operand_ty(operand);
        // A reference casts as the raw pointer of its mutability and volatility
        // to its referent (ADR 0105, 0110): the rest of the cast, to a slice
        // among them, is that pointer's.
        let mut operand = operand;
        if let Ty::Ref(r) = from {
            from = Ty::Ptr(Ptr {
                mutable: r.mutable,
                volatile: r.volatile,
                pointee: r.referent,
            });
            operand = self.temp(from, Rvalue::Cast(operand, from));
            if from == ty {
                return operand;
            }
        }
        match (operand, from.slice_address_ty(), ty.slice_elem()) {
            // The address part has the slice's own pointee, mutability and
            // volatility; another pointer type is a cast of that (ADR 0095, T5).
            (Operand::Copy(place) | Operand::Move(place, _), Some(address_ty), None) => {
                if pointer_fits(address_ty, ty) {
                    // `*mut T` is wanted as `*const T`: the address needs no
                    // `Cast` of its own (ADR 0024, 0095 T5).
                    self.temp(ty, Rvalue::SliceAddress(place))
                } else {
                    let address = self.temp(address_ty, Rvalue::SliceAddress(place));
                    self.temp(ty, Rvalue::Cast(address, ty))
                }
            }
            (_, Some(_), Some(_)) => self.temp(ty, Rvalue::Use(operand)),
            (_, None, Some(_)) => self.array_slice(operand, ty),
            _ => self.temp(ty, Rvalue::Cast(operand, ty)),
        }
    }

    fn call(&mut self, dest: Option<Place>, callee: BodyId, args: Vec<Operand>) {
        if let Some(bb) = self.current {
            let block = &mut self.blocks[bb.0 as usize];
            block
                .statements
                .push(Statement::Call { dest, callee, args });
            block.spans.push(self.span);
        }
    }

    /// Lowers the arguments of a call left to right (a `&mut` variable is
    /// lent, see [`Builder::argument`]; a variant's payload holds no
    /// reference, so it is never lent there). A deferred local read is taken
    /// before any later expression that could assign it.
    fn operands(&mut self, exprs: &[hir::Expr]) -> Vec<Operand> {
        let exprs: Vec<&hir::Expr> = exprs.iter().collect();
        self.operands_of(&exprs)
    }

    /// [`Builder::operands`] for expressions chosen out of a list.
    fn operands_of(&mut self, exprs: &[&hir::Expr]) -> Vec<Operand> {
        let mut operands = Vec::with_capacity(exprs.len());
        for (i, &expr) in exprs.iter().enumerate() {
            let mut operand = self.argument(expr);
            // A borrow made for the call is a temporary no one else writes.
            if operand.place().is_some()
                && !self.is_mut_variable(expr)
                && !exprs[i + 1..]
                    .iter()
                    .all(|e| !self.is_mut_variable(e) && is_simple(e))
            {
                operand = self.spill(operand);
            }
            operands.push(operand);
        }
        operands
    }

    /// The first argument of the call of `callee` by the method call whose
    /// receiver is `receiver` (ADR 0114), as the type checker made it: the
    /// value of the receiver place `P`, a `Ref` of `P` with the span of the
    /// receiver, as `&P` and `&mut P` would be, where `P` is `*receiver` when
    /// the receiver is a reference.
    fn receiver(&mut self, receiver: &hir::Expr, callee: hir::FnId) -> Operand {
        let derefed = self.q.tables[self.instance].is_derefed(receiver.id);
        let kind = self
            .q
            .hir
            .fn_(callee)
            .owner
            .and_then(|owner| owner.receiver);
        let mutable = match kind {
            Some(hir::ReceiverKind::Ref) => false,
            Some(hir::ReceiverKind::RefMut) => true,
            // `self` and `mut self`: the value of the place, moved or copied.
            _ if derefed => {
                let outer = std::mem::replace(&mut self.span, receiver.span);
                let place = self.place_then(receiver, false, false);
                let ty = self.q.tables[self.instance].base_ty(receiver.id);
                let ty = self.q.mir_ty(ty);
                let read = self.read(place);
                let value = self.temp(ty, Rvalue::Use(read));
                self.span = outer;
                return value;
            }
            _ => return self.argument(receiver),
        };
        let outer = std::mem::replace(&mut self.span, receiver.span);
        let place = if derefed {
            Some(self.place_then(receiver, false, true))
        } else {
            self.borrowed_place(receiver)
        };
        let value = match place {
            Some(place) => {
                let referent = self.q.tables[self.instance].base_ty(receiver.id);
                let ty = self.q.mir_ty(hir::Ty::reference(mutable, false, referent));
                self.temp(ty, Rvalue::Ref { mutable, place })
            }
            // The value did not finish, and nothing follows.
            None => Operand::Const(Const::Unit),
        };
        self.span = outer;
        value
    }

    /// `operands` for a method call: the operand of the receiver, then the
    /// arguments, left to right. As in any call, a deferred read is taken
    /// before a later argument that could assign it.
    fn method_operands(&mut self, receiver: Operand, args: &[&hir::Expr]) -> Vec<Operand> {
        let mut first = receiver;
        if first.place().is_some()
            && !args
                .iter()
                .all(|e| !self.is_mut_variable(e) && is_simple(e))
        {
            first = self.spill(first);
        }
        let mut operands = vec![first];
        operands.extend(self.operands_of(args));
        operands
    }

    /// The body that the call `call` of `function` calls, and the arguments
    /// that body takes: the instance the type checker recorded for a generic
    /// function, which takes the arguments of its parameters that are not
    /// `comptime` (ADR 0126); `skip` parameters come before `args`, a method
    /// call's receiver.
    fn callee_of<'e>(
        &mut self,
        call: &hir::Expr,
        function: hir::FnId,
        skip: usize,
        args: &'e [hir::Expr],
    ) -> (BodyId, Vec<&'e hir::Expr>) {
        let f = self.q.hir.fn_(function);
        let body = match self.q.tables[self.instance].call_instance(call.id) {
            Some(instance) => self.q.body_id(instance),
            None => self.q.fn_body_id(function),
        };
        // The first parameters of a function of a made type are its type's,
        // which no call writes (ADR 0130).
        let skip = skip + self.q.hir.made_prefix(f);
        let runtime = (args.iter().enumerate())
            .filter(|(i, _)| !f.comptime_params.contains(&hir::LocalId((skip + i) as u32)))
            .map(|(_, arg)| arg)
            .collect();
        (body, runtime)
    }

    /// The value of the `comptime` parameter number `index` of the instance,
    /// of type `ty`, as a constant (ADR 0126).
    fn comptime_param(&mut self, ty: Ty, index: u32) -> Operand {
        let arg = self.q.context_arg(index).cloned();
        match (arg, ty) {
            (Some(InstanceArg::Int(value)), Ty::Int(int)) => {
                Operand::Const(Const::Int((value as u64) & int.mask(), int))
            }
            (Some(InstanceArg::Bool(value)), Ty::Bool) => Operand::Const(Const::Bool(value)),
            // An enum without payloads is its integer type.
            (Some(InstanceArg::Enum(id, variant)), Ty::Int(int)) => {
                match self.discriminant(id, variant) {
                    Some(value) => Operand::Const(Const::Int(value, int)),
                    None => {
                        self.failed = true;
                        Operand::Const(Const::Int(0, int))
                    }
                }
            }
            (Some(InstanceArg::Type(number)), Ty::Type) => self.type_operand(number),
            _ => {
                // The type checker gave the instance an argument of the
                // parameter's type.
                debug_assert!(false, "a `comptime` parameter has an argument of its type");
                self.failed = true;
                Operand::Const(Const::Unit)
            }
        }
    }

    /// An `if` of type `ty` that runs one of its branches by the value of
    /// `cond`.
    fn if_(
        &mut self,
        ty: Ty,
        cond_expr: &hir::Expr,
        then: &hir::Block,
        else_: Option<&hir::Expr>,
    ) -> Operand {
        let cond = self.expr(cond_expr);
        let known = self.known_condition(cond_expr);
        let result = self.result_place(ty);
        let then_bb = self.new_block();
        let else_bb = self.new_block();
        self.terminate(Terminator::If {
            cond,
            then: then_bb,
            else_: else_bb,
        });

        self.current = Some(then_bb);
        let value = self.checked_if(known != Some(false), |this| this.block(then));
        self.store_result(result, value);
        let then_end = self.current.take();

        self.current = Some(else_bb);
        if let Some(else_) = else_ {
            let value = self.checked_if(known != Some(true), |this| this.expr(else_));
            self.store_result(result, value);
        }
        let else_end = self.current.take();

        self.join(&[then_end, else_end]);
        self.read_result(result)
    }

    /// An `if comptime` of type `ty` whose condition has the value
    /// `condition` (ADR 0143): the code of the branch taken, where the `if`
    /// is. Its value goes to the result of the `if`, as that of a branch of
    /// any `if` does, so a variable that ends the branch is moved, as type
    /// checking has it.
    fn taken_branch(
        &mut self,
        ty: Ty,
        condition: Option<bool>,
        then: &hir::Block,
        else_: Option<&hir::Expr>,
    ) -> Operand {
        let result = self.result_place(ty);
        let value = match condition {
            Some(true) => self.block(then),
            // Without an `else`, there is nothing to run.
            Some(false) => else_.map_or(Operand::Const(Const::Unit), |else_| self.expr(else_)),
            // The condition failed, which was reported where it did: the
            // body did not check, and is not used.
            None => {
                self.failed = true;
                Operand::Const(Const::Unit)
            }
        };
        self.store_result(result, value);
        self.read_result(result)
    }

    /// `a && b` is `if a { b } else { false }`; `a || b` is
    /// `if a { true } else { b }`.
    fn logical(&mut self, op: hir::LogicalOp, lhs: &hir::Expr, rhs: &hir::Expr) -> Operand {
        let lhs_expr = lhs;
        let lhs = self.expr(lhs_expr);
        // The right side never runs when the left one decides the result.
        let short = op == hir::LogicalOp::Or;
        let decided = self.known_condition(lhs_expr) == Some(short);
        let result = Place::local(self.new_local(Ty::Bool, None));
        let rhs_bb = self.new_block();
        let short_bb = self.new_block();
        let (then, else_) = match op {
            hir::LogicalOp::And => (rhs_bb, short_bb),
            hir::LogicalOp::Or => (short_bb, rhs_bb),
        };
        self.terminate(Terminator::If {
            cond: lhs,
            then,
            else_,
        });

        self.current = Some(rhs_bb);
        let value = self.checked_if(!decided, |this| this.expr(rhs));
        self.assign(result, Rvalue::Use(value));
        let rhs_end = self.current.take();

        self.current = Some(short_bb);
        self.assign(result, Rvalue::Use(Operand::Const(Const::Bool(short))));
        let short_end = self.current.take();

        self.join(&[rhs_end, short_end]);
        Operand::Copy(result)
    }

    /// Continues in a new block reached from every branch end that is still
    /// open; if none is, the code after the branches is unreachable.
    fn join(&mut self, ends: &[Option<BasicBlock>]) {
        let open: Vec<BasicBlock> = ends.iter().flatten().copied().collect();
        if open.is_empty() {
            return;
        }
        let join = self.new_block();
        for end in open {
            self.current = Some(end);
            self.terminate(Terminator::Goto(join));
        }
        self.current = Some(join);
    }

    /// A place for the value of a branching expression, if it has one.
    fn result_place(&mut self, ty: Ty) -> Option<Place> {
        (!matches!(ty, Ty::Unit | Ty::Never)).then(|| Place::local(self.new_local(ty, None)))
    }

    /// Stores in every element of the array `array`, with `store`, which is
    /// given the element's place: a loop over the indices, which LLVM turns
    /// into `memset` where it can.
    fn fill_with(&mut self, array: Place, len: u64, store: impl Fn(&mut Self, Place)) {
        let usize_ty = hir::IntTy::Usize;
        if len == 1 {
            store(self, array.project(PlaceElem::ConstIndex(0)));
            return;
        }
        if len == 0 || self.current.is_none() {
            return;
        }
        let i = self.new_local(Ty::Int(usize_ty), None);
        let index = Place::local(i);
        self.assign(index, Rvalue::Use(Operand::Const(Const::Int(0, usize_ty))));
        let head = self.new_block();
        self.terminate(Terminator::Goto(head));
        self.current = Some(head);
        let more = self.temp(
            Ty::Bool,
            Rvalue::Binary(
                BinOp::Lt,
                Operand::Copy(index),
                Operand::Const(Const::Int(len, usize_ty)),
            ),
        );
        let body = self.new_block();
        let exit = self.new_block();
        self.terminate(Terminator::If {
            cond: more,
            then: body,
            else_: exit,
        });
        self.current = Some(body);
        // `i < len`, so the element exists.
        store(self, array.project(PlaceElem::Index(i)));
        self.assign(
            index,
            Rvalue::Binary(
                BinOp::Add,
                Operand::Copy(index),
                Operand::Const(Const::Int(1, usize_ty)),
            ),
        );
        self.terminate(Terminator::Goto(head));
        self.current = Some(exit);
    }

    /// The enum and the variant of an expression that is a variant written
    /// without payload values, `E::V`, `.V` or `E::V()`: the only value of a
    /// non-copy type that `[v; N]` repeats (ADR 0096).
    fn payload_free_variant(&mut self, expr: &hir::Expr) -> Option<(hir::EnumId, u32)> {
        match &expr.kind {
            hir::ExprKind::Variant(id, index, args)
                if args.as_ref().is_none_or(|args| args.is_empty()) =>
            {
                Some((*id, *index))
            }
            hir::ExprKind::ContextVariant(_, _, args) | hir::ExprKind::MadeVariant(_, _, args)
                if args.as_ref().is_none_or(|args| args.is_empty()) =>
            {
                Some(self.q.tables[self.instance].variant(expr.id))
            }
            // `A::V` through a type value, when it names a variant.
            hir::ExprKind::TypePath { args, .. }
                if args.as_ref().is_none_or(|args| args.is_empty()) =>
            {
                self.q.tables[self.instance].type_path_variant(expr.id)
            }
            _ => None,
        }
    }

    /// Continues only if `ok` is true; otherwise calls the panic function,
    /// from the check located at `at` (ADR 0053).
    fn panic_unless(&mut self, ok: Operand, cause: PanicCause, at: Span) {
        if self.current.is_none() {
            return;
        }
        let ok_bb = self.new_block();
        let panic_bb = self.new_block();
        self.terminate(Terminator::If {
            cond: ok,
            then: ok_bb,
            else_: panic_bb,
        });
        self.current = Some(panic_bb);
        let panic = self.panic(cause, at);
        self.terminate(panic);
        self.current = Some(ok_bb);
    }

    /// Where a loop is entered, the start of what ADR 0154, "Meaning",
    /// writes as `let mut first = true; let mut last = 0;`: the unnamed
    /// locals of the variant, set afresh at each entry. `None` for a variant
    /// that is no integer, which type checking rejected.
    fn variant_enter(&mut self, variant: &hir::LoopVariant) -> Option<VariantState> {
        let Ty::Int(int) = self.ty_of(&variant.expr) else {
            return None;
        };
        let state = VariantState {
            first: Place::local(self.new_local(Ty::Bool, None)),
            last: Place::local(self.new_local(Ty::Int(int), None)),
            now: Place::local(self.new_local(Ty::Int(int), None)),
        };
        self.assign_at(
            variant.keyword,
            state.first,
            Rvalue::Use(Operand::Const(Const::Bool(true))),
        );
        self.assign_at(
            variant.keyword,
            state.last,
            Rvalue::Use(Operand::Const(Const::Int(0, int))),
        );
        Some(state)
    }

    /// The start of each iteration of a loop with a variant, after its
    /// condition and before its body (ADR 0154, "Meaning"): `now = VARIANT;`,
    /// the panic function unless this is the first iteration or `now < last`
    /// (unsigned), then `last = now; first = false;`. `continue` goes to the
    /// head, so it reaches this too.
    fn variant_check(&mut self, variant: &hir::LoopVariant, state: &VariantState) {
        self.check_known_variant(variant);
        let value = self.expr(&variant.expr);
        let at = variant.keyword;
        self.assign_at(at, state.now, Rvalue::Use(value));
        if self.current.is_none() {
            return;
        }
        let outer = std::mem::replace(&mut self.span, at);
        let compare = self.new_block();
        let store = self.new_block();
        self.terminate(Terminator::If {
            cond: Operand::Copy(state.first),
            then: store,
            else_: compare,
        });
        self.current = Some(compare);
        let decreased = self.temp(
            Ty::Bool,
            Rvalue::Binary(
                BinOp::Lt,
                Operand::Copy(state.now),
                Operand::Copy(state.last),
            ),
        );
        self.panic_unless(decreased, PanicCause::LoopVariant, at);
        self.terminate(Terminator::Goto(store));
        self.current = Some(store);
        self.assign(state.last, Rvalue::Use(Operand::Copy(state.now)));
        self.assign(state.first, Rvalue::Use(Operand::Const(Const::Bool(false))));
        self.span = outer;
    }

    fn store_result(&mut self, result: Option<Place>, value: Operand) {
        if let Some(place) = result {
            self.assign(place, Rvalue::Use(value));
        }
    }

    fn read_result(&self, result: Option<Place>) -> Operand {
        result.map_or(Operand::Const(Const::Unit), |place| self.read(place))
    }

    fn in_loop(
        &mut self,
        id: hir::ExprId,
        continue_to: BasicBlock,
        break_to: Option<BasicBlock>,
        result: Option<Place>,
        body: impl FnOnce(&mut Self),
    ) -> LoopScope {
        self.loops.push(LoopScope {
            id,
            continue_to,
            break_to,
            result,
            criticals: self.criticals.len(),
        });
        body(self);
        self.loops.pop().expect("pushed above")
    }

    /// Puts back what the `critical` blocks from the `depth`-th on recorded,
    /// innermost first, before a jump out of them (ADR 0086). Nothing is
    /// emitted in unreachable code.
    fn leave_criticals(&mut self, depth: usize) {
        for i in (depth..self.criticals.len()).rev() {
            let was = self.criticals[i];
            self.push(Statement::CriticalExit(was));
        }
    }

    fn loop_index(&self, target: hir::ExprId) -> usize {
        self.loops
            .iter()
            .rposition(|scope| scope.id == target)
            .expect("lowering resolved the loop")
    }

    /// The value of a constant, asked once per body.
    fn const_value(&mut self, id: hir::ConstId) -> Option<ConstValue> {
        if let Some(value) = self.const_values.get(&id) {
            return value.clone();
        }
        let value = self.q.const_value(id);
        self.const_values.insert(id, value.clone());
        value
    }

    /// The value of `comptime inner`, asked once per body.
    fn comptime_value(&mut self, inner: &hir::Expr) -> Option<ConstValue> {
        if let Some(value) = self.comptime_values.get(&inner.id) {
            return value.clone();
        }
        let value = self.q.comptime_value(self.instance, inner);
        self.comptime_values.insert(inner.id, value.clone());
        value
    }

    /// The value of a variant, asked once per body.
    fn discriminant(&mut self, id: hir::EnumId, index: u32) -> Option<u64> {
        if let Some(&value) = self.discriminants.get(&(id, index)) {
            return value;
        }
        let value = self.q.discriminant(id, index);
        self.discriminants.insert((id, index), value);
        value
    }

    /// `size_of`, `align_of` or `offset_of`, which are constants
    /// (ADR 0022).
    fn layout_query(&mut self, expr: &hir::Expr) -> u64 {
        match &expr.kind {
            hir::ExprKind::SizeOf(ty) => self.layout(*ty).size,
            hir::ExprKind::AlignOf(ty) => self.layout(*ty).align,
            hir::ExprKind::OffsetOf(ty, _, _) => {
                // A type computed at compile time, as a constant's, is
                // known once it is normalized (ADR 0125).
                let ty = self.q.normalize(*ty);
                let hir::Ty::Struct(s) = ty else {
                    unreachable!("the type checker allows only structs")
                };
                let layout = self
                    .q
                    .struct_layout(s.id)
                    .expect("well-typed programs have layouts");
                layout.offsets[self.q.tables[self.instance].field(expr.id) as usize]
            }
            _ => unreachable!("not a layout query"),
        }
    }

    fn layout(&mut self, ty: hir::Ty) -> crate::layout::Layout {
        self.q
            .layout_of(ty)
            .expect("well-typed programs have layouts")
    }

    /// The MIR type of an expression, from the type checker.
    fn ty_of(&mut self, expr: &hir::Expr) -> Ty {
        let ty = self.q.tables[self.instance].expr_ty(expr.id);
        self.q.mir_ty(ty)
    }

    /// The MIR type of the place that `base`, the base of a field, an index or
    /// a range in an index, stands for: what a reference refers to, if it is
    /// dereferenced there (ADR 0114), or else its own type.
    fn base_ty(&mut self, base: &hir::Expr) -> Ty {
        let ty = self.q.tables[self.instance].base_ty(base.id);
        self.q.mir_ty(ty)
    }

    fn local(&self, local: hir::LocalId) -> Place {
        Place::local(self.hir_locals[&local])
    }

    fn operand_ty(&self, operand: Operand) -> Ty {
        match operand {
            Operand::Copy(place) | Operand::Move(place, _) => self.place_ty(place),
            Operand::Const(Const::Int(_, int)) => Ty::Int(int),
            Operand::Const(Const::Bool(_)) => Ty::Bool,
            Operand::Const(Const::Unit) => Ty::Unit,
            Operand::Const(Const::Static(s)) => s.def().address_ty(),
            Operand::Const(Const::Peripheral(p)) => p.def().address_ty(),
            Operand::Const(Const::Type(..)) => Ty::Type,
        }
    }

    fn place_ty(&self, place: Place) -> Ty {
        place
            .projection
            .iter()
            .fold(self.locals[place.local.0 as usize].ty, projected_ty)
    }

    /// Whether accesses to `place` are volatile, as code generation makes
    /// them in `address` (`src/codegen/mod.rs`), which must agree: when
    /// the last pointer or reference on its path is volatile (ADR 0023,
    /// 0110), or when it is a register (ADR 0058).
    fn is_volatile(&self, place: Place) -> bool {
        let mut ty = self.locals[place.local.0 as usize].ty;
        let mut volatile = false;
        for elem in place.projection {
            match (elem, ty) {
                (PlaceElem::Deref | PlaceElem::Offset(_), Ty::Ptr(ptr)) => volatile = ptr.volatile,
                (PlaceElem::Deref, Ty::Ref(r)) => volatile = r.volatile,
                (
                    PlaceElem::Field(_) | PlaceElem::Element(..) | PlaceElem::ConstElement(..),
                    Ty::Peripheral(_),
                ) => volatile = true,
                _ => {}
            }
            ty = projected_ty(ty, elem);
        }
        volatile
    }

    /// A place holding the value of a pointer expression. If code evaluated
    /// later could assign the pointer, it is read now (ADR 0018).
    fn pointer_place(&mut self, pointer: &hir::Expr, later_writes: bool) -> Place {
        let pointer_ty = self.ty_of(pointer);
        let value = self.expr(pointer);
        match value.place() {
            Some(place) if !later_writes => place,
            // A variable of type `&mut T` is bound once and never assigned
            // (ADR 0094, 0105): code evaluated later cannot change it, so it
            // is read in place. Storing it would move it, and reborrowing it
            // would hold `*r` while that code reads through `r`.
            Some(place) if self.is_mut_variable(pointer) => place,
            // Computed (e.g. a cast), or about to be read late: store it.
            _ => self.temp_place(pointer_ty, Rvalue::Use(value)),
        }
    }

    /// [`Builder::place`], for a place that is built on its own and not as
    /// part of an expression: what it emits is located at the place.
    fn place_at(&mut self, expr: &hir::Expr) -> Place {
        let outer = std::mem::replace(&mut self.span, expr.span);
        let place = self.place(expr);
        self.span = outer;
        place
    }

    /// Lowers a place expression: a local, a static, a byte string, a
    /// peripheral, `*pointer`, `base[index]`, `base.field` or
    /// `base.register`. Any other expression is
    /// evaluated into a temporary, whose place is returned.
    fn place(&mut self, expr: &hir::Expr) -> Place {
        self.place_then(expr, false, false)
    }

    /// `later_writes`: code evaluated after this place, but before it is
    /// accessed, may assign variables (ADR 0018). `address`: the place's
    /// address is taken, so a value computed at compile time is copied
    /// into a local first: its data has no address (ADR 0029).
    fn place_then(&mut self, expr: &hir::Expr, later_writes: bool, address: bool) -> Place {
        // The base of a field, an index or a range in an index that is a
        // reference stands for what it refers to: `r.f` is `(*r).f`, with the
        // `Deref` that `*r` makes (ADR 0114).
        if self.q.tables[self.instance].is_derefed(expr.id) {
            return self
                .pointer_place(expr, later_writes)
                .project(PlaceElem::Deref);
        }
        match &expr.kind {
            hir::ExprKind::Local(local) => self.local(*local),
            // Reached through its address, so that every access happens
            // where it is written (ADR 0030).
            hir::ExprKind::Static(id) => {
                let s = self.q.mir_static(*id);
                self.static_place(s)
            }
            // Like an unnamed `static`, one per occurrence (ADR 0031).
            hir::ExprKind::ByteString(bytes) => {
                let s = self.q.mir_byte_string(expr.id, bytes);
                self.static_place(s)
            }
            // Reached through its address, as a static is, so that its
            // registers are reached as through any pointer to its type
            // (ADR 0058).
            hir::ExprKind::Peripheral(id) => {
                let p = self.q.mir_peripheral(*id);
                let address = Rvalue::Use(Operand::Const(Const::Peripheral(p)));
                self.temp_place(p.def().address_ty(), address)
                    .project(PlaceElem::Deref)
            }
            hir::ExprKind::Deref(pointer) => self
                .pointer_place(pointer, later_writes)
                .project(PlaceElem::Deref),
            // An element of a register array or a cluster array: reached
            // from the peripheral type that holds the entry, by the entry's
            // step, which only the layout knows (ADR 0064). The index runs
            // after the place it indexes and before the access (ADR 0018).
            hir::ExprKind::Index(array, index, open)
                if self.q.tables[self.instance].is_entry_access(expr.id)
                    && let hir::ExprKind::Field(owner, _, _) = &array.kind
                    && let Ty::Peripheral(p) = self.base_ty(owner) =>
            {
                let entry = self.q.tables[self.instance].field(array.id);
                let later_writes = later_writes || !is_simple(index);
                let owner = self.place_then(owner, later_writes, address);
                let len = p.def().length(entry);
                let elem = match self.array_index(index, len, *open) {
                    PlaceElem::Index(local) => PlaceElem::Element(entry, local),
                    PlaceElem::ConstIndex(value) => PlaceElem::ConstElement(entry, value),
                    // `array_index` returns only the two above; this arm keeps
                    // the match total without a panic.
                    other => other,
                };
                owner.project(elem)
            }
            hir::ExprKind::Index(base, index, open) => {
                let later_writes = later_writes || !is_simple(index);
                let derefed = self.q.tables[self.instance].is_derefed(base.id);
                match self.base_ty(base) {
                    Ty::Array(_, len) => {
                        let base = self.place_then(base, later_writes, address);
                        let elem = self.array_index(index, len, *open);
                        base.project(elem)
                    }
                    // `r[i]` with `r` a reference to a slice is `(*r)[i]`.
                    Ty::Slice(_) if derefed => {
                        self.reference_slice_index(base, index, later_writes, *open)
                    }
                    Ty::Slice(_) => match &base.kind {
                        hir::ExprKind::Deref(pointer) => {
                            if let Ty::Ref(_) = self.ty_of(pointer) {
                                self.reference_slice_index(pointer, index, later_writes, *open)
                            } else {
                                self.slice_index(pointer, index, later_writes, *open)
                            }
                        }
                        // An element of a sub-slice, checked against the
                        // sub-slice's length (ADR 0108, 0109).
                        _ => self.subslice_index(base, index, later_writes, address, *open),
                    },
                    // `r[i]` with `r` a reference to a pointer: the pointer
                    // `*r` holds, read now if a later write could change it.
                    pointee if derefed => {
                        let pointer = self.place_then(base, later_writes, address);
                        let pointer = if later_writes {
                            self.temp_place(pointee, Rvalue::Use(Operand::Copy(pointer)))
                        } else {
                            pointer
                        };
                        let index = self.fixed_index(index);
                        pointer.project(PlaceElem::Offset(index))
                    }
                    _ => {
                        let base = self.pointer_place(base, later_writes);
                        let index = self.fixed_index(index);
                        base.project(PlaceElem::Offset(index))
                    }
                }
            }
            hir::ExprKind::Subslice {
                base,
                from,
                to,
                open,
            } => {
                self.subslice(
                    base,
                    from.as_deref(),
                    to.as_deref(),
                    *open,
                    later_writes,
                    address,
                )
                .0
            }
            // A bit field is a value, read below (ADR 0059).
            hir::ExprKind::Field(base, _, _)
                if self.q.tables[self.instance].bit_field(expr.id).is_none() =>
            {
                let base_place = self.place_then(base, later_writes, address);
                // A base of type `!` is never computed, and has no fields.
                if self.ty_of(base) == Ty::Never {
                    return base_place;
                }
                // A field, or a register of a peripheral type (ADR 0058).
                base_place.project(PlaceElem::Field(
                    self.q.tables[self.instance].field(expr.id),
                ))
            }
            // A value, not a place: it is used where it is evaluated
            // (ADR 0018), so it is copied unless nothing else can write
            // where it is, as with a call's result.
            _ => {
                let ty = self.ty_of(expr);
                let value = self.expr(expr);
                match value.place() {
                    Some(place) if !self.must_copy(place, address) => place,
                    _ => self.temp_place(ty, Rvalue::Use(value)),
                }
            }
        }
    }

    /// Whether a value held at `place` must be copied before it is used as
    /// a place. A variable (only variables have names) can be written by
    /// later code; data computed at compile time has no address
    /// (ADR 0029), so it is copied only when its address is taken.
    fn must_copy(&self, place: Place, address: bool) -> bool {
        let decl = &self.locals[place.local.0 as usize];
        decl.name.is_some() || (address && decl.constant.is_some())
    }

    /// The place of a static, reached through its address.
    fn static_place(&mut self, s: StaticRef) -> Place {
        let address = Rvalue::Use(Operand::Const(Const::Static(s)));
        self.temp_place(s.def().address_ty(), address)
            .project(PlaceElem::Deref)
    }

    /// Evaluates an index into a new local, so that a later write to its
    /// variable does not move the place.
    fn fixed_index(&mut self, index: &hir::Expr) -> Local {
        let value = self.expr(index);
        let local = self.new_local(Ty::Int(hir::IntTy::Usize), None);
        self.assign(Place::local(local), Rvalue::Use(value));
        local
    }

    /// The projection to element `index` of an array of `len` elements,
    /// after checking the bounds (ADR 0021): an index known at compile time
    /// while building, any other at run time (ADR 0032), located at `at`,
    /// the `[` (ADR 0053).
    fn array_index(&mut self, index: &hir::Expr, len: u64, at: Span) -> PlaceElem {
        self.check_index(index, len);
        if let hir::ExprKind::Int(value) = index.kind
            && value < len
        {
            return PlaceElem::ConstIndex(value);
        }
        let local = self.fixed_index(index);
        let usize_ty = hir::IntTy::Usize;
        let in_bounds = self.temp(
            Ty::Bool,
            Rvalue::Binary(
                BinOp::Lt,
                Operand::Copy(Place::local(local)),
                Operand::Const(Const::Int(len, usize_ty)),
            ),
        );
        self.panic_unless(in_bounds, PanicCause::IndexOutOfBounds, at);
        PlaceElem::Index(local)
    }

    /// `(*slice)[index]` (ADR 0031): the index is checked against the
    /// length at run time, which is never known while building, and the
    /// element is then reached through the address of the first one, a
    /// thin pointer of the slice's volatility. The check is located at
    /// `at`, the `[` (ADR 0053).
    fn slice_index(
        &mut self,
        slice: &hir::Expr,
        index: &hir::Expr,
        later_writes: bool,
        at: Span,
    ) -> Place {
        let slice = self.pointer_place(slice, later_writes);
        let slice_ty = self.place_ty(slice);
        // The length is read before the index is evaluated (ADR 0109).
        let len = self.temp(Ty::Int(hir::IntTy::Usize), Rvalue::SliceLen(slice));
        let index = self.fixed_index(index);
        let in_bounds = self.temp(
            Ty::Bool,
            Rvalue::Binary(BinOp::Lt, Operand::Copy(Place::local(index)), len),
        );
        self.panic_unless(in_bounds, PanicCause::IndexOutOfBounds, at);
        let address_ty = slice_ty
            .slice_address_ty()
            .expect("only slices point to a `[T]`");
        // `index < len`, so the element is inside the slice.
        self.temp_place(address_ty, Rvalue::SliceAddress(slice))
            .project(PlaceElem::Offset(index))
    }

    /// `(*s)[index]` with `s` a reference to a slice (ADR 0108, 0109): the
    /// index is checked against the length as through a raw slice, then the
    /// element is the place `(*s)[index]`, so that it has a path rooted at
    /// `s` for the borrow analysis. A `&mut` variable is read in place
    /// (`pointer_place`).
    fn reference_slice_index(
        &mut self,
        slice: &hir::Expr,
        index: &hir::Expr,
        later_writes: bool,
        at: Span,
    ) -> Place {
        let slice = self.pointer_place(slice, later_writes);
        // The length is read before the index is evaluated (ADR 0109).
        let len = self.temp(Ty::Int(hir::IntTy::Usize), Rvalue::SliceLen(slice));
        let index = self.fixed_index(index);
        let in_bounds = self.temp(
            Ty::Bool,
            Rvalue::Binary(BinOp::Lt, Operand::Copy(Place::local(index)), len),
        );
        self.panic_unless(in_bounds, PanicCause::IndexOutOfBounds, at);
        slice
            .project(PlaceElem::Deref)
            .project(PlaceElem::Index(index))
    }

    /// `base[index]` with `base` a sub-slice (ADR 0108, 0109): the length of
    /// the sub-slice is taken with it, before the index is evaluated, and the
    /// index is checked against it, so that `(*s)[2..4][3]` is out of bounds
    /// whatever `len(s)` is.
    fn subslice_index(
        &mut self,
        base: &hir::Expr,
        index: &hir::Expr,
        later_writes: bool,
        address: bool,
        at: Span,
    ) -> Place {
        let (part, len) = self.slice_part(base, later_writes, address);
        let len = self.length(len);
        let index = self.fixed_index(index);
        let in_bounds = self.temp(
            Ty::Bool,
            Rvalue::Binary(BinOp::Lt, Operand::Copy(Place::local(index)), len),
        );
        self.panic_unless(in_bounds, PanicCause::IndexOutOfBounds, at);
        part.project(PlaceElem::Index(index))
    }

    /// The place of type `[T]` that `base`, an expression of that type, is,
    /// and its length (ADR 0109): the slice's for what a slice points to or
    /// refers to, read now, before anything that indexes it is evaluated
    /// (ADR 0018, 0108); a sub-slice's own for a sub-slice.
    fn slice_part(
        &mut self,
        base: &hir::Expr,
        later_writes: bool,
        address: bool,
    ) -> (Place, Length) {
        // `r[i]` and `r[a..b]` with `r` a reference to a slice are those of
        // `*r` (ADR 0114): the base is the reference itself.
        let pointer = match &base.kind {
            _ if self.q.tables[self.instance].is_derefed(base.id) => Some(base),
            hir::ExprKind::Deref(pointer) => Some(&**pointer),
            _ => None,
        };
        if let Some(pointer) = pointer {
            let slice = self.pointer_place(pointer, later_writes);
            let len = self.temp(Ty::Int(hir::IntTy::Usize), Rvalue::SliceLen(slice));
            return (slice.project(PlaceElem::Deref), Length::Operand(len));
        }
        match &base.kind {
            hir::ExprKind::Subslice {
                base,
                from,
                to,
                open,
            } => self.subslice(
                base,
                from.as_deref(),
                to.as_deref(),
                *open,
                later_writes,
                address,
            ),
            _ => unreachable!("only what a slice points to, or part of one, has type `[T]`"),
        }
    }

    /// `base[from..to]`, `base[from..]` or `base[..to]` (ADR 0108, 0109): the
    /// place of the elements from `from` up to but not including `to`, and
    /// its length. The base comes first, with the length it has (`N` for an
    /// array); then `from` and `to` into new locals; then the checks that
    /// `from <= to` and `to <= len`, located at `open`, the `[` (ADR 0053). On
    /// an array, a bound known at compile time is checked while building
    /// (ADR 0032), and two integer literals in range, an omitted bound being
    /// the literal `0` or `N`, check nothing at run time.
    fn subslice(
        &mut self,
        base: &hir::Expr,
        from: Option<&hir::Expr>,
        to: Option<&hir::Expr>,
        open: Span,
        later_writes: bool,
        address: bool,
    ) -> (Place, Length) {
        let later_writes = later_writes || !from.is_none_or(is_simple) || !to.is_none_or(is_simple);
        let (part, len, constant) = match self.base_ty(base) {
            Ty::Array(_, len) => {
                let array = self.place_then(base, later_writes, address);
                self.check_range(from, to, len);
                (array, Length::Constant(len), Some(len))
            }
            Ty::Slice(_) => {
                let (slice, len) = self.slice_part(base, later_writes, address);
                (slice, len, None)
            }
            // A base of type `!` is never computed.
            _ => {
                let part = self.place_then(base, later_writes, address);
                return (part, Length::Constant(0));
            }
        };
        if let Some(n) = constant
            && let Some(start) = literal_bound(from, 0)
            && let Some(end) = literal_bound(to, n)
            && start <= end
            && end <= n
        {
            return (
                part.project(PlaceElem::ConstSubslice(start, end)),
                Length::Constant(end - start),
            );
        }
        let len_operand = self.length(len);
        let start = self.bound(from, Operand::Const(Const::Int(0, hir::IntTy::Usize)));
        let end = self.bound(to, len_operand);
        let ordered = self.temp(
            Ty::Bool,
            Rvalue::Binary(
                BinOp::Le,
                Operand::Copy(Place::local(start)),
                Operand::Copy(Place::local(end)),
            ),
        );
        self.panic_unless(ordered, PanicCause::IndexOutOfBounds, open);
        let within = self.temp(
            Ty::Bool,
            Rvalue::Binary(BinOp::Le, Operand::Copy(Place::local(end)), len_operand),
        );
        self.panic_unless(within, PanicCause::IndexOutOfBounds, open);
        (
            part.project(PlaceElem::Subslice(start, end)),
            Length::Difference(start, end),
        )
    }

    /// A bound of a range into a new local, so that a later write to its
    /// variable does not move the place; `default` for one left out.
    fn bound(&mut self, bound: Option<&hir::Expr>, default: Operand) -> Local {
        match bound {
            Some(bound) => self.fixed_index(bound),
            None => {
                let local = self.new_local(Ty::Int(hir::IntTy::Usize), None);
                self.assign(Place::local(local), Rvalue::Use(default));
                local
            }
        }
    }

    /// The length of a place of type `[T]` as an operand: the subtraction of
    /// the bounds of a sub-slice is made when it is needed, and wraps like
    /// every `-` (ADR 0007) though `from <= to` was checked.
    fn length(&mut self, len: Length) -> Operand {
        match len {
            Length::Constant(len) => usize_const(len),
            Length::Operand(len) => len,
            Length::Difference(start, end) => self.temp(
                Ty::Int(hir::IntTy::Usize),
                Rvalue::Binary(
                    BinOp::Sub,
                    Operand::Copy(Place::local(end)),
                    Operand::Copy(Place::local(start)),
                ),
            ),
        }
    }
}

/// The length of a place of type `[T]` while it is being built (ADR 0109).
#[derive(Clone, Copy)]
enum Length {
    /// Known while building: an array's, or a `ConstSubslice`'s.
    Constant(u64),
    /// Read from a slice into an operand.
    Operand(Operand),
    /// `end - start` of a `Subslice`, which has not been computed yet.
    Difference(Local, Local),
}

/// The value of a bound that is an integer literal, or `default` for one left
/// out; `None` for any other bound, which is checked at run time (ADR 0108).
fn literal_bound(bound: Option<&hir::Expr>, default: u64) -> Option<u64> {
    match bound {
        None => Some(default),
        Some(hir::Expr {
            kind: hir::ExprKind::Int(value),
            ..
        }) => Some(*value),
        Some(_) => None,
    }
}

/// Whether the operand of `&` or `&mut` is a place (or a part of a value,
/// which `place_then` holds in a local), rather than a value to be written to
/// a new local first (ADR 0105, 0107).
fn is_borrowed_place(expr: &hir::Expr) -> bool {
    is_place_expr(expr)
        || matches!(
            expr.kind,
            hir::ExprKind::ByteString(_) | hir::ExprKind::Peripheral(_)
        )
}

/// Whether `expr` is a place: a local, a static, `*pointer`, `base[index]` or
/// `base.field`. A bit field is a value, and so are the other expressions.
fn is_place_expr(expr: &hir::Expr) -> bool {
    matches!(
        expr.kind,
        hir::ExprKind::Local(_)
            | hir::ExprKind::Static(_)
            | hir::ExprKind::Deref(_)
            | hir::ExprKind::Index(..)
            | hir::ExprKind::Subslice { .. }
            | hir::ExprKind::Field(..)
    )
}

/// The length of the array `ty` refers to, if `ty` is a reference to an array.
fn reference_array_len(ty: Ty) -> Option<u64> {
    match ty {
        Ty::Ref(Ref {
            referent: Ty::Array(_, len),
            ..
        }) => Some(*len),
        _ => None,
    }
}

fn usize_const(value: u64) -> Operand {
    Operand::Const(Const::Int(value, hir::IntTy::Usize))
}

/// Whether a value of the pointer type `from` is accepted where `to` is
/// wanted without a `Cast`: the same type, or `*mut T` for `*const T` with the
/// same volatility (ADR 0024). Other types do not fit.
fn pointer_fits(from: Ty, to: Ty) -> bool {
    match (from, to) {
        (Ty::Ptr(from), Ty::Ptr(to)) => {
            from.pointee == to.pointee
                && from.volatile == to.volatile
                && (from.mutable || !to.mutable)
        }
        _ => false,
    }
}

/// The type of the place one projection `elem` reaches from a place of
/// type `ty`.
fn projected_ty(ty: Ty, elem: &PlaceElem) -> Ty {
    try_projected_ty(ty, elem).unwrap_or_else(|| unreachable!("projection {elem:?} of `{ty}`"))
}

/// [`projected_ty`], or `None` when the projection does not apply to `ty`:
/// code that cannot run may hold a place through a pointer of type `!`.
fn try_projected_ty(ty: Ty, elem: &PlaceElem) -> Option<Ty> {
    Some(match (elem, ty) {
        (PlaceElem::Deref | PlaceElem::Offset(_), Ty::Ptr(ptr)) => *ptr.pointee,
        (PlaceElem::Deref, Ty::Ref(r)) => *r.referent,
        (PlaceElem::Index(_) | PlaceElem::ConstIndex(_), Ty::Array(elem, _)) => *elem,
        (PlaceElem::Index(_), Ty::Slice(elem)) => *elem,
        (
            PlaceElem::Subslice(..) | PlaceElem::ConstSubslice(..),
            Ty::Array(elem, _) | Ty::Slice(elem),
        ) => Ty::Slice(elem),
        (PlaceElem::Field(index), Ty::Struct(s)) => s.def().fields()[*index as usize].ty,
        (
            PlaceElem::Field(index)
            | PlaceElem::Element(index, _)
            | PlaceElem::ConstElement(index, _),
            Ty::Peripheral(p),
        ) => p.def().registers[*index as usize].ty,
        (PlaceElem::Tag, Ty::Enum(e)) => Ty::Int(e.def().int),
        (PlaceElem::Payload { variant, index }, Ty::Enum(e)) => {
            e.def().payload(*variant, *index).ty
        }
        _ => return None,
    })
}

/// Expressions whose evaluation cannot write to any place.
fn is_simple(expr: &hir::Expr) -> bool {
    match &expr.kind {
        hir::ExprKind::Int(_)
        | hir::ExprKind::Byte(_)
        | hir::ExprKind::Bool(_)
        | hir::ExprKind::Unit
        | hir::ExprKind::Variant(_, _, None)
        | hir::ExprKind::ContextVariant(_, _, None)
        | hir::ExprKind::MadeVariant(_, _, None)
        | hir::ExprKind::Local(_) => true,
        hir::ExprKind::Variant(_, _, Some(args))
        | hir::ExprKind::ContextVariant(_, _, Some(args))
        | hir::ExprKind::MadeVariant(_, _, Some(args)) => args.iter().all(is_simple),
        hir::ExprKind::Unary(UnOp::Neg, operand) => matches!(operand.kind, hir::ExprKind::Int(_)),
        _ => false,
    }
}
