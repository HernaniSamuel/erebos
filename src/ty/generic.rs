//! Generic functions (ADR 0126): the `comptime` parameters of the function
//! being checked, and the calls of generic functions, which evaluate their
//! `comptime` arguments and name the instance they call.

use std::collections::HashSet;

use crate::diag::Diagnostic;
use crate::hir::{Expr, ExprId, ExprKind, Fn, FnId, LocalId, Ty};
use crate::query::InstanceArg;
use crate::span::Span;

use super::{Checker, coerces};

/// Whether a `comptime` parameter may have type `ty`: `type`, an integer,
/// `bool` or an enum without payloads, whose values the compiler compares
/// directly (ADR 0124, 0126).
fn comptime_type_allowed(ty: Ty) -> bool {
    matches!(ty, Ty::Type | Ty::Int(_) | Ty::Bool) || matches!(ty, Ty::Enum(e) if !e.payloads)
}

impl Checker<'_, '_> {
    /// The type of the `comptime` parameter number `index` of the generic
    /// function that `f` is, or is part of, in the instance being checked
    /// (ADR 0126).
    pub(super) fn comptime_param_ty(&mut self, f: &Fn, index: u32) -> Ty {
        let generic = f
            .generic_of
            .unwrap_or_else(|| self.q.instance_fn(self.instance));
        let generic = self.hir.fn_(generic);
        match generic.comptime_params.get(index as usize) {
            Some(&local) => self.norm(generic.local(local).ty),
            None => Ty::Error,
        }
    }

    /// `&raw mut` of a `comptime` parameter, which is a constant of its
    /// instance and has no address (ADR 0126).
    pub(super) fn comptime_param_address(&mut self, f: &Fn, place: &Expr, index: u32) -> Ty {
        self.check(f, place, None);
        let generic = f
            .generic_of
            .unwrap_or_else(|| self.q.instance_fn(self.instance));
        let generic = self.hir.fn_(generic);
        let name = generic
            .comptime_params
            .get(index as usize)
            .map_or("", |&local| generic.local(local).name.as_str());
        self.q.diags.push(
            Diagnostic::error(
                "ty::address-of-immutable",
                format!("cannot take a `*mut` address of `{name}`, a `comptime` parameter"),
            )
            .label(place.span, "address taken here")
            .help("a `comptime` parameter is a constant of its instance and has no address; copy it into a `let mut` first (ADR 0126)"),
        );
        Ty::Error
    }

    /// The arguments that the call of `callee`, a function written in a made
    /// type, takes from the type: those of the instance that made it, which
    /// are the first of the callee's instance (ADR 0130). `ty` is the type of
    /// the receiver of a method call; a call that names the function through
    /// `Self` has none, and repeats the arguments of the function it is
    /// written in, whose type is the same. Empty for any other function.
    /// `None` when the type has none, which an earlier error explains.
    pub(super) fn callee_type_args(&self, callee: &Fn, ty: Option<Ty>) -> Option<Vec<InstanceArg>> {
        let count = self.hir.made_prefix(callee);
        if callee.made_type().is_none() {
            return Some(Vec::new());
        }
        let args = match ty {
            Some(ty) => self.q.made_type_args(ty),
            None => self.q.type_args_in_context(count),
        };
        debug_assert!(
            args.as_ref().is_none_or(|args| args.len() == count),
            "the arguments of a made type are those its function takes"
        );
        args
    }

