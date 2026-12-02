//! Checking places (ADR 0021): what an expression names in memory, through
//! pointers, fields and registers (ADR 0058), whether it may be written,
//! and `&raw const` / `&raw mut`.

use crate::diag::Diagnostic;
use crate::hir::{
    self, AccessMode, BitStructTy, EnumTy, Expr, ExprKind, Fn, Hir, IntTy, ModuleId, PeripheralTy,
    PeripheralTypeId, Ty,
};
use crate::query::Queries;
use crate::span::Span;
use crate::target;

use super::reference::is_reference;
use super::{
    Checker, Immutable, NeverHelp, PlaceInfo, Register, never_in_memory, payload_values_help,
    whole_peripheral, whole_slice,
};

impl Checker<'_, '_> {
    /// The place a pointer or reference of type `ty` leads to, for `*` and
    /// `[]` (a reference only for `*`: the base of a field or an index is
    /// dereferenced by `dereferenced`, ADR 0105, 0114). A pointer of type `!`
    /// is never computed, so neither is the place.
    /// What a slice, raw or a reference, leads to is a place of type `[T]`,
    /// which can only be indexed, borrowed or passed to `&raw` (ADR 0031,
    /// 0108).
    fn through_pointer(&mut self, ty: Ty, pointer: &Expr, error: Diagnostic) -> PlaceInfo {
        match ty {
            Ty::Ptr(ptr) => PlaceInfo::through(ptr, pointer.span),
            Ty::Ref(r) => PlaceInfo::through_ref(r, pointer.span),
            Ty::Never => PlaceInfo {
                ty: Ty::Never,
                ..PlaceInfo::ERROR
            },
            Ty::Error => PlaceInfo::ERROR,
            _ => {
                self.q.diags.push(error);
                PlaceInfo::ERROR
            }
        }
    }

    /// Checks a read or write of a place, as `kind` says: `ReadWrite` for a
    /// compound assignment. A volatile access is exactly one instruction
    /// (ADR 0023), so it cannot be wider than the target's widest access,
    /// nor a whole aggregate. A register is volatile too, and must allow
    /// the access (ADR 0058), an assignment to one of its fields reading it
    /// as well (ADR 0060); its type was checked with its peripheral
    /// type, so it gets no volatile checks of its own. A bit field is
    /// accessed with the whole value of its bit-field struct, which the
    /// volatile checks see (ADR 0059).
    ///
    /// `expr` is the place expression: in a volatile place, the access mode
    /// of the bit field it names is checked too (ADR 0065).
    pub(super) fn access(&mut self, place: &PlaceInfo, expr: &Expr, kind: AccessMode) {
        let volatile = place.register.is_some() || place.volatile;
        let field = if volatile {
            self.field_mode(expr, kind)
        } else {
            None
        };
        self.access_place(place, expr.span, kind, field);
    }

    /// `access` with the mode of the bit field already decided: `None` for
    /// the base of an index, which is read to be indexed, not as the field
    /// (ADR 0065).
    fn access_place(
        &mut self,
        place: &PlaceInfo,
        span: Span,
        kind: AccessMode,
        field: Option<FieldMode>,
    ) {
        if let Some(register) = place.register {
            let field_assignment = place.bit_field.is_some() && kind == AccessMode::Write;
            self.register_access(register, span, kind, field_assignment, field);
            return;
        }
        if let Some(field) = field {
            let diag = field.diagnostic(span, kind);
            self.q.diags.push(diag);
        }
        let whole = PlaceInfo {
            ty: place.bit_field.map_or(place.ty, Ty::BitStruct),
            ..*place
        };
        let place = &whole;
        let volatile = place.volatile;
        if volatile && !place.ty.is_aggregate() && self.may_be_misaligned(place) {
            self.q.diags.push(
                Diagnostic::error(
                    "ty::volatile-packed-field",
                    format!("a volatile `{}` here may be misaligned", place.ty),
                )
                .label(span, "reached through a field of a `#[packed]` struct")
                .help("it would be split into several accesses; register blocks use the default layout, with explicit padding fields (ADR 0022, 0023)"),
            );
        }
        if volatile && place.ty.slice_elem().is_some() {
            self.q.diags.push(
                Diagnostic::error(
                    "ty::volatile-aggregate",
                    format!("a volatile `{}` cannot be accessed as a whole", place.ty),
                )
                .label(span, "a slice is an address and a length, two accesses")
                .help("a slice is an aggregate, whose bus accesses would be up to the compiler (ADR 0023, 0031)"),
            );
        } else if volatile && place.ty.is_aggregate() {
            // An enum with payloads has no fields to access (ADR 0039).
            let (label, help) = match place.ty {
                Ty::Enum(_) => (
                    "an enum with payloads is an aggregate, without fields to access one at a time",
                    "the width and number of the bus accesses would be up to the compiler; device registers are described with structs, integers and enums without payloads (ADR 0023, 0039)",
                ),
                _ => (
                    "access its elements or fields one at a time",
                    "the width and number of the bus accesses would be up to the compiler (ADR 0023)",
                ),
            };
            self.q.diags.push(
                Diagnostic::error(
                    "ty::volatile-aggregate",
                    format!("a volatile `{}` cannot be accessed as a whole", place.ty),
                )
                .label(span, label)
                .help(help),
            );
        }
        // An enum without payloads and a bit-field struct are accessed as
        // their integer types (ADR 0023, 0035, 0059).
        if let (
            true,
            Ty::Int(int)
            | Ty::Enum(EnumTy {
                int,
                payloads: false,
                ..
            })
            | Ty::BitStruct(BitStructTy { int, .. }),
        ) = (volatile, place.ty)
            && int.bits() > target::WIDEST_ACCESS_BITS
        {
            let half = target::WIDEST_ACCESS_BITS;
            // Nothing converts to an enum (ADR 0035), so its halves would
            // not make one.
            let help = match place.ty {
                Ty::Enum(_) => format!(
                    "an enum is accessed as its integer type, `{int}`; declare it on an integer type of at most {half} bits if its values fit (ADR 0023, 0035)"
                ),
                // Its halves would not make one either: it converts only
                // from its own integer type (ADR 0059).
                Ty::BitStruct(_) => format!(
                    "a bit-field struct is accessed as its integer type, `{int}`, with all its fields at once; declare it on an integer type of at most {half} bits, or split its fields between two such structs (ADR 0023, 0059)"
                ),
                _ => format!(
                    "access it as `u{half}` halves, in the order the device needs (ADR 0023)"
                ),
            };
            self.q.diags.push(
                Diagnostic::error(
                    "ty::volatile-too-wide",
                    format!(
                        "a volatile `{}` cannot be accessed in one instruction",
                        place.ty
                    ),
                )
                .label(span, format!("the widest single access is {half} bits"))
                .help(help),
            );
        }
    }

    /// `ty::peripheral-by-value` for the register array or cluster array
    /// `register`, `accessed` whole at `span`: its elements are reached one
    /// at a time (ADR 0064).
    pub(super) fn whole_entry(&self, register: Register, span: Span, accessed: &str) -> Diagnostic {
        let def = self.hir.peripheral_type(register.id);
        let entry = &def.entries[register.index];
        let (what, help) = if entry.is_cluster() {
            (
                "cluster array",
                format!(
                    "index it and name a register of the element, as in `P.{0}[i].NAME`, or take the address of an element, `&raw mut P.{0}[i]` (ADR 0064)",
                    entry.name
                ),
            )
        } else {
            (
                "register array",
                format!(
                    "index it to reach one register, as in `P.{}[i]` (ADR 0064)",
                    entry.name
                ),
            )
        };
        Diagnostic::error(
            "ty::peripheral-by-value",
            format!("the {what} `{}` of `{}` is no value", entry.name, def.path),
        )
        .label(span, format!("an array, {accessed} as a whole"))
        .label(entry.span, format!("declared as a {what}"))
        .help(help)
    }

