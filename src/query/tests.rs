//! The unit tests of `query`. The module inside is how
//! `tests/architecture.rs` knows them for tests (ADR 0063): it cannot tell
//! that a module declared as `#[cfg(test)] mod name;` is one.

#[cfg(test)]
mod cases {
    use super::super::needs::Need;
    use super::super::*;
    use crate::hir::VariantValue;
    use crate::target::DEFAULT;

    /// What every program of these tests ends with.
    const ENTRY: &str = "entry fn main() -> ! { loop {} }
panic fn on_panic() -> ! { loop {} }
";

    /// Type checks `source`, and lowers it to MIR if `lower`, and runs `f` on
    /// the queries. The program has no errors.
    fn queried<R>(source: &str, lower: bool, f: impl FnOnce(&mut Queries<'_>) -> R) -> R {
        let source: &'static str = Box::leak(
            format!(
                "{source}
{ENTRY}"
            )
            .into_boxed_str(),
        );
        let hir = crate::driver::hir_of(source).expect("the program is well formed");
        let mut queries = Queries::new(&hir, DEFAULT);
        queries.check_all();
        if lower {
            queries.lower_all();
        }
        let diags = std::mem::take(&mut queries.diags).into_vec();
        let codes: Vec<_> = diags.iter().map(|d| (d.code, d.message.as_str())).collect();
        assert!(codes.is_empty(), "the program has errors: {codes:?}");
        f(&mut queries)
    }

    /// The height of the greatest result that `which` picks.
    fn highest(queries: &Queries<'_>, which: impl Fn(Need) -> bool) -> u32 {
        let heights = queries.needs.heights();
        (queries.needs.nodes().iter().zip(heights))
            .filter(|&(&need, _)| which(need))
            .map(|(_, height)| height)
            .max()
            .unwrap_or(0)
    }

    /// The height of `need`, which the program asked for.
    fn height(queries: &Queries<'_>, need: Need) -> u32 {
        let found = queries.needs.nodes().iter().position(|&node| node == need);
        queries.needs.heights()[found.expect("the result was asked for")]
    }

    fn members(need: Need) -> bool {
        matches!(need, Need::Item(Item::Members(_)))
    }

    fn values(need: Need) -> bool {
        matches!(need, Need::Item(Item::Value(_)))
    }

    /// `count` items numbered from 1, the last one told so, one after the
    /// other.
    fn chain(count: u32, item: impl Fn(u32, bool) -> String) -> String {
        let items: Vec<String> = (1..=count).map(|n| item(n, n == count)).collect();
        items.join(
            "
",
        )
    }

    /// The program of a chain of `count` makers, each made by `maker` from the
    /// number of the next, and a constant that makes the first.
    fn makers(count: u32, maker: impl Fn(u32, bool) -> String) -> String {
        let makers = chain(count, maker);
        format!(
            "{makers}
const Start: type = M1();"
        )
    }

    /// Two requests for the same instance give one id, so one check and one
    /// body (ADR 0126): the instance of a function without arguments is the
    /// function's own, made once, and another function's is another.
    #[test]
    fn interning_the_same_instance_twice_gives_one_id() {
        let hir = crate::driver::hir_of(
            "fn one() -> u32 { 1 }\n\
             fn two() -> u32 { 2 }\n\
             entry fn main() -> ! { loop {} }\n\
             panic fn on_panic() -> ! { loop {} }\n",
        )
        .expect("the program is well formed");
        let mut queries = Queries::new(&hir, DEFAULT);
        let made = queries.fn_instances.len();
        let (one, two) = (FnId(0), FnId(1));
        let first = queries.intern_instance(Instance {
            queried: false,
            fn_id: one,
            args: Vec::new(),
        });
        let again = queries.intern_instance(Instance {
            queried: false,
            fn_id: one,
            args: Vec::new(),
        });
        let other = queries.intern_instance(Instance {
            queried: false,
            fn_id: two,
            args: Vec::new(),
        });
        assert_eq!(first, again);
        assert_eq!(first, queries.own_instance(one));
        assert_ne!(first, other);
        assert_eq!(other, queries.own_instance(two));
        assert_eq!(queries.instance_fn(other), two);
        assert_eq!(queries.fn_instances.len(), made);
        // The tables, the check and the body of each are kept apart.
        assert_eq!(queries.tables.0.len(), made);
        assert_eq!(queries.checked.0.len(), made);
        assert_eq!(queries.bodies.0.len(), made);
    }

    /// `Option(T)` and `Result(T, E)` are made from the definitions in `core`
    /// (ADR 0139): the variants, their values and the tag type are those
    /// written there, the payload types are the arguments they name, equal
    /// arguments give one type, and no instance of the function is interned,
    /// so the type is no level of a chain and is not counted.
    #[test]
    fn option_and_result_are_made_from_the_definitions_in_core() {
        let hir = crate::driver::hir_of(
            "entry fn main() -> ! { loop {} }
             panic fn on_panic() -> ! { loop {} }
",
        )
        .expect("the program is well formed");
        let mut queries = Queries::new(&hir, DEFAULT);
        let instances = queries.fn_instances.len();
        let applied = |builtin, args: Vec<hir::Ty>| hir::Ty::applied(builtin, args);
        let (u8_ty, u32_ty) = (hir::Ty::Int(hir::IntTy::U8), hir::Ty::Int(hir::IntTy::U32));
        let option = queries.normalize(applied(BuiltinEnum::Option, vec![u8_ty]));
        let again = queries.normalize(applied(BuiltinEnum::Option, vec![u8_ty]));
        let other = queries.normalize(applied(BuiltinEnum::Option, vec![u32_ty]));
        let result = queries.normalize(applied(BuiltinEnum::Result, vec![u8_ty, u32_ty]));
        assert_eq!(option, again);
        assert_ne!(option, other);
        let (hir::Ty::Enum(option), hir::Ty::Enum(result)) = (option, result) else {
            panic!("they are enums");
        };
        let shown = |def: &EnumDef| -> Vec<(String, u64, Vec<hir::Ty>)> {
            def.variants
                .iter()
                .map(|variant| {
                    let VariantValue::Known(value) = variant.value else {
                        panic!("the values are known");
                    };
                    let payload = variant.payload.iter().map(|value| value.ty).collect();
                    (variant.name.clone(), value, payload)
                })
                .collect()
        };
        let def = queries.enum_def(option.id);
        assert_eq!(def.name, "Option(u8)");
        assert!(def.of_core() && def.ty.payloads);
        assert_eq!(def.ty.int, hir::IntTy::U8);
        assert_eq!(
            shown(def),
            [
                ("None".to_owned(), 0, vec![]),
                ("Some".to_owned(), 1, vec![u8_ty])
            ]
        );
        let def = queries.enum_def(result.id);
        assert_eq!(def.name, "Result(u8, u32)");
        assert_eq!(
            shown(def),
            [
                ("Ok".to_owned(), 0, vec![u8_ty]),
                ("Err".to_owned(), 1, vec![u32_ty])
            ]
        );
        assert_eq!(queries.builtin_enum(option.id), Some(BuiltinEnum::Option));
        assert_eq!(queries.builtin_enum(result.id), Some(BuiltinEnum::Result));
        assert_eq!(
            queries.try_variants(result.id),
            Some((BuiltinEnum::Result, 0, 1))
        );
        assert_eq!(
            queries.try_variants(option.id),
            Some((BuiltinEnum::Option, 1, 0))
        );
        // No instance of `core::Option` or `core::Result` is interned, and no
        // enum of the program is taken for one.
        assert_eq!(queries.fn_instances.len(), instances);
        assert!(queries.made_enum_index(option.id).is_none());
        assert_eq!(queries.instances_by_name().len(), 3);
    }

