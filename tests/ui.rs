//! Snapshot tests over `tests/ui/*.ers` and `tests/ui/*/main.ers`.
//!
//! Each file is compiled up to a stage and the stage's dump (or the rendered
//! diagnostics) is snapshotted. Header comments on the first lines pick the
//! stage (`// emit: <stage>`; otherwise `llvm-ir` is used) and, with
//! `// opt: both`, also snapshot the stage with optimizations (`-O`). The
//! header `// target: <name>` picks the target (default: riscv32); an unknown
//! name fails the test (ADR 0073).
//!
//! A directory with a `main.ers` is a program of several files: `main.ers`
//! is its root file, holding the headers, and the files of its modules sit
//! beside it and below (ADR 0049). It is snapshotted under the directory's
//! name.

use std::fs;
use std::path::Path;

use erebos::driver::{self, OptLevel, Stage};

#[test]
fn ui() {
    insta::glob!("ui/*.ers", |path| {
        let output = compile(path);
        insta::assert_snapshot!(output);
    });
    insta::glob!("ui/*/main.ers", |path| {
        let dir = path.parent().unwrap().file_name().unwrap();
        let mut settings = insta::Settings::clone_current();
        settings.set_snapshot_suffix(dir.to_string_lossy());
        let output = compile(path);
        settings.bind(|| insta::assert_snapshot!(output));
    });
}

/// The programs of `tests/ui/slow/`, which take long to compile, snapshotted
/// as the others are, in a test of its own so that it runs beside `ui`. Only
/// this test compiles them: whatever else reads `tests/ui` takes the files
/// directly in it and the `main.ers` of its directories, and `slow/` has
/// none.
#[test]
fn ui_slow() {
    insta::glob!("ui/slow/*.ers", |path| {
        // The suffix is set here since `glob!` gives none while one file
        // matches, and a second file would then rename the first's snapshot.
        let file = path.file_name().unwrap();
        let mut settings = insta::Settings::clone_current();
        settings.set_snapshot_suffix(file.to_string_lossy());
        let output = compile(path);
        settings.bind(|| insta::assert_snapshot!(output));
    });
}

/// The dumps or diagnostics of the program whose root file is `path`, at
/// the stage and levels its headers ask for.
fn compile(path: &Path) -> String {
    let text = fs::read_to_string(path).unwrap().replace("\r\n", "\n");
    let headers: Vec<&str> = text
        .lines()
        .take_while(|line| line.starts_with("//"))
        .collect();
    let stage = headers
        .iter()
        .find_map(|line| line.strip_prefix("// emit:"))
        .map(|name| name.trim().parse::<Stage>().unwrap())
        .unwrap_or(Stage::LlvmIr);
    let levels: &[OptLevel] = if headers.contains(&"// opt: both") {
        &[OptLevel::None, OptLevel::Speed]
    } else {
        &[OptLevel::None]
    };

    let target = headers
        .iter()
        .find_map(|line| line.strip_prefix("// target:"))
        .map_or(Ok(driver::DEFAULT_TARGET), |name| {
            driver::target_by_name(name.trim())
        })
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));

    let mut output = String::new();
    for &opt in levels {
        let flag = if opt == OptLevel::Speed { " -O" } else { "" };
        output += &match driver::dump(path, &text, stage, target, opt, false) {
            Ok(dump) => format!("--- {stage}{flag} ---\n{dump}"),
            Err(diags) => format!("--- errors{flag} ---\n{diags}"),
        };
    }
    output
}

/// Moving items changes no verdict and no output (ADR 0126): the programs
/// `typeck_generic_order_a.ers` and `typeck_generic_order_b.ers` hold the same
/// items in two orders, with a constant that makes an instance written before
/// and after the function that makes it at run time. What their instances
/// report is the same, in the same order, but for the file name and the lines
/// and columns of the calls in the notes.
#[test]
fn the_order_of_items_changes_no_diagnostic_of_an_instance() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui");
    let read = |name: &str| {
        let output = compile(&dir.join(format!("typeck_generic_order_{name}.ers")));
        output
            .replace(
                &format!("typeck_generic_order_{name}"),
                "typeck_generic_order",
            )
            .lines()
            .map(|line| line.find("called at ").map_or(line, |at| &line[..at]))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let (a, b) = (read("a"), read("b"));
    assert!(a.contains("--- errors ---"), "{a}");
    assert!(a.matches("in `shared(1)`").count() == 1, "{a}");
    assert_eq!(a, b);
}