    /// Checks that `register`, accessed at `span` as `kind` says, allows
    /// it: a `write` register is never read and a `read` one never written,
    /// and a compound assignment does both (ADR 0058), as does a
    /// `field_assignment`, an assignment to one of its bit fields, which
    /// reads the register to keep its other bits (ADR 0060).
    ///
    /// `field` is the bit field accessed, if its mode forbids the access
    /// (ADR 0065): when the register forbids it with the same code, one
    /// diagnostic labels both.
    fn register_access(
        &mut self,
        register: Register,
        span: Span,
        kind: AccessMode,
        field_assignment: bool,
        mut field: Option<FieldMode>,
    ) {
        let def = self.hir.peripheral_type(register.id);
        let reg = &def.entries[register.index];
        let reads = field_assignment || !matches!(kind, AccessMode::Write);
        let writes = !matches!(kind, AccessMode::Read);
        let label = match kind {
            AccessMode::Read => "read here",
            AccessMode::Write if field_assignment => "read and written by this field assignment",
            AccessMode::Write => "written here",
            AccessMode::ReadWrite => "read and written by this compound assignment",
        };
        if reads && reg.access() == Some(AccessMode::Write) {
            let both = field.take_if(|f| f.code == "ty::read-of-write-only");
            let help = if field_assignment {
                "a field assignment reads the register to keep its other bits, and a `write` register is never read: assign it a whole value, as a literal with `..`; declare it `read write` if the device also lets it be read (ADR 0058, 0060)"
            } else {
                "a `write` register can only be assigned with `=`, since a compound assignment reads it first; declare it `read write` if the device also lets it be read (ADR 0058)"
            };
            let mut diag = Diagnostic::error(
                "ty::read-of-write-only",
                match &both {
                    Some(f) => format!(
                        "the register `{}` of `{}` and its field `{}` are write-only",
                        reg.name, def.path, f.name
                    ),
                    None => format!(
                        "the register `{}` of `{}` is write-only",
                        reg.name, def.path
                    ),
                },
            )
            .label(span, label)
            .label(reg.span, "declared `write`");
            let mut help = help.to_string();
            if let Some(f) = both {
                diag = diag.label(f.span, "the field is declared `write` too");
                help.push_str(
                    "; the field is `write` too, so fixing one cause leaves the other (ADR 0065)",
                );
            }
            self.q.diags.push(diag.help(help));
        }
        if writes && reg.access() == Some(AccessMode::Read) {
            let both = field.take_if(|f| f.code == "ty::write-to-read-only");
            let mut diag = Diagnostic::error(
                "ty::write-to-read-only",
                match &both {
                    Some(f) => format!(
                        "the register `{}` of `{}` and its field `{}` are read-only",
                        reg.name, def.path, f.name
                    ),
                    None => format!("the register `{}` of `{}` is read-only", reg.name, def.path),
                },
            )
            .label(span, label)
            .label(reg.span, "declared `read`");
            let mut help = String::from(
                "a `read` register can only be read; declare it `read write` if the device also lets it be written (ADR 0058)",
            );
            if let Some(f) = both {
                diag = diag.label(f.span, "the field is declared `read` too");
                help.push_str(
                    "; the field is `read` too, so fixing one cause leaves the other (ADR 0065)",
                );
            }
            self.q.diags.push(diag.help(help));
        }
        if let Some(field) = field {
            let diag = field.diagnostic(span, kind);
            self.q.diags.push(diag);
        }
    }

    /// The mode of the bit field `expr` names, if it forbids accessing it
    /// as `kind` says (ADR 0065): a `read` field is not written, a `write`
    /// one not read, a compound assignment doing both. Only asked for
    /// volatile places.
    fn field_mode(&self, expr: &Expr, kind: AccessMode) -> Option<FieldMode> {
        let (s, index) = self.q.tables[self.instance].bit_field(expr.id)?;
        let def = self.hir.bit_struct(s);
        let field = &def.fields[index as usize];
        let (mode, span) = field.access?;
        let code = match (mode, kind) {
            (AccessMode::Read, AccessMode::Write | AccessMode::ReadWrite) => {
                "ty::write-to-read-only"
            }
            (AccessMode::Write, AccessMode::Read | AccessMode::ReadWrite) => {
                "ty::read-of-write-only"
            }
            _ => return None,
        };
        Some(FieldMode {
            code,
            name: field.name.clone(),
            owner: def.path.clone(),
            mode,
            span,
        })
    }

    /// Types a place expression: a local, a static, a peripheral, a byte
    /// string, `*pointer`, `base[index]`, `base.field` or `base.register`.
    /// Returns `None`, having typed nothing, if `expr` is not a place.
    pub(super) fn place_info(&mut self, f: &Fn, expr: &Expr) -> Option<PlaceInfo> {
        let info = match &expr.kind {
            ExprKind::Local(id) => {
                let local = f.local(*id);
                PlaceInfo {
                    ty: self.norm(local.ty),
                    immutable: (!local.mutable).then_some(Immutable::Local(*id)),
                    via_ptr: false,
                    volatile: false,
                    misaligned: false,
                    constant: false,
                    register: None,
                    bit_field: None,
                    via_ref: false,
                }
            }
            ExprKind::ByteString(bytes) => PlaceInfo {
                ty: Ty::array(Ty::Int(IntTy::U8), bytes.len() as u64),
                immutable: Some(Immutable::ByteString(expr.span)),
                via_ptr: false,
                volatile: false,
                misaligned: false,
                constant: false,
                register: None,
                bit_field: None,
                via_ref: false,
            },
            ExprKind::Static(id) => {
                let def = self.hir.static_(*id);
                PlaceInfo {
                    // A static of a reference type was reported at its type;
                    // its uses report nothing more (ADR 0105).
                    ty: match self.norm(def.ty) {
                        ty if is_reference(ty) => Ty::Error,
                        ty => ty,
                    },
                    immutable: (!def.mutable).then_some(Immutable::Static(*id)),
                    via_ptr: false,
                    volatile: false,
                    misaligned: false,
                    constant: false,
                    register: None,
                    bit_field: None,
                    via_ref: false,
                }
            }
            // Not `mut`: what may be written is its registers' business, so
            // `&raw mut` of it is allowed (ADR 0058).
            ExprKind::Peripheral(id) => PlaceInfo {
                ty: self.hir.peripheral(*id).ty,
                immutable: None,
                via_ptr: false,
                volatile: false,
                misaligned: false,
                constant: false,
                register: None,
                bit_field: None,
                via_ref: false,
            },
            ExprKind::Deref(pointer) => {
                let ty = self.check(f, pointer, None);
                let error = Diagnostic::error(
                    "ty::deref-non-pointer",
                    format!("cannot dereference `{ty}`"),
                )
                .label(pointer.span, "not a pointer or a reference");
                self.through_pointer(ty, pointer, error)
            }
            ExprKind::Field(base, name, name_span) => {
                let (ty, base_place) = self.base(f, base);
                // `r.f` is `(*r).f` (ADR 0114): the field of what `r` refers
                // to, which must have fields.
                if let Ty::Ref(r) = ty {
                    let (referent, base_place) = self.dereferenced(base, r);
                    match referent {
                        Ty::Struct(_)
                        | Ty::BitStruct(_)
                        | Ty::Peripheral(_)
                        | Ty::Never
                        | Ty::Error => self.field(f, expr, referent, base_place, name, *name_span),
                        other => {
                            self.no_fields(other, name, *name_span, Some((base.span, ty)));
                            PlaceInfo::ERROR
                        }
                    }
                } else {
                    self.field(f, expr, ty, base_place, name, *name_span)
                }
            }
            ExprKind::Index(base, index, _) => {
                // An array is indexed where it is; anything else is read as
                // a value, which must be a pointer.
                let mut base_place = self.place_info(f, base);
                let mut ty = match base_place {
                    Some(info) => info.ty,
                    None => self.check(f, base, None),
                };
                // `r[i]` is `(*r)[i]` (ADR 0114), indexing what `r` refers to.
                let mut reached = None;
                if let Ty::Ref(r) = ty {
                    reached = Some(ty);
                    let (referent, place) = self.dereferenced(base, r);
                    ty = referent;
                    base_place = Some(place);
                }
                self.check(f, index, Some(Ty::Int(IntTy::Usize)));
                if let Ty::Array(elem, _) = ty {
                    let base_place = base_place.unwrap_or_else(|| PlaceInfo::temporary(ty, base));
                    let mut info = PlaceInfo {
                        ty: *elem,
                        ..base_place
                    };
                    // An array that is a register is an entry of a peripheral
                    // type (ADR 0064). Its element is a register, or, for a
                    // cluster array, a cluster, which is no register.
                    if base_place.register.is_some() {
                        self.q.tables[self.instance].entry_accesses.insert(expr.id);
                        if matches!(*elem, Ty::Peripheral(_)) {
                            info.register = None;
                        }
                    }
                    info
                } else if let (Ty::Slice(elem), Some(base_place)) = (ty, base_place) {
                    // `(*s)[i]`, checked against the length (ADR 0031): the
                    // element is reached through the slice, so it is
                    // volatile if the slice is.
                    if self.q.layout_of(*elem).is_none() {
                        self.too_large(
                            *elem,
                            base.span,
                            "the distance between elements does not fit in the address space",
                        );
                    }
                    PlaceInfo {
                        ty: *elem,
                        ..base_place
                    }
                } else if let Ty::Ptr(ptr) = ty
                    && let Ty::Slice(elem) = *ptr.pointee
                {
                    if let Some(info) = base_place {
                        self.access_place(&info, base.span, AccessMode::Read, None);
                    }
                    // Indexing a pointer steps over whole pointees, and `[T]`
                    // has no size (ADR 0021, 0031).
                    let first = Ty::ptr(ptr.mutable, ptr.volatile, *elem);
                    self.q.diags.push(
                        Diagnostic::error(
                            "ty::slice-pointer-index",
                            format!("cannot index the slice `{ty}` itself"),
                        )
                        .label(base.span, "a slice, not a pointer to its elements")
                        .help(format!(
                            "index what it points to, checked against its length: `(*s)[i]`; or, unchecked, a pointer to its first element: `(s as {first})[i]` (ADR 0031)"
                        )),
                    );
                    PlaceInfo::ERROR
                } else if let Ty::Ptr(ptr) = ty
                    && let Ty::Peripheral(_) = *ptr.pointee
                {
                    if let Some(info) = base_place {
                        self.access_place(&info, base.span, AccessMode::Read, None);
                    }
                    // Indexing steps over whole pointees, and a peripheral
                    // type has no size (ADR 0058).
                    self.q.diags.push(
                        Diagnostic::error(
                            "ty::peripheral-index",
                            format!("cannot index `{ty}`, a pointer to a peripheral type"),
                        )
                        .label(base.span, format!("`{}` has no size, so no stride", ptr.pointee))
                        .help(format!(
                            "a pointer to a peripheral type reaches one device, whose registers are reached as in `(*u).NAME`; for another device of type `{}`, use a pointer to it (ADR 0058)",
                            ptr.pointee
                        )),
                    );
                    PlaceInfo::ERROR
                } else {
                    // A peripheral is not read to be indexed: it is no
                    // value, and no array either.
                    // Nor is a register, which holds an integer: it is not
                    // read to be reported as no array.
                    if let Some(info) = base_place
                        && !matches!(info.ty, Ty::Peripheral(_))
                        && info.register.is_none()
                    {
                        self.access_place(&info, base.span, AccessMode::Read, None);
                    }
                    if let Ty::Ptr(ptr) = ty
                        && self.q.layout_of(*ptr.pointee).is_none()
                    {
                        self.too_large(
                            *ptr.pointee,
                            base.span,
                            "the distance between elements does not fit in the address space",
                        );
                    }
                    let error = Diagnostic::error(
                        "ty::cannot-index",
                        format!("cannot index a value of type `{ty}`"),
                    );
                    let error = match reached {
                        Some(reference) => error.label(
                            base.span,
                            format!("`{ty}`, reached through this `{reference}`, is not an array or a pointer"),
                        ),
                        None => error.label(base.span, "not an array or a pointer"),
                    };
                    // Unchecked, as in C (ADR 0021).
                    self.through_pointer(ty, base, error)
                }
            }
            ExprKind::Subslice { base, from, to, .. } => {
                self.subslice(f, base, from.as_deref(), to.as_deref())
            }
            _ => return None,
        };
        self.q.tables[self.instance]
            .expr_types
            .insert(expr.id, info.ty);
        Some(info)
    }

