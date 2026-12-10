//! Validation of MIR (ADR 0095): the rules every consumer of MIR relies on,
//! checked where MIR is made. A violation is a bug of MIR building, never of
//! the program, so a run that finds one panics with the whole list.
//!
//! The checks read MIR only, compute their own types and never call what
//! panics on bad input (`Body::place_ty`, `Body::params`). A rule whose input
//! another rule found invalid is skipped for that input, so that one fault is
//! one violation. The `match`es on `Statement`, `Terminator`, `Rvalue`,
//! `Operand`, `PlaceElem` and `AsmOperandKind` name every variant and have
//! no `_` arm, so that a new variant fails to compile here; the exceptions are
//! `volatile_after` and `register_after`, whose `_` arm keeps the flag of the
//! place before the projection, which is right for any projection that does
//! not cross a pointer or a peripheral. The rules M1 to M4
//! of ADR 0098 come after the rules of types, and L1 to L4 of ADR 0103 after
//! them. R1 of ADR 0107 is checked through the types of locals and statics,
//! R2 and R3 where the places they concern are: those written, and those a
//! `Ref` borrows. R4 of ADR 0112 is checked once per body, over its statements.
//! R5 of ADR 0118, which says what a body that returns a reference may take,
//! is checked once per body, over its signature. Y1 of ADR 0125, which keeps
//! the type `type` out of the bodies compiled for the target, is checked once
//! per body, over its locals. V1 of ADR 0155, which says what the code around
//! the panic of a loop variant is, is checked once per such block, by
//! `mir::variants`.

use std::collections::HashSet;
use std::fmt;
use std::ptr;

use super::variants;
use super::{
    AsmOperandKind, AsmPiece, AsmSym, BasicBlock, BinOp, Body, BodyId, Const, ConstData, DataId,
    InlineAsm, IntTy, Local, MemberAnswer, Mir, Operand, PanicCause, PanicInfoAt, PanicSite,
    PeripheralDef, PeripheralRef, PeripheralTypeRef, Place, PlaceElem, Ptr, Relocation, Rvalue,
    Statement, StaticRef, Terminator, Ty, UnOp, VectorWord,
};
use crate::target;

/// Where in a body a rule is broken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Location {
    /// Not in a body but in what the violation's `body` names: a static,
    /// read-only data, a handler or the program as a whole (P2, P6, P7).
    Program,
    /// The body as a whole: its locals, its list of blocks.
    Body,
    /// A block as a whole: its spans (S4), and the statements of `bb0` of a
    /// naked body (S3).
    Block(BasicBlock),
    /// The statement at an index of a block.
    Statement(BasicBlock, usize),
    /// The terminator of a block.
    Terminator(BasicBlock),
}

impl Location {
    /// The order of ADR 0095: by block, then by statement, the terminator
    /// last; what concerns the body or a whole block comes before them.
    fn key(self) -> (u32, usize) {
        match self {
            Location::Program | Location::Body => (0, 0),
            Location::Block(block) => (block.0 + 1, 0),
            Location::Statement(block, index) => (block.0 + 1, index + 1),
            Location::Terminator(block) => (block.0 + 1, usize::MAX),
        }
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // `Violation::fmt` leaves the location out for it; this is for
            // anyone who prints a `Location` alone.
            Location::Program => f.write_str("program"),
            Location::Body => f.write_str("body"),
            Location::Block(block) => write!(f, "{block}"),
            Location::Statement(block, index) => write!(f, "{block}, statement {index}"),
            Location::Terminator(block) => write!(f, "{block}, terminator"),
        }
    }
}

/// A rule of ADR 0095 that a body breaks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// The name of the body.
    pub body: String,
    pub at: Location,
    /// The rule's id in the ADR, such as `S5`.
    pub rule: &'static str,
    /// What is wrong, briefly.
    pub text: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // What a program-level violation concerns is already described,
        // as in "static `x`".
        if self.at == Location::Program {
            return write!(f, "{}: {}: {}", self.body, self.rule, self.text);
        }
        write!(
            f,
            "`{}`, {}: {}: {}",
            self.body, self.at, self.rule, self.text
        )
    }
}

#[cfg(test)]
thread_local! {
    /// How many bodies `check_body` has looked at on this thread, for the
    /// tests that show the validator runs where ADR 0095 says.
    static BODIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many programs `check_program` has looked at on this thread.
    static PROGRAMS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many bodies `check_body` has looked at on this thread.
#[cfg(test)]
pub fn bodies_checked() -> usize {
    BODIES.with(std::cell::Cell::get)
}

/// How many programs `check_program` has looked at on this thread.
#[cfg(test)]
pub fn programs_checked() -> usize {
    PROGRAMS.with(std::cell::Cell::get)
}

/// Panics with every violation, if there is one. The only panic of the
/// validator (ADR 0095, "How it fails").
pub fn assert_valid(violations: &[Violation]) {
    if violations.is_empty() {
        return;
    }
    panic!("{}", report(violations));
}

/// The message of the panic.
fn report(violations: &[Violation]) -> String {
    let s = if violations.len() == 1 { "" } else { "s" };
    let mut text = format!(
        "invalid MIR, a bug of the compiler (ADR 0095): {} violation{s}",
        violations.len()
    );
    for violation in violations {
        text += &format!("\n  {violation}");
    }
    text
}

/// Checks the rules of one body at the end of building it, and panics with
/// the list of violations if it breaks any.
pub fn assert_valid_body(body: &Body) {
    assert_valid(&check_body(body));
}

/// Checks the rules of the program, and panics with the list of violations
/// if it breaks any (ADR 0095, points 2 and 3).
pub fn assert_valid_program(mir: &Mir) {
    assert_valid(&check_program(mir));
}

/// Every violation of the rules of one body, in the order of ADR 0095. The
/// rules that need the rest of the program (P2 to P4 and P8) are the
/// program's: see [`check_program`].
pub fn check_body(body: &Body) -> Vec<Violation> {
    sorted(Checker::run(body, None))
}

/// The fixed order of ADR 0095 for the violations of one body: by block,
/// statement (the terminator last) and rule id. The sort is stable.
fn sorted(mut found: Vec<Violation>) -> Vec<Violation> {
    found.sort_by_key(|violation| (violation.at.key(), violation.rule));
    found
}

/// Every violation of the rules of the program (ADR 0095): those of what
/// concerns the program as a whole, a static or read-only data first, by rule
/// id, then those of each body in the order of `Mir::bodies`, in the order of
/// [`check_body`]. P1 is `check_body` on every body, which also checks, now
/// that the other bodies are known, what a body names (P2), its calls (P3,
/// P4) and its panics (P8).
pub fn check_program(mir: &Mir) -> Vec<Violation> {
    #[cfg(test)]
    PROGRAMS.with(|count| count.set(count.get() + 1));
    let program = Program {
        mir,
        peripherals: mir
            .peripherals
            .iter()
            .map(|&p| ptr::from_ref(p.def()))
            .collect(),
    };
    let mut rules = Rules {
        mir,
        whole: Vec::new(),
        bodies: mir
            .bodies
            .iter()
            .map(|body| Checker::run(body, Some(&program)))
            .collect(),
    };
    rules.roles();
    rules.vector_table();
    rules.statics();
    rules.data();
    let mut found = rules.whole;
    found.sort_by_key(|violation| violation.rule);
    found.extend(rules.bodies.into_iter().flat_map(sorted));
    found
}

/// What the rules of the program that look inside a body need to know of the
/// rest of it.
struct Program<'a> {
    mir: &'a Mir,
    /// The peripherals of `Mir::peripherals`, by the address of their leaked
    /// definition.
    peripherals: HashSet<*const PeripheralDef>,
}

struct Checker<'a> {
    body: &'a Body,
    /// The program the body is in, for the rules that look outside it (P2 to
    /// P4, P8); `None` when only the body is known.
    program: Option<&'a Program<'a>>,
    at: Location,
    found: Vec<Violation>,
}

impl<'a> Checker<'a> {
    /// Every violation of the rules of one body, in the order found.
    fn run(body: &'a Body, program: Option<&'a Program<'a>>) -> Vec<Violation> {
        #[cfg(test)]
        BODIES.with(|count| count.set(count.get() + 1));
        let mut checker = Checker {
            body,
            program,
            at: Location::Body,
            found: Vec::new(),
        };
        checker.shape();
        checker.data_of_locals();
        for (block, data) in body.blocks() {
            checker.at = Location::Block(block);
            if data.spans.len() != data.statements.len() {
                checker.violation(
                    "S4",
                    format!(
                        "{} statements but {} spans",
                        data.statements.len(),
                        data.spans.len()
                    ),
                );
            }
            for (index, statement) in data.statements.iter().enumerate() {
                checker.at = Location::Statement(block, index);
                checker.statement(statement);
            }
            checker.at = Location::Terminator(block);
            checker.terminator(&data.terminator);
        }
        checker.critical();
        checker.variants();
        checker.at = Location::Body;
        checker.type_locals();
        checker.copy_kinds();
        checker.linear_kinds();
        checker.reference_positions();
        checker.reference_return();
        checker.address_temporaries();
        checker.found
    }

    fn violation(&mut self, rule: &'static str, text: String) {
        self.found.push(Violation {
            body: self.body.name.clone(),
            at: self.at,
            rule,
            text,
        });
    }

    /// S1 to S3: the locals and the blocks of the body as a whole.
    fn shape(&mut self) {
        let body = self.body;
        let wanted = 1 + body.param_count;
        match body.locals.first() {
            None => self.violation("S1", "the body has no locals, not even `_0`".to_owned()),
            Some(decl) if decl.ty != body.ret => self.violation(
                "S1",
                format!(
                    "`_0` has type `{}` but the body returns `{}`",
                    decl.ty, body.ret
                ),
            ),
            Some(_) => {}
        }
        if !body.locals.is_empty() && body.locals.len() < wanted {
            self.violation(
                "S1",
                format!(
                    "{} parameters but only {} locals besides `_0`",
                    body.param_count,
                    body.locals.len() - 1
                ),
            );
        }
        if body.external {
            if !body.blocks.is_empty() {
                self.violation(
                    "S2",
                    format!("an external body has {} blocks", body.blocks.len()),
                );
            }
            if body.locals.len() > wanted {
                self.violation(
                    "S2",
                    format!(
                        "an external body has {} locals besides `_0` and its parameters",
                        body.locals.len() - wanted
                    ),
                );
            }
        } else if body.blocks.is_empty() {
            self.violation("S2", "the body has no blocks".to_owned());
        }
        // A naked body with no block at all was reported by S2.
        if body.naked && (body.external || !body.blocks.is_empty()) {
            self.naked();
        }
    }