/// Moving items changes nothing of what `compile_error` rejects (ADR 0144):
/// `typeck_compile_error_order_a.ers` and `_b.ers` hold the same items, with a
/// constant that makes a rejected instance written before and after the
/// function that makes it at run time. Each instance has its diagnostic, and
/// they are the same, in the same order, but for the file name and the lines
/// and columns of the calls in the notes.
#[test]
fn the_order_of_items_changes_nothing_compile_error_rejects() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui");
    let read = |name: &str| {
        let output = compile(&dir.join(format!("typeck_compile_error_order_{name}.ers")));
        output
            .replace(
                &format!("typeck_compile_error_order_{name}"),
                "typeck_compile_error_order",
            )
            .lines()
            .map(|line| line.find("called at ").map_or(line, |at| &line[..at]))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let (a, b) = (read("a"), read("b"));
    assert_eq!(a.matches("ty::compile-error").count(), 2, "{a}");
    for instance in ["`size(8)`: too large", "`size(16)`: too large"] {
        assert_eq!(a.matches(instance).count(), 1, "{a}");
    }
    assert_eq!(a, b);
}

/// Moving items changes no verdict of a rejected tree of signatures (ADR
/// 0146): `typeck_signature_tree_order_a.ers` and `_b.ers` hold the same
/// items in two orders, so that one enters the tree at its root first and the
/// other at a node inside it. The verdict is the code and the message of each
/// diagnostic; the chains are of the first call in the program, which is not
/// the same one. The unit tests of `query` do the same at the limit.
#[test]
fn the_order_of_items_changes_no_verdict_of_a_rejected_tree_of_signatures() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui");
    let verdict = |name: &str| {
        let output = compile(&dir.join(format!("typeck_signature_tree_order_{name}.ers")));
        (output.lines())
            .filter(|line| line.starts_with("ty::") || line.starts_with("  × "))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let (a, b) = (verdict("a"), verdict("b"));
    assert_eq!(a, ["ty::division-by-zero", "  × division by zero"]);
    assert_eq!(a, b);
}

/// Moving items changes nothing of what requirements reject (ADR 0149):
/// `typeck_requirement_order_a.ers` and `_b.ers` hold the same items, with the
/// two bodies that call the rejected instances in the two orders, so that the
/// verdicts are asked for in either. Each rejected call has its report and
/// each failure is told once: the same diagnostics, with the same messages,
/// labels, places of requirements and names in the chains. The array of linear
/// elements that two requirements write is told at the same place in both.
/// What differs is where the calls are.
#[test]
fn the_order_of_items_changes_nothing_a_requirement_rejects() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui");
    let read = |name: &str| {
        let output = compile(&dir.join(format!("typeck_requirement_order_{name}.ers"))).replace(
            &format!("typeck_requirement_order_{name}"),
            "typeck_requirement_order",
        );
        let mut found: Vec<String> = Vec::new();
        for line in output.lines() {
            if line.starts_with("ty::") {
                found.push(line.to_owned());
                continue;
            }
            let linear = found
                .last()
                .is_some_and(|d| d.starts_with("ty::linear-array"));
            // The message, the place of the requirement, and, for the linear
            // array, the place it is told at.
            let whole = line.contains('×')
                || line.starts_with("  required at ")
                || (linear && line.contains("╭─["));
            let kept = if whole {
                Some(line.trim())
            } else if let Some((_, label)) = line.split_once("╰── ") {
                Some(label)
            } else if line.starts_with("  in `") {
                Some(line.find("called at ").map_or(line, |at| &line[..at]))
            } else {
                None
            };
            if let (Some(kept), Some(last)) = (kept, found.last_mut()) {
                last.push('\n');
                last.push_str(kept);
            }
        }
        found.sort();
        found
    };
    let (a, b) = (read("a"), read("b"));
    let codes: Vec<&str> = a.iter().filter_map(|d| d.lines().next()).collect();
    assert_eq!(
        codes,
        [
            "ty::division-by-zero",
            "ty::linear-array",
            "ty::requirement-not-met",
            "ty::requirement-not-met",
            "ty::requirement-not-met",
        ],
        "{a:#?}"
    );
    assert!(a[1].contains("typeck_requirement_order.ers:16:"), "{a:#?}");
    assert_eq!(a, b);
}

