//! The limit on the nesting of compile-time evaluations (ADR 0141,
//! "Conformance tests", "order"): programs generated in Rust, each a chain of
//! items that need the next, written first to last, last to first and
//! shuffled with a fixed seed. Whether a program is accepted depends on the
//! height of its chain alone, never on the order of its items, and the
//! verdict and the report are the same at `--emit=typeck` and at `--emit=mir`.
//! A program that is accepted is also built to LLVM IR (`--emit=llvm-ir`).
//!
//! Signatures (ADR 0136) are not here: a chain of them is a chain of calls,
//! which ADR 0126 stops at depth 64 when it is finite, so the ones past the
//! limit are endless (`tests/ui/typeck_nesting_signatures.ers`).
//!
//! A chain of N items where each counts 1 has height N; where each counts 2,
//! 2N - 1 (the last maker computes nothing but its members). The programs
//! are built so that this is so: the item that asks for the first is not an
//! evaluation (a function that takes the type as a parameter), or is the first
//! item of the chain (a constant at the head of it).

use std::path::Path;

use erebos::driver::{self, OptLevel, Stage};

/// The limit, `MAX_NESTING` in `query`.
const LIMIT: usize = 256;

/// The one report of a program over the limit.
const REPORT: &str = "compile-time evaluations nested more than 256 deep";

/// How the items of a program are written.
#[derive(Clone, Copy, Debug)]
enum Order {
    FirstToLast,
    LastToFirst,
    Shuffled(u64),
}

const ORDERS: [Order; 3] = [
    Order::FirstToLast,
    Order::LastToFirst,
    Order::Shuffled(0x9E37_79B9_7F4A_7C15),
];

/// The items in the order `order` writes them, with the program's end.
fn written(mut items: Vec<String>, order: Order) -> String {
    match order {
        Order::FirstToLast => {}
        Order::LastToFirst => items.reverse(),
        Order::Shuffled(seed) => {
            // Fisher-Yates over xorshift: the same order on every run.
            let mut state = seed;
            for index in (1..items.len()).rev() {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                items.swap(index, (state % (index as u64 + 1)) as usize);
            }
        }
    }
    let mut text = items.join("\n");
    text.push_str(
        "\n\nentry fn main() -> ! {\n    loop {}\n}\n\npanic fn on_panic() -> ! {\n    loop {}\n}\n",
    );
    text
}

fn compile(text: &str, stage: Stage) -> Result<String, String> {
    let path = Path::new("nesting.ers");
    driver::dump(
        path,
        text,
        stage,
        driver::DEFAULT_TARGET,
        OptLevel::None,
        false,
    )
}

/// Compiles the program that `items` make, in every order and to the typeck
/// and MIR stages: accepted, or rejected with the report of the limit and
/// nothing else, and the same report at both stages.
fn verdict(what: &str, items: &[String], accepted: bool) {
    for order in ORDERS {
        let text = written(items.to_vec(), order);
        let typeck = compile(&text, Stage::Typeck);
        let mir = compile(&text, Stage::Mir);
        match (accepted, typeck, mir) {
            (true, Ok(_), Ok(_)) => {
                // An accepted program is built too: code is generated for the
                // chain, which is what the e2e program of ADR 0141 runs.
                if let Err(error) = compile(&text, Stage::LlvmIr) {
                    panic!(
                        "{what}, {order:?}: accepted, but not built:
{error}"
                    );
                }
            }
            (false, Err(typeck), Err(mir)) => {
                let reports = typeck.matches("×").count();
                assert!(reports > 0, "{what}, {order:?}: no report");
                assert_eq!(
                    typeck.matches(REPORT).count(),
                    reports,
                    "{what}, {order:?}: more than the report of the limit:\n{typeck}"
                );
                assert_eq!(typeck, mir, "{what}, {order:?}: the stages differ");
            }
            (accepted, typeck, mir) => panic!(
                "{what}, {order:?}: expected {}, got typeck {:?}, mir {:?}",
                if accepted { "accepted" } else { "rejected" },
                typeck.map(|_| ()),
                mir.map(|_| ())
            ),
        }
    }
}

