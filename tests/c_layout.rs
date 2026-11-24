//! Struct layouts against C (ADR 0022): the layouts the compiler computes
//! for `tests/layout/structs.ers` must be the ones clang gives the C twins
//! in `tests/layout/structs.h` on the same target. The twin of an enum with
//! payloads is a union of structs that each start with the tag (ADR 0039);
//! that of an `Option(T)` or `Result(T, E)` (ADR 0045), or of an item of a
//! module (ADR 0049), is named as `c_name` names it. A bit-field struct
//! has no twin of its own: it is its integer type (ADR 0059), and is
//! checked as a field of the structs that hold it.
//!
//! The compiler's layouts come from `--emit=typeck`; each becomes a
//! `_Static_assert` on `sizeof`, `_Alignof` and `offsetof`, and clang checks
//! them all. `core::PanicInfo`, which dumps leave out, is checked against
//! the numbers of ADR 0053 instead, which `core` asserts. Needs clang,
//! found like `ld.lld`: `EREBOS_CLANG`, then the LLVM we build against
//! (`LLVM_SYS_221_PREFIX`), then `PATH`. It runs for every target, with the
//! flags clang takes for it (ADR 0077): the layouts do not depend on the
//! target, and clang agrees on each.

mod common;

use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::process::Command;

use erebos::driver::{self, OptLevel, Stage};
use erebos::target::{TARGETS, Target};

#[test]
fn struct_layouts_match_c() {
    for target in TARGETS {
        check(target);
    }
}

