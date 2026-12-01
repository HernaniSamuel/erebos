//! Type checking of the whole program and of each instance of a function.

use std::collections::HashSet;

use crate::hir::{
    self, ArrayLen, Comptime, ConstId, EnumId, ExprKind, FnId, StaticId, StructId, VariantValue,
};
use crate::ty;

use super::needs::Need;
use super::{InstanceId, Item, Queries, ReportScope, State, describe};

impl Queries<'_> {
    /// Checks every item, in source order, whether or not something else
    /// needed it.
    pub fn check_all(&mut self) {
        let hir = self.hir;
        // Every type computed at compile time first, so that what looks at a
        // type without computing anything finds each one computed
        // (`computed_type_if_known`; ADR 0125). Neither these nor the reports
        // below take what is written in a branch of an `if comptime`. If the
        // branch is taken, the check of the body that holds the `if` computes
        // it and reports it before it looks at the branch, or, in the members
        // of a made type, the type's instance does, with its members (ADR
        // 0143).
        for (id, f) in hir.fns() {
            if f.comptime == Some(Comptime::Type)
                && f.generic_of.is_none()
                && self.comptime_branch_at(f.span).is_none()
            {
                self.computed_type(id);
            }
        }
        ty::report_never_in_memory(self, ReportScope::Outside);
        ty::report_types_in_memory(self, ReportScope::Outside);
        ty::report_computed_uses(self);
        ty::report_unsized_types(self, ReportScope::Outside);
        ty::report_peripherals_by_value(self, ReportScope::Outside);
        ty::report_volatile_peripherals(self, ReportScope::Outside);
        ty::report_copy_fields(self);
        ty::report_linear_arrays(self, ReportScope::Outside);
        ty::report_reference_types(self, ReportScope::Outside);
        ty::report_linear_statics(self);
        for id in 0..self.struct_count() {
            self.struct_layout(StructId(id as u32));
        }
        for (id, def) in hir.enums.iter().enumerate() {
            if def.ty.payloads {
                self.enum_layout(EnumId(id as u32));
            }
        }
        self.report_too_large_applications(ReportScope::Outside);
        // A generic function is checked in its instances only (ADR 0028, 0126).
        // A body written in a branch of an `if comptime` waits for the code
        // that holds it, which says whether the branch is taken (ADR 0143).
        let mut in_branches = Vec::new();
        for (id, f) in hir.fns() {
            if f.has_instances() {
                continue;
            }
            if self.comptime_branch_at(f.span).is_some() {
                in_branches.push(id);
            } else {
                self.typeck_fn(id);
            }
        }
        self.typeck_in_taken_branches(in_branches);
        // Every constant and check is evaluated, used or not (ADR 0029).
        for id in 0..hir.consts.len() {
            self.const_value(ConstId(id as u32));
        }
        // So is every variant's value (ADR 0035).
        for id in 0..hir.enums.len() {
            self.enum_ok(EnumId(id as u32));
        }
        // So is every static (ADR 0030).
        for id in 0..hir.statics.len() {
            self.static_align(StaticId(id as u32));
            self.static_value(StaticId(id as u32));
        }
        // And every `#[align(N)]` of a function (ADR 0087).
        for id in 0..hir.fns.len() {
            self.fn_align(FnId(id as u32));
        }
        // And every `#[stack(N)]` (ADR 0122).
        for id in 0..hir.fns.len() {
            self.fn_stack(FnId(id as u32));
        }
        for &block in &hir.comptime_blocks {
            self.comptime_block(block);
        }
        // The value of a variant of a made enum, and the argument of the
        // `#[align(N)]` of a made struct, are computed with the type, when a
        // function makes it, whatever their type (ADR 0129).
        let mut made_values: HashSet<FnId> = HashSet::new();
        for made in &hir.made_types {
            match &made.kind {
                hir::MadeTypeKind::Enum { variants, .. } => {
                    for variant in variants {
                        if let VariantValue::Comptime(body) = variant.value {
                            made_values.insert(body);
                        }
                    }
                }
                hir::MadeTypeKind::Struct { align, .. } => {
                    if let Some((ArrayLen::Comptime(body), _)) = align {
                        made_values.insert(*body);
                    }
                }
            }
        }
        for (id, f) in hir.fns() {
            // A `usize`, the type of what is asked for: a length, a count.
            // One written in a branch of an `if comptime` is computed by what
            // checks the code that has it (ADR 0143).
            if f.comptime == Some(Comptime::Value)
                && f.generic_of.is_none()
                && f.ret == hir::Ty::Int(hir::IntTy::Usize)
                && !made_values.contains(&id)
                && self.comptime_branch_at(f.span).is_none()
            {
                self.array_len(ArrayLen::Comptime(id));
            }
        }
        self.check_memory_map();
        self.check_chip_interrupts();
        self.check_peripherals();
        self.check_bit_structs();
        // Every body that exists is checked by now, so what the branches take
        // is known.
        for (id, f) in hir.fns() {
            if !f.has_instances() && self.in_checked_code(f.span) {
                self.check_comptime_exprs(self.own_instance(id));
            }
        }
        // Every instance made, and those that checking them makes in turn,
        // is checked and compiled as a function is, used or not (ADR 0126).
        // An instance whose provisional depth is over the limit is held. When
        // nothing is left to check, the depths computed from all the edges
        // release the held instances that are within the limit, which are
        // checked in turn; the rounds repeat until none is released. The types
        // that instances made have their members computed as well, those of
        // the instances not held (ADR 0129); computing them makes instances.
        // Holding only delays (ADR 0142): what asks for a type's members or
        // its copy condition gets them whether its instance is held or not.
        let mut next = 0;
        let mut next_made = 0;
        let mut released: Vec<InstanceId> = Vec::new();
        // The parts of a held instance (the bodies of its lengths, types and
        // `comptime` expressions) are not checked while it is held: they would
        // ask for the members of the types it makes, and so start the chains
        // that holding it stops again (ADR 0142). They are checked once, when
        // it is released.
        let mut parts_of_held: Vec<InstanceId> = Vec::new();
        loop {
            while !self.stopped {
                let id = match released.pop() {
                    Some(id) => id,
                    None if next < self.fn_instances.len() => {
                        next += 1;
                        InstanceId(next as u32 - 1)
                    }
                    None => {
                        if self.compute_pending_members(&mut next_made) {
                            continue;
                        }
                        break;
                    }
                };
                if !self.is_generic_instance(id) || self.held[id] {
                    continue;
                }
                if self.is_part_of_held(id) {
                    parts_of_held.push(id);
                } else {
                    #[cfg(test)]
                    self.loop_checks.push(id);
                    self.check_comptime_exprs(id);
                }
            }
            if self.stopped {
                break;
            }
            released = self.release_held();
            if released.is_empty() {
                break;
            }
            let (ready, waiting): (Vec<InstanceId>, Vec<InstanceId>) = parts_of_held
                .into_iter()
                .partition(|&part| !self.is_part_of_held(part));
            parts_of_held = waiting;
            // They are popped after the instances released with them.
            released.splice(0..0, ready);
            // A type whose instance was held when the cursor passed it is
            // met again.
            next_made = 0;
        }
        self.report_unused_unsafe();
        self.conclude_instances();
        self.no_instance_is_reported();
    }

    /// Type checks those of `waiting`, bodies of no generic function written
    /// in branches of `if comptime`s, whose every branch is taken: used or
    /// not, as any other body is. Checking one records the branches it takes,
    /// which may let others in. One in a branch that is not taken, or that a
    /// body holds whose check did not reach the `if`, is never checked
    /// (ADR 0143).
    fn typeck_in_taken_branches(&mut self, mut waiting: Vec<FnId>) {
        let hir = self.hir;
        loop {
            let (taken, rest): (Vec<FnId>, Vec<FnId>) = waiting
                .into_iter()
                .partition(|&id| self.in_checked_code(hir.fn_(id).span));
            if taken.is_empty() {
                return;
            }
            for id in taken {
                self.typeck_fn(id);
            }
            waiting = rest;
        }
    }

    /// A call that makes no instance has an error reported: of an argument, of
    /// a parameter's type, or of the limit on instances or on signatures (ADR
    /// 0136, 0146); or an evaluation was refused for the nesting of
    /// evaluations (ADR 0141). It is asked when nothing is left to check,
    /// which is when every error exists. The call may be left with no
    /// instance before its error is reported: a
    /// body checked while `check_all` computes the types, before the rules on
    /// a type as written, may give up an argument over what one of those
    /// reports, as a copy struct with a field that is not; and so may any body
    /// over a reference or an array that may not be made, reported after the
    /// body is walked. A silent failure would come out as an internal error in
    /// the MIR builder, which this catches earlier.
    fn no_instance_is_reported(&self) {
        debug_assert!(
            !self.no_instance || self.diags.has_errors() || self.nesting_refused(),
            "a call that makes no instance has an error reported"
        );
    }

    /// Whether `id` is a part of a held instance: the body of a length, a
    /// type or a `comptime` expression written in the code of a generic
    /// function, whose instance is held (ADR 0142). A part of a signature is
    /// never held back, and nor is any other instance. A requirement is part
    /// of a signature with the arguments of an instance (ADR 0149).
    fn is_part_of_held(&self, id: InstanceId) -> bool {
        let function = self.hir.fn_(self.instance_fn(id));
        function.generic_of.is_some()
            && function.signature_args.is_none()
            && !self.instance_def(id).queried
            && self
                .generic_instance(id)
                .is_some_and(|whole| whole != id && self.held[whole])
    }

    /// Computes the members of the first made type from number `*from` on
    /// that has none and whose instance is not held, and moves `*from` past
    /// it; `false` if there is none (ADR 0129: the loop over instances
    /// computes the members of every type its instances made, used or not).
    fn compute_pending_members(&mut self, from: &mut usize) -> bool {
        while *from < self.made_order.len() {
            let made = self.made_order[*from];
            *from += 1;
            if matches!(self.made_members(made), State::NotStarted)
                && !self
                    .made_instance(made)
                    .is_some_and(|instance| self.held[instance])
            {
                self.compute_members(made);
                return true;
            }
        }
        false
    }

    /// `ty::unused-unsafe` for the blocks of generic functions that no
    /// instance uses and whose every branch of an `if comptime` inside some
    /// instance takes, now that every instance has been checked (ADR 0127,
    /// 0143). An instance that was never checked has unknown uses, and a
    /// block it would use would be reported on a guess: an instance held for
    /// good is reported as `ty::instantiation-depth`, and the blocks of its
    /// function are left out. When a limit was reached
    /// (`ty::too-many-instances`), instances were not made either, so no
    /// function's uses are known and nothing is said of any of their blocks.
    /// A block of any other function was reported as its body was checked.
    fn report_unused_unsafe(&mut self) {
        if self.stopped {
            return;
        }
        let unknown: HashSet<FnId> = (0..self.fn_instances.len())
            .map(|index| InstanceId(index as u32))
            .filter(|&id| {
                self.is_generic_instance(id) && matches!(self.checked[id], State::NotStarted)
            })
            .map(|id| self.generic_function(id))
            .collect();
        for diag in self.unsafe_blocks.unused(&unknown) {
            self.diags.push(diag);
        }
    }

    /// Checks instance `id` and evaluates the `comptime` expressions in it,
    /// whether or not something else needed them (ADR 0029).
    fn check_comptime_exprs(&mut self, id: InstanceId) {
        let hir = self.hir;
        let f = hir.fn_(self.instance_fn(id));
        let Some(body) = &f.body else {
            return;
        };
        if !self.typeck_instance(id) || self.in_instance(id, |q| q.needs_missing_layout(id)) {
            return;
        }
        let mut inner = Vec::new();
        let mut reads_signature = false;
        body.walk_checked(self.tables[id].taken(), &mut |e| match &e.kind {
            ExprKind::Comptime(value) => inner.push(&**value),
            ExprKind::MemberQuery { query, .. } => reads_signature |= query.reads_signature(),
            _ => {}
        });
        for value in inner {
            self.comptime_value(id, value);
        }
        // A query that reads a signature, of a type known when the MIR is
        // built, is answered then (ADR 0148), which may make a signature and,
        // for its types, instances. Nothing may evaluate a type function or a
        // compile-time function, whose MIR `lower_all` would then build, too
        // late for what that makes to be checked: it is built here.
        if reads_signature && f.is_compile_time() {
            self.mir_instance(id);
        }
    }

    /// Type checks a function's own instance (`typeck_instance`).
    pub fn typeck_fn(&mut self, id: FnId) -> bool {
        self.typeck_instance(self.own_instance(id))
    }

    /// Type checks an instance, once; returns whether it had no errors.
    pub fn typeck_instance(&mut self, id: InstanceId) -> bool {
        self.needs.need(Need::Item(Item::Check(id)));
        if let State::Done(ok) = self.checked[id] {
            return ok;
        }
        self.in_instance(id, |q| q.check_instance(id))
    }

    /// `typeck_instance`, in the context of the instance's arguments.
    fn check_instance(&mut self, id: InstanceId) -> bool {
        let hir = self.hir;
        let f = hir.fn_(self.instance_fn(id));
        let what = self.describe_instance(id);
        if !self.start(Item::Check(id), f.name_span, what) {
            return false;
        }
        self.checked[id] = State::InProgress;
        let before = self.diags.len();
        // The rules on where a type may be written are part of the check of a
        // requirement, which no instance makes of them. One that is broken
        // fails it, whether or not this check is what reports it (ADR 0149).
        let breaks_a_rule = match (f.comptime, f.generic_of) {
            (Some(Comptime::Requirement), Some(generic)) => {
                ty::report_signature_types(self, generic, f.span)
            }
            _ => false,
        };
        let elsewhere = ty::check_fn(self, id, f);
        // An error found elsewhere, such as a length that failed to
        // evaluate, leaves `{error}` types here without a new diagnostic.
        // Only the code that was checked has types (ADR 0143).
        let locals = f.checked_locals(self.tables[id].taken());
        let mut poisoned = [f.ret]
            .into_iter()
            .chain(locals.into_iter().map(|(_, local)| local.ty))
            .any(|ty| self.normalize(ty) == hir::Ty::Error);
        if let Some(body) = &f.body {
            body.walk_checked(self.tables[id].taken(), &mut |e| {
                poisoned |= self.tables[id].expr_ty(e.id) == hir::Ty::Error;
            });
        }
        let ok = !breaks_a_rule && self.diags.len() - before == elsewhere && !poisoned;
        self.annotate(before, id);
        self.finish(Item::Check(id));
        self.checked[id] = State::Done(ok);
        ok
    }

    /// How diagnostics name the body of instance `id`: `describe`, with the
    /// arguments of an instance of a generic function (ADR 0126).
    pub(super) fn describe_instance(&self, id: InstanceId) -> String {
        let f = self.hir.fn_(self.instance_fn(id));
        match f.comptime {
            None if self.is_generic_instance(id) => {
                format!("the function `{}`", self.instance_name(id))
            }
            _ => describe(self, f),
        }
    }
}
