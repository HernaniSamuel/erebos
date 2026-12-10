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
    AsmOperandKind, BasicBlock, BinOp, Body, Const, Local, Operand, PanicCause, Place, Rvalue,
    Statement, Terminator, Ty,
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
            blocks: vec![
                block(
                    vec![
                        assign(2, Rvalue::Use(Operand::Const(Const::Bool(true)))),
                        assign(3, Rvalue::Use(u32_const(0))),
                    ],
                    Terminator::Goto(bb(1)),
                ),
                block(
                    vec![assign(6, Rvalue::Binary(BinOp::Gt, copy(1), u32_const(0)))],
                    Terminator::If {
                        cond: copy(6),
                        then: bb(2),
                        else_: bb(7),
                    },
                ),
                block(
                    vec![assign(4, Rvalue::Use(copy(1)))],
                    Terminator::If {
                        cond: copy(2),
                        then: bb(5),
                        else_: bb(3),
                    },
                ),
                block(
                    vec![assign(5, Rvalue::Binary(BinOp::Lt, copy(4), copy(3)))],
                    Terminator::If {
                        cond: copy(5),
                        then: bb(4),
                        else_: bb(6),
                    },
                ),
                block(Vec::new(), Terminator::Goto(bb(5))),
                block(
                    vec![
                        assign(3, Rvalue::Use(copy(4))),
                        assign(2, Rvalue::Use(Operand::Const(Const::Bool(false)))),
                        assign(1, Rvalue::Binary(BinOp::Sub, copy(1), u32_const(1))),
                    ],
                    Terminator::Goto(bb(1)),
                ),
                block(Vec::new(), Terminator::Panic(PanicCause::LoopVariant, None)),
                block(Vec::new(), Terminator::Return),
            ],
            runtime: false,
            external: false,
            naked: false,
            align: None,
            stack: None,
        }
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
}
