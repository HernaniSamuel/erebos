//! The functions of a type: which a module sees (ADR 0050, 0113), what the
//! queries on them answer (ADR 0148), and which written types of a function a
//! query may compute.

use crate::hir::{self, FnId, LocalId, ModuleId, Visibility};
use crate::span::Span;

use super::computed::{MemberCall, NoAnswer};
use super::{Queries, contains};

/// The labels of `eval::member-query` for a function, each saying what to ask
/// first.
const NO_FN: &str = "`has_fn` is false here: ask it first, with `&&` or, for a type or a `comptime` argument, `if comptime`";
const GENERIC_FN: &str = "`is_generic_fn` is true here: ask it first, with `&&` or, for a type or a `comptime` argument, `if comptime`";
const PAST_LAST: &str = "past the last parameter: ask `fn_params` first, with `&&` or, for a type or a `comptime` argument, `if comptime`";

/// The functions of a type, and the module they are visible from (ADR 0113):
/// where the type is declared, and whether a path written in the module that
/// asks can name the type.
pub struct TypeFns<'h> {
    pub fns: &'h [FnId],
    pub module: ModuleId,
    pub reachable: bool,
}

impl<'h> Queries<'h> {
    /// The functions of the type `ty`, if it is one that can have any: a
    /// struct, a bit-field struct, an enum or a peripheral type (ADR 0113).
    /// `from` is the module that asks. They are there as soon as the type is:
    /// no members of a made type are computed (ADR 0130).
    pub fn type_fns(&self, ty: hir::Ty, from: ModuleId) -> Option<TypeFns<'h>> {
        let hir = self.hir;
        Some(match ty {
            hir::Ty::Struct(s) => {
                let def = self.struct_def(s.id);
                TypeFns {
                    fns: &def.fns,
                    module: def.module,
                    reachable: def.reachable_from(from),
                }
            }
            hir::Ty::BitStruct(s) => {
                let def = hir.bit_struct(s.id);
                TypeFns {
                    fns: &def.fns,
                    module: def.module,
                    reachable: def.reachable_from(from),
                }
            }
            // An `Option(T)` or a `Result(T, E)` has none, and is reachable
            // everywhere.
            hir::Ty::Enum(e) => {
                let def = self.enum_def(e.id);
                TypeFns {
                    fns: &def.fns,
                    module: def.module,
                    reachable: def.reachable_from(from),
                }
            }
            hir::Ty::Peripheral(p) => {
                let def = hir.peripheral_type(p.id);
                TypeFns {
                    fns: &def.fns,
                    module: def.module,
                    reachable: def.reachable_from(from),
                }
            }
            _ => return None,
        })
    }

    /// Whether the function `target` of the type `ty` is visible in `from`
    /// (ADR 0050, 0113): a private one where a private item of the type's
    /// module would be, a `pub` one wherever the type is reachable.
    pub fn fn_visible(&self, target: &hir::Fn, ty: hir::Ty, from: ModuleId) -> bool {
        let Some(type_fns) = self.type_fns(ty, from) else {
            return true;
        };
        match target.vis {
            Visibility::Private => hir::is_within(&self.hir.modules, from, type_fns.module),
            Visibility::Pub => type_fns.reachable,
        }
    }

    /// `member_query` for the queries on the functions of the type `ty`. None
    /// makes an instance or asks for a requirement of the function, and only
    /// those that give a type compute one (ADR 0148).
    pub(super) fn function_query(
        &mut self,
        call: &MemberCall,
        ty: hir::Ty,
        index: Option<u64>,
    ) -> Result<u64, NoAnswer> {
        let hir = self.hir;
        let found = self.type_fns(ty, call.module).and_then(|type_fns| {
            (type_fns.fns.iter().copied())
                .find(|&id| hir.fn_(id).name == call.name)
                .filter(|&id| self.fn_visible(hir.fn_(id), ty, call.module))
        });
        if call.query == hir::MemberQuery::HasFn {
            return Ok(u64::from(found.is_some()));
        }
        let name = call.name;
        let Some(callee) = found else {
            return Err(NoAnswer::NoMember {
                message: format!("`{ty}` has no function `{name}` visible here"),
                guard: NO_FN,
            });
        };
        let target = hir.fn_(callee);
        // The `comptime` parameters of a made type's function begin with
        // those it takes from the type, which are not its own (ADR 0130).
        let from_type = hir.made_prefix(target);
        let generic = target.comptime_params.len() > from_type;
        if call.query == hir::MemberQuery::IsGenericFn {
            return Ok(u64::from(generic));
        }
        if generic {
            return Err(NoAnswer::NoMember {
                message: format!(
                    "`{name}` of `{ty}` has `comptime` parameters, so its parameters have no types of their own"
                ),
                guard: GENERIC_FN,
            });
        }
        let count = (target.param_count - from_type) as u64;
        if call.query == hir::MemberQuery::FnParams {
            return Ok(count);
        }
        // The type asked for, and where it is written: a receiver and a
        // return type that is omitted are written nowhere.
        let (declared, written) = match index {
            Some(index) if index >= count => {
                let plural = if count == 1 { "" } else { "s" };
                return Err(NoAnswer::NoMember {
                    message: format!(
                        "`{name}` of `{ty}` has {count} parameter{plural}; parameter {index} was asked for"
                    ),
                    guard: PAST_LAST,
                });
            }
            Some(index) => {
                let local = target.local(LocalId((from_type as u64 + index) as u32));
                (local.ty, hir.param_type_spans.get(&local.span).copied())
            }
            None => (target.ret, target.ret_span),
        };
        // The types of a made type's functions are asked of the type as its
        // members are: one of them that asks is a cycle (ADR 0129, 0148).
        let members = match ty {
            hir::Ty::Struct(s) => self.struct_members(s.id),
            hir::Ty::Enum(e) => self.enum_members(e.id),
            _ => true,
        };
        if !members {
            return Err(NoAnswer::Failed);
        }
        let found = if target.made_type().is_some() {
            // A made type that has a function has the arguments that made it.
            let Some(args) = self.made_type_args(ty) else {
                return Err(NoAnswer::Failed);
            };
            self.signature_type(call.caller, callee, args, declared, written, call.at)
        } else {
            self.normalize(declared)
        };
        self.type_answer(found)
    }

    /// Where the types are written that a query may compute of the function
    /// `generic`, if it is a function of a made type with no `comptime`
    /// parameter of its own: those of the parameters in its own list, and its
    /// return type (ADR 0148). None for any other function.
    fn queried_type_spans(&self, generic: FnId) -> impl Iterator<Item = Span> {
        let hir = self.hir;
        let f = hir.fn_(generic);
        let from_type = hir.made_prefix(f);
        let queried = f.made_type().is_some() && f.comptime_params.len() == from_type;
        let params = queried.then(|| f.params().get(from_type..)).flatten();
        (params.into_iter().flatten())
            .filter_map(|param| hir.param_type_spans.get(&param.span).copied())
            .chain(f.ret_span.filter(|_| queried))
    }

    /// Whether `span` is written in a type of the function `generic` that a
    /// query may compute.
    pub(super) fn is_in_queried_type(&self, generic: FnId, span: Span) -> bool {
        (self.queried_type_spans(generic)).any(|written| contains(written, span))
    }

    /// Whether `span` is written in a type that a query may compute, of any
    /// function: what the function's instances and its signature may both
    /// report, whichever is asked for first.
    pub fn is_written_in_queried_type(&self, span: Span) -> bool {
        (self.generic_holding(span)).is_some_and(|generic| self.is_in_queried_type(generic, span))
    }
}