    /// A call of the generic function `callee`, whose parameters after the
    /// first `skip` (a method call's receiver) the arguments `args` fill
    /// (ADR 0126). The arguments of `comptime` parameters are evaluated here,
    /// each checked against the parameter's type with the earlier ones
    /// substituted; the others are checked against the instance's signature.
    /// The call is recorded as a call of the instance, whose result type is
    /// returned. `{error}` when an argument or a parameter is wrong, or a
    /// requirement is not met or fails (ADR 0149), which is reported, and no
    /// instance is made. For a function written in a made
    /// type, the first parameters are the type's, whose values `type_args`
    /// gives (`callee_type_args`): they are never written at the call, and
    /// `skip` counts the parameters after them.
    pub(super) fn generic_call(
        &mut self,
        f: &Fn,
        expr: &Expr,
        callee: FnId,
        skip: usize,
        type_args: Vec<InstanceArg>,
        args: &[Expr],
    ) -> Ty {
        let target = self.hir.fn_(callee);
        let skip = skip + type_args.len();
        let params = &target.params()[skip..];
        if args.len() != params.len() {
            self.wrong_arg_count(expr, target, params.len(), args.len());
            for (index, arg) in args.iter().enumerate() {
                let local = LocalId((skip + index) as u32);
                if target.comptime_params.contains(&local) {
                    self.comptime_argument(f, arg, Ty::Error);
                } else {
                    self.check(f, arg, Some(Ty::Error));
                }
            }
            return Ty::Error;
        }
        let mut values: Vec<InstanceArg> = type_args;
        let mut failed = false;
        // First the arguments of the `comptime` parameters, left to right
        // (ADR 0136).
        for (index, (param, arg)) in params.iter().zip(args).enumerate() {
            let local = LocalId((skip + index) as u32);
            if !target.comptime_params.contains(&local) {
                continue;
            }
            // After a failure the types that need its value are `{error}`,
            // which keeps their arguments quiet.
            let (declared, reported) = if failed {
                (Ty::Error, false)
            } else {
                // The type is judged by the signature of the call, which this
                // call is an edge to, whether the signature computes the type
                // now or did for an earlier call: what it computes reports,
                // and so do the rules on where a type may be written, even
                // for a type that needs no computing (ADR 0136).
                let signature = self.q.in_signature(
                    self.instance,
                    callee,
                    values.clone(),
                    self.hir.param_type_spans.get(&param.span).copied(),
                    expr.span,
                    |q| q.normalize(param.ty),
                );
                // A signature past a limit is not made, and its type is not
                // computed: the argument fails as for a type that failed
                // (ADR 0146).
                signature.unwrap_or((Ty::Error, false))
            };
            if declared != Ty::Error && !comptime_type_allowed(declared) {
                // A type that broke a rule of position has said so already.
                if !reported {
                    self.comptime_parameter_type(expr, target, param.span, declared);
                }
                failed = true;
            }
            if failed {
                self.comptime_argument(f, arg, Ty::Error);
                continue;
            }
            match self.comptime_argument(f, arg, declared) {
                Some(value) => values.push(value),
                None => failed = true,
            }
        }
        // Then the requirements, before the instance is found or made
        // (ADR 0149).
        let instance = if failed || !self.meets_requirements(expr.span, callee, &values) {
            None
        } else {
            self.q
                .call_instance(self.instance, callee, values, expr.span)
        };
        // Then the other arguments, against the instance's signature. With no
        // instance, one whose parameter's type needs no computing is checked
        // against it, and the others against `{error}` (ADR 0136).
        for (index, (param, arg)) in params.iter().zip(args).enumerate() {
            let local = LocalId((skip + index) as u32);
            if target.comptime_params.contains(&local) {
                continue;
            }
            let declared = match instance {
                Some(instance) => {
                    // The type may be computed here for the first time,
                    // before the instance is checked.
                    let before = self.q.diags.len();
                    let declared = self.q.in_instance(instance, |q| q.normalize(param.ty));
                    self.q.annotate(before, instance);
                    declared
                }
                None if param.ty.is_normal() => param.ty,
                None => Ty::Error,
            };
            self.check(f, arg, Some(declared));
        }
        let Some(instance) = instance else {
            // `check_all` asks, at its end, that an error was reported.
            self.q.no_instance = true;
            return Ty::Error;
        };
        self.q.tables[self.instance]
            .call_instances
            .insert(expr.id, instance);
        self.q.in_instance(instance, |q| q.normalize(target.ret))
    }

    /// `ty::comptime-parameter-type`: the `comptime` parameter at `param` of
    /// `target` has the type `declared`, which has no value to make an
    /// instance from. It is reported in the generic function, with the chain
    /// of the code that calls it and the call itself as its notes.
    fn comptime_parameter_type(&mut self, call: &Expr, target: &Fn, param: Span, declared: Ty) {
        let mut diag = Diagnostic::error(
            "ty::comptime-parameter-type",
            format!("a `comptime` parameter cannot have type `{declared}`"),
        )
        .label(param, format!("a `comptime` parameter of type `{declared}`"))
        .help("a `comptime` parameter is a `type`, an integer, a `bool` or an enum without payloads, whose values the compiler compares directly (ADR 0124, 0126)")
        .through(call.span, self.q.call_note(&target.path, call.span));
        if let Some(symbol) = self.q.generic_symbol(self.instance) {
            diag = diag.in_instance(symbol);
        }
        self.q.diags.push(diag);
    }

