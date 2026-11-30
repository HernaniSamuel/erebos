//! `if comptime` (ADR 0143): the condition is evaluated while its body is
//! checked, and only the branch it selects is checked. What an ordinary `if`
//! shares with it is here too.

use crate::diag::Diagnostic;
use crate::hir::{Block, Expr, ExprKind, Fn, Ty};
use crate::query::ReportScope;

use super::types::report_types_of;
use super::{Checker, coerces};

impl Checker<'_, '_> {
    /// An `if comptime`: the value of its condition selects `then` for `true`
    /// and `else_`, or nothing, for `false`. The branch selected is recorded,
    /// reported and checked; the other one is not looked at. With a condition
    /// that failed, no branch is, the `if` is `{error}`, and nothing is
    /// reported but what made it fail.
    pub(super) fn if_comptime(
        &mut self,
        f: &Fn,
        expr: &Expr,
        cond: &Expr,
        then: &Block,
        else_: Option<&Expr>,
        expected: Option<Ty>,
    ) -> Ty {
        let condition = self.condition(f, cond);
        // Before the branch is looked at: the passes over the body walk what
        // this leaves (`Tables::taken`).
        self.q.tables[self.instance].record_branch(expr.id, condition);
        let Some(condition) = condition else {
            return Ty::Error;
        };
        let taken = if condition {
            Some(then.span)
        } else {
            else_.map(|else_| else_.span)
        };
        // What is written in the branch, which the reports on the code around
        // it leave out, before its check. What is in the members of a made
        // type is reported with them, if the type is made.
        if let Some(branch) = taken
            && self.q.made_members_at(branch).is_none()
        {
            report_types_of(self.q, ReportScope::Branch(branch));
        }
        let Some(else_) = else_ else {
            // With no `else`, the `if` gives no value, whatever the condition.
            if let Some(want) = expected
                && !coerces(Ty::Unit, want)
            {
                self.if_without_else(expr, want);
                if condition {
                    self.block(f, then, Some(want));
                }
                return Ty::Error;
            }
            if condition {
                self.block(f, then, Some(Ty::Unit));
            }
            return Ty::Unit;
        };
        // The type is that of the branch taken: the other has none to agree
        // with it.
        let ty = match (condition, expected) {
            (true, Some(expected)) => self.checked_block(f, then, expected, None),
            (true, None) => self.block(f, then, None),
            (false, _) => self.check(f, else_, expected),
        };
        match expected {
            Some(expected) if ty != Ty::Never => expected,
            _ => ty,
        }
    }

    /// The value of the condition `cond` of an `if comptime`, a `comptime`
    /// expression of type `bool`, evaluated now, right after its check, as the
    /// argument of a `comptime` parameter is. `None` when it failed: its check,
    /// its evaluation, or a refusal for the nesting of evaluations (ADR 0141).
    fn condition(&mut self, f: &Fn, cond: &Expr) -> Option<bool> {
        let (ty, failed) = self.check_to_evaluate(f, cond, Ty::Bool);
        // The parser marks an `if` whose condition begins with `comptime`,
        // which covers all of it.
        let ExprKind::Comptime(operand) = &cond.kind else {
            debug_assert!(false, "the condition of an `if comptime` is `comptime`");
            return None;
        };
        if failed || ty != Ty::Bool {
            return None;
        }
        let value = self.q.value_while_checking(self.instance, operand)?;
        Some(value.int(1) != 0)
    }

    /// `ty::if-without-else` for the `if` `expr`, where a value of type
    /// `want` is expected.
    pub(super) fn if_without_else(&mut self, expr: &Expr, want: Ty) {
        self.q.diags.push(
            Diagnostic::error(
                "ty::if-without-else",
                format!("`if` without `else` has no `{want}` value"),
            )
            .label(expr.span, format!("expected `{want}`"))
            .help("add an `else` branch for when the condition is false"),
        );
    }
}
