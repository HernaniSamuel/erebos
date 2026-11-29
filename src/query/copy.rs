//! Whether a struct or an enum is copy, by its condition (ADR 0131).

use crate::eval::{self, Origin};
use crate::hir::{self, FnId};
use crate::layout::Composite;
use crate::span::Span;
use crate::ty;

use super::needs::Need;
use super::{Began, Item, Made, Queries, State};

impl Queries<'_> {
    /// Whether the struct or enum `composite` is copy (ADR 0096, 0131), as
    /// `copy_value` says; one whose condition failed, which was reported,
    /// counts as copy, so that nothing more is said of its uses
    /// (`ty::is_copy`).
    pub fn copy_of(&mut self, composite: Composite) -> bool {
        self.copy_value(composite).unwrap_or(true)
    }

    /// Whether the struct or enum `composite` is copy (ADR 0096, 0131): the
    /// value of its `#[copy]` condition and nothing else, computed once and
    /// kept; `false` without the attribute. `None` if the condition failed
    /// (reported, or its cause was) or cannot be computed: the type is then a
    /// failed value (ADR 0048). `Option(T)` and `Result(T, E)` are no special
    /// case: their condition is the one written in `core`, evaluated with their
    /// arguments (ADR 0139). It does not special-case an enum without payloads
    /// (copy whatever it says): `ty::is_copy` does, and does not ask.
    ///
    /// It takes `&mut self` for what the question needs: the members of a made
    /// type are computed first, its condition with them (ADR 0129, 0131), and
    /// the condition is evaluated. A condition asked while it is being
    /// evaluated is `ty::cycle` (`start`).
    pub fn copy_value(&mut self, composite: Composite) -> Option<bool> {
        if let Some(made) = self.made_of(composite)
            && matches!(self.made_members(made), State::NotStarted)
            && !self.try_compute_members(made)
        {
            return None;
        }
        // A condition that is written needs evaluating; one known is no
        // evaluation (ADR 0141).
        if let Some(hir::CopyAttr {
            cond: hir::CopyCond::Comptime(_),
            ..
        }) = self.copy_attr(composite)
        {
            self.needs.need(Need::Item(Item::Copy(composite)));
        }
        match self.copy_state(composite) {
            State::Done(copy) => copy,
            State::InProgress => {
                // Asked again while it is evaluated: a cycle, reported.
                if let Some(hir::CopyAttr {
                    cond: hir::CopyCond::Comptime(body),
                    ..
                }) = self.copy_attr(composite)
                {
                    let (span, what) = self.copy_item(composite, body);
                    self.start(Item::Copy(composite), span, what);
                }
                None
            }
            State::NotStarted => self.compute_copy(composite),
        }
    }

    /// The struct or enum that a function made, if `composite` is one.
    pub(super) fn made_of(&self, composite: Composite) -> Option<Made> {
        match composite {
            Composite::Struct(id) => self.made_index(id).map(Made::Struct),
            Composite::Enum(id) => self.made_enum_index(id).map(Made::Enum),
        }
    }

    fn copy_state(&self, composite: Composite) -> State<Option<bool>> {
        match composite {
            Composite::Struct(id) => self.struct_copies[id.0 as usize],
            Composite::Enum(id) => self.enum_copies[id.0 as usize],
        }
    }

    fn set_copy_state(&mut self, composite: Composite, state: State<Option<bool>>) {
        match composite {
            Composite::Struct(id) => self.struct_copies[id.0 as usize] = state,
            Composite::Enum(id) => self.enum_copies[id.0 as usize] = state,
        }
    }

    /// The `#[copy]` of the struct or enum `composite`, if it has one.
    pub fn copy_attr(&self, composite: Composite) -> Option<hir::CopyAttr> {
        match composite {
            Composite::Struct(id) => self.struct_def(id).copy,
            Composite::Enum(id) => self.enum_def(id).copy,
        }
    }

    /// Where the condition `body` of `composite` is written, and how a cycle
    /// names it.
    fn copy_item(&self, composite: Composite, body: FnId) -> (Span, String) {
        let name = match composite {
            Composite::Struct(id) => &self.struct_def(id).name,
            Composite::Enum(id) => &self.enum_def(id).name,
        };
        (self.hir.fn_(body).span, format!("whether `{name}` is copy"))
    }

    /// Computes the condition of `composite`, which has not been (`copy_value`).
    fn compute_copy(&mut self, composite: Composite) -> Option<bool> {
        let value = match self.copy_attr(composite).map(|attr| attr.cond) {
            None => Some(false),
            Some(hir::CopyCond::Known(value)) => Some(value),
            // A refusal, `None` here, is no result to remember (ADR 0141).
            Some(hir::CopyCond::Comptime(body)) => self.evaluate_copy(composite, body)?,
        };
        self.set_copy_state(composite, State::Done(value));
        value
    }

    /// Evaluates the condition `body` of `composite`, in the instance that made
    /// the type if a function did (ADR 0131), held or not (ADR 0142).
    /// `Some(None)` if it failed; `None` if the evaluation was refused for the
    /// nesting of evaluations (ADR 0141), which is no result to remember.
    fn evaluate_copy(&mut self, composite: Composite, body: FnId) -> Option<Option<bool>> {
        let made = self.made_of(composite);
        let instance = made.and_then(|made| self.made_instance(made));
        let (span, what) = self.copy_item(composite, body);
        match self.begin(Item::Copy(composite), Some(span), what) {
            Began::Started => {}
            Began::Cycle => return Some(None),
            Began::Refused => return None,
        }
        self.set_copy_state(composite, State::InProgress);
        let before = self.diags.len();
        let args = match (instance, composite) {
            (Some(instance), _) => self.instance_def(instance).args.clone(),
            // `Option(T)` and `Result(T, E)`: no instance made them, and the
            // arguments of the function are the types they were made of
            // (ADR 0139).
            (None, Composite::Enum(id)) if self.builtin_enum(id).is_some() => {
                self.core_enum_args(id)
            }
            _ => Vec::new(),
        };
        let origin = Origin {
            what: "the condition of `#[copy]`".to_owned(),
            span,
        };
        let value = self.with_args(args, |q| {
            let key = q.body_key(body)?;
            let body = q.mir_instance(key)?;
            eval::evaluate(q, body, origin)
        });
        if let Some(instance) = instance {
            self.annotate(before, instance);
        }
        self.finish(Item::Copy(composite));
        Some(value.and_then(|value| value.bytes.first().map(|&byte| byte != 0)))
    }

    /// Whether the type that the number `value` names is copy, as `is_copy`
    /// answers (ADR 0131); `None` if it has no answer (`ty::type_is_copy`).
    pub fn type_is_copy(&mut self, value: u64) -> Option<bool> {
        let ty = self.type_of_value(value);
        ty::type_is_copy(self, ty)
    }
}