    /// S3. That the assembly ends in `noreturn` is S9's.
    fn naked(&mut self) {
        let body = self.body;
        let Some(first) = body.blocks.first() else {
            self.violation("S3", "a naked body has no block".to_owned());
            return;
        };
        if body.blocks.len() != 1 {
            self.violation(
                "S3",
                format!("a naked body has {} blocks, not one", body.blocks.len()),
            );
        }
        let start = BasicBlock::START;
        if !first.statements.is_empty() {
            self.at = Location::Block(start);
            self.violation(
                "S3",
                format!("a naked body has {} statements", first.statements.len()),
            );
        }
        if first.terminator.asm().is_none() {
            self.at = Location::Terminator(start);
            self.violation("S3", "a naked body does not end in `asm`".to_owned());
        }
        self.at = Location::Body;
    }

    /// Whether `local` exists; S7 otherwise.
    fn local(&mut self, local: Local, what: &str) -> bool {
        let exists = (local.0 as usize) < self.body.locals.len();
        if !exists {
            self.violation(
                "S7",
                format!(
                    "{what} names `{local}`, but the body has {} locals",
                    self.body.locals.len()
                ),
            );
        }
        exists
    }

    /// E1: when a `switch` tests the tag of an enum with payloads, each case
    /// is the stored value of exactly one variant of the enum (ADR 0104).
    /// The analysis of linearity tells the variant of an edge by it.
    fn variant_cases(&mut self, discr: &Operand, cases: &[(u64, BasicBlock)]) {
        let Operand::Copy(place) = discr else {
            return;
        };
        let [head @ .., PlaceElem::Tag] = place.projection else {
            return;
        };
        let Some(decl) = self.body.locals.get(place.local.0 as usize) else {
            return;
        };
        let mut ty = decl.ty;
        for elem in head {
            match project(ty, elem) {
                Ok(next) => ty = next,
                Err(_) => return,
            }
        }
        let Ty::Enum(e) = ty else {
            return;
        };
        let Some(variants) = e.def().variants.get() else {
            return;
        };
        for &(value, _) in cases {
            let named = (variants.iter())
                .filter(|variant| variant.value.get() == Some(&value))
                .count();
            if named != 1 {
                self.violation(
                    "E1",
                    format!(
                        "the case {value:#x} is the value of {named} variants of `{ty}`, not one"
                    ),
                );
            }
        }
    }

    /// S7, T1 and T2 for a place: its type and whether accessing it is
    /// volatile, if its base exists and every projection applies to the type
    /// before it. Each index local that exists, the two bounds of a
    /// `Subslice` included, is checked for T2, whatever became of the walk; the
    /// walk stops at the first projection that does not apply.
    fn place(&mut self, place: Place) -> Option<Typed> {
        let mut typed = self.local(place.local, "a place").then(|| Typed {
            ty: self.body.locals[place.local.0 as usize].ty,
            volatile: false,
            register: false,
        });
        for elem in place.projection {
            let indexes = match elem {
                PlaceElem::Offset(index)
                | PlaceElem::Index(index)
                | PlaceElem::Element(_, index) => [Some(*index), None],
                PlaceElem::Subslice(from, to) => [Some(*from), Some(*to)],
                PlaceElem::Deref
                | PlaceElem::ConstIndex(_)
                | PlaceElem::ConstSubslice(..)
                | PlaceElem::Field(_)
                | PlaceElem::ConstElement(..)
                | PlaceElem::Tag
                | PlaceElem::Payload { .. } => [None, None],
            };
            for index in indexes.into_iter().flatten() {
                if self.local(index, "a projection")
                    && self.local_ty(index) != Some(Ty::Int(IntTy::Usize))
                {
                    self.violation(
                        "T2",
                        format!(
                            "the index `{index}` has type `{}`, not `usize`",
                            self.body.locals[index.0 as usize].ty
                        ),
                    );
                }
            }
            if let Some(from) = typed {
                typed = match project(from.ty, elem) {
                    Ok(ty) => Some(Typed {
                        ty,
                        volatile: volatile_after(from, elem),
                        register: register_after(from, elem, ty),
                    }),
                    Err(text) => {
                        self.violation("T1", text);
                        None
                    }
                };
            }
        }
        typed
    }

    fn local_ty(&self, local: Local) -> Option<Ty> {
        self.body.locals.get(local.0 as usize).map(|decl| decl.ty)
    }

    /// T3 and T4 for a place read or written whole. Its type, if it is a
    /// type of values, which T5 and T9 rely on.
    fn whole(&mut self, typed: Option<Typed>, verb: &str) -> Option<Ty> {
        let typed = typed?;
        if matches!(typed.ty, Ty::Never | Ty::Slice(_) | Ty::Peripheral(_)) {
            self.violation(
                "T3",
                format!(
                    "a place of type `{}`, which has no value, is {verb}",
                    typed.ty
                ),
            );
            return None;
        }
        if typed.volatile && typed.ty.is_aggregate() {
            self.violation(
                "T4",
                format!(
                    "a volatile place of type `{}`, an aggregate, is {verb}",
                    typed.ty
                ),
            );
        }
        Some(typed.ty)
    }

    /// A place that is read: S7, T1 to T4. Its type, if a value.
    fn read(&mut self, place: Place) -> Option<Ty> {
        let typed = self.place(place);
        self.whole(typed, "read")
    }

    /// A place that is written whole: the checks of a read, and S8.
    fn written(&mut self, place: Place, how: &str) -> Option<Ty> {
        let typed = self.place(place);
        self.constant_write(place, how);
        self.shared_write(place, how);
        self.whole(typed, "written")
    }

    /// R2: a place that is written, borrowed `&mut` or given to `&raw mut`
    /// (`how` says which) does not go through the `Deref` of a shared
    /// reference. A projection T1 rejected leaves nothing to judge.
    fn shared_write(&mut self, place: Place, how: &str) {
        let Some(mut ty) = self.local_ty(place.local) else {
            return;
        };
        for elem in place.projection {
            if let (PlaceElem::Deref, Ty::Ref(r)) = (elem, ty)
                && !r.mutable
            {
                self.violation(
                    "R2",
                    format!(
                        "{how} the place `{place}`, which goes through the shared reference `{ty}`"
                    ),
                );
                return;
            }
            match project(ty, elem) {
                Ok(next) => ty = next,
                Err(_) => return,
            }
        }
    }

    /// R3: the place of a `Ref` is a local followed by `Field`, `Index`,
    /// `ConstIndex`, `Subslice`, `ConstSubslice`, `Element`, `ConstElement`,
    /// `Deref` and `Offset` projections only (ADR 0112).
    fn ref_place(&mut self, place: Place) {
        for elem in place.projection {
            match elem {
                PlaceElem::Field(_)
                | PlaceElem::Index(_)
                | PlaceElem::ConstIndex(_)
                | PlaceElem::Subslice(..)
                | PlaceElem::ConstSubslice(..)
                | PlaceElem::Element(..)
                | PlaceElem::ConstElement(..)
                | PlaceElem::Deref
                | PlaceElem::Offset(_) => {}
                PlaceElem::Tag | PlaceElem::Payload { .. } => {
                    self.violation(
                        "R3",
                        format!("a `Ref` of a place through `{elem:?}`, not a field, an element or a dereference"),
                    );
                    break;
                }
            }
        }
    }

    /// S8: a constant local that is changed, as a place written, or taken
    /// by `&raw mut`, through no pointer. A base that does not exist was
    /// reported by S7.
    fn constant_write(&mut self, place: Place, how: &str) {
        let Some(decl) = self.body.locals.get(place.local.0 as usize) else {
            return;
        };
        let through_pointer = place
            .projection
            .iter()
            .any(|elem| matches!(elem, PlaceElem::Deref | PlaceElem::Offset(_)));
        if !through_pointer && decl.constant.is_some() {
            self.violation(
                "S8",
                format!(
                    "{how} the local `{}`, which holds read-only data",
                    place.local
                ),
            );
        }
    }

    /// T6 for the bits of an integer constant.
    fn int_const(&mut self, bits: u64, int: IntTy) {
        if bits & !int.mask() != 0 {
            self.violation(
                "T6",
                format!(
                    "the constant {bits:#x} has bits above the {} bits of `{int}`",
                    int.bits()
                ),
            );
        }
    }

    /// An operand: S7, T1 to T4, T6. Its type, if it is valid.
    fn operand(&mut self, operand: &Operand) -> Option<Ty> {
        match operand {
            Operand::Copy(place) => {
                let ty = self.read(*place)?;
                if !ty.is_copy() {
                    self.violation(
                        "M1",
                        format!("`copy` reads a place of the non-copy type `{ty}`"),
                    );
                }
                Some(ty)
            }
            Operand::Move(place, _) => {
                let typed = self.place(*place);
                if typed.is_some() {
                    self.move_place(*place);
                }
                let ty = self.whole(typed, "read")?;
                if ty.is_copy() {
                    self.violation(
                        "M2",
                        format!("`move` reads a place of the copy type `{ty}`"),
                    );
                }
                Some(ty)
            }
            Operand::Const(Const::Int(bits, int)) => {
                self.int_const(*bits, *int);
                Some(Ty::Int(*int))
            }
            Operand::Const(Const::Bool(_)) => Some(Ty::Bool),
            Operand::Const(Const::Unit) => Some(Ty::Unit),
            Operand::Const(Const::Static(s)) => {
                self.static_named(*s, "an operand");
                Some(s.def().address_ty())
            }
            Operand::Const(Const::Peripheral(p)) => {
                self.peripheral_named(*p);
                Some(p.def().address_ty())
            }
            Operand::Const(Const::Type(..)) => Some(Ty::Type),
        }
    }

    /// M3 for the place of a `move`, whose projections T1 accepted: a local
    /// not bound to read-only data, followed by `Field` and `Payload`
    /// projections only.
    fn move_place(&mut self, place: Place) {
        let constant = self
            .body
            .locals
            .get(place.local.0 as usize)
            .is_some_and(|decl| decl.constant.is_some());
        if constant {
            self.violation(
                "M3",
                format!(
                    "`move` of the local `{}`, which holds read-only data",
                    place.local
                ),
            );
        }
        for elem in place.projection {
            match elem {
                PlaceElem::Field(_) | PlaceElem::Payload { .. } => {}
                PlaceElem::Deref
                | PlaceElem::Offset(_)
                | PlaceElem::Index(_)
                | PlaceElem::ConstIndex(_)
                | PlaceElem::Subslice(..)
                | PlaceElem::ConstSubslice(..)
                | PlaceElem::Element(..)
                | PlaceElem::ConstElement(..)
                | PlaceElem::Tag => {
                    self.violation(
                        "M3",
                        format!("`move` of a place through `{elem:?}`, not a field or a payload"),
                    );
                    break;
                }
            }
        }
    }