/// `build(n)` is accepted at `fits` and rejected at `over`.
fn at_the_limit(what: &str, build: impl Fn(usize) -> Vec<String>, fits: usize, over: usize) {
    verdict(&format!("{what} {fits}"), &build(fits), true);
    verdict(&format!("{what} {over}"), &build(over), false);
}

/// `at_the_limit` for a chain of N items that each count 1.
fn chain_at_the_limit(what: &str, build: impl Fn(usize) -> Vec<String>) {
    at_the_limit(what, build, LIMIT, LIMIT + 1);
}

/// `chain_at_the_limit`, and a chain of 1000 items.
fn long_chain_at_the_limit(what: &str, build: impl Fn(usize) -> Vec<String>) {
    verdict(&format!("{what} 1000"), &build(1000), false);
    chain_at_the_limit(what, build);
}

/// Items `first` to `last`, each made from its number.
fn items(first: usize, last: usize, item: impl Fn(usize) -> String) -> Vec<String> {
    (first..=last).map(item).collect()
}

// Chains where each item is an evaluation of its own.

/// `const K1: usize = K2 + 0;` and so on.
fn constants(n: usize) -> Vec<String> {
    items(1, n, |i| match i == n {
        true => format!("const K{i}: usize = 1;"),
        false => format!("const K{i}: usize = K{} + 0;", i + 1),
    })
}

#[test]
fn constants_are_limited_by_their_chain() {
    long_chain_at_the_limit("constants", constants);
}

/// A constant that needs the next through a function: n constants.
fn constants_through_functions(n: usize) -> Vec<String> {
    let mut found = items(1, n, |i| match i == n {
        true => format!("const K{i}: usize = 1;"),
        false => format!("const K{i}: usize = g{i}();"),
    });
    found.extend(items(1, n - 1, |i| {
        format!("fn g{i}() -> usize {{ K{} }}", i + 1)
    }));
    found
}

#[test]
fn constants_through_functions_are_limited_by_their_chain() {
    long_chain_at_the_limit("constants through functions", constants_through_functions);
}

/// A static that reads the next.
fn statics(n: usize) -> Vec<String> {
    items(1, n, |i| match i == n {
        true => format!("static S{i}: usize = 1;"),
        false => format!("static S{i}: usize = S{};", i + 1),
    })
}

#[test]
fn statics_are_limited_by_their_chain() {
    long_chain_at_the_limit("statics", statics);
}

/// A constant, then the `comptime` expressions of n - 1 functions that each
/// call the next, which is the one `Top` calls.
fn comptime_expressions(n: usize) -> Vec<String> {
    let mut found = items(1, n, |i| match i == n {
        true => format!("fn f{i}() -> usize {{ 1 }}"),
        false => format!("fn f{i}() -> usize {{ comptime f{}() }}", i + 1),
    });
    found.push("const Top: usize = f1();".to_owned());
    found
}

#[test]
fn comptime_expressions_are_limited_by_their_chain() {
    long_chain_at_the_limit("comptime expressions", comptime_expressions);
}

/// The argument of a `comptime` parameter, in each function but the last.
fn arguments(n: usize) -> Vec<String> {
    let mut found = items(1, n, |i| match i == n {
        true => format!("fn f{i}() -> usize {{ 1 }}"),
        false => format!("fn f{i}() -> usize {{ id(f{}()) }}", i + 1),
    });
    found.push("fn id(comptime N: usize) -> usize { N }".to_owned());
    found.push("const Top: usize = f1();".to_owned());
    found
}

#[test]
fn arguments_are_limited_by_their_chain() {
    long_chain_at_the_limit("arguments", arguments);
}

