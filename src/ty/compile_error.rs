//! `compile_error` (ADR 0144): checking a call of it is an error, so that
//! the body it is in, or the instance that checks it, is rejected with the
//! message the program gives.

use crate::diag::{Diagnostic, push_message_byte};
use crate::hir::Ty;
use crate::span::Span;

use super::Checker;

impl Checker<'_, '_> {
    /// The call `compile_error(msg)` written at `call`, whose argument is
    /// written at `argument` and has the bytes `message` if it is a borrowed
    /// byte string literal. One error either way, and the type is `!`, so
    /// that the code around the call reports nothing because of it.
    pub(super) fn compile_error(
        &mut self,
        call: Span,
        message: Option<&[u8]>,
        argument: Span,
    ) -> Ty {
        let diag = match message {
            Some(message) => {
                let mut text = String::new();
                for &byte in message {
                    push_message_byte(&mut text, byte);
                }
                // In a generic function, which instance or signature it
                // rejects, so that each one has a diagnostic of its own.
                if let Some(name) = self.q.chain_name(self.instance) {
                    text = format!("`{name}`: {text}");
                }
                Diagnostic::error("ty::compile-error", text)
                    .label(call, "rejected by `compile_error`")
            }
            None => Diagnostic::error(
                "ty::compile-error-message",
                "the message of `compile_error` must be a borrowed byte string literal",
            )
            .label(argument, "not a `&b\"...\"`")
            .help("the message is read when the program is compiled and never evaluated: write it as `&b\"...\"` (ADR 0144)"),
        };
        self.q.diags.push(diag);
        self.compile_errors += 1;
        Ty::Never
    }
}