    /// Y1 (ADR 0125): the type `type` is the type of a local of a body marked
    /// `comptime` only. Every operand and place of that type then belongs to
    /// such a body too: it is a local, or a part of one, or a constant.
    fn type_locals(&mut self) {
        let body = self.body;
        if body.comptime {
            return;
        }
        for (local, decl) in body.locals() {
            if decl.ty == Ty::Type {
                self.violation(
                    "Y1",
                    format!("the local `{local}` has type `type`, in a body not marked `comptime`"),
                );
            }
        }
    }

    /// M4 for the type of every local: a struct or an enum with payloads
    /// marked copy has copy fields and payload values only, looked for
    /// through arrays, fields and payload values, each definition once.
    fn copy_kinds(&mut self) {
        let body = self.body;
        let mut seen = HashSet::new();
        for decl in &body.locals {
            self.copy_kind(decl.ty, &mut seen);
        }
    }

    fn copy_kind(&mut self, ty: Ty, seen: &mut HashSet<*const ()>) {
        // The leaked definitions, by address: a struct and an enum are told
        // apart by their type, not by the address alone.
        match ty {
            Ty::Array(elem, _) => self.copy_kind(*elem, seen),
            Ty::Struct(s) => {
                let def = s.def();
                // A struct whose fields were never set is S-rule territory
                // of its users; it has nothing to check here.
                let Some(fields) = def.fields.get() else {
                    return;
                };
                if !seen.insert(ptr::from_ref(def).cast()) {
                    return;
                }
                if def.copy && def.linear {
                    self.violation(
                        "L2",
                        format!("`{}` is marked both copy and linear", def.name),
                    );
                }
                for field in fields {
                    if def.copy && !field.ty.is_copy() {
                        self.violation(
                            "M4",
                            format!(
                                "`{}` is marked copy, but its field `{}` has the non-copy type `{}`",
                                def.name, field.name, field.ty
                            ),
                        );
                    }
                    self.copy_kind(field.ty, seen);
                }
            }
            Ty::Enum(e) => {
                let def = e.def();
                let Some(variants) = def.variants.get() else {
                    return;
                };
                if !seen.insert(ptr::from_ref(def).cast()) {
                    return;
                }
                for variant in variants {
                    for value in &variant.payload {
                        if def.copy && !value.ty.is_copy() {
                            self.violation(
                                "M4",
                                format!(
                                    "`{}` is marked copy, but the payload value {} of `{}` has the non-copy type `{}`",
                                    def.name, value.name, variant.name, value.ty
                                ),
                            );
                        }
                        self.copy_kind(value.ty, seen);
                    }
                }
            }
            Ty::Unit
            | Ty::Never
            | Ty::Bool
            | Ty::Int(_)
            | Ty::Ptr(_)
            | Ty::Ref(_)
            | Ty::Slice(_)
            | Ty::Peripheral(_)
            | Ty::Type => {}
        }
    }

    /// L3 for the type of every local: it reaches no array or slice of linear
    /// elements, through arrays, slices, fields, payload values and the
    /// pointees of pointers, each definition once.
    fn linear_kinds(&mut self) {
        let body = self.body;
        let mut seen = HashSet::new();
        for (local, decl) in body.locals() {
            let mut found = Vec::new();
            linear_arrays(decl.ty, &mut seen, &mut found);
            for (array, elem) in found {
                self.violation(
                    "L3",
                    format!(
                        "the local `{local}` of type `{}` reaches `{array}`, whose elements have the linear type `{elem}`",
                        decl.ty
                    ),
                );
            }
        }
    }

    /// R1 for the type of every local, `_0` included: a reference is the
    /// type of a local, and of the return place, but no type reaches one
    /// below its top, through arrays, slices, fields, payload values,
    /// pointees and referents, each definition once (ADR 0118). By it a place
    /// of a reference type is a whole local.
    fn reference_positions(&mut self) {
        let body = self.body;
        let mut seen = HashSet::new();
        for (local, decl) in body.locals() {
            let mut found = Vec::new();
            references_below(decl.ty, &mut seen, &mut found);
            for reference in found {
                self.violation(
                    "R1",
                    format!(
                        "the local `{local}` of type `{}` reaches the reference `{reference}`",
                        decl.ty
                    ),
                );
            }
        }
    }

    /// R5, once per body, an external one included, read off the signature:
    /// when the return type is a reference, at most one parameter has a
    /// reference type; when it is a `&mut`, that parameter exists and is a
    /// `&mut`; when no parameter is a reference, the return type is a shared
    /// reference that is not volatile (ADR 0118). Every call to such a body
    /// then has at most one reference argument, the one the result is tied
    /// to. One fault is one violation: the clauses on the tied parameter are
    /// judged only when there is at most one, and the clause on a body with
    /// none is judged for a shared result, since a `&mut` result with none
    /// already broke the second clause. A body short of locals for its
    /// parameters was reported by S1.
    fn reference_return(&mut self) {
        let body = self.body;
        let Ty::Ref(ret) = body.ret else {
            return;
        };
        let Some(params) = body.locals.get(1..=body.param_count) else {
            return;
        };
        let references: Vec<(usize, Ty)> = params
            .iter()
            .enumerate()
            .filter(|(_, decl)| matches!(decl.ty, Ty::Ref(_)))
            .map(|(index, decl)| (index + 1, decl.ty))
            .collect();
        let shape = if ret.mutable { "`&mut`" } else { "shared" };
        match references.as_slice() {
            [] if ret.mutable => self.violation(
                "R5",
                format!(
                    "the body returns the `&mut` reference `{}`, but has no reference parameter to tie it to",
                    body.ret
                ),
            ),
            [] if ret.volatile => self.violation(
                "R5",
                format!(
                    "the body returns the volatile reference `{}`, but has no reference parameter to tie it to",
                    body.ret
                ),
            ),
            [] => {}
            &[(index, ty)] => {
                if ret.mutable && !matches!(ty, Ty::Ref(r) if r.mutable) {
                    self.violation(
                        "R5",
                        format!(
                            "the body returns the `&mut` reference `{}`, but its one reference parameter `_{index}` is the shared reference `{ty}`",
                            body.ret
                        ),
                    );
                }
            }
            many => {
                let named: Vec<String> = many
                    .iter()
                    .map(|(index, ty)| format!("`_{index}` ({ty})"))
                    .collect();
                self.violation(
                    "R5",
                    format!(
                        "the body returns the {shape} reference `{}`, but has {} reference parameters ({}), where at most one is allowed",
                        body.ret,
                        many.len(),
                        named.join(", ")
                    ),
                );
            }
        }
    }

    /// R4: a local assigned the address of a static or a peripheral
    /// (`Use(const static S)` or `Use(const peripheral P)`) is a temporary: it
    /// has no name, is neither a parameter nor the return place, no other
    /// statement, call destination or `asm` output writes it, and no `Ref` or
    /// `AddressOf` takes its own place. The analyses read `(*_t)` as the
    /// static or peripheral `_t` holds the address of (ADR 0112).
    fn address_temporaries(&mut self) {
        let body = self.body;
        let mut addressed: Vec<Local> = Vec::new();
        // The writes of whole locals, and the borrows of whole locals, in the
        // order of the body.
        let mut written: Vec<(Local, Location)> = Vec::new();
        let mut taken: Vec<(Local, Location)> = Vec::new();
        for (block, data) in body.blocks() {
            for (index, statement) in data.statements.iter().enumerate() {
                let at = Location::Statement(block, index);
                match statement {
                    Statement::Assign(dest, rvalue) => {
                        if dest.projection.is_empty() {
                            written.push((dest.local, at));
                            if matches!(
                                rvalue,
                                Rvalue::Use(Operand::Const(
                                    Const::Static(_) | Const::Peripheral(_)
                                ))
                            ) && !addressed.contains(&dest.local)
                            {
                                addressed.push(dest.local);
                            }
                        }
                        if let Rvalue::Ref { place, .. } | Rvalue::AddressOf { place, .. } = rvalue
                            && place.projection.is_empty()
                        {
                            taken.push((place.local, at));
                        }
                    }
                    Statement::Call {
                        dest: Some(dest), ..
                    } if dest.projection.is_empty() => written.push((dest.local, at)),
                    Statement::Call { .. }
                    | Statement::InlineAsm(_)
                    | Statement::CriticalEnter(_)
                    | Statement::CriticalExit(_)
                    | Statement::New(..)
                    | Statement::End(..) => {}
                }
                if let Some(asm) = statement.asm() {
                    asm_outputs(asm, at, &mut written);
                }
            }
            if let Some(asm) = data.terminator.asm() {
                asm_outputs(asm, Location::Terminator(block), &mut written);
            }
        }
        for &local in &addressed {
            let writes: Vec<Location> = (written.iter())
                .filter(|&&(written, _)| written == local)
                .map(|&(_, at)| at)
                .collect();
            let named = (body.locals.get(local.0 as usize)).is_some_and(|decl| decl.name.is_some())
                || local.0 as usize <= body.param_count;
            if named {
                self.at = writes[0];
                self.violation(
                    "R4",
                    format!(
                        "the local `{local}` is assigned the address of a static or a peripheral, but is named, a parameter or the return place"
                    ),
                );
            }
            for &at in &writes[1..] {
                self.at = at;
                self.violation(
                    "R4",
                    format!(
                        "the local `{local}`, which holds the address of a static or a peripheral, is written again"
                    ),
                );
            }
        }
        for &(local, at) in &taken {
            if addressed.contains(&local) {
                self.at = at;
                self.violation(
                    "R4",
                    format!(
                        "the place of the local `{local}`, which holds the address of a static or a peripheral, is borrowed or has its address taken"
                    ),
                );
            }
        }
        self.at = Location::Body;
    }

    /// P2: `s` is the static of `Mir::statics` at its id, as the same leaked
    /// definition, so that a reference left from before a renumbering is
    /// caught.
    fn static_named(&mut self, s: StaticRef, what: &str) {
        let Some(program) = self.program else {
            return;
        };
        let def = s.def();
        match program.mir.statics.get(def.id.0 as usize) {
            None => self.violation(
                "P2",
                format!(
                    "{what} names the static `{}` (id {}), but the program has {} statics",
                    def.name,
                    def.id.0,
                    program.mir.statics.len()
                ),
            ),
            Some(held) if !ptr::eq(held.def.def(), def) => self.violation(
                "P2",
                format!(
                    "{what} holds another definition of the static `{}` (id {}) than the one in `Mir::statics`, `{}`",
                    def.name,
                    def.id.0,
                    held.def.def().name
                ),
            ),
            Some(_) => {}
        }
    }