    /// The validator runs on every body as it is built, `comptime` ones
    /// included, through the queries and not by being called (ADR 0095,
    /// point 1), and the program once `into_mir` assembles it (point 2):
    /// valid MIR passes silently, so only the counts tell.
    #[test]
    fn every_body_built_is_validated() {
        let hir = crate::driver::hir_of(
            "const K: u32 = 21;\n\
             fn twice(x: u32) -> u32 { x * 2 }\n\
             entry fn main() -> ! { let a: u32 = comptime twice(K); loop {} }\n\
             panic fn on_panic() -> ! { loop {} }\n",
        )
        .expect("the program is well formed");
        let before = mir::bodies_checked();
        let programs = mir::programs_checked();
        let mut queries = Queries::new(&hir, DEFAULT);
        queries.check_all();
        queries.lower_all();
        assert!(!queries.diags.has_errors());
        let validated = mir::bodies_checked() - before;
        // The bodies of the program, `core` and the constants, then the
        // body of the one `comptime` expression, which is run and dropped.
        assert_eq!(mir::programs_checked(), programs);
        let mir = queries.into_mir();
        assert_eq!(validated, mir.bodies.len() + 1);
        // `into_mir` validates the program it assembles (point 2), which
        // checks each of its bodies again.
        assert_eq!(mir::programs_checked(), programs + 1);
        assert_eq!(mir::bodies_checked() - before, validated + mir.bodies.len());
    }

    /// A body that computes one expression has a local for each variable
    /// that the expression declares, and for no other of its function (ADR
    /// 0143).
    #[test]
    fn an_expressions_body_has_the_variables_it_declares() {
        let source = "fn f(parameter: u32) -> u32 {
    let before: u32 = parameter;
    let first: u32 = comptime {
        let a: u32 = 1;
        match a { let b: u32 => b }
    };
    let second: u32 = comptime 2;
    before + first + second
}";
        queried(source, false, |q| {
            let hir = q.hir;
            let (id, f) = hir
                .fns()
                .find(|(_, f)| f.path == "f")
                .expect("the function `f`");
            let mut operands = Vec::new();
            f.body.as_ref().expect("`f` has a body").walk(&mut |e| {
                if let hir::ExprKind::Comptime(operand) = &e.kind {
                    operands.push(&**operand);
                }
            });
            let instance = q.own_instance(id);
            let names: Vec<Vec<String>> = (operands.into_iter())
                .map(|operand| {
                    let body = mir::build_expr_body(q, instance, operand).expect("it is built");
                    (body.locals())
                        .filter_map(|(_, local)| local.name.clone())
                        .collect()
                })
                .collect();
            assert_eq!(names, [vec!["a", "b"], vec![]]);
        });
    }

    /// Queries over `source`, with nothing checked yet, and the number of its
    /// function `f`'s own instance.
    fn with_f(source: &str) -> (Queries<'static>, InstanceId) {
        let source: &'static str = Box::leak(format!("{source}\n{ENTRY}").into_boxed_str());
        let hir = Box::leak(Box::new(
            crate::driver::hir_of(source).expect("the program is well formed"),
        ));
        let queries = Queries::new(hir, DEFAULT);
        let (id, _) = hir
            .fns()
            .find(|(_, f)| f.path == "f")
            .expect("the function `f`");
        let instance = queries.own_instance(id);
        (queries, instance)
    }

    /// The ids of the `if comptime`s of the function of instance `instance`.
    fn branches_of(q: &Queries, instance: InstanceId) -> Vec<hir::ExprId> {
        let f = q.hir.fn_(q.instance_fn(instance));
        let mut found = Vec::new();
        f.body.as_ref().expect("it has a body").walk(&mut |e| {
            if matches!(e.kind, hir::ExprKind::If { comptime: true, .. }) {
                found.push(e.id);
            }
        });
        found
    }

    /// The operands of the `comptime` expressions of the function of instance
    /// `instance` that are blocks.
    fn comptime_blocks_of<'h>(q: &Queries<'h>, instance: InstanceId) -> Vec<&'h hir::Expr> {
        let hir = q.hir;
        let f = hir.fn_(q.instance_fn(instance));
        let mut found = Vec::new();
        f.body.as_ref().expect("it has a body").walk(&mut |e| {
            if let hir::ExprKind::Comptime(operand) = &e.kind
                && matches!(operand.kind, hir::ExprKind::Block(_))
            {
                found.push(&**operand);
            }
        });
        found
    }

    /// Each pass over a body with an instance's tables looks at the code that
    /// was checked: with a branch not taken, none reports what is in it,
    /// `--emit=typeck` shows none of it, and MIR has no `if`, no code and no
    /// local of it, in a function's body and in that of an expression
    /// (ADR 0143). The variable of the `comptime` operand has a local in the
    /// body of the operand alone, and `--emit=typeck` lists it. The same
    /// program with ordinary `if`s has the reports.
    #[test]
    fn the_passes_over_a_body_look_at_the_checked_code() {
        let source = "#[linear]
struct Token { n: u32 }
unsafe fn danger() {}
fn f() -> u32 {
    let k: u32 = comptime {
        if comptime false {
            let operand_hidden: u32 = 1;
            operand_hidden
        } else {
            let operand_shown: u32 = 2;
            operand_shown
        }
    };
    if comptime false {
        let hidden: u32 = 1;
        let huge: [u32; 0x4000_0000] = loop {};
        let asked: bool = is_copy(u8);
        [&hidden, &hidden];
        [Token { n: 0 }, Token { n: 1 }];
        unsafe {}
        danger();
        comptime { assert(false); };
    } else {
        let shown: u32 = k;
        return shown;
    }
    k
}";
        let ordinary = source.replace("if comptime false {", "if (comptime false) {");
        let (mut queries, _) = with_f(&ordinary);
        queries.check_all();
        let diags = std::mem::take(&mut queries.diags).into_vec();
        let mut codes: Vec<&str> = diags.iter().map(|d| d.code).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(
            codes,
            [
                "ty::linear-array",
                "ty::reference-position",
                "ty::too-large",
                "ty::type-at-run-time",
                "ty::unsafe-required",
                "ty::unused-unsafe",
            ],
            "with ordinary `if`s, the passes see both branches"
        );

        let (mut queries, instance) = with_f(source);
        queries.check_all();
        queries.lower_all();
        let diags = std::mem::take(&mut queries.diags).into_vec();
        let found: Vec<_> = diags.iter().map(|d| (d.code, d.message.as_str())).collect();
        assert!(found.is_empty(), "the program has errors: {found:?}");

        let dump = crate::ty::dump(&mut queries);
        for shown in ["let operand_shown", "let shown", "local shown"] {
            assert!(dump.contains(shown), "{shown}: {dump}");
        }
        for hidden in ["hidden", "huge", "asked", "is_copy", "struct Token {"] {
            let listed = dump
                .lines()
                .filter(|line| line.starts_with("    "))
                .any(|line| line.contains(hidden));
            assert!(!listed, "{hidden}: {dump}");
        }

        let body = mir::build_body(&mut queries, instance).expect("it is built");
        let mut locals: Vec<String> = (body.locals())
            .filter_map(|(_, local)| local.name.clone())
            .collect();
        locals.sort_unstable();
        assert_eq!(locals, ["k", "shown"]);
        assert!(
            !(body.blocks.iter())
                .any(|block| matches!(block.terminator, mir::Terminator::If { .. })),
            "{body:?}"
        );

        let operands = comptime_blocks_of(&queries, instance);
        let operand = operands.first().expect("the operand of `k`");
        let body = mir::build_expr_body(&mut queries, instance, operand).expect("it is built");
        let locals: Vec<String> = (body.locals())
            .filter_map(|(_, local)| local.name.clone())
            .collect();
        assert_eq!(locals, ["operand_shown"]);
    }

    /// The value of the branch taken is written to a result of the `if`, as
    /// that of a branch of an ordinary `if` is: in a statement too, where the
    /// variable that ends the branch is moved, since type checking discards no
    /// place through an `if` (ADR 0097, 0143).
    #[test]
    fn the_branch_taken_moves_the_variable_that_ends_it() {
        let source = "struct S { n: u32 }
fn f(x: S) {
    if comptime true { x } else { S { n: 0 } };
}";
        let (mut queries, instance) = with_f(source);
        queries.check_all();
        let body = mir::build_body(&mut queries, instance).expect("it is built");
        assert!(!queries.diags.has_errors());
        let statements: Vec<&mir::Statement> = (body.blocks.iter())
            .flat_map(|block| &block.statements)
            .collect();
        // `_1` is `x`, the parameter; the other branch would build an `S`.
        assert!(
            matches!(
                statements[..],
                [mir::Statement::Assign(_, mir::Rvalue::Use(mir::Operand::Move(from, _)))]
                    if from.local == mir::Local(1)
            ),
            "{statements:?}"
        );
    }

    /// A condition that failed takes no branch: type checking records it so,
    /// and gives the `if` no type, so the code that holds it is not built
    /// (ADR 0143). MIR building, were it asked to, would build neither branch
    /// and no body. It could not be asked to with the `if` that has no type,
    /// so here the record is changed by hand, after a check that typed the
    /// branch, whose division by zero building it would report.
    #[test]
    fn a_failed_condition_builds_no_branch() {
        let source = "fn f() {
    if comptime true {
        let a: u32 = 1 / 0;
    }
}";
        let (mut queries, instance) = with_f(source);
        queries.check_all();
        assert!(mir::build_body(&mut queries, instance).is_none());
        let codes: Vec<&str> = (std::mem::take(&mut queries.diags).into_vec().iter())
            .map(|d| d.code)
            .collect();
        assert_eq!(codes, ["ty::division-by-zero"]);

        let (mut queries, instance) = with_f(source);
        queries.check_all();
        for id in branches_of(&queries, instance) {
            queries.tables[instance].record_branch(id, None);
        }
        assert!(mir::build_body(&mut queries, instance).is_none());
        assert!(!queries.diags.has_errors());

        let failed = "const ZERO: u32 = 0;
