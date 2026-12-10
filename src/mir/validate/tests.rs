//! The unit tests of `mir::validate`. The module inside is how
//! `tests/architecture.rs` knows them for tests (ADR 0063): it cannot tell
//! that a module declared as `#[cfg(test)] mod name;` is one.

#[cfg(test)]
mod cases {
    use super::super::*;
    use crate::mir::{
        AsmOperand, AsmOptions, AsmReg, BasicBlockData, DataId, DefaultHandler, EnumId, EnumRef,
        Field, Handler, Layout, LocalDecl, MemberQuery, PanicSite, PeripheralLayout, Ref, Register,
        Static, StaticId, StructRef, TypeQuery, Variant, VectorTable,
    };
    use crate::span::{SourceMap, Span};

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

    fn u32_ty() -> Ty {
        Ty::Int(IntTy::U32)
    }

    fn reference(mutable: bool, referent: Ty) -> Ty {
        Ty::Ref(Ref {
            mutable,
            volatile: false,
            referent: Box::leak(Box::new(referent)),
        })
    }

    /// `&volatile T` or `&mut volatile T`.
    fn volatile_reference(mutable: bool, referent: Ty) -> Ty {
        Ty::Ref(Ref {
            mutable,
            volatile: true,
            referent: Box::leak(Box::new(referent)),
        })
    }

    fn usize_ty() -> Ty {
        Ty::Int(IntTy::Usize)
    }

    /// A pointer type.
    fn ptr(mutable: bool, volatile: bool, pointee: Ty) -> Ty {
        Ty::Ptr(crate::mir::Ptr {
            mutable,
            volatile,
            pointee: Box::leak(Box::new(pointee)),
        })
    }

    /// A place: a local followed by projections.
    fn projected(local: u32, projection: &[PlaceElem]) -> Place {
        Place {
            local: Local(local),
            projection: Box::leak(projection.to_vec().into_boxed_slice()),
        }
    }

    /// A peripheral type with a register `_0: u32` and a register array
    /// `_1: [u32; 4]`, laid out.
    fn peripheral() -> PeripheralTypeRef {
        let register = |name: &str| Register {
            name: name.to_owned(),
            ty: u32_ty(),
            group: None,
        };
        let p = PeripheralTypeRef::new("P".to_owned(), vec![register("a"), register("b")]);
        p.def().set_layout(PeripheralLayout {
            offsets: vec![0, 4],
            arrays: vec![None, Some((4, 4))],
            extent: 20,
            align: 4,
        });
        p
    }

    /// A peripheral type with a cluster: entry 0 a register `u32`, entry 1 a
    /// register array `[u32; 4]`, entry 2 a cluster of the type `inner` (a
    /// register), entry 3 an array of two of them, laid out (ADR 0064).
    fn peripheral_with_clusters() -> (PeripheralTypeRef, PeripheralTypeRef) {
        let register = |name: &str, ty| Register {
            name: name.to_owned(),
            ty,
            group: None,
        };
        let inner = PeripheralTypeRef::new("Inner".to_owned(), vec![register("r", u32_ty())]);
        inner.def().set_layout(PeripheralLayout {
            offsets: vec![0],
            arrays: vec![None],
            extent: 4,
            align: 4,
        });
        let outer = PeripheralTypeRef::new(
            "Outer".to_owned(),
            vec![
                register("a", u32_ty()),
                register("regs", u32_ty()),
                register("inner", Ty::Peripheral(inner)),
                register("inners", Ty::Peripheral(inner)),
            ],
        );
        outer.def().set_layout(PeripheralLayout {
            offsets: vec![0, 4, 0x100, 0x200],
            arrays: vec![None, Some((4, 4)), None, Some((2, 0x10))],
            extent: 0x220,
            align: 4,
        });
        (outer, inner)
    }

    /// A local number that `valid` has no local for.
    const GHOST: u32 = 50;

    /// `fn f(_1: u32) -> u32`, with `_2: u32` as a constant local, `_3: u32`
    /// as a variable, `_4: *mut u32`, `_5: [u32; 4]`, `_6: *mut u32` as a
    /// constant local, `_7: *const u32`, `_8: usize`, `_9: *mut P` of a
    /// peripheral type and `_10: *mut [u32]`: `bb0` assigns `_0 = copy _1`
    /// and goes to `bb1`, which returns. No local has the number `GHOST`.
    fn valid() -> Body {
        let constant = |ty| LocalDecl {
            ty,
            name: None,
            constant: Some(DataId(0)),
        };
        Body {
            name: "f".to_owned(),
            span: span(),
            comptime: false,
            ret: u32_ty(),
            param_count: 1,
            locals: vec![
                decl(u32_ty()),
                decl(u32_ty()),
                constant(u32_ty()),
                decl(u32_ty()),
                decl(ptr(true, false, u32_ty())),
                decl(Ty::Array(Box::leak(Box::new(u32_ty())), 4)),
                constant(ptr(true, false, u32_ty())),
                decl(ptr(false, false, u32_ty())),
                decl(usize_ty()),
                decl(ptr(true, false, Ty::Peripheral(peripheral()))),
                decl(ptr(true, false, Ty::Slice(Box::leak(Box::new(u32_ty()))))),
            ],
            blocks: vec![
                block(
                    vec![Statement::Assign(local(0), Rvalue::Use(copy(1)))],
                    Terminator::Goto(BasicBlock(1)),
                ),
                block(Vec::new(), Terminator::Return),
            ],
            runtime: false,
            external: false,
            naked: false,
            align: None,
            stack: None,
        }
    }

    fn asm(options: AsmOptions, pieces: Vec<AsmPiece>, operands: Vec<AsmOperand>) -> InlineAsm {
        InlineAsm {
            pieces,
            operands,
            clobbers: Vec::new(),
            options,
            span: span(),
        }
    }

    fn noreturn() -> AsmOptions {
        AsmOptions {
            noreturn: true,
            ..AsmOptions::default()
        }
    }

    fn naked() -> Body {
        let mut body = valid();
        body.ret = Ty::Unit;
        body.param_count = 0;
        body.locals = vec![decl(Ty::Unit)];
        body.naked = true;
        body.blocks = vec![block(
            Vec::new(),
            Terminator::InlineAsm(Box::leak(Box::new(asm(noreturn(), Vec::new(), Vec::new())))),
        )];
        body
    }

    fn external() -> Body {
        let mut body = valid();
        body.external = true;
        body.locals.truncate(2);
        body.blocks.clear();
        body
    }

