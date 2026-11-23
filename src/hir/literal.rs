//! The diagnostics of the names in a struct literal (ADR 0021, 0050, 0059):
//! written once, since HIR lowering reports them for a literal that names a
//! struct, and type checking for one that names it through a type value
//! (ADR 0130), with the code and the words a declared struct's literal has.

use crate::diag::Diagnostic;
use crate::span::Span;

/// `resolve::unknown-field`: the literal of `name`, declared at `declared`,
/// gives `field`, written at `at`, which it has not.
pub fn unknown_field(name: &str, field: &str, at: Span, declared: Span) -> Diagnostic {
    Diagnostic::error(
        "resolve::unknown-field",
        format!("`{name}` has no field `{field}`"),
    )
    .label(at, "unknown field")
    .label(declared, format!("`{name}` is declared here"))
}

/// `resolve::duplicate-field`: `field` is given again at `again`, after
/// `first`.
pub fn duplicate_field(field: &str, again: Span, first: Span) -> Diagnostic {
    Diagnostic::error(
        "resolve::duplicate-field",
        format!("the field `{field}` is given more than once"),
    )
    .label(again, "given again here")
    .label(first, "first given here")
}

/// `resolve::missing-fields`: the literal `literal` of `name` leaves out
/// `missing`, each written "`a`".
pub fn missing_fields(name: &str, missing: &[String], literal: Span) -> Diagnostic {
    Diagnostic::error(
        "resolve::missing-fields",
        format!("missing fields in `{name}`: {}", missing.join(", ")),
    )
    .label(literal, "every field must be given (ADR 0021)")
}

/// `resolve::missing-default`: the literal of `name`, which is no bit-field
/// struct, ends with `..`, at `rest`.
pub fn no_defaults(name: &str, rest: Span) -> Diagnostic {
    Diagnostic::error(
        "resolve::missing-default",
        format!("the fields of `{name}` have no defaults"),
    )
    .label(rest, format!("`{name}` is not a bit-field struct"))
    .help(format!(
        "`..` gives the fields it leaves out their defaults, which only the fields of a bit-field struct have (ADR 0059); a literal of `{name}` gives every field (ADR 0021)"
    ))
}

/// `resolve::private-field`: the literal at `literal` of `name`, a struct of
/// the module described as `module`, gives or leaves out fields that module's
/// privacy hides (ADR 0050). `fields` are the names of the fields, each with
/// the span of its declaration, where the literal gives it, if it does, and
/// whether it was declared `pub`: such a field is hidden where the struct
/// cannot be named. `bit_struct` and `rest` are as in ADR 0059.
pub fn private_fields(
    name: &str,
    module: &str,
    literal: Span,
    fields: &[PrivateField<'_>],
    bit_struct: bool,
    rest: Option<Span>,
) -> Diagnostic {
    let names: Vec<String> = fields
        .iter()
        .map(|field| format!("`{}`", field.name))
        .collect();
    // A `pub` field is hidden by its struct, not by itself.
    let state = if fields.iter().all(|field| field.public) {
        "not visible here"
    } else {
        "private"
    };
    let message = match names.split_last() {
        Some((last, [])) => format!("the field {last} of `{name}` is {state}"),
        Some((last, others)) => {
            let are = if state == "private" {
                "are private"
            } else {
                "are not visible here"
            };
            format!(
                "the fields {} and {last} of `{name}` {are}",
                others.join(", ")
            )
        }
        None => format!("the fields of `{name}` are {state}"),
    };
    let mut diag =
        Diagnostic::error("resolve::private-field", message).label(literal, "cannot be built here");
    for field in fields {
        if let Some(given) = field.given {
            diag = diag.label(given, "not visible here");
        }
        // Left out by `..`, it would need a default.
        let declared = if field.public {
            "declared `pub` here"
        } else if bit_struct && rest.is_some() && field.given.is_none() {
            "declared here without `pub` or a default"
        } else {
            "declared here without `pub`"
        };
        diag = diag.label(field.declared, declared);
    }
    let help = if bit_struct {
        format!(
            "a literal of a bit-field struct gives every field, or ends with `..`, which leaves out only fields with a default or a write effect (ADR 0059); a private field is visible only in {module} and the modules inside it: build the value with a function of that module, or declare the field `pub` (ADR 0050)"
        )
    } else if fields.iter().all(|field| field.public) {
        format!(
            "a `pub` field is visible wherever a path can name its struct, and none written here can name `{name}`: offer the struct with `pub` or `pub use` (ADR 0050)"
        )
    } else {
        format!(
            "a struct literal gives every field (ADR 0021), and a private field is visible only in {module} and the modules inside it: build the struct with a function of that module, or declare the field `pub` (ADR 0050)"
        )
    };
    diag.help(help)
}

/// A field that a literal cannot name where it is written (`private_fields`).
pub struct PrivateField<'a> {
    pub name: &'a str,
    /// Where the field is declared.
    pub declared: Span,
    /// Where the literal gives it, if it does.
    pub given: Option<Span>,
    /// Declared `pub`: hidden because the struct cannot be named.
    pub public: bool,
}
