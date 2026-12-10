//! The check of a loop variant in MIR (ADR 0155, "The check in MIR"): the
//! blocks and the locals that ADR 0154 makes of `decreases`, found from the
//! block that ends in the panic, for the validator (the rule V1), and later
//! for the proof and for the removal of a proved check.
//!
//! The names of the blocks are those of the ADR: `ENTER` ends with
//! `first = const true; last = const 0; goto HEAD`; `HEAD` is where each
//! iteration starts, and may be `TEST`, which ends with
//! `now = ..; if copy first -> [true: STORE, false: COMPARE]`; `COMPARE` holds
//! `d = Lt(copy now, copy last)` and `if copy d -> [true: PASSED, false:
//! FAILED]`; `PASSED` is a `goto STORE`; `FAILED` is the panic; `STORE` starts
//! with `last = copy now; first = const false`.

use super::{
    AsmOperandKind, BasicBlock, BinOp, Body, BodyId, Const, DataId, Local, Mir, Operand,
    PanicCause, PanicInfoAt, Place, Rvalue, Statement, Terminator, Ty, validate,
};
use crate::span::Span;

/// The check of one loop variant: where it is and what it uses.
#[derive(Clone, Copy, Debug)]
pub struct VariantCheck {
    pub enter: BasicBlock,
    pub head: BasicBlock,
    pub test: BasicBlock,
    pub compare: BasicBlock,
    pub passed: BasicBlock,
    pub failed: BasicBlock,
    pub store: BasicBlock,
    pub first: Local,
    pub last: Local,
    pub now: Local,
    /// The word `decreases`, where the check is located (ADR 0154): the span
    /// of the terminator of `FAILED`.
    pub at: Span,
}

/// Every block of the body that ends in the panic of a loop variant, with the
/// check found from it, or what is wrong with the code around it.
pub fn checks(body: &Body) -> Vec<(BasicBlock, Result<VariantCheck, String>)> {
    body.blocks()
        .filter(|(_, data)| {
            matches!(
                data.terminator,
                Terminator::Panic(PanicCause::LoopVariant, _)
            )
        })
        .map(|(block, _)| (block, VariantCheck::find(body, block)))
        .collect()
}