    /// `base[from..to]`, `base[from..]` or `base[..to]` (ADR 0108): the place
    /// of type `[T]` that is part of the array or slice `base`. It is
    /// reached as an element is, so it is written, borrowed and volatile as
    /// the base says; the bounds are `usize`. Anything else cannot have a
    /// range taken of it.
    fn subslice(
        &mut self,
        f: &Fn,
        base: &Expr,
        from: Option<&Expr>,
        to: Option<&Expr>,
    ) -> PlaceInfo {
        let mut base_place = self.place_info(f, base);
        let mut ty = match base_place {
            Some(info) => info.ty,
            None => self.check(f, base, None),
        };
        // `r[a..b]` is `(*r)[a..b]` (ADR 0114).
        let mut reached = None;
        if let Ty::Ref(r) = ty {
            reached = Some(ty);
            let (referent, place) = self.dereferenced(base, r);
            ty = referent;
            base_place = Some(place);
        }
        for bound in [from, to].into_iter().flatten() {
            self.check(f, bound, Some(Ty::Int(IntTy::Usize)));
        }
        match (ty, base_place) {
            // A register array is reached one entry at a time (ADR 0064): a
            // range of it has no address, and no place to index.
            (Ty::Array(..), Some(info)) if info.register.is_some() => {
                self.has_address(base, &info, "a range");
                PlaceInfo::ERROR
            }
            (Ty::Array(elem, _), _) => {
                let base_place = base_place.unwrap_or_else(|| PlaceInfo::temporary(ty, base));
                PlaceInfo {
                    ty: Ty::slice(*elem),
                    ..base_place
                }
            }
            // `(*s)[a..b]` or `(*s)[a..b][c..d]`: part of the slice, reached
            // through its pointer or reference, so volatile if that is.
            (Ty::Slice(elem), Some(base_place)) => {
                if self.q.layout_of(*elem).is_none() {
                    self.too_large(
                        *elem,
                        base.span,
                        "the distance between elements does not fit in the address space",
                    );
                }
                PlaceInfo {
                    ty: Ty::slice(*elem),
                    ..base_place
                }
            }
            (Ty::Error, _) => PlaceInfo::ERROR,
            (Ty::Never, _) => PlaceInfo {
                ty: Ty::Never,
                ..PlaceInfo::ERROR
            },
            _ => {
                // The value is read to be reported as no array: not a
                // peripheral or a register, which are not read (as for an
                // index).
                if let Some(info) = base_place
                    && !matches!(info.ty, Ty::Peripheral(_))
                    && info.register.is_none()
                {
                    self.access_place(&info, base.span, AccessMode::Read, None);
                }
                self.q.diags.push(range_of_no_array(ty, base, reached));
                PlaceInfo::ERROR
            }
        }
    }

    /// The type of the base of a field access, of indexing, or the receiver
    /// of a method call, and its place: its own if it is a place expression,
    /// or else a temporary holding its value.
    pub(super) fn base(&mut self, f: &Fn, base: &Expr) -> (Ty, PlaceInfo) {
        match self.place_info(f, base) {
            Some(info) => (info.ty, info),
            None => {
                let ty = self.check(f, base, None);
                (ty, PlaceInfo::temporary(ty, base))
            }
        }
    }

    /// The base `base` of a field, an index or a range in an index, or the
    /// receiver of a method call, of the reference type `r`, dereferenced
    /// there (ADR 0114): the type of what it refers to, and the place
    /// `(*base)`, with its mutability and volatility. It reads nothing: the
    /// base is only recorded in `Tables::derefed` for MIR building. A
    /// reference to a reference refers to `{error}`: the nested reference was
    /// reported as `ty::reference-position`, where it was written or made.
    pub(super) fn dereferenced(&mut self, base: &Expr, r: hir::Ref) -> (Ty, PlaceInfo) {
        self.q.tables[self.instance].derefed.insert(base.id);
        let mut place = PlaceInfo::through_ref(r, base.span);
        if is_reference(place.ty) {
            place.ty = Ty::Error;
        }
        (place.ty, place)
    }

    /// `ty::no-fields`: a value of type `other` has no field `name`, named at
    /// `name_span`. `reached` is the base and the type of the reference it
    /// was reached through, if it was (ADR 0114).
    fn no_fields(&mut self, other: Ty, name: &str, name_span: Span, reached: Option<(Span, Ty)>) {
        let mut diag = Diagnostic::error("ty::no-fields", format!("`{other}` has no fields"))
            .label(name_span, "no such field");
        if let Some((base, reference)) = reached {
            diag = diag.label(
                base,
                format!("`{other}`, reached through this `{reference}`"),
            );
        }
        if let Ty::Ptr(ptr) = other
            && let Ty::Struct(_) | Ty::BitStruct(_) | Ty::Peripheral(_) = *ptr.pointee
        {
            diag = diag.help(format!(
                "dereference the pointer first: `(*p).{name}` (ADR 0021)"
            ));
        }
        if (other.slice_elem().is_some() || matches!(other, Ty::Slice(_))) && name == "len" {
            diag = diag.help("the length of a slice `s` is `len(s)` (ADR 0031)");
        }
        self.q.diags.push(payload_values_help(diag, other));
    }