/// An array length in each function but the last.
fn lengths(n: usize) -> Vec<String> {
    let mut found = items(1, n, |i| match i == n {
        true => format!("fn f{i}() -> usize {{ 1 }}"),
        false => format!("fn f{i}() -> usize {{ size_of([u8; f{}()]) }}", i + 1),
    });
    found.push("const Top: usize = f1();".to_owned());
    found
}

#[test]
fn lengths_are_limited_by_their_chain() {
    long_chain_at_the_limit("lengths", lengths);
}

/// A type computed in each type function but the last.
fn computed_types(n: usize) -> Vec<String> {
    let mut found = items(1, n, |i| match i == n {
        true => format!("fn T{i}() -> type {{ u8 }}"),
        false => format!("fn T{i}() -> type {{ let x: T{}() = 0; u8 }}", i + 1),
    });
    found.push("const Top: type = T1();".to_owned());
    found
}

#[test]
fn computed_types_are_limited_by_their_chain() {
    long_chain_at_the_limit("computed types", computed_types);
}

// Chains of made types.

/// The function that asks for the type of `M1`, and so for its members and
/// those that they need: not an evaluation.
const ASKS: &str = "fn asks(x: *const M1()) {}";

/// A chain of n makers where `field(i)` is what `Mi` holds of `M{i+1}`, and
/// the last holds `u8`.
fn makers(n: usize, wrap: impl Fn(&str) -> String) -> Vec<String> {
    let mut found = items(1, n, |i| match i == n {
        true => format!("fn M{i}() -> type {{ struct {{ x: u8 }} }}"),
        false => format!("fn M{i}() -> type {{ {} }}", wrap(&format!("M{}()", i + 1))),
    });
    found.push(ASKS.to_owned());
    found
}

/// A maker with a field that holds the next type behind a pointer.
fn by_pointer(n: usize) -> Vec<String> {
    makers(n, |next| format!("struct {{ x: *const {next} }}"))
}

/// A maker with a field that holds the next type by value.
fn by_value(n: usize) -> Vec<String> {
    makers(n, |next| format!("struct {{ x: {next} }}"))
}

/// Chains of makers, where each counts 1, are limited at 256.
#[test]
fn makers_by_pointer_and_by_value_are_limited_by_their_chain() {
    chain_at_the_limit("makers by pointer", by_pointer);
    chain_at_the_limit("makers by value", by_value);
}

/// What a maker is made of, given the type that the next one makes.
type Wrap = fn(&str) -> String;

/// A maker with a length, an `#[align(N)]`, a variant's value or a condition
/// of `#[copy]` that needs the next type's members counts 2: a chain of 128 is
/// 255 high, one of 129 is 257.
#[test]
fn makers_that_need_the_next_members_count_two() {
    let cases: [(&str, Wrap); 4] = [
        ("lengths", |next| {
            format!("struct {{ x: [u8; size_of({next})] }}")
        }),
        ("alignments", |next| {
            format!("#[align(size_of({next}))] struct {{ x: u8 }}")
        }),
        ("variants", |next| {
            format!("enum: u8 {{ A = size_of({next}) as u8 }}")
        }),
        ("copy conditions", |next| {
            format!("#[copy(size_of({next}) == 1)] struct {{ x: u8 }}")
        }),
    ];
    for (what, wrap) in cases {
        at_the_limit(
            &format!("makers with {what}"),
            |n| makers(n, wrap),
            LIMIT / 2,
            LIMIT / 2 + 1,
        );
    }
}

/// A ring of n makers, each holding a pointer to the next and the last to the
/// first: a group that counts one a type, and one for the types written in the
/// fields, so its height is n + 1.
fn ring(n: usize) -> Vec<String> {
    let mut found = items(1, n, |i| {
        format!(
            "fn M{i}() -> type {{ struct {{ x: *const M{}() }} }}",
            i % n + 1
        )
    });
    found.push(ASKS.to_owned());
    found
}