impl VariantCheck {
    /// The check whose `FAILED` is `failed`, if the code around it is what
    /// ADR 0155 says (the seven parts of the rule V1); otherwise what part is
    /// not. It never panics, whatever the body holds: the validator runs it on
    /// a body that other rules may have found invalid.
    pub fn find(body: &Body, failed: BasicBlock) -> Result<VariantCheck, String> {
        let get = |block: BasicBlock| {
            body.blocks
                .get(block.0 as usize)
                .ok_or_else(|| format!("{block} is no block of the body"))
        };
        let failed_data = get(failed)?;
        if !matches!(
            failed_data.terminator,
            Terminator::Panic(PanicCause::LoopVariant, _)
        ) {
            return Err(format!("{failed} does not end in a loop variant's panic"));
        }
        let preds = predecessors(body);

        // 1. `FAILED` is reached from `COMPARE` alone, which is reached from
        // `TEST` alone.
        let compare = sole(&preds, failed, "FAILED")?;
        let compare_data = get(compare)?;
        let [
            Statement::Assign(d, Rvalue::Binary(BinOp::Lt, Operand::Copy(lhs), Operand::Copy(rhs))),
        ] = compare_data.statements.as_slice()
        else {
            return Err(format!(
                "COMPARE {compare} does not hold the one statement `d = Lt(copy now, copy last)`"
            ));
        };
        let (Some(d), Some(now), Some(last)) = (plain(*d), plain(*lhs), plain(*rhs)) else {
            return Err(format!(
                "COMPARE {compare} compares places that are not whole locals"
            ));
        };
        let Terminator::If {
            cond: Operand::Copy(cond),
            then: passed,
            else_,
        } = compare_data.terminator
        else {
            return Err(format!(
                "COMPARE {compare} does not end in `if copy d -> [true: PASSED, false: FAILED]`"
            ));
        };
        if plain(cond) != Some(d) || else_ != failed {
            return Err(format!(
                "COMPARE {compare} does not end in `if copy d -> [true: PASSED, false: FAILED]`"
            ));
        }
        let test = sole(&preds, compare, "COMPARE")?;

        // 3. `TEST` ends in the assignment to `now` and the `if` on `first`.
        let test_data = get(test)?;
        let Terminator::If {
            cond: Operand::Copy(first),
            then: store,
            else_,
        } = test_data.terminator
        else {
            return Err(format!(
                "TEST {test} does not end in `if copy first -> [true: STORE, false: COMPARE]`"
            ));
        };
        let Some(first) = plain(first) else {
            return Err(format!("TEST {test} tests a place that is no whole local"));
        };
        if else_ != compare {
            return Err(format!(
                "TEST {test} does not end in `if copy first -> [true: STORE, false: COMPARE]`"
            ));
        }
        let assigns_now = matches!(
            test_data.statements.last(),
            Some(Statement::Assign(place, _)) if plain(*place) == Some(now)
        );
        if !assigns_now {
            return Err(format!(
                "TEST {test} does not end in an assignment to `now`, {now}"
            ));
        }

        // 2. `PASSED` is reached from `COMPARE` alone and only goes to
        // `STORE`.
        if preds
            .get(passed.0 as usize)
            .is_none_or(|from| *from != [compare])
        {
            return Err(format!("PASSED {passed} is reached from more than COMPARE"));
        }
        let passed_data = get(passed)?;
        if !passed_data.statements.is_empty() || passed_data.terminator != Terminator::Goto(store) {
            return Err(format!(
                "PASSED {passed} holds more than `goto STORE`, {store}"
            ));
        }

        // 4. `STORE` is reached from `TEST` and `PASSED` alone, and starts
        // with `last = copy now; first = const false`.
        let store_preds = preds.get(store.0 as usize).map_or(&[][..], Vec::as_slice);
        if store_preds.len() != 2 || !store_preds.contains(&test) || !store_preds.contains(&passed)
        {
            return Err(format!(
                "STORE {store} is reached from more than TEST and PASSED, or not from both"
            ));
        }
        let store_data = get(store)?;
        let [
            Statement::Assign(to_last, Rvalue::Use(Operand::Copy(from_now))),
            Statement::Assign(to_first, Rvalue::Use(Operand::Const(Const::Bool(false)))),
            ..,
        ] = store_data.statements.as_slice()
        else {
            return Err(format!(
                "STORE {store} does not start with `last = copy now; first = const false`"
            ));
        };
        if plain(*to_last) != Some(last)
            || plain(*from_now) != Some(now)
            || plain(*to_first) != Some(first)
        {
            return Err(format!(
                "STORE {store} does not start with `last = copy now; first = const false`, \
                 with the locals of the check"
            ));
        }

        // The seven blocks, and the three locals, are what they are called.
        let blocks = [failed, compare, passed, test, store];
        if (1..blocks.len()).any(|i| blocks[..i].contains(&blocks[i])) {
            return Err("FAILED, COMPARE, PASSED, TEST and STORE are not five blocks".to_owned());
        }
        if first == last || first == now || last == now || d == first || d == last || d == now {
            return Err(format!(
                "{first}, {last}, {now} and {d} are not four locals"
            ));
        }
        let ty = |local: Local| body.locals.get(local.0 as usize).map(|decl| decl.ty);
        let unsigned = matches!(ty(now), Some(Ty::Int(int)) if !int.is_signed());
        if ty(first) != Some(Ty::Bool) || ty(d) != Some(Ty::Bool) {
            return Err(format!("{first} and {d} are not `bool`s"));
        }
        if !unsigned || ty(last) != ty(now) {
            return Err(format!("{now} and {last} are not of one unsigned type"));
        }

        // 5. `first` and `last` are written in `STORE`, and as the last two
        // statements of one other block, which goes to `HEAD`.
        let writes = writes(body);
        let written = |local: Local| -> Vec<(BasicBlock, usize)> {
            writes
                .iter()
                .filter(|(l, _, _)| *l == local)
                .map(|&(_, block, index)| (block, index))
                .collect()
        };
        let first_writes = written(first);
        let last_writes = written(last);
        let others: Vec<(BasicBlock, usize)> = first_writes
            .iter()
            .copied()
            .filter(|&at| at != (store, 1))
            .collect();
        let (&[(enter, at)], 2, 2) = (others.as_slice(), first_writes.len(), last_writes.len())
        else {
            return Err(format!(
                "`first`, {first}, is written in {} places and `last`, {last}, in {}: \
                 they are written in STORE {store} and in one other block",
                first_writes.len(),
                last_writes.len()
            ));
        };
        let enter_data = get(enter)?;
        let at_end = at + 2 == enter_data.statements.len();
        let sets_both = matches!(
            enter_data.statements.get(at..),
            Some([
                Statement::Assign(to_first, Rvalue::Use(Operand::Const(Const::Bool(true)))),
                Statement::Assign(to_last, Rvalue::Use(Operand::Const(Const::Int(0, _)))),
            ]) if plain(*to_first) == Some(first) && plain(*to_last) == Some(last)
        );
        if enter == store
            || !at_end
            || !sets_both
            || !last_writes.contains(&(store, 0))
            || !last_writes.contains(&(enter, at + 1))
        {
            return Err(
                "`first` and `last` are not set where the loop is entered, by the last \
                 two statements `first = const true; last = const 0` of a block"
                    .to_owned(),
            );
        }
        let Terminator::Goto(head) = enter_data.terminator else {
            return Err(format!(
                "ENTER {enter}, which sets `first` and `last`, does not end in a `goto`"
            ));
        };
        if get(head).is_err() {
            return Err(format!("ENTER {enter} goes to {head}, which is no block"));
        }

        // 6. Nothing takes the address of the three locals.
        for data in &body.blocks {
            for statement in &data.statements {
                if let Statement::Assign(
                    _,
                    Rvalue::AddressOf { place, .. } | Rvalue::Ref { place, .. },
                ) = statement
                    && [first, last, now].contains(&place.local)
                {
                    return Err(format!("the address of {} is taken", place.local));
                }
            }
        }

        // 7. Every path to `TEST`, from the start of the body or from
        // `STORE`, goes through `HEAD`.
        if head != test
            && (reaches(body, BasicBlock::START, head, test) || reaches(body, store, head, test))
        {
            return Err(format!(
                "TEST {test} is reached by a path that does not go through HEAD {head}"
            ));
        }

        Ok(VariantCheck {
            enter,
            head,
            test,
            compare,
            passed,
            failed,
            store,
            first,
            last,
            now,
            at: failed_data.terminator_span,
        })
    }
}