/// Whether a query or a call asks for a type of a made type's function first
/// changes nothing of what is reported of it (ADR 0148, 0126):
/// `typeck_fn_queries_order_a.ers` and `_b.ers` hold the same items, with the
/// function whose queries are evaluated while it is checked before and after
/// the one that calls. What fails is computed by the function's signature and
/// by its instance, and told once, with the chain through whichever of the
/// query and the call is written first; the array of linear elements that two
/// types write is told at the first. Only the file name and the places of the
/// calls in the notes differ.
#[test]
fn the_order_of_a_query_and_a_call_changes_no_diagnostic() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui");
    let whole = |name: &str| {
        compile(&dir.join(format!("typeck_fn_queries_order_{name}.ers"))).replace(
            &format!("typeck_fn_queries_order_{name}"),
            "typeck_fn_queries_order",
        )
    };
    let without_places = |text: &str| {
        (text.lines())
            .map(|line| line.find("called at ").map_or(line, |at| &line[..at]))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let (a, b) = (whole("a"), whole("b"));
    for code in [
        "eval::assertion-failed",
        "ty::division-by-zero",
        "ty::reference-position",
        "ty::linear-array",
    ] {
        assert_eq!(a.matches(code).count(), 1, "{code}:\n{a}");
    }
    assert_eq!(a.matches('×').count(), 4, "{a}");
    for function in ["Boxed(3)::plain", "Holds(2)::first"] {
        assert_eq!(a.matches(&format!("in `{function}`")).count(), 1, "{a}");
    }
    // The query, written first in `a`, and the call, written first in `b`.
    let chain = |column: u32| {
        format!("in `Boxed(3)::plain`, called at typeck_fn_queries_order.ers:43:{column}\n")
    };
    assert!(a.contains(&chain(11)), "{a}");
    assert!(b.contains(&chain(5)), "{b}");
    assert_eq!(without_places(&a), without_places(&b));
}

/// Moving items changes nothing of what the branches of an `if comptime` take
/// (ADR 0143): `typeck_if_comptime_order_a.ers` and `_b.ers` hold the same
/// items, with a constant that makes an instance written before and after the
/// function that makes the one that takes the other branch. What the instance
/// that fails reports is the same, but for the file name and the lines and
/// columns. Without it, each function has the same dump, but for the ids and
/// the places of its expressions, and the same MIR.
#[test]
fn the_order_of_items_changes_nothing_a_branch_at_compile_time_takes() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui");
    let read = |name: &str| {
        fs::read_to_string(dir.join(format!("typeck_if_comptime_order_{name}.ers")))
            .unwrap()
            .replace("\r\n", "\n")
    };
    let (a, b) = (read("a"), read("b"));
    let wrong = "const Wrong: usize = size(32);\n";
    assert!(a.contains(wrong) && b.contains(wrong));
    let run = |text: &str, stage: Stage| {
        let path = Path::new("typeck_if_comptime_order.ers");
        driver::dump(
            path,
            text,
            stage,
            driver::DEFAULT_TARGET,
            OptLevel::None,
            false,
        )
    };
    // The reports without the places they show: the lines of the source are
    // where the file name, the line and column and the margin say.
    let errors = |text: &str| {
        (run(text, Stage::Typeck).unwrap_err().lines())
            .filter(|line| !line.contains(['│', '╭', '╰', '·']))
            .map(|line| line.find("called at ").map_or(line, |at| &line[..at]))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let (found_a, found_b) = (errors(&a), errors(&b));
    assert!(found_a.contains("in `size(32)`"), "{found_a}");
    assert_eq!(found_a.matches("ty::").count(), 1, "{found_a}");
    assert_eq!(found_a, found_b);
    // Each function of a dump, in the order of their texts: its first line
    // and the ones under it.
    let functions = |dump: String| {
        let mut functions: Vec<String> = Vec::new();
        for line in dump.lines().filter(|line| !line.is_empty()) {
            // An expression without its id and its place.
            let line = match line.strip_prefix("    expr ") {
                Some(expr) => (expr.split(' ').skip(1))
                    .filter(|word| !(word.ends_with(':') && word.contains("..")))
                    .collect::<Vec<_>>()
                    .join(" "),
                None => line.to_owned(),
            };
            match functions.last_mut() {
                Some(last) if line == "}" || !line.contains("fn ") => {
                    last.push('\n');
                    last.push_str(&line);
                }
                _ => functions.push(line),
            }
        }
        functions.sort();
        functions
    };
    let (a, b) = (a.replace(wrong, ""), b.replace(wrong, ""));
    for stage in [Stage::Typeck, Stage::Mir] {
        let a = functions(run(&a, stage).unwrap());
        let b = functions(run(&b, stage).unwrap());
        for branch in ["size(2)", "size(8)"] {
            assert!(a.iter().any(|f| f.contains(branch)), "{a:#?}");
        }
        assert_eq!(a, b);
    }
}