    /// P2: `p` is a peripheral of `Mir::peripherals`.
    fn peripheral_named(&mut self, p: PeripheralRef) {
        let Some(program) = self.program else {
            return;
        };
        if !program.peripherals.contains(&ptr::from_ref(p.def())) {
            self.violation(
                "P2",
                format!(
                    "an operand names the peripheral `{}`, which is not in `Mir::peripherals`",
                    p.def().name
                ),
            );
        }
    }

    /// P2: `data` is read-only data of the program.
    fn data_named(&mut self, data: DataId, what: &str) {
        let Some(program) = self.program else {
            return;
        };
        if data.0 as usize >= program.mir.data.len() {
            self.violation(
                "P2",
                format!(
                    "{what} names data {}, but the program has {} pieces",
                    data.0,
                    program.mir.data.len()
                ),
            );
        }
    }

    /// P2 for the read-only data the locals are bound to.
    fn data_of_locals(&mut self) {
        let body = self.body;
        for (local, decl) in body.locals() {
            if let Some(data) = decl.constant {
                self.data_named(data, &format!("the local `{local}`"));
            }
        }
    }

    /// P2 and P4 for a body that a call or a `sym` names; the body, if the
    /// program has it.
    fn callee(&mut self, id: BodyId, what: &str) -> Option<&'a Body> {
        let program = self.program?;
        let Some(callee) = program.mir.bodies.get(id.0 as usize) else {
            self.violation(
                "P2",
                format!(
                    "{what} names body {}, but the program has {} bodies",
                    id.0,
                    program.mir.bodies.len()
                ),
            );
            return None;
        };
        if callee.comptime && !self.body.comptime {
            self.violation(
                "P4",
                format!(
                    "{what} names `{}`, which runs only at compile time, in a body of the program",
                    callee.name
                ),
            );
        }
        Some(callee)
    }

    /// P2 to P4 for a call, whose destination and arguments are of the types
    /// given if they are valid.
    fn call(&mut self, id: BodyId, dest: Option<Ty>, args: &[Option<Ty>]) {
        let Some(callee) = self.callee(id, "a call") else {
            return;
        };
        // A callee short of locals is its own S1.
        let Some(params) = callee.locals.get(1..=callee.param_count) else {
            return;
        };
        if args.len() != params.len() {
            self.violation(
                "P3",
                format!(
                    "a call to `{}` passes {} arguments, but it has {} parameters",
                    callee.name,
                    args.len(),
                    params.len()
                ),
            );
        } else {
            for (index, (arg, param)) in args.iter().zip(params).enumerate() {
                if let Some(arg) = *arg
                    && !fits(arg, param.ty)
                {
                    self.violation(
                        "P3",
                        format!(
                            "argument {index} of a call to `{}` has type `{arg}`, which does not fit the parameter's `{}`",
                            callee.name, param.ty
                        ),
                    );
                }
            }
        }
        if let Some(dest) = dest
            && !fits(callee.ret, dest)
        {
            self.violation(
                "P3",
                format!(
                    "a call to `{}` returns `{}`, which does not fit the destination's `{dest}`",
                    callee.name, callee.ret
                ),
            );
        }
    }

    /// P2 and P8 for where a `panic` says it is, if it does.
    fn panic_site(&mut self, site: Option<PanicSite>) {
        if let Some(site) = site {
            match site.info {
                PanicInfoAt::Local(local) => {
                    self.local(local, "a panic site");
                }
                PanicInfoAt::Data(data) => self.data_named(data, "a panic site"),
            }
            self.static_named(site.file, "a panic site's file");
        }
        let Some(program) = self.program else {
            return;
        };
        // The panic function's parameter, if it takes one; a body that does
        // not exist, or has none to name, is for P2 and P5.
        let Some(panic) = program.mir.bodies.get(program.mir.panic.0 as usize) else {
            return;
        };
        let takes = panic.param_count > 0;
        match (self.body.comptime, site, takes) {
            (true, None, _) | (false, None, false) => {}
            (true, Some(_), _) => self.violation(
                "P8",
                "a `panic` of a `comptime` body carries a site, but code run at compile time never calls the panic function"
                    .to_owned(),
            ),
            (false, None, true) => self.violation(
                "P8",
                "a `panic` carries no site, but the panic function takes a parameter".to_owned(),
            ),
            (false, Some(_), false) => self.violation(
                "P8",
                "a `panic` carries a site, but the panic function takes no parameter".to_owned(),
            ),
            (false, Some(site), true) => {
                if let PanicInfoAt::Local(local) = site.info
                    && let Some(have) = self.local_ty(local)
                    && let Some(Ty::Ref(param)) = panic.locals.get(1).map(|decl| decl.ty)
                    && have != *param.referent
                {
                    self.violation(
                        "P8",
                        format!(
                            "the site is in `{local}` of type `{have}`, but the panic function's parameter refers to `{}`",
                            param.referent
                        ),
                    );
                }
            }
        }
    }

    fn statement(&mut self, statement: &Statement) {
        match statement {
            Statement::Assign(place, rvalue) => {
                let dest = self.written(*place, "an assignment writes");
                self.linear_write(*place, dest, "an assignment");
                self.rvalue(rvalue, dest);
            }
            Statement::Call { dest, callee, args } => {
                let dest = dest.and_then(|place| {
                    let ty = self.written(place, "a call's destination is");
                    self.linear_write(place, ty, "a call's destination");
                    ty
                });
                let args: Vec<Option<Ty>> = args.iter().map(|arg| self.operand(arg)).collect();
                self.call(*callee, dest, &args);
            }
            Statement::InlineAsm(asm) => self.asm(asm, false),
            Statement::CriticalEnter(local) | Statement::CriticalExit(local) => {
                self.critical_local(*local);
            }
            Statement::New(place, _) => self.linear_place(*place, "`new`"),
            Statement::End(place, _) => self.linear_place(*place, "`end`"),
        }
    }

    /// L1: the place of `new` and of `end` is a local not bound to read-only data,
    /// followed by `Field` and `Payload` projections only, of a struct
    /// marked linear. `what` names the statement.
    fn linear_place(&mut self, place: Place, what: &str) {
        let typed = self.place(place);
        let constant = (self.body.locals.get(place.local.0 as usize))
            .is_some_and(|decl| decl.constant.is_some());
        if constant {
            self.violation(
                "L1",
                format!(
                    "{what} of the local `{}`, which holds read-only data",
                    place.local
                ),
            );
        }
        for (at, elem) in place.projection.iter().enumerate() {
            match elem {
                PlaceElem::Field(_) | PlaceElem::Payload { .. } => {}
                PlaceElem::Deref
                | PlaceElem::Offset(_)
                | PlaceElem::Index(_)
                | PlaceElem::ConstIndex(_)
                | PlaceElem::Subslice(..)
                | PlaceElem::ConstSubslice(..)
                | PlaceElem::Element(..)
                | PlaceElem::ConstElement(..)
                | PlaceElem::Tag => {
                    // The place up to the projection, in the form of the dump.
                    let through = Place {
                        local: place.local,
                        projection: &place.projection[..=at],
                    };
                    self.violation(
                        "L1",
                        format!("{what} of a place through `{through}`, not a field or a payload"),
                    );
                    break;
                }
            }
        }
        // A projection T1 rejected leaves no type to judge.
        if let Some(typed) = typed
            && !matches!(typed.ty, Ty::Struct(s) if s.def().linear)
        {
            self.violation(
                "L1",
                format!(
                    "{what} of a place of type `{}`, not a struct marked linear",
                    typed.ty
                ),
            );
        }
    }

    /// L4: what `how` writes to `place`, of type `ty` if it is a valid type
    /// of values, goes through a pointer and is linear, where it could never
    /// be moved out again. An array of linear elements is L3's.
    fn linear_write(&mut self, place: Place, ty: Option<Ty>, how: &str) {
        if let Some(ty) = ty
            && place.is_indirect()
            && ty.is_linear_outside_arrays()
        {
            self.violation(
                "L4",
                format!("{how} writes a value of the linear type `{ty}` through a pointer"),
            );
        }
    }

    /// S7 and T2 for the local of a `critical` statement.
    fn critical_local(&mut self, local: Local) {
        if self.local(local, "a `critical` statement")
            && self.local_ty(local) != Some(Ty::Int(IntTy::U32))
        {
            self.violation(
                "T2",
                format!(
                    "the local `{local}` of a `critical` statement has type `{}`, not `u32`",
                    self.body.locals[local.0 as usize].ty
                ),
            );
        }
    }

    /// T5: a type that does not fit the place's, or an operand the rvalue
    /// does not apply to.
    fn fit(&mut self, what: &str, ty: Ty, dest: Option<Ty>) {
        if let Some(dest) = dest
            && !fits(ty, dest)
        {
            self.violation(
                "T5",
                format!("{what} has type `{ty}`, which does not fit the place's `{dest}`"),
            );
        }
    }

    /// An assignment's rvalue, and T5 against the type of the place it goes
    /// to, if that is a valid type of values.
    fn rvalue(&mut self, rvalue: &Rvalue, dest: Option<Ty>) {
        match rvalue {
            Rvalue::Use(operand) => {
                let Some(ty) = self.operand(operand) else {
                    return;
                };
                // A raw slice into a raw slice of the same elements, whatever
                // the mutability and volatility (ADR 0031). A reference to a
                // slice fits only its own type (ADR 0109, T5).
                let slices = raw_slice_elem(ty).is_some()
                    && dest.is_some_and(|dest| raw_slice_elem(dest) == raw_slice_elem(ty));
                if !slices {
                    self.fit("`use`", ty, dest);
                }
            }
            Rvalue::Unary(op, operand) => {
                let Some(ty) = self.operand(operand) else {
                    return;
                };
                let applies = match op {
                    UnOp::Neg => matches!(ty, Ty::Int(int) if int.is_signed()),
                    UnOp::Not => matches!(ty, Ty::Int(_) | Ty::Bool),
                };
                if applies {
                    self.fit("a unary operation", ty, dest);
                } else {
                    self.violation(
                        "T5",
                        format!("`{op:?}` does not apply to an operand of type `{ty}`"),
                    );
                }
            }
            Rvalue::Binary(op, lhs, rhs) => {
                let lhs = self.operand(lhs);
                let rhs = self.operand(rhs);
                let (Some(lhs), Some(rhs)) = (lhs, rhs) else {
                    return;
                };
                self.binary(*op, lhs, rhs, dest);
            }
            Rvalue::Cast(operand, target) => {
                let Some(from) = self.operand(operand) else {
                    return;
                };
                // The one cast whose sides are slices: a reference to a slice
                // to the raw slice of its mutability and elements (ADR 0109).
                if let Ty::Ref(r) = from
                    && let Ty::Slice(elem) = r.referent
                    && let Ty::Ptr(to) = target
                    && to.pointee == &Ty::Slice(elem)
                    && to.mutable == r.mutable
                    && to.volatile == r.volatile
                {
                    self.fit("a cast", *target, dest);
                } else if from.is_aggregate() || target.is_aggregate() {
                    self.violation(
                        "T5",
                        format!("a cast from `{from}` to `{target}`, one of them an aggregate"),
                    );
                } else if from == Ty::Type || *target == Ty::Type {
                    self.violation(
                        "T5",
                        format!("a cast from `{from}` to `{target}`, one of them a type"),
                    );
                } else if let Ty::Ref(_) = target {
                    self.violation(
                        "T5",
                        format!("a cast from `{from}` to the reference `{target}`"),
                    );
                } else if let Ty::Ref(_) = from
                    && !matches!(target, Ty::Ptr(ptr) if thin(ptr))
                {
                    self.violation(
                        "T5",
                        format!("a cast from the reference `{from}` to `{target}`, not a thin raw pointer"),
                    );
                } else {
                    self.fit("a cast", *target, dest);
                }
            }
            Rvalue::AddressOf {
                mutable: true,
                place,
            } => {
                let typed = self.place(*place);
                self.constant_write(*place, "`&raw mut` takes");
                self.shared_write(*place, "`&raw mut` takes");
                self.address_of(true, typed, dest);
            }
            Rvalue::AddressOf {
                mutable: false,
                place,
            } => {
                let typed = self.place(*place);
                self.address_of(false, typed, dest);
            }
            Rvalue::Ref { mutable, place } => {
                let typed = self.place(*place);
                if *mutable {
                    self.constant_write(*place, "`&mut` takes");
                    self.shared_write(*place, "`&mut` takes");
                }
                self.ref_place(*place);
                self.borrow(*mutable, typed, dest);
            }
            Rvalue::Slice { ptr, len } => {
                let ptr = self.operand(ptr);
                let len = self.operand(len);
                if let Some(len) = len
                    && len != Ty::Int(IntTy::Usize)
                {
                    self.violation("T5", format!("a slice's length has type `{len}`"));
                }
                let Some(ptr) = ptr else {
                    return;
                };
                let Ty::Ptr(from) = ptr else {
                    self.violation("T5", format!("a slice is made from `{ptr}`, no pointer"));
                    return;
                };
                if !thin(&from) {
                    self.violation("T5", format!("a slice is made from `{ptr}`, not thin"));
                    return;
                }
                let Some(dest) = dest else {
                    return;
                };
                let by_elem = |elem: Ty| raw_slice_elem(dest) == Some(elem);
                let elements = by_elem(*from.pointee)
                    || matches!(from.pointee, Ty::Array(elem, _) if by_elem(**elem));
                if !elements {
                    self.violation(
                        "T5",
                        format!("a slice made from `{ptr}` does not fit the place's `{dest}`"),
                    );
                }
            }
            Rvalue::TypeQuery(query, operand) => {
                let name = query.name();
                if let Some(ty) = self.operand(operand)
                    && ty != Ty::Type
                {
                    self.violation("T5", format!("`{name}` takes a type, not `{ty}`"));
                }
                self.fit(&format!("`{name}`"), Ty::Bool, dest);
            }
            Rvalue::MemberQuery {
                query, ty, index, ..
            } => {
                let name = query.name();
                if let Some(found) = self.operand(ty)
                    && found != Ty::Type
                {
                    self.violation("T5", format!("`{name}` takes a type, not `{found}`"));
                }
                match index {
                    Some(index) if query.takes_index() => {
                        if let Some(found) = self.operand(index)
                            && found != Ty::Int(IntTy::Usize)
                        {
                            self.violation(
                                "T5",
                                format!("`{name}` takes the number of a parameter, not `{found}`"),
                            );
                        }
                    }
                    None if !query.takes_index() => {}
                    _ => self.violation(
                        "T5",
                        format!("`{name}` takes the number of a parameter if it is `fn_param`"),
                    ),
                }
                let gives = match query.answer() {
                    MemberAnswer::Bool => Ty::Bool,
                    MemberAnswer::Type => Ty::Type,
                    MemberAnswer::Count => Ty::Int(IntTy::Usize),
                };
                self.fit(&format!("`{name}`"), gives, dest);
            }
            Rvalue::MakeType(form, operands) => {
                let wanted = match form {
                    super::TypeForm::Made { .. } => 0,
                    super::TypeForm::Result => 2,
                    _ => 1,
                };
                if operands.len() != wanted {
                    self.violation(
                        "T5",
                        format!("`{form:?}` takes {wanted} types, not {}", operands.len()),
                    );
                }
                for operand in operands {
                    if let Some(ty) = self.operand(operand)
                        && ty != Ty::Type
                    {
                        self.violation("T5", format!("a type is made from `{ty}`, no type"));
                    }
                }
                self.fit("a type made", Ty::Type, dest);
            }
            Rvalue::SliceAddress(place) => {
                let Some(typed) = self.place(*place) else {
                    return;
                };
                if let Ty::Slice(_) = typed.ty {
                    self.unsized_operand("the address", typed.ty);
                    return;
                }
                match typed.ty.slice_address_ty() {
                    Some(address) => self.fit("a slice's address", address, dest),
                    None => self.violation(
                        "T5",
                        format!("the address of `{}`, which is no slice", typed.ty),
                    ),
                }
            }
            Rvalue::SliceLen(place) => {
                let Some(typed) = self.place(*place) else {
                    return;
                };
                if let Ty::Slice(_) = typed.ty {
                    self.unsized_operand("the length", typed.ty);
                } else if typed.ty.slice_elem().is_some() {
                    self.fit("a slice's length", Ty::Int(IntTy::Usize), dest);
                } else {
                    self.violation(
                        "T5",
                        format!("the length of `{}`, which is no slice", typed.ty),
                    );
                }
            }
        }
    }

    /// U1: `SliceAddress` and `SliceLen` read a slice, not the place of type
    /// `[T]` that one points to or refers to (ADR 0109). The operands and
    /// destinations that name such a place are T3's.
    fn unsized_operand(&mut self, what: &str, ty: Ty) {
        self.violation(
            "U1",
            format!("{what} of a place of type `{ty}`, which only `Index`, a sub-slice, `Ref` and `AddressOf` use"),
        );
    }

    /// T5 for a binary operation on operands of valid types.
    fn binary(&mut self, op: BinOp, lhs: Ty, rhs: Ty, dest: Option<Ty>) {
        let symbol = op.symbol();
        if op.is_shift() {
            if matches!((lhs, rhs), (Ty::Int(_), Ty::Int(_))) {
                self.fit("a shift", lhs, dest);
            } else {
                self.violation(
                    "T5",
                    format!("`{symbol}` applies to integers, not `{lhs}` and `{rhs}`"),
                );
            }
        } else if op.is_comparison() {
            let one_type = fits(lhs, rhs) || fits(rhs, lhs);
            let comparable = match lhs {
                Ty::Int(_) => true,
                Ty::Bool => matches!(op, BinOp::Eq | BinOp::Ne),
                Ty::Ptr(ptr) => thin(&ptr),
                Ty::Unit
                | Ty::Never
                | Ty::Array(..)
                | Ty::Slice(_)
                | Ty::Struct(_)
                | Ty::Enum(_)
                | Ty::Peripheral(_) => false,
                // Types are told apart, never ordered (ADR 0125).
                Ty::Type => matches!(op, BinOp::Eq | BinOp::Ne),
                // Neither the values nor the addresses are meant (ADR 0105).
                Ty::Ref(_) => false,
            };
            if one_type && comparable {
                self.fit("a comparison", Ty::Bool, dest);
            } else {
                self.violation(
                    "T5",
                    format!("`{symbol}` does not compare `{lhs}` with `{rhs}`"),
                );
            }
        } else {
            let applies = lhs == rhs
                && match lhs {
                    Ty::Int(_) => true,
                    Ty::Bool => op.is_bitwise(),
                    _ => false,
                };
            if applies {
                self.fit("an arithmetic operation", lhs, dest);
            } else {
                self.violation(
                    "T5",
                    format!("`{symbol}` does not apply to `{lhs}` and `{rhs}`"),
                );
            }
        }
    }

    /// T5 for `&raw const` and `&raw mut` of a place of type `typed.ty`: a
    /// pointer to it that is not volatile, `*const` if written so.
    fn address_of(&mut self, mutable: bool, typed: Option<Typed>, dest: Option<Ty>) {
        let (Some(typed), Some(dest)) = (typed, dest) else {
            return;
        };
        let fits = matches!(
            dest,
            Ty::Ptr(ptr) if ptr.pointee == &typed.ty && !ptr.volatile && (mutable || !ptr.mutable)
        );
        if !fits {
            let how = if mutable { "mut" } else { "const" };
            self.violation(
                "T5",
                format!(
                    "`&raw {how}` of a place of type `{}` does not fit the place's `{dest}`",
                    typed.ty
                ),
            );
        }
    }

    /// T5 for `&place` and `&mut place` of a place of type `typed.ty`: the
    /// reference to it, `&mut` if written so, volatile exactly when the place
    /// is, and not a register. A peripheral, a cluster and an element of a
    /// cluster array have a peripheral type, and are not registers (ADR 0110,
    /// 0112); a register is reached through one with its access mode, so a
    /// place that is a register or part of one is rejected, whatever its
    /// type. A `&mut` does not fit a `&` place: the conversion is a `Ref`
    /// (ADR 0107), and a volatile reference fits only the same volatile
    /// reference type.
    fn borrow(&mut self, mutable: bool, typed: Option<Typed>, dest: Option<Ty>) {
        let Some(typed) = typed else {
            return;
        };
        let how = if mutable { "&mut" } else { "&" };
        if typed.register {
            self.violation(
                "T5",
                format!("`{how}` of a register, a place of type `{}`", typed.ty),
            );
            return;
        }
        let Some(dest) = dest else {
            return;
        };
        let fits = matches!(
            dest,
            Ty::Ref(r) if r.referent == &typed.ty
                && r.mutable == mutable
                && r.volatile == typed.reference_volatile()
        );
        if !fits {
            let volatile = if typed.reference_volatile() {
                " volatile"
            } else {
                ""
            };
            self.violation(
                "T5",
                format!(
                    "`{how}` of a{volatile} place of type `{}` does not fit the place's `{dest}`",
                    typed.ty
                ),
            );
        }
    }

    fn terminator(&mut self, terminator: &Terminator) {
        let blocks = self.body.blocks.len();
        for next in terminator.successors() {
            if next == BasicBlock::START {
                self.violation("S5", "a terminator jumps to `bb0`".to_owned());
            } else if next.0 as usize >= blocks {
                self.violation(
                    "S5",
                    format!("a terminator jumps to {next}, but the body has {blocks} blocks"),
                );
            }
        }
        match terminator {
            Terminator::Goto(_) | Terminator::Unreachable => {}
            Terminator::If { cond, .. } => {
                if let Some(ty) = self.operand(cond)
                    && ty != Ty::Bool
                {
                    self.violation("T7", format!("`if` tests `{ty}`, not `bool`"));
                }
            }
            Terminator::Switch { discr, cases, .. } => {
                if let Some(ty) = self.operand(discr) {
                    self.switch(ty, cases);
                    self.variant_cases(discr, cases);
                }
            }
            Terminator::Return => {
                if self.body.ret == Ty::Never {
                    self.violation("S6", "a body that returns `!` has a `return`".to_owned());
                }
            }
            Terminator::Panic(cause, site) => {
                match cause {
                    PanicCause::AssertionFailed(Some((message, _))) => {
                        if let Some(ty) = self.operand(message) {
                            let is_message = ty.slice_elem() == Some(Ty::Int(IntTy::U8))
                                && matches!(ty, Ty::Ref(r) if !r.mutable && !r.volatile);
                            if !is_message {
                                self.violation(
                                    "T8",
                                    format!(
                                        "the message of an `assert` has type `{ty}`, not `&[u8]`"
                                    ),
                                );
                            }
                        }
                    }
                    PanicCause::AssertionFailed(None)
                    | PanicCause::DivisionByZero
                    | PanicCause::IndexOutOfBounds
                    | PanicCause::NoVariant
                    | PanicCause::FieldOutOfRange
                    | PanicCause::LoopVariant => {}
                }
                self.panic_site(*site);
            }
            Terminator::InlineAsm(asm) => self.asm(asm, true),
        }
    }

    /// C1 to C3: walks the blocks reached from `bb0`, giving each the stack
    /// of `critical_enter` locals open at its start and comparing it at every
    /// edge into it. A block nothing reaches is not looked at (ADR 0093), and
    /// an edge to a block that does not exist or to `bb0` was reported by S5.
    /// A block whose stack another edge contradicts is walked once, with the
    /// stack of the first edge found, so that one fault is one violation.
    fn critical(&mut self) {
        let body = self.body;
        if body.blocks.is_empty() {
            return;
        }
        let mut entry: Vec<Option<Vec<Local>>> = vec![None; body.blocks.len()];
        entry[0] = Some(Vec::new());
        let mut work = vec![BasicBlock::START];
        while let Some(block) = work.pop() {
            let Some(mut open) = entry[block.0 as usize].clone() else {
                continue;
            };
            let data = &body.blocks[block.0 as usize];
            for (index, statement) in data.statements.iter().enumerate() {
                self.at = Location::Statement(block, index);
                match statement {
                    Statement::CriticalEnter(local) => open.push(*local),
                    Statement::CriticalExit(local) => self.critical_exit(&mut open, *local),
                    Statement::Assign(..)
                    | Statement::Call { .. }
                    | Statement::InlineAsm(_)
                    | Statement::New(..)
                    | Statement::End(..) => {}
                }
            }
            self.at = Location::Terminator(block);
            if matches!(data.terminator, Terminator::Return) && !open.is_empty() {
                self.violation(
                    "C3",
                    format!("a `return` with {} `critical` blocks open", open.len()),
                );
            }
            for next in data.terminator.successors() {
                if next == BasicBlock::START {
                    continue;
                }
                let Some(slot) = entry.get_mut(next.0 as usize) else {
                    continue;
                };
                match slot {
                    None => {
                        *slot = Some(open.clone());
                        work.push(next);
                    }
                    Some(first) if *first != open => {
                        let text = format!(
                            "{next} is entered with the open blocks {} and with {}",
                            stack(first),
                            stack(&open)
                        );
                        self.violation("C1", text);
                    }
                    Some(_) => {}
                }
            }
        }
        self.at = Location::Body;
    }

    /// V1: every block that ends in the panic of a loop variant is the
    /// `FAILED` of a check that `mir::variants` finds. What it reports is the
    /// part of the rule that the code around the block breaks.
    fn variants(&mut self) {
        for (failed, found) in variants::checks(self.body) {
            if let Err(text) = found {
                self.at = Location::Terminator(failed);
                self.violation("V1", text);
            }
        }
        self.at = Location::Body;
    }

    /// C2 for a `critical_exit` of `local` with the blocks `open`. The walk
    /// goes on from a stack that makes one fault one violation: an exit of a
    /// local open further down closes it and the blocks above it (the likely
    /// fault is the exits of the inner ones that are missing), and an exit of
    /// a local that is not open closes nothing. When `local` does not exist S7
    /// spoke already, and that it is not open is not reported again; at depth
    /// 0 it is, since that is a fault of its own.
    fn critical_exit(&mut self, open: &mut Vec<Local>, local: Local) {
        let Some(&top) = open.last() else {
            self.violation(
                "C2",
                format!("`critical_exit {local}` with no `critical` block open"),
            );
            return;
        };
        let exists = (local.0 as usize) < self.body.locals.len();
        match open.iter().rposition(|&was| was == local) {
            Some(position) if position + 1 == open.len() => {
                open.pop();
            }
            Some(position) => {
                open.truncate(position);
                self.violation(
                    "C2",
                    format!("`critical_exit {local}` while the innermost open block is `{top}`"),
                );
            }
            None if exists => self.violation(
                "C2",
                format!(
                    "`critical_exit {local}` of a local that is not open, the innermost open block is `{top}`"
                ),
            ),
            None => {}
        }
    }

    /// T7 for the cases of a `switch` on a value of type `ty`.
    fn switch(&mut self, ty: Ty, cases: &[(u64, BasicBlock)]) {
        let mask = match ty {
            Ty::Int(int) => int.mask(),
            Ty::Bool => 1,
            Ty::Unit
            | Ty::Never
            | Ty::Ptr(_)
            | Ty::Ref(_)
            | Ty::Array(..)
            | Ty::Slice(_)
            | Ty::Struct(_)
            | Ty::Enum(_)
            | Ty::Peripheral(_)
            | Ty::Type => {
                self.violation(
                    "T7",
                    format!("`switch` tests `{ty}`, not an integer or `bool`"),
                );
                return;
            }
        };
        let mut seen = HashSet::new();
        for &(value, _) in cases {
            if value & !mask != 0 {
                self.violation(
                    "T7",
                    format!(
                        "the case {value:#x} does not fit the {} bits tested",
                        mask.count_ones()
                    ),
                );
            } else if !seen.insert(value) {
                self.violation("T7", format!("the case {value:#x} appears twice"));
            }
        }
    }

    /// S7 to S9, T6 and T9 for an `asm`, a statement or a terminator.
    fn asm(&mut self, asm: &InlineAsm, terminator: bool) {
        let noreturn = asm.options.noreturn;
        if terminator && !noreturn {
            self.violation("S9", "an `asm` terminator lacks `noreturn`".to_owned());
        }
        if !terminator && noreturn {
            self.violation("S9", "an `asm` statement has `noreturn`".to_owned());
        }
        for piece in &asm.pieces {
            match piece {
                AsmPiece::Operand(index) if *index >= asm.operands.len() => self.violation(
                    "S9",
                    format!(
                        "a placeholder names operand {index}, but the `asm` has {}",
                        asm.operands.len()
                    ),
                ),
                AsmPiece::Operand(_) | AsmPiece::Text(_) => {}
            }
        }
        for operand in &asm.operands {
            match &operand.kind {
                AsmOperandKind::In(value) => {
                    let ty = self.operand(value);
                    self.asm_value(ty, "an `asm` input");
                }
                AsmOperandKind::Out { place, .. } => {
                    if let Some(place) = place {
                        let ty = self.written(*place, "an `asm` output is");
                        self.linear_write(*place, ty, "an `asm` output");
                        self.asm_value(ty, "an `asm` output");
                    }
                }
                AsmOperandKind::InOut { input, place } => {
                    let ty = self.operand(input);
                    self.asm_value(ty, "an `asm` input");
                    if let Some(place) = place {
                        let ty = self.written(*place, "an `asm` output is");
                        self.linear_write(*place, ty, "an `asm` output");
                        self.asm_value(ty, "an `asm` output");
                    }
                }
                AsmOperandKind::Sym(AsmSym::Body(id)) => {
                    self.callee(*id, "an `asm` `sym`");
                }
                AsmOperandKind::Sym(AsmSym::Static(s)) => self.static_named(*s, "an `asm` `sym`"),
                AsmOperandKind::Const(bits, int) => self.int_const(*bits, *int),
            }
        }
    }

    /// T9: an integer of at most 32 bits or a thin pointer.
    fn asm_value(&mut self, ty: Option<Ty>, what: &str) {
        let Some(ty) = ty else {
            return;
        };
        let allowed = match ty {
            Ty::Int(int) => int.bits() <= 32,
            Ty::Ptr(ptr) => thin(&ptr),
            Ty::Unit
            | Ty::Never
            | Ty::Bool
            | Ty::Ref(_)
            | Ty::Array(..)
            | Ty::Slice(_)
            | Ty::Struct(_)
            | Ty::Enum(_)
            | Ty::Peripheral(_)
            | Ty::Type => false,
        };
        if !allowed {
            self.violation(
                "T9",
                format!(
                    "{what} has type `{ty}`, not an integer of at most 32 bits or a thin pointer"
                ),
            );
        }
    }
}