fn f() {
    if comptime 1 / ZERO == 0 {
        let a: u32 = 1;
    }
}";
        let (mut queries, instance) = with_f(failed);
        queries.check_all();
        let records: Vec<Option<Option<bool>>> = (branches_of(&queries, instance).into_iter())
            .map(|id| queries.tables[instance].taken().condition(id))
            .collect();
        assert_eq!(records, [Some(None)]);
        assert!(!queries.typeck_instance(instance));
        assert!(queries.needs_missing_layout(instance));
    }

    /// A body, and an expression of it, needs no layout for what is in a
    /// branch that was not taken (ADR 0143): not that of a variable declared
    /// there, whose type failed, as it would with an ordinary `if`.
    #[test]
    fn what_is_in_a_branch_not_taken_needs_no_layout() {
        let source = "fn f() -> u32 {
    comptime {
        if comptime false {
            let lost: [u8; 1 / 0] = [];
            1
        } else {
            2
        }
    }
}";
        let ordinary = source.replace("if comptime false {", "if (comptime false) {");
        for (source, needs) in [(ordinary.as_str(), true), (source, false)] {
            let (mut queries, instance) = with_f(source);
            queries.check_all();
            let operands = comptime_blocks_of(&queries, instance);
            let operand = *operands.first().expect("the operand");
            assert_eq!(queries.needs_missing_layout(instance), needs);
            assert_eq!(queries.expr_needs_missing_layout(instance, operand), needs);
        }
    }

    /// An argument of a `comptime` parameter is evaluated, and its instance
    /// made, in a function where the type of a variable that the argument does
    /// not declare failed: the one report is the type's (ADR 0143).
    #[test]
    fn an_argument_is_evaluated_beside_a_variable_that_failed() {
        let source = Box::leak(
            format!(
                "fn show(comptime n: usize) -> usize {{ n }}
fn f() {{
    let lost: [u8; 1 / 0] = [];
    show(40 + 2);
}}
{ENTRY}"
            )
            .into_boxed_str(),
        );
        let hir = crate::driver::hir_of(source).expect("the program is well formed");
        let mut queries = Queries::new(&hir, DEFAULT);
        queries.check_all();
        let shown: Vec<String> = (0..queries.fn_instances.len() as u32)
            .map(|index| queries.instance_name(InstanceId(index)))
            .filter(|name| name.starts_with("show"))
            .collect();
        assert_eq!(shown, ["show(42)"]);
        let diags = std::mem::take(&mut queries.diags).into_vec();
        let codes: Vec<&str> = diags.iter().map(|d| d.code).collect();
        assert_eq!(codes, ["ty::division-by-zero"]);
    }

    /// The errors of the constants that the patterns of an argument name are
    /// not errors of its check, as for a body (ADR 0032, 0037), so whether it
    /// is evaluated does not depend on whether its check is the first to ask
    /// for them. Here the `match` is not built, being after a `loop` that does
    /// not end, so the argument has its value.
    #[test]
    fn an_argument_is_evaluated_beside_the_errors_of_its_patterns() {
        let source = Box::leak(
            format!(
                "const Failed: u8 = 1 / 0;
fn show(comptime n: usize) -> usize {{ n }}
fn f() {{
    show({{
        let k: u8 = 0;
        if k == 1 {{
            loop {{}}
            match k {{ Failed => {{}}, _ => {{}} }}
        }}
        3
    }});
}}
{ENTRY}"
            )
            .into_boxed_str(),
        );
        let hir = crate::driver::hir_of(source).expect("the program is well formed");
        let mut queries = Queries::new(&hir, DEFAULT);
        queries.check_all();
        let shown: Vec<String> = (0..queries.fn_instances.len() as u32)
            .map(|index| queries.instance_name(InstanceId(index)))
            .filter(|name| name.starts_with("show"))
            .collect();
        assert_eq!(shown, ["show(3)"]);
        let diags = std::mem::take(&mut queries.diags).into_vec();
        let codes: Vec<&str> = diags.iter().map(|d| d.code).collect();
        assert_eq!(codes, ["ty::division-by-zero"]);
    }

    // The rows of the table of ADR 0141, "Height": a chain of items that each
    // need the next, the last one needing no evaluation, is as high as the
    // number of evaluations an item counts says. Each test is one row.

    const ITEMS: u32 = 6;

    fn constants(need: Need) -> bool {
        matches!(need, Need::Item(Item::Const(_)))
    }

    fn statics(need: Need) -> bool {
        matches!(need, Need::Item(Item::Static(_)))
    }

    fn comptimes(need: Need) -> bool {
        matches!(need, Need::Item(Item::Comptime(..)))
    }

    /// A constant that names the next, directly and through a function; a
    /// static that reads a constant (and one that reads a static) has the
    /// height of the chain it names, plus its own.
    #[test]
    fn constants_and_statics_count_one_each() {
        let direct = chain(ITEMS, |n, last| match last {
            true => format!("const A{n}: usize = 1;"),
            false => format!("const A{n}: usize = A{} + 0;", n + 1),
        });
        queried(&format!("{direct}\nstatic S: usize = A1;"), false, |q| {
            assert_eq!(highest(q, constants), ITEMS);
            assert_eq!(highest(q, statics), ITEMS + 1);
        });
        let through = chain(ITEMS, |n, last| match last {
            true => format!("const A{n}: usize = 1;"),
            false => format!(
                "const A{n}: usize = g{n}();\nfn g{n}() -> usize {{ A{} }}",
                n + 1
            ),
        });
        queried(&through, false, |q| {
            assert_eq!(highest(q, constants), ITEMS)
        });
        let chained = chain(ITEMS, |n, last| match last {
            true => format!("static S{n}: usize = 1;"),
            false => format!("static S{n}: usize = S{};", n + 1),
        });
        queried(&chained, false, |q| assert_eq!(highest(q, statics), ITEMS));
    }

    /// A `comptime` expression in a function that the one before calls.
    #[test]
    fn a_comptime_expression_counts_one() {
        let source = chain(ITEMS, |n, last| match last {
            true => format!("fn f{n}() -> usize {{ comptime 1 }}"),
            false => format!("fn f{n}() -> usize {{ comptime f{}() }}", n + 1),
        });
        queried(&source, false, |q| assert_eq!(highest(q, comptimes), ITEMS));
    }

    /// An argument of a `comptime` parameter.
    #[test]
    fn an_argument_counts_one() {
        let source = chain(ITEMS, |n, last| match last {
            true => format!("fn f{n}() -> usize {{ id(1) }}"),
            false => format!("fn f{n}() -> usize {{ id(f{}()) }}", n + 1),
        });
        let source = format!("fn id(comptime N: usize) -> usize {{ N }}\n{source}");
        queried(&source, false, |q| assert_eq!(highest(q, comptimes), ITEMS));
    }

    /// An array length that calls the function the next length is in.
    #[test]
    fn a_length_counts_one() {
        let source = chain(ITEMS, |n, last| match last {
            true => format!("fn f{n}() -> usize {{ let a: [u8; 1 + 0] = [0; 1 + 0]; 0 }}"),
            false => format!(
                "fn f{n}() -> usize {{ let a: [u8; f{0}()] = [0; f{0}()]; 0 }}",
                n + 1
            ),
        });
        queried(
            &format!("{source}\nconst Start: usize = f1();"),
            false,
            |q| {
                assert_eq!(highest(q, values), ITEMS);
            },
        );
    }

    /// A type computed in a type function, which the one before calls.
    #[test]
    fn a_type_counts_one() {
        let source = chain(ITEMS, |n, last| match last {
            true => format!("fn f{n}() -> type {{ let x: Leaf() = 0; u8 }}"),
            false => format!("fn f{n}() -> type {{ let x: f{}() = 0; u8 }}", n + 1),
        });
        let source = format!("fn Leaf() -> type {{ u8 }}\n{source}\nconst Start: type = f1();");
        queried(&source, false, |q| assert_eq!(highest(q, values), ITEMS));
    }

    /// The signature of a function whose parameter's type calls the next.
    #[test]
    fn a_signature_counts_one() {
        let source = chain(ITEMS, |n, last| match (n, last) {
            (_, true) => format!("fn S{n}(comptime n: usize, comptime x: Leaf()) -> type {{ u8 }}"),
            (1, _) => format!(
                "fn S{n}(comptime n: usize, comptime x: S{}(n, 0)) {{}}",
                n + 1
            ),
            _ => format!(
                "fn S{n}(comptime n: usize, comptime x: S{}(n, 0)) -> type {{ u8 }}",
                n + 1
            ),
        });
        let source = format!("fn Leaf() -> type {{ u8 }}\n{source}\nfn root() {{ S1(1, 0); }}");
        queried(&source, false, |q| {
            let signatures = highest(q, |need| matches!(need, Need::Signature(_)));
            assert_eq!(signatures, ITEMS);
            assert_eq!(highest(q, values), ITEMS);
        });
    }

    /// A maker with a field that holds the next type, by value or behind a
    /// pointer.
    #[test]
    fn a_field_counts_one() {
        for held in ["M@()", "*const M@()"] {
            let source = makers(ITEMS, |n, last| match last {
                true => format!("fn M{n}() -> type {{ struct {{ x: u8 }} }}"),
                false => {
                    let field = held.replace('@', &(n + 1).to_string());
                    format!("fn M{n}() -> type {{ struct {{ x: {field} }} }}")
                }
            });
            queried(&source, false, |q| {
                assert_eq!(highest(q, members), ITEMS, "{held}")
            });
        }
    }

    /// A maker with a length, an `#[align(N)]`, a variant's value or a
    /// condition of `#[copy]` that needs the next type's members: 2 an item,
    /// and the last, a struct that computes nothing, 1. The last item cannot
    /// be an enum: the value of each of its variants is evaluated, a literal
    /// included.
    #[test]
    fn what_needs_the_next_members_counts_two() {
        let makers_with = |attr: &str, body: &str| {
            makers(ITEMS, |n, last| match last {
                true => format!("fn M{n}() -> type {{ struct {{ x: u8 }} }}"),
                false => {
                    let next = (n + 1).to_string();
                    let (attr, body) = (attr.replace('@', &next), body.replace('@', &next));
                    format!("fn M{n}() -> type {{ {attr} {body} }}")
                }
            })
        };
        let cases = [
            (
                "a length",
                makers_with("", "struct { x: [u8; size_of(M@())] }"),
            ),
            (
                "an alignment",
                makers_with("#[align(size_of(M@()))]", "struct { x: u8 }"),
            ),
            (
                "a copy condition",
                makers_with("#[copy(size_of(M@()) == 1)]", "struct { x: u8 }"),
            ),
            (
                "a variant",
                makers_with("", "enum: u8 { A = size_of(M@()) as u8 }"),
            ),
        ];
        for (what, source) in cases {
            queried(&source, false, |q| {
                assert_eq!(highest(q, members), 2 * ITEMS - 1, "{what}");
            });
        }
    }

    /// Made types that point to each other count one a type, whatever their
    /// fields: a ring of N has a height of N + 1, the field types being
    /// evaluations that need nothing.
    #[test]
    fn a_ring_of_made_types_counts_one_a_type() {
        for fields in 1..=2 {
            let source = makers(ITEMS, |n, _| {
                let next = n % ITEMS + 1;
                let fields: Vec<String> = (0..fields)
                    .map(|field| format!("f{field}: *const M{next}()"))
                    .collect();
                format!("fn M{n}() -> type {{ struct {{ {} }} }}", fields.join(", "))
            });
            queried(&source, false, |q| {
                assert_eq!(highest(q, members), ITEMS + 1, "{fields} fields");
            });
        }
    }

    /// A ring of statics that point to each other by address needs no value:
    /// each is an evaluation of its own, of height 1.
    #[test]
    fn statics_that_point_to_each_other_need_no_value() {
        let source = chain(ITEMS, |n, _| {
            let next = n % ITEMS + 1;
            format!("static S{n}: Node = Node {{ next: &raw const S{next}, value: {n} }};")
        });
        let source = format!("struct Node {{ next: *const Node, value: u32 }}\n{source}");
        queried(&source, true, |q| {
            let found = q.needs.nodes().iter().filter(|&&need| statics(need));
            assert_eq!(found.count(), ITEMS as usize);
            assert_eq!(highest(q, statics), 1);
        });
    }

    /// What a result needs is recorded when it is found as when it is
    /// computed: the second of two bodies that use a constant needs what the
    /// constant needs, which it did not compute.
    #[test]
    fn a_need_found_in_a_cache_is_recorded() {
        let constants = chain(ITEMS, |n, last| match last {
            true => format!("const A{n}: usize = 1;"),
            false => format!("const A{n}: usize = A{} + 0;", n + 1),
        });
        let source =
            format!("{constants}\nfn first() -> usize {{ A1 }}\nfn second() -> usize {{ A1 }}");
        queried(&source, true, |q| {
            let body = |q: &Queries<'_>, name: &str| {
                let (id, _) = (q.hir.fns())
                    .find(|(_, f)| f.path == name)
                    .expect("a function");
                Need::Item(Item::Body(q.own_instance(id)))
            };
            let (first, second) = (body(q, "first"), body(q, "second"));
            assert_eq!(height(q, first), ITEMS);
            assert_eq!(height(q, second), ITEMS);
        });
    }

    /// A chain of 70 generic makers, each with a length that is the size of
    /// the next, and a constant that makes the first, which puts the last
    /// past depth 64 (ADR 0126); with `mid`, one that makes the 35th, whose
    /// path to the last is shorter.
    fn generic_makers(mid: bool) -> String {
        let makers = chain(70, |n, last| match last {
            true => format!("fn M{n}(comptime T: type) -> type {{ struct {{ v: T }} }}"),
            false => format!(
                "fn M{n}(comptime T: type) -> type {{ struct {{ b: [u8; size_of(M{}(T))] }} }}",
                n + 1
            ),
        });
        let mid = if mid {
            "
const Mid: usize = size_of(M35(u8));"
        } else {
            ""
        };
        format!(
            "{makers}
const Far: usize = size_of(M1(u8));{mid}"
        )
    }

    /// How many times the loop checked an instance, and whether the instance
    /// it is, or is part of, is held at the end.
    type Checks = (usize, bool);

    /// How many times the loop of `check_all` checked each generic instance
    /// that is a whole (a function's) and each that is a part of one (the
    /// body of a length or a type written in it), and whether the whole is
    /// held at the end.
    fn loop_checks(q: &Queries<'_>) -> (Vec<Checks>, Vec<Checks>) {
        let (mut wholes, mut parts) = (Vec::new(), Vec::new());
        for index in 0..q.fn_instances.len() {
            let id = InstanceId(index as u32);
            if !q.is_generic_instance(id) {
                continue;
            }
            let count = q
                .loop_checks
                .iter()
                .filter(|&&checked| checked == id)
                .count();
            match q.generic_instance(id) {
                Some(whole) if whole != id => parts.push((count, q.held[whole])),
                _ => wholes.push((count, q.held[id])),
            }
        }
        (wholes, parts)
    }

    /// An instance that is released, and the parts of it that the loop passed
    /// while it was held, are each checked once by the loop (ADR 0142).
    #[test]
    fn a_released_instance_has_its_parts_checked_once() {
        queried(&generic_makers(true), false, |q| {
            let (wholes, parts) = loop_checks(q);
            assert_eq!(wholes.len(), 70);
            assert!(parts.len() >= 69, "a length for each maker but the last");
            assert!(wholes.iter().all(|&(count, held)| count == 1 && !held));
            assert!(parts.iter().all(|&(count, held)| count == 1 && !held));
            // A part is checked after the instance it is part of, released
            // or not.
            let at = |id: InstanceId| q.loop_checks.iter().position(|&c| c == id);
            for index in 0..q.fn_instances.len() {
                let id = InstanceId(index as u32);
                let whole = q.generic_instance(id).filter(|&whole| whole != id);
                if let (Some(whole), true) = (whole, q.is_generic_instance(id)) {
                    assert!(
                        at(whole) < at(id),
                        "{} before its part",
                        q.instance_name(whole)
                    );
                }
            }
        });
    }

    /// While an instance is held, neither it nor its parts are checked by the
    /// loop, and a chain whose instances stay held is checked up to the depth.
    #[test]
    fn the_parts_of_an_instance_that_stays_held_are_not_checked() {
        let source = Box::leak(
            format!(
                "{}
{ENTRY}",
                generic_makers(false)
            )
            .into_boxed_str(),
        );
        let hir = crate::driver::hir_of(source).expect("the program is well formed");
        let mut queries = Queries::new(&hir, DEFAULT);
        queries.check_all();
        let (wholes, parts) = loop_checks(&queries);
        let held = wholes.iter().filter(|&&(_, held)| held).count();
        assert_eq!(held, 70 - 64, "M65 to M70");
        assert!(
            wholes
                .iter()
                .all(|&(count, held)| count == usize::from(!held))
        );
        assert!(
            parts
                .iter()
                .all(|&(count, held)| count == usize::from(!held))
        );
        assert!(parts.iter().any(|&(_, held)| held));
    }

    /// A program with a `!` where no memory may have it at ten places, each in
    /// an array whose length is its number: outside and inside the branches of
    /// `if comptime`s, in a function that is generic, one that is not, in the
    /// type of a `comptime` parameter, and in a length in the members of a
    /// made type.
    const BRANCHES: &str = "const PICK: bool = true;