/// What a signature reports is the same whichever call reaches it first
/// (ADR 0136): `typeck_comptime_param_order_a.ers` and `_b.ers` call two
/// generic functions that both call `g`, in the two orders. The failure in the
/// type of `g`'s `comptime` parameter is told once, with the chain through the
/// call that comes first in the source, `first(0)`; the output is the same but
/// for the file name and the lines and columns of the calls in the notes.
#[test]
fn the_order_of_callers_changes_no_diagnostic_of_a_signature() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui");
    let read = |name: &str| {
        let output = compile(&dir.join(format!("typeck_comptime_param_order_{name}.ers")));
        output
            .replace(
                &format!("typeck_comptime_param_order_{name}"),
                "typeck_comptime_param_order",
            )
            .lines()
            .map(|line| line.find("called at ").map_or(line, |at| &line[..at]))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let (a, b) = (read("a"), read("b"));
    assert!(a.contains("--- errors ---"), "{a}");
    assert_eq!(a.matches("× division by zero").count(), 1, "{a}");
    assert_eq!(a.matches("in `g`").count(), 1, "{a}");
    assert!(
        a.contains("in `first(0)`") && !a.contains("in `second(0)`"),
        "{a}"
    );
    assert_eq!(a, b);
}

/// Conditions of `#[copy]` that ask each other are one `ty::cycle`, named at the
/// condition written first, whichever was asked first (ADR 0131):
/// `typeck_copy_cond_cycle_a.ers` and `_b.ers` hold the same items with two
/// structs, and the two instances of one function, written in opposite orders,
/// and a constant that enters the cycle by the second struct of the first and
/// by the first of the second. The cycle is told once for the structs, from the
/// one written first, and once for the instances, from `Flip(false)`, the same
/// in both but for the file name and the line and column of the call in its
/// note.
#[test]
fn a_cycle_of_copy_conditions_is_named_from_the_first_whatever_asked_first() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui");
    let read = |name: &str| {
        compile(&dir.join(format!("typeck_copy_cond_cycle_{name}.ers"))).replace(
            &format!("typeck_copy_cond_cycle_{name}"),
            "typeck_copy_cond_cycle",
        )
    };
    let (a, b) = (read("a"), read("b"));
    for (text, first, second) in [(&a, "First", "Second"), (&b, "Second", "First")] {
        assert_eq!(text.matches("ty::cycle").count(), 2, "{text}");
        let told = format!("whether `{first}` is copy depends on its own value");
        assert!(text.contains(&told), "{text}");
        assert!(
            !text.contains(&format!("whether `{second}` is copy depends")),
            "{text}"
        );
    }
    let flip = |text: &str| {
        let at = text.find("whether `Flip(false)` is copy").unwrap();
        (text[at..].lines())
            .map(|line| line.find("called at ").map_or(line, |at| &line[..at]))
            .collect::<Vec<_>>()
            .join(
                "
",
            )
    };
    assert_eq!(flip(&a), flip(&b));
}

