//! The borrow check (ADR 0106, 0107): an access to a place while a borrow of
//! an overlapping place is in use.
//!
//! A **site** is a `Ref` statement of a reachable block whose place has a
//! **path**: a root followed by `Field`, `Elem` (an index, whatever it is, and
//! any part of a peripheral) and `Deref` of a reference. The root is a local, a
//! static or a peripheral (ADR 0111, 0112): the last two are reached through
//! the address a temporary of rule R4 holds, so `(*_t)` is the root itself. A
//! place that goes through any other raw pointer has no path, and neither a
//! borrow of it nor an access to it is followed.
//!
//! Two forward and backward analyses over the blocks `bb0` reaches, in bit
//! sets, give what the check needs: which sites each local of a reference type
//! **may hold** (forward), and which of those locals are **live** (backward).
//! The sites **in use** at an access are what the live locals hold, with what
//! the later operands of the same statement read, and, for a call, what its
//! arguments hold. The errors are found in one pass from the fixed points. As
//! in the analysis of moves, the transfers kill and generate, so the fixed
//! points do not depend on the order the blocks are visited in.
//!
//! A call's result of a reference type **holds what the call's one reference
//! argument held** before the call, the site of its lending reborrow among it,
//! and nothing when the call has none (ADR 0118): the signature ties the result
//! to that argument. A `Return` reads the return place when it is a reference,
//! so what it holds is in use until the function returns. After the fixed
//! points, every site the return place may hold at a `Return` is classified
//! (`analysis::returned-borrow`): a borrow through a reference, or of a
//! `static` without `mut`, may be returned; a borrow of a local, of a
//! `static mut` or of a peripheral may not.
//!
//! The sets keep no provenance, so an error whose borrow is held through a
//! call's result finds the call afterwards, only for the error: a walk back
//! from the later use over the definitions that hold the borrow, and the call
//! found is labelled (ADR 0118).
//!
//! The same collection feeds the check of the conflicts across calls (ADR
//! 0112): `facts` gives, for a body, its accesses rooted at a static or a
//! peripheral and the sites rooted at one that are in use at each call.

use std::collections::HashSet;

use super::bits::{Bits, key, meet, reachable, shown};
use crate::diag::{Diagnostic, Diagnostics};
use crate::mir::{
    AsmOperandKind, AsmSym, Body, BodyId, Const, InlineAsm, Local, Operand, PanicCause,
    PeripheralRef, Place, PlaceElem, Ref, Rvalue, Statement, StaticRef, Terminator, Ty,
};
use crate::span::Span;

const BORROW_CONFLICT: &str = "analysis::borrow-conflict";
const RETURNED_BORROW: &str = "analysis::returned-borrow";

/// Reports the accesses of `body` that conflict with a borrow in use, then the
/// returned references that may hold a borrow the caller cannot keep (ADR
/// 0118); whether there are none.
pub fn check(body: &Body, diags: &mut Diagnostics) -> bool {
    if body.external || body.blocks.is_empty() {
        return true;
    }
    let flow = Flow::of(body);
    if flow.sites.is_empty() {
        return true;
    }
    let held = flow.solve_held(&flow.blocks);
    let backwards: Vec<usize> = flow.blocks.iter().rev().copied().collect();
    let live = flow.solve_live(&backwards);
    let faults = flow.faults(&held, &live);
    let mut passed = faults.is_empty();
    for diag in flow.diagnostics(faults, &held) {
        diags.push(diag);
    }
    let returned = flow.returned_borrows(&held);
    passed &= returned.is_empty();
    for diag in returned {
        diags.push(diag);
    }
    passed
}

/// An access rooted at a static or a peripheral, as the check of the
/// conflicts across calls reads it (ADR 0112).
pub(super) struct Touch {
    pub(super) how: How,
    pub(super) path: Path,
    /// The place as messages name it, in backquotes (`COUNT`, `UART0.thr`).
    pub(super) name: String,
    pub(super) span: Span,
}

/// A site rooted at a static or a peripheral that is in use during a call,
/// and where the borrow is used after it, if it is.
pub(super) struct Held {
    pub(super) how: How,
    pub(super) path: Path,
    /// The place the site borrows, as messages name it.
    pub(super) name: String,
    /// The `Ref` statement that made the site.
    pub(super) span: Span,
    /// A read, after the call, of a local holding the site, and whether it is
    /// reached in a later iteration of a loop; none when the call is the
    /// last use.
    pub(super) later: Option<(Span, bool)>,
}

impl Held {
    /// Whether an access of `how` at `path` conflicts with the site (ADR
    /// 0106).
    pub(super) fn conflicts(&self, how: How, path: &Path) -> bool {
        in_conflict(how, path, self.how, &self.path)
    }
}

/// A `Statement::Call` of a body and the sites rooted at a static or a
/// peripheral in use during it (ADR 0107, "In use": what its reference
/// arguments may hold, what the locals live after it hold). `Facts::calls`
/// lists them in the order of the blocks and the statements.
pub(super) struct CallUse {
    pub(super) callee: BodyId,
    pub(super) span: Span,
    /// In the order the sites are made: blocks, then statements.
    pub(super) held: Vec<Held>,
}

/// What the borrow analysis tells the check of the conflicts across calls
/// about one body (ADR 0112).
#[derive(Default)]
pub(super) struct Facts {
    /// The accesses rooted at a static or a peripheral, in the blocks `bb0`
    /// reaches, in the order of the blocks, the statements and the accesses
    /// of each (`sym` operands included).
    pub(super) accesses: Vec<Touch>,
    /// The calls during which such a site is in use, in the order of the
    /// blocks and the statements; empty when the body makes no such site.
    pub(super) calls: Vec<CallUse>,
}

/// The accesses of `body` rooted at a static or a peripheral, and, when it
/// makes a site rooted at one, the sites in use at each call. The fixed
/// points are those of `check`, computed again; none of it is stored.
pub(super) fn facts(body: &Body) -> Facts {
    if body.external || body.blocks.is_empty() {
        return Facts::default();
    }
    let flow = Flow::of(body);
    let rooted = |path: &Path| !matches!(path.root, Root::Local(_));
    let mut facts = Facts::default();
    for &block in &flow.blocks {
        for stmt in &flow.code[block] {
            for access in &stmt.accesses {
                if let Some(path) = access.path.as_ref().filter(|path| rooted(path)) {
                    facts.accesses.push(Touch {
                        how: access.how,
                        path: path.clone(),
                        name: flow.access_name(access.sym, access.place),
                        span: access.span,
                    });
                }
            }
        }
    }
    let sites: Vec<usize> = (0..flow.sites.len())
        .filter(|&site| rooted(&flow.sites[site].path))
        .collect();
    if sites.is_empty() {
        return facts;
    }
    let held = flow.solve_held(&flow.blocks);
    let backwards: Vec<usize> = flow.blocks.iter().rev().copied().collect();
    let live = flow.solve_live(&backwards);
    facts.calls = flow.calls_in_use(&sites, &held, &live);
    facts
}

/// A block, a statement of it (the terminator last) and an access of that.
type Loc = (usize, usize, usize);

/// What each local of a reference type may hold, by its number among them: a
/// set of sites.
type State = Vec<Bits>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Field(u32),
    /// An element of an array, whatever its index (ADR 0106).
    Elem,
    /// The referent of a reference.
    Deref,
    /// The tag or a payload value of an enum: related to nothing but itself.
    Other,
}

/// Where a path starts: a local, a static or a peripheral (ADR 0111).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Root {
    Local(Local),
    Static(StaticRef),
    Peripheral(PeripheralRef),
}

impl Root {
    /// A static or a peripheral as labels name it: its path with `::`.
    /// `None` for a local, which the body names.
    fn name(self) -> Option<String> {
        match self {
            Root::Local(_) => None,
            // A byte string has no path: its bytes, as written.
            Root::Static(s) if s.def().byte_string.is_some() => Some(s.def().name.clone()),
            Root::Static(s) => Some(shown(&s.def().name)),
            Root::Peripheral(p) => Some(shown(&p.def().name)),
        }
    }
}

/// A root and the steps from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Path {
    root: Root,
    steps: Vec<Step>,
}

/// Whether an access of `how` at `path` conflicts with a site in use that
/// `held` is borrowed with at `site` (ADR 0106): the access writes or the site
/// is mutable, and the paths overlap.
fn in_conflict(how: How, path: &Path, site: How, held: &Path) -> bool {
    (how.writes() || site.mutable()) && overlap(path, held)
}

/// Whether one path contains the other, or both are the same: compared step by
/// step from the root, they meet two different fields nowhere before one of
/// them ends (ADR 0106). Paths of different roots meet only when both roots
/// are peripherals whose bytes meet, whatever the steps (ADR 0111).
fn overlap(a: &Path, b: &Path) -> bool {
    match (a.root, b.root) {
        (Root::Peripheral(p), Root::Peripheral(q)) if p != q => meet(p, q),
        (p, q) => {
            p == q
                && !(a.steps.iter().zip(&b.steps))
                    .any(|pair| matches!(pair, (Step::Field(i), Step::Field(j)) if i != j))
        }
    }
}

/// What an access does to its place, as the table of ADR 0106 and the
/// messages tell them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum How {
    /// A copy, a test of a tag, the place of `SliceAddress` or `SliceLen`.
    Use,
    RawConst,
    /// A `&` borrow.
    Borrow,
    /// The `&*q` of a `&mut` converted to a `&` (ADR 0105).
    Convert,
    /// A write: an assignment, a call's result, an `asm` output.
    Assign,
    RawMut,
    Move,
    End,
    /// A `&mut` borrow.
    BorrowMut,
    /// The `&mut *r` that lends a `&mut` argument to a call (ADR 0106).
    Lend,
    /// The `&(*q)[0..N]` of a reference to an array converted to a `&[T]`
    /// (ADR 0108).
    ConvertSlice,
    /// The `&mut (*q)[0..N]` of a `&mut [T; N]` converted to a `&mut [T]`
    /// that is not lent to a call (ADR 0108).
    ConvertSliceMut,
    /// A `sym` operand naming a `static mut`: a write of the whole static
    /// (ADR 0111).
    Sym,
}

impl How {
    /// Whether it conflicts with a shared borrow in use too: every access but
    /// those that read (ADR 0106).
    pub(super) fn writes(self) -> bool {
        !matches!(
            self,
            How::Use | How::RawConst | How::Borrow | How::Convert | How::ConvertSlice
        )
    }

    /// Whether it makes a mutable borrow.
    pub(super) fn mutable(self) -> bool {
        matches!(self, How::BorrowMut | How::Lend | How::ConvertSliceMut)
    }
}

/// A `Ref` statement and the path it borrows.
struct Site {
    how: How,
    place: Place,
    path: Path,
    span: Span,
}

/// An access of one statement, in the order the program evaluates them.
struct Access {
    how: How,
    place: Place,
    /// None for a place through a raw pointer, which is not followed.
    path: Option<Path>,
    /// The number, among the locals of a reference type, of the one this
    /// access reads: the base of its place, unless it writes it whole.
    reads: Option<usize>,
    span: Span,
    /// The site this access makes, which it is never in conflict with.
    site: Option<usize>,
    /// The write of a call's result, which happens after the callee returns.
    after_call: bool,
    /// For `How::Sym`, the static it names, in place of `place`, which is then
    /// a filler.
    sym: Option<StaticRef>,
}

/// What a statement makes a whole local of a reference type hold.
enum Holds {
    Nothing,
    /// What another such local holds.
    Copy(usize),
    /// A site, and what the local it borrows through holds (ADR 0106: a
    /// reborrow keeps in use what its base holds).
    Site {
        site: usize,
        through: Option<usize>,
    },
}

struct Def {
    local: usize,
    holds: Holds,
}

/// A statement or a terminator.
struct Stmt {
    span: Span,
    accesses: Vec<Access>,
    def: Option<Def>,
    call: bool,
    /// The locals of a reference type that a call receives.
    args: Vec<usize>,
}

/// Where later uses are looked for from: an access, or a whole call.
#[derive(Clone, Copy)]
struct Point {
    at: Loc,
    after_call: bool,
    span: Span,
    /// The point is a whole call: the write of its result, which happens
    /// after the callee returns, is a later use.
    whole_call: bool,
}

/// A read of a local that holds a site, after an access: what `later_use`
/// answers, with where the read is and the local it reads (among those of a
/// reference type), which the walk to the call that holds the site starts from.
#[derive(Clone, Copy)]
struct Later {
    span: Span,
    /// Reached in a later iteration of a loop.
    round: bool,
    at: Loc,
    local: usize,
}

/// An access in conflict, and the sites in use it conflicts with.
struct Fault {
    at: Loc,
    after_call: bool,
    how: How,
    place: Place,
    span: Span,
    sym: Option<StaticRef>,
    sites: Vec<usize>,
}

impl Fault {
    fn point(&self) -> Point {
        Point {
            at: self.at,
            after_call: self.after_call,
            span: self.span,
            whole_call: false,
        }
    }
}

struct Flow<'b> {
    body: &'b Body,
    /// The number of locals of a reference type.
    refs: usize,
    /// For each local, its number among those of a reference type.
    ref_index: Vec<Option<usize>>,
    /// The locals moved into a call as an argument, as the temporary of a lent
    /// borrow is.
    passed: HashSet<u32>,
    /// For each local, the static or peripheral it holds the address of, if it
    /// is a temporary of rule R4 (ADR 0112).
    addresses: Vec<Option<Root>>,
    sites: Vec<Site>,
    /// The blocks reachable from the first, in ascending order.
    blocks: Vec<usize>,
    successors: Vec<Vec<usize>>,
    /// By block; empty for a block nothing reaches.
    code: Vec<Vec<Stmt>>,
}