impl Mir {
    /// Removes the checks of loop variants that were proved (ADR 0155,
    /// "Removing a check"), each named by its body and its `FAILED` block: the
    /// `TEST` of each ends in a `goto STORE`, `COMPARE`, `PASSED` and `FAILED`
    /// are taken out of the body and its other blocks renumbered in their
    /// order, and the `core::PanicInfo` of the check, which no other check,
    /// local or default handler uses, is taken out of the program and the
    /// other read-only data renumbered. The statics, among them the byte string
    /// that names the file, stay. The validator runs on the result. A block
    /// that is no check (`VariantCheck::find` finds none) stays as it is; it is
    /// no panic here, since `mir` does not know what the proof was.
    pub fn remove_checks(&mut self, proved: &[(BodyId, BasicBlock)]) {
        let mut infos = Vec::new();
        for (index, body) in self.bodies.iter_mut().enumerate() {
            let failed: Vec<BasicBlock> = proved
                .iter()
                .filter(|(id, _)| id.0 as usize == index)
                .map(|&(_, failed)| failed)
                .collect();
            infos.extend(body.remove_checks(&failed));
        }
        if proved.is_empty() {
            return;
        }
        self.remove_data(&infos);
        validate::assert_valid_program(self);
    }

    /// Takes out the read-only data in `candidates` that nothing uses, and
    /// renumbers the rest, in order, with what names it: a local, a check's
    /// site and a default handler's information.
    fn remove_data(&mut self, candidates: &[DataId]) {
        let mut used = vec![false; self.data.len()];
        let mut mark = |data: DataId| {
            if let Some(used) = used.get_mut(data.0 as usize) {
                *used = true;
            }
        };
        for body in &self.bodies {
            body.locals
                .iter()
                .filter_map(|local| local.constant)
                .for_each(&mut mark);
            for block in &body.blocks {
                if let Terminator::Panic(
                    _,
                    Some(super::PanicSite {
                        info: PanicInfoAt::Data(data),
                        ..
                    }),
                ) = block.terminator
                {
                    mark(data);
                }
            }
        }
        if let Some(table) = &self.vector_table {
            table
                .defaults
                .iter()
                .filter_map(|default| default.info)
                .for_each(&mut mark);
        }

        let mut dropped = vec![false; self.data.len()];
        for data in candidates {
            if let Some(dropped) = dropped.get_mut(data.0 as usize) {
                *dropped = !used[data.0 as usize];
            }
        }
        if !dropped.contains(&true) {
            return;
        }
        let mut numbers = Vec::with_capacity(dropped.len());
        let mut kept = Vec::new();
        for (data, gone) in std::mem::take(&mut self.data).into_iter().zip(&dropped) {
            numbers.push((!gone).then_some(DataId(kept.len() as u32)));
            if !gone {
                kept.push(data);
            }
        }
        self.data = kept;
        let renumbered = |data: DataId| {
            numbers
                .get(data.0 as usize)
                .copied()
                .flatten()
                .unwrap_or(data)
        };
        for body in &mut self.bodies {
            for local in &mut body.locals {
                local.constant = local.constant.map(renumbered);
            }
            body.for_each_site(&mut |site| {
                if let PanicInfoAt::Data(data) = &mut site.info {
                    *data = renumbered(*data);
                }
            });
        }
        if let Some(table) = &mut self.vector_table {
            for default in &mut table.defaults {
                default.info = default.info.map(renumbered);
            }
        }
    }
}

impl Body {
    /// `Mir::remove_checks` for the checks of this body whose `FAILED` blocks
    /// are `failed`; the data ids their panics held, which may now be unused.
    fn remove_checks(&mut self, failed: &[BasicBlock]) -> Vec<DataId> {
        // All are found before any is changed, since each find reads the
        // body.
        let found: Vec<VariantCheck> = failed
            .iter()
            .filter_map(|&block| VariantCheck::find(self, block).ok())
            .collect();
        if found.is_empty() {
            return Vec::new();
        }
        let mut gone = vec![false; self.blocks.len()];
        let mut infos = Vec::new();
        for check in &found {
            if let Some(Terminator::Panic(
                _,
                Some(super::PanicSite {
                    info: PanicInfoAt::Data(data),
                    ..
                }),
            )) = self
                .blocks
                .get(check.failed.0 as usize)
                .map(|block| block.terminator)
            {
                infos.push(data);
            }
            for block in [check.compare, check.passed, check.failed] {
                if let Some(gone) = gone.get_mut(block.0 as usize) {
                    *gone = true;
                }
            }
            if let Some(test) = self.blocks.get_mut(check.test.0 as usize) {
                test.terminator = Terminator::Goto(check.store);
            }
        }

        let mut numbers = Vec::with_capacity(gone.len());
        let mut next = 0;
        for gone in &gone {
            numbers.push((!gone).then(|| {
                next += 1;
                BasicBlock(next - 1)
            }));
        }
        let renumbered = |block: BasicBlock| {
            numbers
                .get(block.0 as usize)
                .copied()
                .flatten()
                .unwrap_or(block)
        };
        self.blocks = std::mem::take(&mut self.blocks)
            .into_iter()
            .zip(&gone)
            .filter(|(_, gone)| !**gone)
            .map(|(mut data, _)| {
                data.terminator = retarget(data.terminator, &renumbered);
                data
            })
            .collect();
        infos
    }
}