#[test]
fn a_ring_of_made_types_counts_one_a_type() {
    verdict("ring of 2", &ring(2), true);
    verdict("ring of 100", &ring(100), true);
    at_the_limit("ring", ring, LIMIT - 1, LIMIT);
}

/// A hub that points to k types that point back: it nests 2 deep and counts
/// k + 2.
fn hub(k: usize) -> Vec<String> {
    let fields: Vec<String> = (1..=k).map(|i| format!("a{i}: *const A{i}()")).collect();
    let mut found = vec![format!(
        "fn Hub() -> type {{ struct {{ {} }} }}",
        fields.join(", ")
    )];
    found.extend(items(1, k, |i| {
        format!("fn A{i}() -> type {{ struct {{ back: *const Hub() }} }}")
    }));
    found.push("fn asks(x: *const Hub()) {}".to_owned());
    found
}

#[test]
fn a_hub_counts_every_type_that_reaches_it() {
    at_the_limit("hub", hub, LIMIT - 2, LIMIT - 1);
}

/// A chain of c makers by pointer that ends in a ring of r: c + r + 1 high.
fn chain_into_a_ring(c: usize, r: usize) -> Vec<String> {
    let mut found = items(1, c, |i| {
        format!(
            "fn M{i}() -> type {{ struct {{ x: *const M{}() }} }}",
            i + 1
        )
    });
    found.extend(items(c + 1, c + r, |i| {
        let next = if i == c + r { c + 1 } else { i + 1 };
        format!("fn M{i}() -> type {{ struct {{ x: *const M{next}() }} }}")
    }));
    found.push(ASKS.to_owned());
    found
}

#[test]
fn a_ring_at_the_end_of_a_chain_adds_to_it() {
    verdict("100 and a ring of 100", &chain_into_a_ring(100, 100), true);
    verdict("253 and a ring of 2", &chain_into_a_ring(253, 2), true);
    verdict("254 and a ring of 2", &chain_into_a_ring(254, 2), false);
}

/// A ring of n statics that point to each other by address needs no value of
/// the others.
fn static_ring(n: usize) -> Vec<String> {
    let mut found = items(1, n, |i| {
        format!(
            "static S{i}: Node = Node {{ next: &raw const S{}, value: {i} }};",
            i % n + 1
        )
    });
    found.push("struct Node { next: *const Node, value: u32 }".to_owned());
    found
}

#[test]
fn a_ring_of_statics_by_address_is_accepted() {
    verdict("ring of 300 statics", &static_ring(300), true);
}

// Holding an instance only delays (ADR 0142, "Conformance tests", "order").

/// The chain of `n` generic makers, each with a field of the next type, that
/// `by` writes, and a constant that makes the first: through the instances of
/// the makers it is `n` deep, past ADR 0126's 64 when `n` is 70. With `mid`, a
/// constant that makes the middle one too, whose path to the end is shorter.
fn generic_makers(n: usize, mid: bool, by: impl Fn(&str) -> String) -> Vec<String> {
    let mut found = items(1, n, |i| match i == n {
        true => format!("fn M{i}(comptime T: type) -> type {{ struct {{ v: T }} }}"),
        false => format!(
            "fn M{i}(comptime T: type) -> type {{ struct {{ {}, v: T }} }}",
            by(&format!("M{}(T)", i + 1))
        ),
    });
    found.push("const Far: usize = size_of(M1(u8));".to_owned());
    if mid {
        found.push(format!("const Mid: usize = size_of(M{}(u8));", n / 2));
    }
    found
}

/// What a maker holds of the next one, from the next one's name.
type Field = fn(&str) -> String;

/// A field that holds the next type behind a pointer, by value, and as the
/// length of an array (two evaluations a maker).
const FIELDS: [(&str, Field); 3] = [
    ("pointer", |next| format!("next: *const {next}")),
    ("value", |next| format!("next: {next}")),
    ("length", |next| format!("bytes: [u8; size_of({next})]")),
];