impl<'b> Flow<'b> {
    fn of(body: &'b Body) -> Flow<'b> {
        let (blocks, successors) = reachable(body);
        let mut refs = 0;
        let ref_index = (body.locals.iter())
            .map(|decl| {
                matches!(decl.ty, Ty::Ref(_)).then(|| {
                    refs += 1;
                    refs - 1
                })
            })
            .collect();
        let mut passed = HashSet::new();
        for &block in &blocks {
            for statement in &body.blocks[block].statements {
                if let Statement::Call { args, .. } = statement {
                    for arg in args {
                        if let Operand::Move(place, _) = arg
                            && place.projection.is_empty()
                        {
                            passed.insert(place.local.0);
                        }
                    }
                }
            }
        }
        let mut addresses = vec![None; body.locals.len()];
        for statement in body.blocks.iter().flat_map(|block| &block.statements) {
            if let Statement::Assign(dest, Rvalue::Use(Operand::Const(address))) = statement
                && dest.projection.is_empty()
            {
                let root = match address {
                    Const::Static(s) => Root::Static(*s),
                    Const::Peripheral(p) => Root::Peripheral(*p),
                    Const::Int(..) | Const::Bool(_) | Const::Unit | Const::Type(..) => continue,
                };
                if let Some(slot) = addresses.get_mut(dest.local.0 as usize) {
                    *slot = Some(root);
                }
            }
        }
        let mut flow = Flow {
            body,
            refs,
            ref_index,
            passed,
            addresses,
            sites: Vec::new(),
            blocks,
            successors,
            code: (0..body.blocks.len()).map(|_| Vec::new()).collect(),
        };
        for block in flow.blocks.clone() {
            flow.collect(block);
        }
        flow
    }

    /// The statements of a block, then its terminator, each with its accesses:
    /// the operands left to right, then the place of the rvalue, then the
    /// writes (ADR 0099, 0107).
    fn collect(&mut self, block: usize) {
        let body = self.body;
        let data = &body.blocks[block];
        let mut code = Vec::new();
        for (index, statement) in data.statements.iter().enumerate() {
            let span = (data.spans.get(index).copied()).unwrap_or(data.terminator_span);
            let mut stmt = Stmt::new(span);
            match statement {
                Statement::Assign(dest, rvalue) => {
                    let mut site = None;
                    match rvalue {
                        Rvalue::Use(operand)
                        | Rvalue::Unary(_, operand)
                        | Rvalue::TypeQuery(_, operand)
                        | Rvalue::Cast(operand, _) => self.operand(&mut stmt, operand),
                        Rvalue::MemberQuery { ty, index, .. } => {
                            self.operand(&mut stmt, ty);
                            if let Some(index) = index {
                                self.operand(&mut stmt, index);
                            }
                        }
                        Rvalue::MakeType(_, operands) => {
                            for operand in operands {
                                self.operand(&mut stmt, operand);
                            }
                        }
                        Rvalue::Binary(_, lhs, rhs)
                        | Rvalue::Slice {
                            ptr: lhs, len: rhs, ..
                        } => {
                            self.operand(&mut stmt, lhs);
                            self.operand(&mut stmt, rhs);
                        }
                        Rvalue::AddressOf { mutable, place } => {
                            let how = if *mutable { How::RawMut } else { How::RawConst };
                            self.access(&mut stmt, span, how, *place, None, false);
                        }
                        Rvalue::Ref { mutable, place } => {
                            let how = self.borrow_how(*mutable, *dest, *place);
                            site = self.borrow(&mut stmt, span, how, *place);
                        }
                        Rvalue::SliceAddress(place) | Rvalue::SliceLen(place) => {
                            self.access(&mut stmt, span, How::Use, *place, None, false)
                        }
                    }
                    self.access(&mut stmt, span, How::Assign, *dest, None, false);
                    stmt.def = self.def_of(*dest, rvalue, site);
                }
                Statement::Call { dest, args, .. } => {
                    stmt.call = true;
                    for arg in args {
                        self.operand(&mut stmt, arg);
                        if let Some(place) = arg.place()
                            && place.projection.is_empty()
                            && let Some(local) = self.ref_index[place.local.0 as usize]
                        {
                            stmt.args.push(local);
                        }
                    }
                    if let Some(dest) = dest {
                        self.access(&mut stmt, span, How::Assign, *dest, None, true);
                        stmt.def = self.call_def_of(*dest, &stmt.args);
                    }
                }
                Statement::InlineAsm(asm) => self.asm(&mut stmt, asm),
                Statement::End(place, end) => {
                    self.access(&mut stmt, *end, How::End, *place, None, false)
                }
                Statement::CriticalEnter(_) | Statement::CriticalExit(_) | Statement::New(..) => {}
            }
            code.push(stmt);
        }
        let mut stmt = Stmt::new(data.terminator_span);
        match &data.terminator {
            Terminator::If { cond: operand, .. }
            | Terminator::Switch { discr: operand, .. }
            | Terminator::Panic(PanicCause::AssertionFailed(Some((operand, _))), _) => {
                self.operand(&mut stmt, operand)
            }
            Terminator::InlineAsm(asm) => self.asm(&mut stmt, asm),
            // The return place is read when the function returns, so what it
            // holds is in use until then (ADR 0118). The read has no path: it
            // is not a place anything is borrowed through.
            Terminator::Return => {
                if let Some(local) = self.ref_index.first().copied().flatten() {
                    stmt.accesses.push(Access {
                        how: How::Use,
                        place: Place::local(Local::RETURN),
                        path: None,
                        reads: Some(local),
                        span: data.terminator_span,
                        site: None,
                        after_call: false,
                        sym: None,
                    });
                }
            }
            Terminator::Goto(_) | Terminator::Unreachable | Terminator::Panic(..) => {}
        }
        code.push(stmt);
        self.code[block] = code;
    }

    /// The inputs of an `asm`, then its outputs.
    fn asm(&mut self, stmt: &mut Stmt, asm: &InlineAsm) {
        let span = stmt.span;
        for operand in asm.inputs() {
            self.operand(stmt, operand);
        }
        for operand in &asm.operands {
            match &operand.kind {
                AsmOperandKind::Out {
                    place: Some(place), ..
                }
                | AsmOperandKind::InOut {
                    place: Some(place), ..
                } => self.access(stmt, span, How::Assign, *place, None, false),
                AsmOperandKind::In(_)
                | AsmOperandKind::Out { place: None, .. }
                | AsmOperandKind::InOut { place: None, .. }
                | AsmOperandKind::Sym(_)
                | AsmOperandKind::Const(..) => {}
            }
        }
        for sym in asm.syms() {
            if let AsmSym::Static(s) = sym
                && s.def().mutable
            {
                stmt.accesses.push(Access {
                    how: How::Sym,
                    place: Place::local(Local::RETURN),
                    path: Some(Path {
                        root: Root::Static(s),
                        steps: Vec::new(),
                    }),
                    reads: None,
                    span,
                    site: None,
                    after_call: false,
                    sym: Some(s),
                });
            }
        }
    }

    fn operand(&self, stmt: &mut Stmt, operand: &Operand) {
        let span = stmt.span;
        match operand {
            Operand::Copy(place) => self.access(stmt, span, How::Use, *place, None, false),
            Operand::Move(place, span) => self.access(stmt, *span, How::Move, *place, None, false),
            Operand::Const(_) => {}
        }
    }

    /// A `Ref` of `place`: an access, and a site if the place has a path.
    fn borrow(&mut self, stmt: &mut Stmt, span: Span, how: How, place: Place) -> Option<usize> {
        let site = self.path(place).map(|path| {
            self.sites.push(Site {
                how,
                place,
                path,
                span,
            });
            self.sites.len() - 1
        });
        self.access(stmt, span, how, place, site, false);
        site
    }

    /// Adds an access to the statement, unless it is of a place that is not
    /// followed and reads no local of a reference type.
    fn access(
        &self,
        stmt: &mut Stmt,
        span: Span,
        how: How,
        place: Place,
        site: Option<usize>,
        after_call: bool,
    ) {
        let path = self.path(place);
        let whole_write = how == How::Assign && place.projection.is_empty();
        let reads = if whole_write {
            None
        } else {
            self.ref_index[place.local.0 as usize]
        };
        if path.is_none() && reads.is_none() {
            return;
        }
        stmt.accesses.push(Access {
            how,
            place,
            path,
            reads,
            span,
            site,
            after_call,
            sym: None,
        });
    }

    /// The root of a place and the number of projections it takes: the static
    /// or peripheral whose address a temporary of rule R4 holds, when the
    /// place is that temporary's `Deref`, and the local otherwise.
    fn root(&self, place: Place) -> (Root, usize) {
        match (
            self.addresses[place.local.0 as usize],
            place.projection.first(),
        ) {
            (Some(root), Some(PlaceElem::Deref)) => (root, 1),
            _ => (Root::Local(place.local), 0),
        }
    }

    /// The path of a place, if it has one: it has none after the `Deref` of a
    /// raw pointer other than the address of a static or a peripheral, or an
    /// `Offset`. A field or an element of a peripheral type is an `Elem`: its
    /// parts always overlap (ADR 0111).
    fn path(&self, place: Place) -> Option<Path> {
        let (root, from) = self.root(place);
        let mut steps = Vec::new();
        for (k, elem) in place.projection.iter().enumerate().skip(from) {
            let base = Place {
                local: place.local,
                projection: &place.projection[..k],
            };
            steps.push(match elem {
                PlaceElem::Deref => {
                    if !matches!(self.body.place_ty(base), Ty::Ref(_)) {
                        return None;
                    }
                    Step::Deref
                }
                PlaceElem::Offset(_) => return None,
                PlaceElem::Field(_) | PlaceElem::Element(..) | PlaceElem::ConstElement(..)
                    if matches!(self.body.place_ty(base), Ty::Peripheral(_)) =>
                {
                    Step::Elem
                }
                PlaceElem::Field(index) => Step::Field(*index),
                PlaceElem::Index(_)
                | PlaceElem::ConstIndex(_)
                | PlaceElem::Subslice(..)
                | PlaceElem::ConstSubslice(..)
                | PlaceElem::Element(..)
                | PlaceElem::ConstElement(..) => Step::Elem,
                PlaceElem::Tag | PlaceElem::Payload { .. } => Step::Other,
            });
        }
        Some(Path { root, steps })
    }

    fn named(&self, local: Local) -> bool {
        (self.body.locals.get(local.0 as usize)).is_some_and(|decl| decl.name.is_some())
    }

    /// How a `Ref` of `place` into `dest` is told in messages: `_t = &mut *r`
    /// with a variable or parameter `r`, moved into a call by its temporary,
    /// is the lending of ADR 0106, and `_t = &*q` with `q` a `&mut` is the
    /// conversion of ADR 0105. An explicit `&mut *r` passed to a call, or
    /// `&*q` written out, has the same MIR and is told the same.
    ///
    /// The same holds when the referent is an array and the place goes on with
    /// `ConstSubslice(0, N)`, `N` the array's length: the conversion of ADR
    /// 0108. It is the lending when a `&mut` variable or parameter is passed to
    /// a call, and "converted to a slice" otherwise (ADR 0109).
    fn borrow_how(&self, mutable: bool, dest: Place, place: Place) -> How {
        let local_ty = self.body.local_ty(place.local);
        let through = place.projection == [PlaceElem::Deref];
        let through_array = matches!(
            (place.projection, local_ty),
            (
                [PlaceElem::Deref, PlaceElem::ConstSubslice(0, to)],
                Ty::Ref(Ref { referent: Ty::Array(_, len), .. }),
            ) if to == len
        );
        let temporary = dest.projection.is_empty() && !self.named(dest.local);
        if (through || through_array) && temporary {
            match local_ty {
                Ty::Ref(_)
                    if mutable
                        && self.named(place.local)
                        && self.passed.contains(&dest.local.0) =>
                {
                    return How::Lend;
                }
                Ty::Ref(_) if through_array && mutable => return How::ConvertSliceMut,
                Ty::Ref(_) if through_array => return How::ConvertSlice,
                Ty::Ref(r) if !mutable && r.mutable => return How::Convert,
                _ => {}
            }
        }
        if mutable { How::BorrowMut } else { How::Borrow }
    }

    /// The number, among the locals of a reference type, of `dest`, if it is
    /// one of them written whole.
    fn whole_ref(&self, dest: Place) -> Option<usize> {
        if dest.projection.is_empty() {
            self.ref_index[dest.local.0 as usize]
        } else {
            None
        }
    }

    /// What `dest` holds after the assignment of `rvalue`, if it is a whole
    /// local of a reference type.
    fn def_of(&self, dest: Place, rvalue: &Rvalue, site: Option<usize>) -> Option<Def> {
        let local = self.whole_ref(dest)?;
        let holds = match rvalue {
            Rvalue::Ref { place, .. } => match site {
                Some(site) => Holds::Site {
                    site,
                    through: match place.projection.first() {
                        Some(PlaceElem::Deref) => self.ref_index[place.local.0 as usize],
                        _ => None,
                    },
                },
                None => Holds::Nothing,
            },
            Rvalue::Use(operand) => match operand.place() {
                Some(place) if place.projection.is_empty() => {
                    self.ref_index[place.local.0 as usize].map_or(Holds::Nothing, Holds::Copy)
                }
                _ => Holds::Nothing,
            },
            _ => Holds::Nothing,
        };
        Some(Def { local, holds })
    }

    /// What `dest` holds after a call whose arguments of a reference type are
    /// `args`, if it is a whole local of a reference type: what the call's one
    /// such argument held before the call, the tied argument of ADR 0118 (R5
    /// and P3 leave at most one), and nothing when there is none.
    fn call_def_of(&self, dest: Place, args: &[usize]) -> Option<Def> {
        let local = self.whole_ref(dest)?;
        let holds = args
            .first()
            .map_or(Holds::Nothing, |&from| Holds::Copy(from));
        Some(Def { local, holds })
    }

    /// What a statement does to what the locals hold.
    fn apply(&self, state: &mut State, stmt: &Stmt) {
        let Some(def) = &stmt.def else {
            return;
        };
        let mut held = Bits::new(self.sites.len());
        match def.holds {
            Holds::Nothing => {}
            Holds::Copy(from) => held = state[from].clone(),
            Holds::Site { site, through } => {
                if let Some(from) = through {
                    held = state[from].clone();
                }
                held.insert(site);
            }
        }
        state[def.local] = held;
    }

    /// What the locals hold at the start of each block, by visiting `order`
    /// until none changes; `None` for a block nothing reached.
    fn solve_held(&self, order: &[usize]) -> Vec<Option<State>> {
        let empty = || vec![Bits::new(self.sites.len()); self.refs];
        let mut ins: Vec<Option<State>> = vec![None; self.body.blocks.len()];
        ins[0] = Some(empty());
        loop {
            let mut changed = false;
            for &block in order {
                let Some(mut state) = ins[block].clone() else {
                    continue;
                };
                for stmt in &self.code[block] {
                    self.apply(&mut state, stmt);
                }
                for &next in &self.successors[block] {
                    match &mut ins[next] {
                        Some(held) => {
                            for (into, from) in held.iter_mut().zip(&state) {
                                changed |= into.union(from);
                            }
                        }
                        none => {
                            *none = Some(state.clone());
                            changed = true;
                        }
                    }
                }
            }
            if !changed {
                return ins;
            }
        }
    }

    /// The locals live after a block: those live at the start of a successor.
    fn live_out(&self, block: usize, live: &[Bits]) -> Bits {
        let mut out = Bits::new(self.refs);
        for &next in &self.successors[block] {
            out.union(&live[next]);
        }
        out
    }

    /// Before a statement: the locals live after it, but those it writes
    /// whole, and those it reads.
    fn live_before(stmt: &Stmt, live: &mut Bits) {
        if let Some(def) = &stmt.def {
            live.remove(def.local);
        }
        for access in &stmt.accesses {
            if let Some(local) = access.reads {
                live.insert(local);
            }
        }
    }

    /// The locals of a reference type live at the start of each block, by
    /// visiting `order` until none changes.
    fn solve_live(&self, order: &[usize]) -> Vec<Bits> {
        let mut ins = vec![Bits::new(self.refs); self.body.blocks.len()];
        loop {
            let mut changed = false;
            for &block in order {
                let mut live = self.live_out(block, &ins);
                for stmt in self.code[block].iter().rev() {
                    Self::live_before(stmt, &mut live);
                }
                if live != ins[block] {
                    ins[block] = live;
                    changed = true;
                }
            }
            if !changed {
                return ins;
            }
        }
    }

    /// The locals live after each statement of a block.
    fn live_after(&self, block: usize, live: &[Bits]) -> Vec<Bits> {
        let code = &self.code[block];
        let mut now = self.live_out(block, live);
        let mut after = vec![Bits::new(self.refs); code.len()];
        for (index, stmt) in code.iter().enumerate().rev() {
            after[index] = now.clone();
            Self::live_before(stmt, &mut now);
        }
        after
    }

    /// What the live locals hold.
    fn live_holds(&self, held: &State, live: &Bits) -> Bits {
        let mut holds = Bits::new(self.sites.len());
        for local in (0..self.refs).filter(|&local| live.contains(local)) {
            holds.union(&held[local]);
        }
        holds
    }

    /// The sites in use at access `k` of a statement (ADR 0107): what the
    /// locals live after the statement hold, what the locals read by its later
    /// accesses hold, and, for all of a call's accesses but the write of its
    /// result, what its arguments hold.
    fn in_use(&self, stmt: &Stmt, k: usize, before: &State, after: &State, live: &Bits) -> Bits {
        let mut in_use = self.live_holds(after, live);
        for later in &stmt.accesses[k + 1..] {
            if let Some(local) = later.reads {
                in_use.union(&before[local]);
            }
        }
        if !stmt.accesses[k].after_call {
            for &local in &stmt.args {
                in_use.union(&before[local]);
            }
        }
        in_use
    }

    /// Whether an access conflicts with a site in use (ADR 0106).
    fn conflicts(&self, how: How, path: &Path, site: &Site) -> bool {
        in_conflict(how, path, site.how, &site.path)
    }

    /// Every access in conflict, found in one pass over the reachable blocks
    /// from their sets at the fixed points.
    fn faults(&self, held: &[Option<State>], live: &[Bits]) -> Vec<Fault> {
        let mut faults = Vec::new();
        for &block in &self.blocks {
            let Some(mut state) = held[block].clone() else {
                continue;
            };
            let after = self.live_after(block, live);
            for (index, stmt) in self.code[block].iter().enumerate() {
                let before = state.clone();
                self.apply(&mut state, stmt);
                for (k, access) in stmt.accesses.iter().enumerate() {
                    let Some(path) = &access.path else {
                        continue;
                    };
                    let in_use = self.in_use(stmt, k, &before, &state, &after[index]);
                    let sites: Vec<usize> = (0..self.sites.len())
                        .filter(|&site| {
                            in_use.contains(site)
                                && access.site != Some(site)
                                && self.conflicts(access.how, path, &self.sites[site])
                        })
                        .collect();
                    if !sites.is_empty() {
                        faults.push(Fault {
                            at: (block, index, k),
                            after_call: access.after_call,
                            how: access.how,
                            place: access.place,
                            span: access.span,
                            sym: access.sym,
                            sites,
                        });
                    }
                }
            }
        }
        faults
    }

    /// The sites in use during a call (ADR 0112): what the locals live after
    /// it hold, what its reference arguments hold, and what the write of its
    /// result reads.
    fn during_call(&self, stmt: &Stmt, before: &State, after: &State, live: &Bits) -> Bits {
        let mut in_use = self.live_holds(after, live);
        for access in stmt.accesses.iter().filter(|access| access.after_call) {
            if let Some(local) = access.reads {
                in_use.union(&before[local]);
            }
        }
        for &local in &stmt.args {
            in_use.union(&before[local]);
        }
        in_use
    }

    /// For every call of a reachable block, the sites among `rooted` in use
    /// during it, each with a later use of the borrow if there is one.
    fn calls_in_use(
        &self,
        rooted: &[usize],
        held: &[Option<State>],
        live: &[Bits],
    ) -> Vec<CallUse> {
        let before_all = self.held_before(held);
        let mut calls = Vec::new();
        for &block in &self.blocks {
            let Some(mut state) = held[block].clone() else {
                continue;
            };
            let after = self.live_after(block, live);
            let mut reached = None;
            for (index, stmt) in self.code[block].iter().enumerate() {
                let before = state.clone();
                self.apply(&mut state, stmt);
                let Some(Statement::Call { callee, .. }) =
                    self.body.blocks[block].statements.get(index)
                else {
                    continue;
                };
                let in_use = self.during_call(stmt, &before, &state, &after[index]);
                let sites: Vec<usize> = (rooted.iter().copied())
                    .filter(|&site| in_use.contains(site))
                    .collect();
                if sites.is_empty() {
                    continue;
                }
                // Looked for from after the reads of the arguments, which are
                // no later use, but before the write of the result, which is.
                let point = Point {
                    at: (block, index, stmt.accesses.len()),
                    after_call: true,
                    span: stmt.span,
                    whole_call: true,
                };
                let reached = reached.get_or_insert_with(|| self.reach_from(block));
                calls.push(CallUse {
                    callee: *callee,
                    span: stmt.span,
                    held: sites
                        .into_iter()
                        .map(|site| {
                            let made = &self.sites[site];
                            Held {
                                how: made.how,
                                path: made.path.clone(),
                                name: self.name(made.place),
                                span: made.span,
                                later: self.later_use(point, site, &before_all, reached),
                            }
                        })
                        .collect(),
                });
            }
        }
        calls
    }

    /// What the locals hold before each statement of each reachable block.
    fn held_before(&self, held: &[Option<State>]) -> Vec<Vec<State>> {
        let mut all = vec![Vec::new(); self.body.blocks.len()];
        for &block in &self.blocks {
            let Some(mut state) = held[block].clone() else {
                continue;
            };
            for stmt in &self.code[block] {
                all[block].push(state.clone());
                self.apply(&mut state, stmt);
            }
        }
        all
    }

    /// The blocks control may reach from the successors of `block`: `block`
    /// itself if it is in a loop.
    fn reach_from(&self, block: usize) -> Vec<bool> {
        let mut reached = vec![false; self.body.blocks.len()];
        let mut work = self.successors[block].clone();
        while let Some(next) = work.pop() {
            if !std::mem::replace(&mut reached[next], true) {
                work.extend(&self.successors[next]);
            }
        }
        reached
    }

    /// A read, after the access, of a local holding the site: among those the
    /// access reaches, the first in source order at or after the access, or,
    /// when every one starts before it, the first of those, marked as reached
    /// in a later iteration of a loop (ADR 0107). A read in the access's own
    /// block after it, or in the same statement after it, is ahead whatever
    /// its span.
    fn later_use(
        &self,
        fault: Point,
        site: usize,
        before: &[Vec<State>],
        reached: &[bool],
    ) -> Option<(Span, bool)> {
        let later = self.later_read(fault, site, before, reached)?;
        Some((later.span, later.round))
    }

    /// `later_use` with the read it found: where it is and the local it reads.
    fn later_read(
        &self,
        fault: Point,
        site: usize,
        before: &[Vec<State>],
        reached: &[bool],
    ) -> Option<Later> {
        let (fault_block, fault_index, fault_access) = fault.at;
        let mut ahead = Vec::new();
        let mut round = Vec::new();
        for &block in &self.blocks {
            for (index, stmt) in self.code[block].iter().enumerate() {
                for (k, access) in stmt.accesses.iter().enumerate() {
                    let Some(local) = access.reads else {
                        continue;
                    };
                    if !before[block][index][local].contains(site) {
                        continue;
                    }
                    // A call reads its arguments when it runs, after all of
                    // them are evaluated.
                    let after = block == fault_block && (index, k) > (fault_index, fault_access)
                        || (block, index) == (fault_block, fault_index)
                            && stmt.call
                            && !fault.after_call
                        || (block, index) == (fault_block, fault_index)
                            && fault.whole_call
                            && access.after_call;
                    if !after && !reached[block] {
                        continue;
                    }
                    let span = if stmt.call { stmt.span } else { access.span };
                    // The read of `_0` at a `Return` is the last resort: its
                    // span is the body's, which starts before the statement
                    // that reads what `_0` is made of, and the label belongs
                    // on that one (ADR 0118).
                    let at_return = index + 1 == self.code[block].len()
                        && matches!(self.body.blocks[block].terminator, Terminator::Return);
                    let found = (
                        (at_return, key(span)),
                        (block, index, k),
                        Later {
                            span,
                            round: false,
                            at: (block, index, k),
                            local,
                        },
                    );
                    let starts_after = span.file == fault.span.file && span.lo >= fault.span.lo;
                    // Outside a loop, whatever the access reaches comes after
                    // it, wherever its span starts: a call starts before its
                    // arguments, and a check of an index splits the blocks.
                    if after || starts_after || !reached[fault_block] {
                        ahead.push(found);
                    } else {
                        round.push(found);
                    }
                }
            }
        }
        match ahead
            .into_iter()
            .min_by_key(|&(order, loc, _)| (order, loc))
        {
            Some((_, _, later)) => Some(later),
            None => (round
                .into_iter()
                .min_by_key(|&(order, loc, _)| (order, loc)))
            .map(|(_, _, later)| Later {
                round: true,
                ..later
            }),
        }
    }

    /// The call whose result carries `site` to the read `later`, to be
    /// labelled in an error (ADR 0118, "The borrow analysis", item 4).
    ///
    /// `State` keeps no provenance, so the answer is found backwards from the
    /// read, over the definitions of the local it reads, where the value still
    /// holds the site: a copy goes to the local copied, a reborrow to the
    /// local it was made through, a call's result to the call's reference
    /// argument. The first call met on a branch is the nearest and ends it; of
    /// the calls met on all the branches the one with the lowest block, then
    /// statement, is the answer, so that it does not depend on the order of
    /// the visits. Each definition and each block entry is visited once, so a
    /// loop ends the walk. None when the site is held without a call, which is
    /// the case when the walk reaches the `Ref` of the site itself.
    fn holding_call(&self, later: &Later, site: usize, before: &[Vec<State>]) -> Option<Span> {
        let mut predecessors = vec![Vec::new(); self.body.blocks.len()];
        for &block in &self.blocks {
            for &next in &self.successors[block] {
                predecessors[next].push(block);
            }
        }
        // Where a read of `local` is looked for: before the statement `index`
        // of `block`, or, for `index == len`, at the end of the block.
        let mut work = vec![(later.local, later.at.0, later.at.1)];
        let mut visited = HashSet::new();
        let mut calls: Vec<(usize, usize)> = Vec::new();
        while let Some((local, block, index)) = work.pop() {
            let code = &self.code[block];
            let found = (code.iter().enumerate().take(index).rev())
                .find(|(_, stmt)| stmt.def.as_ref().is_some_and(|def| def.local == local));
            let Some((at, stmt)) = found else {
                // Defined above the block: in each predecessor that still
                // holds the site at its end.
                if !visited.insert((block, usize::MAX, local)) {
                    continue;
                }
                for &pred in &predecessors[block] {
                    let Some(mut state) = before[pred].last().cloned() else {
                        continue;
                    };
                    if let Some(last) = self.code[pred].last() {
                        self.apply(&mut state, last);
                    }
                    if state[local].contains(site) {
                        work.push((local, pred, self.code[pred].len()));
                    }
                }
                continue;
            };
            if !visited.insert((block, at, local)) {
                continue;
            }
            let mut after = before[block][at].clone();
            self.apply(&mut after, stmt);
            if !after[local].contains(site) {
                continue;
            }
            let Some(def) = &stmt.def else {
                continue;
            };
            match def.holds {
                Holds::Copy(_) if stmt.call => calls.push((block, at)),
                Holds::Copy(from) => work.push((from, block, at)),
                Holds::Site {
                    site: made,
                    through: Some(from),
                } if made != site => work.push((from, block, at)),
                Holds::Site { .. } | Holds::Nothing => {}
            }
        }
        let (block, index) = calls.into_iter().min()?;
        Some(self.code[block][index].span)
    }

    /// The errors, in the order of the spans of the accesses, then of their
    /// locations, one for two accesses that have the same span, message and
    /// labels.
    fn diagnostics(&self, mut faults: Vec<Fault>, held: &[Option<State>]) -> Vec<Diagnostic> {
        faults.sort_by_key(|fault| (key(fault.span), fault.at));
        let before = self.held_before(held);
        let mut seen = HashSet::new();
        let mut diags = Vec::new();
        for fault in faults {
            let reached = self.reach_from(fault.at.0);
            let (message, primary) = self.message(&fault);
            let mut labels = vec![(fault.span, primary.to_owned())];
            let mut sites = fault.sites.clone();
            sites.sort_by_key(|&site| (key(self.sites[site].span), site));
            for site in sites {
                labels.push((self.sites[site].span, self.site_label(&self.sites[site])));
                if let Some(later) = self.later_read(fault.point(), site, &before, &reached) {
                    labels.push((
                        later.span,
                        if later.round {
                            "the borrow is used in the next iteration of the loop"
                        } else {
                            "the borrow is used later here"
                        }
                        .to_owned(),
                    ));
                    if let Some(span) = self.holding_call(&later, site, &before) {
                        labels.push((span, "the result of this call holds the borrow".to_owned()));
                    }
                }
            }
            if !seen.insert((fault.span, message.clone(), labels.clone())) {
                continue;
            }
            let mut diag = Diagnostic::error(BORROW_CONFLICT, message);
            for (span, text) in labels {
                diag = diag.label(span, text);
            }
            diags.push(diag.help(
                "end the borrow first: use the reference before this point, or take the value \
                 out into a `let` before borrowing it (ADR 0106)",
            ));
        }
        diags
    }

    /// Where the return place is written in a block that returns (ADR 0118):
    /// the last statement that writes it whole, and the terminator when the
    /// block has none.
    fn returned_at(&self, block: usize) -> Span {
        let data = &self.body.blocks[block];
        (data.statements.iter().enumerate().rev())
            .find(|(_, statement)| {
                let dest = match statement {
                    Statement::Assign(dest, _) => Some(dest),
                    Statement::Call { dest, .. } => dest.as_ref(),
                    _ => None,
                };
                dest.is_some_and(|dest| dest.local == Local::RETURN && dest.projection.is_empty())
            })
            .and_then(|(index, _)| data.spans.get(index).copied())
            .unwrap_or(data.terminator_span)
    }

    /// Whether `local` is a temporary that only ever holds a copy of a
    /// constant: every write to it is `local = copy c` with `c` a whole local
    /// that holds constant data (an aggregate), or `local = <integer, bool or
    /// unit constant>` (a scalar, which MIR building keeps as an operand), and
    /// there is one. MIR building copies a constant into a temporary when its
    /// address is taken (ADR 0029), so that is the local a `&CONST` borrows,
    /// not the constant's own. A literal written where a reference is made
    /// (`&8`) is the same to MIR, so it is told as a constant too.
    fn copies_a_constant(&self, local: Local) -> bool {
        let mut written = false;
        for data in &self.body.blocks {
            for statement in &data.statements {
                let (dest, from) = match statement {
                    Statement::Assign(dest, Rvalue::Use(Operand::Copy(from))) => {
                        (dest, Some(Some(from)))
                    }
                    Statement::Assign(
                        dest,
                        Rvalue::Use(Operand::Const(Const::Int(..) | Const::Bool(_) | Const::Unit)),
                    ) => (dest, Some(None)),
                    Statement::Assign(dest, _) => (dest, None),
                    Statement::Call {
                        dest: Some(dest), ..
                    } => (dest, None),
                    _ => continue,
                };
                if dest.local != local {
                    continue;
                }
                let constant = dest.projection.is_empty()
                    && from.is_some_and(|from| {
                        from.is_none_or(|from| {
                            from.projection.is_empty()
                                && (self.body.locals.get(from.local.0 as usize))
                                    .is_some_and(|decl| decl.constant.is_some())
                        })
                    });
                if !constant {
                    return false;
                }
                written = true;
            }
        }
        written
    }

    /// Why a returned reference may not hold `site`, as the message and the
    /// help of the error, or `None` when it may (ADR 0118): a borrow through a
    /// reference is the caller's, and read-only static data lasts for the run;
    /// a local goes when the function returns, and a `static mut` or a
    /// peripheral would hide from the caller's check what the result reaches.
    fn refusal(&self, site: &Site) -> Option<(String, &'static str)> {
        match site.path.root {
            Root::Local(local) => {
                if site.path.steps.first() == Some(&Step::Deref) {
                    return None;
                }
                let decl = self.body.locals.get(local.0 as usize);
                if decl.is_some_and(|decl| decl.constant.is_some())
                    || (!self.named(local) && self.copies_a_constant(local))
                {
                    return Some((
                        "cannot return a reference to a constant, which has no address of its own"
                            .to_owned(),
                        "declare a `static` to return a reference to it",
                    ));
                }
                let message = if self.named(local) {
                    let name = self.name(Place::local(local));
                    format!("cannot return a reference to {name}, a local of this function")
                } else {
                    "cannot return a reference to a temporary value of this function".to_owned()
                };
                Some((
                    message,
                    "return the value, or a part of the reference parameter",
                ))
            }
            Root::Static(s) if s.def().mutable => {
                let kind = if s.def().external {
                    "an `extern static mut`"
                } else {
                    "a `static mut`"
                };
                let name = Root::Static(s).name().unwrap_or_default();
                let name = format!("`{name}`");
                Some((
                    format!("cannot return a reference to {name}, {kind}"),
                    "a returned reference cannot borrow a `static mut`: borrow it in the caller and \
                     pass the reference in, or return a raw pointer and write `&*p` where it is used",
                ))
            }
            Root::Static(_) => None,
            Root::Peripheral(p) => {
                let name = format!("`{}`", shown(&p.def().name));
                Some((
                    format!("cannot return a reference to {name}, a peripheral"),
                    "borrow the peripheral or its cluster in the caller and pass the reference in",
                ))
            }
        }
    }

    /// The errors of the references the body returns (ADR 0118): for each
    /// `Return` the blocks reach, every site the return place may hold there
    /// that `refusal` refuses. One error per site and return, in the order of
    /// the spans of the borrows, then of the returns, one for two that have the
    /// same span, message and labels.
    fn returned_borrows(&self, held: &[Option<State>]) -> Vec<Diagnostic> {
        let Some(ret) = self.ref_index.first().copied().flatten() else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for &block in &self.blocks {
            if !matches!(self.body.blocks[block].terminator, Terminator::Return) {
                continue;
            }
            let Some(mut state) = held[block].clone() else {
                continue;
            };
            for stmt in &self.code[block] {
                self.apply(&mut state, stmt);
            }
            let returned = self.returned_at(block);
            for site in (0..self.sites.len()).filter(|&site| state[ret].contains(site)) {
                if let Some((message, help)) = self.refusal(&self.sites[site]) {
                    found.push((block, site, returned, message, help));
                }
            }
        }
        found.sort_by_key(|&(block, site, returned, ..)| {
            (key(self.sites[site].span), key(returned), block, site)
        });
        let mut seen = HashSet::new();
        let mut diags = Vec::new();
        for (_, site, returned, message, help) in found {
            let made = &self.sites[site];
            let labels = vec![
                (made.span, self.site_label(made)),
                (returned, "returned here".to_owned()),
            ];
            if !seen.insert((made.span, message.clone(), labels.clone())) {
                continue;
            }
            let mut diag = Diagnostic::error(RETURNED_BORROW, message);
            for (span, text) in labels {
                diag = diag.label(span, text);
            }
            diags.push(diag.help(help));
        }
        diags
    }

    /// The message of an access in conflict, and the label at the access.
    fn message(&self, fault: &Fault) -> (String, &'static str) {
        let name = self.access_name(fault.sym, fault.place);
        let holder = self.name(Place::local(fault.place.local));
        match fault.how {
            How::Use => (
                format!("cannot use {name} while it is borrowed as mutable"),
                "used here",
            ),
            How::RawConst => (
                format!("cannot take `&raw const` of {name} while it is borrowed as mutable"),
                "address taken here",
            ),
            How::Borrow => (
                format!("cannot borrow {name} while it is borrowed as mutable"),
                "borrowed here",
            ),
            How::Convert => (
                format!("cannot convert {holder} to `&` while it is borrowed as mutable"),
                "converted to `&` here",
            ),
            How::Assign => (
                format!("cannot assign to {name} while it is borrowed"),
                "assigned here",
            ),
            How::RawMut => (
                format!("cannot take `&raw mut` of {name} while it is borrowed"),
                "address taken here",
            ),
            How::Move => (
                format!("cannot move out of {name} while it is borrowed"),
                "moved here",
            ),
            How::End => (
                format!("cannot end {name} while it is borrowed"),
                "ended here",
            ),
            How::BorrowMut => (
                format!("cannot borrow {name} as mutable while it is borrowed"),
                "borrowed as mutable here",
            ),
            How::Lend => (
                format!("cannot lend {holder} to this call while it is borrowed"),
                "lent to this call here",
            ),
            How::ConvertSlice => (
                format!("cannot convert {holder} to a slice while it is borrowed as mutable"),
                "converted to a slice here",
            ),
            How::ConvertSliceMut => (
                format!("cannot convert {holder} to a mutable slice while it is borrowed"),
                "converted to a slice here",
            ),
            How::Sym => (
                format!("cannot pass {name} to `asm` as `sym` while it is borrowed"),
                "passed as `sym` here",
            ),
        }
    }

    /// The name an access has in messages: the static of a `sym`, else its
    /// place.
    fn access_name(&self, sym: Option<StaticRef>, place: Place) -> String {
        match sym {
            Some(s) => format!("`{}`", Root::Static(s).name().unwrap_or_default()),
            None => self.name(place),
        }
    }

    fn site_label(&self, site: &Site) -> String {
        let name = self.name(site.place);
        let holder = self.name(Place::local(site.place.local));
        match site.how {
            How::Lend => format!("{holder} is lent to this call"),
            How::Convert => format!("{holder} is converted to `&` here"),
            How::ConvertSlice | How::ConvertSliceMut => {
                format!("{holder} is converted to a slice here")
            }
            _ if site.how.mutable() => format!("{name} is borrowed as mutable here"),
            _ => format!("{name} is borrowed here"),
        }
    }

    /// The place as the source names it, in backquotes (`x`, `s.f`, `a[_]`,
    /// `*r`, `(*r).f`), or "this value" for one the compiler keeps.
    fn name(&self, place: Place) -> String {
        let (root, from) = self.root(place);
        let Some(base) = root.name().or_else(|| {
            (self.body.locals.get(place.local.0 as usize)).and_then(|d| d.name.clone())
        }) else {
            return "this value".to_owned();
        };
        let mut text = base;
        let paren = |text: String| {
            if text.starts_with('*') {
                format!("({text})")
            } else {
                text
            }
        };
        for (k, elem) in place.projection.iter().enumerate().skip(from) {
            let before = Place {
                local: place.local,
                projection: &place.projection[..k],
            };
            let ty = self.body.place_ty(before);
            text = match (elem, ty) {
                (PlaceElem::Deref, _) => format!("*{text}"),
                (PlaceElem::Field(index), Ty::Peripheral(p)) => {
                    format!(
                        "{}.{}",
                        paren(text),
                        p.def().registers[*index as usize].name
                    )
                }
                (
                    PlaceElem::Element(index, _) | PlaceElem::ConstElement(index, _),
                    Ty::Peripheral(p),
                ) => format!(
                    "{}.{}[_]",
                    paren(text),
                    p.def().registers[*index as usize].name
                ),
                (PlaceElem::Field(index), Ty::Struct(s)) => {
                    match s.def().fields().get(*index as usize) {
                        Some(field) => format!("{}.{}", paren(text), field.name),
                        None => format!("{}.{index}", paren(text)),
                    }
                }
                (PlaceElem::Field(index), _) => format!("{}.{index}", paren(text)),
                (PlaceElem::Payload { variant, index }, Ty::Enum(e)) => {
                    match e.def().variants().get(*variant as usize) {
                        Some(v) => match v.payload.get(*index as usize) {
                            Some(field) => format!("{}.{}.{}", paren(text), v.name, field.name),
                            None => format!("{}.{}.{index}", paren(text), v.name),
                        },
                        None => text,
                    }
                }
                (
                    PlaceElem::Index(_)
                    | PlaceElem::ConstIndex(_)
                    | PlaceElem::Element(..)
                    | PlaceElem::ConstElement(..)
                    | PlaceElem::Offset(_),
                    _,
                ) => format!("{}[_]", paren(text)),
                // All the elements of an array are the array, as a name tells:
                // the conversion of a `&buf` is a borrow of `buf` (ADR 0108).
                (PlaceElem::ConstSubslice(0, to), Ty::Array(_, len)) if *to == len => text,
                (PlaceElem::Subslice(..) | PlaceElem::ConstSubslice(..), _) => {
                    format!("{}[_.._]", paren(text))
                }
                (PlaceElem::Tag | PlaceElem::Payload { .. }, _) => text,
            };
        }
        format!("`{text}`")
    }
}

impl Stmt {
    fn new(span: Span) -> Stmt {
        Stmt {
            span,
            accesses: Vec::new(),
            def: None,
            call: false,
            args: Vec::new(),
        }
    }
}

/// The builders of the hand-built bodies of the tests below, which the tests of
/// `call_borrows` use too.
#[cfg(test)]
pub(super) use tests::{
    address, asm_sym, block, body, decl, deref, device_address, local, mut_ref, mutable,
    peripheral, raw, set, shared, span, static_, through,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mir::{
        AsmOperand, AsmOptions, AsmReg, BasicBlock, BasicBlockData, BodyId, Const, DataId, Field,
        IntTy, Layout, LocalDecl, PeripheralLayout, PeripheralTypeRef, Ref, Register, StaticId,
        StructRef,
    };
    use crate::span::SourceMap;

    pub(in crate::analysis) fn span(lo: usize) -> Span {
        let file = SourceMap::default().add("main.ers", "");
        Span::new(file, lo, lo + 1)
    }

    pub(in crate::analysis) fn u32_ty() -> Ty {
        Ty::Int(IntTy::U32)
    }

    fn reference(mutable: bool, referent: Ty) -> Ty {
        Ty::Ref(Ref {
            mutable,
            volatile: false,
            referent: Box::leak(Box::new(referent)),
        })
    }

    pub(in crate::analysis) fn mut_ref() -> Ty {
        reference(true, u32_ty())
    }

    pub(in crate::analysis) fn shared_ref() -> Ty {
        reference(false, u32_ty())
    }

    pub(in crate::analysis) fn raw() -> Ty {
        Ty::Ptr(crate::mir::Ptr {
            mutable: true,
            volatile: false,
            pointee: Box::leak(Box::new(u32_ty())),
        })
    }

    /// `struct Pair { a: u32, b: u32 }`.
    fn pair() -> Ty {
        let s = StructRef::new(
            "Pair".to_owned(),
            Layout { size: 8, align: 4 },
            false,
            false,
            false,
        );
        s.def().set_fields(vec![
            Field {
                name: "a".to_owned(),
                ty: u32_ty(),
                offset: 0,
            },
            Field {
                name: "b".to_owned(),
                ty: u32_ty(),
                offset: 4,
            },
        ]);
        Ty::Struct(s)
    }

    fn array() -> Ty {
        Ty::Array(Box::leak(Box::new(u32_ty())), 4)
    }

    pub(in crate::analysis) fn decl(ty: Ty, name: Option<&str>) -> LocalDecl {
        LocalDecl {
            ty,
            name: name.map(str::to_owned),
            constant: None,
        }
    }

    pub(in crate::analysis) fn local(n: u32) -> Place {
        Place::local(Local(n))
    }

    pub(in crate::analysis) fn projected(n: u32, projection: &[PlaceElem]) -> Place {
        Place {
            local: Local(n),
            projection: Box::leak(projection.to_vec().into_boxed_slice()),
        }
    }

    /// `*_n`.
    pub(in crate::analysis) fn deref(n: u32) -> Place {
        projected(n, &[PlaceElem::Deref])
    }

    /// `_n.field`.
    pub(in crate::analysis) fn field(n: u32, index: u32) -> Place {
        projected(n, &[PlaceElem::Field(index)])
    }

    /// `(*_n).index`.
    pub(in crate::analysis) fn through(n: u32, index: u32) -> Place {
        projected(n, &[PlaceElem::Deref, PlaceElem::Field(index)])
    }

    /// `_n[index]`.
    fn element(n: u32, index: u64) -> Place {
        projected(n, &[PlaceElem::ConstIndex(index)])
    }

    fn ref_(dest: u32, mutable: bool, place: Place) -> Statement {
        Statement::Assign(local(dest), Rvalue::Ref { mutable, place })
    }

    /// `_dest = &place`.
    pub(in crate::analysis) fn shared(dest: u32, place: Place) -> Statement {
        ref_(dest, false, place)
    }

    /// `_dest = &mut place`.
    pub(in crate::analysis) fn mutable(dest: u32, place: Place) -> Statement {
        ref_(dest, true, place)
    }

    fn one() -> Operand {
        Operand::Const(Const::Int(1, IntTy::U32))
    }

    /// `place = const 1`.
    pub(in crate::analysis) fn set(place: Place) -> Statement {
        Statement::Assign(place, Rvalue::Use(one()))
    }

    /// `_dest = copy place`.
    pub(in crate::analysis) fn read(dest: u32, place: Place) -> Statement {
        Statement::Assign(local(dest), Rvalue::Use(Operand::Copy(place)))
    }

    /// `_dest = copy _from` or `move _from`.
    fn copy(dest: u32, from: u32) -> Statement {
        read(dest, local(from))
    }

    fn take(dest: u32, from: u32, at: usize) -> Statement {
        Statement::Assign(
            local(dest),
            Rvalue::Use(Operand::Move(local(from), span(at))),
        )
    }

    /// `call f(args)` with the destination, if any.
    fn call(dest: Option<Place>, args: Vec<Operand>) -> Statement {
        Statement::Call {
            dest,
            callee: BodyId(0),
            args,
        }
    }

    fn mv(n: u32) -> Operand {
        Operand::Move(local(n), span(900))
    }

    fn cp(place: Place) -> Operand {
        Operand::Copy(place)
    }

    /// Statements at `start`, `start + 1`, ...; the terminator at `start + 50`.
    pub(in crate::analysis) fn block_at(
        start: usize,
        statements: Vec<Statement>,
        terminator: Terminator,
    ) -> BasicBlockData {
        BasicBlockData {
            spans: (0..statements.len()).map(|i| span(start + i)).collect(),
            statements,
            terminator,
            terminator_span: span(start + 50),
        }
    }

    pub(in crate::analysis) fn block(
        statements: Vec<Statement>,
        terminator: Terminator,
    ) -> BasicBlockData {
        block_at(100, statements, terminator)
    }

    fn goto(block: u32) -> Terminator {
        Terminator::Goto(BasicBlock(block))
    }

    fn branch(then: u32, else_: u32) -> Terminator {
        Terminator::If {
            cond: Operand::Const(Const::Bool(true)),
            then: BasicBlock(then),
            else_: BasicBlock(else_),
        }
    }

    pub(in crate::analysis) fn body(locals: Vec<LocalDecl>, blocks: Vec<BasicBlockData>) -> Body {
        let mut all = vec![decl(Ty::Unit, None)];
        all.extend(locals);
        Body {
            name: "f".to_owned(),
            span: span(0),
            comptime: false,
            ret: Ty::Unit,
            param_count: 0,
            locals: all,
            blocks,
            runtime: false,
            external: false,
            naked: false,
            align: None,
            stack: None,
        }
    }

    /// `_1: u32` named `x`, `_2: &mut u32` named `r`, `_3: &mut u32` named `s`,
    /// `_4: u32` and `_5: u32` unnamed.
    fn plain(blocks: Vec<BasicBlockData>) -> Body {
        body(
            vec![
                decl(u32_ty(), Some("x")),
                decl(mut_ref(), Some("r")),
                decl(mut_ref(), Some("s")),
                decl(u32_ty(), None),
                decl(u32_ty(), None),
            ],
            blocks,
        )
    }

    /// The errors of `body`, each as its message and its labels' texts.
    fn errors_of(body: &Body) -> Vec<(String, Vec<String>)> {
        let mut diags = Diagnostics::default();
        let passed = check(body, &mut diags);
        let list = diags.into_vec();
        assert_eq!(passed, list.is_empty());
        list.into_iter()
            .map(|diag| {
                assert_eq!(diag.code, BORROW_CONFLICT);
                let labels = diag.labels.iter().map(|l| l.message.clone()).collect();
                (diag.message, labels)
            })
            .collect()
    }

    fn accepted(body: &Body) {
        let errors = errors_of(body);
        assert!(errors.is_empty(), "{errors:?}");
    }

    fn only(body: &Body) -> (String, Vec<String>) {
        let mut errors = errors_of(body);
        assert_eq!(errors.len(), 1, "{errors:?}");
        errors.remove(0)
    }

    #[test]
    fn a_write_while_a_shared_borrow_is_used_later_is_an_error_and_after_its_last_use_is_not() {
        // _3 = &x; x = 1; _4 = copy *_3; with `_3: &u32`.
        let held = body(
            vec![
                decl(u32_ty(), Some("x")),
                decl(shared_ref(), Some("q")),
                decl(u32_ty(), None),
            ],
            vec![block(
                vec![shared(2, local(1)), set(local(1)), read(3, deref(2))],
                Terminator::Return,
            )],
        );
        let (message, labels) = only(&held);
        assert_eq!(message, "cannot assign to `x` while it is borrowed");
        assert_eq!(
            labels,
            [
                "assigned here",
                "`x` is borrowed here",
                "the borrow is used later here"
            ]
        );
        let released = body(
            vec![
                decl(u32_ty(), Some("x")),
                decl(shared_ref(), Some("q")),
                decl(u32_ty(), None),
            ],
            vec![block(
                vec![shared(2, local(1)), read(3, deref(2)), set(local(1))],
                Terminator::Return,
            )],
        );
        accepted(&released);
    }

    #[test]
    fn the_borrow_ends_at_the_last_use_of_what_holds_it() {
        // `let r = &mut x; *r = 1; x = 2;` and its inverse.
        let ends = plain(vec![block(
            vec![mutable(2, local(1)), set(deref(2)), set(local(1))],
            Terminator::Return,
        )]);
        accepted(&ends);
        let lasts = plain(vec![block(
            vec![mutable(2, local(1)), set(local(1)), set(deref(2))],
            Terminator::Return,
        )]);
        let (message, labels) = only(&lasts);
        assert_eq!(message, "cannot assign to `x` while it is borrowed");
        assert_eq!(labels[1], "`x` is borrowed as mutable here");
    }

    #[test]
    fn two_mutable_borrows_held_together_are_an_error() {
        let both = plain(vec![block(
            vec![
                mutable(2, local(1)),
                mutable(3, local(1)),
                set(deref(2)),
                set(deref(3)),
            ],
            Terminator::Return,
        )]);
        let (message, labels) = only(&both);
        assert_eq!(message, "cannot borrow `x` as mutable while it is borrowed");
        assert_eq!(
            labels,
            [
                "borrowed as mutable here",
                "`x` is borrowed as mutable here",
                "the borrow is used later here"
            ]
        );
        // The first is not used after the second is made: accepted.
        let one_at_a_time = plain(vec![block(
            vec![
                mutable(2, local(1)),
                set(deref(2)),
                mutable(3, local(1)),
                set(deref(3)),
            ],
            Terminator::Return,
        )]);
        accepted(&one_at_a_time);
    }

    #[test]
    fn a_read_during_a_mutable_borrow_is_an_error_and_through_it_is_not() {
        let direct = plain(vec![block(
            vec![mutable(2, local(1)), copy(4, 1), set(deref(2))],
            Terminator::Return,
        )]);
        let (message, labels) = only(&direct);
        assert_eq!(message, "cannot use `x` while it is borrowed as mutable");
        assert_eq!(labels[0], "used here");
        let through = plain(vec![block(
            vec![mutable(2, local(1)), read(4, deref(2)), set(deref(2))],
            Terminator::Return,
        )]);
        accepted(&through);
        // A shared borrow of the place conflicts as a read does.
        let borrowed = body(
            vec![
                decl(u32_ty(), Some("x")),
                decl(mut_ref(), Some("r")),
                decl(shared_ref(), Some("q")),
            ],
            vec![block(
                vec![mutable(2, local(1)), shared(3, local(1)), set(deref(2))],
                Terminator::Return,
            )],
        );
        let (message, _) = only(&borrowed);
        assert_eq!(message, "cannot borrow `x` while it is borrowed as mutable");
    }

    #[test]
    fn a_shared_borrow_is_compatible_with_reads_and_other_shared_borrows() {
        let body = body(
            vec![
                decl(u32_ty(), Some("x")),
                decl(shared_ref(), Some("a")),
                decl(shared_ref(), Some("b")),
                decl(u32_ty(), None),
                decl(u32_ty(), None),
            ],
            vec![block(
                vec![
                    shared(2, local(1)),
                    shared(3, local(1)),
                    copy(4, 1),
                    read(5, deref(2)),
                    read(5, deref(3)),
                ],
                Terminator::Return,
            )],
        );
        accepted(&body);
    }

    #[test]
    fn different_fields_do_not_overlap_but_elements_and_a_field_and_its_struct_do() {
        let fields = body(
            vec![
                decl(pair(), Some("s")),
                decl(mut_ref(), Some("a")),
                decl(shared_ref(), Some("b")),
                decl(u32_ty(), None),
            ],
            vec![block(
                vec![
                    mutable(2, field(1, 0)),
                    shared(3, field(1, 1)),
                    set(deref(2)),
                    read(4, deref(3)),
                ],
                Terminator::Return,
            )],
        );
        accepted(&fields);
        // The same field twice overlaps.
        let same = body(
            vec![
                decl(pair(), Some("s")),
                decl(mut_ref(), Some("a")),
                decl(shared_ref(), Some("b")),
                decl(u32_ty(), None),
            ],
            vec![block(
                vec![
                    mutable(2, field(1, 0)),
                    shared(3, field(1, 0)),
                    set(deref(2)),
                    read(4, deref(3)),
                ],
                Terminator::Return,
            )],
        );
        let (message, _) = only(&same);
        assert_eq!(
            message,
            "cannot borrow `s.a` while it is borrowed as mutable"
        );
        // Two elements of an array overlap whatever their indexes.
        let elements = body(
            vec![
                decl(array(), Some("a")),
                decl(mut_ref(), Some("p")),
                decl(shared_ref(), Some("q")),
                decl(u32_ty(), None),
            ],
            vec![block(
                vec![
                    mutable(2, element(1, 0)),
                    shared(3, element(1, 1)),
                    set(deref(2)),
                    read(4, deref(3)),
                ],
                Terminator::Return,
            )],
        );
        let (message, _) = only(&elements);
        assert_eq!(
            message,
            "cannot borrow `a[_]` while it is borrowed as mutable"
        );
        // A field and the struct it is in.
        let whole = body(
            vec![
                decl(pair(), Some("s")),
                decl(mut_ref(), Some("a")),
                decl(reference(false, pair()), Some("b")),
                decl(u32_ty(), None),
            ],
            vec![block(
                vec![
                    mutable(2, field(1, 0)),
                    shared(3, local(1)),
                    set(deref(2)),
                    read(4, through(3, 1)),
                ],
                Terminator::Return,
            )],
        );
        let (message, _) = only(&whole);
        assert_eq!(message, "cannot borrow `s` while it is borrowed as mutable");
    }

    #[test]
    fn a_reborrow_keeps_what_its_base_holds_in_use() {
        // r = &mut x; q = &mut *r; x = 1; *q = 2: the write of x conflicts with
        // the borrow of x that q reaches through r, though r is dead.
        let reborrow = plain(vec![block(
            vec![
                mutable(2, local(1)),
                mutable(3, deref(2)),
                set(local(1)),
                set(deref(3)),
            ],
            Terminator::Return,
        )]);
        let (message, labels) = only(&reborrow);
        assert_eq!(message, "cannot assign to `x` while it is borrowed");
        assert_eq!(labels[1], "`x` is borrowed as mutable here");
        // The reborrow itself is in conflict with a use of its base.
        let base = plain(vec![block(
            vec![
                mutable(2, local(1)),
                mutable(3, deref(2)),
                set(deref(2)),
                set(deref(3)),
            ],
            Terminator::Return,
        )]);
        let (message, labels) = only(&base);
        assert_eq!(message, "cannot assign to `*r` while it is borrowed");
        assert_eq!(labels[1], "`*r` is borrowed as mutable here");
        // Once the reborrow is dead, the base is usable again.
        let after = plain(vec![block(
            vec![
                mutable(2, local(1)),
                mutable(3, deref(2)),
                set(deref(3)),
                set(deref(2)),
            ],
            Terminator::Return,
        )]);
        accepted(&after);
    }

    #[test]
    fn a_borrow_held_by_one_of_two_locals_at_a_join_is_in_use() {
        // bb0: a = &x; b = &y; if -> bb1, bb2; bb1: c = a; bb2: c = b;
        // bb3: x = 1; y = 2; _ = *c.
        let locals = vec![
            decl(u32_ty(), Some("x")),
            decl(u32_ty(), Some("y")),
            decl(shared_ref(), Some("a")),
            decl(shared_ref(), Some("b")),
            decl(shared_ref(), Some("c")),
            decl(u32_ty(), None),
        ];
        let join = body(
            locals,
            vec![
                block(vec![shared(3, local(1)), shared(4, local(2))], branch(1, 2)),
                block_at(200, vec![copy(5, 3)], goto(3)),
                block_at(300, vec![copy(5, 4)], goto(3)),
                block_at(
                    400,
                    vec![set(local(1)), set(local(2)), read(6, deref(5))],
                    Terminator::Return,
                ),
            ],
        );
        let errors = errors_of(&join);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert_eq!(errors[0].0, "cannot assign to `x` while it is borrowed");
        assert_eq!(errors[1].0, "cannot assign to `y` while it is borrowed");
    }

    #[test]
    fn a_use_only_round_a_loop_keeps_the_borrow_in_use_and_is_told_so() {
        // bb0: r = &mut x; bb1: *r = 1; bb2: x = 2; if -> bb1, bb3.
        let looped = plain(vec![
            block(vec![mutable(2, local(1))], goto(1)),
            block_at(200, vec![set(deref(2))], goto(2)),
            block_at(300, vec![set(local(1))], branch(1, 3)),
            block_at(400, vec![], Terminator::Return),
        ]);
        let (message, labels) = only(&looped);
        assert_eq!(message, "cannot assign to `x` while it is borrowed");
        assert_eq!(
            labels,
            [
                "assigned here",
                "`x` is borrowed as mutable here",
                "the borrow is used in the next iteration of the loop"
            ]
        );
        // Without the back edge nothing is used after the write.
        let straight = plain(vec![
            block(vec![mutable(2, local(1))], goto(1)),
            block_at(200, vec![set(deref(2))], goto(2)),
            block_at(300, vec![set(local(1))], Terminator::Return),
        ]);
        accepted(&straight);
    }

    #[test]
    fn a_borrow_through_a_raw_pointer_gives_no_site_and_an_access_to_one_conflicts_with_none() {
        // p: *mut u32; r = &mut x; q = &mut *p; *p = 1; *r = 2.
        let raw_borrow = body(
            vec![
                decl(u32_ty(), Some("x")),
                decl(mut_ref(), Some("r")),
                decl(raw(), Some("p")),
                decl(mut_ref(), Some("q")),
            ],
            vec![block(
                vec![
                    mutable(2, local(1)),
                    mutable(4, deref(3)),
                    set(deref(3)),
                    set(deref(2)),
                    set(deref(4)),
                ],
                Terminator::Return,
            )],
        );
        accepted(&raw_borrow);
        let flow = Flow::of(&raw_borrow);
        assert_eq!(flow.sites.len(), 1);
        // The reference made of a raw place holds nothing: x is free while q
        // lives.
        let free = body(
            vec![
                decl(u32_ty(), Some("x")),
                decl(raw(), Some("p")),
                decl(mut_ref(), Some("q")),
            ],
            vec![block(
                vec![mutable(3, deref(2)), set(local(1)), set(deref(3))],
                Terminator::Return,
            )],
        );
        assert!(Flow::of(&free).sites.is_empty());
        accepted(&free);
    }

    #[test]
    fn a_calls_arguments_are_in_use_during_the_call_and_not_at_its_result_write() {
        // f(&mut x, x): the second argument is read while the first is held.
        let during = plain(vec![block(
            vec![mutable(2, local(1)), call(None, vec![mv(2), cp(local(1))])],
            Terminator::Return,
        )]);
        let (message, labels) = only(&during);
        assert_eq!(message, "cannot use `x` while it is borrowed as mutable");
        assert_eq!(
            labels,
            [
                "used here",
                "`x` is borrowed as mutable here",
                "the borrow is used later here"
            ]
        );
        // f(x, &mut x): the read comes first.
        let first = plain(vec![block(
            vec![
                copy(4, 1),
                mutable(2, local(1)),
                call(None, vec![cp(local(4)), mv(2)]),
            ],
            Terminator::Return,
        )]);
        accepted(&first);
        // x = f(&x): the result is written after the callee returns.
        let result = body(
            vec![decl(u32_ty(), Some("x")), decl(shared_ref(), None)],
            vec![block(
                vec![shared(2, local(1)), call(Some(local(1)), vec![mv(2)])],
                Terminator::Return,
            )],
        );
        accepted(&result);
        // f(&x, &mut x) is rejected where the second borrow is made.
        let twice = body(
            vec![
                decl(u32_ty(), Some("x")),
                decl(shared_ref(), None),
                decl(mut_ref(), None),
            ],
            vec![block(
                vec![
                    shared(2, local(1)),
                    mutable(3, local(1)),
                    call(None, vec![mv(2), mv(3)]),
                ],
                Terminator::Return,
            )],
        );
        let (message, labels) = only(&twice);
        assert_eq!(message, "cannot borrow `x` as mutable while it is borrowed");
        assert_eq!(labels[1], "`x` is borrowed here");
    }

    #[test]
    fn an_operand_read_after_the_last_use_of_a_borrow_within_one_statement_is_accepted() {
        // _4 = Add(copy *r, copy x) with r = &mut x: the read of x comes after
        // the last use of r.
        let after = plain(vec![block(
            vec![
                mutable(2, local(1)),
                Statement::Assign(
                    local(4),
                    Rvalue::Binary(crate::mir::BinOp::Add, cp(deref(2)), cp(local(1))),
                ),
            ],
            Terminator::Return,
        )]);
        accepted(&after);
        let before = plain(vec![block(
            vec![
                mutable(2, local(1)),
                Statement::Assign(
                    local(4),
                    Rvalue::Binary(crate::mir::BinOp::Add, cp(local(1)), cp(deref(2))),
                ),
            ],
            Terminator::Return,
        )]);
        let (message, labels) = only(&before);
        assert_eq!(message, "cannot use `x` while it is borrowed as mutable");
        assert_eq!(labels[2], "the borrow is used later here");
    }

    #[test]
    fn a_move_and_an_end_conflict_with_a_shared_borrow() {
        let moved = body(
            vec![
                decl(pair(), Some("s")),
                decl(reference(false, pair()), Some("q")),
                decl(pair(), None),
                decl(u32_ty(), None),
            ],
            vec![block(
                vec![shared(2, local(1)), take(3, 1, 10), read(4, through(2, 0))],
                Terminator::Return,
            )],
        );
        let (message, labels) = only(&moved);
        assert_eq!(message, "cannot move out of `s` while it is borrowed");
        assert_eq!(labels[0], "moved here");
        let ended = body(
            vec![
                decl(pair(), Some("s")),
                decl(reference(false, pair()), Some("q")),
                decl(u32_ty(), None),
            ],
            vec![block(
                vec![
                    shared(2, local(1)),
                    Statement::End(local(1), span(20)),
                    read(3, through(2, 0)),
                ],
                Terminator::Return,
            )],
        );
        let (message, _) = only(&ended);
        assert_eq!(message, "cannot end `s` while it is borrowed");
    }

    #[test]
    fn a_raw_address_and_an_asm_output_are_accesses() {
        // `&raw mut x` is a write, `&raw const x` a read.
        let raw_mut = body(
            vec![
                decl(u32_ty(), Some("x")),
                decl(shared_ref(), Some("q")),
                decl(raw(), None),
                decl(u32_ty(), None),
            ],
            vec![block(
                vec![
                    shared(2, local(1)),
                    Statement::Assign(
                        local(3),
                        Rvalue::AddressOf {
                            mutable: true,
                            place: local(1),
                        },
                    ),
                    read(4, deref(2)),
                ],
                Terminator::Return,
            )],
        );
        let (message, _) = only(&raw_mut);
        assert_eq!(
            message,
            "cannot take `&raw mut` of `x` while it is borrowed"
        );
        let raw_const = body(
            vec![
                decl(u32_ty(), Some("x")),
                decl(shared_ref(), Some("q")),
                decl(raw(), None),
                decl(u32_ty(), None),
            ],
            vec![block(
                vec![
                    shared(2, local(1)),
                    Statement::Assign(
                        local(3),
                        Rvalue::AddressOf {
                            mutable: false,
                            place: local(1),
                        },
                    ),
                    read(4, deref(2)),
                ],
                Terminator::Return,
            )],
        );
        accepted(&raw_const);
    }

    #[test]
    fn a_lent_argument_and_a_conversion_are_told_as_such() {
        // twice(r, r): `_3 = &mut *r; _4 = &mut *r; call f(move _3, move _4)`.
        let lent = body(
            vec![
                decl(mut_ref(), Some("r")),
                decl(mut_ref(), None),
                decl(mut_ref(), None),
            ],
            vec![block(
                vec![
                    mutable(2, deref(1)),
                    mutable(3, deref(1)),
                    call(None, vec![mv(2), mv(3)]),
                ],
                Terminator::Return,
            )],
        );
        let (message, labels) = only(&lent);
        assert_eq!(message, "cannot lend `r` to this call while it is borrowed");
        assert_eq!(
            labels,
            [
                "lent to this call here",
                "`r` is lent to this call",
                "the borrow is used later here"
            ]
        );
        // A converted `&` in use while the `&mut` is lent.
        let converted = body(
            vec![
                decl(mut_ref(), Some("r")),
                decl(shared_ref(), None),
                decl(mut_ref(), None),
            ],
            vec![block(
                vec![
                    mutable(3, deref(1)),
                    shared(2, deref(1)),
                    call(None, vec![cp(local(2)), mv(3)]),
                ],
                Terminator::Return,
            )],
        );
        let (message, labels) = only(&converted);
        assert_eq!(
            message,
            "cannot convert `r` to `&` while it is borrowed as mutable"
        );
        assert_eq!(labels[0], "converted to `&` here");
        assert_eq!(labels[1], "`r` is lent to this call");
        // An explicit borrow whose reference is not a call's argument is told
        // by its place.
        let explicit = body(
            vec![
                decl(mut_ref(), Some("r")),
                decl(mut_ref(), Some("a")),
                decl(mut_ref(), Some("b")),
            ],
            vec![block(
                vec![
                    mutable(2, deref(1)),
                    mutable(3, deref(1)),
                    set(deref(2)),
                    set(deref(3)),
                ],
                Terminator::Return,
            )],
        );
        let (message, labels) = only(&explicit);
        assert_eq!(
            message,
            "cannot borrow `*r` as mutable while it is borrowed"
        );
        assert_eq!(labels[1], "`*r` is borrowed as mutable here");
    }

    #[test]
    fn a_place_the_compiler_keeps_is_this_value() {
        let temporary = body(
            vec![
                decl(u32_ty(), None),
                decl(shared_ref(), None),
                decl(u32_ty(), None),
            ],
            vec![block(
                vec![shared(2, local(1)), set(local(1)), read(3, deref(2))],
                Terminator::Return,
            )],
        );
        let (message, labels) = only(&temporary);
        assert_eq!(message, "cannot assign to this value while it is borrowed");
        assert_eq!(labels[1], "this value is borrowed here");
    }

    #[test]
    fn a_field_of_a_place_through_a_reference_is_named_with_parentheses() {
        let through = body(
            vec![
                decl(reference(true, pair()), Some("p")),
                decl(mut_ref(), Some("a")),
                decl(shared_ref(), Some("b")),
                decl(u32_ty(), None),
            ],
            vec![block(
                vec![
                    mutable(2, projected(1, &[PlaceElem::Deref, PlaceElem::Field(0)])),
                    shared(3, projected(1, &[PlaceElem::Deref, PlaceElem::Field(0)])),
                    set(deref(2)),
                    read(4, deref(3)),
                ],
                Terminator::Return,
            )],
        );
        let (message, _) = only(&through);
        assert_eq!(
            message,
            "cannot borrow `(*p).a` while it is borrowed as mutable"
        );
    }

    #[test]
    fn two_accesses_with_the_same_span_message_and_labels_are_one_error() {
        // Two blocks that have the same spans, as the copies of a statement
        // do, report once.
        let join = plain(vec![
            block(vec![mutable(2, local(1))], branch(1, 2)),
            block_at(200, vec![set(local(1))], goto(3)),
            block_at(200, vec![set(local(1))], goto(3)),
            block_at(400, vec![set(deref(2))], Terminator::Return),
        ]);
        let errors = errors_of(&join);
        assert_eq!(errors.len(), 1, "{errors:?}");
    }

    #[test]
    fn a_body_without_a_borrow_does_no_work() {
        let none = plain(vec![block(
            vec![set(local(1)), copy(4, 1)],
            Terminator::Return,
        )]);
        assert!(Flow::of(&none).sites.is_empty());
        let mut diags = Diagnostics::default();
        assert!(check(&none, &mut diags));
        assert!(diags.is_empty());
    }

    #[test]
    fn a_block_nothing_reaches_makes_no_site() {
        let unreachable_block = plain(vec![
            block(vec![set(local(1))], Terminator::Return),
            block(
                vec![mutable(2, local(1)), set(local(1)), set(deref(2))],
                Terminator::Return,
            ),
        ]);
        assert!(Flow::of(&unreachable_block).sites.is_empty());
        accepted(&unreachable_block);
    }

    #[test]
    fn paths_that_do_not_return_use_nothing_after_them() {
        // r = &mut x; if -> bb1, bb2; bb1: x = 1; panic; bb2: *r = 2.
        let panics = plain(vec![
            block(vec![mutable(2, local(1))], branch(1, 2)),
            block_at(
                200,
                vec![set(local(1))],
                Terminator::Panic(PanicCause::DivisionByZero, None),
            ),
            block_at(300, vec![set(deref(2))], Terminator::Return),
        ]);
        accepted(&panics);
    }

    /// The labels of the only error of `body`, as their texts and where each
    /// starts.
    fn label_starts(body: &Body) -> Vec<(String, u32)> {
        let mut diags = Diagnostics::default();
        check(body, &mut diags);
        let list = diags.into_vec();
        assert_eq!(list.len(), 1, "{list:?}");
        (list[0].labels.iter())
            .map(|label| (label.message.clone(), label.span.lo))
            .collect()
    }

    #[test]
    fn a_later_use_ahead_of_the_access_beats_one_reached_round_a_loop() {
        // bb1 is a loop: `*r = 1` at 200 is before the write of x at 201 and
        // reached only through the back edge, `*r = 3` at 202 is after it.
        let looped = plain(vec![
            block(vec![mutable(2, local(1))], goto(1)),
            block_at(
                200,
                vec![set(deref(2)), set(local(1)), set(deref(2))],
                branch(1, 2),
            ),
            block_at(300, vec![], Terminator::Return),
        ]);
        let labels = label_starts(&looped);
        assert_eq!(labels[0], ("assigned here".to_owned(), 201));
        assert_eq!(labels[2], ("the borrow is used later here".to_owned(), 202));
        assert_eq!(labels.len(), 3);
    }

    #[test]
    fn the_later_use_is_the_first_of_several_ahead() {
        // x = 2; *r = 1; *r = 3: the use that is named is `*r = 1`.
        let several = plain(vec![block_at(
            100,
            vec![
                mutable(2, local(1)),
                set(local(1)),
                set(deref(2)),
                set(deref(2)),
            ],
            Terminator::Return,
        )]);
        let labels = label_starts(&several);
        assert_eq!(labels[2], ("the borrow is used later here".to_owned(), 102));
        assert_eq!(labels.len(), 3);
    }

    #[test]
    fn the_fixed_points_are_the_same_whatever_order_the_blocks_are_visited_in() {
        // A loop with an exit and a join: the borrow of bb0 reaches bb1 and
        // the blocks after it, and bb2's use keeps it live round the loop.
        let looped = plain(vec![
            block(vec![mutable(2, local(1))], goto(1)),
            block_at(200, vec![], branch(2, 3)),
            block_at(300, vec![set(deref(2)), take(3, 2, 10)], goto(1)),
            block_at(400, vec![], branch(4, 5)),
            block_at(500, vec![copy(4, 1)], goto(5)),
            block_at(600, vec![], Terminator::Return),
        ]);
        let flow = Flow::of(&looped);
        let forward = flow.solve_held(&[0, 1, 2, 3, 4, 5]);
        let backward = flow.solve_live(&[5, 4, 3, 2, 1, 0]);
        for order in [
            [5, 4, 3, 2, 1, 0],
            [2, 4, 0, 5, 3, 1],
            [3, 1, 5, 0, 2, 4],
            [1, 1, 2, 2, 0, 0],
        ] {
            // Whatever the order, every block is visited at least once.
            let mut order = order.to_vec();
            order.extend(0..6);
            assert_eq!(flow.solve_held(&order), forward, "order {order:?}");
            assert_eq!(flow.solve_live(&order), backward, "order {order:?}");
        }
        for block in [1, 2, 3, 4, 5] {
            assert!(forward[block].as_ref().unwrap()[0].contains(0), "bb{block}");
        }
        assert!(!forward[0].as_ref().unwrap()[0].contains(0));
        // `r` is live at the start of bb1 and bb2 only.
        assert!(backward[1].contains(0) && backward[2].contains(0));
        assert!(!backward[3].contains(0) && !backward[0].contains(0));
    }

    /// `static mut name: u32` (or `static`), numbered `id`.
    pub(in crate::analysis) fn static_(id: u32, name: &str, mutable: bool) -> StaticRef {
        StaticRef::new(StaticId(id), name.to_owned(), u32_ty(), mutable, false)
    }

    /// `_n = const static s`, the temporary of rule R4 that holds its address.
    pub(in crate::analysis) fn address(n: u32, s: StaticRef) -> Statement {
        Statement::Assign(local(n), Rvalue::Use(Operand::Const(Const::Static(s))))
    }

    /// A peripheral type with two registers `ctrl` and `data`, 8 bytes long.
    pub(in crate::analysis) fn device() -> PeripheralTypeRef {
        let register = |name: &str| Register {
            name: name.to_owned(),
            ty: u32_ty(),
            group: None,
        };
        let p = PeripheralTypeRef::new(
            "Device".to_owned(),
            vec![register("ctrl"), register("data")],
        );
        p.def().set_layout(PeripheralLayout {
            offsets: vec![0, 4],
            arrays: vec![None, None],
            extent: 8,
            align: 4,
        });
        p
    }

    pub(in crate::analysis) fn peripheral(name: &str, at: u64) -> PeripheralRef {
        PeripheralRef::new(name.to_owned(), at, device())
    }

    /// `_n = const peripheral p`, the temporary that holds its address.
    pub(in crate::analysis) fn device_address(n: u32, p: PeripheralRef) -> Statement {
        Statement::Assign(local(n), Rvalue::Use(Operand::Const(Const::Peripheral(p))))
    }

    /// A pointer to `pointee`, `*mut`.
    pub(in crate::analysis) fn pointer_to(pointee: Ty) -> Ty {
        Ty::Ptr(crate::mir::Ptr {
            mutable: true,
            volatile: false,
            pointee: Box::leak(Box::new(pointee)),
        })
    }

    #[test]
    fn a_static_is_a_root_and_a_write_of_it_while_it_is_borrowed_is_a_conflict() {
        // r = &mut m.COUNT; m.COUNT = 1; *r = 2, with an address temporary
        // for each place the static is named in.
        let count = static_(0, "m.COUNT", true);
        let held = body(
            vec![
                decl(raw(), None),
                decl(mut_ref(), Some("r")),
                decl(raw(), None),
            ],
            vec![block(
                vec![
                    address(1, count),
                    mutable(2, deref(1)),
                    address(3, count),
                    set(deref(3)),
                    set(deref(2)),
                ],
                Terminator::Return,
            )],
        );
        let (message, labels) = only(&held);
        assert_eq!(message, "cannot assign to `m::COUNT` while it is borrowed");
        assert_eq!(
            labels,
            [
                "assigned here",
                "`m::COUNT` is borrowed as mutable here",
                "the borrow is used later here"
            ]
        );
        assert_eq!(Flow::of(&held).sites.len(), 1);
        // After the last use of the reference, and another static, are free.
        let ends = body(
            vec![
                decl(raw(), None),
                decl(mut_ref(), Some("r")),
                decl(raw(), None),
            ],
            vec![block(
                vec![
                    address(1, count),
                    mutable(2, deref(1)),
                    set(deref(2)),
                    address(3, count),
                    set(deref(3)),
                ],
                Terminator::Return,
            )],
        );
        accepted(&ends);
        let other = static_(1, "OTHER", true);
        let apart = body(
            vec![
                decl(raw(), None),
                decl(mut_ref(), Some("r")),
                decl(raw(), None),
            ],
            vec![block(
                vec![
                    address(1, count),
                    mutable(2, deref(1)),
                    address(3, other),
                    set(deref(3)),
                    set(deref(2)),
                ],
                Terminator::Return,
            )],
        );
        accepted(&apart);
        // A field of a static is a path below it: `P.a` and `P.b` are apart,
        // `P` and `P.a` are not.
        let record = StaticRef::new(StaticId(2), "P".to_owned(), pair(), true, false);
        let below = |first: &[PlaceElem], second: &[PlaceElem]| {
            body(
                vec![
                    decl(pointer_to(pair()), None),
                    decl(mut_ref(), Some("r")),
                    decl(pointer_to(pair()), None),
                ],
                vec![block(
                    vec![
                        address(1, record),
                        mutable(2, projected(1, first)),
                        address(3, record),
                        set(projected(3, second)),
                        set(deref(2)),
                    ],
                    Terminator::Return,
                )],
            )
        };
        let a = [PlaceElem::Deref, PlaceElem::Field(0)];
        let b = [PlaceElem::Deref, PlaceElem::Field(1)];
        accepted(&below(&a, &b));
        let (message, _) = only(&below(&a, &[PlaceElem::Deref]));
        assert_eq!(message, "cannot assign to `P` while it is borrowed");
        let (message, _) = only(&below(&[PlaceElem::Deref], &a));
        assert_eq!(message, "cannot assign to `P.a` while it is borrowed");
    }

    #[test]
    fn two_registers_of_one_peripheral_overlap_below_a_deref_too() {
        let uart = peripheral("main.UART0", 0x1000);
        // r = &mut UART0.ctrl; s = &mut UART0.data; *r = 1; *s = 1.
        let at_the_peripheral = body(
            vec![
                decl(uart.def().address_ty(), None),
                decl(mut_ref(), Some("r")),
                decl(uart.def().address_ty(), None),
                decl(mut_ref(), Some("s")),
            ],
            vec![block(
                vec![
                    device_address(1, uart),
                    mutable(2, through(1, 0)),
                    device_address(3, uart),
                    mutable(4, through(3, 1)),
                    set(deref(2)),
                    set(deref(4)),
                ],
                Terminator::Return,
            )],
        );
        let (message, labels) = only(&at_the_peripheral);
        assert_eq!(
            message,
            "cannot borrow `main::UART0.data` as mutable while it is borrowed"
        );
        assert_eq!(
            labels,
            [
                "borrowed as mutable here",
                "`main::UART0.ctrl` is borrowed as mutable here",
                "the borrow is used later here"
            ]
        );
        // Through `u: &mut Device`: `(*u).ctrl` and `(*u).data` are one place.
        let device_ref = reference(true, Ty::Peripheral(uart.def().ty));
        let through_a_reference = body(
            vec![
                decl(device_ref, Some("u")),
                decl(mut_ref(), Some("r")),
                decl(mut_ref(), Some("s")),
            ],
            vec![block(
                vec![mutable(2, through(1, 0)), set(through(1, 1)), set(deref(2))],
                Terminator::Return,
            )],
        );
        let (message, labels) = only(&through_a_reference);
        assert_eq!(message, "cannot assign to `(*u).data` while it is borrowed");
        assert_eq!(labels[1], "`(*u).ctrl` is borrowed as mutable here");
        // The element of an array of registers or clusters is a part too.
        let element = projected(1, &[PlaceElem::Deref, PlaceElem::ConstElement(1, 3)]);
        let elements = body(
            vec![decl(device_ref, Some("u")), decl(mut_ref(), Some("r"))],
            vec![block(
                vec![mutable(2, element), set(through(1, 0)), set(deref(2))],
                Terminator::Return,
            )],
        );
        let (message, labels) = only(&elements);
        assert_eq!(message, "cannot assign to `(*u).ctrl` while it is borrowed");
        assert_eq!(labels[1], "`(*u).data[_]` is borrowed as mutable here");
        // Once the borrow is dead, a register is free.
        let released = body(
            vec![decl(device_ref, Some("u")), decl(mut_ref(), Some("r"))],
            vec![block(
                vec![mutable(2, through(1, 0)), set(deref(2)), set(through(1, 1))],
                Terminator::Return,
            )],
        );
        accepted(&released);
    }

    #[test]
    fn peripherals_conflict_when_their_bytes_meet() {
        let write_while_held = |held: PeripheralRef, written: PeripheralRef| {
            body(
                vec![
                    decl(held.def().address_ty(), None),
                    decl(mut_ref(), Some("r")),
                    decl(written.def().address_ty(), None),
                ],
                vec![block(
                    vec![
                        device_address(1, held),
                        mutable(2, through(1, 0)),
                        device_address(3, written),
                        set(through(3, 1)),
                        set(deref(2)),
                    ],
                    Terminator::Return,
                )],
            )
        };
        let uart = peripheral("UART0", 0x1000);
        // `over` it, sharing its last four bytes.
        let alias = peripheral("ALIAS", 0x1004);
        let (message, labels) = only(&write_while_held(uart, alias));
        assert_eq!(
            message,
            "cannot assign to `ALIAS.data` while it is borrowed"
        );
        assert_eq!(labels[1], "`UART0.ctrl` is borrowed as mutable here");
        let (message, _) = only(&write_while_held(alias, uart));
        assert_eq!(
            message,
            "cannot assign to `UART0.data` while it is borrowed"
        );
        // Right after its last byte, and far away: apart.
        accepted(&write_while_held(uart, peripheral("NEXT", 0x1008)));
        accepted(&write_while_held(uart, peripheral("FAR", 0x2000)));
        // The same peripheral named in two temporaries is the same root.
        let (message, _) = only(&write_while_held(uart, uart));
        assert_eq!(
            message,
            "cannot assign to `UART0.data` while it is borrowed"
        );
    }

    #[test]
    fn an_empty_peripheral_conflicts_with_no_other() {
        // A device whose type has the registers of `device()` but no byte.
        let empty = |name: &str, at: u64| {
            let register = |name: &str| Register {
                name: name.to_owned(),
                ty: u32_ty(),
                group: None,
            };
            let ty = PeripheralTypeRef::new(
                "Empty".to_owned(),
                vec![register("ctrl"), register("data")],
            );
            ty.def().set_layout(PeripheralLayout {
                offsets: vec![0, 4],
                arrays: vec![None, None],
                extent: 0,
                align: 4,
            });
            PeripheralRef::new(name.to_owned(), at, ty)
        };
        let write_while_held = |held: PeripheralRef, written: PeripheralRef| {
            body(
                vec![
                    decl(held.def().address_ty(), None),
                    decl(mut_ref(), Some("r")),
                    decl(written.def().address_ty(), None),
                ],
                vec![block(
                    vec![
                        device_address(1, held),
                        mutable(2, through(1, 0)),
                        device_address(3, written),
                        set(through(3, 1)),
                        set(deref(2)),
                    ],
                    Terminator::Return,
                )],
            )
        };
        let uart = peripheral("UART0", 0x1000);
        // Strictly inside the other's range, whichever is borrowed.
        accepted(&write_while_held(uart, empty("EMPTY", 0x1004)));
        accepted(&write_while_held(empty("EMPTY", 0x1004), uart));
        // The same empty peripheral is still one root.
        let same = empty("EMPTY", 0x1004);
        let (message, _) = only(&write_while_held(same, same));
        assert_eq!(
            message,
            "cannot assign to `EMPTY.data` while it is borrowed"
        );
    }

    /// An `asm` statement with one `sym` operand for `s`.
    pub(in crate::analysis) fn asm_sym(s: StaticRef) -> Statement {
        Statement::InlineAsm(Box::new(InlineAsm {
            pieces: Vec::new(),
            operands: vec![AsmOperand {
                reg: AsmReg::Any,
                kind: AsmOperandKind::Sym(AsmSym::Static(s)),
            }],
            clobbers: Vec::new(),
            options: AsmOptions::default(),
            span: span(0),
        }))
    }

    #[test]
    fn a_sym_of_a_static_mut_is_a_write_of_the_whole_static_and_of_a_static_is_nothing() {
        let sym_while_held = |s: StaticRef| {
            body(
                vec![decl(raw(), None), decl(mut_ref(), Some("r"))],
                vec![block(
                    vec![
                        address(1, s),
                        mutable(2, deref(1)),
                        asm_sym(s),
                        set(deref(2)),
                    ],
                    Terminator::Return,
                )],
            )
        };
        let (message, labels) = only(&sym_while_held(static_(0, "COUNT", true)));
        assert_eq!(
            message,
            "cannot pass `COUNT` to `asm` as `sym` while it is borrowed"
        );
        assert_eq!(
            labels,
            [
                "passed as `sym` here",
                "`COUNT` is borrowed as mutable here",
                "the borrow is used later here"
            ]
        );
        // A `static` that is not `mut` is no access, and neither is another
        // static, or one the reference is dead for.
        let table = static_(1, "TABLE", false);
        let shared_table = body(
            vec![
                decl(shared_ref(), Some("q")),
                decl(raw(), None),
                decl(u32_ty(), None),
            ],
            vec![block(
                vec![
                    address(2, table),
                    shared(1, deref(2)),
                    asm_sym(table),
                    read(3, deref(1)),
                ],
                Terminator::Return,
            )],
        );
        accepted(&shared_table);
        let count = static_(0, "COUNT", true);
        let other = static_(2, "OTHER", true);
        let elsewhere = body(
            vec![decl(raw(), None), decl(mut_ref(), Some("r"))],
            vec![block(
                vec![
                    address(1, count),
                    mutable(2, deref(1)),
                    asm_sym(other),
                    set(deref(2)),
                ],
                Terminator::Return,
            )],
        );
        accepted(&elsewhere);
        let dead = body(
            vec![decl(raw(), None), decl(mut_ref(), Some("r"))],
            vec![block(
                vec![
                    address(1, count),
                    mutable(2, deref(1)),
                    set(deref(2)),
                    asm_sym(count),
                ],
                Terminator::Return,
            )],
        );
        accepted(&dead);
    }

    /// `r = &mut COUNT` with the address temporary `_1` and `r` as `_2`, then
    /// `after`, in one block.
    fn holding(count: StaticRef, after: Vec<Statement>) -> Body {
        let mut statements = vec![address(1, count), mutable(2, deref(1))];
        statements.extend(after);
        body(
            vec![decl(raw(), None), decl(mut_ref(), Some("r"))],
            vec![block(statements, Terminator::Return)],
        )
    }

    fn whole(s: StaticRef) -> Path {
        Path {
            root: Root::Static(s),
            steps: Vec::new(),
        }
    }

    #[test]
    fn the_accesses_rooted_at_a_static_or_a_peripheral_are_exposed_with_their_kind_and_path() {
        let count = static_(0, "m.COUNT", true);
        let uart = peripheral("UART0", 0x1000);
        // Only blocks `bb0` reaches count; accesses of locals do not.
        let seen = facts(&body(
            vec![
                decl(raw(), None),
                decl(u32_ty(), Some("x")),
                decl(pointer_to(Ty::Peripheral(uart.def().ty)), None),
            ],
            vec![
                block(
                    vec![
                        address(1, count),
                        set(deref(1)),
                        set(local(2)),
                        read(2, deref(1)),
                        device_address(3, uart),
                        set(projected(3, &[PlaceElem::Deref, PlaceElem::Field(1)])),
                        asm_sym(count),
                    ],
                    Terminator::Return,
                ),
                block_at(300, vec![set(deref(1))], Terminator::Return),
            ],
        ));
        let found: Vec<_> = (seen.accesses.iter())
            .map(|touch| (touch.how, touch.path.clone(), touch.name.as_str()))
            .collect();
        let register = Path {
            root: Root::Peripheral(uart),
            steps: vec![Step::Elem],
        };
        assert_eq!(
            found,
            [
                (How::Assign, whole(count), "`m::COUNT`"),
                (How::Use, whole(count), "`m::COUNT`"),
                (How::Assign, register, "`UART0.data`"),
                (How::Sym, whole(count), "`m::COUNT`"),
            ]
        );
        assert_eq!(seen.accesses[0].span, span(101));
        assert_eq!(seen.accesses[3].span, span(106));
        // No site rooted at one: no call is looked at.
        assert!(seen.calls.is_empty());
    }

    #[test]
    fn the_sites_in_use_at_a_call_are_those_it_lends_and_those_held_across_it() {
        let count = static_(0, "m.COUNT", true);
        // `f(&mut COUNT)`: lent, used by nothing after the call.
        let lent = holding(count, vec![call(None, vec![mv(2)])]);
        let seen = facts(&lent);
        assert_eq!(seen.calls.len(), 1);
        let used = &seen.calls[0];
        assert_eq!(used.callee, BodyId(0));
        assert_eq!(used.span, span(102));
        assert_eq!(used.held.len(), 1);
        let held = &used.held[0];
        assert_eq!(held.how, How::BorrowMut);
        assert_eq!(held.name, "`m::COUNT`");
        assert_eq!(held.span, span(101));
        assert_eq!(held.later, None);
        assert!(held.conflicts(How::Use, &whole(count)));
        assert!(!held.conflicts(How::Use, &whole(static_(1, "OTHER", true))));
        // `r` held across a call that is not given it, and used after it.
        let across = holding(count, vec![call(None, Vec::new()), set(deref(2))]);
        let seen = facts(&across);
        assert_eq!(seen.calls.len(), 1);
        assert_eq!(seen.calls[0].held.len(), 1);
        assert_eq!(seen.calls[0].held[0].later, Some((span(103), false)));
        // A shared borrow held across a call is in use too, and says so.
        let shared_held = body(
            vec![
                decl(raw(), None),
                decl(shared_ref(), Some("q")),
                decl(u32_ty(), None),
            ],
            vec![block(
                vec![
                    address(1, count),
                    shared(2, deref(1)),
                    call(None, Vec::new()),
                    read(3, deref(2)),
                ],
                Terminator::Return,
            )],
        );
        let seen = facts(&shared_held);
        let held = &seen.calls[0].held[0];
        assert_eq!(held.how, How::Borrow);
        assert_eq!(held.later, Some((span(103), false)));
        assert!(!held.conflicts(How::Use, &whole(count)));
        assert!(held.conflicts(How::Assign, &whole(count)));
    }

    #[test]
    fn the_write_of_a_calls_result_through_a_borrow_is_a_later_use_of_it() {
        // `r = &mut P; (*r).a = f()`: the write reads `r` after the callee
        // returns, so the borrow is used after the call, and the call's own
        // statement is where.
        let record = StaticRef::new(StaticId(2), "P".to_owned(), pair(), true, false);
        let locals = || {
            vec![
                decl(pointer_to(pair()), None),
                decl(reference(true, pair()), Some("r")),
            ]
        };
        let straight = body(
            locals(),
            vec![block(
                vec![
                    address(1, record),
                    mutable(2, deref(1)),
                    call(Some(through(2, 0)), Vec::new()),
                ],
                Terminator::Return,
            )],
        );
        let seen = facts(&straight);
        assert_eq!(seen.calls.len(), 1);
        assert_eq!(seen.calls[0].held.len(), 1);
        assert_eq!(seen.calls[0].held[0].later, Some((span(102), false)));
        // In a loop it is the same: not "the next iteration".
        let looped = body(
            locals(),
            vec![
                block_at(100, vec![address(1, record), mutable(2, deref(1))], goto(1)),
                block_at(
                    200,
                    vec![call(Some(through(2, 0)), Vec::new())],
                    branch(1, 2),
                ),
                block_at(400, vec![], Terminator::Return),
            ],
        );
        let seen = facts(&looped);
        assert_eq!(seen.calls[0].held[0].later, Some((span(200), false)));
        // A result written to a local that holds nothing is no use of it.
        let apart = body(
            vec![
                decl(pointer_to(pair()), None),
                decl(reference(true, pair()), Some("r")),
                decl(u32_ty(), Some("x")),
            ],
            vec![block(
                vec![
                    address(1, record),
                    mutable(2, deref(1)),
                    call(Some(local(3)), vec![mv(2)]),
                ],
                Terminator::Return,
            )],
        );
        let seen = facts(&apart);
        assert_eq!(seen.calls[0].held[0].later, None);
    }

    #[test]
    fn no_site_is_in_use_at_a_call_after_the_last_use_of_the_borrow() {
        let count = static_(0, "m.COUNT", true);
        let done = holding(count, vec![set(deref(2)), call(None, Vec::new())]);
        assert!(facts(&done).calls.is_empty());
        // A site of a local is none of the rooted sites.
        let local_site = body(
            vec![decl(u32_ty(), Some("x")), decl(mut_ref(), Some("r"))],
            vec![block(
                vec![mutable(2, local(1)), call(None, vec![mv(2)])],
                Terminator::Return,
            )],
        );
        assert!(facts(&local_site).calls.is_empty());
        // Nor is anything in a block `bb0` does not reach.
        let apart = body(
            vec![decl(raw(), None), decl(mut_ref(), Some("r"))],
            vec![
                block(vec![], Terminator::Return),
                block_at(
                    300,
                    vec![
                        address(1, count),
                        mutable(2, deref(1)),
                        call(None, vec![mv(2)]),
                    ],
                    Terminator::Return,
                ),
            ],
        );
        let seen = facts(&apart);
        assert!(seen.accesses.is_empty() && seen.calls.is_empty());
    }

    #[test]
    fn a_borrow_used_in_the_next_iteration_of_a_loop_is_a_later_use_of_the_call() {
        let count = static_(0, "m.COUNT", true);
        // bb0: r = &mut COUNT. bb1: call f(). bb2: *r = 1; back to bb1 or out.
        let looped = body(
            vec![decl(raw(), None), decl(mut_ref(), Some("r"))],
            vec![
                block_at(100, vec![address(1, count), mutable(2, deref(1))], goto(1)),
                block_at(200, vec![call(None, Vec::new())], goto(2)),
                block_at(300, vec![set(deref(2))], branch(1, 3)),
                block_at(400, vec![], Terminator::Return),
            ],
        );
        let seen = facts(&looped);
        assert_eq!(seen.calls.len(), 1);
        assert_eq!(seen.calls[0].held[0].later, Some((span(300), false)));
        // Used before the call in the body of a loop: reached in a later round.
        let round = body(
            vec![decl(raw(), None), decl(mut_ref(), Some("r"))],
            vec![
                block_at(100, vec![address(1, count), mutable(2, deref(1))], goto(1)),
                block_at(
                    200,
                    vec![set(deref(2)), call(None, Vec::new())],
                    branch(1, 2),
                ),
                block_at(400, vec![], Terminator::Return),
            ],
        );
        let seen = facts(&round);
        assert_eq!(seen.calls[0].held[0].later, Some((span(200), true)));
    }

    /// `body` with `ret` as its return type and as the type of `_0`.
    fn returning(ret: Ty, locals: Vec<LocalDecl>, blocks: Vec<BasicBlockData>) -> Body {
        let mut returning = body(locals, blocks);
        returning.ret = ret;
        returning.locals[0].ty = ret;
        returning
    }

    /// `fn f(p: &Pair) -> &u32`: `_1` is `p`, `_2: u32` is `x`, `_3: &u32` is
    /// `t`, `_4: &u32` and `_5: u32` have no name, `extra` are `_6` on; one
    /// block of `statements`.
    fn returning_shared(extra: Vec<LocalDecl>, statements: Vec<Statement>) -> Body {
        let mut locals = vec![
            decl(reference(false, pair()), Some("p")),
            decl(u32_ty(), Some("x")),
            decl(shared_ref(), Some("t")),
            decl(shared_ref(), None),
            decl(u32_ty(), None),
        ];
        locals.extend(extra);
        let mut shared = returning(
            shared_ref(),
            locals,
            vec![block(statements, Terminator::Return)],
        );
        shared.param_count = 1;
        shared
    }

    /// Every error of `body`, which passed if and only if there are none.
    fn diagnostics_of(body: &Body) -> Vec<Diagnostic> {
        let mut diags = Diagnostics::default();
        let passed = check(body, &mut diags);
        let list = diags.into_vec();
        assert_eq!(passed, list.is_empty());
        list
    }

    /// The labels of an error, as their texts and where each starts.
    fn labels_of(diag: &Diagnostic) -> Vec<(String, u32)> {
        (diag.labels.iter())
            .map(|label| (label.message.clone(), label.span.lo))
            .collect()
    }

    /// The only error of `body`, an `analysis::returned-borrow`.
    fn refused(body: &Body) -> Diagnostic {
        let mut list = diagnostics_of(body);
        assert_eq!(list.len(), 1, "{list:?}");
        let diag = list.remove(0);
        assert_eq!(diag.code, RETURNED_BORROW);
        diag
    }

    /// The sets of the locals of a reference type at the start of `bb1`, for a
    /// body whose `bb0` goes there.
    fn held_at_bb1(body: &Body) -> State {
        let flow = Flow::of(body);
        let held = flow.solve_held(&flow.blocks);
        held[1].clone().unwrap()
    }

    #[test]
    fn a_calls_result_takes_its_arguments_sites_and_nothing_without_one() {
        // r = &mut x; a = &mut *r (lent); b = f(move a): `b` holds the borrow of
        // `x` and the lending reborrow, which `a` held. Among the locals of a
        // reference type `r` is 0, `a` is 1 and `b` is 2.
        let locals = || {
            vec![
                decl(u32_ty(), Some("x")),
                decl(mut_ref(), Some("r")),
                decl(mut_ref(), None),
                decl(mut_ref(), Some("b")),
            ]
        };
        let tied = body(
            locals(),
            vec![
                block(
                    vec![
                        mutable(2, local(1)),
                        mutable(3, deref(2)),
                        call(Some(local(4)), vec![mv(3)]),
                    ],
                    goto(1),
                ),
                block_at(200, vec![], Terminator::Return),
            ],
        );
        let state = held_at_bb1(&tied);
        assert_eq!(state.len(), 3);
        assert!(state[2].contains(0) && state[2].contains(1), "{state:?}");
        // The same call with no argument of a reference type holds nothing.
        let free = body(
            locals(),
            vec![
                block(
                    vec![mutable(2, local(1)), call(Some(local(4)), Vec::new())],
                    goto(1),
                ),
                block_at(200, vec![], Terminator::Return),
            ],
        );
        let state = held_at_bb1(&free);
        assert!(!state[2].contains(0) && !state[2].contains(1), "{state:?}");
        assert!(state[0].contains(0), "r still holds its own borrow");
    }

    #[test]
    fn a_write_of_the_argument_while_the_result_is_read_later_is_a_conflict() {
        // r = &mut x; a = &mut *r; b = f(move a); then `x = 1` and `*b = 2` in
        // either order.
        let call_ = |after: Vec<Statement>| {
            let mut statements = vec![
                mutable(2, local(1)),
                mutable(3, deref(2)),
                call(Some(local(4)), vec![mv(3)]),
            ];
            statements.extend(after);
            body(
                vec![
                    decl(u32_ty(), Some("x")),
                    decl(mut_ref(), Some("r")),
                    decl(mut_ref(), None),
                    decl(mut_ref(), Some("b")),
                ],
                vec![block(statements, Terminator::Return)],
            )
        };
        let (message, labels) = only(&call_(vec![set(local(1)), set(deref(4))]));
        assert_eq!(message, "cannot assign to `x` while it is borrowed");
        assert_eq!(
            labels,
            [
                "assigned here",
                "`x` is borrowed as mutable here",
                "the borrow is used later here",
                "the result of this call holds the borrow"
            ]
        );
        accepted(&call_(vec![set(deref(4)), set(local(1))]));
    }

    #[test]
    fn a_return_reads_the_return_place_so_what_it_holds_is_in_use_until_then() {
        // fn f(r: &mut u32) -> &mut u32 { _2 = &mut *r; _0 = move _2; *r = 1 }
        // The write comes after the write of `_0` and before the `Return`, as
        // a `critical_exit` or an `End` would: it is a conflict only because
        // the `Return` reads `_0`.
        let locals = || vec![decl(mut_ref(), Some("r")), decl(mut_ref(), None)];
        let statements = || vec![mutable(2, deref(1)), take(0, 2, 10), set(deref(1))];
        let returns = returning(
            mut_ref(),
            locals(),
            vec![block(statements(), Terminator::Return)],
        );
        let list = diagnostics_of(&returns);
        assert_eq!(list.len(), 1, "{list:?}");
        assert_eq!(list[0].code, BORROW_CONFLICT);
        assert_eq!(
            list[0].message,
            "cannot assign to `*r` while it is borrowed"
        );
        // The same statements in a body that returns nothing: `_0` is no
        // reference, the move of `_2` is its last use, and there is no error.
        accepted(&body(
            locals(),
            vec![block(statements(), Terminator::Return)],
        ));
        // The write before the write of `_0`: `_2` is read after it.
        let before = returning(
            mut_ref(),
            locals(),
            vec![block(
                vec![mutable(2, deref(1)), set(deref(1)), take(0, 2, 10)],
                Terminator::Return,
            )],
        );
        assert_eq!(diagnostics_of(&before).len(), 1);
        // Nothing between them: accepted.
        let none = returning(
            mut_ref(),
            locals(),
            vec![block(
                vec![set(deref(1)), mutable(2, deref(1)), take(0, 2, 10)],
                Terminator::Return,
            )],
        );
        assert!(diagnostics_of(&none).is_empty());
    }

    #[test]
    fn the_later_use_is_the_statement_that_reads_not_the_return_that_starts_earlier() {
        // fn f(r: &mut u32) -> &mut u32 { _2 = &mut *r; *r = 1; _0 = copy _2 }
        // Both the read of `_2` by the write of `_0` and the read of `_0` by the
        // `Return` are after the write of `*r`. The `Return`'s span is the
        // body's, which starts before the statements', as MIR building gives
        // it; the label is still at the statement.
        let make = |terminator_at: usize| {
            let mut block = block_at(
                200,
                vec![mutable(2, deref(1)), set(deref(1)), copy(0, 2)],
                Terminator::Return,
            );
            block.terminator_span = span(terminator_at);
            returning(
                mut_ref(),
                vec![decl(mut_ref(), Some("r")), decl(mut_ref(), None)],
                vec![block],
            )
        };
        for terminator_at in [100, 300] {
            let list = diagnostics_of(&make(terminator_at));
            assert_eq!(list.len(), 1, "{list:?}");
            let used = labels_of(&list[0])
                .into_iter()
                .find(|(text, _)| text == "the borrow is used later here")
                .unwrap();
            assert_eq!(used.1, 202, "the terminator at {terminator_at}");
        }
        // With no statement that reads, the `Return`'s read is the fallback: the
        // write of `_0` is before the conflicting write, and `_0` holds the
        // borrow to the `Return`.
        let mut only_return = block_at(
            200,
            vec![mutable(2, deref(1)), copy(0, 2), set(deref(1))],
            Terminator::Return,
        );
        only_return.terminator_span = span(100);
        let list = diagnostics_of(&returning(
            mut_ref(),
            vec![decl(mut_ref(), Some("r")), decl(mut_ref(), None)],
            vec![only_return],
        ));
        assert_eq!(list.len(), 1, "{list:?}");
        let used = labels_of(&list[0])
            .into_iter()
            .find(|(text, _)| text == "the borrow is used later here")
            .unwrap();
        assert_eq!(used.1, 100);
    }

    #[test]
    fn what_is_borrowed_through_a_reference_or_is_read_only_data_may_be_returned() {
        let table = static_(1, "TABLE", false);
        let text = StaticRef::byte_string(StaticId(2), b"abc".to_vec());
        let raw_local = || vec![decl(raw(), None)];
        let cases: Vec<(Vec<LocalDecl>, Vec<Statement>)> = vec![
            // A part of the reference parameter, the parameter itself and a copy
            // of it (with a site beside that is not returned).
            (vec![], vec![shared(0, through(1, 0))]),
            (vec![], vec![shared(0, deref(1))]),
            (vec![], vec![copy(0, 1)]),
            (vec![], vec![shared(3, local(2)), copy(0, 1)]),
            (vec![], vec![shared(3, local(2)), shared(0, deref(1))]),
            // A reborrow held in a `let`, copied or borrowed again.
            (vec![], vec![shared(3, deref(1)), copy(0, 3)]),
            (vec![], vec![shared(3, deref(1)), shared(0, deref(3))]),
            // A call's result tied to the parameter's reborrow.
            (
                vec![],
                vec![shared(3, deref(1)), call(Some(local(0)), vec![mv(3)])],
            ),
            // A static without `mut`, a part of it and a byte string.
            (raw_local(), vec![address(6, table), shared(0, deref(6))]),
            (
                raw_local(),
                vec![
                    address(6, table),
                    shared(
                        0,
                        projected(6, &[PlaceElem::Deref, PlaceElem::ConstIndex(1)]),
                    ),
                ],
            ),
            (raw_local(), vec![address(6, text), shared(0, deref(6))]),
            // A reference made through a raw pointer, beside a site that is
            // not returned.
            (raw_local(), vec![shared(3, local(2)), shared(0, deref(6))]),
        ];
        for (n, (extra, statements)) in cases.into_iter().enumerate() {
            let body = returning_shared(extra, statements);
            let list = diagnostics_of(&body);
            assert!(list.is_empty(), "case {n}: {list:?}");
        }
    }

    #[test]
    fn a_body_that_returns_a_pointer_to_a_static_has_no_site_and_is_not_analysed() {
        // fn counter() -> &u32 { &*(&raw const COUNT) }, COUNT a `static mut`.
        let count = static_(0, "COUNT", true);
        let counter = returning(
            shared_ref(),
            vec![decl(raw(), None), decl(raw(), None)],
            vec![block(
                vec![
                    address(1, count),
                    Statement::Assign(
                        local(2),
                        Rvalue::AddressOf {
                            mutable: false,
                            place: deref(1),
                        },
                    ),
                    shared(0, deref(2)),
                ],
                Terminator::Return,
            )],
        );
        assert!(Flow::of(&counter).sites.is_empty());
        assert!(diagnostics_of(&counter).is_empty());
    }

    #[test]
    fn a_borrow_of_a_local_may_not_be_returned_whatever_the_name_it_goes_by() {
        let local_help = "return the value, or a part of the reference parameter";
        let x_borrowed = [
            ("`x` is borrowed here".to_owned(), 100),
            ("returned here".to_owned(), 100),
        ];
        // A variable.
        let diag = refused(&returning_shared(vec![], vec![shared(0, local(2))]));
        assert_eq!(
            diag.message,
            "cannot return a reference to `x`, a local of this function"
        );
        assert_eq!(labels_of(&diag), x_borrowed);
        assert_eq!(diag.help.as_deref(), Some(local_help));
        // A part of it, through a copy into a `let`.
        let diag = refused(&returning_shared(
            vec![],
            vec![shared(3, local(2)), copy(0, 3)],
        ));
        assert_eq!(
            labels_of(&diag),
            [
                ("`x` is borrowed here".to_owned(), 100),
                ("returned here".to_owned(), 101)
            ]
        );
        // A parameter that is not a reference.
        let by_value = returning(
            shared_ref(),
            vec![decl(u32_ty(), Some("n"))],
            vec![block(vec![shared(0, local(1))], Terminator::Return)],
        );
        let diag = refused(&by_value);
        assert_eq!(
            diag.message,
            "cannot return a reference to `n`, a local of this function"
        );
        // A temporary the compiler keeps.
        let diag = refused(&returning_shared(vec![], vec![shared(0, local(5))]));
        assert_eq!(
            diag.message,
            "cannot return a reference to a temporary value of this function"
        );
        assert_eq!(labels_of(&diag)[0].0, "this value is borrowed here");
        assert_eq!(diag.help.as_deref(), Some(local_help));
        // A local that holds a constant's data.
        let constant = LocalDecl {
            ty: u32_ty(),
            name: None,
            constant: Some(DataId(0)),
        };
        let diag = refused(&returning_shared(vec![constant], vec![shared(0, local(6))]));
        assert_eq!(
            diag.message,
            "cannot return a reference to a constant, which has no address of its own"
        );
        assert_eq!(
            diag.help.as_deref(),
            Some("declare a `static` to return a reference to it")
        );
    }

    #[test]
    fn a_temporary_copied_from_a_constant_is_the_constant_whatever_borrows_it() {
        // What MIR building makes of `&CONST` (ADR 0029): the constant's data
        // is copied into a temporary, and the temporary is borrowed.
        let constant = || LocalDecl {
            ty: u32_ty(),
            name: None,
            constant: Some(DataId(0)),
        };
        let message = "cannot return a reference to a constant, which has no address of its own";
        let help = "declare a `static` to return a reference to it";
        // _6 is the constant, _7 the temporary.
        let diag = refused(&returning_shared(
            vec![constant(), decl(u32_ty(), None)],
            vec![copy(7, 6), shared(0, local(7))],
        ));
        assert_eq!(diag.message, message);
        assert_eq!(diag.help.as_deref(), Some(help));
        assert_eq!(labels_of(&diag)[0].0, "this value is borrowed here");
        // A part of it, `&CONST[1]`, borrowed through a reborrow in a `let`.
        let diag = refused(&returning_shared(
            vec![constant(), decl(u32_ty(), None)],
            vec![copy(7, 6), shared(3, local(7)), copy(0, 3)],
        ));
        assert_eq!(diag.message, message);
        // A temporary that is also written something else is a temporary.
        let diag = refused(&returning_shared(
            vec![constant(), decl(u32_ty(), None)],
            vec![copy(7, 6), copy(7, 2), shared(0, local(7))],
        ));
        assert_eq!(
            diag.message,
            "cannot return a reference to a temporary value of this function"
        );
        // So is one written a part of the constant only, and a variable that
        // holds a copy: it keeps its name.
        let diag = refused(&returning_shared(
            vec![constant()],
            vec![copy(2, 6), shared(0, local(2))],
        ));
        assert_eq!(
            diag.message,
            "cannot return a reference to `x`, a local of this function"
        );
        let diag = refused(&returning_shared(
            vec![constant(), decl(u32_ty(), None)],
            vec![
                Statement::Assign(
                    local(7),
                    Rvalue::Use(Operand::Copy(
                        Place::local(Local(6)).project(PlaceElem::Field(0)),
                    )),
                ),
                shared(0, local(7)),
            ],
        ));
        assert_eq!(
            diag.message,
            "cannot return a reference to a temporary value of this function"
        );
    }

    #[test]
    fn a_borrow_of_a_static_mut_or_a_peripheral_may_not_be_returned() {
        let raw_local = || vec![decl(raw(), None)];
        let count = static_(0, "m.COUNT", true);
        let diag = refused(&returning_shared(
            raw_local(),
            vec![address(6, count), shared(0, deref(6))],
        ));
        assert_eq!(
            diag.message,
            "cannot return a reference to `m::COUNT`, a `static mut`"
        );
        assert_eq!(
            labels_of(&diag),
            [
                ("`m::COUNT` is borrowed here".to_owned(), 101),
                ("returned here".to_owned(), 101)
            ]
        );
        assert!(diag.help.unwrap().contains("a `static mut`"));
        let external = StaticRef::new(StaticId(3), "EXT".to_owned(), u32_ty(), true, true);
        let diag = refused(&returning_shared(
            raw_local(),
            vec![address(6, external), shared(0, deref(6))],
        ));
        assert_eq!(
            diag.message,
            "cannot return a reference to `EXT`, an `extern static mut`"
        );
        // A register of a named peripheral, and an element of one.
        let uart = peripheral("UART0", 0x1000);
        let device_ptr = || vec![decl(pointer_to(Ty::Peripheral(uart.def().ty)), None)];
        for (place, label) in [
            (
                projected(6, &[PlaceElem::Deref, PlaceElem::Field(1)]),
                "`UART0.data` is borrowed here",
            ),
            (
                projected(6, &[PlaceElem::Deref, PlaceElem::ConstElement(0, 1)]),
                "`UART0.ctrl[_]` is borrowed here",
            ),
        ] {
            let diag = refused(&returning_shared(
                device_ptr(),
                vec![device_address(6, uart), shared(0, place)],
            ));
            assert_eq!(
                diag.message,
                "cannot return a reference to `UART0`, a peripheral"
            );
            assert_eq!(labels_of(&diag)[0].0, label);
            assert_eq!(
                diag.help.as_deref(),
                Some(
                    "borrow the peripheral or its cluster in the caller and pass the reference in"
                )
            );
        }
    }

    #[test]
    fn a_return_holding_a_borrow_of_a_local_through_another_borrow_or_a_call_is_refused() {
        // t = &x; _0 = &*t: the reborrow is through a reference and is fine,
        // the borrow of `x` it holds is not.
        let diag = refused(&returning_shared(
            vec![],
            vec![shared(3, local(2)), shared(0, deref(3))],
        ));
        assert_eq!(
            labels_of(&diag),
            [
                ("`x` is borrowed here".to_owned(), 100),
                ("returned here".to_owned(), 101)
            ]
        );
        // _0 = f(t): the result is tied to the argument, which holds it.
        let diag = refused(&returning_shared(
            vec![],
            vec![shared(3, local(2)), call(Some(local(0)), vec![mv(3)])],
        ));
        assert_eq!(
            labels_of(&diag),
            [
                ("`x` is borrowed here".to_owned(), 100),
                ("returned here".to_owned(), 101)
            ]
        );
        // The same call with no argument holds nothing.
        let free = returning_shared(
            vec![],
            vec![shared(3, local(2)), call(Some(local(0)), Vec::new())],
        );
        assert!(diagnostics_of(&free).is_empty());
    }

    #[test]
    fn the_write_of_the_return_place_is_the_last_one_of_the_block_or_the_terminators() {
        // The last write of `_0` in the block is the one named.
        let diag = refused(&returning_shared(
            vec![],
            vec![
                shared(0, deref(1)),
                shared(0, local(2)),
                shared(4, local(2)),
            ],
        ));
        assert_eq!(labels_of(&diag)[1], ("returned here".to_owned(), 101));
        // A `Return` block with no write of `_0`: the terminator.
        let mut apart = returning_shared(vec![], vec![]);
        apart.blocks = vec![
            block(vec![shared(0, local(2))], goto(1)),
            block_at(200, vec![], Terminator::Return),
        ];
        let diag = refused(&apart);
        assert_eq!(labels_of(&diag)[1], ("returned here".to_owned(), 250));
    }

    #[test]
    fn one_branch_among_two_is_refused_where_the_branches_join() {
        // t = if c { &*p } else { &x }; t
        let mut joined = returning_shared(vec![], vec![]);
        joined.blocks = vec![
            block(vec![], branch(1, 2)),
            block_at(200, vec![shared(3, deref(1))], goto(3)),
            block_at(300, vec![shared(3, local(2))], goto(3)),
            block_at(400, vec![copy(0, 3)], Terminator::Return),
        ];
        let diag = refused(&joined);
        assert_eq!(
            labels_of(&diag),
            [
                ("`x` is borrowed here".to_owned(), 300),
                ("returned here".to_owned(), 400)
            ]
        );
    }

    #[test]
    fn a_site_reaching_two_returns_is_two_errors_and_one_return_reached_twice_is_one() {
        let two = {
            let mut two = returning_shared(vec![], vec![]);
            two.blocks = vec![
                block(vec![shared(3, local(2))], branch(1, 2)),
                block_at(400, vec![copy(0, 3)], Terminator::Return),
                block_at(300, vec![copy(0, 3)], Terminator::Return),
            ];
            two
        };
        let list = diagnostics_of(&two);
        assert_eq!(list.len(), 2, "{list:?}");
        // The same borrow, ordered by where the return is, not by block.
        for (diag, returned) in list.iter().zip([300, 400]) {
            assert_eq!(diag.code, RETURNED_BORROW);
            assert_eq!(
                labels_of(diag),
                [
                    ("`x` is borrowed here".to_owned(), 100),
                    ("returned here".to_owned(), returned)
                ]
            );
        }
        let once = {
            let mut once = returning_shared(vec![], vec![]);
            once.blocks = vec![
                block(vec![shared(3, local(2))], branch(1, 2)),
                block_at(200, vec![], goto(3)),
                block_at(300, vec![], goto(3)),
                block_at(400, vec![copy(0, 3)], Terminator::Return),
            ];
            once
        };
        let diag = refused(&once);
        assert_eq!(labels_of(&diag)[1], ("returned here".to_owned(), 400));
    }

    #[test]
    fn a_returned_borrow_and_a_conflict_in_one_body_are_both_reported() {
        // t = &x; x = 1; _0 = copy t: the write of `x` while `t` is used
        // later, and the return of the borrow. The sink orders them by their
        // primary labels: the borrow comes first.
        let both = returning_shared(vec![], vec![shared(3, local(2)), set(local(2)), copy(0, 3)]);
        let list = diagnostics_of(&both);
        let codes: Vec<_> = list.iter().map(|diag| diag.code).collect();
        assert_eq!(codes, [RETURNED_BORROW, BORROW_CONFLICT]);
    }

    #[test]
    fn a_site_rooted_at_a_static_and_held_by_a_calls_result_is_in_use_during_a_later_call() {
        // r = &mut COUNT; b = f(move r); g(); *b = 1: the result keeps the
        // borrow in use during `g`, as `r` would have.
        let count = static_(0, "m.COUNT", true);
        let held = body(
            vec![
                decl(raw(), None),
                decl(mut_ref(), Some("r")),
                decl(mut_ref(), Some("b")),
            ],
            vec![block(
                vec![
                    address(1, count),
                    mutable(2, deref(1)),
                    call(Some(local(3)), vec![mv(2)]),
                    call(None, Vec::new()),
                    set(deref(3)),
                ],
                Terminator::Return,
            )],
        );
        let seen = facts(&held);
        assert_eq!(seen.calls.len(), 2);
        assert_eq!(seen.calls[1].span, span(103));
        assert_eq!(seen.calls[1].held.len(), 1);
        assert_eq!(seen.calls[1].held[0].how, How::BorrowMut);
        assert_eq!(seen.calls[1].held[0].later, Some((span(104), false)));
        // A result that holds nothing leaves the later call alone.
        let apart = body(
            vec![
                decl(raw(), None),
                decl(mut_ref(), Some("r")),
                decl(mut_ref(), Some("b")),
            ],
            vec![block(
                vec![
                    address(1, count),
                    mutable(2, deref(1)),
                    call(Some(local(3)), Vec::new()),
                    call(None, Vec::new()),
                    set(deref(3)),
                ],
                Terminator::Return,
            )],
        );
        assert!(facts(&apart).calls.is_empty());
    }

    #[test]
    fn the_fixed_points_with_a_calls_result_do_not_depend_on_the_order_of_the_blocks() {
        // r = &mut x; loop { s = f(move r) }; then `*s` read after the loop. The
        // result holds the borrow round the loop and out of it.
        let looped = plain(vec![
            block(vec![mutable(2, local(1))], goto(1)),
            block_at(200, vec![], branch(2, 3)),
            block_at(300, vec![call(Some(local(3)), vec![mv(2)])], goto(1)),
            block_at(400, vec![], branch(4, 5)),
            block_at(500, vec![set(deref(3))], goto(5)),
            block_at(600, vec![], Terminator::Return),
        ]);
        let flow = Flow::of(&looped);
        let forward = flow.solve_held(&[0, 1, 2, 3, 4, 5]);
        let backward = flow.solve_live(&[5, 4, 3, 2, 1, 0]);
        for order in [
            [5, 4, 3, 2, 1, 0],
            [2, 4, 0, 5, 3, 1],
            [3, 1, 5, 0, 2, 4],
            [1, 1, 2, 2, 0, 0],
        ] {
            let mut order = order.to_vec();
            order.extend(0..6);
            assert_eq!(flow.solve_held(&order), forward, "order {order:?}");
            assert_eq!(flow.solve_live(&order), backward, "order {order:?}");
        }
        // `s` is the second local of a reference type and holds the borrow in
        // the blocks after the call.
        for block in [1, 3, 4, 5] {
            assert!(forward[block].as_ref().unwrap()[1].contains(0), "bb{block}");
        }
        assert!(!forward[0].as_ref().unwrap()[1].contains(0));
        // `s` is live where it is read later: from the end of bb2 to bb4.
        assert!(backward[3].contains(1) && backward[4].contains(1));
        assert!(!backward[5].contains(1));
    }

    const CALL_HOLDS: &str = "the result of this call holds the borrow";

    /// `x: u32` is `_1`; `r`, `b` and `c` are `_2`, `_3` and `_4`, `&mut u32`.
    fn holders(blocks: Vec<BasicBlockData>) -> Body {
        body(
            vec![
                decl(u32_ty(), Some("x")),
                decl(mut_ref(), Some("r")),
                decl(mut_ref(), Some("b")),
                decl(mut_ref(), Some("c")),
            ],
            blocks,
        )
    }

    /// The labels of the only error of `body`, an `analysis::borrow-conflict`.
    fn conflict_labels(body: &Body) -> Vec<(String, u32)> {
        let list = diagnostics_of(body);
        assert_eq!(list.len(), 1, "{list:?}");
        assert_eq!(list[0].code, BORROW_CONFLICT);
        labels_of(&list[0])
    }

    fn at(text: &str, lo: u32) -> (String, u32) {
        (text.to_owned(), lo)
    }

    #[test]
    fn the_call_whose_result_holds_the_borrow_is_labelled_through_a_copy_and_a_reborrow() {
        // r = &mut x; b = f(move r); c = copy b; x = 1; *c = 2.
        let copied = holders(vec![block(
            vec![
                mutable(2, local(1)),
                call(Some(local(3)), vec![mv(2)]),
                copy(4, 3),
                set(local(1)),
                set(deref(4)),
            ],
            Terminator::Return,
        )]);
        assert_eq!(
            conflict_labels(&copied),
            [
                at("assigned here", 103),
                at("`x` is borrowed as mutable here", 100),
                at("the borrow is used later here", 104),
                at(CALL_HOLDS, 101),
            ]
        );
        // r = &mut x; b = f(move r); c = &mut *b; x = 1; *c = 2: `c` holds the
        // borrow of `x` through `b`.
        let reborrowed = holders(vec![block(
            vec![
                mutable(2, local(1)),
                call(Some(local(3)), vec![mv(2)]),
                mutable(4, deref(3)),
                set(local(1)),
                set(deref(4)),
            ],
            Terminator::Return,
        )]);
        assert_eq!(
            conflict_labels(&reborrowed),
            [
                at("assigned here", 103),
                at("`x` is borrowed as mutable here", 100),
                at("the borrow is used later here", 104),
                at(CALL_HOLDS, 101),
            ]
        );
    }

    #[test]
    fn only_the_nearest_call_is_labelled_where_one_result_goes_to_another() {
        // r = &mut x; b = f(move r); c = g(move b); x = 1; *c = 2.
        let chained = holders(vec![block(
            vec![
                mutable(2, local(1)),
                call(Some(local(3)), vec![mv(2)]),
                call(Some(local(4)), vec![mv(3)]),
                set(local(1)),
                set(deref(4)),
            ],
            Terminator::Return,
        )]);
        assert_eq!(
            conflict_labels(&chained),
            [
                at("assigned here", 103),
                at("`x` is borrowed as mutable here", 100),
                at("the borrow is used later here", 104),
                at(CALL_HOLDS, 102),
            ]
        );
    }

    #[test]
    fn at_a_join_of_two_calls_each_site_is_labelled_at_its_own_call() {
        // if c { r = &mut x; b = f(move r) } else { r = &mut x; b = g(move r) };
        // x = 1; *b = 2. The two borrows are two sites, each held through one
        // call only.
        let joined = holders(vec![
            block(vec![], branch(1, 2)),
            block_at(
                200,
                vec![mutable(2, local(1)), call(Some(local(3)), vec![mv(2)])],
                goto(3),
            ),
            block_at(
                300,
                vec![mutable(2, local(1)), call(Some(local(3)), vec![mv(2)])],
                goto(3),
            ),
            block_at(400, vec![set(local(1)), set(deref(3))], Terminator::Return),
        ]);
        assert_eq!(
            conflict_labels(&joined),
            [
                at("assigned here", 400),
                at("`x` is borrowed as mutable here", 200),
                at("the borrow is used later here", 401),
                at(CALL_HOLDS, 201),
                at("`x` is borrowed as mutable here", 300),
                at("the borrow is used later here", 401),
                at(CALL_HOLDS, 301),
            ]
        );
    }

    #[test]
    fn of_the_calls_met_on_several_branches_the_lowest_block_is_labelled_whatever_the_numbering() {
        // One site, borrowed before the branch and passed to a call on each
        // arm. The arm with the call at 200 is bb1 in one body and bb2 in the
        // other, so the answer is the call of the lower numbered block.
        let arms = |first: u32, second: u32| {
            let mut blocks = vec![
                block(vec![mutable(2, local(1))], branch(first, second)),
                block_at(0, vec![], Terminator::Return),
                block_at(0, vec![], Terminator::Return),
                block_at(500, vec![set(local(1)), set(deref(3))], Terminator::Return),
            ];
            blocks[first as usize] = block_at(
                200,
                vec![call(Some(local(3)), vec![mv(2)])],
                Terminator::Goto(BasicBlock(3)),
            );
            blocks[second as usize] = block_at(
                300,
                vec![call(Some(local(3)), vec![mv(2)])],
                Terminator::Goto(BasicBlock(3)),
            );
            holders(blocks)
        };
        for (body, call_at) in [(arms(1, 2), 200), (arms(2, 1), 300)] {
            assert_eq!(
                conflict_labels(&body),
                [
                    at("assigned here", 500),
                    at("`x` is borrowed as mutable here", 100),
                    at("the borrow is used later here", 501),
                    at(CALL_HOLDS, call_at),
                ]
            );
        }
    }

    #[test]
    fn of_two_definitions_of_one_local_in_a_block_the_later_one_is_followed() {
        // r = &mut x; b = f(move r); c = copy b; b = g(move c); x = 1; *b = 2:
        // `b` holds the borrow after both calls, and the second reaches the
        // use.
        let twice = holders(vec![block(
            vec![
                mutable(2, local(1)),
                call(Some(local(3)), vec![mv(2)]),
                copy(4, 3),
                call(Some(local(3)), vec![mv(4)]),
                set(local(1)),
                set(deref(3)),
            ],
            Terminator::Return,
        )]);
        assert_eq!(
            conflict_labels(&twice),
            [
                at("assigned here", 104),
                at("`x` is borrowed as mutable here", 100),
                at("the borrow is used later here", 105),
                at(CALL_HOLDS, 103),
            ]
        );
    }

    #[test]
    fn a_cycle_of_definitions_ends_the_walk_and_finds_the_call_outside_it() {
        // bb0: r = &mut x; c = f(move r). bb1, a loop: b = copy c; c = copy b;
        // x = 1; *c = 2. Each of `b` and `c` is defined from the other round
        // the loop.
        let looped = holders(vec![
            block(
                vec![mutable(2, local(1)), call(Some(local(4)), vec![mv(2)])],
                goto(1),
            ),
            block_at(
                200,
                vec![copy(3, 4), copy(4, 3), set(local(1)), set(deref(4))],
                branch(1, 2),
            ),
            block_at(300, vec![], Terminator::Return),
        ]);
        let labels = conflict_labels(&looped);
        assert_eq!(labels.last(), Some(&at(CALL_HOLDS, 101)), "{labels:?}");
        assert_eq!(labels.len(), 4, "{labels:?}");
    }

    #[test]
    fn a_borrow_held_without_a_call_gets_no_call_label() {
        // r = &mut x; b = &mut *r; x = 1; *b = 2.
        let reborrowed = holders(vec![block(
            vec![
                mutable(2, local(1)),
                mutable(3, deref(2)),
                set(local(1)),
                set(deref(3)),
            ],
            Terminator::Return,
        )]);
        assert_eq!(
            conflict_labels(&reborrowed),
            [
                at("assigned here", 102),
                at("`x` is borrowed as mutable here", 100),
                at("the borrow is used later here", 103),
            ]
        );
        // A call that is given another borrow and not this one: `b` holds y's.
        let apart = body(
            vec![
                decl(u32_ty(), Some("x")),
                decl(u32_ty(), Some("y")),
                decl(mut_ref(), Some("r")),
                decl(mut_ref(), Some("s")),
                decl(mut_ref(), Some("b")),
            ],
            vec![block(
                vec![
                    mutable(3, local(1)),
                    mutable(4, local(2)),
                    call(Some(local(5)), vec![mv(4)]),
                    set(local(1)),
                    set(deref(3)),
                    set(deref(5)),
                ],
                Terminator::Return,
            )],
        );
        assert_eq!(
            conflict_labels(&apart),
            [
                at("assigned here", 103),
                at("`x` is borrowed as mutable here", 100),
                at("the borrow is used later here", 104),
            ]
        );
        // An access during a call that lends the borrow: the call is the later
        // use, the argument is the borrow itself, and no result holds it.
        let lent = holders(vec![block(
            vec![mutable(2, local(1)), call(None, vec![mv(2), cp(local(1))])],
            Terminator::Return,
        )]);
        let labels = conflict_labels(&lent);
        assert!(
            labels.iter().all(|(text, _)| text != CALL_HOLDS),
            "{labels:?}"
        );
    }
}