/// Moving the constants that make a type changes no verdict and no output
/// (ADR 0126, 0129): `typeck_made_types_order_a.ers` and `_b.ers` hold the same
/// items with the constants written before and after the functions that use
/// the types at run time. What the instance that fails reports is the same,
/// but for the file name and the line and column of the calls in the notes;
/// without it, the types are dumped and listed in MIR in the same order, with
/// the same members. The expressions of a dump are numbered and spanned by
/// where they are written, so only the lines that begin a function or a
/// struct are compared.
#[test]
fn the_order_of_items_changes_nothing_a_made_type_reports_or_dumps() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui");
    let read = |name: &str| {
        fs::read_to_string(dir.join(format!("typeck_made_types_order_{name}.ers")))
            .unwrap()
            .replace("\r\n", "\n")
    };
    let (a, b) = (read("a"), read("b"));
    let wrong = "const Wrong: type = Ring(&u8, 2);\n";
    assert!(a.contains(wrong) && b.contains(wrong));
    let run = |text: &str, stage: Stage| {
        let path = Path::new("typeck_made_types_order.ers");
        driver::dump(
            path,
            text,
            stage,
            driver::DEFAULT_TARGET,
            OptLevel::None,
            false,
        )
    };
    // What is reported, in the instance that fails, by both.
    let errors = |text: &str| {
        run(text, Stage::Typeck)
            .unwrap_err()
            .lines()
            .map(|line| line.find("called at ").map_or(line, |at| &line[..at]))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let (found_a, found_b) = (errors(&a), errors(&b));
    assert!(found_a.contains("in `Ring(&u8, 2)`"), "{found_a}");
    assert_eq!(found_a.matches("ty::").count(), 1, "{found_a}");
    assert_eq!(found_a, found_b);
    // What is dumped, without it: the functions and the types, their members
    // and their layouts.
    let (a, b) = (a.replace(wrong, ""), b.replace(wrong, ""));
    for stage in [Stage::Typeck, Stage::Mir] {
        let heads = |text: &str| {
            let dump = run(text, stage).unwrap();
            let mut heads: Vec<String> = (dump.lines())
                .filter(|line| line.starts_with("struct ") || line.starts_with("fn "))
                .map(str::to_owned)
                .collect();
            // The order the types come in: after their function, by name.
            let structs: Vec<String> = (heads.iter())
                .filter(|line| line.starts_with("struct "))
                .cloned()
                .collect();
            heads.sort();
            (structs, heads)
        };
        let (structs_a, heads_a) = heads(&a);
        let (structs_b, heads_b) = heads(&b);
        assert!(
            structs_a
                .iter()
                .any(|line| line.starts_with("struct Ring(u8, 4) ")),
            "{structs_a:?}"
        );
        assert_eq!(structs_a, structs_b);
        assert_eq!(heads_a, heads_b);
    }
}

