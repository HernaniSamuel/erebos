//! What the built-in queries on a type answer (ADR 0131, 0145), and the
//! types of a call of one on a member of a type (ADR 0148), whose answers
//! `query` gives.

use crate::hir::{Expr, Fn, IntTy, MemberQuery, Ty, TypeQuery};
use crate::ops::MemberAnswer;
use crate::query::Queries;

use super::Checker;
use super::copy::type_is_copy;

impl Checker<'_, '_> {
    /// The type of a call of `query` on a member of the type `ty`, which
    /// must be a value of type `type`; `index`, the number of a parameter
    /// that `fn_param` asks for, must be a `usize`. Where such a call may be
    /// is `types_at_run_time`'s to say.
    pub(super) fn member_query(
        &mut self,
        f: &Fn,
        query: MemberQuery,
        ty: &Expr,
        index: Option<&Expr>,
    ) -> Ty {
        self.check(f, ty, Some(Ty::Type));
        if let Some(index) = index {
            self.check(f, index, Some(Ty::Int(IntTy::Usize)));
        }
        match query.answer() {
            MemberAnswer::Bool => Ty::Bool,
            MemberAnswer::Type => Ty::Type,
            MemberAnswer::Count => Ty::Int(IntTy::Usize),
        }
    }
}

/// What the query `query` answers for the type `ty`, which is normalized, as
/// every type that a value of type `type` names is; `None` if it has no
/// answer: `{error}` has none, and a type whose `#[copy]` condition failed
/// has none for `is_copy` (`type_is_copy`).
///
/// The eight queries of ADR 0145 ask only what the type is: they read no
/// layout, no members of a made type and no `#[copy]` condition, so none is
/// part of a cycle, and none fails because the type reaches a failed value.
pub fn type_query(q: &mut Queries, query: TypeQuery, ty: Ty) -> Option<bool> {
    Some(match query {
        TypeQuery::Copy => return type_is_copy(q, ty),
        _ if ty == Ty::Error => return None,
        TypeQuery::Integer => matches!(ty, Ty::Int(_)),
        TypeQuery::Signed => matches!(ty, Ty::Int(int) if int.is_signed()),
        TypeQuery::Pointer => matches!(ty, Ty::Ptr(_)),
        TypeQuery::Reference => matches!(ty, Ty::Ref(_)),
        TypeQuery::Array => matches!(ty, Ty::Array(..)),
        // In Erebos the slice is the pointer or the reference (ADR 0031,
        // 0108): `[T]` by itself is no slice.
        TypeQuery::Slice => match ty {
            Ty::Ptr(ptr) => matches!(ptr.pointee, Ty::Slice(_)),
            Ty::Ref(r) => matches!(r.referent, Ty::Slice(_)),
            _ => false,
        },
        // A bit-field struct is a scalar (ADR 0059), and is none.
        TypeQuery::Struct => matches!(ty, Ty::Struct(_)),
        // `Option(T)` and `Result(T, E)` are the enums they make once
        // normalized (ADR 0139).
        TypeQuery::Enum => matches!(ty, Ty::Enum(_)),
    })
}