    /// `base.name`, where `base` has type `ty` and place `base_place`, in
    /// the body `f`, whose module must see the field (ADR 0050), or the
    /// register if `ty` is a peripheral type (ADR 0058).
    pub(super) fn field(
        &mut self,
        f: &Fn,
        expr: &Expr,
        ty: Ty,
        base_place: PlaceInfo,
        name: &str,
        name_span: Span,
    ) -> PlaceInfo {
        let s = match ty {
            Ty::Struct(s) => s,
            Ty::BitStruct(s) => return self.bit_field(f, expr, s, base_place, name, name_span),
            Ty::Never => {
                return PlaceInfo {
                    ty: Ty::Never,
                    ..PlaceInfo::ERROR
                };
            }
            Ty::Error => return PlaceInfo::ERROR,
            Ty::Peripheral(p) => return self.register(f, expr, p, base_place, name, name_span),
            other => {
                self.no_fields(other, name, name_span, None);
                return PlaceInfo::ERROR;
            }
        };
        let def = self.q.struct_def(s.id);
        let fields = Fields::of_struct(self.q, s.id, f.module);
        let Some(index) = self.named_field(&fields, name, name_span) else {
            return PlaceInfo::ERROR;
        };
        self.q.tables[self.instance]
            .fields
            .insert(expr.id, index as u32);
        PlaceInfo {
            ty: self.norm(def.fields[index].ty),
            misaligned: base_place.misaligned || def.packed,
            ..base_place
        }
    }

    /// The index of the field `name` of `fields`, named at `name_span`:
    /// `ty::unknown-field` if there is none, and `ty::private-field` if the
    /// module the fields are named in does not see it (ADR 0050). A field
    /// that is not visible is still the one named, so nothing more is
    /// reported about it.
    fn named_field(&mut self, fields: &Fields, name: &str, name_span: Span) -> Option<usize> {
        let Some(index) = fields.fields.iter().position(|field| field.name == name) else {
            self.q.diags.push(unknown_field(fields, name, name_span));
            return None;
        };
        if !fields.fields[index].visible {
            self.q
                .diags
                .push(private_field(self.hir, fields, index, name_span));
        }
        Some(index)
    }

    /// `base.name`, where `base` is a value of the bit-field struct `s` at
    /// `base_place` (ADR 0059): the field `name`, which the module of `f`
    /// must see, as any field (ADR 0050). The place is the field, of its
    /// type, read and written with the whole value: it can be written
    /// where `base_place` can, and has no address.
    fn bit_field(
        &mut self,
        f: &Fn,
        expr: &Expr,
        s: BitStructTy,
        base_place: PlaceInfo,
        name: &str,
        name_span: Span,
    ) -> PlaceInfo {
        let hir = self.hir;
        let fields = Fields::of_bit_struct(hir, s.id, f.module);
        let Some(index) = self.named_field(&fields, name, name_span) else {
            return PlaceInfo::ERROR;
        };
        self.q.tables[self.instance]
            .bit_fields
            .insert(expr.id, (s.id, index as u32));
        PlaceInfo {
            ty: self.norm(hir.bit_struct(s.id).fields[index].ty),
            bit_field: Some(s),
            ..base_place
        }
    }

    /// `offset_of(S, name)` where `S` is the bit-field struct `s`: a bit
    /// field has bits, not a byte offset (ADR 0059). An unknown or private
    /// field is reported as for any `offset_of`.
    pub(super) fn bit_field_offset(&mut self, f: &Fn, s: BitStructTy, name: &str, name_span: Span) {
        let hir = self.hir;
        let fields = Fields::of_bit_struct(hir, s.id, f.module);
        let Some(index) = self.named_field(&fields, name, name_span) else {
            return;
        };
        let field = &hir.bit_struct(s.id).fields[index];
        self.q.diags.push(
            Diagnostic::error(
                "ty::bit-field-offset",
                format!("the field `{name}` of `{}` has no byte offset", s.name),
            )
            .label(name_span, "a bit field")
            .label(field.bits_span(), format!("its bits in `{}`", s.int))
            .help(format!(
                "a field of a bit-field struct is a range of bits of its `{}`, not a place in memory; the struct's size and alignment are its integer's (ADR 0059)",
                s.int
            )),
        );
    }

    /// `base.name`, where `base` is a place of the peripheral type `p`,
    /// reached from a peripheral or through a pointer (ADR 0058): the
    /// register `name`, which the module of `f` must see, as a field
    /// (ADR 0050). The place is the register, of its type, with the
    /// mutability of `base_place`: through a `*const` pointer it cannot be
    /// written. A register array is the place of its array type with the
    /// register set, reached only through an index; a cluster is a place of
    /// its peripheral type with none, or of an array of it with one
    /// (ADR 0064).
    fn register(
        &mut self,
        f: &Fn,
        expr: &Expr,
        p: PeripheralTy,
        base_place: PlaceInfo,
        name: &str,
        name_span: Span,
    ) -> PlaceInfo {
        let hir = self.hir;
        let def = hir.peripheral_type(p.id);
        let Some(index) = def.entries.iter().position(|reg| reg.name == name) else {
            self.q
                .diags
                .push(unknown_register(hir, p.id, name, name_span, f.module));
            return PlaceInfo::ERROR;
        };
        // A register that is not visible is still the one named, so nothing
        // more is reported about it.
        if !hir.register_visible(p.id, index, f.module) {
            self.q
                .diags
                .push(private_register(hir, p.id, index, f.module, name_span));
        }
        let entry = &def.entries[index];
        let ty = self.norm(entry.ty);
        self.q.tables[self.instance]
            .fields
            .insert(expr.id, index as u32);
        let array = matches!(ty, Ty::Array(..));
        if entry.is_cluster() || array {
            self.q.tables[self.instance].entry_accesses.insert(expr.id);
        }
        // A cluster is a place of its peripheral type, whose registers are
        // reached through it, or an array of them. An array of registers or of
        // clusters still names the entry, so that it is neither read whole
        // nor has its address taken, until indexed (ADR 0064). A single
        // cluster's address may be taken: it names no register.
        let register = if entry.is_cluster() && !array {
            None
        } else {
            Some(Register { id: p.id, index })
        };
        if entry.is_cluster() && ty == Ty::Error {
            return PlaceInfo::ERROR;
        }
        PlaceInfo {
            ty,
            misaligned: false,
            register,
            ..base_place
        }
    }

    /// Checks `expr`, written where a place is needed and found not to be
    /// one, with no type expected. A `.V` is not checked: with no type
    /// expected it would also be `ty::untyped-variant`, and that it is no
    /// place is enough.
    fn check_not_a_place(&mut self, f: &Fn, expr: &Expr) {
        if !matches!(expr.kind, ExprKind::ContextVariant(..)) {
            self.check(f, expr, None);
        }
    }

    /// Checks that `place` can be assigned to, by `=` or, with `kind`
    /// `ReadWrite`, by a compound assignment, and returns its type.
    pub(super) fn place(&mut self, f: &Fn, place: &Expr, kind: AccessMode) -> Ty {
        self.place_via(f, place, kind).0
    }