/// Moving a made enum against a made struct and the `Option` and `Result`
/// instances that hold them changes no verdict and no output (ADR 0045, 0126,
/// 0129): `typeck_made_enums_order_a.ers` and `_b.ers` hold the same items,
/// the second in the opposite order, functions and constants alike. What the
/// instances that fail report is the same set of diagnostics, each with its
/// chain, though they come in the order of the constants that make them, which
/// is the order of the source; without them, the structs and enums are dumped
/// with the same members and layouts, and listed in MIR in the same order.
#[test]
fn the_order_of_items_changes_nothing_a_made_enum_reports_or_dumps() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui");
    let read = |name: &str| {
        fs::read_to_string(dir.join(format!("typeck_made_enums_order_{name}.ers")))
            .unwrap()
            .replace("\r\n", "\n")
    };
    let (a, b) = (read("a"), read("b"));
    let wrong = [
        "const WrongRing: type = Ring(&u8, 2);\n",
        "const WrongSlot: type = Slot(&u8);\n",
        "const Clash: type = Flag(0);\n",
    ];
    for text in [&a, &b] {
        assert!(wrong.iter().all(|line| text.contains(line)));
    }
    let run = |text: &str, stage: Stage| {
        let path = Path::new("typeck_made_enums_order.ers");
        driver::dump(
            path,
            text,
            stage,
            driver::DEFAULT_TARGET,
            OptLevel::None,
            false,
        )
    };
    // What is reported: each diagnostic with its message, its labels and the
    // instance that made it, the set of them being the same. The source
    // excerpts and the call sites differ with the positions of the items.
    let errors = |text: &str| {
        let shown = run(text, Stage::Typeck).unwrap_err();
        let mut found: Vec<String> = Vec::new();
        for line in shown.lines() {
            if line.starts_with("ty::") {
                found.push(line.to_owned());
                continue;
            }
            let kept = if line.contains('×') || line.trim_start().starts_with("help:") {
                Some(line.trim())
            } else if let Some((_, label)) = line.split_once("╰── ") {
                Some(label)
            } else if line.starts_with("  in `") {
                Some(line.find("called at ").map_or(line, |at| &line[..at]))
            } else {
                None
            };
            if let (Some(kept), Some(last)) = (kept, found.last_mut()) {
                last.push('\n');
                last.push_str(kept);
            }
        }
        found.sort();
        found
    };
    let (found_a, found_b) = (errors(&a), errors(&b));
    assert_eq!(found_a.len(), 3, "{found_a:?}");
    for instance in ["`Ring(&u8, 2)`", "`Slot(&u8)`", "`Flag(0)`"] {
        let told = format!("in {instance}");
        assert_eq!(found_a.iter().filter(|d| d.contains(&told)).count(), 1);
    }
    assert_eq!(found_a, found_b);
    // What is dumped, without them.
    let (mut a, mut b) = (a, b);
    for line in wrong {
        a = a.replace(line, "");
        b = b.replace(line, "");
    }
    for stage in [Stage::Typeck, Stage::Mir] {
        let heads = |text: &str| {
            let dump = run(text, stage).unwrap();
            let kinds = ["struct ", "enum ", "fn "];
            let mut heads: Vec<String> = (dump.lines())
                .filter(|line| kinds.iter().any(|kind| line.starts_with(kind)))
                .map(str::to_owned)
                .collect();
            // The order the types are listed in.
            let types: Vec<String> = (heads.iter())
                .filter(|line| !line.starts_with("fn "))
                .cloned()
                .collect();
            heads.sort();
            (types, heads)
        };
        let (types_a, heads_a) = heads(&a);
        let (types_b, heads_b) = heads(&b);
        for shown in [
            "struct Ring(u8, 4) ",
            "enum Slot(u8): ",
            "enum Option(Slot(u32)): ",
        ] {
            assert!(
                types_a.iter().any(|line| line.starts_with(shown)),
                "{shown}: {types_a:?}"
            );
        }
        // MIR lists the types by name, whatever the order of their functions;
        // the dump of types puts each after its function.
        if stage == Stage::Mir {
            assert_eq!(types_a, types_b);
        }
        assert_eq!(heads_a, heads_b);
    }
}

/// An endless chain of made types gives the same diagnostics whichever type
/// of it is asked for first (ADR 0126, 0129): `typeck_made_types_order_c.ers`
/// asks for `Ring(u8, 4)` first and `_d.ers` for `Ring(u8, 10)`. The first
/// instance past depth 64 is the same: its chain is that of the shortest path
/// from the constants, which both write. Only that instance is reported, and
/// the limit on nesting is left out for its chain (ADR 0141, 0142). Only the
/// file name and the line and column of the calls in the notes differ.
#[test]
fn the_type_a_chain_of_made_types_is_entered_from_changes_no_diagnostic() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui");
    let read = |name: &str| {
        let output = compile(&dir.join(format!("typeck_made_types_order_{name}.ers")));
        output
            .replace(&format!("typeck_made_types_order_{name}"), "order")
            .lines()
            .map(|line| line.find("called at ").map_or(line, |at| &line[..at]))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let (c, d) = (read("c"), read("d"));
    assert!(c.contains("--- errors ---"), "{c}");
    assert_eq!(c.matches("instances deep").count(), 1, "{c}");
    assert!(!c.contains("members of made types computed"), "{c}");
    assert_eq!(c, d);
}