/// The structs and enums of a dump, sorted, with their members and layouts:
/// what the types are, whatever the order of the items or the numbers the
/// dump gives to the expressions.
fn sorted_types(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = (text.lines())
        .filter(|line| line.starts_with("struct ") || line.starts_with("enum "))
        .collect();
    lines.sort();
    lines
}

/// The lines of a report that do not depend on where the items are written,
/// sorted: each diagnostic's code, message and help, and the instances of the
/// notes.
fn what_is_reported(text: &str) -> Vec<String> {
    let mut found: Vec<String> = (text.lines())
        .filter(|line| {
            line.starts_with("ty::")
                || line.starts_with("eval::")
                || line.contains('×')
                || line.trim_start().starts_with("help:")
                || line.starts_with("  in `")
        })
        .map(|line| {
            line.find("called at ")
                .map_or(line, |at| &line[..at])
                .to_owned()
        })
        .collect();
    found.sort();
    found
}

#[test]
fn a_chain_past_the_depth_that_a_shorter_path_reaches_is_accepted_in_any_order() {
    for (kind, by) in FIELDS {
        let mut dumps: Vec<(Stage, Vec<String>)> = Vec::new();
        for order in ORDERS {
            for swap in [false, true] {
                let mut chain = generic_makers(70, true, by);
                if swap {
                    // `Mid` before `Far`.
                    let at = chain.len();
                    chain.swap(at - 1, at - 2);
                }
                let text = written(chain, order);
                for stage in [Stage::Typeck, Stage::Mir] {
                    let dump = compile(&text, stage)
                        .unwrap_or_else(|e| panic!("{kind}, {order:?}, swap {swap}: {e}"));
                    // No field of a type that was held when it was asked for
                    // is left a failed value.
                    assert!(!dump.contains("{error}"), "{kind}, {order:?}:\n{dump}");
                    assert!(dump.contains("struct M70(u8) "), "{kind}, {order:?}");
                    if stage == Stage::Typeck && kind == "pointer" {
                        assert!(
                            dump.contains(
                                "struct M69(u8) { next: *const M70(u8) at 0, v: u8 at 4 }"
                            ),
                            "{order:?}:\n{dump}"
                        );
                    }
                    let lines: Vec<String> =
                        sorted_types(&dump).into_iter().map(str::to_owned).collect();
                    match dumps.iter().find(|(s, _)| *s == stage) {
                        Some((_, first)) => {
                            assert_eq!(first, &lines, "{kind}, {order:?}, swap {swap}")
                        }
                        None => dumps.push((stage, lines)),
                    }
                }
            }
        }
    }
}

#[test]
fn a_chain_past_the_depth_that_no_shorter_path_reaches_is_rejected_in_any_order() {
    for (kind, by) in FIELDS {
        let mut first: Option<Vec<String>> = None;
        for order in ORDERS {
            let text = written(generic_makers(70, false, by), order);
            let typeck = compile(&text, Stage::Typeck).expect_err(kind);
            let mir = compile(&text, Stage::Mir).expect_err(kind);
            // One report, at the first instance past the depth: not the
            // ones made past it, not the limit of the nesting, not the limit
            // of the instances.
            assert_eq!(
                typeck.matches("instances deep").count(),
                1,
                "{kind}:\n{typeck}"
            );
            assert_eq!(typeck.matches("×").count(), 1, "{kind}:\n{typeck}");
            assert!(
                typeck.contains("`M65(u8)` is more than 64"),
                "{kind}:\n{typeck}"
            );
            assert_eq!(what_is_reported(&typeck), what_is_reported(&mir));
            let reported = what_is_reported(&typeck);
            match &first {
                Some(first) => assert_eq!(first, &reported, "{kind}, {order:?}"),
                None => first = Some(reported),
            }
        }
    }
}