/// The terminator with each block it names replaced by `f` of it.
fn retarget(terminator: Terminator, f: &impl Fn(BasicBlock) -> BasicBlock) -> Terminator {
    match terminator {
        Terminator::Goto(next) => Terminator::Goto(f(next)),
        Terminator::If { cond, then, else_ } => Terminator::If {
            cond,
            then: f(then),
            else_: f(else_),
        },
        Terminator::Switch {
            discr,
            cases,
            otherwise,
        } => {
            let moved: Vec<(u64, BasicBlock)> = cases
                .iter()
                .map(|&(value, next)| (value, f(next)))
                .collect();
            // Leaked like the cases of MIR building, so that terminators stay
            // `Copy`; a switch whose blocks stay where they are keeps its own.
            let cases = if moved == cases {
                cases
            } else {
                Box::leak(moved.into_boxed_slice())
            };
            Terminator::Switch {
                discr,
                cases,
                otherwise: f(otherwise),
            }
        }
        Terminator::Return
        | Terminator::Unreachable
        | Terminator::Panic(..)
        | Terminator::InlineAsm(_) => terminator,
    }
}

/// The local a place is, when it has no projection.
fn plain(place: Place) -> Option<Local> {
    place.projection.is_empty().then_some(place.local)
}

/// For each block, the blocks that jump to it, each once and in the order of
/// their numbers. A jump to a block that does not exist is left out.
fn predecessors(body: &Body) -> Vec<Vec<BasicBlock>> {
    let mut preds = vec![Vec::new(); body.blocks.len()];
    for (block, data) in body.blocks() {
        for next in data.terminator.successors() {
            if let Some(list) = preds.get_mut(next.0 as usize)
                && !list.contains(&block)
            {
                list.push(block);
            }
        }
    }
    preds
}

/// The one block that jumps to `block`.
fn sole(preds: &[Vec<BasicBlock>], block: BasicBlock, what: &str) -> Result<BasicBlock, String> {
    match preds.get(block.0 as usize).map(Vec::as_slice) {
        Some(&[only]) => Ok(only),
        found => Err(format!(
            "{what} {block} is reached from {} blocks, not from one alone",
            found.map_or(0, <[BasicBlock]>::len)
        )),
    }
}

/// Whether a path from `from` reaches `target` without going through
/// `avoiding`. `from` is on the path: if it is `avoiding`, none does.
fn reaches(body: &Body, from: BasicBlock, avoiding: BasicBlock, target: BasicBlock) -> bool {
    let mut seen = vec![false; body.blocks.len()];
    let mut work = vec![from];
    while let Some(block) = work.pop() {
        if block == avoiding {
            continue;
        }
        if block == target {
            return true;
        }
        let Some(data) = body.blocks.get(block.0 as usize) else {
            continue;
        };
        if std::mem::replace(&mut seen[block.0 as usize], true) {
            continue;
        }
        work.extend(data.terminator.successors());
    }
    false
}

/// Every write of a local in the body: the local, the block and the index of
/// the statement. A write to a part of a local is a write of the local.
fn writes(body: &Body) -> Vec<(Local, BasicBlock, usize)> {
    let mut found = Vec::new();
    for (block, data) in body.blocks() {
        for (index, statement) in data.statements.iter().enumerate() {
            let mut at = |local: Local| found.push((local, block, index));
            match statement {
                Statement::Assign(place, _)
                | Statement::Call {
                    dest: Some(place), ..
                } => at(place.local),
                Statement::InlineAsm(asm) => {
                    for operand in &asm.operands {
                        match &operand.kind {
                            AsmOperandKind::Out {
                                place: Some(place), ..
                            }
                            | AsmOperandKind::InOut {
                                place: Some(place), ..
                            } => at(place.local),
                            AsmOperandKind::In(_)
                            | AsmOperandKind::Out { .. }
                            | AsmOperandKind::InOut { .. }
                            | AsmOperandKind::Sym(_)
                            | AsmOperandKind::Const(..) => {}
                        }
                    }
                }
                Statement::CriticalEnter(local) => at(*local),
                Statement::Call { dest: None, .. }
                | Statement::CriticalExit(_)
                | Statement::New(..)
                | Statement::End(..) => {}
            }
        }
    }
    found
}