/// Adds to `written` the whole locals the outputs of `asm` write, at `at`.
fn asm_outputs(asm: &InlineAsm, at: Location, written: &mut Vec<(Local, Location)>) {
    for operand in &asm.operands {
        match &operand.kind {
            AsmOperandKind::Out {
                place: Some(place), ..
            }
            | AsmOperandKind::InOut {
                place: Some(place), ..
            } if place.projection.is_empty() => written.push((place.local, at)),
            AsmOperandKind::In(_)
            | AsmOperandKind::Out { .. }
            | AsmOperandKind::InOut { .. }
            | AsmOperandKind::Sym(_)
            | AsmOperandKind::Const(..) => {}
        }
    }
}

/// What a body is for in the program, which fixes the shape it must have
/// (P4, P5).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Entry,
    Panic,
    Reset,
    CriticalEnter,
    CriticalExit,
    Handler,
}

/// The rules of the program that do not look inside a body: the roles bodies
/// have (P2, P4, P5), the vector table (P2), statics (P6, P7) and read-only
/// data (P7). The rules that do are the `Checker`'s, which ran on each body.
struct Rules<'a> {
    mir: &'a Mir,
    /// The violations that concern no body.
    whole: Vec<Violation>,
    /// The violations of each body, by index, as the `Checker` found them.
    bodies: Vec<Vec<Violation>>,
}