    /// The value of the argument `arg` of a `comptime` parameter of type
    /// `declared` (ADR 0126): checked, required at compile time and, if its
    /// check passed, evaluated, as a `comptime` expression is only once its
    /// body checked. `None` when it failed, which was reported, or when what
    /// building it needs is missing, whose error may be reported later, by the
    /// end of `check_all` (`no_instance_is_reported`).
    fn comptime_argument(&mut self, f: &Fn, arg: &Expr, declared: Ty) -> Option<InstanceArg> {
        self.q.tables[self.instance].comptime_args.insert(arg.id);
        self.comptime_depth += 1;
        let (ty, failed) = self.check_to_evaluate(f, arg, declared);
        self.comptime_depth -= 1;
        let runtime = self.require_comptime(f, arg);
        // With no type to give it a value, as after an error, it is only
        // checked.
        if failed || runtime || declared == Ty::Error || ty == Ty::Error || !coerces(ty, declared) {
            return None;
        }
        let value = self.q.comptime_argument(self.instance, arg, declared);
        // An argument of type `!` is evaluated for what the evaluator reports
        // (a failed assertion, the step limit): it never gives a value, and
        // the call has no instance.
        if ty == Ty::Never {
            return None;
        }
        value
    }

    /// Checks `expr` against `expected` where it is evaluated while the body
    /// around it is still being checked: the argument of a `comptime`
    /// parameter and the condition of an `if comptime` (ADR 0126, 0143).
    /// Returns its type, and whether its check failed, in which case it is not
    /// evaluated.
    pub(super) fn check_to_evaluate(&mut self, f: &Fn, expr: &Expr, expected: Ty) -> (Ty, bool) {
        let (reports, elsewhere) = (self.q.diags.len(), self.elsewhere);
        let ty = self.check(f, expr, Some(expected));
        // As for a body (`check_instance`): what its check reports fails it,
        // but for the errors of the constants of its patterns. The MIR of code
        // with an error may be invalid, with every type known.
        let failed = self.q.diags.len() - reports > self.elsewhere - elsewhere;
        (ty, failed)
    }

    /// Reports each use in `arg` of something only known at run time:
    /// `ty::not-comptime`, as the same names are where HIR lowering finds them
    /// in `comptime` (ADR 0029, 0126). A variable declared inside `arg` is its
    /// own. A variable is searched for in all of `arg`; a `return`, a `?`, a
    /// `break` and a `continue` only where no branch not taken holds them
    /// (ADR 0143). `arg` was checked, so that each `if comptime` with a branch
    /// taken has it recorded. Returns whether something was reported.
    fn require_comptime(&mut self, f: &Fn, arg: &Expr) -> bool {
        let own = arg.declared_locals();
        let mut loops: HashSet<ExprId> = HashSet::new();
        arg.walk(&mut |e| {
            if matches!(
                e.kind,
                ExprKind::Loop { .. } | ExprKind::While { .. } | ExprKind::For { .. }
            ) {
                loops.insert(e.id);
            }
        });
        let not_taken = arg.in_branches_not_taken(self.q.tables[self.instance].taken());
        let mut found: Vec<(Span, String, &str)> = Vec::new();
        arg.walk(&mut |e| match &e.kind {
            ExprKind::Local(local) if !own.contains(local) => found.push((
                e.span,
                format!("`{}` is only known at run time", f.local(*local).name),
                "a variable of the running program, used at compile time",
            )),
            // What follows leaves code, which a branch not taken is not.
            _ if not_taken.contains(&e.id) => {}
            ExprKind::Return(_) => found.push((
                e.span,
                "`return` cannot leave code that runs at compile time".to_owned(),
                "no function to return from",
            )),
            ExprKind::Try(..) => found.push((
                e.span,
                "`?` cannot leave code that runs at compile time".to_owned(),
                "returns on a failure, with no function to return from",
            )),
            ExprKind::Break { target, .. } | ExprKind::Continue { target }
                if !loops.contains(target) =>
            {
                found.push((
                    e.span,
                    "`break` and `continue` cannot leave code that runs at compile time".to_owned(),
                    "no loop to leave",
                ));
            }
            _ => {}
        });
        let reported = !found.is_empty();
        for (span, message, label) in found {
            self.q.diags.push(
                Diagnostic::error("ty::not-comptime", message)
                    .label(span, label)
                    .help("the argument of a `comptime` parameter is evaluated where the call is written: it can use constants, literals, the `comptime` parameters of its function and function calls (ADR 0029, 0126)"),
            );
        }
        reported
    }
}
