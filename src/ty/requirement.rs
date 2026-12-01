//! Requirements (ADR 0149): the step of a call of a generic function between
//! the arguments of its `comptime` parameters and the instance, and the
//! report of a requirement that is not met.

use crate::diag::Diagnostic;
use crate::hir::FnId;
use crate::query::{InstanceArg, Verdict};
use crate::span::Span;

use super::Checker;

impl Checker<'_, '_> {
    /// Whether the call written at `call` of `callee`, whose `comptime`
    /// arguments are all in `args`, meets its requirements, so that it may
    /// name an instance. A requirement that is `false` is reported here, at
    /// each call that asks; one that fails was reported where it failed, and
    /// the call says nothing of it.
    pub(super) fn meets_requirements(
        &mut self,
        call: Span,
        callee: FnId,
        args: &[InstanceArg],
    ) -> bool {
        let target = self.hir.fn_(callee);
        if target.requirements.is_empty() {
            return true;
        }
        let verdict = self
            .q
            .requirements(self.instance, callee, args.to_vec(), call);
        match verdict {
            Verdict::Met => true,
            Verdict::NotMet(index) => {
                let requirement = &target.requirements[index];
                let written = self.hir.fn_(requirement.body).span;
                let file = &self.hir.files[written.file.index()];
                let (line, column) = file.line_column(written.lo);
                // The instance that is not made, named as one that is.
                let name = self.q.name_of(callee, args);
                self.q.diags.push(
                    Diagnostic::error(
                        "ty::requirement-not-met",
                        format!(
                            "the call `{name}` does not meet the requirement `{}`",
                            requirement.text
                        ),
                    )
                    .label(call, "requirement not met")
                    .note(format!("required at {}:{line}:{column}", file.name)),
                );
                false
            }
            Verdict::Failed => false,
        }
    }
}