impl Rules<'_> {
    /// A violation of what `subject` describes, which is no body.
    fn of(&mut self, subject: &str, rule: &'static str, text: String) {
        self.whole.push(Violation {
            body: subject.to_owned(),
            at: Location::Program,
            rule,
            text,
        });
    }

    /// A violation of the body at `index`, as a whole.
    fn of_body(&mut self, index: usize, rule: &'static str, text: String) {
        let violation = Violation {
            body: self.mir.bodies[index].name.clone(),
            at: Location::Body,
            rule,
            text,
        };
        self.bodies[index].push(violation);
    }

    /// P2, P4 and P5 for `entry`, `panic`, `reset`, the two functions of a
    /// `critical` block and the handlers.
    fn roles(&mut self) {
        let mir = self.mir;
        let mut roles = vec![
            (Role::Entry, "`entry`".to_owned(), mir.entry),
            (Role::Panic, "`panic`".to_owned(), mir.panic),
        ];
        roles.extend(mir.reset.map(|id| (Role::Reset, "`reset`".to_owned(), id)));
        roles.extend(
            (mir.critical_enter).map(|id| (Role::CriticalEnter, "`critical_enter`".to_owned(), id)),
        );
        roles.extend(
            (mir.critical_exit).map(|id| (Role::CriticalExit, "`critical_exit`".to_owned(), id)),
        );
        for handler in &mir.handlers {
            let what = format!("the handler of `{}`", handler.vector);
            roles.push((Role::Handler, what, handler.body));
        }
        for (role, what, id) in roles {
            self.role(role, &what, id);
        }
    }

    fn role(&mut self, role: Role, what: &str, id: BodyId) {
        let Some(body) = self.mir.bodies.get(id.0 as usize) else {
            let text = format!(
                "{what} is body {}, but the program has {} bodies",
                id.0,
                self.mir.bodies.len()
            );
            self.of("the program", "P2", text);
            return;
        };
        let index = id.0 as usize;
        let params = body.param_count;
        let first = body.locals.get(1).map(|decl| decl.ty);
        let runs = !matches!(role, Role::CriticalEnter | Role::CriticalExit);
        if runs && body.comptime {
            self.of_body(
                index,
                "P4",
                format!("{what} runs only at compile time, but it is part of the program"),
            );
        }
        let mut wrong = Vec::new();
        let never = matches!(role, Role::Entry | Role::Panic);
        if never && body.ret != Ty::Never {
            wrong.push(format!("{what} returns `{}`, not `!`", body.ret));
        }
        match role {
            Role::Entry | Role::Handler | Role::CriticalEnter if params != 0 => {
                wrong.push(format!("{what} takes {params} parameters, not none"));
            }
            Role::Panic if params > 1 => {
                wrong.push(format!("{what} takes {params} parameters, not none or one"));
            }
            Role::Panic
                if params == 1
                    && !matches!(first, Some(Ty::Ref(r)) if !matches!(r.referent, Ty::Slice(_))) =>
            {
                wrong.push(format!(
                    "{what} takes a parameter of type `{}`, not a thin reference",
                    first.map_or("?".to_owned(), |ty| ty.to_string())
                ));
            }
            Role::CriticalExit if params != 1 => {
                wrong.push(format!("{what} takes {params} parameters, not one"));
            }
            Role::CriticalExit if first != Some(Ty::Int(IntTy::U32)) => {
                wrong.push(format!("{what} takes a parameter that is not a `u32`"));
            }
            Role::Entry
            | Role::Panic
            | Role::Reset
            | Role::CriticalEnter
            | Role::CriticalExit
            | Role::Handler => {}
        }
        if role == Role::CriticalEnter && body.ret != Ty::Int(IntTy::U32) {
            wrong.push(format!("{what} returns `{}`, not `u32`", body.ret));
        }
        for text in wrong {
            self.of_body(index, "P5", text);
        }
    }

    /// P2 for the words of the vector table and its default handlers.
    fn vector_table(&mut self) {
        let mir = self.mir;
        let Some(table) = &mir.vector_table else {
            return;
        };
        for (index, word) in table.words.iter().enumerate() {
            match word {
                VectorWord::Handler(id) if id.0 as usize >= mir.bodies.len() => {
                    let text = format!(
                        "word {index} is the handler body {}, but the program has {} bodies",
                        id.0,
                        mir.bodies.len()
                    );
                    self.of("the vector table", "P2", text);
                }
                VectorWord::Default(default) if *default >= table.defaults.len() => {
                    let text = format!(
                        "word {index} is the default handler {default}, but the table has {}",
                        table.defaults.len()
                    );
                    self.of("the vector table", "P2", text);
                }
                VectorWord::Handler(_)
                | VectorWord::Default(_)
                | VectorWord::StackEnd
                | VectorWord::Reset
                | VectorWord::Reserved => {}
            }
        }
        for default in &table.defaults {
            if let Some(info) = default.info
                && info.0 as usize >= mir.data.len()
            {
                let text = format!(
                    "its information is data {}, but the program has {} pieces",
                    info.0,
                    mir.data.len()
                );
                self.of(&format!("default handler `{}`", default.symbol), "P2", text);
            }
        }
    }

    /// The size of the static at `id`, if it exists and has a type of values.
    fn static_size(&self, id: usize) -> Option<u64> {
        let ty = self.mir.statics.get(id)?.def.def().ty;
        values(ty).then(|| ty.layout().size)
    }

    /// L3 for the type of a static: it is not linear, and reaches no array
    /// or slice of linear elements (see `linear_kinds`). An array of linear
    /// elements is reported as such, and not also as a linear type.
    fn linear_static(&mut self, subject: &str, ty: Ty, seen: &mut HashSet<*const ()>) {
        if ty.is_linear_outside_arrays() {
            let text = format!("its type `{ty}` is linear");
            self.of(subject, "L3", text);
        }
        let mut found = Vec::new();
        linear_arrays(ty, seen, &mut found);
        for (array, elem) in found {
            let text = format!(
                "its type `{ty}` reaches `{array}`, whose elements have the linear type `{elem}`"
            );
            self.of(subject, "L3", text);
        }
    }

    /// R1 for the type of a static: it is not a reference, and reaches none
    /// (see `reference_positions`).
    fn reference_static(&mut self, subject: &str, ty: Ty, seen: &mut HashSet<*const ()>) {
        // One fault, whatever the reference reaches.
        if let Ty::Ref(_) = ty {
            let text = format!("its type `{ty}` is a reference");
            self.of(subject, "R1", text);
            return;
        }
        let mut found = Vec::new();
        references_below(ty, seen, &mut found);
        for reference in found {
            let text = format!("its type `{ty}` reaches the reference `{reference}`");
            self.of(subject, "R1", text);
        }
    }

    /// P6 and P7 for the statics, and P2 for the targets of their relocations.
    fn statics(&mut self) {
        let mir = self.mir;
        let mut seen = HashSet::new();
        let mut seen_references = HashSet::new();
        for (index, held) in mir.statics.iter().enumerate() {
            let def = held.def.def();
            let subject = format!("static `{}`", def.name);
            self.linear_static(&subject, def.ty, &mut seen);
            self.reference_static(&subject, def.ty, &mut seen_references);
            if def.id.0 as usize != index {
                let text = format!("its id is {}, but it is at index {index}", def.id.0);
                self.of(&subject, "P6", text);
            }
            let size = self.static_size(index);
            if size.is_none() {
                let text = format!("its type `{}` is not a type of values", def.ty);
                self.of(&subject, "P6", text);
            }
            if def.external {
                if !held.bytes.is_empty() {
                    let text = format!("it is external but has {} bytes", held.bytes.len());
                    self.of(&subject, "P6", text);
                }
            } else if let Some(size) = size
                && held.bytes.len() as u64 != size
            {
                let text = format!(
                    "it has {} bytes, but its type `{}` has size {size}",
                    held.bytes.len(),
                    def.ty
                );
                self.of(&subject, "P6", text);
            }
            self.relocations(&subject, held.bytes.len(), &held.relocations);
        }
    }

    /// P7 for the read-only data, and P2 for the targets of its relocations.
    fn data(&mut self) {
        let mir = self.mir;
        for (
            index,
            ConstData {
                bytes, relocations, ..
            },
        ) in mir.data.iter().enumerate()
        {
            self.relocations(&format!("data {index}"), bytes.len(), relocations);
        }
    }

    /// P2 and P7 for the relocations of `subject`, which has `len` bytes.
    fn relocations(&mut self, subject: &str, len: usize, relocations: &[Relocation]) {
        for relocation in relocations {
            let target = relocation.target.0 as usize;
            let end = u64::from(relocation.offset) + target::POINTER_BYTES;
            if end > len as u64 {
                let text = format!(
                    "the relocation at {} ends at byte {end}, past its {len} bytes",
                    relocation.offset
                );
                self.of(subject, "P7", text);
            }
            if target >= self.mir.statics.len() {
                let text = format!(
                    "the relocation at {} points to static {target}, but the program has {}",
                    relocation.offset,
                    self.mir.statics.len()
                );
                self.of(subject, "P2", text);
            } else if let Some(size) = self.static_size(target)
                && u64::from(relocation.addend) > size
            {
                let text = format!(
                    "the relocation at {} has addend {}, past the {size} bytes of its target",
                    relocation.offset, relocation.addend
                );
                self.of(subject, "P7", text);
            }
        }
    }
}