#[cfg(test)]
pub(super) use tests::{loop_body, while_body};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mir::{BasicBlockData, IntTy, LocalDecl};
    use crate::span::SourceMap;

    fn span() -> Span {
        let file = SourceMap::default().add("main.ers", "");
        Span::new(file, 0, 0)
    }

    fn decl(ty: Ty) -> LocalDecl {
        LocalDecl {
            ty,
            name: None,
            constant: None,
        }
    }

    fn block(statements: Vec<Statement>, terminator: Terminator) -> BasicBlockData {
        BasicBlockData {
            spans: vec![span(); statements.len()],
            statements,
            terminator,
            terminator_span: span(),
        }
    }

    fn local(n: u32) -> Place {
        Place::local(Local(n))
    }

    fn copy(n: u32) -> Operand {
        Operand::Copy(local(n))
    }

    fn u32_const(n: u64) -> Operand {
        Operand::Const(Const::Int(n, IntTy::U32))
    }

    fn assign(n: u32, rvalue: Rvalue) -> Statement {
        Statement::Assign(local(n), rvalue)
    }

    fn bb(n: u32) -> BasicBlock {
        BasicBlock(n)
    }

    /// `fn f(_1: u32)` with locals `_2: bool` (`first`), `_3: u32` (`last`),
    /// `_4: u32` (`now`), `_5: bool` (the comparison) and `_6: bool`, and the
    /// blocks the check needs from `bb0` on, then the ones of the loop:
    ///
    /// ```text
    /// while _1 > 0 decreases _1 { _1 = _1 - 1; }
    ///
    /// bb0 ENTER   bb1 HEAD   bb2 TEST   bb3 COMPARE   bb4 PASSED
    /// bb5 STORE   bb6 FAILED   bb7 the end of the loop, which returns
    /// ```
    pub(in crate::mir) fn while_body() -> Body {
        Body {
            name: "w".to_owned(),
            span: span(),
            comptime: false,
            ret: Ty::Unit,
            param_count: 1,
            locals: vec![
                decl(Ty::Unit),
                decl(Ty::Int(IntTy::U32)),
                decl(Ty::Bool),
                decl(Ty::Int(IntTy::U32)),
                decl(Ty::Int(IntTy::U32)),
                decl(Ty::Bool),
                decl(Ty::Bool),
            ],
            blocks: while_blocks(0, 0, Terminator::Return),
            runtime: false,
            external: false,
            naked: false,
            align: None,
            stack: None,
        }
    }

    /// The eight blocks of `while_body`, numbered from `b`, with the locals
    /// of the check (`first` to the condition) numbered from `2 + l`, and the
    /// loop's variable `_1`; `exit` ends the last block, which is the end of
    /// the loop.
    pub(in crate::mir) fn while_blocks(b: u32, l: u32, exit: Terminator) -> Vec<BasicBlockData> {
        let (first, last, now, d, cond) = (2 + l, 3 + l, 4 + l, 5 + l, 6 + l);
        vec![
            block(
                vec![
                    assign(first, Rvalue::Use(Operand::Const(Const::Bool(true)))),
                    assign(last, Rvalue::Use(u32_const(0))),
                ],
                Terminator::Goto(bb(b + 1)),
            ),
            block(
                vec![assign(
                    cond,
                    Rvalue::Binary(BinOp::Gt, copy(1), u32_const(0)),
                )],
                Terminator::If {
                    cond: copy(cond),
                    then: bb(b + 2),
                    else_: bb(b + 7),
                },
            ),
            block(
                vec![assign(now, Rvalue::Use(copy(1)))],
                Terminator::If {
                    cond: copy(first),
                    then: bb(b + 5),
                    else_: bb(b + 3),
                },
            ),
            block(
                vec![assign(d, Rvalue::Binary(BinOp::Lt, copy(now), copy(last)))],
                Terminator::If {
                    cond: copy(d),
                    then: bb(b + 4),
                    else_: bb(b + 6),
                },
            ),
            block(Vec::new(), Terminator::Goto(bb(b + 5))),
            block(
                vec![
                    assign(last, Rvalue::Use(copy(now))),
                    assign(first, Rvalue::Use(Operand::Const(Const::Bool(false)))),
                    assign(1, Rvalue::Binary(BinOp::Sub, copy(1), u32_const(1))),
                ],
                Terminator::Goto(bb(b + 1)),
            ),
            block(Vec::new(), Terminator::Panic(PanicCause::LoopVariant, None)),
            block(Vec::new(), exit),
        ]
    }

    /// The same locals, for a loop whose `HEAD` is its `TEST`:
    ///
    /// ```text
    /// loop decreases _1 { _1 = _1 - 1; if _1 == 0 { break; } }
    ///
    /// bb0 ENTER   bb1 HEAD and TEST   bb2 COMPARE   bb3 PASSED
    /// bb4 STORE   bb5 FAILED   bb6 the end of the loop, which returns
    /// ```
    pub(in crate::mir) fn loop_body() -> Body {
        let mut body = while_body();
        body.blocks = vec![
            block(
                vec![
                    assign(2, Rvalue::Use(Operand::Const(Const::Bool(true)))),
                    assign(3, Rvalue::Use(u32_const(0))),
                ],
                Terminator::Goto(bb(1)),
            ),
            block(
                vec![assign(4, Rvalue::Use(copy(1)))],
                Terminator::If {
                    cond: copy(2),
                    then: bb(4),
                    else_: bb(2),
                },
            ),
            block(
                vec![assign(5, Rvalue::Binary(BinOp::Lt, copy(4), copy(3)))],
                Terminator::If {
                    cond: copy(5),
                    then: bb(3),
                    else_: bb(5),
                },
            ),
            block(Vec::new(), Terminator::Goto(bb(4))),
            block(
                vec![
                    assign(3, Rvalue::Use(copy(4))),
                    assign(2, Rvalue::Use(Operand::Const(Const::Bool(false)))),
                    assign(1, Rvalue::Binary(BinOp::Sub, copy(1), u32_const(1))),
                    assign(6, Rvalue::Binary(BinOp::Eq, copy(1), u32_const(0))),
                ],
                Terminator::If {
                    cond: copy(6),
                    then: bb(6),
                    else_: bb(1),
                },
            ),
            block(Vec::new(), Terminator::Panic(PanicCause::LoopVariant, None)),
            block(Vec::new(), Terminator::Return),
        ];
        body
    }

    #[test]
    fn the_check_of_a_while_is_found() {
        let found = checks(&while_body());
        assert_eq!(found.len(), 1);
        let (failed, check) = &found[0];
        assert_eq!(*failed, bb(6));
        let check = check.as_ref().expect("a check");
        assert_eq!(
            [
                check.enter,
                check.head,
                check.test,
                check.compare,
                check.passed,
                check.failed,
                check.store
            ],
            [0, 1, 2, 3, 4, 6, 5].map(bb)
        );
        assert_eq!([check.first, check.last, check.now], [2, 3, 4].map(Local));
        assert_eq!(check.at, span());
    }

    #[test]
    fn the_check_of_a_loop_has_one_block_for_head_and_test() {
        let found = checks(&loop_body());
        assert_eq!(found.len(), 1);
        let check = found[0].1.as_ref().expect("a check");
        assert_eq!(check.head, check.test);
        assert_eq!(
            [
                check.enter,
                check.head,
                check.compare,
                check.passed,
                check.failed,
                check.store
            ],
            [0, 1, 2, 3, 5, 4].map(bb)
        );
        assert_eq!([check.first, check.last, check.now], [2, 3, 4].map(Local));
    }

    #[test]
    fn a_body_without_a_variant_has_no_check() {
        let mut body = while_body();
        body.blocks[6].terminator = Terminator::Unreachable;
        assert!(checks(&body).is_empty());
    }

    #[test]
    fn find_names_the_part_that_is_wrong() {
        let mut body = while_body();
        body.blocks[4]
            .statements
            .push(assign(5, Rvalue::Use(copy(5))));
        body.blocks[4].spans.push(span());
        let error = VariantCheck::find(&body, bb(6)).expect_err("PASSED holds a statement");
        assert!(error.contains("PASSED bb4"), "{error}");

        let error = VariantCheck::find(&while_body(), bb(7)).expect_err("`return` is no check");
        assert!(error.contains("bb7"), "{error}");
        let error = VariantCheck::find(&while_body(), bb(70)).expect_err("no block");
        assert!(error.contains("bb70"), "{error}");
    }

    // `Mir::remove_checks` (ADR 0155, "Removing a check").

    /// The byte string that names the file, the one static of `program`; the
    /// validator compares the definitions, so each test thread has its own one.
    fn file() -> crate::mir::StaticRef {
        thread_local! {
            static FILE: crate::mir::StaticRef =
                crate::mir::StaticRef::byte_string(crate::mir::StaticId(0), b"main.ers".to_vec());
        }
        FILE.with(|file| *file)
    }

    /// A body that ends in `!`, as the entry and the panic function do.
    fn diverging(name: &str, params: &[Ty]) -> Body {
        let mut body = while_body();
        body.name = name.to_owned();
        body.ret = Ty::Never;
        body.param_count = params.len();
        body.locals = std::iter::once(Ty::Never)
            .chain(params.iter().copied())
            .map(decl)
            .collect();
        body.blocks = vec![block(Vec::new(), Terminator::Unreachable)];
        body
    }

    /// A program of the entry (0), the panic function (1), which takes a
    /// `&u32` when `info` and none otherwise, `bodies` from 2 on, `data` as
    /// many pieces of read-only data of one byte each (the byte is the piece's
    /// number), and one byte string, the name of the file.
    fn program(bodies: Vec<Body>, data: u8, info: bool) -> Mir {
        let info_ty = Ty::Ref(crate::mir::Ref {
            mutable: false,
            volatile: false,
            referent: Box::leak(Box::new(Ty::Int(IntTy::U32))),
        });
        let params = if info { vec![info_ty] } else { Vec::new() };
        Mir {
            structs: Vec::new(),
            bit_structs: Vec::new(),
            enums: Vec::new(),
            peripheral_types: Vec::new(),
            peripherals: Vec::new(),
            data: (0..data)
                .map(|byte| crate::mir::ConstData {
                    bytes: vec![byte],
                    align: 1,
                    relocations: Vec::new(),
                })
                .collect(),
            statics: vec![crate::mir::Static {
                def: file(),
                bytes: b"main.ers".to_vec(),
                align: 1,
                relocations: Vec::new(),
            }],
            bodies: [diverging("entry", &[]), diverging("panic", &params)]
                .into_iter()
                .chain(bodies)
                .collect(),
            entry: BodyId(0),
            panic: BodyId(1),
            reset: None,
            critical_enter: None,
            critical_exit: None,
            inserted: Vec::new(),
            handlers: Vec::new(),
            vector_table: None,
            memory: None,
        }
    }

    /// The panic of the check in `failed`, as the panic function that takes
    /// a `&u32` is told of it: the data `data`.
    fn with_site(body: &mut Body, failed: usize, data: u32) {
        let file = file();
        body.blocks[failed].terminator = Terminator::Panic(
            PanicCause::LoopVariant,
            Some(crate::mir::PanicSite {
                info: PanicInfoAt::Data(DataId(data)),
                file,
                line: 1,
                column: 1,
            }),
        );
    }

    /// Two loops one after the other over `_1`, the first's blocks `bb0` to
    /// `bb7`, the second's `bb8` to `bb15`, with their own locals (`_2` to
    /// `_6`, `_7` to `_11`). The `FAILED` blocks are `bb6` and `bb14`.
    fn two_loops() -> Body {
        let mut body = while_body();
        body.blocks = while_blocks(0, 0, Terminator::Goto(bb(8)));
        body.blocks.extend(while_blocks(8, 5, Terminator::Return));
        // The locals of the second: `first` bool, `last` and `now` u32, then
        // two bools, as in `while_body`.
        body.locals.extend(
            [
                Ty::Bool,
                Ty::Int(IntTy::U32),
                Ty::Int(IntTy::U32),
                Ty::Bool,
                Ty::Bool,
            ]
            .map(decl),
        );
        body
    }

    fn panics(body: &Body) -> Vec<usize> {
        (body.blocks.iter().enumerate())
            .filter(|(_, data)| matches!(data.terminator, Terminator::Panic(..)))
            .map(|(block, _)| block)
            .collect()
    }

    #[test]
    fn a_check_of_two_in_a_body_goes_and_the_other_stays() {
        let mut mir = program(vec![two_loops()], 0, false);
        mir.remove_checks(&[(BodyId(2), bb(14))]);
        let body = &mir.bodies[2];
        // Three blocks of the second loop are gone, and the first is as it was.
        assert_eq!(body.blocks.len(), 13);
        assert_eq!(panics(body), [6]);
        assert_eq!(
            format!("{:?}", &body.blocks[..8]),
            format!("{:?}", &two_loops().blocks[..8])
        );
        // `TEST` (bb10) goes to `STORE`, which was bb13 and is bb10 now: the
        // blocks `COMPARE` (bb11), `PASSED` (bb12), `FAILED` (bb14) are out.
        assert_eq!(body.blocks[10].terminator, Terminator::Goto(bb(11)));
        assert_eq!(body.blocks[11].statements.len(), 3, "STORE");
        assert_eq!(body.blocks[11].terminator, Terminator::Goto(bb(9)));
        assert_eq!(body.blocks[12].terminator, Terminator::Return);
        // And the first one, when it is that one that goes.
        let mut mir = program(vec![two_loops()], 0, false);
        mir.remove_checks(&[(BodyId(2), bb(6))]);
        let body = &mir.bodies[2];
        assert_eq!(body.blocks.len(), 13);
        assert_eq!(panics(body), [11]);
        // `TEST` (bb2) goes to `STORE`, now bb3, which goes back to `HEAD`; the
        // end of the loop, now bb4, goes to the second's `ENTER`, now bb5.
        assert_eq!(body.blocks[2].terminator, Terminator::Goto(bb(3)));
        assert_eq!(body.blocks[3].terminator, Terminator::Goto(bb(1)));
        assert_eq!(body.blocks[4].terminator, Terminator::Goto(bb(5)));
    }

    #[test]
    fn two_checks_in_one_body_go_in_either_order() {
        for proved in [
            [(BodyId(2), bb(6)), (BodyId(2), bb(14))],
            [(BodyId(2), bb(14)), (BodyId(2), bb(6))],
        ] {
            let mut mir = program(vec![two_loops()], 0, false);
            mir.remove_checks(&proved);
            let body = &mir.bodies[2];
            assert_eq!(body.blocks.len(), 10);
            assert!(panics(body).is_empty());
            // The jumps still go where they went: from `TEST` to `STORE`, and
            // from the end of the first loop to the second.
            assert!(checks(body).is_empty());
            let jumps: Vec<Vec<BasicBlock>> = body
                .blocks
                .iter()
                .map(|b| b.terminator.successors())
                .collect();
            assert_eq!(
                jumps,
                [
                    vec![bb(1)],
                    vec![bb(2), bb(4)],
                    vec![bb(3)],
                    vec![bb(1)],
                    vec![bb(5)],
                    vec![bb(6)],
                    vec![bb(7), bb(9)],
                    vec![bb(8)],
                    vec![bb(6)],
                    vec![],
                ],
                "{body:#?}"
            );
        }
    }

    /// Of four pieces of data, the first and third are the panics of two
    /// checks, the second is a local's and the fourth a default handler's; the
    /// panic function takes an information.
    fn with_data() -> Mir {
        let mut body = two_loops();
        with_site(&mut body, 6, 0);
        with_site(&mut body, 14, 2);
        body.locals.push(LocalDecl {
            ty: Ty::Unit,
            name: None,
            constant: Some(DataId(1)),
        });
        let mut mir = program(vec![body], 4, true);
        mir.vector_table = Some(crate::mir::VectorTable {
            words: vec![crate::mir::VectorWord::Default(0)],
            defaults: vec![crate::mir::DefaultHandler {
                symbol: "__erebos_unhandled".to_owned(),
                info: Some(DataId(3)),
            }],
        });
        mir
    }

    fn constant(body: &Body) -> Option<DataId> {
        body.locals.last().and_then(|local| local.constant)
    }

    fn bytes(mir: &Mir) -> Vec<u8> {
        mir.data.iter().map(|data| data.bytes[0]).collect()
    }

    #[test]
    fn the_information_of_a_check_that_goes_goes_and_the_rest_is_found_after_the_renumbering() {
        // The first check goes: data 0 is out, and 1, 2, 3 are 0, 1, 2.
        let mut mir = with_data();
        mir.remove_checks(&[(BodyId(2), bb(6))]);
        assert_eq!(bytes(&mir), [1, 2, 3]);
        let body = &mir.bodies[2];
        assert_eq!(constant(body), Some(DataId(0)));
        let Terminator::Panic(_, Some(site)) = body.blocks[11].terminator else {
            panic!("the second check is still there");
        };
        assert_eq!(site.info, PanicInfoAt::Data(DataId(1)));
        let table = mir.vector_table.as_ref().expect("a table");
        assert_eq!(table.defaults[0].info, Some(DataId(2)));
        // The file's byte string stays.
        assert_eq!(mir.statics.len(), 1);

        // The second goes: data 2 is out, and 3 is 2.
        let mut mir = with_data();
        mir.remove_checks(&[(BodyId(2), bb(14))]);
        assert_eq!(bytes(&mir), [0, 1, 3]);
        let Terminator::Panic(_, Some(site)) = mir.bodies[2].blocks[6].terminator else {
            panic!("the first check is still there");
        };
        assert_eq!(site.info, PanicInfoAt::Data(DataId(0)));
        let table = mir.vector_table.as_ref().expect("a table");
        assert_eq!(table.defaults[0].info, Some(DataId(2)));

        // Both go.
        let mut mir = with_data();
        mir.remove_checks(&[(BodyId(2), bb(6)), (BodyId(2), bb(14))]);
        assert_eq!(bytes(&mir), [1, 3]);
        assert_eq!(constant(&mir.bodies[2]), Some(DataId(0)));
        let table = mir.vector_table.as_ref().expect("a table");
        assert_eq!(table.defaults[0].info, Some(DataId(1)));
    }

    #[test]
    fn data_that_something_else_uses_stays() {
        // The second check's information is the first's too, and a default
        // handler's: removing the first leaves it.
        let mut mir = with_data();
        with_site(&mut mir.bodies[2], 14, 0);
        mir.remove_checks(&[(BodyId(2), bb(6))]);
        assert_eq!(bytes(&mir), [0, 1, 2, 3]);
    }

    #[test]
    fn a_program_whose_panic_function_takes_no_information_has_no_data_to_remove() {
        let mut mir = program(vec![two_loops()], 2, false);
        mir.remove_checks(&[(BodyId(2), bb(6)), (BodyId(2), bb(14))]);
        assert_eq!(bytes(&mir), [0, 1]);
        assert_eq!(mir.bodies[2].blocks.len(), 10);
    }

    #[test]
    fn nothing_proved_changes_nothing() {
        let mut mir = with_data();
        mir.remove_checks(&[]);
        assert_eq!(bytes(&mir), [0, 1, 2, 3]);
        assert_eq!(
            format!("{:?}", mir.bodies[2].blocks),
            format!("{:?}", with_data().bodies[2].blocks)
        );
    }

    #[test]
    fn a_block_that_is_no_check_stays() {
        let mut mir = with_data();
        // bb7 returns; bb0 is no `FAILED`; a body that does not exist.
        mir.remove_checks(&[(BodyId(2), bb(7)), (BodyId(2), bb(0)), (BodyId(2), bb(99))]);
        assert_eq!(mir.bodies[2].blocks.len(), 16);
        assert_eq!(bytes(&mir), [0, 1, 2, 3]);
    }

    #[test]
    fn a_switch_follows_the_renumbering() {
        let cases: &'static [(u64, BasicBlock)] =
            Box::leak(vec![(0, bb(2)), (1, bb(5)), (2, bb(7))].into_boxed_slice());
        let switch = Terminator::Switch {
            discr: copy(1),
            cases,
            otherwise: bb(9),
        };
        let moved = retarget(switch, &|block: BasicBlock| bb(block.0 - 1));
        let Terminator::Switch {
            cases, otherwise, ..
        } = moved
        else {
            panic!("a switch");
        };
        assert_eq!(cases, [(0, bb(1)), (1, bb(4)), (2, bb(6))]);
        assert_eq!(otherwise, bb(8));
        // The identity keeps the very same cases.
        let Terminator::Switch { cases: same, .. } = retarget(switch, &|block| block) else {
            panic!("a switch");
        };
        assert!(std::ptr::eq(same, cases_of(switch)));
    }

    fn cases_of(terminator: Terminator) -> &'static [(u64, BasicBlock)] {
        match terminator {
            Terminator::Switch { cases, .. } => cases,
            _ => &[],
        }
    }
}