fn plain() {
    let a: usize = size_of([!; 1]);
    if comptime PICK {
        let b: usize = size_of([!; 2]);
        if comptime PICK {
            let c: usize = size_of([!; 3]);
        }
    } else {
        let d: usize = size_of([!; 4]);
    }
}
fn Sized(comptime n: usize) -> type { u8 }
fn generic(
    comptime N: usize,
    comptime x: Sized(size_of([!; 5]) + if comptime N > 0 { size_of([!; 6]) } else { 0 }),
) {
    let e: usize = size_of([!; 7]);
    if comptime N > 0 {
        let f: usize = size_of([!; 8]);
    } else if comptime N > 1 {
        let g: usize = size_of([!; 9]);
    }
}
fn Made() -> type {
    struct { a: [u8; if comptime PICK { size_of([!; 10]) } else { 1 }] }
}
entry fn main() -> ! { loop {} }
panic fn on_panic() -> ! { loop {} }
";

    /// The number of the `!` of `BRANCHES` at `span`: the length of the array
    /// it is the element of.
    fn number(span: Span) -> u32 {
        let after = &BRANCHES[span.hi as usize..];
        let length = after
            .strip_prefix("; ")
            .and_then(|rest| rest.split(']').next());
        length
            .and_then(|length| length.parse().ok())
            .expect("a `!` of `BRANCHES`")
    }

    /// One scope takes each report that lowering records over a written type:
    /// what is written in a branch of an `if comptime` is the innermost
    /// branch's, and not that of the code outside every generic function, of
    /// the generic function, of the parameter whose type holds the branch, or
    /// of the members of the made type that holds it (ADR 0143). A report that
    /// two passes took would be shown once all the same where both are an
    /// instance's, so no dump tells.
    #[test]
    fn one_scope_takes_what_is_written_in_a_branch() {
        let hir = crate::driver::hir_of(BRANCHES).expect("the program is well formed");
        let queries = Queries::new(&hir, DEFAULT);
        let function = |name: &str| {
            let found = hir.fns().find(|(_, f)| f.name == name);
            found.expect("the function is declared").0
        };
        let written = &hir.never_in_memory[..hir.core.never_in_memory];
        // The program's, and not one of `core`'s.
        let file = written[0].span.file;
        let parameter = (hir.param_type_spans.values().copied())
            .find(|ty| ty.file == file && BRANCHES[ty.lo as usize..].starts_with("Sized"))
            .expect("the type of `x`");
        // Each branch, named by the numbers written in it.
        let name = |branch: Span| {
            let numbers: Vec<u32> = (written.iter())
                .filter(|never| contains(branch, never.span))
                .map(|never| number(never.span))
                .collect();
            format!("the branch with {numbers:?}")
        };
        let made = (hir.made_types.iter())
            .position(|made| made.maker == function("Made"))
            .expect("`Made` makes a type");
        let mut scopes = vec![
            ("outside".to_owned(), ReportScope::Outside),
            (
                "generic".to_owned(),
                ReportScope::Within(function("generic")),
            ),
            (
                "members".to_owned(),
                ReportScope::Members(hir::MadeTypeId(made as u32)),
            ),
        ];
        scopes.extend(
            (hir.comptime_branches.iter())
                .map(|branch| (name(branch.span), ReportScope::Branch(branch.span))),
        );
        let taken: Vec<(u32, Vec<&str>)> = (written.iter())
            .map(|never| {
                let by = (scopes.iter())
                    .filter(|&&(_, scope)| queries.reaches(never.span, scope))
                    .map(|(name, _)| name.as_str())
                    .collect();
                (number(never.span), by)
            })
            .collect();
        assert_eq!(
            taken,
            [
                (1, vec!["outside"]),
                (2, vec!["the branch with [2, 3]"]),
                (3, vec!["the branch with [3]"]),
                (4, vec!["the branch with [4]"]),
                (5, vec!["generic"]),
                (6, vec!["the branch with [6]"]),
                (7, vec!["generic"]),
                (8, vec!["the branch with [8]"]),
                // An `else if comptime` is in the branch after `else`, and
                // its own branch is the innermost.
                (9, vec!["the branch with [9]"]),
                // In a branch in the members of `Made`.
                (10, vec!["the branch with [10]"]),
            ]
        );
        // What a signature reports of a parameter's type, besides.
        let of_parameter: Vec<u32> = (written.iter())
            .filter(|never| queries.reaches(never.span, ReportScope::InSignature(parameter)))
            .map(|never| number(never.span))
            .collect();
        assert_eq!(of_parameter, [5]);
        // Each branch goes with the body that holds its `if`: here the length
        // in the type of `x` holds one, in a body of its own.
        let of = |id: FnId| {
            (hir.comptime_branches.iter())
                .filter(|branch| branch.fn_id == id)
                .count()
        };
        assert_eq!(of(function("plain")), 3);
        assert_eq!(of(function("generic")), 3);
        // And two in the length in the type of `x`, two in that of `Made`.
        assert_eq!(hir.comptime_branches.len(), 3 + 3 + 2 + 2);
    }

    /// The check of a body makes the reports of the branches it takes, and
    /// none of those it does not, nor of those of the code around them, which
    /// `check_all` makes before it checks anything (ADR 0143).
    #[test]
    fn the_check_of_a_body_reports_its_branches() {
        let hir = crate::driver::hir_of(BRANCHES).expect("the program is well formed");
        let mut queries = Queries::new(&hir, DEFAULT);
        let plain = hir.fns().find(|(_, f)| f.name == "plain");
        queries.typeck_fn(plain.expect("`plain` is declared").0);
        let found: Vec<(&str, u32)> = (std::mem::take(&mut queries.diags).into_vec().iter())
            .map(|diag| (diag.code, number(diag.labels[0].span)))
            .collect();
        let code = "ty::never-in-memory";
        assert_eq!(found, [(code, 2), (code, 3)]);
    }

    /// The errors of a branch that is taken in the members of a made type are
    /// reported if the type is made, as those of its other members are,
    /// whatever they are, and nothing of a branch not taken is (ADR 0143): a
    /// `!`, a reference, a computed slice and a linear array in an array, in a
    /// type that nothing makes and then in one made twice. Only the checks
    /// run: after these the compiler cannot build a program that never makes
    /// the type, with or without the `if`.
    #[test]
    fn a_branch_in_members_is_reported_when_the_type_is_made() {
        const NEVER: &str = "const PICK: bool = true;
#[linear]
struct Token { n: u8 }
fn Bytes() -> type { [u8] }
fn Never() -> type {
    struct {
        a: [u8; if comptime PICK { size_of([!; 2]) } else { size_of([&u16; 2]) }],
        b: [u8; if comptime PICK { size_of([&u8; 2]) } else { size_of(Bytes()) }],
        c: [u8; if comptime !PICK { size_of([!; 3]) } else { size_of(Bytes()) }],
        d: [u8; if comptime !PICK { size_of([Token; 3]) } else { size_of([Token; 2]) }],
    }
}";
        queried(NEVER, false, |_| ());
        let source = Box::leak(
            format!(
                "{NEVER}
const A: usize = size_of(Never());
const B: usize = size_of(Never());
{ENTRY}"
            )
            .into_boxed_str(),
        );
        let hir = crate::driver::hir_of(source).expect("the program is well formed");
        let mut queries = Queries::new(&hir, DEFAULT);
        queries.check_all();
        let found: Vec<&str> = (std::mem::take(&mut queries.diags).into_vec().iter())
            .map(|diag| diag.code)
            .collect();
        assert_eq!(
            found,
            [
                "ty::never-in-memory",
                "ty::reference-position",
                "ty::unsized",
                "ty::linear-array",
            ]
        );
    }

    /// Type checks `source` with the limit on signatures lowered to `limit`:
    /// the queries, and the code and message of each diagnostic.
    fn limited(source: &str, limit: usize) -> (Queries<'static>, Vec<(&'static str, String)>) {
        let source: &'static str = Box::leak(format!("{source}\n{ENTRY}").into_boxed_str());
        let hir = Box::leak(Box::new(
            crate::driver::hir_of(source).expect("the program is well formed"),
        ));
        let mut queries = Queries::new(hir, DEFAULT);
        queries.max_signatures = limit;
        queries.check_all();
        let found = (std::mem::take(&mut queries.diags).into_vec().into_iter())
            .map(|diag| (diag.code, diag.message))
            .collect();
        (queries, found)
    }

    /// The diagnostic of the limit on signatures, lowered to `limit`.
    fn too_many_signatures(limit: usize, most: &str, count: usize) -> (&'static str, String) {
        (
            "ty::too-many-instances",
            format!(
                "the program makes more than {limit} signatures of generic functions; \
                 `{most}` has the most, {count}"
            ),
        )
    }

    /// A function `f` of two `comptime` parameters, and one that calls it
    /// with each number under `firsts` as the first argument, then does
    /// `rest`. It makes one signature more than it has first arguments (ADR
    /// 0146).
    fn pairs(firsts: usize, rest: &str) -> String {
        let calls: String = (0..firsts)
            .map(|first| format!("    f({first}, 0);\n"))
            .collect();
        format!("fn f(comptime a: usize, comptime b: usize) {{}}\nfn calls() {{\n{calls}{rest}}}")
    }

    /// A signature is counted once, for each list of arguments that comes
    /// before a `comptime` parameter, whatever the number of calls and
    /// whether the parameter's type needs computing: as many as the limit are
    /// accepted, and one more is not made. From then on no instance is made,
    /// not even one whose signatures all exist (ADR 0146).
    #[test]
    fn the_limit_on_signatures_counts_each_list_of_arguments_once() {
        let more = "    f(0, 1);\n    f(0, 0);\n";
        let (queries, found) = limited(&pairs(4, more), 5);
        assert_eq!(found, []);
        assert_eq!((queries.signatures.len(), queries.made), (5, 5));

        let (queries, found) = limited(&pairs(5, more), 5);
        assert_eq!(found, [too_many_signatures(5, "f", 5)]);
        // `f(0, 0)` to `f(3, 0)`, and not `f(0, 1)`.
        assert_eq!((queries.signatures.len(), queries.made), (5, 4));
    }

    /// A function with requirements makes a signature with all its
    /// arguments for each distinct list of them, beside those of its
    /// parameters, and has one verdict for each, whatever the number of calls.
    /// Each counts to the limit; the one past it is not made, and its call is
    /// not reported as one that does not meet a requirement (ADR 0146, 0149).
    #[test]
    fn the_limit_on_signatures_counts_those_that_check_requirements() {
        let program = |lists: usize| {
            let calls: String = (0..lists).map(|n| format!("g({n}); g({n}); ")).collect();
            format!("fn g(comptime n: usize) where n < 100 {{}}\nfn calls() {{ {calls}}}")
        };
        // The signature of the parameter, and one for each list.
        let (queries, found) = limited(&program(4), 5);
        assert_eq!(found, []);
        assert_eq!((queries.signatures.len(), queries.made), (5, 4));
        assert_eq!(queries.verdicts.len(), 4);

        let (queries, found) = limited(&program(5), 5);
        assert_eq!(found, [too_many_signatures(5, "g", 5)]);
        assert_eq!((queries.signatures.len(), queries.made), (5, 4));
        assert_eq!(queries.verdicts.len(), 4);
    }

    /// A requirement is a part of a signature, which is never held, even
    /// when the instance with its arguments is: the loop over instances
    /// checks each requirement and what is written in one, once (ADR 0136,
    /// 0142, 0149). `down(64)` is held for good.
    #[test]
    fn the_requirements_of_a_held_instance_are_not_held() {
        let source: &'static str = Box::leak(
            format!(
                "fn down(comptime n: usize) where n <= 70, size_of([u8; n + 1]) > n {{
    if comptime n < 70 {{ down(n + 1); }}
}}
fn start() {{ down(0); }}
{ENTRY}"
            )
            .into_boxed_str(),
        );
        let hir = crate::driver::hir_of(source).expect("the program is well formed");
        let mut queries = Queries::new(&hir, DEFAULT);
        queries.check_all();
        let found: Vec<&str> = (std::mem::take(&mut queries.diags).into_vec().iter())
            .map(|diag| diag.code)
            .collect();
        assert_eq!(found, ["ty::instantiation-depth"]);
        let (mut checked, mut of_held) = (Vec::new(), 0);
        for index in 0..queries.fn_instances.len() {
            let id = InstanceId(index as u32);
            if !hir.is_part_of_requirement(hir.fn_(queries.instance_fn(id))) {
                continue;
            }
            checked.push(queries.loop_checks.iter().filter(|&&c| c == id).count());
            of_held += usize::from(
                (queries.generic_instance(id)).is_some_and(|whole| queries.held[whole]),
            );
        }
        // Two requirements and a length for each of `down(0)` to `down(64)`.
        assert!(checked.len() >= 3 * 65, "{}", checked.len());
        assert!(checked.iter().all(|&count| count == 1), "{checked:?}");
        assert!(of_held >= 3, "{of_held}");
    }

    /// What a requirement writes is no part of what an instance reports of
    /// the types written in its function: the signature that checks the
    /// requirement reports it (ADR 0149).
    #[test]
    fn an_instance_reports_nothing_of_what_a_requirement_writes() {
        let source = "fn f(comptime n: usize) where size_of([u8; n + 1]) > 0 {
    let a: [u16; n + 2] = [0; n + 2];
}
fn calls() { f(1); }";
        queried(source, false, |q| {
            let hir = q.hir;
            let (index, f) = (hir.fns().enumerate())
                .find(|(_, (_, f))| f.name == "f")
                .map(|(index, (_, f))| (FnId(index as u32), f))
                .expect("the function is there");
            let requirement = hir.fn_(f.requirements[0].body).span;
            let reached: Vec<(bool, bool)> = (hir.array_types.iter())
                .filter(|(span, _)| span.file == f.span.file && f.span.lo <= span.lo)
                .filter(|(span, _)| span.hi <= f.span.hi)
                .map(|&(span, _)| {
                    (
                        q.reaches(span, ReportScope::Within(index)),
                        q.reaches(span, ReportScope::InSignature(requirement)),
                    )
                })
                .collect();
            // The array of the requirement, then that of the body.
            assert_eq!(reached, [(false, true), (true, false)]);
        });
    }

    /// The queries that read a signature, `fn_param` and `fn_return`, make
    /// one signature for a function of a made type and the arguments of the
    /// type, however often they ask, and the others make none; neither makes
    /// an instance of the function. A signature counts to the limit, and past
    /// it the query fails with nothing but the limit reported (ADR 0146,
    /// 0148). The instances made are those of `R`, the maker.
    #[test]
    fn the_limit_on_signatures_counts_those_that_queries_make() {
        let program = |lists: usize| {
            let asked: String = (0..lists)
                .map(|n| {
                    format!(
                        "const A{n}: bool = fn_param(R({n}), f, 0) == u8
    && fn_return(R({n}), f) == ();
const B{n}: bool = has_fn(R({n}), g) && !is_generic_fn(R({n}), g) && fn_params(R({n}), g) == 0;
"
                    )
                })
                .collect();
            format!(
                "fn R(comptime n: usize) -> type {{ struct {{ pub fn f(x: u8) {{}} pub fn g() {{}} }} }}
{asked}"
            )
        };
        // The signature of the parameter of `R`, which only a call of `R`
        // makes, and one for each type of `f`.
        let (queries, found) = limited(&program(4), 5);
        assert_eq!(found, []);
        assert_eq!((queries.signatures.len(), queries.made), (5, 4));

        let (queries, found) = limited(&program(5), 5);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].0, "ty::too-many-instances");
        assert_eq!(queries.signatures.len(), 5);
    }

    /// A body of a type that a query computes is an instance of its own,
    /// whose code is the signature's, apart from the one that the instance of
    /// the function computes with the same arguments, whatever is asked
    /// first, and a query makes no instance of the function (ADR 0148).
    #[test]
    fn a_query_computes_a_type_apart_from_the_instance() {
        let source: &'static str = Box::leak(
            format!(
                "fn R(comptime n: usize) -> type {{
    struct {{ pub fn f(x: [u8; n * 2]) {{}} }}
}}
const ASKED: bool = fn_param(R(1), f, 0) == [u8; 2];
const ALONE: bool = fn_param(R(2), f, 0) == [u8; 4];
fn calls() {{ R(1)::f([0; 2]); }}
{ENTRY}"
            )
            .into_boxed_str(),
        );
        let hir = crate::driver::hir_of(source).expect("the program is well formed");
        let mut queries = Queries::new(&hir, DEFAULT);
        queries.check_all();
        assert_eq!(queries.diags.len(), 0);
        let (f, _) = (hir.fns())
            .find(|(_, f)| f.name == "f" && f.made_type().is_some())
            .expect("the function of the made type");
        // `f` has the one instance that its call makes.
        assert_eq!(queries.generic_instances_of(f).len(), 1);
        // The lengths: of the signature of each type asked about, and of the
        // instance.
        let mut lengths: Vec<(String, bool, bool)> = (0..queries.fn_instances.len())
            .map(|index| InstanceId(index as u32))
            .filter(|&id| {
                let body = hir.fn_(queries.instance_fn(id));
                body.generic_of == Some(f) && body.comptime == Some(Comptime::Value)
            })
            .map(|id| {
                let instance = queries.instance_def(id);
                let node = queries
                    .chain_node(id)
                    .expect("a part of a generic function");
                (
                    format!("{:?}", instance.args),
                    instance.queried,
                    matches!(node, Node::Signature(_)),
                )
            })
            .collect();
        lengths.sort();
        let expected = [
            ("[Int(1)]", false, false),
            ("[Int(1)]", true, true),
            ("[Int(2)]", true, true),
        ];
        let expected: Vec<(String, bool, bool)> = (expected.iter())
            .map(|&(args, queried, signature)| (args.to_owned(), queried, signature))
            .collect();
        assert_eq!(lengths, expected);
    }

    /// What a query computes is a part of a signature, which is never held,
    /// even when the instance with its arguments is: the loop over instances
    /// checks it once (ADR 0142, 0148). `down(63)` is 64 deep, so the
    /// instance of `f` that it calls is held for good; the query, after the
    /// call, computes its type once that instance exists.
    #[test]
    fn what_a_query_computes_for_a_held_instance_is_not_held() {
        let source: &'static str = Box::leak(
            format!(
                "fn R(comptime n: usize) -> type {{
    struct {{ pub fn f(x: [u8; n * 2]) {{}} }}
}}
const ONE: type = R(1);
fn down(comptime n: usize) {{
    if comptime n < 63 {{
        down(n + 1);
    }} else {{
        ONE::f([0; 2]);
        comptime {{ assert(fn_param(ONE, f, 0) == [u8; 2]); }};
    }}
}}
fn start() {{ down(0); }}
{ENTRY}"
            )
            .into_boxed_str(),
        );
        let hir = crate::driver::hir_of(source).expect("the program is well formed");
        let mut queries = Queries::new(&hir, DEFAULT);
        queries.check_all();
        let found: Vec<&str> = (std::mem::take(&mut queries.diags).into_vec().iter())
            .map(|diag| diag.code)
            .collect();
        assert_eq!(found, ["ty::instantiation-depth"]);
        let (mut checked, mut of_held) = (Vec::new(), 0);
        for index in 0..queries.fn_instances.len() {
            let id = InstanceId(index as u32);
            if !queries.instance_def(id).queried {
                continue;
            }
            checked.push(queries.loop_checks.iter().filter(|&&c| c == id).count());
            of_held += usize::from(
                (queries.generic_instance(id)).is_some_and(|whole| queries.held[whole]),
            );
        }
        assert_eq!((checked, of_held), (vec![1], 1));
    }

    /// A function of one `comptime` parameter has one signature, however many
    /// its instances (ADR 0146).
    #[test]
    fn many_instances_of_one_comptime_parameter_make_one_signature() {
        let calls: String = (0..50).map(|n| format!("g({n}); ")).collect();
        let source = format!("fn g(comptime n: usize) {{}}\nfn calls() {{ {calls}}}");
        let (queries, found) = limited(&source, 1);
        assert_eq!(found, []);
        assert_eq!((queries.signatures.len(), queries.made), (1, 50));
    }

    /// With the real limits, as many instances as a program may make, of a
    /// function of two `comptime` parameters that all differ in the first,
    /// are accepted: signatures have a limit of their own (ADR 0146).
    #[test]
    fn signatures_are_counted_apart_from_instances() {
        queried(&pairs(MAX_INSTANCES, ""), false, |q| {
            assert_eq!(q.signatures.len(), MAX_INSTANCES + 1);
            assert_eq!(q.made, MAX_INSTANCES);
        });
    }

    /// Of the two limits, the first one reached is reported, alone. After the
    /// limit on instances no signature is made, so the call that would pass
    /// the limit on signatures says nothing (ADR 0146).
    #[test]
    fn after_the_limit_on_instances_no_signature_is_made() {
        // The signatures of every call that makes an instance and of the one
        // that is refused: the next call's would be one more than the limit.
        let limit = MAX_INSTANCES + 2;
        let (queries, found) = limited(&pairs(MAX_INSTANCES + 2, ""), limit);
        let instances = format!(
            "the program makes more than {MAX_INSTANCES} instances of generic functions; \
             `f` has the most, {MAX_INSTANCES}"
        );
        assert_eq!(found, [("ty::too-many-instances", instances)]);
        assert_eq!(queries.signatures.len(), limit);
    }

    /// A signature that is not made has no type computed, so its argument is
    /// checked against `{error}` and not evaluated, and nothing but the limit
    /// is reported (ADR 0146). One more in the limit and the same call
    /// computes the type, here `Checked(2)`, and evaluates the argument.
    #[test]
    fn a_signature_past_the_limit_computes_no_type() {
        const SOURCE: &str = "fn Checked(comptime n: usize) -> type { u8 }
fn f(comptime n: usize, comptime x: Checked(n)) {}
fn calls() {
    f(0, 0);
    f(1, 0);
    f(2, { assert(false); 0 });
    f(0, 1);
}";
        let computed = |q: &Queries<'_>| {
            (0..q.fn_instances.len())
                .any(|index| q.instance_symbol(InstanceId(index as u32)) == "Checked(2)")
        };
        let (queries, found) = limited(SOURCE, 4);
        assert_eq!(found, [too_many_signatures(4, "f", 3)]);
        assert!(!computed(&queries));

        let (queries, found) = limited(SOURCE, 5);
        let codes: Vec<&str> = found.iter().map(|&(code, _)| code).collect();
        assert_eq!(codes, ["eval::assertion-failed"]);
        assert!(computed(&queries));
    }

    /// The report names the function with the most signatures, whichever call
    /// reaches the limit, and the first in the program if several have as many
    /// (ADR 0146).
    #[test]
    fn the_limit_on_signatures_names_the_function_with_the_most() {
        let calling = |calls: &str| {
            format!(
                "fn first(comptime a: usize, comptime b: usize) {{}}
fn second(comptime a: usize, comptime b: usize) {{}}
fn calls() {{ {calls} }}"
            )
        };
        // Two each, and the one refused is the third of `second`.
        let source = calling("second(0, 0); first(0, 0); second(1, 0);");
        assert_eq!(limited(&source, 4).1, [too_many_signatures(4, "first", 2)]);
        // The one with the most is neither the first nor the one refused.
        let source = calling("second(0, 0); second(1, 0); first(0, 0);");
        assert_eq!(limited(&source, 3).1, [too_many_signatures(3, "second", 3)]);
    }

    /// A tree of failing signatures that the limit ends has the same verdict,
    /// and here the same messages, with its items in two orders (ADR 0146):
    /// the error of a leaf, which is reached first, and the limit. The orders
    /// enter the tree at its root first and at a node inside it first.
    #[test]
    fn the_order_of_items_changes_no_verdict_at_the_limit_on_signatures() {
        let mut items = [
            "fn Both(comptime A: type, comptime B: type) -> type { u8 }",
            "fn F(
    comptime N: u64,
    comptime x: Both(
        if comptime N >> 5 != 0 { [u8; 1 / 0] } else { F(2 * N, 0) },
        if comptime N >> 5 != 0 { u8 } else { F(2 * N + 1, 0) },
    ),
) -> type { u8 }",
            "const FROM_ROOT: type = F(1, 0);",
            "const FROM_INSIDE: type = F(7, 0);",
        ];
        let verdict = |items: &[&str]| limited(&items.join("\n"), 20).1;
        let forwards = verdict(&items);
        items.reverse();
        let backwards = verdict(&items);
        let division = ("ty::division-by-zero", "division by zero".to_owned());
        // `Both` has the one signature of its first parameter: each of its
        // first arguments fails.
        assert_eq!(forwards, [division, too_many_signatures(20, "F", 19)]);
        assert_eq!(forwards, backwards);
    }

    /// `number_of` numbers a type written out in full with no limit on its
    /// size, so a number's size can be as large as `u32` holds (a field's type
    /// of a few million names, written in a large source). The sizes that
    /// `make_type` and `make_made` add up saturate, so that a type made of
    /// such numbers is `TooLarge`, and no sum overflows (ADR 0133).
    #[test]
    fn the_size_of_a_type_made_of_numbers_that_are_past_the_limit_saturates() {
        let source = "fn M(comptime A: type, comptime B: type) -> type { struct { a: A, b: B } }
const Z: usize = size_of(M(u8, u8));";
        queried(source, false, |q| {
            let byte = hir::Ty::Int(hir::IntTy::U8);
            let huge = q.type_value(hir::Ty::array(byte, 12345), 1, u32::MAX);
            let leaf = q.type_value(byte, 0, 1);
            let ptr = mir::TypeForm::Ptr {
                mutable: false,
                volatile: false,
            };
            assert_eq!(
                q.make_type(ptr, &[huge]),
                Err(ty::MadeTypeFailure::TooLarge)
            );
            assert_eq!(
                q.make_type(mir::TypeForm::Result, &[huge, huge]),
                Err(ty::MadeTypeFailure::TooLarge)
            );
            // The instance `M(u8, u8)` is made again with arguments whose sizes
            // add up past `u32`.
            let instance = (0..q.fn_instances.len())
                .map(|index| InstanceId(index as u32))
                .find(|&id| {
                    let def = q.instance_def(id);
                    q.hir.fn_(def.fn_id).name == "M" && def.args.len() == 2
                })
                .expect("the instance is there");
            let mut args = q.instance_def(instance).args.clone();
            args[0] = InstanceArg::Type(huge);
            args[1] = InstanceArg::Type(huge);
            let again = q.intern_instance(Instance {
                queried: false,
                fn_id: q.instance_fn(instance),
                args,
            });
            assert_eq!(
                q.make_made(hir::MadeTypeId(0), again),
                Err(ty::MadeTypeFailure::TooLarge)
            );
            // A leaf is still a leaf.
            assert_eq!(q.type_sizes[leaf as usize], 1);
        });
    }
}