/// L3: appends to `found`, each with the type of its elements, the arrays and
/// slices of linear elements that `ty` reaches, through arrays, slices,
/// fields, payload values and the pointees of pointers. The structs and enums
/// in `seen` were looked into already. An array whose elements are arrays is
/// reported at the inner one, so that a fault is one violation.
fn linear_arrays(ty: Ty, seen: &mut HashSet<*const ()>, found: &mut Vec<(Ty, Ty)>) {
    match ty {
        Ty::Array(elem, _) | Ty::Slice(elem) => {
            linear_arrays(*elem, seen, found);
            if elem.is_linear_outside_arrays() {
                found.push((ty, *elem));
            }
        }
        Ty::Ptr(ptr) => linear_arrays(*ptr.pointee, seen, found),
        Ty::Ref(r) => linear_arrays(*r.referent, seen, found),
        Ty::Struct(s) => {
            let def = s.def();
            let Some(fields) = def.fields.get() else {
                return;
            };
            if seen.insert(ptr::from_ref(def).cast()) {
                for field in fields {
                    linear_arrays(field.ty, seen, found);
                }
            }
        }
        Ty::Enum(e) => {
            let def = e.def();
            let Some(variants) = def.variants.get() else {
                return;
            };
            if seen.insert(ptr::from_ref(def).cast()) {
                for value in variants.iter().flat_map(|variant| &variant.payload) {
                    linear_arrays(value.ty, seen, found);
                }
            }
        }
        Ty::Unit | Ty::Never | Ty::Bool | Ty::Int(_) | Ty::Peripheral(_) | Ty::Type => {}
    }
}