    /// `place`, and whether the place is reached through a pointer or a
    /// reference.
    pub(super) fn place_via(
        &mut self,
        f: &Fn,
        place: &Expr,
        kind: AccessMode,
    ) -> (Ty, Option<Through>) {
        let Some(info) = self.place_info(f, place) else {
            self.check_not_a_place(f, place);
            self.q.diags.push(
                Diagnostic::error("ty::not-assignable", "cannot assign to this expression")
                    .label(place.span, "not a variable, `*pointer` or `a[index]`"),
            );
            return (Ty::Error, None);
        };
        if let Ty::Slice(_) = info.ty {
            self.q.diags.push(whole_slice(info.ty, place, "written"));
            return (Ty::Error, None);
        }
        // A register array or a cluster array is reached through an index
        // (ADR 0064).
        if let (Some(register), Ty::Array(..)) = (info.register, info.ty) {
            let accessed = match kind {
                AccessMode::ReadWrite => "read and written",
                _ => "written",
            };
            let diag = self.whole_entry(register, place.span, accessed);
            self.q.diags.push(diag);
            return (Ty::Error, None);
        }
        if let Ty::Peripheral(_) = info.ty {
            let accessed = match kind {
                AccessMode::ReadWrite => "read and written",
                _ => "written",
            };
            self.q
                .diags
                .push(whole_peripheral(info.ty, place.span, accessed));
            return (Ty::Error, None);
        }
        match info.immutable {
            Some(Immutable::Local(id)) => {
                let local = f.local(id);
                self.q.diags.push(
                    Diagnostic::error(
                        "ty::assign-immutable",
                        format!("cannot assign to `{}`, which is not `mut`", local.name),
                    )
                    .label(place.span, "assigned here")
                    .label(
                        local.span,
                        format!("help: declare it `let mut {}`", local.name),
                    ),
                );
            }
            Some(Immutable::ConstPointer(ptr, pointer)) => {
                self.q.diags.push(
                    Diagnostic::error(
                        "ty::write-through-const",
                        "cannot write through a `*const` pointer",
                    )
                    .label(pointer, format!("has type `{}`", Ty::Ptr(ptr)))
                    .help("only `*mut` pointers can be written through"),
                );
            }
            Some(Immutable::SharedRef(r, reference)) => {
                self.q.diags.push(
                    Diagnostic::error(
                        "ty::write-through-const",
                        "cannot write through a `&` reference",
                    )
                    .label(reference, format!("has type `{}`", Ty::Ref(r)))
                    .help("only `&mut` references can be written through (ADR 0105)"),
                );
            }
            Some(Immutable::Temporary(base)) => {
                self.q.diags.push(
                    Diagnostic::error(
                        "ty::not-assignable",
                        "cannot assign to part of a temporary value",
                    )
                    .label(base, "this value lives in no variable")
                    .help("store it in a `let mut` first"),
                );
            }
            Some(Immutable::Static(id)) => {
                let def = self.hir.static_(id);
                self.q.diags.push(
                    Diagnostic::error(
                        "ty::assign-immutable",
                        format!("cannot assign to `{}`, which is not `mut`", def.path),
                    )
                    .label(place.span, "assigned here")
                    .label(
                        def.name_span,
                        format!("help: declare it `{}`", mutable_static(def)),
                    ),
                );
            }
            Some(Immutable::ByteString(span)) => {
                self.q.diags.push(
                    Diagnostic::error("ty::assign-immutable", "cannot assign to a byte string")
                        .label(span, "in read-only memory")
                        .help("copy it into a `let mut` to change it (ADR 0031)"),
                );
            }
            None => {}
        }
        self.access(&info, place, kind);
        self.assignment_effects(place, &info, kind);
        let through = if info.via_ref {
            Some(Through::Reference)
        } else {
            info.via_ptr.then_some(Through::Pointer)
        };
        (info.ty, through)
    }

    /// Checks the effects of assigning `place`, at `info`, as `kind` says,
    /// in a volatile place: a register, or a place reached through a
    /// volatile pointer (ADR 0060). In ordinary memory effects mean nothing.
    /// A compound assignment, and an assignment to a bit field, which keeps
    /// the other bits, read the place: `ty::read-with-effects` if its reads
    /// have effects. A compound assignment to a bit field with a write effect
    /// writes back the bits it read: `ty::compound-write-effect`.
    fn assignment_effects(&mut self, place: &Expr, info: &PlaceInfo, kind: AccessMode) {
        let field = self.q.tables[self.instance].bit_field(place.id);
        let compound = kind == AccessMode::ReadWrite;
        let volatile = info.register.is_some() || info.volatile;
        if !volatile || !(compound || field.is_some()) {
            return;
        }
        let hir = self.hir;
        let read_by = if compound {
            "read by this compound assignment"
        } else {
            "read by this field assignment"
        };
        // A register's reads, or those of the whole value through the
        // pointer: a bit field is read with the whole bit-field struct.
        let (effect, read) = match info.register {
            Some(register) => {
                let def = hir.peripheral_type(register.id);
                let reg = &def.entries[register.index];
                (
                    self.q.register_read_effect(register.id, register.index),
                    format!("the register `{}` of `{}`", reg.name, def.path),
                )
            }
            None => {
                let whole = info.bit_field.map_or(info.ty, Ty::BitStruct);
                (
                    self.q.type_read_effect(whole),
                    format!(
                        "`{whole}` through a volatile {}",
                        if info.via_ref { "reference" } else { "pointer" }
                    ),
                )
            }
        };
        if let Some(effect) = effect {
            self.q.diags.push(
                Diagnostic::error("ty::read-with-effects", format!("reading {read} has effects"))
                    .label(place.span, read_by)
                    .label(effect, "a read has effects")
                    .help("the read would go unseen, and what it returned lost; read the value into a `let` first, which shows the read, then write the whole value meant (ADR 0060)"),
            );
        }
        if compound && let Some((s, index)) = field {
            let def = hir.bit_struct(s);
            let field = &def.fields[index as usize];
            if let Some((effect, effect_span)) = field.write_effect {
                let action = effect.action.word();
                let bit = effect.bit;
                let place_words = match info.register {
                    Some(_) => "read and written back to the register",
                    None if info.via_ref => "read and written back through a volatile reference",
                    None => "read and written back through a volatile pointer",
                };
                self.q.diags.push(
                    Diagnostic::error(
                        "ty::compound-write-effect",
                        format!(
                            "cannot compound-assign the field `{}` of `{}`, which has a write effect",
                            field.name, def.path
                        ),
                    )
                    .label(place.span, place_words)
                    .label(effect_span, "declared here")
                    .help(format!(
                        "every `{bit}` written to it {action} its bit, so writing back the bits read {action} each one read as `{bit}`; assign the field the bits meant with `=` (ADR 0060)"
                    )),
                );
            }
        }
    }

    /// A place inside a packed struct whose type needs alignment; for a
    /// place of type `[T]`, the elements' type (ADR 0108).
    fn may_be_misaligned(&mut self, place: &PlaceInfo) -> bool {
        let ty = match place.ty {
            Ty::Slice(elem) => *elem,
            ty => ty,
        };
        place.misaligned && self.q.layout_of(ty).is_some_and(|l| l.align > 1)
    }

    /// `&raw const place` or `&raw mut place` (ADR 0021). The address of a
    /// place is taken without accessing it.
    pub(super) fn addr_of(&mut self, f: &Fn, mutable: bool, place: &Expr) -> Ty {
        if mutable && let ExprKind::ComptimeParam(index) = place.kind {
            return self.comptime_param_address(f, place, index);
        }
        let not_a_place = Diagnostic::error("ty::not-a-place", "`&raw` needs a place in memory")
            .label(place.span, "a value, not a place")
            .help("take the address of a variable, `*pointer` or `a[index]`; to point at a value, store it in a `let` first");
        let Some(info) = self.place_info(f, place) else {
            self.check_not_a_place(f, place);
            self.q.diags.push(not_a_place);
            return Ty::Error;
        };
        if !self.has_address(place, &info, "&raw") {
            return Ty::Error;
        }
        // An element or field of a constant is read where the constant's
        // data is, but has no address of its own (ADR 0029).
        if info.constant {
            self.q.diags.push(not_a_place);
            return Ty::Error;
        }
        if mutable {
            match info.immutable {
                Some(Immutable::Local(id)) => {
                    let local = f.local(id);
                    self.q.diags.push(
                        Diagnostic::error(
                            "ty::address-of-immutable",
                            format!(
                                "cannot take a `*mut` address of `{}`, which is not `mut`",
                                local.name
                            ),
                        )
                        .label(place.span, "address taken here")
                        .label(
                            local.span,
                            format!("help: declare it `let mut {}`", local.name),
                        ),
                    );
                }
                Some(Immutable::ConstPointer(ptr, pointer)) => {
                    self.q.diags.push(
                        Diagnostic::error(
                            "ty::address-of-immutable",
                            "cannot take a `*mut` address through a `*const` pointer",
                        )
                        .label(pointer, format!("has type `{}`", Ty::Ptr(ptr)))
                        .help("use `&raw const`, or a `*mut` pointer"),
                    );
                }
                Some(Immutable::SharedRef(r, reference)) => {
                    self.q.diags.push(
                        Diagnostic::error(
                            "ty::address-of-immutable",
                            "cannot take a `*mut` address through a `&` reference",
                        )
                        .label(reference, format!("has type `{}`", Ty::Ref(r)))
                        .help("use `&raw const`, or a `&mut` reference (ADR 0105)"),
                    );
                }
                Some(Immutable::Temporary(base)) => {
                    self.q.diags.push(
                        Diagnostic::error(
                            "ty::address-of-immutable",
                            "cannot take a `*mut` address of part of a temporary value",
                        )
                        .label(base, "this value lives in no variable")
                        .help("store it in a `let mut` first"),
                    );
                }
                Some(Immutable::Static(id)) => {
                    let def = self.hir.static_(id);
                    self.q.diags.push(
                        Diagnostic::error(
                            "ty::address-of-immutable",
                            format!(
                                "cannot take a `*mut` address of `{}`, which is not `mut`",
                                def.path
                            ),
                        )
                        .label(place.span, "address taken here")
                        .label(
                            def.name_span,
                            format!("help: declare it `{}`", mutable_static(def)),
                        ),
                    );
                }
                Some(Immutable::ByteString(span)) => {
                    self.q.diags.push(
                        Diagnostic::error(
                            "ty::address-of-immutable",
                            "cannot take a `*mut` address of a byte string",
                        )
                        .label(span, "in read-only memory")
                        .help("use `&raw const`, or copy it into a `let mut` (ADR 0031)"),
                    );
                }
                None => {}
            }
        }
        self.check_aligned_address(&info, place);
        match info.ty {
            Ty::Error => Ty::Error,
            ty => Ty::ptr(mutable, false, ty),
        }
    }