    /// The rules of the violations of `body`, in order.
    fn rules(body: &Body) -> Vec<&'static str> {
        check_body(body).iter().map(|v| v.rule).collect()
    }

    /// The body breaks `rule` once and nothing else.
    #[track_caller]
    fn breaks_only(body: &Body, rule: &str) {
        assert_eq!(rules(body), [rule], "{:#?}", check_body(body));
    }

    fn assign_local(n: u32, rvalue: Rvalue) -> Statement {
        Statement::Assign(local(n), rvalue)
    }

    fn use_local(n: u32, operand: Operand) -> Statement {
        assign_local(n, Rvalue::Use(operand))
    }

    fn statement_of(body: &mut Body, statement: Statement) {
        body.blocks[0].statements.push(statement);
        body.blocks[0].spans.push(span());
    }

    #[test]
    fn a_valid_body_reports_nothing() {
        assert!(check_body(&valid()).is_empty());
        assert!(check_body(&naked()).is_empty());
        assert!(check_body(&external()).is_empty());
    }

    #[test]
    fn s1_locals_hold_the_return_place_and_the_parameters() {
        let mut body = valid();
        body.ret = Ty::Bool;
        breaks_only(&body, "S1");

        let mut body = valid();
        body.param_count = 20;
        breaks_only(&body, "S1");

        let mut body = valid();
        body.locals.clear();
        body.blocks = vec![block(Vec::new(), Terminator::Return)];
        body.param_count = 0;
        breaks_only(&body, "S1");
    }

    /// Y1 (ADR 0125): the type `type` is the type of the locals of a body
    /// marked `comptime` only.
    #[test]
    fn y1_only_a_body_marked_comptime_has_a_local_of_type_type() {
        let make = |comptime| {
            let mut body = valid();
            body.comptime = comptime;
            body.locals.push(decl(Ty::Type));
            // `_11 = const type u8`, a type made of it, and a comparison.
            let named = Operand::Const(Const::Type(0, "u8"));
            statement_of(&mut body, Statement::Assign(local(11), Rvalue::Use(named)));
            body
        };
        assert!(check_body(&make(true)).is_empty());
        breaks_only(&make(false), "Y1");
        // The rest of the rules hold for the types: made from types, and
        // equal or not, never ordered.
        let mut body = make(true);
        body.locals.push(decl(Ty::Type));
        body.locals.push(decl(Ty::Bool));
        statement_of(
            &mut body,
            Statement::Assign(
                local(12),
                Rvalue::MakeType(
                    crate::mir::TypeForm::Ptr {
                        mutable: false,
                        volatile: false,
                    },
                    vec![copy(11)],
                ),
            ),
        );
        statement_of(
            &mut body,
            Statement::Assign(local(13), Rvalue::Binary(BinOp::Eq, copy(11), copy(12))),
        );
        assert!(check_body(&body).is_empty(), "{:#?}", check_body(&body));
        statement_of(
            &mut body,
            Statement::Assign(local(13), Rvalue::Binary(BinOp::Lt, copy(11), copy(12))),
        );
        breaks_only(&body, "T5");
        // A type made of an integer is no type.
        let mut body = make(true);
        body.locals.push(decl(Ty::Type));
        statement_of(
            &mut body,
            Statement::Assign(
                local(12),
                Rvalue::MakeType(crate::mir::TypeForm::Slice, vec![copy(1)]),
            ),
        );
        breaks_only(&body, "T5");
    }

    /// T5 of each query on a type (ADR 0131, 0145): its operand is a type and
    /// its answer a `bool`, and a violation names the query.
    #[test]
    fn t5_a_type_query_takes_a_type_and_gives_a_bool() {
        for query in TypeQuery::ALL {
            // `_18 = query(operand)`, in a body marked `comptime`, whose
            // `_11` is a `bool`, `_17` a `u64` and `_19` of type `type`.
            let asking = |operand: u32, dest: Ty| {
                let mut body = typed();
                body.comptime = true;
                body.locals.push(decl(dest));
                body.locals.push(decl(Ty::Type));
                statement_of(
                    &mut body,
                    Statement::Assign(local(18), Rvalue::TypeQuery(query, copy(operand))),
                );
                body
            };
            accepts(rules(&asking(19, Ty::Bool)));
            for (operand, dest) in [(BOOL, Ty::Bool), (U64, Ty::Bool), (19, u32_ty())] {
                let body = asking(operand, dest);
                breaks_only(&body, "T5");
                let found = format!("{:?}", check_body(&body));
                let name = format!("`{}`", query.name());
                assert!(found.contains(&name), "{found}");
            }
        }
    }

    /// T5 of each query on a member of a type (ADR 0148): its operand is a
    /// type, a constant too, as where the query has no answer, the number of
    /// a parameter, which `fn_param` alone takes, is a `usize`, and its
    /// answer is of the kind the query gives, and a violation names the
    /// query.
    #[test]
    fn t5_a_member_query_takes_a_type_and_gives_its_answer() {
        for query in MemberQuery::ALL {
            // `_18 = query(ty, regs, index)`, in a body marked `comptime`,
            // whose `_11` is a `bool` and `_19` of type `type`.
            let asking = |ty: Operand, index: Option<Operand>, dest: Ty| {
                let mut body = typed();
                body.comptime = true;
                body.locals.push(decl(dest));
                body.locals.push(decl(Ty::Type));
                let asked = Rvalue::MemberQuery {
                    query,
                    ty,
                    index,
                    name: "regs",
                    module: 0,
                    caller: 0,
                };
                statement_of(&mut body, Statement::Assign(local(18), asked));
                body
            };
            let number = Operand::Const(Const::Int(0, IntTy::Usize));
            let index = query.takes_index().then_some(number);
            let (gives, other) = match query.answer() {
                MemberAnswer::Bool => (Ty::Bool, Ty::Type),
                MemberAnswer::Type => (Ty::Type, Ty::Bool),
                MemberAnswer::Count => (usize_ty(), Ty::Bool),
            };
            accepts(rules(&asking(copy(19), index, gives)));
            let constant = Operand::Const(Const::Type(0, "u8"));
            accepts(rules(&asking(constant, index, gives)));
            // The number of a parameter: of another type, or given where none
            // is taken, or missing.
            let wrong_index = if query.takes_index() {
                vec![Some(copy(BOOL)), None]
            } else {
                vec![Some(number)]
            };
            let wrong = [
                (copy(BOOL), index, gives),
                (copy(19), index, other),
                (copy(19), index, u32_ty()),
            ];
            let wrong_index = (wrong_index.into_iter()).map(|index| (copy(19), index, gives));
            for (ty, index, dest) in wrong.into_iter().chain(wrong_index) {
                let body = asking(ty, index, dest);
                breaks_only(&body, "T5");
                let found = format!("{:?}", check_body(&body));
                let name = format!("`{}`", query.name());
                assert!(found.contains(&name), "{found}");
            }
        }
    }

    #[test]
    fn s2_an_external_body_has_no_blocks_and_no_other_locals() {
        let mut body = external();
        body.blocks = vec![block(Vec::new(), Terminator::Return)];
        breaks_only(&body, "S2");

        let mut body = external();
        body.locals.push(decl(u32_ty()));
        breaks_only(&body, "S2");

        let mut body = valid();
        body.blocks.clear();
        breaks_only(&body, "S2");
    }

    #[test]
    fn s3_a_naked_body_is_one_asm_terminator() {
        let mut body = naked();
        body.blocks.push(block(Vec::new(), Terminator::Return));
        breaks_only(&body, "S3");

        let mut body = naked();
        statement_of(
            &mut body,
            Statement::Assign(local(0), Rvalue::Use(Operand::Const(Const::Unit))),
        );
        breaks_only(&body, "S3");

        let mut body = naked();
        body.blocks[0].terminator = Terminator::Return;
        breaks_only(&body, "S3");

        // Without any block, S2 speaks and S3 does not repeat it.
        let mut body = naked();
        body.blocks.clear();
        breaks_only(&body, "S2");

        // That the assembly lacks `noreturn` is S9's alone.
        let mut body = naked();
        body.blocks[0].terminator = Terminator::InlineAsm(Box::leak(Box::new(asm(
            AsmOptions::default(),
            vec![],
            vec![],
        ))));
        breaks_only(&body, "S9");
    }

    #[test]
    fn s4_every_block_has_a_span_per_statement() {
        let mut body = valid();
        body.blocks[0].spans.clear();
        breaks_only(&body, "S4");
        body.blocks[0].spans = vec![span(); 3];
        breaks_only(&body, "S4");
    }

    #[test]
    fn s5_a_terminator_names_blocks_that_exist_and_not_the_start() {
        for target in [BasicBlock(2), BasicBlock(0)] {
            let mut body = valid();
            body.blocks[0].terminator = Terminator::Goto(target);
            breaks_only(&body, "S5");
        }
        let mut body = valid();
        body.blocks[0].terminator = Terminator::If {
            cond: Operand::Const(Const::Bool(true)),
            then: BasicBlock(1),
            else_: BasicBlock(7),
        };
        breaks_only(&body, "S5");
        let mut body = valid();
        body.blocks[0].terminator = Terminator::Switch {
            discr: copy(1),
            cases: Box::leak(Box::new([(0, BasicBlock(1)), (1, BasicBlock(9))])),
            otherwise: BasicBlock(1),
        };
        breaks_only(&body, "S5");
        let mut body = valid();
        body.blocks[0].terminator = Terminator::Switch {
            discr: copy(1),
            cases: &[],
            otherwise: BasicBlock(0),
        };
        breaks_only(&body, "S5");
    }

    #[test]
    fn s6_a_body_returning_never_has_no_return() {
        let mut body = valid();
        body.ret = Ty::Never;
        body.locals[0].ty = Ty::Never;
        body.blocks[0].statements.clear();
        body.blocks[0].spans.clear();
        breaks_only(&body, "S6");
        body.blocks[1].terminator = Terminator::Unreachable;
        assert!(check_body(&body).is_empty());
    }

    #[test]
    fn s7_every_local_named_exists() {
        let ghost = GHOST;
        let cases = [
            // The base of a place, written and read.
            Statement::Assign(local(ghost), Rvalue::Use(copy(1))),
            Statement::Assign(local(3), Rvalue::Use(copy(ghost))),
            Statement::Assign(local(3), Rvalue::SliceLen(local(ghost))),
            // The index of each projection that has one.
            Statement::Assign(
                local(3),
                Rvalue::Use(Operand::Copy(projected(
                    4,
                    &[PlaceElem::Offset(Local(ghost))],
                ))),
            ),
            Statement::Assign(
                local(3),
                Rvalue::Use(Operand::Copy(projected(
                    5,
                    &[PlaceElem::Index(Local(ghost))],
                ))),
            ),
            Statement::Assign(
                local(3),
                Rvalue::Use(Operand::Copy(projected(
                    9,
                    &[PlaceElem::Deref, PlaceElem::Element(1, Local(ghost))],
                ))),
            ),
            // Either bound of a sub-slice, followed by the element that makes
            // the `[T]` in between a place that can be read.
            Statement::Assign(
                local(3),
                Rvalue::Use(Operand::Copy(projected(
                    5,
                    &[
                        PlaceElem::Subslice(Local(ghost), Local(8)),
                        PlaceElem::Index(Local(8)),
                    ],
                ))),
            ),
            Statement::Assign(
                local(3),
                Rvalue::Use(Operand::Copy(projected(
                    5,
                    &[
                        PlaceElem::Subslice(Local(8), Local(ghost)),
                        PlaceElem::Index(Local(8)),
                    ],
                ))),
            ),
            Statement::Call {
                dest: Some(local(ghost)),
                callee: BodyId(0),
                args: Vec::new(),
            },
            // Every operand of a statement: a call's arguments, the
            // operands of each rvalue, the inputs of an `asm`.
            Statement::Call {
                dest: None,
                callee: BodyId(0),
                args: vec![copy(1), copy(ghost)],
            },
            Statement::Assign(local(3), Rvalue::Unary(crate::ops::UnOp::Neg, copy(ghost))),
            Statement::Assign(
                local(3),
                Rvalue::Binary(crate::ops::BinOp::Add, copy(ghost), copy(1)),
            ),
            Statement::Assign(
                local(3),
                Rvalue::Binary(crate::ops::BinOp::Add, copy(1), copy(ghost)),
            ),
            Statement::Assign(local(3), Rvalue::Cast(copy(ghost), u32_ty())),
            Statement::Assign(
                local(3),
                Rvalue::Slice {
                    ptr: copy(ghost),
                    len: copy(8),
                },
            ),
            Statement::Assign(
                local(10),
                Rvalue::Slice {
                    ptr: copy(4),
                    len: copy(ghost),
                },
            ),
            Statement::Assign(local(3), Rvalue::SliceAddress(local(ghost))),
            Statement::Assign(
                local(3),
                Rvalue::AddressOf {
                    mutable: false,
                    place: local(ghost),
                },
            ),
            Statement::InlineAsm(Box::new(asm(
                AsmOptions::default(),
                Vec::new(),
                vec![AsmOperand {
                    reg: AsmReg::Any,
                    kind: AsmOperandKind::In(copy(ghost)),
                }],
            ))),
            Statement::InlineAsm(Box::new(asm(
                AsmOptions::default(),
                Vec::new(),
                vec![AsmOperand {
                    reg: AsmReg::Any,
                    kind: AsmOperandKind::InOut {
                        input: copy(ghost),
                        place: None,
                    },
                }],
            ))),
        ];
        for statement in cases {
            let mut body = valid();
            statement_of(&mut body, statement);
            breaks_only(&body, "S7");
        }
        // The local of a `critical` statement: an enter alone would leave a
        // block open at the `return` (C3), so the two go together, one
        // violation for each.
        let mut body = valid();
        statement_of(&mut body, Statement::CriticalEnter(Local(ghost)));
        statement_of(&mut body, Statement::CriticalExit(Local(ghost)));
        assert_eq!(rules(&body), ["S7", "S7"]);
        // The operands of a terminator.
        let terminators = [
            Terminator::If {
                cond: copy(ghost),
                then: BasicBlock(1),
                else_: BasicBlock(1),
            },
            Terminator::Switch {
                discr: copy(ghost),
                cases: &[],
                otherwise: BasicBlock(1),
            },
            Terminator::Panic(
                PanicCause::AssertionFailed(Some((copy(ghost), span()))),
                None,
            ),
            Terminator::InlineAsm(Box::leak(Box::new(asm(
                noreturn(),
                Vec::new(),
                vec![AsmOperand {
                    reg: AsmReg::Any,
                    kind: AsmOperandKind::In(copy(ghost)),
                }],
            )))),
        ];
        for terminator in terminators {
            let mut body = valid();
            body.blocks[0].terminator = terminator;
            breaks_only(&body, "S7");
        }
        let site = |info| PanicSite {
            info,
            file: StaticRef::new(StaticId(0), "f".to_owned(), Ty::Unit, false, true),
            line: 1,
            column: 1,
        };
        let mut body = valid();
        body.blocks[1].terminator = Terminator::Panic(
            PanicCause::DivisionByZero,
            Some(site(PanicInfoAt::Local(Local(ghost)))),
        );
        breaks_only(&body, "S7");
        // A data id is not a local.
        body.blocks[1].terminator = Terminator::Panic(
            PanicCause::DivisionByZero,
            Some(site(PanicInfoAt::Data(DataId(ghost)))),
        );
        assert!(check_body(&body).is_empty());
    }

    #[test]
    fn s7_does_not_cascade_into_s8() {
        // The ghost local has no declaration to be constant.
        let mut body = valid();
        statement_of(
            &mut body,
            Statement::Assign(
                local(GHOST),
                Rvalue::AddressOf {
                    mutable: true,
                    place: local(GHOST),
                },
            ),
        );
        let found = check_body(&body);
        assert_eq!(found.len(), 2, "{found:#?}");
        assert!(found.iter().all(|v| v.rule == "S7"));
    }

    #[test]
    fn s8_a_constant_local_is_never_written() {
        let out = |place| AsmOperand {
            reg: AsmReg::Any,
            kind: AsmOperandKind::Out {
                late: false,
                place: Some(place),
            },
        };
        let inout = |place| AsmOperand {
            reg: AsmReg::Any,
            kind: AsmOperandKind::InOut {
                input: Operand::Const(Const::Int(0, IntTy::U32)),
                place: Some(place),
            },
        };
        let statements = [
            Statement::Assign(local(2), Rvalue::Use(copy(1))),
            Statement::Call {
                dest: Some(local(2)),
                callee: BodyId(0),
                args: Vec::new(),
            },
            Statement::InlineAsm(Box::new(asm(
                AsmOptions::default(),
                Vec::new(),
                vec![out(local(2))],
            ))),
            Statement::InlineAsm(Box::new(asm(
                AsmOptions::default(),
                Vec::new(),
                vec![inout(local(2))],
            ))),
            Statement::Assign(
                local(4),
                Rvalue::AddressOf {
                    mutable: true,
                    place: local(2),
                },
            ),
        ];
        for statement in statements {
            let mut body = valid();
            statement_of(&mut body, statement);
            breaks_only(&body, "S8");
        }

        // Read, taken as `&raw const`, or written through a pointer it holds:
        // none changes the local.
        let through = |elem| projected(6, &[elem]);
        let mut body = valid();
        statement_of(&mut body, Statement::Assign(local(3), Rvalue::Use(copy(2))));
        statement_of(
            &mut body,
            Statement::Assign(
                local(7),
                Rvalue::AddressOf {
                    mutable: false,
                    place: local(2),
                },
            ),
        );
        statement_of(
            &mut body,
            Statement::Assign(through(PlaceElem::Deref), Rvalue::Use(copy(1))),
        );
        statement_of(
            &mut body,
            Statement::Assign(through(PlaceElem::Offset(Local(8))), Rvalue::Use(copy(1))),
        );
        statement_of(
            &mut body,
            Statement::Assign(
                local(4),
                Rvalue::AddressOf {
                    mutable: true,
                    place: through(PlaceElem::Deref),
                },
            ),
        );
        assert!(check_body(&body).is_empty(), "{:#?}", check_body(&body));
    }

    #[test]
    fn s9_asm_noreturn_is_a_terminator_and_placeholders_name_operands() {
        let mut body = valid();
        statement_of(
            &mut body,
            Statement::InlineAsm(Box::new(asm(noreturn(), Vec::new(), Vec::new()))),
        );
        breaks_only(&body, "S9");

        let mut body = valid();
        body.blocks[1].terminator = Terminator::InlineAsm(Box::leak(Box::new(asm(
            AsmOptions::default(),
            Vec::new(),
            Vec::new(),
        ))));
        breaks_only(&body, "S9");

        let mut body = valid();
        statement_of(
            &mut body,
            Statement::InlineAsm(Box::new(asm(
                AsmOptions::default(),
                vec![AsmPiece::Text("mv ".to_owned()), AsmPiece::Operand(0)],
                Vec::new(),
            ))),
        );
        breaks_only(&body, "S9");
    }

    #[test]
    fn the_violations_are_in_the_fixed_order() {
        // S5 in the terminator, S7 in the statement, S4 in the block: listed
        // by place in the body, the block first, the terminator last.
        let mut body = valid();
        statement_of(&mut body, Statement::CriticalEnter(Local(GHOST)));
        body.blocks[0].spans.pop();
        body.blocks[0].terminator = Terminator::Goto(BasicBlock(4));
        body.ret = Ty::Bool;
        let found = check_body(&body);
        let rules: Vec<_> = found.iter().map(|v| (v.at, v.rule)).collect();
        assert_eq!(
            rules,
            [
                (Location::Body, "S1"),
                (Location::Block(BasicBlock(0)), "S4"),
                (Location::Statement(BasicBlock(0), 1), "S7"),
                (Location::Terminator(BasicBlock(0)), "S5"),
            ]
        );
    }

    #[test]
    #[should_panic(
        expected = "invalid MIR, a bug of the compiler (ADR 0095): 3 violations\n  \
        `f`, bb0: S4: 2 statements but 1 spans\n  \
        `f`, bb0, statement 1: S7: a `critical` statement names `_50`, but the body has 11 locals\n  \
        `f`, bb0, terminator: S5: a terminator jumps to bb4, but the body has 2 blocks"
    )]
    fn the_panic_lists_every_violation() {
        let mut body = valid();
        statement_of(&mut body, Statement::CriticalEnter(Local(GHOST)));
        body.blocks[0].spans.pop();
        body.blocks[0].terminator = Terminator::Goto(BasicBlock(4));
        assert_valid_body(&body);
    }

    #[test]
    fn a_valid_body_does_not_panic_and_is_counted() {
        let before = bodies_checked();
        assert_valid_body(&valid());
        assert_eq!(bodies_checked(), before + 1);
    }

    // ---- Types (ADR 0095, T1 to T9) ----

    /// `struct Pair { a: u32, b: u32 }`.
    fn pair() -> StructRef {
        let s = StructRef::new(
            "Pair".to_owned(),
            Layout { size: 8, align: 4 },
            false,
            true,
            false,
        );
        let field = |name: &str, offset| Field {
            name: name.to_owned(),
            ty: u32_ty(),
            offset,
        };
        s.def().set_fields(vec![field("a", 0), field("b", 4)]);
        s
    }

    /// `enum E { None, Some(u32) }`, with a `u8` tag.
    fn option() -> EnumRef {
        let e = EnumRef::new(
            EnumId(0),
            "E".to_owned(),
            IntTy::U8,
            Layout { size: 8, align: 4 },
            true,
        );
        e.def().set_variants(vec![
            Variant {
                name: "None".to_owned(),
                value: std::sync::OnceLock::from(0),
                payload: Vec::new(),
            },
            Variant {
                name: "Some".to_owned(),
                value: std::sync::OnceLock::from(1),
                payload: vec![Field {
                    name: "0".to_owned(),
                    ty: u32_ty(),
                    offset: 4,
                }],
            },
        ]);
        e
    }

    /// `struct Holder { q: *mut Pair }`.
    fn holder() -> StructRef {
        let s = StructRef::new(
            "Holder".to_owned(),
            Layout { size: 4, align: 4 },
            false,
            true,
            false,
        );
        s.def().set_fields(vec![Field {
            name: "q".to_owned(),
            ty: ptr(true, false, Ty::Struct(pair())),
            offset: 0,
        }]);
        s
    }

    // The locals `typed` adds to `valid`.
    const BOOL: u32 = 11;
    const I32: u32 = 12;
    const U8: u32 = 13;
    const SLICE_C: u32 = 14;
    const SLICE_M: u32 = 15;
    const ARRAY_PTR: u32 = 16;
    const U64: u32 = 17;

    /// `valid` with `_11: bool`, `_12: i32`, `_13: u8`, `_14: *const [u8]`,
    /// `_15: *mut [u8]`, `_16: *const [u8; 4]` and `_17: u64`.
    fn typed() -> Body {
        let mut body = valid();
        let bytes = Ty::Int(IntTy::U8);
        let slice = |mutable| ptr(mutable, false, Ty::Slice(Box::leak(Box::new(bytes))));
        body.locals.extend([
            decl(Ty::Bool),
            decl(Ty::Int(IntTy::I32)),
            decl(bytes),
            decl(slice(false)),
            decl(slice(true)),
            decl(ptr(false, false, Ty::Array(Box::leak(Box::new(bytes)), 4))),
            decl(Ty::Int(IntTy::U64)),
        ]);
        body
    }

    /// The rules broken by a call that passes `projection` of a new local of
    /// type `ty`, read whole.
    fn reading(ty: Ty, projection: &[PlaceElem]) -> Vec<&'static str> {
        let mut body = valid();
        body.locals.push(decl(ty));
        let n = body.locals.len() as u32 - 1;
        statement_of(
            &mut body,
            Statement::Call {
                dest: None,
                callee: BodyId(0),
                args: vec![Operand::Copy(projected(n, projection))],
            },
        );
        rules(&body)
    }

    /// The rules broken by assigning `rvalue` to a new local of type `dest`,
    /// in a body that has the locals of `typed`.
    fn assigning(dest: Ty, rvalue: Rvalue) -> Vec<&'static str> {
        let mut body = typed();
        body.locals.push(decl(dest));
        let n = body.locals.len() as u32 - 1;
        statement_of(&mut body, Statement::Assign(local(n), rvalue));
        rules(&body)
    }

    #[track_caller]
    fn accepts(rules: Vec<&'static str>) {
        assert_eq!(rules, Vec::<&str>::new());
    }

    #[track_caller]
    fn rejects(rules: Vec<&'static str>, rule: &str) {
        assert_eq!(rules, [rule]);
    }

    #[test]
    fn t1_every_projection_applies_to_the_type_before_it() {
        let usize_local = Local(8);
        let array = Ty::Array(Box::leak(Box::new(u32_ty())), 4);
        let pair = Ty::Struct(pair());
        let option = Ty::Enum(option());
        let periph = Ty::Peripheral(peripheral());
        let read = |ty: Ty, projection: &[PlaceElem], rule: Option<&str>| {
            let found = reading(ty, projection);
            assert_eq!(found, rule.as_slice(), "{ty}: {projection:?}");
        };

        // `Deref`: to a pointer, thin or slice.
        read(ptr(true, false, u32_ty()), &[PlaceElem::Deref], None);
        read(u32_ty(), &[PlaceElem::Deref], Some("T1"));
        // `Deref` of a reference gives its referent; `Offset` does not apply to
        // one (it is pointer arithmetic).
        read(reference(false, u32_ty()), &[PlaceElem::Deref], None);
        read(reference(true, u32_ty()), &[PlaceElem::Deref], None);
        read(
            reference(true, u32_ty()),
            &[PlaceElem::Offset(usize_local)],
            Some("T1"),
        );
        // `Offset`: to a thin pointer to a sized type.
        let offset = [PlaceElem::Offset(usize_local)];
        read(ptr(true, false, u32_ty()), &offset, None);
        read(u32_ty(), &offset, Some("T1"));
        let slice = Ty::Slice(Box::leak(Box::new(u32_ty())));
        read(ptr(true, false, slice), &offset, Some("T1"));
        read(ptr(true, false, periph), &offset, Some("T1"));
        // `Index` and `ConstIndex`: to an array, the second below its length.
        read(array, &[PlaceElem::Index(usize_local)], None);
        read(u32_ty(), &[PlaceElem::Index(usize_local)], Some("T1"));
        read(array, &[PlaceElem::ConstIndex(3)], None);
        read(array, &[PlaceElem::ConstIndex(4)], Some("T1"));
        read(u32_ty(), &[PlaceElem::ConstIndex(0)], Some("T1"));
        // `Field`: to a struct with that field, or to a peripheral type whose
        // entry is no array.
        read(pair, &[PlaceElem::Field(1)], None);
        read(pair, &[PlaceElem::Field(2)], Some("T1"));
        read(u32_ty(), &[PlaceElem::Field(0)], Some("T1"));
        read(periph, &[PlaceElem::Field(0)], None);
        read(periph, &[PlaceElem::Field(1)], Some("T1"));
        read(periph, &[PlaceElem::Field(2)], Some("T1"));
        // `Element` and `ConstElement`: to a peripheral type whose entry is
        // an array, the second below its length.
        read(periph, &[PlaceElem::Element(1, usize_local)], None);
        read(periph, &[PlaceElem::Element(0, usize_local)], Some("T1"));
        read(periph, &[PlaceElem::Element(2, usize_local)], Some("T1"));
        read(u32_ty(), &[PlaceElem::Element(0, usize_local)], Some("T1"));
        read(periph, &[PlaceElem::ConstElement(1, 3)], None);
        read(periph, &[PlaceElem::ConstElement(1, 4)], Some("T1"));
        read(periph, &[PlaceElem::ConstElement(0, 0)], Some("T1"));
        read(u32_ty(), &[PlaceElem::ConstElement(0, 0)], Some("T1"));
        // A peripheral type without a layout cannot tell its arrays.
        let unlaid = Ty::Peripheral(PeripheralTypeRef::new(
            "Q".to_owned(),
            vec![Register {
                name: "a".to_owned(),
                ty: u32_ty(),
                group: None,
            }],
        ));
        read(unlaid, &[PlaceElem::Field(0)], Some("T1"));
        // `Tag` and `Payload`: to an enum with payloads, with that variant
        // and payload value.
        read(option, &[PlaceElem::Tag], None);
        read(u32_ty(), &[PlaceElem::Tag], Some("T1"));
        let payload = |variant, index| [PlaceElem::Payload { variant, index }];
        read(option, &payload(1, 0), None);
        read(option, &payload(2, 0), Some("T1"));
        read(option, &payload(1, 1), Some("T1"));
        read(option, &payload(0, 0), Some("T1"));
        read(u32_ty(), &payload(0, 0), Some("T1"));
        // A struct whose fields were never set.
        let unset = StructRef::new(
            "U".to_owned(),
            Layout { size: 0, align: 1 },
            false,
            true,
            false,
        );
        read(Ty::Struct(unset), &[PlaceElem::Field(0)], Some("T1"));

        // The walk stops at the first projection that does not apply.
        read(
            u32_ty(),
            &[PlaceElem::Deref, PlaceElem::Deref, PlaceElem::Field(9)],
            Some("T1"),
        );
        // And a projection can apply after others.
        read(
            ptr(true, false, option),
            &[
                PlaceElem::Deref,
                PlaceElem::Payload {
                    variant: 1,
                    index: 0,
                },
            ],
            None,
        );
    }

    #[test]
    fn t1_does_not_cascade_into_the_rules_of_the_type() {
        // The place has no type, so neither T3, T4 nor T5 can say anything.
        let mut body = valid();
        statement_of(
            &mut body,
            Statement::Assign(
                local(3),
                Rvalue::Use(Operand::Copy(projected(1, &[PlaceElem::Deref]))),
            ),
        );
        breaks_only(&body, "T1");
        let mut body = valid();
        statement_of(
            &mut body,
            Statement::Assign(projected(3, &[PlaceElem::Tag]), Rvalue::Use(copy(1))),
        );
        breaks_only(&body, "T1");
    }

    #[test]
    fn t2_an_index_is_a_usize_and_a_critical_local_a_u32() {
        let wrong = Local(1);
        let places = [
            projected(4, &[PlaceElem::Offset(wrong)]),
            projected(5, &[PlaceElem::Index(wrong)]),
            projected(9, &[PlaceElem::Deref, PlaceElem::Element(1, wrong)]),
        ];
        for place in places {
            let mut body = valid();
            statement_of(
                &mut body,
                Statement::Call {
                    dest: None,
                    callee: BodyId(0),
                    args: vec![Operand::Copy(place)],
                },
            );
            breaks_only(&body, "T2");
        }
        // An enter and its exit (an enter alone is left open, C3), the local
        // wrong in one of them or in both.
        let critical = |enter: u32, exit: u32| {
            let mut body = valid();
            statement_of(&mut body, Statement::CriticalEnter(Local(enter)));
            statement_of(&mut body, Statement::CriticalExit(Local(exit)));
            body
        };
        assert_eq!(rules(&critical(8, 8)), ["T2", "T2"]);
        assert!(check_body(&critical(1, 1)).is_empty());
        assert!(check_body(&critical(3, 3)).is_empty());
    }

    #[test]
    fn t3_a_place_read_or_written_whole_has_a_value() {
        let slice = Ty::Slice(Box::leak(Box::new(u32_ty())));
        // `[T]` and a peripheral type, read through a pointer.
        rejects(reading(ptr(true, false, slice), &[PlaceElem::Deref]), "T3");
        let periph = Ty::Peripheral(peripheral());
        rejects(reading(ptr(true, false, periph), &[PlaceElem::Deref]), "T3");
        // `!`, read and written whole.
        rejects(reading(Ty::Never, &[]), "T3");
        let mut body = valid();
        body.locals.push(decl(Ty::Never));
        statement_of(
            &mut body,
            Statement::Assign(local(11), Rvalue::Use(Operand::Const(Const::Unit))),
        );
        breaks_only(&body, "T3");
        // Written through a pointer, as the destination of a call, and as an
        // `asm` output.
        let mut body = valid();
        statement_of(
            &mut body,
            Statement::Assign(projected(10, &[PlaceElem::Deref]), Rvalue::Use(copy(1))),
        );
        breaks_only(&body, "T3");
        let mut body = valid();
        body.locals.push(decl(Ty::Never));
        statement_of(
            &mut body,
            Statement::Call {
                dest: Some(local(11)),
                callee: BodyId(0),
                args: Vec::new(),
            },
        );
        breaks_only(&body, "T3");
        let mut body = valid();
        statement_of(
            &mut body,
            Statement::InlineAsm(Box::new(asm(
                AsmOptions::default(),
                Vec::new(),
                vec![AsmOperand {
                    reg: AsmReg::Any,
                    kind: AsmOperandKind::Out {
                        late: false,
                        place: Some(projected(10, &[PlaceElem::Deref])),
                    },
                }],
            ))),
        );
        breaks_only(&body, "T3");
        // `()` is a value.
        accepts(reading(Ty::Unit, &[]));
    }

    #[test]
    fn t4_a_volatile_place_read_or_written_whole_is_no_aggregate() {
        let pair = Ty::Struct(pair());
        let array = Ty::Array(Box::leak(Box::new(u32_ty())), 4);
        let slice = ptr(true, false, Ty::Slice(Box::leak(Box::new(u32_ty()))));
        let deref = [PlaceElem::Deref];
        for pointee in [pair, array, Ty::Enum(option()), slice] {
            rejects(reading(ptr(true, true, pointee), &deref), "T4");
            // Not volatile, it is a value like any other.
            accepts(reading(ptr(true, false, pointee), &deref));
            // A volatile reference makes its referent volatile as a volatile
            // pointer does (ADR 0110, 0112); a reference that is not does not.
            rejects(reading(volatile_reference(false, pointee), &deref), "T4");
            rejects(reading(volatile_reference(true, pointee), &deref), "T4");
            accepts(reading(reference(false, pointee), &deref));
        }
        accepts(reading(volatile_reference(false, u32_ty()), &deref));
        // Written whole: `*p = x`, with `x` of the pointee's type.
        let mut body = valid();
        body.locals.push(decl(pair));
        body.locals.push(decl(ptr(true, true, pair)));
        statement_of(
            &mut body,
            Statement::Assign(projected(12, &deref), Rvalue::Use(copy(11))),
        );
        breaks_only(&body, "T4");
        // A scalar, `()` and a pointer are values to access.
        accepts(reading(ptr(true, true, u32_ty()), &deref));
        accepts(reading(ptr(true, true, Ty::Unit), &deref));
        accepts(reading(ptr(true, true, ptr(true, false, u32_ty())), &deref));
        // A register is accessed volatile, and is no aggregate.
        accepts(reading(
            ptr(true, false, Ty::Peripheral(peripheral())),
            &[PlaceElem::Deref, PlaceElem::Field(0)],
        ));
        // The last pointer decides: `*(*p).q` with `p` volatile and `q` not.
        let holder = Ty::Struct(holder());
        accepts(reading(
            ptr(true, true, holder),
            &[PlaceElem::Deref, PlaceElem::Field(0), PlaceElem::Deref],
        ));
        // `(*p).q`, the pointer itself, is read through a volatile one.
        accepts(reading(
            ptr(true, true, holder),
            &[PlaceElem::Deref, PlaceElem::Field(0)],
        ));
        // And a volatile pointer after a non-volatile one makes it volatile.
        let volatile = StructRef::new(
            "VH".to_owned(),
            Layout { size: 4, align: 4 },
            false,
            true,
            false,
        );
        volatile.def().set_fields(vec![Field {
            name: "q".to_owned(),
            ty: ptr(true, true, pair),
            offset: 0,
        }]);
        rejects(
            reading(
                ptr(true, false, Ty::Struct(volatile)),
                &[PlaceElem::Deref, PlaceElem::Field(0), PlaceElem::Deref],
            ),
            "T4",
        );
    }

    #[test]
    fn t5_use() {
        let u = u32_ty();
        accepts(assigning(u, Rvalue::Use(copy(1))));
        rejects(assigning(Ty::Bool, Rvalue::Use(copy(1))), "T5");
        // ADR 0024: `*mut T` where `*const T` is wanted, and not the reverse.
        accepts(assigning(ptr(false, false, u), Rvalue::Use(copy(4))));
        rejects(assigning(ptr(true, false, u), Rvalue::Use(copy(7))), "T5");
        // Another pointee, or another volatility.
        rejects(
            assigning(ptr(true, false, Ty::Bool), Rvalue::Use(copy(4))),
            "T5",
        );
        rejects(assigning(ptr(true, true, u), Rvalue::Use(copy(4))), "T5");
        // A slice goes to a slice of the same elements, whatever the
        // mutability and volatility (ADR 0031), and to no other.
        let bytes = Ty::Int(IntTy::U8);
        let slice =
            |mutable, volatile, elem| ptr(mutable, volatile, Ty::Slice(Box::leak(Box::new(elem))));
        accepts(assigning(
            slice(false, true, bytes),
            Rvalue::Use(copy(SLICE_M)),
        ));
        accepts(assigning(
            slice(true, false, bytes),
            Rvalue::Use(copy(SLICE_C)),
        ));
        rejects(
            assigning(slice(false, false, u), Rvalue::Use(copy(SLICE_C))),
            "T5",
        );
        rejects(assigning(u, Rvalue::Use(copy(SLICE_C))), "T5");
        // Constants: an integer, `()`, and the address of a static.
        let int = Operand::Const(Const::Int(7, IntTy::U32));
        accepts(assigning(u, Rvalue::Use(int)));
        rejects(assigning(Ty::Bool, Rvalue::Use(int)), "T5");
        accepts(assigning(
            Ty::Unit,
            Rvalue::Use(Operand::Const(Const::Unit)),
        ));
        let s = StaticRef::new(StaticId(0), "S".to_owned(), u, true, false);
        let address = Operand::Const(Const::Static(s));
        accepts(assigning(ptr(true, false, u), Rvalue::Use(address)));
        accepts(assigning(ptr(false, false, u), Rvalue::Use(address)));
        rejects(
            assigning(ptr(true, false, Ty::Bool), Rvalue::Use(address)),
            "T5",
        );
        // A `static` that is not `mut` has a `*const` address.
        let read_only = StaticRef::new(StaticId(1), "R".to_owned(), u, false, false);
        let address = Operand::Const(Const::Static(read_only));
        accepts(assigning(ptr(false, false, u), Rvalue::Use(address)));
        rejects(assigning(ptr(true, false, u), Rvalue::Use(address)), "T5");
    }

    #[test]
    fn t5_unary() {
        accepts(assigning(
            Ty::Int(IntTy::I32),
            Rvalue::Unary(UnOp::Neg, copy(I32)),
        ));
        rejects(assigning(u32_ty(), Rvalue::Unary(UnOp::Neg, copy(1))), "T5");
        rejects(
            assigning(Ty::Bool, Rvalue::Unary(UnOp::Neg, copy(BOOL))),
            "T5",
        );
        accepts(assigning(Ty::Bool, Rvalue::Unary(UnOp::Not, copy(BOOL))));
        accepts(assigning(u32_ty(), Rvalue::Unary(UnOp::Not, copy(1))));
        rejects(
            assigning(
                ptr(true, false, u32_ty()),
                Rvalue::Unary(UnOp::Not, copy(4)),
            ),
            "T5",
        );
        // The result has the operand's type.
        rejects(assigning(Ty::Bool, Rvalue::Unary(UnOp::Not, copy(1))), "T5");
    }

    #[test]
    fn t5_binary() {
        let u = u32_ty();
        let bin = |op, lhs, rhs| Rvalue::Binary(op, copy(lhs), copy(rhs));
        // Arithmetic: one integer type, which is the result's.
        accepts(assigning(u, bin(BinOp::Add, 1, 3)));
        rejects(assigning(u, bin(BinOp::Add, 1, 8)), "T5");
        rejects(assigning(u, bin(BinOp::Add, BOOL, BOOL)), "T5");
        rejects(assigning(Ty::Bool, bin(BinOp::Mul, 1, 3)), "T5");
        rejects(assigning(u, bin(BinOp::Sub, 4, 4)), "T5");
        // Bitwise: `bool` too.
        accepts(assigning(Ty::Bool, bin(BinOp::BitXor, BOOL, BOOL)));
        // Shifts: integers of any widths, with the left one's type.
        accepts(assigning(u, bin(BinOp::Shl, 1, U8)));
        accepts(assigning(u, bin(BinOp::Shr, 1, U64)));
        rejects(assigning(u, bin(BinOp::Shl, 1, BOOL)), "T5");
        rejects(assigning(u, bin(BinOp::Shr, BOOL, 1)), "T5");
        rejects(assigning(Ty::Int(IntTy::U8), bin(BinOp::Shl, 1, U8)), "T5");
        // Comparisons: `bool`, from operands of one type up to fitting.
        accepts(assigning(Ty::Bool, bin(BinOp::Lt, 1, 3)));
        rejects(assigning(u, bin(BinOp::Lt, 1, 3)), "T5");
        rejects(assigning(Ty::Bool, bin(BinOp::Lt, 1, 8)), "T5");
        accepts(assigning(Ty::Bool, bin(BinOp::Eq, BOOL, BOOL)));
        accepts(assigning(Ty::Bool, bin(BinOp::Ne, BOOL, BOOL)));
        rejects(assigning(Ty::Bool, bin(BinOp::Lt, BOOL, BOOL)), "T5");
        accepts(assigning(Ty::Bool, bin(BinOp::Le, 4, 4)));
        accepts(assigning(Ty::Bool, bin(BinOp::Eq, 4, 7)));
        accepts(assigning(Ty::Bool, bin(BinOp::Eq, 7, 4)));
        rejects(assigning(Ty::Bool, bin(BinOp::Eq, 4, 1)), "T5");
        // Slices and aggregates are not compared.
        rejects(assigning(Ty::Bool, bin(BinOp::Eq, SLICE_C, SLICE_C)), "T5");
        rejects(assigning(Ty::Bool, bin(BinOp::Eq, 5, 5)), "T5");
    }

    #[test]
    fn t5_cast() {
        let cast = |from, to| Rvalue::Cast(copy(from), to);
        accepts(assigning(Ty::Int(IntTy::U8), cast(1, Ty::Int(IntTy::U8))));
        accepts(assigning(usize_ty(), cast(4, usize_ty())));
        let to_bool = ptr(true, false, Ty::Bool);
        accepts(assigning(to_bool, cast(4, to_bool)));
        // The result has the target's type.
        rejects(assigning(u32_ty(), cast(1, Ty::Int(IntTy::U8))), "T5");
        // Neither side is an array, struct, slice or enum with payloads.
        rejects(assigning(u32_ty(), cast(5, u32_ty())), "T5");
        rejects(assigning(u32_ty(), cast(SLICE_C, u32_ty())), "T5");
        let array = Ty::Array(Box::leak(Box::new(u32_ty())), 4);
        rejects(assigning(array, cast(1, array)), "T5");
        let pair = Ty::Struct(pair());
        rejects(assigning(pair, cast(1, pair)), "T5");
        let slice = ptr(false, false, Ty::Slice(Box::leak(Box::new(u32_ty()))));
        rejects(assigning(slice, cast(SLICE_C, slice)), "T5");
    }

    #[test]
    fn t5_address_of() {
        let u = u32_ty();
        let of = |mutable, place| Rvalue::AddressOf { mutable, place };
        accepts(assigning(ptr(false, false, u), of(false, local(3))));
        accepts(assigning(ptr(true, false, u), of(true, local(3))));
        // `*mut` converts to `*const`, not the reverse.
        accepts(assigning(ptr(false, false, u), of(true, local(3))));
        rejects(assigning(ptr(true, false, u), of(false, local(3))), "T5");
        // The pointee is the place's type, and the pointer is not volatile.
        rejects(
            assigning(ptr(false, false, Ty::Bool), of(false, local(3))),
            "T5",
        );
        rejects(assigning(ptr(false, true, u), of(false, local(3))), "T5");
        rejects(assigning(u, of(false, local(3))), "T5");
        // A place of type `[T]` gives a slice.
        let slice = Ty::Slice(Box::leak(Box::new(u)));
        let elements = projected(10, &[PlaceElem::Deref]);
        accepts(assigning(ptr(true, false, slice), of(true, elements)));
        accepts(assigning(ptr(false, false, slice), of(false, elements)));
        // The address of a register: the place is volatile, the pointer not.
        let register = projected(9, &[PlaceElem::Deref, PlaceElem::Field(0)]);
        accepts(assigning(ptr(true, false, u), of(true, register)));
    }

    /// The rules broken by `statements` in `bb0` of `valid` with `locals`
    /// added after `_10`, numbered from 11.
    fn with_locals(locals: &[Ty], statements: Vec<Statement>) -> Vec<&'static str> {
        let mut body = valid();
        body.locals.extend(locals.iter().copied().map(decl));
        for statement in statements {
            statement_of(&mut body, statement);
        }
        rules(&body)
    }

    #[test]
    fn t5_ref() {
        let u = u32_ty();
        let shared = reference(false, u);
        let mutable = reference(true, u);
        let make = |mutable, place| Rvalue::Ref { mutable, place };
        // `_11: &u32`, `_12: &mut u32`, `_13: &bool`, `_14: *mut volatile u32`.
        let locals = [
            shared,
            mutable,
            reference(false, Ty::Bool),
            ptr(true, true, u),
        ];
        let assign = |dest, rvalue| Statement::Assign(local(dest), rvalue);
        accepts(with_locals(
            &locals,
            vec![
                assign(11, make(false, local(3))),
                assign(12, make(true, local(3))),
            ],
        ));
        // The type is a reference to the place's type, `&mut` if written so:
        // a `&mut` does not fit a `&` place, nor the reverse.
        let mismatches = [
            assign(11, make(true, local(3))),
            assign(12, make(false, local(3))),
            assign(13, make(false, local(3))),
            assign(3, make(false, local(3))),
            assign(4, make(false, local(3))),
        ];
        for statement in mismatches {
            let found = with_locals(&locals, vec![statement]);
            assert!(found.contains(&"T5"), "{found:?}");
        }
        // A `&mut T` used as a `&T`: the conversion is a `Ref`, never a `Use`.
        rejects(
            with_locals(&locals, vec![assign(11, Rvalue::Use(moved(local(12))))]),
            "T5",
        );
        // A reference fits the same reference type, copied if shared.
        accepts(with_locals(
            &[shared, shared],
            vec![assign(12, Rvalue::Use(copy(11)))],
        ));
        // A volatile place has a reference that is volatile, which no other
        // fits (the other way is the next test's).
        let volatile = projected(14, &[PlaceElem::Deref]);
        rejects(
            with_locals(&locals, vec![assign(11, make(false, volatile))]),
            "T5",
        );
        // The place of a reference through a reference is not volatile.
        let through = projected(12, &[PlaceElem::Deref]);
        accepts(with_locals(&locals, vec![assign(11, make(false, through))]));
        // A cast from a reference goes to a raw pointer, never to a reference.
        let pointer = ptr(false, false, u);
        let cast = |from, to| Rvalue::Cast(copy(from), to);
        accepts(with_locals(
            &[shared, pointer],
            vec![assign(12, cast(11, pointer))],
        ));
        rejects(
            with_locals(&[pointer, shared], vec![assign(12, cast(11, shared))]),
            "T5",
        );
        rejects(
            with_locals(
                &[shared, usize_ty()],
                vec![assign(12, cast(11, usize_ty()))],
            ),
            "T5",
        );
    }

    /// The type of a `Ref` is volatile exactly when its place is (ADR 0112,
    /// T5): when the last pointer or reference on the path is volatile.
    #[test]
    fn t5_a_ref_is_volatile_exactly_when_its_place_is() {
        let u = u32_ty();
        // `_11: &u32`, `_12: &mut u32`, `_13: &volatile u32`,
        // `_14: &mut volatile u32`, `_15: *mut volatile u32`,
        // `_16: *mut u32`, `_17: *mut volatile *mut u32`.
        let locals = [
            reference(false, u),
            reference(true, u),
            volatile_reference(false, u),
            volatile_reference(true, u),
            ptr(true, true, u),
            ptr(true, false, u),
            ptr(true, true, ptr(true, false, u)),
        ];
        let borrow = |dest, mutable, from, projection: &[PlaceElem]| {
            with_locals(
                &locals,
                vec![Statement::Assign(
                    local(dest),
                    Rvalue::Ref {
                        mutable,
                        place: projected(from, projection),
                    },
                )],
            )
        };
        let deref = [PlaceElem::Deref];
        // Through a volatile pointer: `&volatile u32`, `&mut volatile u32`.
        accepts(borrow(13, false, 15, &deref));
        accepts(borrow(14, true, 15, &deref));
        rejects(borrow(11, false, 15, &deref), "T5");
        rejects(borrow(12, true, 15, &deref), "T5");
        rejects(borrow(14, false, 15, &deref), "T5");
        // Through a pointer that is not volatile: the reference is not.
        accepts(borrow(11, false, 16, &deref));
        accepts(borrow(12, true, 16, &deref));
        rejects(borrow(13, false, 16, &deref), "T5");
        rejects(borrow(14, true, 16, &deref), "T5");
        // Through a volatile reference, shared or mutable, and a shared
        // borrow of the mutable one.
        accepts(borrow(13, false, 13, &deref));
        accepts(borrow(14, true, 14, &deref));
        accepts(borrow(13, false, 14, &deref));
        rejects(borrow(11, false, 13, &deref), "T5");
        rejects(borrow(11, false, 14, &deref), "T5");
        // Through a reference that is not volatile.
        accepts(borrow(11, false, 12, &deref));
        rejects(borrow(13, false, 12, &deref), "T5");
        // The last pointer or reference decides: what a pointer reached
        // through a volatile one points to is not volatile.
        accepts(borrow(11, false, 17, &[PlaceElem::Deref, PlaceElem::Deref]));
        accepts(borrow(12, true, 17, &[PlaceElem::Deref, PlaceElem::Deref]));
        rejects(
            borrow(13, false, 17, &[PlaceElem::Deref, PlaceElem::Deref]),
            "T5",
        );
        // A volatile reference fits only its own type when copied or moved.
        let copied = |dest, from| {
            with_locals(
                &locals,
                vec![Statement::Assign(local(dest), Rvalue::Use(copy(from)))],
            )
        };
        accepts(copied(13, 13));
        rejects(copied(11, 13), "T5");
        rejects(copied(13, 11), "T5");
    }

    /// A volatile reference casts to the raw pointer of its volatility, and a
    /// volatile reference to a slice to the volatile raw slice (ADR 0112).
    #[test]
    fn t5_a_volatile_reference_casts_to_the_raw_pointer_of_its_volatility() {
        let u = u32_ty();
        let raw_slice = |volatile| ptr(false, volatile, unsized_u32());
        // `_11: &volatile u32`, `_12: *const volatile u32`, `_13: usize`,
        // `_14: &volatile [u32]`, `_15: *const volatile [u32]`,
        // `_16: *const [u32]`, `_17: &[u32]`.
        let locals = [
            volatile_reference(false, u),
            ptr(false, true, u),
            usize_ty(),
            volatile_reference(false, unsized_u32()),
            raw_slice(true),
            raw_slice(false),
            reference(false, unsized_u32()),
        ];
        let cast = |dest, from| {
            with_locals(
                &locals,
                vec![Statement::Assign(
                    local(dest),
                    Rvalue::Cast(copy(from), locals[dest as usize - 11]),
                )],
            )
        };
        accepts(cast(12, 11));
        // Not to an integer, which a reference does not cast to.
        rejects(cast(13, 11), "T5");
        // The raw slice of its mutability and volatility, no other.
        accepts(cast(15, 14));
        rejects(cast(16, 14), "T5");
        rejects(cast(15, 17), "T5");
        accepts(cast(16, 17));
    }

    #[test]
    fn t5_ref_of_a_peripheral_or_a_cluster_is_accepted_and_of_a_register_is_not() {
        let (outer, inner) = peripheral_with_clusters();
        let (outer, inner) = (Ty::Peripheral(outer), Ty::Peripheral(inner));
        let u = u32_ty();
        // `_11: *mut Outer`, `_12: &mut Outer`, `_13: &mut Inner`, `_14: &Inner`,
        // `_15: &u32`, `_16: &mut u32`.
        let locals = [
            ptr(true, false, outer),
            reference(true, outer),
            reference(true, inner),
            reference(false, inner),
            reference(false, u),
            reference(true, u),
        ];
        let borrow = |dest, mutable, projection: &[PlaceElem]| {
            with_locals(
                &locals,
                vec![Statement::Assign(
                    local(dest),
                    Rvalue::Ref {
                        mutable,
                        place: projected(11, projection),
                    },
                )],
            )
        };
        let deref = PlaceElem::Deref;
        let index = Local(8);
        // A peripheral, a cluster, an element of a cluster array.
        accepts(borrow(12, true, &[deref]));
        accepts(borrow(13, true, &[deref, PlaceElem::Field(2)]));
        accepts(borrow(14, false, &[deref, PlaceElem::Field(2)]));
        accepts(borrow(13, true, &[deref, PlaceElem::ConstElement(3, 1)]));
        accepts(borrow(13, true, &[deref, PlaceElem::Element(3, index)]));
        // A register, an element of a register array, and a register of a
        // cluster: a reference would reach them without their access mode.
        rejects(borrow(15, false, &[deref, PlaceElem::Field(0)]), "T5");
        rejects(
            borrow(16, true, &[deref, PlaceElem::ConstElement(1, 2)]),
            "T5",
        );
        rejects(
            borrow(15, false, &[deref, PlaceElem::Element(1, index)]),
            "T5",
        );
        rejects(
            borrow(16, true, &[deref, PlaceElem::Field(2), PlaceElem::Field(0)]),
            "T5",
        );
        rejects(
            borrow(
                15,
                false,
                &[deref, PlaceElem::ConstElement(3, 0), PlaceElem::Field(0)],
            ),
            "T5",
        );
        // The type is the place's: a cluster is no `&Outer`.
        rejects(borrow(12, true, &[deref, PlaceElem::Field(2)]), "T5");
    }

    // ---- Places of type `[T]` and references to slices (ADR 0109) ----

    /// `[u32]`.
    fn unsized_u32() -> Ty {
        Ty::Slice(Box::leak(Box::new(u32_ty())))
    }

    #[test]
    fn t1_index_applies_to_the_place_of_a_slice() {
        let usize_local = Local(8);
        let index = [PlaceElem::Deref, PlaceElem::Index(usize_local)];
        // `Index` of the `[T]` a raw slice points to, and a reference to a
        // slice refers to.
        accepts(reading(ptr(false, false, unsized_u32()), &index));
        accepts(reading(ptr(true, true, unsized_u32()), &index));
        accepts(reading(reference(false, unsized_u32()), &index));
        accepts(reading(reference(true, unsized_u32()), &index));
        // `ConstIndex` is for arrays.
        let constant = [PlaceElem::Deref, PlaceElem::ConstIndex(0)];
        rejects(reading(ptr(false, false, unsized_u32()), &constant), "T1");
        rejects(reading(reference(false, unsized_u32()), &constant), "T1");
        // `Index` of what is no array and no `[T]`.
        rejects(reading(reference(false, u32_ty()), &index), "T1");
        // The index is a `usize`, and the element's type is the slice's.
        let wrong = [PlaceElem::Deref, PlaceElem::Index(Local(1))];
        rejects(reading(reference(false, unsized_u32()), &wrong), "T2");
        // A place of type `[T]` is read whole by no one (T3), and has no
        // fields.
        rejects(
            reading(reference(false, unsized_u32()), &[PlaceElem::Deref]),
            "T3",
        );
        rejects(
            reading(
                reference(false, unsized_u32()),
                &[PlaceElem::Deref, PlaceElem::Field(0)],
            ),
            "T1",
        );
    }

    #[test]
    fn t1_const_subslice_applies_to_an_array_within_its_length() {
        let usize_local = Local(8);
        let array = Ty::Array(Box::leak(Box::new(u32_ty())), 4);
        // Followed by `Index`, so that the `[T]` in between is not read whole.
        let element = |from, to| {
            [
                PlaceElem::ConstSubslice(from, to),
                PlaceElem::Index(usize_local),
            ]
        };
        accepts(reading(array, &element(0, 4)));
        accepts(reading(array, &element(1, 3)));
        // Empty, at the length too.
        accepts(reading(array, &element(2, 2)));
        accepts(reading(array, &element(4, 4)));
        // `from <= to <= N`.
        rejects(reading(array, &element(3, 2)), "T1");
        rejects(reading(array, &element(0, 5)), "T1");
        rejects(reading(array, &element(5, 5)), "T1");
        // Not of a `[T]`, which `Subslice` is for, nor of what is no array.
        let through = [
            PlaceElem::Deref,
            PlaceElem::ConstSubslice(0, 1),
            PlaceElem::Index(usize_local),
        ];
        rejects(reading(reference(false, unsized_u32()), &through), "T1");
        rejects(reading(u32_ty(), &element(0, 0)), "T1");
    }

    #[test]
    fn t1_subslice_applies_to_an_array_or_a_slice_with_two_usize_bounds() {
        let usize_local = Local(8);
        let array = Ty::Array(Box::leak(Box::new(u32_ty())), 4);
        // Followed by `Index`, so that the `[T]` in between is not read whole.
        let element = [
            PlaceElem::Subslice(usize_local, usize_local),
            PlaceElem::Index(usize_local),
        ];
        accepts(reading(array, &element));
        // Of the `[T]` a raw slice points to and a reference to a slice
        // refers to, and of a sub-slice.
        let through = [
            PlaceElem::Deref,
            PlaceElem::Subslice(usize_local, usize_local),
            PlaceElem::Index(usize_local),
        ];
        accepts(reading(ptr(false, false, unsized_u32()), &through));
        accepts(reading(reference(true, unsized_u32()), &through));
        let nested = [
            PlaceElem::Deref,
            PlaceElem::Subslice(usize_local, usize_local),
            PlaceElem::Subslice(usize_local, usize_local),
            PlaceElem::Index(usize_local),
        ];
        accepts(reading(reference(false, unsized_u32()), &nested));
        // Of what is neither: the pointee of a thin pointer, an integer.
        rejects(reading(ptr(false, false, u32_ty()), &through), "T1");
        rejects(reading(reference(false, u32_ty()), &through), "T1");
        rejects(reading(u32_ty(), &element), "T1");
        // The bounds are `usize` (T2), each of them.
        let wrong = Local(1);
        for bounds in [(wrong, usize_local), (usize_local, wrong)] {
            let place = [
                PlaceElem::Subslice(bounds.0, bounds.1),
                PlaceElem::Index(usize_local),
            ];
            rejects(reading(array, &place), "T2");
        }
        // The `[T]` it makes is no value, and has no fields (U1, T1, T3).
        rejects(
            reading(array, &[PlaceElem::Subslice(usize_local, usize_local)]),
            "T3",
        );
        rejects(
            reading(
                array,
                &[
                    PlaceElem::Subslice(usize_local, usize_local),
                    PlaceElem::Field(0),
                ],
            ),
            "T1",
        );
    }

    #[test]
    fn r3_the_place_of_a_ref_may_be_a_subslice_of_an_array_or_a_slice() {
        let array = Ty::Array(Box::leak(Box::new(u32_ty())), 4);
        let slice = |mutable| reference(mutable, unsized_u32());
        let borrow =
            |dest, mutable, place| Statement::Assign(local(dest), Rvalue::Ref { mutable, place });
        // `_11: [u32; 4]`, `_12: &[u32]`, `_13: &mut [u32]`, `_14: &[u32; 4]`.
        let locals = [array, slice(false), slice(true), reference(false, array)];
        // Of an array, whole or in part, and of the array a reference refers to
        // (the conversion of ADR 0108).
        accepts(with_locals(
            &locals,
            vec![
                borrow(12, false, projected(11, &[PlaceElem::ConstSubslice(0, 4)])),
                borrow(13, true, projected(11, &[PlaceElem::ConstSubslice(1, 3)])),
                borrow(
                    12,
                    false,
                    projected(14, &[PlaceElem::Deref, PlaceElem::ConstSubslice(0, 4)]),
                ),
                // And a `Subslice`, of an array and of a `[T]` a reference
                // refers to.
                borrow(
                    13,
                    true,
                    projected(11, &[PlaceElem::Subslice(Local(8), Local(8))]),
                ),
                borrow(
                    12,
                    false,
                    projected(
                        12,
                        &[PlaceElem::Deref, PlaceElem::Subslice(Local(8), Local(8))],
                    ),
                ),
            ],
        ));
        // A `&mut` through the shared reference is R2's, whatever the place.
        rejects(
            with_locals(
                &locals,
                vec![borrow(
                    13,
                    true,
                    projected(14, &[PlaceElem::Deref, PlaceElem::ConstSubslice(0, 4)]),
                )],
            ),
            "R2",
        );
        // The type of the reference is the slice's, of the array's elements.
        rejects(
            with_locals(
                &[array, reference(false, Ty::Slice(&Ty::Bool))],
                vec![borrow(
                    12,
                    false,
                    projected(11, &[PlaceElem::ConstSubslice(0, 4)]),
                )],
            ),
            "T5",
        );
    }

    #[test]
    fn t5_ref_and_address_of_a_slice_place() {
        let u = u32_ty();
        let place = projected(10, &[PlaceElem::Deref]);
        let borrow = |mutable| Rvalue::Ref { mutable, place };
        let address = |mutable| Rvalue::AddressOf { mutable, place };
        let slice = |mutable, elem| reference(mutable, Ty::Slice(Box::leak(Box::new(elem))));
        let raw = |mutable, elem| ptr(mutable, false, Ty::Slice(Box::leak(Box::new(elem))));
        // A reference to a slice, or a raw slice, of the place's elements.
        accepts(assigning(slice(false, u), borrow(false)));
        accepts(assigning(slice(true, u), borrow(true)));
        accepts(assigning(raw(false, u), address(false)));
        accepts(assigning(raw(true, u), address(true)));
        // Not of other elements, a thin reference, or another mutability.
        rejects(assigning(slice(false, Ty::Bool), borrow(false)), "T5");
        rejects(assigning(reference(false, u), borrow(false)), "T5");
        rejects(assigning(slice(true, u), borrow(false)), "T5");
        rejects(assigning(slice(false, u), borrow(true)), "T5");
        rejects(assigning(raw(true, u), address(false)), "T5");
    }

    #[test]
    fn t5_a_reference_to_a_slice_fits_only_its_own_type() {
        let u = u32_ty();
        let shared = reference(false, unsized_u32());
        let unique = reference(true, unsized_u32());
        let raw_const = ptr(false, false, unsized_u32());
        let raw_mut = ptr(true, false, unsized_u32());
        let assign = |dest, rvalue| Statement::Assign(local(dest), rvalue);
        // `_11: &[u32]`, `_12: &mut [u32]`, `_13: *const [u32]`, `_14: *mut
        // [u32]`, `_15: &[u32]`.
        let locals = [shared, unique, raw_const, raw_mut, shared];
        accepts(with_locals(
            &locals,
            vec![assign(15, Rvalue::Use(copy(11)))],
        ));
        // Neither way between a reference and a raw slice is a `Use`: the
        // way out is a `Cast`, and nothing goes in.
        for (dest, from) in [(13, 11), (13, 12), (11, 13), (14, 12), (12, 14), (11, 12)] {
            let operand = if from == 12 {
                moved(local(from))
            } else {
                copy(from)
            };
            let found = with_locals(&locals, vec![assign(dest, Rvalue::Use(operand))]);
            assert_eq!(found, ["T5"], "_{dest} = use _{from}");
        }
        // `SliceLen` and `SliceAddress` read a reference to a slice as they
        // read a raw one; the address is a thin raw pointer of the same
        // mutability.
        let more = [
            shared,
            unique,
            usize_ty(),
            ptr(false, false, u),
            ptr(true, false, u),
        ];
        accepts(with_locals(
            &more,
            vec![
                assign(13, Rvalue::SliceLen(local(11))),
                assign(13, Rvalue::SliceLen(local(12))),
                assign(14, Rvalue::SliceAddress(local(11))),
                assign(15, Rvalue::SliceAddress(local(12))),
            ],
        ));
        let found = with_locals(
            &more,
            vec![
                assign(15, Rvalue::SliceAddress(local(11))),
                assign(13, Rvalue::SliceLen(local(1))),
            ],
        );
        assert_eq!(found, ["T5", "T5"]);
    }

    #[test]
    fn t5_a_reference_to_a_slice_casts_to_the_raw_slice_of_its_mutability() {
        let shared = reference(false, unsized_u32());
        let unique = reference(true, unsized_u32());
        let raw_const = ptr(false, false, unsized_u32());
        let raw_mut = ptr(true, false, unsized_u32());
        let bytes = ptr(
            false,
            false,
            Ty::Slice(Box::leak(Box::new(Ty::Int(IntTy::U8)))),
        );
        let volatile = ptr(false, true, unsized_u32());
        let assign = |dest, from| {
            // A `&mut` is moved, whatever else is read.
            let operand = if from == 12 {
                moved(local(from))
            } else {
                copy(from)
            };
            Statement::Assign(
                local(dest),
                Rvalue::Cast(
                    operand,
                    with_locals_ty(dest, &[shared, unique, raw_const, raw_mut, bytes, volatile]),
                ),
            )
        };
        // `_11: &[u32]`, `_12: &mut [u32]`, `_13: *const [u32]`, `_14: *mut
        // [u32]`, `_15: *const [u8]`, `_16: *const volatile [u32]`.
        let locals = [shared, unique, raw_const, raw_mut, bytes, volatile];
        accepts(with_locals(&locals, vec![assign(13, 11)]));
        accepts(with_locals(&locals, vec![assign(14, 12)]));
        // Another mutability, other elements, a volatile slice: rejected.
        for (dest, from) in [(14, 11), (13, 12), (15, 11), (16, 11)] {
            let found = with_locals(&locals, vec![assign(dest, from)]);
            assert_eq!(found, ["T5"], "_{dest} = _{from} as ..");
        }
        // Nothing casts to a reference, and a raw slice casts to no slice.
        rejects(
            with_locals(
                &locals,
                vec![Statement::Assign(local(11), Rvalue::Cast(copy(13), shared))],
            ),
            "T5",
        );
        rejects(
            with_locals(
                &locals,
                vec![Statement::Assign(
                    local(13),
                    Rvalue::Cast(copy(14), raw_const),
                )],
            ),
            "T5",
        );
        // A struct is no operand of a cast either, to a raw slice.
        let aggregate = Ty::Struct(pair());
        rejects(
            with_locals(
                &[aggregate, raw_const],
                vec![Statement::Assign(
                    local(12),
                    Rvalue::Cast(copy(11), raw_const),
                )],
            ),
            "T5",
        );
        // A reference to a slice casts to no thin pointer: MIR building goes
        // through the raw slice.
        let thin = ptr(false, false, u32_ty());
        rejects(
            with_locals(
                &[shared, thin],
                vec![Statement::Assign(local(12), Rvalue::Cast(copy(11), thin))],
            ),
            "T5",
        );
    }

    /// The type of the new local `n` among `types`, which `with_locals` numbers
    /// from 11.
    fn with_locals_ty(n: u32, types: &[Ty]) -> Ty {
        types[n as usize - 11]
    }

    #[test]
    fn u1_a_place_of_type_unsized_is_read_by_no_slice_operation() {
        let place = projected(10, &[PlaceElem::Deref]);
        let usize_dest = usize_ty();
        let address_dest = ptr(false, false, u32_ty());
        // The length and the address are a slice's, not those of the `[T]`
        // that a slice points to.
        rejects(assigning(usize_dest, Rvalue::SliceLen(place)), "U1");
        rejects(assigning(address_dest, Rvalue::SliceAddress(place)), "U1");
        // The slice itself is read by both.
        accepts(assigning(usize_dest, Rvalue::SliceLen(local(10))));
        // As an operand, a destination, a `switch` or an `asm` operand, the
        // place is read or written whole, which T3 says and reports.
        let mut body = valid();
        statement_of(
            &mut body,
            Statement::Assign(local(3), Rvalue::Use(Operand::Copy(place))),
        );
        breaks_only(&body, "T3");
        let mut body = valid();
        body.blocks[0].terminator = Terminator::Switch {
            discr: Operand::Copy(place),
            cases: &[(0, BasicBlock(1))],
            otherwise: BasicBlock(1),
        };
        breaks_only(&body, "T3");
    }

    #[test]
    fn r2_a_write_does_not_go_through_a_shared_reference() {
        let u = u32_ty();
        let shared = reference(false, u);
        let mutable = reference(true, u);
        // `_11: &u32`, `_12: &mut u32`, `_13: &u32`, `_14: &mut u32`.
        let locals = [shared, mutable, shared, mutable];
        let through = |n| projected(n, &[PlaceElem::Deref]);
        let assign = |place, rvalue| Statement::Assign(place, rvalue);
        // Reads and borrows `&` are fine through either.
        accepts(with_locals(
            &locals,
            vec![
                assign(local(3), Rvalue::Use(copy(1))),
                assign(
                    local(13),
                    Rvalue::Ref {
                        mutable: false,
                        place: through(11),
                    },
                ),
            ],
        ));
        // A write through `&mut` is fine; through `&` it is R2.
        accepts(with_locals(
            &locals,
            vec![assign(through(12), Rvalue::Use(copy(1)))],
        ));
        rejects(
            with_locals(&locals, vec![assign(through(11), Rvalue::Use(copy(1)))]),
            "R2",
        );
        // So are `&mut` and `&raw mut` of a place through `&`.
        rejects(
            with_locals(
                &locals,
                vec![assign(
                    local(14),
                    Rvalue::Ref {
                        mutable: true,
                        place: through(11),
                    },
                )],
            ),
            "R2",
        );
        rejects(
            with_locals(
                &[shared, ptr(true, false, u)],
                vec![assign(
                    local(12),
                    Rvalue::AddressOf {
                        mutable: true,
                        place: through(11),
                    },
                )],
            ),
            "R2",
        );
        // The destination of a call.
        rejects(
            with_locals(
                &locals,
                vec![Statement::Call {
                    dest: Some(through(11)),
                    callee: BodyId(0),
                    args: vec![copy(1)],
                }],
            ),
            "R2",
        );
        // A field of a struct held behind a shared reference.
        let pair = Ty::Struct(pair());
        rejects(
            with_locals(
                &[reference(false, pair)],
                vec![assign(
                    projected(11, &[PlaceElem::Deref, PlaceElem::Field(0)]),
                    Rvalue::Use(copy(1)),
                )],
            ),
            "R2",
        );
    }

    #[test]
    fn r3_the_place_of_a_ref_has_no_payload_or_tag() {
        let option = Ty::Enum(option());
        let u = u32_ty();
        // `_11: Option`, `_12: &u32`, `_13: &Option`.
        let locals = [option, reference(false, u), reference(false, option)];
        let assign = |dest, place| {
            Statement::Assign(
                local(dest),
                Rvalue::Ref {
                    mutable: false,
                    place,
                },
            )
        };
        accepts(with_locals(&locals, vec![assign(13, local(11))]));
        // The payload of an enum is reached by a `match`, never borrowed.
        let payload = PlaceElem::Payload {
            variant: 1,
            index: 0,
        };
        rejects(
            with_locals(&locals, vec![assign(12, projected(11, &[payload]))]),
            "R3",
        );
        let tag = Ty::Int(IntTy::U8);
        rejects(
            with_locals(
                &[option, reference(false, tag)],
                vec![assign(12, projected(11, &[PlaceElem::Tag]))],
            ),
            "R3",
        );
        // Fields, elements and dereferences are fine.
        let pair = Ty::Struct(pair());
        let array = Ty::Array(Box::leak(Box::new(u)), 4);
        accepts(with_locals(
            &[pair, reference(false, u)],
            vec![assign(12, projected(11, &[PlaceElem::Field(1)]))],
        ));
        accepts(with_locals(
            &[array, reference(false, u)],
            vec![assign(12, projected(11, &[PlaceElem::ConstIndex(3)]))],
        ));
        // The element of a cluster array, by a constant or by a local
        // (ADR 0064, 0112).
        let (outer, inner) = peripheral_with_clusters();
        let (outer, inner) = (Ty::Peripheral(outer), Ty::Peripheral(inner));
        for element in [
            PlaceElem::ConstElement(3, 1),
            PlaceElem::Element(3, Local(8)),
        ] {
            accepts(with_locals(
                &[ptr(true, false, outer), reference(false, inner)],
                vec![assign(12, projected(11, &[PlaceElem::Deref, element]))],
            ));
        }
    }

    #[test]
    fn r4_the_address_of_a_static_or_a_peripheral_is_held_by_a_temporary_written_once() {
        let u = u32_ty();
        let s = StaticRef::new(StaticId(0), "S".to_owned(), u, true, false);
        let p = PeripheralRef::new("UART".to_owned(), 0x4000_0000, peripheral());
        let address_of_s = || Rvalue::Use(Operand::Const(Const::Static(s)));
        let address_of_p = || Rvalue::Use(Operand::Const(Const::Peripheral(p)));
        let assign = |dest, rvalue| Statement::Assign(local(dest), rvalue);
        // `_11: *mut u32` and `_12: *mut P`; the temporaries are read through.
        let locals = [ptr(true, false, u), p.def().address_ty()];
        accepts(with_locals(
            &locals,
            vec![
                assign(11, address_of_s()),
                assign(
                    0,
                    Rvalue::Use(Operand::Copy(projected(11, &[PlaceElem::Deref]))),
                ),
                assign(12, address_of_p()),
                assign(
                    0,
                    Rvalue::Use(Operand::Copy(projected(
                        12,
                        &[PlaceElem::Deref, PlaceElem::Field(0)],
                    ))),
                ),
            ],
        ));
        // Not a named local: a `const static` assigned to a variable.
        let mut named = valid();
        named.locals.push(decl(locals[0]));
        named.locals[11].name = Some("x".to_owned());
        statement_of(&mut named, assign(11, address_of_s()));
        breaks_only(&named, "R4");
        // Nor a parameter.
        let mut param = valid();
        param.locals.push(decl(locals[0]));
        param.param_count = 11;
        statement_of(&mut param, assign(11, address_of_s()));
        breaks_only(&param, "R4");
        // Written a second time: by another address, a copy, a call's
        // destination or an `asm` output.
        let again =
            |second: Statement| with_locals(&locals, vec![assign(11, address_of_s()), second]);
        rejects(again(assign(11, address_of_s())), "R4");
        rejects(again(assign(11, Rvalue::Use(copy(4)))), "R4");
        rejects(
            again(Statement::Call {
                dest: Some(local(11)),
                callee: BodyId(0),
                args: Vec::new(),
            }),
            "R4",
        );
        let out = AsmOperand {
            reg: AsmReg::Any,
            kind: AsmOperandKind::Out {
                late: false,
                place: Some(local(11)),
            },
        };
        let writes = asm(AsmOptions::default(), Vec::new(), vec![out]);
        assert_eq!(again(Statement::InlineAsm(Box::new(writes))), ["R4"]);
        // A write through the pointer is no write of the temporary.
        accepts(again(assign(
            0,
            Rvalue::Use(Operand::Copy(projected(11, &[PlaceElem::Deref]))),
        )));
        // The place of the temporary itself is borrowed or its address taken.
        let borrowed = [locals[0], reference(false, locals[0])];
        rejects(
            with_locals(
                &borrowed,
                vec![
                    assign(11, address_of_s()),
                    assign(
                        12,
                        Rvalue::Ref {
                            mutable: false,
                            place: local(11),
                        },
                    ),
                ],
            ),
            "R4",
        );
        let taken = [locals[0], ptr(false, false, locals[0])];
        rejects(
            with_locals(
                &taken,
                vec![
                    assign(11, address_of_s()),
                    assign(
                        12,
                        Rvalue::AddressOf {
                            mutable: false,
                            place: local(11),
                        },
                    ),
                ],
            ),
            "R4",
        );
        // A peripheral's temporary is the same: a second write and `&raw const
        // _t` are rejected; `&raw mut P` copies it, which is no write of it.
        let twice = with_locals(
            &locals[1..],
            vec![assign(11, address_of_p()), assign(11, address_of_p())],
        );
        rejects(twice, "R4");
        let taken = [locals[1], ptr(false, false, locals[1])];
        rejects(
            with_locals(
                &taken,
                vec![
                    assign(11, address_of_p()),
                    assign(
                        12,
                        Rvalue::AddressOf {
                            mutable: false,
                            place: local(11),
                        },
                    ),
                ],
            ),
            "R4",
        );
        accepts(with_locals(
            &[locals[1], locals[1]],
            vec![
                assign(11, address_of_p()),
                assign(12, Rvalue::Use(copy(11))),
            ],
        ));
    }

    #[test]
    fn t5_slice_and_its_parts() {
        let u = u32_ty();
        let bytes = Ty::Int(IntTy::U8);
        let slice =
            |mutable, volatile, elem| ptr(mutable, volatile, Ty::Slice(Box::leak(Box::new(elem))));
        let make = |ptr, len| Rvalue::Slice {
            ptr: copy(ptr),
            len: copy(len),
        };
        // From a thin pointer to `T`, and from one to `[T; N]` (ADR 0031),
        // into a slice of any mutability and volatility.
        accepts(assigning(slice(true, false, u), make(4, 8)));
        accepts(assigning(slice(false, true, u), make(4, 8)));
        accepts(assigning(slice(true, false, bytes), make(ARRAY_PTR, 8)));
        // The length is a `usize`, the pointer is thin, the elements agree.
        rejects(assigning(slice(true, false, u), make(4, 1)), "T5");
        rejects(assigning(slice(true, false, u), make(10, 8)), "T5");
        rejects(assigning(slice(true, false, u), make(1, 8)), "T5");
        rejects(assigning(slice(true, false, bytes), make(4, 8)), "T5");
        rejects(assigning(u, make(4, 8)), "T5");
        // The address of a slice keeps its mutability and volatility.
        let address = |place| Rvalue::SliceAddress(local(place));
        accepts(assigning(ptr(true, false, u), address(10)));
        accepts(assigning(ptr(false, false, u), address(10)));
        rejects(assigning(ptr(false, true, u), address(10)), "T5");
        rejects(assigning(ptr(true, false, bytes), address(10)), "T5");
        rejects(assigning(u, address(1)), "T5");
        rejects(assigning(ptr(true, false, u), address(4)), "T5");
        // The length is a `usize`, of a slice.
        accepts(assigning(usize_ty(), Rvalue::SliceLen(local(10))));
        rejects(assigning(u, Rvalue::SliceLen(local(10))), "T5");
        rejects(assigning(usize_ty(), Rvalue::SliceLen(local(4))), "T5");
        // What `Builder::cast` builds: a slice into a slice of another
        // mutability and volatility, and a pointer to an array into a slice.
        accepts(assigning(
            slice(false, true, bytes),
            Rvalue::Use(copy(SLICE_M)),
        ));
        accepts(assigning(slice(true, false, bytes), make(ARRAY_PTR, 8)));
    }

    #[test]
    fn the_rules_of_types_do_not_cascade_from_what_failed_before() {
        // The operand names a local that does not exist: S7 only.
        let mut body = typed();
        statement_of(
            &mut body,
            Statement::Assign(local(BOOL), Rvalue::Use(copy(GHOST))),
        );
        breaks_only(&body, "S7");
        // The place is `[T]`: T3 only, whatever the rvalue.
        let mut body = typed();
        statement_of(
            &mut body,
            Statement::Assign(projected(10, &[PlaceElem::Deref]), Rvalue::Use(copy(1))),
        );
        breaks_only(&body, "T3");
        // The operand is `[T]`: T3 only.
        let mut body = typed();
        let slice = Operand::Copy(projected(10, &[PlaceElem::Deref]));
        statement_of(&mut body, Statement::Assign(local(3), Rvalue::Use(slice)));
        breaks_only(&body, "T3");
        // An `asm` output of type `[T]`: T3 only, not also T9.
        let mut body = typed();
        statement_of(
            &mut body,
            Statement::InlineAsm(Box::new(asm(
                AsmOptions::default(),
                Vec::new(),
                vec![AsmOperand {
                    reg: AsmReg::Any,
                    kind: AsmOperandKind::Out {
                        late: false,
                        place: Some(projected(10, &[PlaceElem::Deref])),
                    },
                }],
            ))),
        );
        breaks_only(&body, "T3");
    }

    #[test]
    fn t6_an_integer_constant_has_no_bit_above_its_width() {
        let int = |bits, ty| {
            assigning(
                Ty::Int(ty),
                Rvalue::Use(Operand::Const(Const::Int(bits, ty))),
            )
        };
        accepts(int(0xFF, IntTy::U8));
        rejects(int(0x100, IntTy::U8), "T6");
        accepts(int(0xFF, IntTy::I8));
        rejects(int(u64::MAX, IntTy::I8), "T6");
        accepts(int(0xFFFF_FFFF, IntTy::U32));
        rejects(int(0x1_0000_0000, IntTy::U32), "T6");
        // `usize` has the width of the target's pointers.
        accepts(int(IntTy::Usize.mask(), IntTy::Usize));
        rejects(int(IntTy::Usize.mask() + 1, IntTy::Usize), "T6");
        accepts(int(u64::MAX, IntTy::U64));
        accepts(int(u64::MAX, IntTy::I64));
        // Wherever an operand is, and in an `asm` `const`.
        let mut body = typed();
        statement_of(
            &mut body,
            Statement::Call {
                dest: None,
                callee: BodyId(0),
                args: vec![Operand::Const(Const::Int(0x100, IntTy::U8))],
            },
        );
        breaks_only(&body, "T6");
        for (bits, expected) in [(0xFF, Vec::new()), (0x1FF, vec!["T6"])] {
            let mut body = typed();
            statement_of(
                &mut body,
                Statement::InlineAsm(Box::new(asm(
                    AsmOptions::default(),
                    Vec::new(),
                    vec![AsmOperand {
                        reg: AsmReg::Any,
                        kind: AsmOperandKind::Const(bits, IntTy::U8),
                    }],
                ))),
            );
            assert_eq!(rules(&body), expected);
        }
    }

    #[test]
    fn t7_if_tests_a_bool_and_switch_an_integer_or_bool_with_distinct_cases() {
        let mut body = typed();
        body.blocks[0].terminator = Terminator::If {
            cond: copy(BOOL),
            then: BasicBlock(1),
            else_: BasicBlock(1),
        };
        assert!(check_body(&body).is_empty());
        body.blocks[0].terminator = Terminator::If {
            cond: copy(1),
            then: BasicBlock(1),
            else_: BasicBlock(1),
        };
        breaks_only(&body, "T7");

        const ONE: BasicBlock = BasicBlock(1);
        let switch = |discr: u32, cases: &'static [(u64, BasicBlock)]| {
            let mut body = typed();
            body.blocks[0].terminator = Terminator::Switch {
                discr: copy(discr),
                cases,
                otherwise: ONE,
            };
            rules(&body)
        };
        accepts(switch(BOOL, &[(0, ONE), (1, ONE)]));
        rejects(switch(BOOL, &[(0, ONE), (2, ONE)]), "T7");
        accepts(switch(U8, &[(0, ONE), (255, ONE)]));
        rejects(switch(U8, &[(0, ONE), (256, ONE)]), "T7");
        accepts(switch(1, &[(0xFFFF_FFFF, ONE)]));
        rejects(switch(1, &[(0x1_0000_0000, ONE)]), "T7");
        accepts(switch(U64, &[(u64::MAX, ONE)]));
        // Distinct.
        rejects(switch(1, &[(3, ONE), (3, ONE)]), "T7");
        rejects(switch(BOOL, &[(1, ONE), (0, ONE), (1, ONE)]), "T7");
        // Not an integer or `bool`.
        rejects(switch(4, &[]), "T7");
        rejects(switch(5, &[]), "T7");
        // One violation for each case at fault.
        assert_eq!(switch(U8, &[(256, ONE), (512, ONE)]), ["T7", "T7"]);
    }

    #[test]
    fn e1_each_case_on_the_tag_of_an_enum_is_the_value_of_one_variant() {
        const ONE: BasicBlock = BasicBlock(1);
        let on_tag = |e: EnumRef, cases: &'static [(u64, BasicBlock)]| {
            let mut body = valid();
            body.locals.push(decl(Ty::Enum(e)));
            let n = body.locals.len() as u32 - 1;
            body.blocks[0].terminator = Terminator::Switch {
                discr: Operand::Copy(projected(n, &[PlaceElem::Tag])),
                cases,
                otherwise: ONE,
            };
            rules(&body)
        };
        // `None` is 0 and `Some` is 1.
        accepts(on_tag(option(), &[(0, ONE), (1, ONE)]));
        accepts(on_tag(option(), &[(1, ONE)]));
        accepts(on_tag(option(), &[]));
        // A case that no variant has.
        rejects(on_tag(option(), &[(0, ONE), (2, ONE)]), "E1");
        // Two variants with one value, and a variant with none stored.
        let valued = |none: Option<u64>, some: Option<u64>| {
            let e = EnumRef::new(
                EnumId(2),
                "V".to_owned(),
                IntTy::U8,
                Layout { size: 1, align: 1 },
                true,
            );
            let value = |v: Option<u64>| v.map_or_else(Default::default, std::sync::OnceLock::from);
            e.def().set_variants(vec![
                Variant {
                    name: "None".to_owned(),
                    value: value(none),
                    payload: Vec::new(),
                },
                Variant {
                    name: "Some".to_owned(),
                    value: value(some),
                    payload: Vec::new(),
                },
            ]);
            e
        };
        rejects(on_tag(valued(Some(1), Some(1)), &[(1, ONE)]), "E1");
        rejects(on_tag(valued(Some(0), None), &[(1, ONE)]), "E1");
        accepts(on_tag(valued(Some(0), None), &[(0, ONE)]));
        // One violation for each case at fault; a tag copied elsewhere and a
        // `switch` on an integer are not looked at.
        assert_eq!(on_tag(option(), &[(2, ONE), (3, ONE)]), ["E1", "E1"]);
        accepts(on_tag_copy());
    }

    /// A `switch` on a `u8` local, with a case no enum has.
    fn on_tag_copy() -> Vec<&'static str> {
        let mut body = typed();
        body.blocks[0].terminator = Terminator::Switch {
            discr: copy(U8),
            cases: &[(9, BasicBlock(1))],
            otherwise: BasicBlock(1),
        };
        rules(&body)
    }

    #[test]
    fn t8_the_message_of_an_assert_is_a_shared_reference_to_a_slice_of_bytes() {
        let assertion = |message| {
            let mut body = typed();
            body.blocks[1].terminator = Terminator::Panic(
                PanicCause::AssertionFailed(Some((copy(message), span()))),
                None,
            );
            rules(&body)
        };
        // A local of type `ty` added to the ones of `typed`, moved if its type
        // is not copy.
        let message_of = |ty| {
            let mut body = typed();
            body.locals.push(decl(ty));
            let n = body.locals.len() as u32 - 1;
            let operand = if matches!(ty, Ty::Ref(r) if r.mutable) {
                moved(local(n))
            } else {
                copy(n)
            };
            body.blocks[1].terminator =
                Terminator::Panic(PanicCause::AssertionFailed(Some((operand, span()))), None);
            rules(&body)
        };
        let bytes = Ty::Int(IntTy::U8);
        let slice = |elem| Ty::Slice(Box::leak(Box::new(elem)));
        accepts(message_of(reference(false, slice(bytes))));
        // The raw slice of ADR 0031 is not a message any more (ADR 0116).
        rejects(assertion(SLICE_C), "T8");
        rejects(assertion(SLICE_M), "T8");
        rejects(assertion(ARRAY_PTR), "T8");
        rejects(assertion(1), "T8");
        rejects(assertion(10), "T8");
        // MIR building converts a `&mut [u8]` to a `&[u8]` first.
        rejects(message_of(reference(true, slice(bytes))), "T8");
        rejects(message_of(volatile_reference(false, slice(bytes))), "T8");
        rejects(message_of(reference(false, slice(u32_ty()))), "T8");
        rejects(
            message_of(reference(false, Ty::Array(Box::leak(Box::new(bytes)), 4))),
            "T8",
        );
    }

    #[test]
    fn t9_an_asm_value_is_an_integer_of_at_most_32_bits_or_a_thin_pointer() {
        let with = |kind: AsmOperandKind| {
            let mut body = typed();
            statement_of(
                &mut body,
                Statement::InlineAsm(Box::new(asm(
                    AsmOptions::default(),
                    Vec::new(),
                    vec![AsmOperand {
                        reg: AsmReg::Any,
                        kind,
                    }],
                ))),
            );
            rules(&body)
        };
        let input = |local| AsmOperandKind::In(copy(local));
        accepts(with(input(1)));
        accepts(with(input(U8)));
        accepts(with(input(8)));
        accepts(with(input(4)));
        rejects(with(input(U64)), "T9");
        rejects(with(input(BOOL)), "T9");
        rejects(with(input(SLICE_C)), "T9");
        rejects(with(input(5)), "T9");
        // An output's place, and an `inout`'s two parts.
        let output = |place| AsmOperandKind::Out {
            late: false,
            place: Some(local(place)),
        };
        accepts(with(output(3)));
        rejects(with(output(BOOL)), "T9");
        rejects(with(output(U64)), "T9");
        let inout = |value, place| AsmOperandKind::InOut {
            input: copy(value),
            place: Some(local(place)),
        };
        accepts(with(inout(1, 3)));
        rejects(with(inout(U64, 3)), "T9");
        rejects(with(inout(1, U64)), "T9");
        assert_eq!(with(inout(U64, U64)), ["T9", "T9"]);
        // `_` as an output has no place.
        accepts(with(AsmOperandKind::Out {
            late: false,
            place: None,
        }));
        // The same in a terminator.
        let mut body = typed();
        body.blocks[1].terminator = Terminator::InlineAsm(Box::leak(Box::new(asm(
            noreturn(),
            Vec::new(),
            vec![AsmOperand {
                reg: AsmReg::Any,
                kind: input(U64),
            }],
        ))));
        breaks_only(&body, "T9");
    }

    // ---- Moves (ADR 0098, M1 to M4) ----

    /// `struct Handle { n: u32 }`, not copy.
    fn handle() -> StructRef {
        let s = StructRef::new(
            "Handle".to_owned(),
            Layout { size: 4, align: 4 },
            false,
            false,
            false,
        );
        s.def().set_fields(vec![Field {
            name: "n".to_owned(),
            ty: u32_ty(),
            offset: 0,
        }]);
        s
    }

    /// `struct Wrapper { h: Handle, n: u32, items: [Handle; 2] }`, not copy.
    fn wrapper() -> StructRef {
        let s = StructRef::new(
            "Wrapper".to_owned(),
            Layout { size: 16, align: 4 },
            false,
            false,
            false,
        );
        let field = |name: &str, ty, offset| Field {
            name: name.to_owned(),
            ty,
            offset,
        };
        s.def().set_fields(vec![
            field("h", Ty::Struct(handle()), 0),
            field("n", u32_ty(), 4),
            field("items", handles(2), 8),
        ]);
        s
    }

    /// `[Handle; len]`.
    fn handles(len: u64) -> Ty {
        Ty::Array(Box::leak(Box::new(Ty::Struct(handle()))), len)
    }

    /// `enum Slot { Free, Full(Handle) }`, not copy, with a `u8` tag.
    fn slot() -> EnumRef {
        let e = EnumRef::new(
            EnumId(1),
            "Slot".to_owned(),
            IntTy::U8,
            Layout { size: 8, align: 4 },
            false,
        );
        e.def().set_variants(vec![
            Variant {
                name: "Free".to_owned(),
                value: std::sync::OnceLock::from(0),
                payload: Vec::new(),
            },
            Variant {
                name: "Full".to_owned(),
                value: std::sync::OnceLock::from(1),
                payload: vec![Field {
                    name: "0".to_owned(),
                    ty: Ty::Struct(handle()),
                    offset: 4,
                }],
            },
        ]);
        e
    }

    /// `struct Marked { h: Handle }` declared `#[copy]`, which it must not
    /// be: its field is not copy.
    fn marked() -> StructRef {
        let s = StructRef::new(
            "Marked".to_owned(),
            Layout { size: 4, align: 4 },
            false,
            true,
            false,
        );
        s.def().set_fields(vec![Field {
            name: "h".to_owned(),
            ty: Ty::Struct(handle()),
            offset: 0,
        }]);
        s
    }

    fn moved(place: Place) -> Operand {
        Operand::Move(place, span())
    }

    /// The rules broken by a call that passes, as `operand` reads it,
    /// `projection` of a new local of type `ty`.
    fn passing(
        ty: Ty,
        projection: &[PlaceElem],
        operand: fn(Place) -> Operand,
    ) -> Vec<&'static str> {
        let mut body = valid();
        body.locals.push(decl(ty));
        let n = body.locals.len() as u32 - 1;
        statement_of(
            &mut body,
            Statement::Call {
                dest: None,
                callee: BodyId(0),
                args: vec![operand(projected(n, projection))],
            },
        );
        rules(&body)
    }

    /// The rules broken by a body with a new local of type `ty`.
    fn declaring(ty: Ty) -> Vec<&'static str> {
        let mut body = valid();
        body.locals.push(decl(ty));
        rules(&body)
    }

    #[test]
    fn m1_a_copy_reads_a_place_of_a_copy_type() {
        let copying = |ty, projection: &[PlaceElem]| passing(ty, projection, Operand::Copy);
        let array = |ty| Ty::Array(Box::leak(Box::new(ty)), 2);
        accepts(copying(u32_ty(), &[]));
        accepts(copying(Ty::Struct(pair()), &[]));
        accepts(copying(Ty::Enum(option()), &[]));
        accepts(copying(array(u32_ty()), &[]));
        accepts(copying(ptr(true, false, Ty::Struct(handle())), &[]));
        // A copy part of a non-copy struct.
        accepts(copying(Ty::Struct(wrapper()), &[PlaceElem::Field(1)]));
        rejects(copying(Ty::Struct(handle()), &[]), "M1");
        rejects(copying(Ty::Enum(slot()), &[]), "M1");
        rejects(copying(handles(2), &[]), "M1");
        rejects(copying(array(handles(2)), &[]), "M1");
        rejects(copying(Ty::Struct(wrapper()), &[PlaceElem::Field(0)]), "M1");
        // Valid MIR beside: the value of a non-copy parameter moved.
        let held = Ty::Struct(handle());
        let mut body = valid();
        body.ret = held;
        body.locals[0] = decl(held);
        body.locals[1] = decl(held);
        body.blocks[0].statements = vec![Statement::Assign(local(0), Rvalue::Use(moved(local(1))))];
        assert!(check_body(&body).is_empty(), "{:#?}", check_body(&body));
    }

    #[test]
    fn m2_a_move_reads_a_place_of_a_non_copy_type() {
        let moving = |ty, projection: &[PlaceElem]| passing(ty, projection, moved);
        let payload = PlaceElem::Payload {
            variant: 1,
            index: 0,
        };
        accepts(moving(Ty::Struct(handle()), &[]));
        accepts(moving(Ty::Enum(slot()), &[]));
        accepts(moving(handles(2), &[]));
        accepts(moving(Ty::Struct(wrapper()), &[PlaceElem::Field(0)]));
        accepts(moving(Ty::Enum(slot()), &[payload]));
        rejects(moving(u32_ty(), &[]), "M2");
        rejects(moving(Ty::Struct(pair()), &[]), "M2");
        rejects(moving(Ty::Enum(option()), &[]), "M2");
        rejects(moving(ptr(true, false, Ty::Struct(handle())), &[]), "M2");
        rejects(moving(Ty::Struct(wrapper()), &[PlaceElem::Field(1)]), "M2");
    }

    #[test]
    fn m3_the_place_of_a_move_is_a_local_followed_by_fields_and_payloads() {
        let moving = |ty, projection: &[PlaceElem]| passing(ty, projection, moved);
        let to_handle = ptr(true, false, Ty::Struct(handle()));
        // Through a pointer, in an array, after a field.
        rejects(moving(to_handle, &[PlaceElem::Deref]), "M3");
        rejects(
            moving(
                ptr(true, false, handles(2)),
                &[PlaceElem::Deref, PlaceElem::ConstIndex(1)],
            ),
            "M3",
        );
        rejects(moving(handles(2), &[PlaceElem::ConstIndex(1)]), "M3");
        rejects(moving(handles(2), &[PlaceElem::Index(Local(8))]), "M3");
        rejects(
            moving(
                Ty::Struct(wrapper()),
                &[PlaceElem::Field(2), PlaceElem::ConstIndex(0)],
            ),
            "M3",
        );
        rejects(moving(to_handle, &[PlaceElem::Offset(Local(8))]), "M3");
        // A local bound to read-only data.
        let mut body = valid();
        body.locals.push(LocalDecl {
            ty: Ty::Struct(handle()),
            name: None,
            constant: Some(DataId(0)),
        });
        let n = body.locals.len() as u32 - 1;
        statement_of(
            &mut body,
            Statement::Call {
                dest: None,
                callee: BodyId(0),
                args: vec![moved(local(n))],
            },
        );
        breaks_only(&body, "M3");
        // A projection T1 rejects is not checked against M3, nor M2.
        rejects(moving(Ty::Struct(handle()), &[PlaceElem::Deref]), "T1");
        rejects(moving(Ty::Struct(handle()), &[PlaceElem::Tag]), "T1");
        rejects(moving(Ty::Struct(handle()), &[PlaceElem::Field(5)]), "T1");
    }

    #[test]
    fn m4_a_type_marked_copy_has_copy_parts_only() {
        accepts(declaring(Ty::Struct(pair())));
        accepts(declaring(Ty::Enum(option())));
        accepts(declaring(Ty::Struct(wrapper())));
        accepts(declaring(Ty::Enum(slot())));
        // A pointer to it is not looked into: nothing contains it by value.
        accepts(declaring(ptr(true, false, Ty::Struct(marked()))));
        rejects(declaring(Ty::Struct(marked())), "M4");
        // Through an array, and as a field of a type that is not marked.
        rejects(
            declaring(Ty::Array(Box::leak(Box::new(Ty::Struct(marked()))), 3)),
            "M4",
        );
        let outer = StructRef::new(
            "Outer".to_owned(),
            Layout { size: 4, align: 4 },
            false,
            false,
            false,
        );
        outer.def().set_fields(vec![Field {
            name: "m".to_owned(),
            ty: Ty::Struct(marked()),
            offset: 0,
        }]);
        rejects(declaring(Ty::Struct(outer)), "M4");
        // An enum with payloads, at a payload value.
        let flagged = EnumRef::new(
            EnumId(2),
            "Flagged".to_owned(),
            IntTy::U8,
            Layout { size: 8, align: 4 },
            true,
        );
        flagged.def().set_variants(vec![Variant {
            name: "Held".to_owned(),
            value: std::sync::OnceLock::from(0),
            payload: vec![
                Field {
                    name: "0".to_owned(),
                    ty: u32_ty(),
                    offset: 4,
                },
                Field {
                    name: "1".to_owned(),
                    ty: Ty::Struct(handle()),
                    offset: 8,
                },
            ],
        }]);
        rejects(declaring(Ty::Enum(flagged)), "M4");
        // Each definition once, however many locals have its type.
        let shared = marked();
        let mut body = valid();
        body.locals.extend([
            decl(Ty::Struct(shared)),
            decl(Ty::Struct(shared)),
            decl(Ty::Array(Box::leak(Box::new(Ty::Struct(shared))), 2)),
        ]);
        breaks_only(&body, "M4");
    }

    // ---- Linear values (ADR 0103, L1 to L4) ----

    /// A struct of the given kind, with a `u32` field `n` and the fields
    /// `more` after it.
    fn kind(name: &str, copy: bool, linear: bool, more: Vec<(&str, Ty)>) -> StructRef {
        let s = StructRef::new(
            name.to_owned(),
            Layout { size: 4, align: 4 },
            false,
            copy,
            linear,
        );
        let mut fields = vec![Field {
            name: "n".to_owned(),
            ty: u32_ty(),
            offset: 0,
        }];
        fields.extend(more.into_iter().map(|(name, ty)| Field {
            name: name.to_owned(),
            ty,
            offset: 4,
        }));
        s.def().set_fields(fields);
        s
    }

    /// `#[linear] struct Transfer { n: u32 }`.
    fn transfer() -> StructRef {
        thread_local! {
            static MADE: StructRef = kind("Transfer", false, true, Vec::new());
        }
        MADE.with(|s| *s)
    }

    /// `[Transfer; len]`.
    fn transfers(len: u64) -> Ty {
        Ty::Array(Box::leak(Box::new(Ty::Struct(transfer()))), len)
    }

    /// `struct Holds { n: u32, t: Transfer }`, not marked, linear by its field.
    fn holds() -> StructRef {
        thread_local! {
            static MADE: StructRef =
                kind("Holds", false, false, vec![("t", Ty::Struct(transfer()))]);
        }
        MADE.with(|s| *s)
    }

    /// `#[linear] struct Link { n: u32, t: Transfer }`: a linear struct
    /// holding another.
    fn link() -> StructRef {
        thread_local! {
            static MADE: StructRef =
                kind("Link", false, true, vec![("t", Ty::Struct(transfer()))]);
        }
        MADE.with(|s| *s)
    }

    /// `enum Lent { Free, Full(Transfer) }`, a `u8` tag, linear by its payload.
    fn lent() -> EnumRef {
        thread_local! {
            static MADE: EnumRef = made_lent();
        }
        MADE.with(|e| *e)
    }

    fn made_lent() -> EnumRef {
        let e = EnumRef::new(
            EnumId(3),
            "Lent".to_owned(),
            IntTy::U8,
            Layout { size: 8, align: 4 },
            false,
        );
        e.def().set_variants(vec![
            Variant {
                name: "Free".to_owned(),
                value: std::sync::OnceLock::from(0),
                payload: Vec::new(),
            },
            Variant {
                name: "Full".to_owned(),
                value: std::sync::OnceLock::from(1),
                payload: vec![Field {
                    name: "0".to_owned(),
                    ty: Ty::Struct(transfer()),
                    offset: 4,
                }],
            },
        ]);
        e
    }

    /// The rules broken by `new` of `projection` of a new local of type `ty`.
    fn newing(ty: Ty, projection: &[PlaceElem]) -> Vec<&'static str> {
        let mut body = valid();
        body.locals.push(decl(ty));
        let n = body.locals.len() as u32 - 1;
        statement_of(&mut body, Statement::New(projected(n, projection), span()));
        rules(&body)
    }

    #[test]
    fn l1_new_names_a_place_of_a_struct_marked_linear() {
        let payload = PlaceElem::Payload {
            variant: 1,
            index: 0,
        };
        accepts(newing(Ty::Struct(transfer()), &[]));
        accepts(newing(Ty::Struct(link()), &[]));
        // A part of a place, through fields and payload values.
        accepts(newing(Ty::Struct(link()), &[PlaceElem::Field(1)]));
        accepts(newing(Ty::Struct(holds()), &[PlaceElem::Field(1)]));
        accepts(newing(Ty::Enum(lent()), &[payload]));
        // A struct that is not marked, whatever it holds, and other types.
        rejects(newing(Ty::Struct(holds()), &[]), "L1");
        rejects(newing(Ty::Struct(handle()), &[]), "L1");
        rejects(newing(u32_ty(), &[]), "L1");
        rejects(newing(Ty::Enum(lent()), &[]), "L1");
        rejects(newing(Ty::Struct(link()), &[PlaceElem::Field(0)]), "L1");
        // Through a pointer, once, though the pointee is a linear struct.
        let to = ptr(true, false, Ty::Struct(transfer()));
        rejects(newing(to, &[PlaceElem::Deref]), "L1");
        rejects(newing(to, &[PlaceElem::Offset(Local(8))]), "L1");
        // A local bound to read-only data.
        let mut body = valid();
        body.locals.push(LocalDecl {
            ty: Ty::Struct(transfer()),
            name: None,
            constant: Some(DataId(0)),
        });
        let n = body.locals.len() as u32 - 1;
        statement_of(&mut body, Statement::New(local(n), span()));
        breaks_only(&body, "L1");
        // A local that does not exist, or a projection T1 rejects, is not
        // judged again.
        let mut body = valid();
        statement_of(&mut body, Statement::New(local(99), span()));
        breaks_only(&body, "S7");
        rejects(newing(Ty::Struct(transfer()), &[PlaceElem::Field(5)]), "T1");
    }

    /// The L1 violation for a bad projection names the place up to it in the
    /// form of the dump, not the `Debug` form of the projection.
    #[test]
    fn l1_names_the_place_in_the_dump_form() {
        let to = ptr(true, false, Ty::Struct(transfer()));
        let mut body = valid();
        body.locals.push(decl(to));
        let n = body.locals.len() as u32 - 1;
        statement_of(
            &mut body,
            Statement::New(projected(n, &[PlaceElem::Deref]), span()),
        );
        let texts: Vec<String> = check_body(&body)
            .into_iter()
            .filter(|violation| violation.rule == "L1")
            .map(|violation| violation.text)
            .collect();
        let expected = format!("`new` of a place through `(*_{n})`, not a field or a payload");
        assert_eq!(texts, [expected]);
    }

    /// The rules broken by `end` of `projection` of a new local of type `ty`.
    fn ending(ty: Ty, projection: &[PlaceElem]) -> Vec<&'static str> {
        let mut body = valid();
        body.locals.push(decl(ty));
        let n = body.locals.len() as u32 - 1;
        statement_of(&mut body, Statement::End(projected(n, projection), span()));
        rules(&body)
    }

    #[test]
    fn l1_end_names_a_place_of_a_struct_marked_linear() {
        let payload = PlaceElem::Payload {
            variant: 1,
            index: 0,
        };
        accepts(ending(Ty::Struct(transfer()), &[]));
        accepts(ending(Ty::Struct(link()), &[]));
        // A part of a place, through fields and payload values.
        accepts(ending(Ty::Struct(link()), &[PlaceElem::Field(1)]));
        accepts(ending(Ty::Struct(holds()), &[PlaceElem::Field(1)]));
        accepts(ending(Ty::Enum(lent()), &[payload]));
        // A struct that is not marked, whatever it holds, and other types.
        rejects(ending(Ty::Struct(holds()), &[]), "L1");
        rejects(ending(Ty::Struct(handle()), &[]), "L1");
        rejects(ending(u32_ty(), &[]), "L1");
        rejects(ending(Ty::Enum(lent()), &[]), "L1");
        // Through a pointer, once, though the pointee is a linear struct.
        let to = ptr(true, false, Ty::Struct(transfer()));
        rejects(ending(to, &[PlaceElem::Deref]), "L1");
        rejects(ending(to, &[PlaceElem::Offset(Local(8))]), "L1");
        // A local bound to read-only data.
        let mut body = valid();
        body.locals.push(LocalDecl {
            ty: Ty::Struct(transfer()),
            name: None,
            constant: Some(DataId(0)),
        });
        let n = body.locals.len() as u32 - 1;
        statement_of(&mut body, Statement::End(local(n), span()));
        breaks_only(&body, "L1");
        // A local that does not exist is not judged again.
        let mut body = valid();
        statement_of(&mut body, Statement::End(local(99), span()));
        breaks_only(&body, "S7");
    }

    #[test]
    fn l2_no_struct_is_marked_both_copy_and_linear() {
        accepts(declaring(Ty::Struct(transfer())));
        let both = kind("Both", true, true, Vec::new());
        rejects(declaring(Ty::Struct(both)), "L2");
        // Through a field, and a pointer that is not looked into: each
        // definition once.
        let outer = kind("Outer", false, false, vec![("b", Ty::Struct(both))]);
        let mut body = valid();
        body.locals.extend([
            decl(Ty::Struct(both)),
            decl(Ty::Struct(outer)),
            decl(ptr(true, false, Ty::Struct(both))),
        ]);
        breaks_only(&body, "L2");
    }

    #[test]
    fn l3_no_local_reaches_an_array_or_a_slice_of_linear_elements() {
        let slice = |elem| Ty::Slice(Box::leak(Box::new(elem)));
        let array = |elem, len| Ty::Array(Box::leak(Box::new(elem)), len);
        accepts(declaring(Ty::Struct(transfer())));
        accepts(declaring(Ty::Enum(lent())));
        accepts(declaring(ptr(true, false, Ty::Struct(transfer()))));
        accepts(declaring(array(u32_ty(), 2)));
        accepts(declaring(ptr(false, false, slice(u32_ty()))));
        rejects(declaring(transfers(2)), "L3");
        // An element that is linear by what it holds.
        rejects(declaring(array(Ty::Struct(holds()), 2)), "L3");
        rejects(declaring(array(Ty::Enum(lent()), 2)), "L3");
        // A pointer to a slice, and to an array.
        rejects(
            declaring(ptr(false, false, slice(Ty::Struct(transfer())))),
            "L3",
        );
        rejects(declaring(ptr(true, false, transfers(3))), "L3");
        // Nested arrays are one fault, at the inner array.
        rejects(declaring(array(transfers(2), 2)), "L3");
        // Through a field and a payload value.
        let table = kind("Table", false, false, vec![("slots", transfers(2))]);
        rejects(declaring(Ty::Struct(table)), "L3");
        let row = EnumRef::new(
            EnumId(4),
            "Row".to_owned(),
            IntTy::U8,
            Layout { size: 12, align: 4 },
            false,
        );
        row.def().set_variants(vec![Variant {
            name: "Full".to_owned(),
            value: std::sync::OnceLock::from(0),
            payload: vec![Field {
                name: "0".to_owned(),
                ty: transfers(2),
                offset: 4,
            }],
        }]);
        rejects(declaring(Ty::Enum(row)), "L3");
        // Through the pointee of a field.
        let aims = kind(
            "Aims",
            false,
            false,
            vec![("to", ptr(true, false, transfers(2)))],
        );
        rejects(declaring(Ty::Struct(aims)), "L3");
        // Each definition once, however many locals reach it.
        let mut body = valid();
        body.locals.extend([
            decl(Ty::Struct(table)),
            decl(Ty::Struct(table)),
            decl(ptr(true, false, Ty::Struct(table))),
        ]);
        breaks_only(&body, "L3");
    }

    #[test]
    fn l3_no_static_is_linear_or_reaches_an_array_of_linear_elements() {
        let with = |ty| {
            let mut mir = program();
            let id = mir.statics.len() as u32;
            mir.statics.push(Static {
                def: StaticRef::new(StaticId(id), "L".to_owned(), ty, false, true),
                bytes: Vec::new(),
                align: 4,
                relocations: Vec::new(),
            });
            program_rules(&mir)
        };
        assert_eq!(with(u32_ty()), Vec::<&str>::new());
        // A pointer to a linear struct is held, and nothing else.
        assert_eq!(
            with(ptr(false, false, Ty::Struct(transfer()))),
            Vec::<&str>::new()
        );
        assert_eq!(with(Ty::Struct(transfer())), ["L3"]);
        assert_eq!(with(Ty::Struct(holds())), ["L3"]);
        assert_eq!(with(Ty::Enum(lent())), ["L3"]);
        // An array of linear elements is the array's fault, once, and not
        // also a static of a linear type.
        assert_eq!(with(transfers(2)), ["L3"]);
        let table = kind("Table", false, false, vec![("slots", transfers(2))]);
        assert_eq!(with(Ty::Struct(table)), ["L3"]);
    }

    /// `struct Holder { n: u32, r: &u32 }` and `enum Held { Full(&u32) }`: the
    /// definitions that hold a reference.
    fn holding_references() -> (StructRef, EnumRef) {
        let holder = kind(
            "Holder",
            false,
            false,
            vec![("r", reference(false, u32_ty()))],
        );
        let held = EnumRef::new(
            EnumId(5),
            "Held".to_owned(),
            IntTy::U8,
            Layout { size: 8, align: 4 },
            false,
        );
        held.def().set_variants(vec![Variant {
            name: "Full".to_owned(),
            value: std::sync::OnceLock::from(0),
            payload: vec![Field {
                name: "0".to_owned(),
                ty: reference(true, u32_ty()),
                offset: 4,
            }],
        }]);
        (holder, held)
    }

    #[test]
    fn r1_a_reference_is_only_the_type_of_a_local() {
        let array = |elem, len| Ty::Array(Box::leak(Box::new(elem)), len);
        let slice = |elem| Ty::Slice(Box::leak(Box::new(elem)));
        let shared = reference(false, u32_ty());
        accepts(declaring(shared));
        accepts(declaring(reference(true, Ty::Struct(pair()))));
        accepts(declaring(reference(false, array(u32_ty(), 2))));
        // A pointer to a reference's referent is a pointer to a `u32`.
        accepts(declaring(ptr(false, false, u32_ty())));
        // A referent, an element, a pointee.
        rejects(declaring(reference(false, shared)), "R1");
        rejects(declaring(reference(true, reference(true, u32_ty()))), "R1");
        rejects(declaring(array(shared, 2)), "R1");
        rejects(declaring(ptr(false, false, slice(shared))), "R1");
        rejects(declaring(ptr(true, false, shared)), "R1");
        // A field, and a payload value.
        let (holder, held) = holding_references();
        rejects(declaring(Ty::Struct(holder)), "R1");
        rejects(declaring(Ty::Enum(held)), "R1");
        // Through a pointer to a definition, and an array of one.
        rejects(declaring(ptr(true, false, Ty::Struct(holder))), "R1");
        rejects(declaring(array(Ty::Enum(held), 2)), "R1");
        // Each definition once, however many locals reach it.
        let mut body = valid();
        body.locals.extend([
            decl(Ty::Struct(holder)),
            decl(Ty::Struct(holder)),
            decl(ptr(true, false, Ty::Struct(holder))),
        ]);
        breaks_only(&body, "R1");
    }

    /// `fn f(params) -> ret`, with no statement: `_0` and the parameters are
    /// its only locals, and `bb0` returns. An external body has no block.
    fn signature(ret: Ty, params: &[Ty], external: bool) -> Body {
        let mut body = valid();
        body.ret = ret;
        body.param_count = params.len();
        body.locals = std::iter::once(ret)
            .chain(params.iter().copied())
            .map(decl)
            .collect();
        body.external = external;
        body.blocks = if external {
            Vec::new()
        } else {
            vec![block(Vec::new(), Terminator::Return)]
        };
        body
    }

    /// The rules broken by `fn f(params) -> ret`.
    fn returning(ret: Ty, params: &[Ty]) -> Vec<&'static str> {
        rules(&signature(ret, params, false))
    }

    #[test]
    fn r1_a_body_returns_a_reference_at_its_top_only() {
        let slice = |elem| Ty::Slice(Box::leak(Box::new(elem)));
        let shared = reference(false, u32_ty());
        let exclusive = reference(true, u32_ty());
        let bytes = reference(false, slice(u32_ty()));
        // `fn f(_1: &u32) -> &u32 { _0 = copy _1; return }`, and the others.
        accepts(returning(shared, &[shared]));
        accepts(returning(exclusive, &[exclusive]));
        accepts(returning(bytes, &[bytes]));
        // A referent, an element: the type's fault, once, as for any local.
        rejects(returning(reference(false, shared), &[]), "R1");
        rejects(
            returning(Ty::Array(Box::leak(Box::new(shared)), 2), &[]),
            "R1",
        );
        // A return type that holds one is the type's fault as well, once.
        let (holder, _) = holding_references();
        let mut body = valid();
        body.ret = Ty::Struct(holder);
        body.locals[0] = decl(Ty::Struct(holder));
        body.locals[1] = decl(Ty::Struct(holder));
        body.blocks[0].statements[0] = Statement::Assign(local(0), Rvalue::Use(moved(local(1))));
        breaks_only(&body, "R1");
    }

    #[test]
    fn r5_a_result_is_tied_to_at_most_one_reference_parameter() {
        let shared = reference(false, u32_ty());
        let exclusive = reference(true, u32_ty());
        let bytes = reference(false, Ty::Slice(Box::leak(Box::new(u32_ty()))));
        let raw = ptr(true, false, u32_ty());
        // The rows of ADR 0118's table: one `&` or `&mut` parameter with a
        // `&T` result, one `&mut` with a `&mut T`, none with a `&T`.
        accepts(returning(shared, &[shared]));
        accepts(returning(shared, &[exclusive]));
        accepts(returning(exclusive, &[exclusive]));
        accepts(returning(bytes, &[]));
        accepts(returning(shared, &[]));
        // A parameter that is no reference counts for nothing.
        accepts(returning(shared, &[raw, shared, u32_ty()]));
        accepts(returning(exclusive, &[usize_ty(), exclusive, raw]));
        accepts(returning(shared, &[raw, Ty::Struct(pair()), u32_ty()]));
        // A volatile result of a volatile parameter.
        let volatile = volatile_reference(false, u32_ty());
        let volatile_mut = volatile_reference(true, u32_ty());
        accepts(returning(volatile, &[volatile]));
        accepts(returning(volatile_mut, &[volatile_mut]));
        // A body with no reference result is no concern of R5, whatever its
        // parameters.
        accepts(returning(u32_ty(), &[shared, exclusive]));
        accepts(returning(raw, &[shared, exclusive]));
        // An external body is judged by its signature too.
        let external = |ret, params: &[Ty]| rules(&signature(ret, params, true));
        accepts(external(shared, &[exclusive]));
        accepts(external(exclusive, &[exclusive]));
        accepts(external(shared, &[]));
        rejects(external(shared, &[shared, shared]), "R5");
        rejects(external(exclusive, &[shared]), "R5");
        rejects(external(exclusive, &[]), "R5");
        rejects(external(volatile, &[]), "R5");

        // Two reference parameters, whatever the result.
        rejects(returning(shared, &[shared, shared]), "R5");
        rejects(returning(shared, &[shared, exclusive]), "R5");
        rejects(returning(bytes, &[u32_ty(), bytes, exclusive]), "R5");
        // The clause on the tied parameter is not judged beside the first:
        // one fault, one violation.
        rejects(returning(exclusive, &[shared, shared]), "R5");
        rejects(returning(exclusive, &[exclusive, exclusive]), "R5");
        // A `&mut` result with one `&` parameter.
        rejects(returning(exclusive, &[shared]), "R5");
        rejects(returning(exclusive, &[raw, shared]), "R5");
        // A `&mut` result with no reference parameter, a raw pointer and a
        // struct by value included.
        rejects(returning(exclusive, &[]), "R5");
        rejects(returning(exclusive, &[raw, u32_ty()]), "R5");
        rejects(returning(exclusive, &[Ty::Struct(pair())]), "R5");
        // A volatile result with no reference parameter, shared or `&mut`.
        rejects(returning(volatile, &[]), "R5");
        rejects(returning(volatile, &[raw]), "R5");
        rejects(returning(volatile_mut, &[]), "R5");
    }

    #[test]
    fn r5_names_its_clause_once_per_body() {
        let shared = reference(false, u32_ty());
        let exclusive = reference(true, u32_ty());
        let texts = |body: Body| -> Vec<String> {
            check_body(&body)
                .into_iter()
                .map(|violation| violation.text)
                .collect()
        };
        let two = texts(signature(shared, &[shared, exclusive], false));
        assert_eq!(two.len(), 1);
        assert!(two[0].contains("2 reference parameters"), "{two:?}");
        assert!(
            two[0].contains("`_1`") && two[0].contains("`_2`"),
            "{two:?}"
        );
        let tied = texts(signature(exclusive, &[shared], false));
        assert!(tied[0].contains("`_1` is the shared reference"), "{tied:?}");
        let none = texts(signature(exclusive, &[], false));
        assert!(none[0].contains("no reference parameter"), "{none:?}");
        // The violation is the body's, not a statement's.
        let violations = check_body(&signature(exclusive, &[], false));
        assert_eq!(violations[0].at, Location::Body);
        assert_eq!(violations[0].rule, "R5");
    }

    #[test]
    fn r5_leaves_a_body_short_of_locals_to_s1() {
        // Judging the parameters of a body that has none of them would index
        // past its locals: S1 reports it, R5 does not run.
        let shared = reference(false, u32_ty());
        let mut body = signature(shared, &[], false);
        body.param_count = 3;
        breaks_only(&body, "S1");
    }

    #[test]
    fn r1_no_static_is_a_reference_or_reaches_one() {
        let with = |ty| {
            let mut mir = program();
            let id = mir.statics.len() as u32;
            mir.statics.push(Static {
                def: StaticRef::new(StaticId(id), "R".to_owned(), ty, false, true),
                bytes: Vec::new(),
                align: 4,
                relocations: Vec::new(),
            });
            program_rules(&mir)
        };
        let shared = reference(false, u32_ty());
        let (holder, held) = holding_references();
        assert_eq!(with(u32_ty()), Vec::<&str>::new());
        assert_eq!(with(ptr(false, false, u32_ty())), Vec::<&str>::new());
        // The type itself, and what it reaches.
        assert_eq!(with(shared), ["R1"]);
        assert_eq!(with(reference(true, shared)), ["R1"]);
        assert_eq!(with(ptr(false, false, shared)), ["R1"]);
        assert_eq!(with(Ty::Struct(holder)), ["R1"]);
        assert_eq!(with(Ty::Enum(held)), ["R1"]);
        assert_eq!(with(Ty::Array(Box::leak(Box::new(shared)), 2)), ["R1"]);
    }

    /// The rules broken by a write to `projection` of a new local of type
    /// `pointer`, of a new local of type `value`, as an assignment or as the
    /// destination of a call.
    fn writing(pointer: Ty, projection: &[PlaceElem], value: Ty, call: bool) -> Vec<&'static str> {
        let mut body = valid();
        body.locals.extend([decl(pointer), decl(value)]);
        let n = body.locals.len() as u32 - 2;
        let place = projected(n, projection);
        let statement = if call {
            Statement::Call {
                dest: Some(place),
                callee: BodyId(0),
                args: Vec::new(),
            }
        } else {
            let from = local(n + 1);
            let operand = if value.is_copy() {
                Operand::Copy(from)
            } else {
                moved(from)
            };
            Statement::Assign(place, Rvalue::Use(operand))
        };
        statement_of(&mut body, statement);
        rules(&body)
    }

    #[test]
    fn l4_no_linear_value_is_written_through_a_pointer() {
        let to = |ty| ptr(true, false, ty);
        let deref = [PlaceElem::Deref];
        for call in [false, true] {
            // A copy value, and a copy field of a linear struct.
            accepts(writing(to(u32_ty()), &deref, u32_ty(), call));
            accepts(writing(
                to(Ty::Struct(link())),
                &[PlaceElem::Deref, PlaceElem::Field(0)],
                u32_ty(),
                call,
            ));
            // A pointer to a linear value, written whole, or the value itself.
            accepts(writing(
                to(to(Ty::Struct(transfer()))),
                &deref,
                to(Ty::Struct(transfer())),
                call,
            ));
            rejects(
                writing(
                    to(Ty::Struct(transfer())),
                    &deref,
                    Ty::Struct(transfer()),
                    call,
                ),
                "L4",
            );
            rejects(
                writing(to(Ty::Struct(holds())), &deref, Ty::Struct(holds()), call),
                "L4",
            );
            rejects(
                writing(
                    to(Ty::Struct(holds())),
                    &[PlaceElem::Deref, PlaceElem::Field(1)],
                    Ty::Struct(transfer()),
                    call,
                ),
                "L4",
            );
            rejects(
                writing(to(Ty::Enum(lent())), &deref, Ty::Enum(lent()), call),
                "L4",
            );
            rejects(
                writing(
                    to(Ty::Struct(transfer())),
                    &[PlaceElem::Offset(Local(8))],
                    Ty::Struct(transfer()),
                    call,
                ),
                "L4",
            );
        }
        // Into a local, and into a part of a local: no pointer.
        let mut body = valid();
        body.locals
            .extend([decl(Ty::Struct(holds())), decl(Ty::Struct(transfer()))]);
        let n = body.locals.len() as u32 - 2;
        statement_of(
            &mut body,
            Statement::Assign(
                projected(n, &[PlaceElem::Field(1)]),
                Rvalue::Use(moved(local(n + 1))),
            ),
        );
        accepts(rules(&body));
    }

    // ---- `critical` blocks (ADR 0095, C1 to C3) ----

    /// A body of the blocks given as statements and a terminator, with the
    /// locals of `typed`: `_1` and `_3` are `u32`, the locals of `critical`
    /// blocks, and `_11` is the `bool` an `if` tests.
    fn flow(blocks: Vec<(Vec<Statement>, Terminator)>) -> Body {
        let mut body = typed();
        body.blocks = blocks
            .into_iter()
            .map(|(statements, terminator)| block(statements, terminator))
            .collect();
        body
    }

    fn enter(n: u32) -> Statement {
        Statement::CriticalEnter(Local(n))
    }

    fn exit(n: u32) -> Statement {
        Statement::CriticalExit(Local(n))
    }

    fn goto(n: u32) -> Terminator {
        Terminator::Goto(BasicBlock(n))
    }

    fn branch(then: u32, else_: u32) -> Terminator {
        Terminator::If {
            cond: Operand::Copy(local(BOOL)),
            then: BasicBlock(then),
            else_: BasicBlock(else_),
        }
    }

    fn fails() -> Terminator {
        Terminator::Panic(PanicCause::DivisionByZero, None)
    }

    #[test]
    fn critical_blocks_that_are_left_on_every_path_are_valid() {
        // Nested, and a join where both paths have the same blocks open.
        accepts(rules(&flow(vec![
            (vec![enter(1), enter(3)], branch(1, 2)),
            (vec![], goto(3)),
            (vec![], goto(3)),
            (vec![exit(3), exit(1)], Terminator::Return),
        ])));
        // A `break` leaving two blocks, in a loop that enters them again.
        accepts(rules(&flow(vec![
            (vec![], goto(1)),
            (vec![enter(1), enter(3)], branch(2, 3)),
            (vec![exit(3), exit(1)], goto(1)),
            (vec![exit(3), exit(1)], goto(4)),
            (vec![], Terminator::Return),
        ])));
        // A `return` inside a block, which leaves it first.
        accepts(rules(&flow(vec![
            (vec![enter(1)], branch(1, 2)),
            (vec![exit(1)], Terminator::Return),
            (vec![exit(1)], Terminator::Return),
        ])));
        // A panic inside a block: nothing returns to close it.
        accepts(rules(&flow(vec![(vec![enter(1)], fails())])));
        // The same block entered again, by a loop, after it was left.
        accepts(rules(&flow(vec![
            (vec![], goto(1)),
            (vec![enter(1), exit(1)], branch(1, 2)),
            (vec![], Terminator::Return),
        ])));
        // A block nothing reaches, with an exit that closes nothing and a
        // `return` at depth 1.
        accepts(rules(&flow(vec![
            (vec![], Terminator::Return),
            (vec![exit(1)], Terminator::Return),
            (vec![enter(3)], Terminator::Return),
        ])));
    }

    #[test]
    fn c1_a_block_has_one_stack_of_open_blocks_whatever_the_path() {
        // Entered at depth 0 and at depth 1.
        let body = flow(vec![
            (vec![], branch(1, 2)),
            (vec![enter(1)], goto(3)),
            (vec![], goto(3)),
            (vec![], fails()),
        ]);
        breaks_only(&body, "C1");
        let found = check_body(&body);
        assert_eq!(found[0].at, Location::Terminator(BasicBlock(1)));
        // Entered at depth 1 through two different locals.
        breaks_only(
            &flow(vec![
                (vec![], branch(1, 2)),
                (vec![enter(1)], goto(3)),
                (vec![enter(3)], goto(3)),
                (vec![], fails()),
            ]),
            "C1",
        );
        // A loop that opens a block on every turn.
        breaks_only(
            &flow(vec![(vec![], goto(1)), (vec![enter(1)], goto(1))]),
            "C1",
        );
        // The fault is reported once, not again in what follows the join.
        breaks_only(
            &flow(vec![
                (vec![], branch(1, 2)),
                (vec![enter(1)], goto(3)),
                (vec![], goto(3)),
                (vec![], goto(4)),
                (vec![], fails()),
            ]),
            "C1",
        );
    }

    #[test]
    fn c2_an_exit_closes_the_innermost_open_block() {
        // At depth 0.
        let body = flow(vec![(vec![exit(1)], Terminator::Return)]);
        breaks_only(&body, "C2");
        assert_eq!(
            check_body(&body)[0].at,
            Location::Statement(BasicBlock(0), 0)
        );
        // The outer local named while the inner is open: one violation, the
        // exit closes both.
        breaks_only(
            &flow(vec![(
                vec![enter(1), enter(3), exit(1)],
                Terminator::Return,
            )]),
            "C2",
        );
        // A local that is not open, while another is.
        breaks_only(
            &flow(vec![(vec![enter(1), exit(3), exit(1)], Terminator::Return)]),
            "C2",
        );
    }

    #[test]
    fn c2_does_not_repeat_a_missing_local() {
        // S7 spoke of the local; the exit is not also a mismatch.
        let body = flow(vec![(vec![enter(1), exit(GHOST)], Terminator::Return)]);
        assert_eq!(rules(&body), ["S7", "C3"]);
        // At depth 0 it still is a fault of its own.
        let body = flow(vec![(vec![exit(GHOST)], Terminator::Return)]);
        assert_eq!(rules(&body), ["C2", "S7"]);
    }

    #[test]
    fn c3_a_return_is_at_depth_0() {
        let body = flow(vec![(vec![enter(1)], Terminator::Return)]);
        breaks_only(&body, "C3");
        assert_eq!(check_body(&body)[0].at, Location::Terminator(BasicBlock(0)));
        breaks_only(
            &flow(vec![(
                vec![enter(1), enter(3), exit(3)],
                Terminator::Return,
            )]),
            "C3",
        );
    }

    // ---- Loop variants (ADR 0155, V1) ----

    use crate::mir::variants::{loop_body, while_body};

    /// The blocks of `while_body`.
    const V_ENTER: usize = 0;
    const V_TEST: usize = 2;
    const V_COMPARE: usize = 3;
    const V_PASSED: usize = 4;
    const V_STORE: usize = 5;
    const V_FAILED: u32 = 6;
    const V_END: usize = 7;

    fn goto_block(to: u32) -> BasicBlockData {
        block(Vec::new(), Terminator::Goto(BasicBlock(to)))
    }

    fn push_statement(body: &mut Body, at: usize, statement: Statement) {
        body.blocks[at].statements.push(statement);
        body.blocks[at].spans.push(span());
    }

    fn remove_statement(body: &mut Body, at: usize, index: usize) {
        body.blocks[at].statements.remove(index);
        body.blocks[at].spans.remove(index);
    }

    /// The body breaks V1 once and nothing else, at the terminator of
    /// `V_FAILED`.
    #[track_caller]
    fn breaks_variant_rule(body: &Body) {
        breaks_only(body, "V1");
        assert_eq!(
            check_body(body)[0].at,
            Location::Terminator(BasicBlock(V_FAILED))
        );
    }

    #[test]
    fn v1_the_check_of_a_loop_variant_is_valid() {
        assert!(check_body(&while_body()).is_empty());
        assert!(check_body(&loop_body()).is_empty());
    }

    #[test]
    fn v1_part_1_failed_is_reached_from_compare_alone_and_compare_from_test_alone() {
        // A second block that goes to `V_FAILED`.
        let mut body = while_body();
        body.blocks.push(goto_block(V_FAILED));
        breaks_variant_rule(&body);

        // A second block that goes to `V_COMPARE`.
        let mut body = while_body();
        body.blocks.push(goto_block(V_COMPARE as u32));
        breaks_variant_rule(&body);

        // `V_COMPARE` holds a statement more, one that writes `now` among them.
        let mut body = while_body();
        push_statement(&mut body, V_COMPARE, use_local(6, copy(5)));
        breaks_variant_rule(&body);
        let mut body = while_body();
        push_statement(&mut body, V_COMPARE, use_local(4, copy(1)));
        breaks_variant_rule(&body);

        // `V_COMPARE` compares the other way round, or does not compare.
        let mut body = while_body();
        body.blocks[V_COMPARE].statements[0] =
            assign_local(5, Rvalue::Binary(BinOp::Lt, copy(3), copy(4)));
        breaks_variant_rule(&body);
        let mut body = while_body();
        body.blocks[V_COMPARE].statements[0] =
            assign_local(5, Rvalue::Binary(BinOp::Le, copy(4), copy(3)));
        breaks_variant_rule(&body);

        // `V_COMPARE` goes to `V_FAILED` when the variant decreased.
        let mut body = while_body();
        body.blocks[V_COMPARE].terminator = Terminator::If {
            cond: copy(5),
            then: BasicBlock(V_FAILED),
            else_: BasicBlock(V_PASSED as u32),
        };
        breaks_variant_rule(&body);
    }

    #[test]
    fn v1_part_2_passed_is_reached_from_compare_alone_and_holds_only_its_goto() {
        let mut body = while_body();
        body.blocks.push(goto_block(V_PASSED as u32));
        breaks_variant_rule(&body);

        let mut body = while_body();
        push_statement(&mut body, V_PASSED, use_local(6, copy(5)));
        breaks_variant_rule(&body);
        // One that writes `now`.
        let mut body = while_body();
        push_statement(&mut body, V_PASSED, use_local(4, copy(1)));
        breaks_variant_rule(&body);

        // `V_PASSED` goes somewhere else than `V_STORE`.
        let mut body = while_body();
        body.blocks[V_PASSED].terminator = Terminator::Goto(BasicBlock(V_END as u32));
        breaks_variant_rule(&body);
    }

    #[test]
    fn v1_part_3_test_ends_in_the_assignment_to_now_and_the_if_on_first() {
        // No assignment to `now`.
        let mut body = while_body();
        remove_statement(&mut body, V_TEST, 0);
        breaks_variant_rule(&body);

        // An assignment to another local.
        let mut body = while_body();
        body.blocks[V_TEST].statements[0] =
            assign_local(6, Rvalue::Use(Operand::Const(Const::Bool(true))));
        breaks_variant_rule(&body);

        // An assignment to `now`, and then another statement.
        let mut body = while_body();
        push_statement(&mut body, V_TEST, use_local(6, copy(5)));
        breaks_variant_rule(&body);

        // The `if` tests another local, or has its branches the other way.
        let mut body = while_body();
        body.blocks[V_TEST].terminator = Terminator::If {
            cond: copy(6),
            then: BasicBlock(V_STORE as u32),
            else_: BasicBlock(V_COMPARE as u32),
        };
        breaks_variant_rule(&body);
        let mut body = while_body();
        body.blocks[V_TEST].terminator = Terminator::If {
            cond: copy(2),
            then: BasicBlock(V_COMPARE as u32),
            else_: BasicBlock(V_STORE as u32),
        };
        breaks_variant_rule(&body);
    }

    #[test]
    fn v1_part_4_store_is_reached_from_test_and_passed_alone_and_starts_with_two_writes() {
        // A second block that goes to `V_STORE`.
        let mut body = while_body();
        body.blocks.push(goto_block(V_STORE as u32));
        breaks_variant_rule(&body);

        // Its first two statements are others, or in the other order.
        let mut body = while_body();
        body.blocks[V_STORE].statements.swap(0, 1);
        body.blocks[V_STORE].spans.swap(0, 1);
        breaks_variant_rule(&body);
        let mut body = while_body();
        body.blocks[V_STORE]
            .statements
            .insert(0, use_local(6, copy(5)));
        body.blocks[V_STORE].spans.insert(0, span());
        breaks_variant_rule(&body);

        // It stores into `last` something else than `now`.
        let mut body = while_body();
        body.blocks[V_STORE].statements[0] = use_local(3, copy(1));
        breaks_variant_rule(&body);
    }

    #[test]
    fn v1_part_5_first_and_last_are_written_in_store_and_in_enter_alone() {
        // `first` written in a third place, and `last`.
        let mut body = while_body();
        push_statement(
            &mut body,
            V_END,
            assign_local(2, Rvalue::Use(Operand::Const(Const::Bool(false)))),
        );
        breaks_variant_rule(&body);
        let mut body = while_body();
        push_statement(&mut body, V_END, assign_local(3, Rvalue::Use(copy(1))));
        breaks_variant_rule(&body);
        // By the result of a call.
        let mut body = while_body();
        push_statement(
            &mut body,
            V_END,
            Statement::Call {
                dest: Some(local(3)),
                callee: BodyId(0),
                args: Vec::new(),
            },
        );
        assert!(rules(&body).contains(&"V1"));

        // Not written in `V_ENTER`.
        let mut body = while_body();
        remove_statement(&mut body, V_ENTER, 1);
        breaks_variant_rule(&body);
        let mut body = while_body();
        remove_statement(&mut body, V_ENTER, 1);
        remove_statement(&mut body, V_ENTER, 0);
        breaks_variant_rule(&body);

        // Written in `V_ENTER`, but not by its last two statements.
        let mut body = while_body();
        push_statement(&mut body, V_ENTER, use_local(6, copy(5)));
        breaks_variant_rule(&body);
        let mut body = while_body();
        body.blocks[V_ENTER].statements.swap(0, 1);
        breaks_variant_rule(&body);

        // `first` set to `false`, or `last` set to a value.
        let mut body = while_body();
        body.blocks[V_ENTER].statements[0] =
            assign_local(2, Rvalue::Use(Operand::Const(Const::Bool(false))));
        breaks_variant_rule(&body);
        let mut body = while_body();
        body.blocks[V_ENTER].statements[1] =
            assign_local(3, Rvalue::Use(Operand::Const(Const::Int(1, IntTy::U32))));
        breaks_variant_rule(&body);

        // `V_ENTER` does not end in a `goto`.
        let mut body = while_body();
        body.blocks[V_ENTER].terminator = Terminator::If {
            cond: copy(6),
            then: BasicBlock(1),
            else_: BasicBlock(1),
        };
        breaks_variant_rule(&body);
    }

    #[test]
    fn v1_part_6_nothing_takes_the_address_of_first_last_or_now() {
        for (taken, pointee) in [(2, Ty::Bool), (3, u32_ty()), (4, u32_ty())] {
            let mut body = while_body();
            body.locals.push(decl(ptr(false, false, pointee)));
            let address = Rvalue::AddressOf {
                mutable: false,
                place: local(taken),
            };
            push_statement(&mut body, V_END, assign_local(7, address));
            breaks_variant_rule(&body);
        }
        let mut body = while_body();
        body.locals.push(decl(reference(true, u32_ty())));
        let borrow = Rvalue::Ref {
            mutable: true,
            place: local(4),
        };
        push_statement(&mut body, V_END, assign_local(7, borrow));
        breaks_variant_rule(&body);
    }

    #[test]
    fn v1_part_7_every_path_to_test_goes_through_head() {
        // From `V_STORE`, which goes to `V_TEST` and not to `HEAD`.
        let mut body = while_body();
        body.blocks[V_STORE].terminator = Terminator::Goto(BasicBlock(V_TEST as u32));
        breaks_variant_rule(&body);

        // From the start of the body: `bb0` is no longer `V_ENTER`, and can go
        // to `V_TEST`.
        let mut body = while_body();
        let enter = std::mem::replace(
            &mut body.blocks[V_ENTER],
            block(
                Vec::new(),
                Terminator::If {
                    cond: copy(6),
                    then: BasicBlock(8),
                    else_: BasicBlock(V_TEST as u32),
                },
            ),
        );
        body.blocks.push(enter);
        breaks_variant_rule(&body);

        // `HEAD` is `V_TEST` itself in a `loop`, and every path goes through it.
        let mut body = loop_body();
        body.blocks[4].terminator = Terminator::Goto(BasicBlock(1));
        assert!(check_body(&body).is_empty());
    }

    #[test]
    fn v1_a_panic_of_a_loop_variant_with_none_of_the_shape_is_reported() {
        let mut body = valid();
        body.blocks[1].terminator = Terminator::Panic(PanicCause::LoopVariant, None);
        breaks_only(&body, "V1");
        assert_eq!(check_body(&body)[0].at, Location::Terminator(BasicBlock(1)));

        // A second panic that no check leads to: the first check is still
        // valid, and only the second is reported.
        let mut body = while_body();
        body.blocks.push(block(
            Vec::new(),
            Terminator::Panic(PanicCause::LoopVariant, None),
        ));
        assert_eq!(rules(&body), ["V1"]);
        assert_eq!(check_body(&body)[0].at, Location::Terminator(BasicBlock(8)));
    }

    #[test]
    fn v1_the_three_locals_are_distinct_and_typed() {
        // `now` and `last` of a signed type.
        let mut body = while_body();
        body.locals[3] = decl(Ty::Int(IntTy::I32));
        body.locals[4] = decl(Ty::Int(IntTy::I32));
        assert!(rules(&body).contains(&"V1"));

        // `first` is not a `bool`.
        let mut body = while_body();
        body.locals[2] = decl(u32_ty());
        assert!(rules(&body).contains(&"V1"));
    }

    // ---- The program (ADR 0095, P1 to P8) ----

    /// `fn name(params) -> ret` with `extra` locals after the parameters, which
    /// returns at once (diverges, for `!`).
    fn fun(name: &str, params: &[Ty], ret: Ty, extra: &[Ty]) -> Body {
        let mut body = valid();
        body.name = name.to_owned();
        body.ret = ret;
        body.param_count = params.len();
        body.locals = std::iter::once(ret)
            .chain(params.iter().copied())
            .chain(extra.iter().copied())
            .map(decl)
            .collect();
        let end = if ret == Ty::Never {
            Terminator::Unreachable
        } else {
            Terminator::Return
        };
        body.blocks = vec![block(Vec::new(), end)];
        body
    }

    fn call(callee: u32, dest: Option<Place>, args: Vec<Operand>) -> Statement {
        Statement::Call {
            dest,
            callee: BodyId(callee),
            args,
        }
    }

    // The bodies of `program`.
    const ENTRY: usize = 0;
    const PANIC: usize = 1;
    const CALLEE: usize = 2;
    const COMPILE_TIME: usize = 3;
    const TICK: usize = 4;
    const CALLER: usize = 5;
    const READS: usize = 6;
    const START: usize = 7;
    const ENTER: usize = 8;
    const EXIT: usize = 9;

    /// A program that follows every rule:
    /// 0 `entry() -> !`, 1 `panic() -> !`, 2 `callee(u32) -> u32`,
    /// 3 `compile_time() -> u32` (`comptime`), 4 `tick()` (a handler),
    /// 5 `caller()` with the locals `_1: u32`, `_2: *mut u32` and
    /// `_3: *const u32`, which calls 2 and 6, 6 `reads(*const u32)`,
    /// 7 `start() -> !` (`reset`), 8 `enter() -> u32` and 9 `exit(u32)`;
    /// the statics 0 `S: u32`, 1 `extern X: u32`, 2 `P: *const u32` pointing
    /// to `S` and 3 the byte string `b"hi"`; one piece of data of 8 bytes that
    /// points to `S` at its end; one peripheral; a vector table.
    fn program() -> Mir {
        let u = u32_ty();
        let mut compile_time = fun("compile_time", &[], u, &[]);
        compile_time.comptime = true;
        let mut caller = fun(
            "caller",
            &[],
            Ty::Unit,
            &[u, ptr(true, false, u), ptr(false, false, u)],
        );
        for statement in [
            call(CALLEE as u32, Some(local(1)), vec![copy(1)]),
            call(READS as u32, None, vec![copy(2)]),
        ] {
            statement_of(&mut caller, statement);
        }
        let stat = |id, name: &str, ty, external| {
            StaticRef::new(StaticId(id), name.to_owned(), ty, false, external)
        };
        let held = |def, bytes: usize, relocations| Static {
            def,
            bytes: vec![0; bytes],
            align: 4,
            relocations,
        };
        let s = stat(0, "S", u, false);
        let hi = StaticRef::byte_string(StaticId(3), b"hi".to_vec());
        Mir {
            structs: Vec::new(),
            bit_structs: Vec::new(),
            enums: Vec::new(),
            peripheral_types: Vec::new(),
            peripherals: vec![PeripheralRef::new(
                "UART".to_owned(),
                0x4000_0000,
                peripheral(),
            )],
            data: vec![ConstData {
                bytes: vec![0; 8],
                align: 4,
                relocations: vec![Relocation {
                    offset: 4,
                    target: StaticId(0),
                    addend: 4,
                }],
            }],
            statics: vec![
                held(s, 4, Vec::new()),
                held(stat(1, "X", u, true), 0, Vec::new()),
                held(
                    stat(2, "P", ptr(false, false, u), false),
                    4,
                    vec![Relocation {
                        offset: 0,
                        target: StaticId(0),
                        addend: 4,
                    }],
                ),
                Static {
                    def: hi,
                    bytes: b"hi".to_vec(),
                    align: 1,
                    relocations: Vec::new(),
                },
            ],
            bodies: vec![
                fun("entry", &[], Ty::Never, &[]),
                fun("panic", &[], Ty::Never, &[]),
                fun("callee", &[u], u, &[]),
                compile_time,
                fun("tick", &[], Ty::Unit, &[]),
                caller,
                fun("reads", &[ptr(false, false, u)], Ty::Unit, &[]),
                fun("start", &[], Ty::Never, &[]),
                fun("enter", &[], u, &[]),
                fun("exit", &[u], Ty::Unit, &[]),
            ],
            entry: BodyId(ENTRY as u32),
            panic: BodyId(PANIC as u32),
            reset: Some(BodyId(START as u32)),
            critical_enter: Some(BodyId(ENTER as u32)),
            critical_exit: Some(BodyId(EXIT as u32)),
            inserted: Vec::new(),
            handlers: vec![Handler {
                vector: "SysTick".to_owned(),
                word: 2,
                kind: crate::target::VectorKind::Maskable,
                body: BodyId(TICK as u32),
            }],
            vector_table: Some(VectorTable {
                words: vec![
                    VectorWord::StackEnd,
                    VectorWord::Reset,
                    VectorWord::Handler(BodyId(TICK as u32)),
                    VectorWord::Default(0),
                ],
                defaults: vec![DefaultHandler {
                    symbol: "__erebos_unhandled".to_owned(),
                    info: Some(DataId(0)),
                }],
            }),
            memory: None,
        }
    }

    /// `program` whose panic function takes a `&Info`, and `caller` has
    /// a local `_4: Info`; the type `Info`.
    fn with_panic_info() -> (Mir, Ty) {
        let mut mir = program();
        let info = Ty::Struct(pair());
        mir.bodies[PANIC] = fun("panic", &[reference(false, info)], Ty::Never, &[]);
        mir.bodies[CALLER].locals.push(decl(info));
        (mir, info)
    }

    /// The rules of the violations of the program, in order.
    fn program_rules(mir: &Mir) -> Vec<&'static str> {
        check_program(mir).iter().map(|v| v.rule).collect()
    }

    #[track_caller]
    fn program_breaks_only(mir: &Mir, rule: &str) {
        assert_eq!(program_rules(mir), [rule], "{:#?}", check_program(mir));
    }

    #[test]
    fn a_valid_program_reports_nothing() {
        assert!(check_program(&program()).is_empty());
        // After `leave_out` these may be `None`.
        let mut mir = program();
        mir.reset = None;
        mir.critical_enter = None;
        mir.critical_exit = None;
        mir.vector_table = None;
        mir.handlers.clear();
        assert!(check_program(&mir).is_empty());
        let (mir, _) = with_panic_info();
        assert!(check_program(&mir).is_empty());
    }

    #[test]
    fn p1_every_body_follows_the_rules_of_one_body() {
        let mut mir = program();
        mir.bodies[CALLEE].blocks[0].terminator = Terminator::Goto(BasicBlock(7));
        mir.bodies[CALLER].blocks[0].terminator = Terminator::Goto(BasicBlock(8));
        let found = check_program(&mir);
        assert_eq!(found.len(), 2, "{found:#?}");
        assert_eq!((found[0].body.as_str(), found[0].rule), ("callee", "S5"));
        assert_eq!((found[1].body.as_str(), found[1].rule), ("caller", "S5"));

        // Each body is looked at once, and the program once.
        let bodies = bodies_checked();
        let programs = programs_checked();
        check_program(&program());
        assert_eq!(bodies_checked() - bodies, 10);
        assert_eq!(programs_checked() - programs, 1);
    }

    #[test]
    fn the_program_s_violations_come_before_those_of_the_bodies_by_index() {
        let mut mir = program();
        mir.bodies[CALLER].blocks[0].terminator = Terminator::Goto(BasicBlock(8));
        mir.bodies[CALLEE].blocks[0].terminator = Terminator::Goto(BasicBlock(7));
        mir.statics[1].bytes = vec![0];
        mir.data[0].relocations[0].addend = 9;
        let found = check_program(&mir);
        let order: Vec<(&str, &str)> = found.iter().map(|v| (v.body.as_str(), v.rule)).collect();
        assert_eq!(
            order,
            [
                ("static `X`", "P6"),
                ("data 0", "P7"),
                ("callee", "S5"),
                ("caller", "S5")
            ]
        );
        assert_eq!(
            found[0].to_string(),
            "static `X`: P6: it is external but has 1 bytes"
        );
        assert_eq!(
            found[2].to_string(),
            "`callee`, bb0, terminator: S5: a terminator jumps to bb7, but the body has 1 blocks"
        );
    }

    #[test]
    fn p2_a_body_named_exists() {
        // A callee, and a `sym`.
        let mut mir = program();
        statement_of(&mut mir.bodies[CALLER], call(99, None, Vec::new()));
        program_breaks_only(&mir, "P2");
        let mut mir = program();
        let sym = |sym| {
            Statement::InlineAsm(Box::new(asm(
                AsmOptions::default(),
                Vec::new(),
                vec![AsmOperand {
                    reg: AsmReg::Any,
                    kind: AsmOperandKind::Sym(sym),
                }],
            )))
        };
        statement_of(&mut mir.bodies[CALLER], sym(AsmSym::Body(BodyId(99))));
        program_breaks_only(&mir, "P2");
        // A `sym` of a static that is the program's, and of a body.
        let mut mir = program();
        statement_of(&mut mir.bodies[CALLER], sym(AsmSym::Body(BodyId(2))));
        let held = mir.statics[0].def;
        statement_of(&mut mir.bodies[CALLER], sym(AsmSym::Static(held)));
        assert!(check_program(&mir).is_empty());
        statement_of(
            &mut mir.bodies[CALLER],
            sym(AsmSym::Static(StaticRef::new(
                StaticId(0),
                "S".to_owned(),
                u32_ty(),
                false,
                false,
            ))),
        );
        program_breaks_only(&mir, "P2");

        // The roles, each past the end.
        let past = BodyId(99);
        let roles: [fn(&mut Mir, BodyId); 6] = [
            |mir, id| mir.entry = id,
            |mir, id| mir.panic = id,
            |mir, id| mir.reset = Some(id),
            |mir, id| mir.critical_enter = Some(id),
            |mir, id| mir.critical_exit = Some(id),
            |mir, id| mir.handlers[0].body = id,
        ];
        for role in roles {
            let mut mir = program();
            role(&mut mir, past);
            program_breaks_only(&mir, "P2");
        }

        // The vector table.
        let mut mir = program();
        mir.vector_table.as_mut().unwrap().words[2] = VectorWord::Handler(past);
        program_breaks_only(&mir, "P2");
        let mut mir = program();
        mir.vector_table.as_mut().unwrap().words[3] = VectorWord::Default(5);
        program_breaks_only(&mir, "P2");
        let mut mir = program();
        mir.vector_table.as_mut().unwrap().defaults[0].info = Some(DataId(9));
        program_breaks_only(&mir, "P2");
    }

    #[test]
    fn p2_a_static_named_is_that_static() {
        let into = |mir: &mut Mir, operand| {
            let target = ptr(false, false, u32_ty());
            let caller = &mut mir.bodies[CALLER];
            caller.locals.push(decl(target));
            let last = caller.locals.len() as u32 - 1;
            statement_of(
                caller,
                Statement::Assign(local(last), Rvalue::Use(Operand::Const(operand))),
            );
        };
        let mut mir = program();
        let held = mir.statics[0].def;
        into(&mut mir, Const::Static(held));
        assert!(check_program(&mir).is_empty());

        // Same id, another definition: what is left from before a renumbering.
        let stale = StaticRef::new(StaticId(0), "S".to_owned(), u32_ty(), false, false);
        into(&mut mir, Const::Static(stale));
        program_breaks_only(&mir, "P2");

        let mut mir = program();
        let beyond = StaticRef::new(StaticId(99), "Z".to_owned(), u32_ty(), false, false);
        into(&mut mir, Const::Static(beyond));
        program_breaks_only(&mir, "P2");

        // A panic site's file.
        let (mut mir, _) = with_panic_info();
        let site = |file| PanicSite {
            info: PanicInfoAt::Data(DataId(0)),
            file,
            line: 1,
            column: 1,
        };
        let held = mir.statics[3].def;
        mir.bodies[CALLER].blocks[0].terminator =
            Terminator::Panic(PanicCause::DivisionByZero, Some(site(held)));
        assert!(check_program(&mir).is_empty());
        mir.bodies[CALLER].blocks[0].terminator =
            Terminator::Panic(PanicCause::DivisionByZero, Some(site(beyond)));
        program_breaks_only(&mir, "P2");
    }

    #[test]
    fn p2_a_peripheral_named_is_in_the_programs() {
        let mut mir = program();
        let uart = mir.peripherals[0];
        let target = uart.def().address_ty();
        mir.bodies[CALLER].locals.push(decl(target));
        let last = mir.bodies[CALLER].locals.len() as u32 - 1;
        let assign = |peripheral| {
            Statement::Assign(
                local(last),
                Rvalue::Use(Operand::Const(Const::Peripheral(peripheral))),
            )
        };
        statement_of(&mut mir.bodies[CALLER], assign(uart));
        assert!(check_program(&mir).is_empty());
        // Another peripheral of the same name and address, not in the list.
        let other = PeripheralRef::new("UART".to_owned(), 0x4000_0000, peripheral());
        mir.bodies[CALLER].blocks[0].statements.pop();
        mir.bodies[CALLER].blocks[0].spans.pop();
        statement_of(&mut mir.bodies[CALLER], assign(other));
        // Its address type is another pointer to another peripheral type, so
        // T5 would also speak: give the local the type of the other.
        mir.bodies[CALLER].locals[last as usize].ty = other.def().address_ty();
        program_breaks_only(&mir, "P2");
    }

    #[test]
    fn p2_read_only_data_named_exists() {
        // A local's.
        let mut mir = program();
        mir.bodies[CALLER].locals[2].constant = Some(DataId(0));
        assert!(check_program(&mir).is_empty());
        mir.bodies[CALLER].locals[2].constant = Some(DataId(9));
        program_breaks_only(&mir, "P2");
        // A panic site's.
        let (mut mir, _) = with_panic_info();
        let file = mir.statics[3].def;
        let site = |info| PanicSite {
            info,
            file,
            line: 1,
            column: 1,
        };
        mir.bodies[CALLER].blocks[0].terminator = Terminator::Panic(
            PanicCause::DivisionByZero,
            Some(site(PanicInfoAt::Data(DataId(9)))),
        );
        program_breaks_only(&mir, "P2");
        // The targets of relocations, of a static and of data.
        let mut mir = program();
        mir.statics[2].relocations[0].target = StaticId(9);
        program_breaks_only(&mir, "P2");
        let mut mir = program();
        mir.data[0].relocations[0].target = StaticId(9);
        program_breaks_only(&mir, "P2");
    }

    #[test]
    fn p3_a_call_passes_what_the_callee_takes() {
        // One argument too many, and one too few.
        let mut mir = program();
        mir.bodies[CALLER].blocks[0].statements[0] =
            call(CALLEE as u32, Some(local(1)), vec![copy(1), copy(1)]);
        program_breaks_only(&mir, "P3");
        let mut mir = program();
        mir.bodies[CALLER].blocks[0].statements[0] =
            call(CALLEE as u32, Some(local(1)), Vec::new());
        program_breaks_only(&mir, "P3");
        // An argument of the wrong type, and a `*mut u32` where `*const u32` is
        // taken (the program has the second already).
        let mut mir = program();
        mir.bodies[CALLER].blocks[0].statements[0] =
            call(CALLEE as u32, Some(local(1)), vec![copy(2)]);
        program_breaks_only(&mir, "P3");
        let mut mir = program();
        mir.bodies[CALLER].blocks[0].statements[1] = call(READS as u32, None, vec![copy(3)]);
        assert!(check_program(&mir).is_empty());
        // `*const u32` where `*mut u32` is taken is not.
        mir.bodies[READS].locals[1].ty = ptr(true, false, u32_ty());
        program_breaks_only(&mir, "P3");
        // A destination the return type does not fit; none is fine.
        let mut mir = program();
        mir.bodies[CALLER].blocks[0].statements[0] =
            call(CALLEE as u32, Some(local(2)), vec![copy(1)]);
        program_breaks_only(&mir, "P3");
        let mut mir = program();
        mir.bodies[CALLER].blocks[0].statements[0] = call(CALLEE as u32, None, vec![copy(1)]);
        assert!(check_program(&mir).is_empty());
    }

    #[test]
    fn p3_does_not_cascade_from_an_argument_or_a_callee_that_is_wrong() {
        // The argument is a place that does not fit its type: T1 speaks, and
        // its type is not compared with the parameter's.
        let mut mir = program();
        mir.bodies[CALLER].blocks[0].statements[0] = call(
            CALLEE as u32,
            Some(local(1)),
            vec![Operand::Copy(projected(1, &[PlaceElem::Deref]))],
        );
        program_breaks_only(&mir, "T1");
        // The callee does not exist: P2 only, with no arity to compare.
        let mut mir = program();
        mir.bodies[CALLER].blocks[0].statements[0] =
            call(99, Some(local(1)), vec![copy(1), copy(1)]);
        program_breaks_only(&mir, "P2");
    }

    #[test]
    fn p4_a_body_of_the_program_does_not_use_one_for_compile_time() {
        let mut mir = program();
        statement_of(
            &mut mir.bodies[CALLER],
            call(COMPILE_TIME as u32, None, Vec::new()),
        );
        program_breaks_only(&mir, "P4");
        let mut mir = program();
        statement_of(
            &mut mir.bodies[CALLER],
            Statement::InlineAsm(Box::new(asm(
                AsmOptions::default(),
                Vec::new(),
                vec![AsmOperand {
                    reg: AsmReg::Any,
                    kind: AsmOperandKind::Sym(AsmSym::Body(BodyId(COMPILE_TIME as u32))),
                }],
            ))),
        );
        program_breaks_only(&mir, "P4");
        // A body for compile time may call one, and itself.
        let mut mir = program();
        mir.bodies[CALLER].comptime = true;
        statement_of(
            &mut mir.bodies[CALLER],
            call(COMPILE_TIME as u32, None, Vec::new()),
        );
        assert!(check_program(&mir).is_empty());

        // The roles that run in the program.
        let roles: [fn(&mut Mir); 4] = [
            |mir| mir.bodies[ENTRY].comptime = true,
            |mir| mir.bodies[PANIC].comptime = true,
            |mir| mir.bodies[START].comptime = true,
            |mir| mir.bodies[TICK].comptime = true,
        ];
        for role in roles {
            let mut mir = program();
            role(&mut mir);
            program_breaks_only(&mir, "P4");
        }
    }

    #[test]
    fn p5_the_roles_have_their_shapes() {
        let u = u32_ty();
        let (_, info) = with_panic_info();
        type Change = fn(&mut Mir, Ty, Ty);
        let cases: [(&str, Change); 13] = [
            ("entry returns u32", |mir, u, _| {
                mir.bodies[ENTRY] = fun("entry", &[], u, &[]);
            }),
            ("entry takes a parameter", |mir, u, _| {
                mir.bodies[ENTRY] = fun("entry", &[u], Ty::Never, &[]);
            }),
            ("panic returns ()", |mir, _, _| {
                mir.bodies[PANIC] = fun("panic", &[], Ty::Unit, &[]);
            }),
            ("panic takes two", |mir, _, info| {
                let p = ptr(false, false, info);
                mir.bodies[PANIC] = fun("panic", &[p, p], Ty::Never, &[]);
            }),
            ("panic takes a u32", |mir, u, _| {
                mir.bodies[PANIC] = fun("panic", &[u], Ty::Never, &[]);
            }),
            ("panic takes a slice", |mir, _, _| {
                let slice = ptr(
                    false,
                    false,
                    Ty::Slice(Box::leak(Box::new(Ty::Int(IntTy::U8)))),
                );
                mir.bodies[PANIC] = fun("panic", &[slice], Ty::Never, &[]);
            }),
            ("panic takes a raw pointer", |mir, _, info| {
                mir.bodies[PANIC] = fun("panic", &[ptr(false, false, info)], Ty::Never, &[]);
            }),
            ("panic takes a reference to a slice", |mir, _, _| {
                let slice = reference(false, Ty::Slice(Box::leak(Box::new(Ty::Int(IntTy::U8)))));
                mir.bodies[PANIC] = fun("panic", &[slice], Ty::Never, &[]);
            }),
            ("a handler takes a parameter", |mir, u, _| {
                mir.bodies[TICK] = fun("tick", &[u], Ty::Unit, &[]);
            }),
            ("critical_enter returns ()", |mir, _, _| {
                mir.bodies[ENTER] = fun("enter", &[], Ty::Unit, &[]);
            }),
            ("critical_enter takes a parameter", |mir, u, _| {
                mir.bodies[ENTER] = fun("enter", &[u], u, &[]);
            }),
            ("critical_exit takes none", |mir, _, _| {
                mir.bodies[EXIT] = fun("exit", &[], Ty::Unit, &[]);
            }),
            ("critical_exit takes a u64", |mir, _, _| {
                let wide = Ty::Int(IntTy::U64);
                mir.bodies[EXIT] = fun("exit", &[wide], Ty::Unit, &[]);
            }),
        ];
        for (what, change) in cases {
            let mut mir = program();
            change(&mut mir, u, info);
            assert_eq!(
                program_rules(&mir),
                ["P5"],
                "{what}: {:#?}",
                check_program(&mir)
            );
        }
        // The shapes that are allowed: a panic function with no parameter or
        // one thin reference, and a `reset` of any shape.
        let (mir, _) = with_panic_info();
        assert!(check_program(&mir).is_empty());
        let mut mir = program();
        mir.bodies[START] = fun("start", &[u], u, &[]);
        assert!(check_program(&mir).is_empty());
    }

    #[test]
    fn p6_a_static_has_its_index_a_type_of_values_and_its_bytes() {
        // Its id is not its index.
        let mut mir = program();
        mir.statics[1].def = StaticRef::new(StaticId(5), "X".to_owned(), u32_ty(), false, true);
        program_breaks_only(&mir, "P6");
        // An external static with bytes.
        let mut mir = program();
        mir.statics[1].bytes = vec![0; 4];
        program_breaks_only(&mir, "P6");
        // One byte too few, and one too many.
        let mut mir = program();
        mir.statics[0].bytes.pop();
        program_breaks_only(&mir, "P6");
        let mut mir = program();
        mir.statics[0].bytes.push(0);
        program_breaks_only(&mir, "P6");
        // A type with no value: reported once, whatever its bytes, and the
        // relocation that points to it is not also at fault.
        for ty in [
            Ty::Slice(Box::leak(Box::new(u32_ty()))),
            Ty::Never,
            Ty::Peripheral(peripheral()),
        ] {
            let mut mir = program();
            mir.statics[0].def = StaticRef::new(StaticId(0), "S".to_owned(), ty, false, false);
            program_breaks_only(&mir, "P6");
        }
    }

    #[test]
    fn p7_a_relocation_lies_inside_its_bytes_and_its_target() {
        // Past the end of a static's bytes, and of data's.
        let mut mir = program();
        mir.statics[2].relocations[0].offset = 1;
        program_breaks_only(&mir, "P7");
        let mut mir = program();
        mir.data[0].relocations[0].offset = 5;
        program_breaks_only(&mir, "P7");
        // The last place there is room for it is fine.
        let mut mir = program();
        mir.data[0].relocations[0].offset = 4;
        assert!(check_program(&mir).is_empty());
        // An addend past the target's size, from a static and from data;
        // the size itself is fine (the program has it).
        let mut mir = program();
        mir.statics[2].relocations[0].addend = 5;
        program_breaks_only(&mir, "P7");
        let mut mir = program();
        mir.data[0].relocations[0].addend = 5;
        program_breaks_only(&mir, "P7");
        // An external target has its type's size, though it has no bytes.
        let mut mir = program();
        mir.data[0].relocations[0].target = StaticId(1);
        assert!(check_program(&mir).is_empty());
        mir.data[0].relocations[0].addend = 5;
        program_breaks_only(&mir, "P7");
    }

    #[test]
    fn p8_a_panic_carries_a_site_when_the_panic_function_takes_one() {
        let panics = |mir: &mut Mir, comptime: bool, site| {
            mir.bodies[CALLER].comptime = comptime;
            mir.bodies[CALLER].blocks[0].terminator =
                Terminator::Panic(PanicCause::DivisionByZero, site);
        };
        let at = |mir: &Mir, info| PanicSite {
            info,
            file: mir.statics[3].def,
            line: 1,
            column: 1,
        };
        // A function that takes none: no site.
        let mut mir = program();
        panics(&mut mir, false, None);
        assert!(check_program(&mir).is_empty());
        let site = at(&mir, PanicInfoAt::Data(DataId(0)));
        panics(&mut mir, false, Some(site));
        program_breaks_only(&mir, "P8");

        // A function that takes one: a runtime body carries a site, in data
        // or in a local of the type the parameter refers to.
        let (mut mir, _) = with_panic_info();
        panics(&mut mir, false, None);
        program_breaks_only(&mir, "P8");
        let data = at(&mir, PanicInfoAt::Data(DataId(0)));
        panics(&mut mir, false, Some(data));
        assert!(check_program(&mir).is_empty());
        let local = at(&mir, PanicInfoAt::Local(Local(4)));
        panics(&mut mir, false, Some(local));
        assert!(check_program(&mir).is_empty());
        // In a local of another type.
        let other = at(&mir, PanicInfoAt::Local(Local(1)));
        panics(&mut mir, false, Some(other));
        program_breaks_only(&mir, "P8");

        // Code for compile time never calls it: no site, whatever the function.
        panics(&mut mir, true, None);
        assert!(check_program(&mir).is_empty());
        panics(&mut mir, true, Some(data));
        program_breaks_only(&mir, "P8");
        let mut plain = program();
        panics(&mut plain, true, None);
        assert!(check_program(&plain).is_empty());
    }
}