/// R1: appends to `found` the references that `ty` reaches, through arrays,
/// slices, fields, payload values, pointees and referents: a reference below
/// the top of a type is never the type of anything. A reference is not looked
/// into past the first one met. The structs and enums in `seen` were looked
/// into already.
fn references_below(ty: Ty, seen: &mut HashSet<*const ()>, found: &mut Vec<Ty>) {
    match ty {
        Ty::Array(elem, _) | Ty::Slice(elem) => reference_part(*elem, seen, found),
        Ty::Ptr(ptr) => reference_part(*ptr.pointee, seen, found),
        Ty::Ref(r) => reference_part(*r.referent, seen, found),
        Ty::Struct(s) => {
            let def = s.def();
            let Some(fields) = def.fields.get() else {
                return;
            };
            if seen.insert(ptr::from_ref(def).cast()) {
                for field in fields {
                    reference_part(field.ty, seen, found);
                }
            }
        }
        Ty::Enum(e) => {
            let def = e.def();
            let Some(variants) = def.variants.get() else {
                return;
            };
            if seen.insert(ptr::from_ref(def).cast()) {
                for value in variants.iter().flat_map(|variant| &variant.payload) {
                    reference_part(value.ty, seen, found);
                }
            }
        }
        Ty::Unit | Ty::Never | Ty::Bool | Ty::Int(_) | Ty::Peripheral(_) | Ty::Type => {}
    }
}

/// A part of a type, for `references_below`: found if it is a reference,
/// looked into otherwise.
fn reference_part(part: Ty, seen: &mut HashSet<*const ()>, found: &mut Vec<Ty>) {
    if let Ty::Ref(_) = part {
        found.push(part);
    } else {
        references_below(part, seen, found);
    }
}

/// Whether a static of this type is a type of values (as in T3) of a size:
/// not `!`, `[T]` or a peripheral type, nor an array of the last two.
fn values(ty: Ty) -> bool {
    match ty {
        // No memory holds a type (ADR 0125).
        Ty::Never | Ty::Slice(_) | Ty::Peripheral(_) | Ty::Type => false,
        Ty::Array(item, _) => values(*item),
        Ty::Unit
        | Ty::Bool
        | Ty::Int(_)
        | Ty::Ptr(_)
        | Ty::Ref(_)
        | Ty::Struct(_)
        | Ty::Enum(_) => true,
    }
}

/// A place's type, whether accessing it is volatile, and whether it is a
/// register or part of one.
#[derive(Clone, Copy)]
struct Typed {
    ty: Ty,
    volatile: bool,
    register: bool,
}

impl Typed {
    /// Whether a reference to the place is volatile (ADR 0110, 0112): when
    /// the place is, except a peripheral or a cluster, whose registers are
    /// volatile whatever reaches them, and whose reference is written without
    /// the word.
    fn reference_volatile(self) -> bool {
        self.volatile && !matches!(self.ty, Ty::Peripheral(_))
    }
}

/// Whether `from` fits a place of type `to` (ADR 0095, "Types"): the same
/// type, or `*mut T` where `*const T` is wanted, ADR 0024's conversion.
fn fits(from: Ty, to: Ty) -> bool {
    match (from, to) {
        (Ty::Ptr(from), Ty::Ptr(to)) => {
            from.pointee == to.pointee
                && from.volatile == to.volatile
                && (from.mutable || !to.mutable)
        }
        _ => from == to,
    }
}

/// Whether accessing the place after `elem` is volatile, as code generation
/// decides it (`address` in `src/codegen/mod.rs`, `Builder::is_volatile`):
/// the last pointer or reference dereferenced sets it (ADR 0110), a register
/// of a peripheral type makes it so.
fn volatile_after(from: Typed, elem: &PlaceElem) -> bool {
    match (elem, from.ty) {
        (PlaceElem::Deref | PlaceElem::Offset(_), Ty::Ptr(ptr)) => ptr.volatile,
        (PlaceElem::Deref, Ty::Ref(r)) => r.volatile,
        (
            PlaceElem::Field(_) | PlaceElem::Element(..) | PlaceElem::ConstElement(..),
            Ty::Peripheral(_),
        ) => true,
        _ => from.volatile,
    }
}

/// Whether the place after `elem`, of type `ty`, is a register or part of
/// one (ADR 0112, T5): a projection applied to a peripheral type that gives
/// another type, since a cluster and an element of a cluster array have a
/// peripheral type. What a pointer or a reference leads to is no register.
fn register_after(from: Typed, elem: &PlaceElem, ty: Ty) -> bool {
    match (elem, from.ty) {
        (PlaceElem::Deref | PlaceElem::Offset(_), Ty::Ptr(_) | Ty::Ref(_)) => false,
        (
            PlaceElem::Field(_) | PlaceElem::Element(..) | PlaceElem::ConstElement(..),
            Ty::Peripheral(_),
        ) => !matches!(ty, Ty::Peripheral(_)),
        _ => from.register,
    }
}

/// T1: the type of a place after one more projection, or what is wrong. It
/// reads the definitions without the accessors that panic when something is
/// missing. Every `PlaceElem` is named, so that a new one fails to compile
/// here.
fn project(ty: Ty, elem: &PlaceElem) -> Result<Ty, String> {
    let wrong = || -> Result<Ty, String> { Err(format!("`{elem:?}` does not apply to `{ty}`")) };
    match elem {
        PlaceElem::Deref => match ty {
            Ty::Ptr(ptr) => Ok(*ptr.pointee),
            Ty::Ref(r) => Ok(*r.referent),
            _ => wrong(),
        },
        PlaceElem::Offset(_) => match ty {
            Ty::Ptr(ptr) if matches!(ptr.pointee, Ty::Slice(_) | Ty::Peripheral(_)) => Err(
                format!("`Offset` of `{ty}`, a pointer to a type with no size"),
            ),
            Ty::Ptr(ptr) => Ok(*ptr.pointee),
            _ => wrong(),
        },
        PlaceElem::Index(_) => match ty {
            Ty::Array(item, _) | Ty::Slice(item) => Ok(*item),
            _ => wrong(),
        },
        PlaceElem::ConstIndex(index) => match ty {
            Ty::Array(item, len) if *index < len => Ok(*item),
            Ty::Array(_, len) => Err(format!(
                "`ConstIndex({index})` of `{ty}`, of {len} elements"
            )),
            _ => wrong(),
        },
        PlaceElem::Subslice(..) => match ty {
            Ty::Array(item, _) | Ty::Slice(item) => Ok(Ty::Slice(item)),
            _ => wrong(),
        },
        PlaceElem::ConstSubslice(from, to) => match ty {
            Ty::Array(item, len) if from <= to && *to <= len => Ok(Ty::Slice(item)),
            Ty::Array(_, len) => Err(format!(
                "`ConstSubslice({from}, {to})` of `{ty}`, of {len} elements: it needs `from <= to <= {len}`"
            )),
            _ => wrong(),
        },
        PlaceElem::Field(index) => match ty {
            Ty::Struct(s) => {
                let fields = s.def().fields.get();
                let field = fields.and_then(|fields| fields.get(*index as usize));
                field
                    .map(|field| field.ty)
                    .ok_or_else(|| format!("`Field({index})` of `{ty}`, which has no such field"))
            }
            Ty::Peripheral(p) => match entry(p, *index)? {
                (ty, None) => Ok(ty),
                (_, Some(_)) => Err(format!(
                    "`Field({index})` of `{p:?}`, an entry that is an array"
                )),
            },
            _ => wrong(),
        },
        PlaceElem::Element(entry_index, _) | PlaceElem::ConstElement(entry_index, _) => {
            let Ty::Peripheral(p) = ty else {
                return wrong();
            };
            match entry(p, *entry_index)? {
                (_, None) => Err(format!("`{elem:?}` of `{p:?}`, an entry that is no array")),
                (ty, Some((len, _))) => match elem {
                    PlaceElem::ConstElement(_, index) if *index >= len => {
                        Err(format!("`{elem:?}` of `{p:?}`, an entry of {len} elements"))
                    }
                    _ => Ok(ty),
                },
            }
        }
        PlaceElem::Tag => match ty {
            Ty::Enum(e) => Ok(Ty::Int(e.def().int)),
            _ => wrong(),
        },
        PlaceElem::Payload { variant, index } => match ty {
            Ty::Enum(e) => {
                let variants = e.def().variants.get();
                let value = variants
                    .and_then(|variants| variants.get(*variant as usize))
                    .and_then(|variant| variant.payload.get(*index as usize));
                value.map(|value| value.ty).ok_or_else(|| {
                    format!("`Payload {{ variant: {variant}, index: {index} }}` of `{ty}`, which has no such value")
                })
            }
            _ => wrong(),
        },
    }
}

/// An entry of a peripheral type: its element type, and its length and step
/// if it is an array (ADR 0064).
fn entry(p: PeripheralTypeRef, index: u32) -> Result<(Ty, Option<(u64, u64)>), String> {
    let def = p.def();
    let register = def
        .registers
        .get(index as usize)
        .ok_or_else(|| format!("`{}` has no entry {index}", def.name))?;
    let layout = def
        .layout()
        .ok_or_else(|| format!("`{}` has no layout", def.name))?;
    let array = layout.arrays.get(index as usize).copied().flatten();
    Ok((register.ty, array))
}

/// A stack of open blocks, as `[_2, _5]` (outermost first).
fn stack(open: &[Local]) -> String {
    let locals: Vec<String> = open.iter().map(ToString::to_string).collect();
    format!("[{}]", locals.join(", "))
}

/// The element type of a raw slice, `*const [T]` or `*mut [T]`; a reference
/// to a slice has none, since it fits only its own type (ADR 0109, T5).
fn raw_slice_elem(ty: Ty) -> Option<Ty> {
    match ty {
        Ty::Ptr(_) => ty.slice_elem(),
        _ => None,
    }
}

/// A pointer to a sized type, or to a slice's elements: one address.
fn thin(ptr: &Ptr) -> bool {
    !matches!(ptr.pointee, Ty::Slice(_))
}

mod tests;