    /// The checks that a place has an address, which `&raw` and `&` share
    /// (ADR 0105): not a bit field, a register, nor of type `!`. `under` is
    /// the operator, for the message about `!`. Reports and returns false if
    /// it has none.
    fn has_address(&mut self, place: &Expr, info: &PlaceInfo, under: &str) -> bool {
        // Bits have no address, in a register too, which is then not also
        // reported: what is addressed is the bit field (ADR 0059).
        if let Some(s) = info.bit_field {
            self.q.diags.push(
                Diagnostic::error(
                    "ty::bit-field-address",
                    format!("cannot take the address of a field of `{}`", s.name),
                )
                .label(place.span, "a bit field, not a place in memory")
                .help(format!(
                    "a field of a bit-field struct is a range of bits of its `{}`; copy it into a `let` and take that address, or take the address of the whole value (ADR 0059)",
                    s.int
                )),
            );
            return false;
        }
        // The pointer would reach the register without its access mode
        // (ADR 0058). An array of them has a step no pointer holds
        // (ADR 0064).
        if let Some(register) = info.register {
            let def = self.hir.peripheral_type(register.id);
            let reg = &def.entries[register.index];
            let diag = if let Ty::Array(..) = info.ty {
                let (what, help) = if reg.is_cluster() {
                    (
                        "cluster array",
                        format!(
                            "a pointer to the whole array would not hold its step; take the address of one element, `&raw mut P.{}[i]`, which a driver of its type serves (ADR 0064)",
                            reg.name
                        ),
                    )
                } else {
                    (
                        "register array",
                        "no pointer type holds the step of an array, and a pointer to an element would reach the register without its access mode; read or write the elements where they are named (ADR 0064)".to_string(),
                    )
                };
                Diagnostic::error(
                    "ty::register-address",
                    format!(
                        "cannot take the address of the {what} `{}` of `{}`",
                        reg.name, def.path
                    ),
                )
                .label(place.span, format!("a {what}"))
                .help(help)
            } else {
                Diagnostic::error(
                    "ty::register-address",
                    format!(
                        "cannot take the address of the register `{}` of `{}`",
                        reg.name, def.path
                    ),
                )
                .label(place.span, "a register")
                .help(format!(
                    "a pointer to it would reach it without its access mode, `{}`; read or write it where it is named, or pass the whole device with a pointer to its peripheral, as `&raw mut P` (ADR 0058)",
                    reg.access().map_or("", AccessMode::words)
                ))
            };
            self.q.diags.push(diag);
            return false;
        }
        // Its result would be a pointer or a reference to `!` (ADR 0034).
        if info.ty == Ty::Never {
            self.q.diags.push(never_in_memory(
                place.span,
                &format!("the type of a place under `{under}`"),
                NeverHelp::Unit,
            ));
            return false;
        }
        true
    }

    /// `ty::packed-field-address` for a place that may be misaligned.
    fn check_aligned_address(&mut self, info: &PlaceInfo, place: &Expr) {
        if self.may_be_misaligned(info) {
            self.q.diags.push(
                Diagnostic::error(
                    "ty::packed-field-address",
                    format!("cannot take the address of a `{}` that may be misaligned", info.ty),
                )
                .label(place.span, "reached through a field of a `#[packed]` struct")
                .help(match info.ty {
                    Ty::Slice(elem) => format!(
                        "a `*const {elem}` promises alignment, and dereferencing a misaligned one may trap; copy the array into a `let` first (ADR 0022, 0108)"
                    ),
                    ty => format!(
                        "a `*const {ty}` promises alignment, and dereferencing a misaligned one may trap; copy the value into a `let` first (ADR 0022)"
                    ),
                }),
            );
        }
    }

    /// `&place` or `&mut place` (ADR 0105): a reference to a place, with the
    /// rules of `&raw` that hold for any address. A value that is not a place
    /// is borrowed `&` from a variable of its own, and so is a part of one
    /// (`&f().x`, `&TABLE[i]`); `&mut` of either is
    /// `ty::mut-borrow-of-immutable`. `expected` is the type the value is
    /// expected to have, which gives a literal its type.
    pub(super) fn borrow(
        &mut self,
        f: &Fn,
        mutable: bool,
        place: &Expr,
        expected: Option<Ty>,
    ) -> Ty {
        let Some(info) = self.place_info(f, place) else {
            let ty = self.check(f, place, expected);
            if ty == Ty::Never {
                self.q.diags.push(never_in_memory(
                    place.span,
                    &format!("the type of a value under `{}`", borrow_op(mutable)),
                    NeverHelp::Unit,
                ));
                return Ty::Error;
            }
            if mutable {
                self.mut_borrow_of_temporary(place.span);
                return Ty::Error;
            }
            return match ty {
                Ty::Error => Ty::Error,
                ty => Ty::reference(false, false, ty),
            };
        };
        self.borrow_place(f, mutable, place, &info)
    }

    /// `&place` or `&mut place` of a place `place` that has been typed, with
    /// the `info` it gave (or a temporary's): the checks of `borrow`, which a
    /// method call's receiver goes through as well (ADR 0114).
    pub(super) fn borrow_place(
        &mut self,
        f: &Fn,
        mutable: bool,
        place: &Expr,
        info: &PlaceInfo,
    ) -> Ty {
        if !self.has_address(place, info, borrow_op(mutable)) {
            return Ty::Error;
        }
        if mutable && let Some(immutable) = info.immutable {
            self.report_mut_borrow(f, place, immutable);
            return Ty::Error;
        }
        self.check_aligned_address(info, place);
        // Volatile exactly when the place is (ADR 0110): nothing converts a
        // raw pointer to a reference, so the borrow keeps what a use would
        // need to show.
        match info.ty {
            Ty::Error => Ty::Error,
            ty => Ty::reference(mutable, info.volatile, ty),
        }
    }

    /// `ty::mut-borrow-of-immutable` for `&mut` of a value that is not a
    /// place, written at `span`.
    fn mut_borrow_of_temporary(&mut self, span: Span) {
        self.q.diags.push(
            Diagnostic::error(
                "ty::mut-borrow-of-immutable",
                "cannot borrow a temporary value as `&mut`",
            )
            .label(span, "this value lives in no variable")
            .help("a write through the reference would reach nothing the program can read; store it in a `let mut` first and borrow that (ADR 0105)"),
        );
    }