/// An endless chain is one diagnostic, `ty::instantiation-depth` at the first
/// instance past depth 64, whatever it goes through: an evaluation, a length,
/// an argument, a type, a signature (ADR 0126, 0136, 0142). Two separate
/// chains are two. The files are snapshots too; this says what they say, in
/// one place: not the nesting of evaluations, not the limit on instances.
#[test]
fn an_endless_chain_of_instances_is_reported_once_at_its_first_instance_past_the_depth() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui");
    let files: [(&str, &[&str]); 6] = [
        ("evaluation", &["`f(64)`"]),
        ("length", &["`f(64)`"]),
        ("argument", &["`f(64)`"]),
        ("type", &["`F(64)`"]),
        ("two_chains", &["`f(64)`", "`k(64)`"]),
        ("past_signature", &["`T(22)`"]),
    ];
    for (name, first) in files {
        let output = compile(&dir.join(format!("typeck_endless_{name}.ers")));
        assert_eq!(
            output.matches("×").count(),
            first.len(),
            "{name}:
{output}"
        );
        for instance in first {
            let told = format!("{instance} is more than 64 instances deep");
            assert_eq!(
                output.matches(&told).count(),
                1,
                "{name}:
{output}"
            );
        }
        assert!(!output.contains("eval::nesting-depth"), "{name}");
        assert!(!output.contains("ty::too-many-instances"), "{name}");
    }
}

/// An endless chain with two positions that it alternates between gives the
/// same diagnostic whichever of them it is entered from (ADR 0141):
/// `typeck_nesting_alternating_a.ers` asks for the signature of `A` first and
/// `_b.ers` for that of `B`. It is `eval::nesting-depth`, once, at the first
/// of the two positions that the evaluations in progress repeat.
#[test]
fn the_position_a_chain_of_signatures_is_entered_from_changes_no_diagnostic() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui");
    let read = |name: &str| {
        let output = compile(&dir.join(format!("typeck_nesting_alternating_{name}.ers")));
        output.replace(&format!("typeck_nesting_alternating_{name}"), "alternating")
    };
    let (a, b) = (read("a"), read("b"));
    assert!(a.contains("eval::nesting-depth"), "{a}");
    assert_eq!(a.matches("nested more than 256 deep").count(), 1, "{a}");
    assert_eq!(a, b);
}

/// The compiler binary ends an endless chain of lengths, the deepest in
/// stack, with a diagnostic: it runs the compiler on a thread of its own with
/// a large stack, where the main thread's would overflow in the debug build
/// at about 46 levels. The tests above run on the harness's threads and prove
/// nothing about it.
#[test]
fn the_compiler_binary_ends_an_endless_chain_of_members_without_overflowing() {
    let input =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui/typeck_made_types_order_c.ers");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_erebos"))
        .args(["build"])
        .arg(&input)
        .arg("--emit=typeck")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(!stderr.contains("overflowed"), "{stderr}");
    assert_eq!(stderr.matches("instances deep").count(), 1, "{stderr}");
}

/// A chain of structs, each holding the previous one, is laid out, looked
/// through and reported on without one call of Rust for each struct (ADR
/// 0129, "When its members are computed"): the layout of the last, the
/// walks of ADR 0048 and the derivation of linear. The chains are generated:
/// their dumps would be thousands of lines. Each is a program of `CHAIN`
/// structs, `S0` holding no struct and `S{n}` holding `S{n - 1}`.
const CHAIN: usize = 4000;

/// The program: `first`, which declares `S0`, the structs `S1` to
/// `S{CHAIN - 1}`, then `rest`. Written backwards, the layout of the first
/// struct declared is the one of the last link: each layout is asked for
/// before the layouts it needs, the whole chain deep.
fn chain_program(first: &str, rest: &str, backwards: bool) -> String {
    let mut structs: Vec<String> = (1..CHAIN)
        .map(|i| {
            format!(
                "struct S{i} {{ inner: S{}, tag: u8 }}
",
                i - 1
            )
        })
        .collect();
    let mut items = vec![format!(
        "{first}
"
    )];
    if backwards {
        structs.reverse();
        items.splice(0..0, structs);
    } else {
        items.extend(structs);
    }
    items.concat()
        + rest
        + "
entry fn main() -> ! { loop {} }
panic fn on_panic() -> ! { loop {} }
"
}