fn check(target: &'static Target) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/layout");
    let source = fs::read_to_string(dir.join("structs.ers")).unwrap();
    let dump = driver::dump(
        &dir.join("structs.ers"),
        &source,
        Stage::Typeck,
        target,
        OptLevel::None,
        false,
    )
    .unwrap_or_else(|diags| panic!("structs.ers does not compile for {}:\n{diags}", target.name));

    let mut checks = String::from("#include <stddef.h>\n#include \"structs.h\"\n\n");
    let mut structs = 0;
    for line in dump.lines() {
        // `[#[...] ]struct Name { field: Type at 4, ... } size 12, align 4`
        let Some(rest) = line
            .split("struct ")
            .nth(1)
            .filter(|_| !line.starts_with(' '))
        else {
            continue;
        };
        let (name, rest) = rest.split_once(' ').unwrap();
        // A bit-field struct, `struct Bits8: u8 { ready: bool at 0, ... }`,
        // is its integer type (ADR 0059), whose twin is `uint8_t`: it is
        // checked through the structs that hold it.
        if name.ends_with(':') {
            continue;
        }
        let name = c_name(name);
        let (fields, sizes) = rest.rsplit_once("} ").unwrap();
        let (size, align) = sizes
            .strip_prefix("size ")
            .and_then(|s| s.split_once(", align "))
            .unwrap();
        let what = |what: &str| format!("\"{name}: {what} differs from C\"");
        writeln!(
            checks,
            "_Static_assert(sizeof(struct {name}) == {size}, {});",
            what("size")
        )
        .unwrap();
        writeln!(
            checks,
            "_Static_assert(_Alignof(struct {name}) == {align}, {});",
            what("alignment")
        )
        .unwrap();
        // A field's type may be `Result(u32, Mode)`.
        for field in split_top_level(fields.trim_start_matches('{')) {
            let Some((field_name, at)) = field.split_once(": ") else {
                continue;
            };
            let offset = at.rsplit_once(" at ").unwrap().1;
            writeln!(
                checks,
                "_Static_assert(offsetof(struct {name}, {field_name}) == {offset}, {});",
                what(&format!("offset of `{field_name}`"))
            )
            .unwrap();
        }
        structs += 1;
    }
    assert!(structs >= 10, "found only {structs} structs in:\n{dump}");

    let mut enums = 0;
    for line in dump.lines() {
        // `enum Name: u8 { A = 0, B(u8 at 1, u16 at 2) = 1 } size 4, align 2`;
        // enums without payloads have no size, being their integer type.
        let Some(rest) = line
            .strip_prefix("enum ")
            .filter(|_| line.contains("} size "))
        else {
            continue;
        };
        let (name, rest) = rest.split_once(": ").unwrap();
        let name = c_name(name);
        let (variants, sizes) = rest.rsplit_once("} ").unwrap();
        let (size, align) = sizes
            .strip_prefix("size ")
            .and_then(|s| s.split_once(", align "))
            .unwrap();
        let what = |what: &str| format!("\"{name}: {what} differs from C\"");
        writeln!(
            checks,
            "_Static_assert(sizeof(union {name}) == {size}, {});",
            what("size")
        )
        .unwrap();
        writeln!(
            checks,
            "_Static_assert(_Alignof(union {name}) == {align}, {});",
            what("alignment")
        )
        .unwrap();
        let variants = variants.split_once("{ ").unwrap().1;
        for variant in split_top_level(variants) {
            // `B(u8 at 1, u16 at 2) = 1`, or `A = 0` without payload.
            let Some((variant_name, payload)) = variant.split_once('(') else {
                continue;
            };
            let payload = payload.rsplit_once(')').unwrap().0;
            writeln!(
                checks,
                "_Static_assert(offsetof(union {name}, {variant_name}.tag) == 0, {});",
                what(&format!("offset of the tag of `{variant_name}`"))
            )
            .unwrap();
            for (i, value) in split_top_level(payload).iter().enumerate() {
                // A `!` takes no bytes and has no member in the twin
                // (ADR 0138); the others keep their indices.
                if value.starts_with("! at ") {
                    continue;
                }
                let offset = value.rsplit_once(" at ").unwrap().1;
                writeln!(
                    checks,
                    "_Static_assert(offsetof(union {name}, {variant_name}.p{i}) == {offset}, {});",
                    what(&format!("offset of payload value {i} of `{variant_name}`"))
                )
                .unwrap();
            }
        }
        enums += 1;
    }
    assert!(
        enums >= 3,
        "found only {enums} enums with payloads in:\n{dump}"
    );

    // `core::PanicInfo`, which dumps leave out with `core` (ADR 0052): its
    // twin is checked against the layout ADR 0053 gives, which a `comptime`
    // block of `core` asserts on the compiler's side.
    let name = "core__PanicInfo";
    let what = |what: &str| format!("\"{name}: {what} differs from ADR 0053\"");
    writeln!(
        checks,
        "_Static_assert(sizeof(struct {name}) == 28, {});",
        what("size")
    )
    .unwrap();
    writeln!(
        checks,
        "_Static_assert(_Alignof(struct {name}) == 4, {});",
        what("alignment")
    )
    .unwrap();
    for (field, offset) in [
        ("file", 0),
        ("line", 8),
        ("column", 12),
        ("reason", 16),
        ("message", 20),
    ] {
        writeln!(
            checks,
            "_Static_assert(offsetof(struct {name}, {field}) == {offset}, {});",
            what(&format!("offset of `{field}`"))
        )
        .unwrap();
    }

    let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join("c_layout");
    fs::create_dir_all(&work).unwrap();
    let c_file = work.join(format!("checks-{}.c", target.name));
    fs::write(&c_file, &checks).unwrap();

    let clang = common::clang_path();
    let output = Command::new(&clang)
        .args(common::clang_target(target))
        // C23, for enums with a fixed underlying type (ADR 0035).
        .args(["-std=c23", "-fsyntax-only", "-I"])
        .arg(&dir)
        .arg(&c_file)
        .output()
        .unwrap_or_else(|e| {
            panic!(
                "cannot run `{}` ({e}); install clang or set EREBOS_CLANG",
                clang.display()
            )
        });
    assert!(
        output.status.success(),
        "clang disagrees with the compiler's layouts for {}:\n{}\n--- checks ---\n{checks}",
        target.name,
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The name of the C twin of the struct or enum `name`: itself, with `__`
/// for each `::` of a path (`regs::Block` is `regs__Block`), or for an
/// `Option(T)` or `Result(T, E)`, its name and arguments run together,
/// each capitalized, `()` as `Unit`, `!` as `Never`, an array `[T; N]` as `<T>x<N>`:
/// `Result(u32, Mode)` is `ResultU32Mode`, `Option([u32; 0])` is
/// `OptionU32x0` (not `OptionU320`, which reads as a 320-bit integer), and
/// `[Option(u8); 2]` is `OptionU8x2`.
fn c_name(name: &str) -> String {
    if !name.contains('(') {
        return name.replace("::", "__");
    }
    name.replace("()", "Unit")
        .replace('!', "Never")
        .replace(['[', ']'], "")
        .replace("; ", "x")
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        // The `x` of an array's length stays lowercase: `OptionU8x2`.
        .map(|part| {
            if part.starts_with('x') && part[1..].bytes().all(|b| b.is_ascii_digit()) {
                part.to_owned()
            } else {
                part[..1].to_ascii_uppercase() + &part[1..]
            }
        })
        .collect()
}

/// `text` split at the `, ` outside parentheses: the variants of an enum,
/// the values of a payload, or the fields of a struct, whose types may
/// hold `()` or type arguments.
fn split_top_level(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(text[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(text[start..].trim());
    parts
}

#[test]
fn c_names() {
    assert_eq!(c_name("regs::Block"), "regs__Block");
    assert_eq!(c_name("Result(u32, Mode)"), "ResultU32Mode");
    assert_eq!(c_name("Option([u32; 0])"), "OptionU32x0");
    assert_eq!(c_name("Option(())"), "OptionUnit");
    assert_eq!(c_name("Result(u32, !)"), "ResultU32Never");
    assert_eq!(c_name("Result(!, !)"), "ResultNeverNever");
    assert_eq!(c_name("[Option(u8); 2]"), "OptionU8x2");
}