    /// `ty::mut-borrow-of-immutable` for `&mut place`, a place that cannot
    /// be written for the reason `immutable` says.
    fn report_mut_borrow(&mut self, f: &Fn, place: &Expr, immutable: Immutable) {
        let diag = match immutable {
            Immutable::Local(id) => {
                let local = f.local(id);
                Diagnostic::error(
                    "ty::mut-borrow-of-immutable",
                    format!(
                        "cannot borrow `{}` as `&mut`, which is not `mut`",
                        local.name
                    ),
                )
                .label(place.span, "borrowed here")
                .label(
                    local.span,
                    format!("help: declare it `let mut {}`", local.name),
                )
            }
            Immutable::ConstPointer(ptr, pointer) => Diagnostic::error(
                "ty::mut-borrow-of-immutable",
                "cannot borrow as `&mut` through a `*const` pointer",
            )
            .label(pointer, format!("has type `{}`", Ty::Ptr(ptr)))
            .help("only `*mut` pointers can be borrowed through as `&mut`"),
            Immutable::SharedRef(r, reference) => Diagnostic::error(
                "ty::mut-borrow-of-immutable",
                "cannot borrow as `&mut` through a `&` reference",
            )
            .label(reference, format!("has type `{}`", Ty::Ref(r)))
            .help("only `&mut` references can be borrowed through as `&mut` (ADR 0105)"),
            Immutable::Temporary(base) => {
                self.mut_borrow_of_temporary(base);
                return;
            }
            Immutable::Static(id) => {
                let def = self.hir.static_(id);
                Diagnostic::error(
                    "ty::mut-borrow-of-immutable",
                    format!("cannot borrow `{}` as `&mut`, which is not `mut`", def.path),
                )
                .label(place.span, "borrowed here")
                .label(
                    def.name_span,
                    format!("help: declare it `{}`", mutable_static(def)),
                )
            }
            Immutable::ByteString(span) => Diagnostic::error(
                "ty::mut-borrow-of-immutable",
                "cannot borrow a byte string as `&mut`",
            )
            .label(span, "in read-only memory")
            .help("copy it into a `let mut` to change it (ADR 0031)"),
        };
        self.q.diags.push(diag);
    }
}

/// `base[a..b]` where `base` has type `ty`, which is neither an array nor a
/// `[T]` (ADR 0108): a pointer, an integer. `reached` is the type of the
/// reference `base` is, if its referent has type `ty` (ADR 0114).
fn range_of_no_array(ty: Ty, base: &Expr, reached: Option<Ty>) -> Diagnostic {
    match ty {
        Ty::Ptr(ptr) if matches!(*ptr.pointee, Ty::Slice(_)) => Diagnostic::error(
            "ty::slice-pointer-index",
            format!("cannot take a range of the slice `{ty}` itself"),
        )
        .label(base.span, "a slice, not an array or a place of type `[T]`")
        .help("take the range of what it points to, checked against its length: `(*s)[a..b]` (ADR 0031, 0108)"),
        _ => {
            let diag = Diagnostic::error(
                "ty::cannot-index",
                format!("cannot take a range of a value of type `{ty}`"),
            );
            let diag = match reached {
                Some(reference) => diag.label(
                    base.span,
                    format!(
                        "`{ty}`, reached through this `{reference}`, is not an array or a slice"
                    ),
                ),
                None => diag.label(base.span, "a range needs the length of an array or a slice"),
            };
            match ty {
                Ty::Ptr(ptr) if matches!(*ptr.pointee, Ty::Array(..)) => diag.help(
                    "dereference the pointer first: `(*p)[a..b]`, which takes the range of the array it points to (ADR 0108)",
                ),
                Ty::Ptr(ptr) if !matches!(*ptr.pointee, Ty::Peripheral(_)) => diag.help(
                    "`slice(p, n)` makes a slice from a pointer and a length, unchecked (ADR 0031, 0108)",
                ),
                _ => diag,
            }
        }
    }
}

/// How `&` and `&mut` are written, for messages.
fn borrow_op(mutable: bool) -> &'static str {
    if mutable { "&mut" } else { "&" }
}

/// Whether a place is reached through a pointer or through a reference, which
/// a linear value is not written to (ADR 0101, 0105).
#[derive(Clone, Copy)]
pub(super) enum Through {
    Pointer,
    Reference,
}

/// Why a value of a non-copy type cannot be moved out of a place (ADR 0097).
#[derive(Clone, Copy)]
pub(super) enum Unmovable {
    ArrayElement,
    Pointer,
    Reference,
    Static,
}

impl Unmovable {
    fn what(self) -> &'static str {
        match self {
            Unmovable::ArrayElement => "an array element",
            Unmovable::Pointer => "a place through a pointer",
            Unmovable::Reference => "a place through a reference",
            Unmovable::Static => "a static",
        }
    }
}

/// Where the path of a place starts, or the first thing on it that forbids
/// moving out of it.
enum Root {
    Local,
    Temporary,
    Unmovable(Unmovable),
}

/// Whether `expr` is a place expression, one `place_info` types.
pub(super) fn is_place(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Local(_)
            | ExprKind::Static(_)
            | ExprKind::Peripheral(_)
            | ExprKind::ByteString(_)
            | ExprKind::Deref(_)
            | ExprKind::Field(..)
            | ExprKind::Index(..)
            | ExprKind::Subslice { .. }
    )
}

impl Checker<'_, '_> {
    /// What forbids moving a non-copy value out of the place `expr`, which
    /// has been typed: its path from the root goes through an array element,
    /// a pointer or a static. A place rooted in a temporary (`f().x`) is a
    /// part of a value, not a place (ADR 0097).
    pub(super) fn unmovable(&self, expr: &Expr) -> Option<Unmovable> {
        match self.root(expr) {
            Root::Unmovable(why) => Some(why),
            Root::Local | Root::Temporary => None,
        }
    }

    fn root(&self, expr: &Expr) -> Root {
        match &expr.kind {
            // `r.f`, `r[i]` and `r[a..b]` are places through `*r` (ADR 0114).
            ExprKind::Field(base, ..)
            | ExprKind::Index(base, ..)
            | ExprKind::Subslice { base, .. }
                if self.q.tables[self.instance].is_derefed(base.id) =>
            {
                Root::Unmovable(Unmovable::Reference)
            }
            ExprKind::Static(_) => Root::Unmovable(Unmovable::Static),
            ExprKind::Deref(pointer) => match self.q.tables[self.instance].expr_ty(pointer.id) {
                Ty::Ref(_) => Root::Unmovable(Unmovable::Reference),
                _ => Root::Unmovable(Unmovable::Pointer),
            },
            ExprKind::Field(base, ..) if is_place(base) => self.root(base),
            ExprKind::Index(base, ..) => match self.q.tables[self.instance].expr_ty(base.id) {
                // An element of an array, of a place or of a temporary alike
                // (`f().items[i]`): MIR moves only out of a local followed by
                // fields and payloads (ADR 0098, M3).
                Ty::Array(..) if is_place(base) => match self.root(base) {
                    Root::Local | Root::Temporary => Root::Unmovable(Unmovable::ArrayElement),
                    root => root,
                },
                Ty::Array(..) => Root::Unmovable(Unmovable::ArrayElement),
                // An element of a part of an array or of a slice, which is
                // where the part is.
                Ty::Slice(_) if matches!(base.kind, ExprKind::Subslice { .. }) => self.root(base),
                // A pointer to a slice's elements, or a slice place `(*s)`.
                _ => Root::Unmovable(Unmovable::Pointer),
            },
            ExprKind::Subslice { base, .. } => {
                match self.q.tables[self.instance].expr_ty(base.id) {
                    Ty::Array(..) if is_place(base) => match self.root(base) {
                        Root::Local | Root::Temporary => Root::Unmovable(Unmovable::ArrayElement),
                        root => root,
                    },
                    Ty::Array(..) => Root::Unmovable(Unmovable::ArrayElement),
                    _ => self.root(base),
                }
            }
            ExprKind::Local(_) => Root::Local,
            _ => Root::Temporary,
        }
    }

    /// `ty::move-out-of-place`: a value of the non-copy type `ty` is read
    /// whole from the place `why` names, at `at`; `scrutinee` is the place of
    /// the `match` a binding takes it from, if it does.
    pub(super) fn report_unmovable(
        &mut self,
        ty: Ty,
        at: Span,
        why: Unmovable,
        scrutinee: Option<Span>,
    ) {
        let what = why.what();
        let help = super::suggest_copy(self.q, ty).unwrap_or_else(|| {
            "a non-copy value is moved out of a local, a parameter or their fields, and out of the payloads a `match` binds from them".to_owned()
        });
        let mut diag = Diagnostic::error(
            "ty::move-out-of-place",
            format!("cannot move a value of the non-copy type `{ty}` out of {what}"),
        );
        diag = match scrutinee {
            Some(scrutinee) => diag
                .label(at, format!("`{ty}` is not copy, so this binding moves it"))
                .label(scrutinee, format!("this is {what}")),
            None => diag.label(at, format!("`{ty}` is not copy, and this is {what}")),
        };
        self.q.diags.push(diag.help(format!("{help} (ADR 0097)")));
    }
}