fn chain_dump(text: &str, stage: Stage) -> Result<String, String> {
    let path = Path::new("typeck_struct_chain.ers");
    driver::dump(
        path,
        text,
        stage,
        driver::DEFAULT_TARGET,
        OptLevel::None,
        false,
    )
}

/// The bytes of the chain of `u32` and a byte at each link, padded to 4.
const CHAIN_SIZE: usize = 4 * CHAIN;

/// The chain accepted, in source order: `size_of` of the last struct in a
/// constant, through MIR, where the structs are made one after the other.
#[test]
fn a_chain_of_structs_is_laid_out() {
    let text = chain_program(
        "struct S0 { v: u32 }",
        &format!("const SIZE: usize = size_of(S{});", CHAIN - 1),
        false,
    );
    let mir = chain_dump(&text, Stage::Mir).unwrap();
    assert!(
        mir.contains(&format!("_0 = const {CHAIN_SIZE}_usize;")),
        "{mir}"
    );
}

/// The chain accepted, written backwards: the layout of the first struct
/// declared is the layout of the whole chain, from the last link to the first.
#[test]
fn a_chain_of_structs_is_laid_out_from_its_last_link() {
    let text = chain_program(
        "struct S0 { v: u32 }",
        &format!("const SIZE: usize = size_of(S{});", CHAIN - 1),
        true,
    );
    let typeck = chain_dump(&text, Stage::Typeck).unwrap();
    let last = format!(
        "struct S{} {{ inner: S{} at 0, tag: u8 at ",
        CHAIN - 1,
        CHAIN - 2
    );
    assert!(typeck.contains(&last), "{typeck}");
    assert!(
        typeck.contains(&format!("size {CHAIN_SIZE}, align 4")),
        "{typeck}"
    );
}

/// Structs and enums with payloads one inside the other, written backwards:
/// each struct holds an enum whose payload is the previous struct. The
/// size is 4 for `S0` and 8 more for each pair.
#[test]
fn a_chain_of_structs_and_enums_is_laid_out() {
    let pairs = CHAIN / 2;
    let mut items: Vec<String> = (1..pairs)
        .map(|i| {
            format!(
                "enum E{i}: u8 {{ Inner(S{}) = 0, Empty = 1 }}
struct S{i} {{ e: E{i}, tag: u8 }}
",
                i - 1
            )
        })
        .collect();
    items.reverse();
    let text = items.concat()
        + &format!(
            "struct S0 {{ v: u32 }}
const SIZE: usize = size_of(S{});
",
            pairs - 1
        )
        + "entry fn main() -> ! { loop {} }
panic fn on_panic() -> ! { loop {} }
";
    let typeck = chain_dump(&text, Stage::Typeck).unwrap();
    let size = 4 + 8 * (pairs - 1);
    assert!(
        typeck.contains(&format!("size {size}, align 4")),
        "{typeck}"
    );
}

/// The same chain, backwards, with a field of the first struct whose length
/// failed: the division by zero is reported once, where it is, and no
/// struct of the chain reports more.
#[test]
fn a_chain_of_structs_reports_a_failed_length_once() {
    let text = chain_program(
        "const N: usize = 1 / 0;
struct S0 { v: [u8; N] }",
        &format!("const SIZE: usize = size_of(S{});", CHAIN - 1),
        true,
    );
    let errors = chain_dump(&text, Stage::Mir).unwrap_err();
    assert_eq!(errors.matches("ty::").count(), 1, "{errors}");
    assert!(errors.contains("ty::division-by-zero"), "{errors}");
}

/// The same chain with a linear struct at its start, whose last struct is
/// held by a static: the derivation of linear walks the chain and finds it,
/// and the static is reported once.
#[test]
fn a_chain_of_structs_with_a_linear_start_is_linear() {
    let text = chain_program(
        "#[linear]
struct S0 { v: u32 }",
        &format!("extern static CHAIN: S{};", CHAIN - 1),
        true,
    );
    let errors = chain_dump(&text, Stage::Mir).unwrap_err();
    assert_eq!(errors.matches("ty::").count(), 1, "{errors}");
    assert!(errors.contains("ty::linear-static"), "{errors}");
}