/// The fields of a struct or a bit-field struct (ADR 0059), as a field
/// access or `offset_of` written in `module` names them (ADR 0050).
struct Fields<'h> {
    /// The struct's path.
    owner: &'h str,
    owner_span: Span,
    owner_module: ModuleId,
    /// The module the fields are named in.
    module: ModuleId,
    /// In declaration order.
    fields: Vec<FieldView<'h>>,
}

struct FieldView<'h> {
    name: &'h str,
    span: Span,
    vis: hir::Visibility,
    /// Whether `Fields::module` sees it.
    visible: bool,
}

impl<'h> Fields<'h> {
    fn of_struct(q: &Queries<'h>, id: hir::StructId, module: ModuleId) -> Fields<'h> {
        let hir = q.hir;
        let def = q.struct_def(id);
        Fields {
            owner: &def.name,
            owner_span: def.name_span,
            owner_module: def.module,
            module,
            fields: (def.fields.iter().enumerate())
                .map(|(index, field)| FieldView {
                    name: &field.name,
                    span: field.span,
                    vis: field.vis,
                    visible: hir.field_visible(def, index, module),
                })
                .collect(),
        }
    }

    fn of_bit_struct(hir: &'h Hir, id: hir::BitStructId, module: ModuleId) -> Fields<'h> {
        let def = hir.bit_struct(id);
        Fields {
            owner: &def.path,
            owner_span: def.name_span,
            owner_module: def.module,
            module,
            fields: (def.fields.iter().enumerate())
                .map(|(index, field)| FieldView {
                    name: &field.name,
                    span: field.span,
                    vis: field.vis,
                    visible: hir.bit_field_visible(id, index, module),
                })
                .collect(),
        }
    }
}

/// `ty::unknown-field` for `name`, written at `span`, which `fields` has
/// not. Only the fields visible there are listed (ADR 0050).
fn unknown_field(fields: &Fields, name: &str, span: Span) -> Diagnostic {
    let owner = fields.owner;
    let names: Vec<String> = (fields.fields.iter())
        .filter(|field| field.visible)
        .map(|field| format!("`{}`", field.name))
        .collect();
    let diag = Diagnostic::error(
        "ty::unknown-field",
        format!("`{owner}` has no field `{name}`"),
    )
    .label(span, "unknown field");
    if fields.fields.is_empty() {
        diag.help(format!("`{owner}` has no fields"))
    } else if names.is_empty() {
        diag.help("none of its fields is visible here (ADR 0050)")
    } else {
        diag.help(format!("its fields are {}", names.join(", ")))
    }
}

/// `ty::private-field` for the field `index` of `fields`, named at `span`
/// in a module that does not see it (ADR 0050): a private field outside
/// its struct's module, or a `pub` one where the struct cannot be named.
fn private_field(hir: &Hir, fields: &Fields, index: usize, span: Span) -> Diagnostic {
    let owner = fields.owner;
    let field = &fields.fields[index];
    match field.vis {
        hir::Visibility::Private => Diagnostic::error(
            "ty::private-field",
            format!("the field `{}` of `{owner}` is private", field.name),
        )
        .label(span, "not visible here")
        .label(field.span, "declared here without `pub`")
        .help(format!(
            "a private field is visible only in {} and the modules inside it; declare it `pub` to use it elsewhere (ADR 0050)",
            hir.module(fields.owner_module).describe()
        )),
        hir::Visibility::Pub => Diagnostic::error(
            "ty::private-field",
            format!("the field `{}` of `{owner}` is not visible here", field.name),
        )
        .label(span, "not visible here")
        .label(fields.owner_span, format!("`{owner}` is declared here"))
        .help(format!(
            "a `pub` field is visible wherever a path can name its struct, and none written in {} can name `{owner}`: offer the struct with `pub` or `pub use` (ADR 0050)",
            hir.module(fields.module).describe(),
        )),
    }
}

/// `ty::unknown-register` for `name`, written at `span` in `module` on a
/// place of the peripheral type `id`, which has no such register
/// (ADR 0058). The help lists, once each, the registers visible there, as
/// for fields (ADR 0050).
fn unknown_register(
    hir: &Hir,
    id: PeripheralTypeId,
    name: &str,
    span: Span,
    module: ModuleId,
) -> Diagnostic {
    let def = hir.peripheral_type(id);
    let mut names: Vec<String> = Vec::new();
    for (index, reg) in def.entries.iter().enumerate() {
        let listed = format!("`{}`", reg.name);
        if hir.register_visible(id, index, module) && !names.contains(&listed) {
            names.push(listed);
        }
    }
    let diag = Diagnostic::error(
        "ty::unknown-register",
        format!("`{}` has no register `{name}`", def.path),
    )
    .label(span, "unknown register");
    if def.entries.is_empty() {
        diag.help(format!("`{}` has no registers", def.path))
    } else if names.is_empty() {
        diag.help("none of its registers is visible here (ADR 0050, 0058)")
    } else {
        diag.help(format!("its registers are {}", names.join(", ")))
    }
}

/// `ty::private-register` for the register `index` of the peripheral type
/// `id`, named at `span` in `module`, which does not see it: a private
/// register outside its type's module, or a `pub` one where the type
/// cannot be named, whatever peripheral it is seen through (ADR 0050,
/// 0058).
fn private_register(
    hir: &Hir,
    id: PeripheralTypeId,
    index: usize,
    module: ModuleId,
    span: Span,
) -> Diagnostic {
    let def = hir.peripheral_type(id);
    let reg = &def.entries[index];
    match reg.vis {
        hir::Visibility::Private => Diagnostic::error(
            "ty::private-register",
            format!("the register `{}` of `{}` is private", reg.name, def.path),
        )
        .label(span, "not visible here")
        .label(reg.span, "declared here without `pub`")
        .help(format!(
            "a private register is visible only in {} and the modules inside it; declare it `pub` to use it elsewhere, or offer functions that use it (ADR 0050, 0058)",
            hir.module(def.module).describe()
        )),
        hir::Visibility::Pub => Diagnostic::error(
            "ty::private-register",
            format!(
                "the register `{}` of `{}` is not visible here",
                reg.name, def.path
            ),
        )
        .label(span, "not visible here")
        .label(def.name_span, format!("`{}` is declared here", def.path))
        .help(format!(
            "a `pub` register is visible wherever a path can name its peripheral type, whatever peripheral it is reached from, and none written in {} can name `{}`: offer the type with `pub` or `pub use` (ADR 0050, 0058)",
            hir.module(module).describe(),
            def.path
        )),
    }
}

/// How a static would be declared to be written: `static mut NAME`, or
/// `extern static mut NAME`.
fn mutable_static(def: &hir::StaticDef) -> String {
    let external = if def.init.is_none() { "extern " } else { "" };
    format!("{external}static mut {}", def.name)
}

/// A bit field whose mode forbids an access (ADR 0065).
struct FieldMode {
    /// `ty::write-to-read-only` or `ty::read-of-write-only`.
    code: &'static str,
    name: String,
    /// The path of its bit-field struct.
    owner: String,
    mode: AccessMode,
    /// The word that declares the mode.
    span: Span,
}

impl FieldMode {
    /// The diagnostic for an access at `span`, as `kind` says, when the
    /// register (if any) does not forbid it with the same code.
    fn diagnostic(&self, span: Span, kind: AccessMode) -> Diagnostic {
        let (message, label, help) = if self.mode == AccessMode::Read {
            (
                "read-only",
                match kind {
                    AccessMode::ReadWrite => "written back by this compound assignment",
                    _ => "written here",
                },
                "a `read` field is ignored by the hardware when written, so it is only read; assign the other fields, which keeps its bits as read, or write a whole value (ADR 0065)",
            )
        } else {
            (
                "write-only",
                match kind {
                    AccessMode::ReadWrite => "read by this compound assignment",
                    _ => "read here",
                },
                "a `write` field gives nothing meaningful when read, so it is only written with `=`, and a compound assignment reads it first (ADR 0065)",
            )
        };
        Diagnostic::error(
            self.code,
            format!("the field `{}` of `{}` is {message}", self.name, self.owner),
        )
        .label(span, label)
        .label(self.span, format!("declared `{}`", self.mode.words()))
        .help(help)
    }
}
