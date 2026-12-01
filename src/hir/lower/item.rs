//! Lowering items: structs, functions, statics, constants, enums, modules,
//! `comptime` blocks, and their attributes.

use std::collections::HashMap;

use crate::diag::Diagnostic;
use crate::hir::{
    ArrayLen, BitFieldDef, BitStructDef, BitStructId, Block, Comptime, ConstDef, ConstId, CopyAttr,
    CopyCond, EnumDef, EnumId, Expr, ExprKind, FieldDef, Fn, FnId, FnKind, FnOwner, HandlerVector,
    IntTy, LocalId, MadeTypeDef, MadeTypeId, MadeTypeKind, ModuleDef, ModuleId, NeverPosition,
    PayloadDef, PeripheralByValue, Requirement, StaticDef, StaticId, StructDef, Ty,
    UnsizedPosition, VariantDef, VariantValue, Visibility,
};
use crate::span::Span;
use crate::syntax::ast;

use super::{
    GenericScope, Lowerer, MadeInfo, Named, Owner, TypeFn, TypeName, duplicate_item, last_segment,
    made_type_of, reserved_name, visibility, written,
};

/// The attributes of a struct, as `struct_attrs` found them.
struct StructAttrs {
    packed: bool,
    align: Option<(ArrayLen, Span)>,
    copy: Option<CopyAttr>,
    linear: Option<Span>,
}

/// The attributes of a function, as `fn_attrs` found them.
struct FnAttrs {
    export: bool,
    naked: bool,
    align: Option<(ArrayLen, Span)>,
    stack: Option<(ArrayLen, Span)>,
}

impl Lowerer<'_> {
    pub(super) fn struct_decl(&mut self, decl: &ast::StructDecl) -> StructDef {
        self.duplicate_fields(decl.fields.iter().map(|field| &field.name));
        let attrs = self.struct_attrs(&decl.attrs, false);
        StructDef {
            packed: attrs.packed,
            align: attrs.align,
            copy: attrs.copy,
            linear: attrs.linear,
            name: self.path_of(self.module, &decl.name.name),
            name_span: decl.name.span,
            module: self.module,
            vis: visibility(decl.vis),
            // Filled in once every `use` is resolved, by `reachability`.
            reachable: Vec::new(),
            // Filled in by `lower`, from the `impl` blocks.
            fns: Vec::new(),
            fields: self.field_defs(&decl.fields).into(),
        }
    }

    /// The fields of a struct, declared or made, each with a type of memory.
    fn field_defs(&mut self, fields: &[ast::FieldDecl]) -> Vec<FieldDef> {
        (fields.iter())
            .map(|field| FieldDef {
                name: field.name.name.clone(),
                span: field.name.span,
                vis: visibility(field.vis),
                ty: self.memory_ty(&field.ty, NeverPosition::Field),
            })
            .collect()
    }

    /// `resolve::duplicate-field` for each field name of `names`, in source
    /// order, that an earlier one has (ADR 0021).
    fn duplicate_fields<'d>(&mut self, names: impl Iterator<Item = &'d ast::Ident>) {
        let mut seen: HashMap<&str, Span> = HashMap::new();
        for name in names {
            if let Some(&first) = seen.get(name.name.as_str()) {
                self.diags.push(
                    Diagnostic::error(
                        "resolve::duplicate-field",
                        format!("the field `{}` is declared more than once", name.name),
                    )
                    .label(name.span, "declared again here")
                    .label(first, "first declared here"),
                );
            }
            seen.entry(&name.name).or_insert(name.span);
        }
    }

    /// A bit-field struct (ADR 0059): no attribute applies to it, it has at
    /// least one field, each name once. A field's type is a type of memory;
    /// its bits are `u32`s and its default a value of its type, all
    /// computed at compile time in the struct's module; a field with a
    /// write effect has no default (ADR 0060). Effects are carried as
    /// written.
    pub(super) fn bit_struct_decl(
        &mut self,
        decl: &ast::BitStructDecl,
        id: BitStructId,
    ) -> BitStructDef {
        self.bit_struct_attrs(&decl.attrs);
        self.duplicate_fields(decl.fields.iter().map(|field| &field.name));
        let ty = self.bit_struct_tys[id.0 as usize];
        if decl.fields.is_empty() {
            self.diags.push(
                Diagnostic::error(
                    "resolve::empty-bit-struct",
                    format!("`{}` has no fields", ty.name),
                )
                .label(decl.name.span, "a bit-field struct needs at least one field")
                .help("a bit-field struct names bits of its integer type; without fields, use the integer type itself (ADR 0059)"),
            );
        }
        let mut fields = Vec::with_capacity(decl.fields.len());
        for (i, field) in decl.fields.iter().enumerate() {
            if let (Some((_, effect)), Some(default)) = (field.write_effect, &field.default) {
                self.diags.push(
                    Diagnostic::error(
                        "resolve::write-effect-default",
                        format!(
                            "the field `{}` has a write effect, so it has no default",
                            field.name.name
                        ),
                    )
                    .label(default.span, "a default")
                    .label(effect, "the write effect")
                    .help("`..` gives a field with a write effect the value whose write has no effect, all zeros for `write 1 ...` and all ones for `write 0 ...`, so that a literal never triggers an effect it does not name: remove the default (ADR 0059, 0060)"),
                );
            }
            let field_ty = self.memory_ty(&field.ty, NeverPosition::BitField);
            let bits = Comptime::Bits(id, i as u32);
            let low = (
                self.comptime_int(&field.low, "bits", IntTy::U32, bits),
                field.low.span,
            );
            let high = field
                .high
                .as_ref()
                .map(|high| (self.comptime_int(high, "bits", IntTy::U32, bits), high.span));
            let default = field.default.as_ref().map(|default| {
                let comptime = Comptime::Default(id, i as u32);
                let body = self.comptime_value(default, "default", field_ty, comptime);
                (body, default.span)
            });
            fields.push(BitFieldDef {
                name: field.name.name.clone(),
                span: field.name.span,
                vis: visibility(field.vis),
                ty: field_ty,
                ty_span: field.ty.span,
                low,
                high,
                read_effect: field.read_effect,
                write_effect: field.write_effect,
                access: field.access,
                default,
            });
        }
        BitStructDef {
            path: ty.name.to_owned(),
            name_span: decl.name.span,
            module: self.module,
            vis: visibility(decl.vis),
            // Filled in once every `use` is resolved, by `reachability`.
            reachable: Vec::new(),
            ty,
            int_span: decl.ty.span,
            fields,
            // Filled in by `lower`, from the `impl` blocks.
            fns: Vec::new(),
        }
    }

    /// No attribute applies to a bit-field struct: its layout is its
    /// integer type's, which `#[packed]` and `#[align(N)]` would change
    /// (ADR 0059).
    fn bit_struct_attrs(&mut self, attrs: &[ast::Attr]) {
        for attr in attrs {
            match attr.name.name.as_str() {
                "packed" | "align" => self.diags.push(
                    Diagnostic::error(
                        "resolve::misplaced-attribute",
                        format!(
                            "`#[{}]` does not apply to a bit-field struct",
                            attr.name.name
                        ),
                    )
                    .label(attr.span, "not allowed on a bit-field struct")
                    .help("a bit-field struct has the size and alignment of its integer type, which it is stored as (ADR 0059)"),
                ),
                "export" | "naked" | "interrupts" | "copy" | "linear" | "stack" => {
                    self.misplaced_attr(attr, "a bit-field struct")
                }
                _ => self.unknown_attr(attr),
            }
        }
    }

    /// Layout attributes (ADR 0022): `#[packed]` and `#[align(N)]`, at
    /// most once each, and not together; and `#[copy]` (ADR 0096) and
    /// `#[linear]` (ADR 0101), which go with them, once each and not
    /// together. Returns them.
    fn struct_attrs(&mut self, attrs: &[ast::Attr], made: bool) -> StructAttrs {
        let what = if made { "a made struct" } else { "a struct" };
        let mut packed: Option<Span> = None;
        let mut align: Option<(ArrayLen, Span)> = None;
        let mut align_attr: Option<Span> = None;
        let mut copy: Option<CopyAttr> = None;
        let mut linear: Option<Span> = None;
        for attr in attrs {
            let first = match attr.name.name.as_str() {
                "copy" => {
                    self.copy_attr(attr, &mut copy);
                    None
                }
                "linear" => {
                    self.flag_attr(attr, &mut linear);
                    None
                }
                "packed" => {
                    if let Some(arg) = &attr.arg {
                        self.attr_error(arg.span, "`#[packed]` takes no argument", "remove this");
                    }
                    packed.replace(attr.span)
                }
                "align" => {
                    match &attr.arg {
                        Some(arg) => align = Some((self.array_len(arg), arg.span)),
                        None => self.attr_error(
                            attr.span,
                            "`#[align]` takes an alignment, such as `#[align(64)]`",
                            "no alignment",
                        ),
                    }
                    align_attr.replace(attr.span)
                }
                "export" | "naked" | "interrupts" | "stack" => {
                    self.misplaced_attr(attr, what);
                    None
                }
                _ => {
                    self.unknown_attr(attr);
                    None
                }
            };
            if let Some(first) = first {
                self.diags.push(
                    Diagnostic::error(
                        "resolve::duplicate-attribute",
                        format!("`#[{}]` is given more than once", attr.name.name),
                    )
                    .label(attr.span, "given again here")
                    .label(first, "first given here"),
                );
            }
        }
        if let (Some(packed), Some(align)) = (packed, align_attr) {
            self.diags.push(
                Diagnostic::error(
                    "resolve::conflicting-attributes",
                    "`#[packed]` and `#[align]` cannot be combined",
                )
                .label(packed, "alignment 1")
                .label(align, "a higher alignment")
                .help("`#[packed]` lowers alignment and `#[align]` raises it (ADR 0022)"),
            );
        }
        if let (Some(copy), Some(linear)) = (copy, linear) {
            self.diags.push(
                Diagnostic::error(
                    "resolve::conflicting-attributes",
                    "`#[copy]` and `#[linear]` cannot be combined",
                )
                .label(copy.span, "its values are copied")
                .label(linear, "its values must not be copied")
                .help("a linear value must be consumed exactly once, which a copy would defeat (ADR 0101)"),
            );
        }
        StructAttrs {
            packed: packed.is_some(),
            align,
            copy,
            linear,
        }
    }

    /// Items other than structs, enums, statics and functions with a body take
    /// no attributes; `what` names the item.
    pub(super) fn no_attrs(&mut self, attrs: &[ast::Attr], what: &str) {
        for attr in attrs {
            match attr.name.name.as_str() {
                "packed" | "align" | "export" | "naked" | "interrupts" | "copy" | "linear"
                | "stack" => self.misplaced_attr(attr, what),
                _ => self.unknown_attr(attr),
            }
        }
    }

    /// `#[interrupts]` (ADR 0089) and, on an enum with payloads, `#[copy]`
    /// (ADR 0096, 0131) are the attributes of an enum; the chip's list is found
    /// by `lower`, which is told whether the enum has the first. Returns
    /// `#[copy]`. An enum that a function makes (ADR 0129) takes
    /// `#[copy]` only: it is no list of the chip's interrupts.
    fn enum_attrs(&mut self, attrs: &[ast::Attr], payloads: bool, made: bool) -> Option<CopyAttr> {
        let (what, without_payloads) = if made {
            ("a made enum", "a made enum without payloads")
        } else {
            ("an enum", "an enum without payloads")
        };
        let mut interrupts = None;
        let mut copy = None;
        for attr in attrs {
            match attr.name.name.as_str() {
                "interrupts" if made => self.misplaced_attr(attr, what),
                "interrupts" => self.flag_attr(attr, &mut interrupts),
                "copy" if payloads => self.copy_attr(attr, &mut copy),
                "copy" => self.misplaced_attr(attr, without_payloads),
                "packed" | "align" | "export" | "naked" | "linear" | "stack" => {
                    self.misplaced_attr(attr, what)
                }
                _ => self.unknown_attr(attr),
            }
        }
        copy
    }

    fn misplaced_attr(&mut self, attr: &ast::Attr, what: &str) {
        let applies_to = match attr.name.name.as_str() {
            "align" => "structs, statics and functions with a body",
            "export" => "functions and statics defined in the program",
            "naked" => {
                "functions with a body, other than the entry function, the panic function and interrupt handlers"
            }
            "interrupts" => "an enum declared in the program",
            "copy" => "structs, other than bit-field structs, and enums with payloads",
            "linear" => "structs, other than bit-field structs",
            "stack" => "functions",
            _ => "structs",
        };
        let mut diag = Diagnostic::error(
            "resolve::misplaced-attribute",
            format!("`#[{}]` applies only to {applies_to}", attr.name.name),
        )
        .label(attr.span, format!("not allowed on {what}"));
        if attr.name.name == "export" {
            diag = diag.help("`#[export]` gives a function or static its own name as its symbol; an `extern` item always has its own name (ADR 0051)");
        }
        if attr.name.name == "naked" {
            diag = diag.help("`#[naked]` makes a function with a body that is one `asm` expression, with no code of the compiler's; the entry, the panic function and the interrupt handlers are written in Erebos, and an `extern fn` has no body here (ADR 0079, 0084)");
        }
        if attr.name.name == "interrupts" {
            diag = diag.help("`#[interrupts]` makes an enum the list of the chip's interrupts, whose variants are their numbers; it is not a property of other items (ADR 0089)");
        }
        if attr.name.name == "copy" {
            diag = diag.help("`#[copy]` lets the values of a struct or of an enum with payloads be copied; a bit-field struct and an enum without payloads are copy already, and no other item has values (ADR 0096)");
        }
        if attr.name.name == "linear" {
            diag = diag.help(if what.contains("enum") {
                "`#[linear]` would bind nobody on an enum: its variants are as visible as the enum, so any module that sees it could build a value and take it apart with `match`; an enum is linear by holding a linear value (ADR 0101)"
            } else {
                "`#[linear]` makes the values of a struct linear: each must be consumed before the function holding it returns, and none is overwritten; no other item has values (ADR 0101)"
            });
        }
        if attr.name.name == "stack" {
            diag = diag.help("`#[stack(N)]` gives the bytes of stack that the compiler does not measure in a function with a body, or the whole depth of an `extern fn`; no other item has a stack (ADR 0122)");
        }
        self.diags.push(diag);
    }

    /// `#[copy]` and `#[copy(e)]` (ADR 0096, 0131), given at most once: the
    /// condition `e` is a `bool` required at compile time, known when it is
    /// `true` or `false` written, and else a body of its own, in the scope of
    /// the type's members (`#[copy]` alone is `#[copy(true)]`). `given` holds
    /// the attribute given already, which a second replaces.
    fn copy_attr(&mut self, attr: &ast::Attr, given: &mut Option<CopyAttr>) {
        let cond = match attr.arg.as_deref() {
            None => CopyCond::Known(true),
            Some(arg) => match arg.kind {
                ast::ExprKind::Bool(value) => CopyCond::Known(value),
                _ => CopyCond::Comptime(self.comptime_value(
                    arg,
                    "condition",
                    Ty::Bool,
                    Comptime::Copy,
                )),
            },
        };
        let attribute = CopyAttr {
            span: attr.span,
            cond,
        };
        if let Some(first) = given.replace(attribute) {
            self.diags.push(
                Diagnostic::error(
                    "resolve::duplicate-attribute",
                    "`#[copy]` is given more than once",
                )
                .label(attr.span, "given again here")
                .label(first.span, "first given here"),
            );
        }
    }

    /// An attribute that takes no argument and is given at most once
    /// (`#[export]`, ADR 0051; `#[naked]`, ADR 0079; `#[interrupts]`,
    /// ADR 0089; `#[linear]`, ADR 0101); `given` holds the span
    /// of the one already given.
    fn flag_attr(&mut self, attr: &ast::Attr, given: &mut Option<Span>) {
        let name = &attr.name.name;
        if let Some(arg) = &attr.arg {
            self.attr_error(
                arg.span,
                &format!("`#[{name}]` takes no argument"),
                "remove this",
            );
        }
        if let Some(first) = given.replace(attr.span) {
            self.diags.push(
                Diagnostic::error(
                    "resolve::duplicate-attribute",
                    format!("`#[{name}]` is given more than once"),
                )
                .label(attr.span, "given again here")
                .label(first, "first given here"),
            );
        }
    }

    /// `#[export]`, `#[naked]` and `#[align(N)]` are the attributes of a
    /// function with a body; an `extern fn` takes none of them (ADR 0051,
    /// 0087), only `#[stack(N)]`, which every function takes (ADR 0122). The
    /// entry, the panic function and the interrupt handlers are not naked
    /// (ADR 0079, 0084). A compile-time function takes none of the four, which
    /// are about code in the program (ADR 0147). Returns whether it is
    /// exported, whether it is naked, its alignment and its stack.
    fn fn_attrs(&mut self, decl: &ast::FnDecl, of_type: bool, made: bool) -> FnAttrs {
        let external = decl.body.is_none();
        let kind = &decl.kind;
        let mut export = None;
        let mut naked = None;
        let mut align: Option<(ArrayLen, Span)> = None;
        let mut align_attr: Option<Span> = None;
        let mut stack: Option<(ArrayLen, Span)> = None;
        let mut stack_attr: Option<Span> = None;
        for attr in &decl.attrs {
            if external && attr.name.name != "stack" {
                self.no_attrs(std::slice::from_ref(attr), "an `extern fn`");
                continue;
            }
            match attr.name.name.as_str() {
                "export" | "naked" | "align" | "stack" if decl.is_comptime_fn => {
                    self.comptime_fn_attr(attr);
                }
                "stack" => {
                    match &attr.arg {
                        Some(arg) => stack = Some((self.array_len(arg), arg.span)),
                        None => self.attr_error(
                            attr.span,
                            "`#[stack]` takes a number of bytes, such as `#[stack(64)]`",
                            "no size",
                        ),
                    }
                    if let Some(first) = stack_attr.replace(attr.span) {
                        self.diags.push(
                            Diagnostic::error(
                                "resolve::duplicate-attribute",
                                "`#[stack]` is given more than once",
                            )
                            .label(attr.span, "given again here")
                            .label(first, "first given here"),
                        );
                    }
                }
                "export" | "naked" if made => self.made_fn_attr(attr),
                "export" if of_type => self.export_of_type(attr),
                "export" => self.flag_attr(attr, &mut export),
                "naked" => match kind {
                    ast::FnKind::Plain => self.flag_attr(attr, &mut naked),
                    ast::FnKind::Entry => self.misplaced_attr(attr, "the entry function"),
                    ast::FnKind::Panic => self.misplaced_attr(attr, "the panic function"),
                    ast::FnKind::Interrupt(_) => self.misplaced_attr(attr, "an interrupt handler"),
                },
                "align" => {
                    match &attr.arg {
                        Some(arg) => align = Some((self.array_len(arg), arg.span)),
                        None => self.attr_error(
                            attr.span,
                            "`#[align]` takes an alignment, such as `#[align(64)]`",
                            "no alignment",
                        ),
                    }
                    if let Some(first) = align_attr.replace(attr.span) {
                        self.diags.push(
                            Diagnostic::error(
                                "resolve::duplicate-attribute",
                                "`#[align]` is given more than once",
                            )
                            .label(attr.span, "given again here")
                            .label(first, "first given here"),
                        );
                    }
                }
                "packed" | "interrupts" | "copy" | "linear" => {
                    self.misplaced_attr(attr, "a function")
                }
                _ => self.unknown_attr(attr),
            }
        }
        FnAttrs {
            export: export.is_some(),
            naked: naked.is_some(),
            align,
            stack,
        }
    }

    /// `#[export]`, `#[naked]`, `#[align(N)]` or `#[stack(N)]` on a
    /// compile-time function, which has no code and no symbol (ADR 0147).
    fn comptime_fn_attr(&mut self, attr: &ast::Attr) {
        let name = &attr.name.name;
        self.diags.push(
            Diagnostic::error(
                "resolve::misplaced-attribute",
                format!("`#[{name}]` does not apply to a compile-time function"),
            )
            .label(attr.span, "not allowed on a compile-time function")
            .help("a compile-time function is never compiled for the target: it has no code and no symbol for the attribute to be about; remove the attribute, or declare a function without `comptime` if the program calls it at run time (ADR 0147)"),
        );
    }

    /// `#[export]` or `#[naked]` on a function written inside a made type: it
    /// has an instance for each type made, whose symbol names the arguments,
    /// so no name could be given to C or to assembly (ADR 0126, 0130).
    fn made_fn_attr(&mut self, attr: &ast::Attr) {
        let name = &attr.name.name;
        let remedy = if name == "export" {
            "write a plain function with `#[export]` that calls one instance"
        } else {
            "write the `#[naked]` function in the module, outside the type"
        };
        self.diags.push(
            Diagnostic::error(
                "resolve::misplaced-attribute",
                format!("`#[{name}]` does not apply to a function of a made type"),
            )
            .label(attr.span, "not allowed on a function of a made type")
            .help(format!(
                "a function of a made type has an instance for each type that is made, and each has its own symbol, which spells the arguments of the type: no one name could be called from C or assembly (ADR 0126, 0130); {remedy}"
            )),
        );
    }

    /// `#[export]` on a function of a type: its symbol is its path, and
    /// nothing needs another (ADR 0113).
    fn export_of_type(&mut self, attr: &ast::Attr) {
        self.diags.push(
            Diagnostic::error(
                "resolve::misplaced-attribute",
                "`#[export]` does not apply to a function of a type",
            )
            .label(attr.span, "not allowed on a function of a type")
            .help("a function of a type has its path as its symbol, as in `Ring.push`; a plain function with `#[export]` that calls it gives C a name of its own (ADR 0051, 0113)"),
        );
    }

    /// `#[align(N)]` and `#[export]`, at most once each, are the attributes
    /// of a static; an `extern static` takes none, since its definition
    /// decides its alignment and its name is its symbol (ADR 0030, 0051).
    /// Returns the alignment, and whether it is exported.
    fn static_attrs(
        &mut self,
        attrs: &[ast::Attr],
        external: bool,
    ) -> (Option<(ArrayLen, Span)>, bool) {
        if external {
            self.no_attrs(attrs, "an `extern static`");
            return (None, false);
        }
        let mut align: Option<(ArrayLen, Span)> = None;
        let mut align_attr: Option<Span> = None;
        let mut export = None;
        for attr in attrs {
            match attr.name.name.as_str() {
                "align" => {
                    match &attr.arg {
                        Some(arg) => align = Some((self.array_len(arg), arg.span)),
                        None => self.attr_error(
                            attr.span,
                            "`#[align]` takes an alignment, such as `#[align(64)]`",
                            "no alignment",
                        ),
                    }
                    if let Some(first) = align_attr.replace(attr.span) {
                        self.diags.push(
                            Diagnostic::error(
                                "resolve::duplicate-attribute",
                                "`#[align]` is given more than once",
                            )
                            .label(attr.span, "given again here")
                            .label(first, "first given here"),
                        );
                    }
                }
                "export" => self.flag_attr(attr, &mut export),
                "packed" | "naked" | "interrupts" | "copy" | "linear" | "stack" => {
                    self.misplaced_attr(attr, "a static")
                }
                _ => self.unknown_attr(attr),
            }
        }
        (align, export.is_some())
    }

    /// A static, and the body that computes its initial value, `init`; an
    /// `extern static` has none (ADR 0030).
    pub(super) fn static_decl(
        &mut self,
        decl: &ast::StaticDecl,
        id: StaticId,
        init: FnId,
    ) -> (StaticDef, Option<Fn>) {
        let (align, export) = self.static_attrs(&decl.attrs, decl.external);
        let ty = self.memory_ty(&decl.ty, NeverPosition::Static);
        let mut def = StaticDef {
            name: decl.name.name.clone(),
            path: self.path_of(self.module, &decl.name.name),
            symbol: if decl.external || export {
                decl.name.name.clone()
            } else {
                path_symbol(&self.modules, self.module, &decl.name.name)
            },
            name_span: decl.name.span,
            module: self.module,
            vis: visibility(decl.vis),
            mutable: decl.mutable,
            ty,
            ty_span: decl.ty.span,
            init: None,
            align,
        };
        let Some(value) = &decl.value else {
            return (def, None);
        };
        def.init = Some(init);
        let value = self.comptime_body(|this| this.expr(value));
        let body = Fn {
            name: decl.name.name.clone(),
            path: self.path_of(self.module, &decl.name.name),
            symbol: None,
            name_span: decl.name.span,
            module: self.module,
            vis: Visibility::Private,
            kind: FnKind::Plain,
            is_unsafe: false,
            is_comptime_fn: false,
            ret: ty,
            ret_span: Some(decl.ty.span),
            param_count: 0,
            locals: std::mem::take(&mut self.locals),
            body: Some(Block {
                stmts: Vec::new(),
                span: value.span,
                tail: Some(Box::new(value)),
            }),
            span: decl.span,
            runtime: false,
            comptime: Some(Comptime::Static(id)),
            align: None,
            stack: None,
            owner: None,
            comptime_params: Vec::new(),
            requirements: Vec::new(),
            generic_of: None,
            signature_args: None,
        };
        (def, Some(body))
    }

    /// A constant, and the body that computes its value (ADR 0029).
    pub(super) fn const_decl(
        &mut self,
        decl: &ast::ConstDecl,
        id: ConstId,
        init: FnId,
    ) -> (ConstDef, Fn) {
        self.no_attrs(&decl.attrs, "a constant");
        let ty = self.memory_ty(&decl.ty, NeverPosition::Const);
        let value = self.comptime_body(|this| this.expr(&decl.value));
        let def = ConstDef {
            name: decl.name.name.clone(),
            path: self.path_of(self.module, &decl.name.name),
            name_span: decl.name.span,
            module: self.module,
            vis: visibility(decl.vis),
            ty,
            init,
        };
        let body = Fn {
            name: decl.name.name.clone(),
            path: self.path_of(self.module, &decl.name.name),
            symbol: None,
            name_span: decl.name.span,
            module: self.module,
            vis: Visibility::Private,
            kind: FnKind::Plain,
            is_unsafe: false,
            is_comptime_fn: false,
            ret: ty,
            ret_span: Some(decl.ty.span),
            param_count: 0,
            locals: std::mem::take(&mut self.locals),
            body: Some(Block {
                stmts: Vec::new(),
                span: value.span,
                tail: Some(Box::new(value)),
            }),
            span: decl.span,
            runtime: false,
            comptime: Some(Comptime::Const(id)),
            align: None,
            stack: None,
            owner: None,
            comptime_params: Vec::new(),
            requirements: Vec::new(),
            generic_of: None,
            signature_args: None,
        };
        (def, body)
    }

    /// An enum, and the bodies computing the values of its variants, the
    /// first of which is `first_body` (ADR 0035). A payload type is a type
    /// of memory (ADR 0039).
    pub(super) fn enum_decl(
        &mut self,
        decl: &ast::EnumDecl,
        id: EnumId,
        first_body: u32,
    ) -> (EnumDef, Vec<Fn>) {
        let payloads = decl
            .variants
            .iter()
            .any(|variant| !variant.payload.is_empty());
        let copy = self.enum_attrs(&decl.attrs, payloads, false);
        self.duplicate_variants(&decl.variants);
        if decl.variants.is_empty() {
            self.empty_enum(
                format!(
                    "`{}` has no variants",
                    self.path_of(self.module, &decl.name.name)
                ),
                decl.name.span,
            );
        }
        let ty = self.enum_tys[id.0 as usize];
        let mut variants = Vec::new();
        let mut bodies = Vec::new();
        for (i, variant) in decl.variants.iter().enumerate() {
            let payload = variant
                .payload
                .iter()
                .map(|ty| PayloadDef {
                    span: Some(ty.span),
                    ty: self.memory_ty(ty, NeverPosition::Payload),
                })
                .collect();
            let value = self.comptime_body(|this| this.expr(&variant.value));
            let span = variant.name.span.to(value.span);
            variants.push(VariantDef {
                name: variant.name.name.clone(),
                span: Some(variant.name.span),
                payload,
                value: VariantValue::Comptime(FnId(first_body + i as u32)),
            });
            bodies.push(Fn {
                name: format!("{}::{}", decl.name.name, variant.name.name),
                path: format!("{}::{}", ty.name, variant.name.name),
                symbol: None,
                name_span: variant.name.span,
                module: self.module,
                vis: Visibility::Private,
                kind: FnKind::Plain,
                is_unsafe: false,
                is_comptime_fn: false,
                ret: Ty::Int(ty.int),
                ret_span: Some(decl.ty.span),
                param_count: 0,
                locals: std::mem::take(&mut self.locals),
                body: Some(Block {
                    stmts: Vec::new(),
                    span: value.span,
                    tail: Some(Box::new(value)),
                }),
                span,
                runtime: false,
                comptime: Some(Comptime::Discriminant(id, i as u32)),
                align: None,
                stack: None,
                owner: None,
                comptime_params: Vec::new(),
                requirements: Vec::new(),
                generic_of: None,
                signature_args: None,
            });
        }
        let def = EnumDef {
            name: ty.name.to_owned(),
            name_span: Some(decl.name.span),
            module: self.module,
            vis: visibility(decl.vis),
            // Filled in once every `use` is resolved, by `reachability`.
            reachable: Vec::new(),
            made: false,
            ty,
            variants: variants.into(),
            copy,
            // Filled in by `lower`, from the `impl` blocks.
            fns: Vec::new(),
        };
        (def, bodies)
    }

    /// A type made by the function being lowered, written as the expression
    /// `expr` (ADR 0129): its members are lowered once, in the scope of the
    /// module's items, the function's `comptime` parameters and `Self`, the
    /// type itself. It is the final expression of the body of a function
    /// whose return type is written `type` (`fn_decl` finds it); anywhere else
    /// it is `resolve::made-type-position`.
    pub(super) fn made_type(&mut self, expr: &ast::Expr, made: &ast::MadeType) -> ExprKind {
        if self.made_type_site != Some(expr.span) {
            self.made_type_position(made.keyword);
            return ExprKind::Unit;
        }
        self.made_type_site = None;
        let id = MadeTypeId(self.made_types.len() as u32);
        // The members see the `comptime` parameters and no other variable of
        // the function: what is around them waits in `hidden_scopes`, so that
        // a name found there is reported as what it is.
        let visible = self.comptime_scope();
        let maker_scopes = std::mem::replace(&mut self.scopes, vec![visible]);
        let outer_hidden = std::mem::replace(&mut self.hidden_scopes, maker_scopes);
        let outer_self = self.made_self.replace(id);
        let kind = match &made.kind {
            ast::MadeTypeKind::Struct(fields) => {
                self.duplicate_fields(fields.iter().map(|field| &field.name));
                // The arguments of the attributes are lowered with the
                // members, in the scope they see (ADR 0129).
                let attrs = self.struct_attrs(&made.attrs, true);
                MadeTypeKind::Struct {
                    fields: self.field_defs(fields),
                    packed: attrs.packed,
                    align: attrs.align,
                    copy: attrs.copy,
                    linear: attrs.linear,
                }
            }
            ast::MadeTypeKind::Enum { ty, variants } => {
                self.made_enum(made.keyword, &made.attrs, ty, variants)
            }
        };
        self.made_self = outer_self;
        self.scopes = std::mem::replace(&mut self.hidden_scopes, outer_hidden);
        let (info, fns, fn_spans) = self.made_info(&kind);
        self.made_infos.push(info);
        self.made_types.push(MadeTypeDef {
            maker: self.current_fn,
            keyword: made.keyword,
            span: expr.span,
            module: self.module,
            // Filled in by `reachability`, with the other types'.
            reachable: Vec::new(),
            kind,
            fns,
            fn_spans,
        });
        ExprKind::MadeType(id)
    }

    /// What the functions written in the made type of the function being
    /// lowered see of it, and their ids (ADR 0130): the `comptime` parameters
    /// of the function, its path, and the namespace of the type, where its
    /// functions and its variants are. Two of one name, or a function and a
    /// variant of one, are `resolve::duplicate-item` (ADR 0113); a function
    /// may have the name of a field or of a built-in.
    fn made_info(&mut self, kind: &MadeTypeKind) -> (MadeInfo, Vec<FnId>, Vec<Span>) {
        let params = match &self.generic {
            Some(generic) => (generic.params.iter())
                .map(|&param| {
                    let local = &self.locals[param.0 as usize];
                    (local.name.clone(), local.ty, local.span)
                })
                .collect(),
            None => Vec::new(),
        };
        let mut names: HashMap<String, TypeName> = HashMap::new();
        if let MadeTypeKind::Enum { variants, .. } = kind {
            for variant in variants {
                if let Some(span) = variant.span {
                    // A variant declared twice was reported; its first counts.
                    names
                        .entry(variant.name.clone())
                        .or_insert(TypeName::Variant(span));
                }
            }
        }
        let fns = self
            .made_fns
            .get(&self.current_fn)
            .cloned()
            .unwrap_or_default();
        let mut fn_spans = Vec::new();
        for &id in &fns {
            let (decl, _) = self.fn_decl_of(id);
            let (name, vis, span) = (decl.name.clone(), decl.vis, decl.name.span);
            fn_spans.push((decl.attrs.first()).map_or(decl.span, |attr| attr.span.to(decl.span)));
            if !self.in_core(self.module) && name.name.starts_with("__") {
                self.diags.push(reserved_name(&name.name, span));
            }
            let entry = TypeName::Fn(TypeFn {
                id,
                vis: visibility(vis),
                name_span: span,
            });
            match names.get(&name.name) {
                None => {
                    names.insert(name.name.clone(), entry);
                }
                Some(first) => {
                    let first = first.name_span();
                    self.diags.push(duplicate_item(&name.name, span, first));
                }
            }
        }
        let info = MadeInfo {
            path: self.current_path.clone(),
            params,
            names,
            // The variables around the type, which its functions do not see.
            hidden: self.scopes.clone(),
        };
        (info, fns, fn_spans)
    }

    /// The members of the made enum written at `keyword`: its variants, each
    /// with the types of its payload and a body computing its value, of the
    /// integer type `ty` (ADR 0035, 0039, 0129).
    fn made_enum(
        &mut self,
        keyword: Span,
        attrs: &[ast::Attr],
        ty: &ast::Ty,
        variants: &[ast::VariantDecl],
    ) -> MadeTypeKind {
        let int = super::enum_int_type(ty, self.diags);
        let payloads = variants.iter().any(|variant| !variant.payload.is_empty());
        let copy = self.enum_attrs(attrs, payloads, true);
        self.duplicate_variants(variants);
        if variants.is_empty() {
            self.empty_enum("this enum has no variants".to_owned(), keyword);
        }
        let variants = variants
            .iter()
            .map(|variant| {
                let payload = (variant.payload.iter())
                    .map(|ty| PayloadDef {
                        span: Some(ty.span),
                        ty: self.memory_ty(ty, NeverPosition::Payload),
                    })
                    .collect();
                let value = self.comptime_value(
                    &variant.value,
                    &variant.name.name,
                    Ty::Int(int),
                    Comptime::Value,
                );
                VariantDef {
                    name: variant.name.name.clone(),
                    span: Some(variant.name.span),
                    payload,
                    value: VariantValue::Comptime(value),
                }
            })
            .collect();
        MadeTypeKind::Enum {
            int,
            int_span: ty.span,
            variants,
            copy,
        }
    }

    /// The scope that the members of a made type see of the function around
    /// them: its `comptime` parameters, which an instance gives constants.
    fn comptime_scope(&self) -> HashMap<String, LocalId> {
        let (Some(generic), Some(params)) = (&self.generic, self.scopes.first()) else {
            return HashMap::new();
        };
        (params.iter())
            .filter(|(_, local)| generic.params.contains(local))
            .map(|(name, &local)| (name.clone(), local))
            .collect()
    }

    /// The span of the final expression of the body of `decl`, if the return
    /// type is written `type` and that expression is a made type: the one place
    /// a type is made (ADR 0129).
    pub(super) fn made_type_site(decl: &ast::FnDecl) -> Option<Span> {
        made_type_of(decl)?;
        Some(decl.body.as_ref()?.tail.as_ref()?.span)
    }

    /// `resolve::made-type-position` for the made type whose keyword is at
    /// `keyword` (ADR 0129).
    fn made_type_position(&mut self, keyword: Span) {
        self.diags.push(
            Diagnostic::error(
                "resolve::made-type-position",
                "a type is made only as the final expression of a function that returns `type`",
            )
            .label(keyword, "not the final expression of such a function")
            .help("make it the last expression of the body of a function whose return type is written `type`, as in `fn Pair(comptime T: type) -> type { struct { a: T, b: T } }`; `return struct { .. };` does not make one, and a function makes at most one type (ADR 0129)"),
        );
    }

    /// `resolve::made-type-parameter` for each parameter of `decl`, a function
    /// that makes a type, that is not `comptime`, a receiver included: the
    /// arguments of an instance are what tells two made types apart
    /// (ADR 0129).
    pub(super) fn made_type_parameters(&mut self, decl: &ast::FnDecl) {
        let help = "every parameter of a function that makes a type is `comptime`, so that the arguments of an instance, which tell two made types apart, are the whole of what the type depends on (ADR 0129)";
        if let Some(receiver) = &decl.receiver {
            self.diags.push(
                Diagnostic::error(
                    "resolve::made-type-parameter",
                    "the receiver of a function that makes a type is not `comptime`",
                )
                .label(receiver.span, "not `comptime`")
                .help(help),
            );
        }
        for param in decl.params.iter().filter(|param| param.comptime.is_none()) {
            self.diags.push(
                Diagnostic::error(
                    "resolve::made-type-parameter",
                    format!(
                        "the parameter `{}` of a function that makes a type is not `comptime`",
                        param.name.name
                    ),
                )
                .label(param.name.span, "not `comptime`")
                .help(format!("write `comptime {}: ...`; {help}", param.name.name)),
            );
        }
    }

    /// `resolve::duplicate-variant` for each variant of `variants`, in source
    /// order, that an earlier one has (ADR 0035).
    fn duplicate_variants(&mut self, variants: &[ast::VariantDecl]) {
        let mut seen: HashMap<&str, Span> = HashMap::new();
        for variant in variants {
            if let Some(&first) = seen.get(variant.name.name.as_str()) {
                self.diags.push(
                    Diagnostic::error(
                        "resolve::duplicate-variant",
                        format!(
                            "the variant `{}` is declared more than once",
                            variant.name.name
                        ),
                    )
                    .label(variant.name.span, "declared again here")
                    .label(first, "first declared here"),
                );
            }
            seen.entry(&variant.name.name).or_insert(variant.name.span);
        }
    }

    /// `resolve::empty-enum`, with `message`, for an enum that `span` names or
    /// starts (ADR 0035).
    fn empty_enum(&mut self, message: String, span: Span) {
        self.diags.push(
            Diagnostic::error("resolve::empty-enum", message)
                .label(span, "an enum needs at least one variant")
                .help("an enum names values of its integer type; without variants, use the integer type itself (ADR 0035)"),
        );
    }

    /// A `mod`: it takes no attributes. The driver has put the items of a
    /// module file in its body; one still without a body is a file the
    /// driver could not read and has reported (`resolve::module-file`,
    /// ADR 0049), and is an empty module here.
    pub(super) fn mod_decl(&mut self, decl: &ast::ModDecl) {
        self.no_attrs(&decl.attrs, "a module");
    }

    /// A `comptime { ... }` item, as a body returning `()`.
    pub(super) fn comptime_decl(&mut self, decl: &ast::ComptimeDecl) -> Fn {
        self.no_attrs(&decl.attrs, "a `comptime` block");
        let block = self.comptime_body(|this| this.block(&decl.block));
        Fn {
            name: "comptime".to_owned(),
            path: "comptime".to_owned(),
            symbol: None,
            name_span: Span::new(
                decl.span.file,
                decl.span.lo as usize,
                decl.span.lo as usize + 8,
            ),
            module: self.module,
            vis: Visibility::Private,
            kind: FnKind::Plain,
            is_unsafe: false,
            is_comptime_fn: false,
            ret: Ty::Unit,
            ret_span: None,
            param_count: 0,
            locals: std::mem::take(&mut self.locals),
            body: Some(block),
            span: decl.span,
            runtime: false,
            comptime: Some(Comptime::Block),
            align: None,
            stack: None,
            owner: None,
            comptime_params: Vec::new(),
            requirements: Vec::new(),
            generic_of: None,
            signature_args: None,
        }
    }

    /// An array length, its body, if any, named `length` in the dumps.
    pub(super) fn array_len(&mut self, expr: &ast::Expr) -> ArrayLen {
        self.comptime_usize(expr, "length")
    }

    /// A `usize` needed at compile time (ADR 0029): known for a literal, as
    /// most are, or computed by a body of its own, named `name` in the
    /// dumps.
    pub(super) fn comptime_usize(&mut self, expr: &ast::Expr, name: &str) -> ArrayLen {
        self.comptime_int(expr, name, IntTy::Usize, Comptime::Value)
    }

    /// A value of the integer type `int` needed at compile time (ADR 0029):
    /// known for a literal, as most are, or computed by a body of its own
    /// for `comptime`, named `name` in the dumps.
    fn comptime_int(
        &mut self,
        expr: &ast::Expr,
        name: &str,
        int: IntTy,
        comptime: Comptime,
    ) -> ArrayLen {
        // A rejected literal was reported by the lexer. One too large for
        // `int` is lowered as any other value, so that type checking
        // reports it as it does `const X: usize = 4294967296;`.
        if let ast::ExprKind::Int(value) = expr.kind
            && value.is_none_or(|value| value <= int.max())
        {
            return ArrayLen::Known(value.unwrap_or(0));
        }
        ArrayLen::Comptime(self.comptime_value(expr, name, Ty::Int(int), comptime))
    }

    /// A body of its own computing `expr`, a value of type `ret` that the
    /// program needs at compile time, for `comptime`, named `name` in the
    /// dumps.
    pub(super) fn comptime_value(
        &mut self,
        expr: &ast::Expr,
        name: &str,
        ret: Ty,
        comptime: Comptime,
    ) -> FnId {
        self.computed_body(expr.span, name, ret, comptime, |this| this.expr(expr))
    }

    /// A body of its own computing the expression that `lower` makes,
    /// written at `span`, a value of type `ret` that the program needs at
    /// compile time (`comptime_value`). The nested bodies `lower` makes come
    /// first, so the id is that of the position after them.
    pub(super) fn computed_body(
        &mut self,
        span: Span,
        name: &str,
        ret: Ty,
        comptime: Comptime,
        lower: impl FnOnce(&mut Self) -> Expr,
    ) -> FnId {
        // Variables around it exist only at run time, and are reported as
        // such if used; its own are its body's.
        let locals = std::mem::take(&mut self.locals);
        let loops = std::mem::take(&mut self.loops);
        let floor = self.comptime_floor.replace(self.scopes.len());
        let was_comptime = std::mem::replace(&mut self.in_comptime, true);
        self.scopes.push(HashMap::new());
        let value = lower(self);
        self.scopes.pop();
        self.in_comptime = was_comptime;
        self.comptime_floor = floor;
        self.loops = loops;
        let body_locals = std::mem::replace(&mut self.locals, locals);
        let id = FnId(self.value_base + self.values.len() as u32);
        self.values.push(Fn {
            name: name.to_owned(),
            path: name.to_owned(),
            symbol: None,
            name_span: span,
            module: self.module,
            vis: Visibility::Private,
            kind: FnKind::Plain,
            is_unsafe: false,
            is_comptime_fn: false,
            ret,
            ret_span: None,
            param_count: 0,
            locals: body_locals,
            body: Some(Block {
                stmts: Vec::new(),
                span,
                tail: Some(Box::new(value)),
            }),
            span,
            runtime: false,
            comptime: Some(comptime),
            align: None,
            stack: None,
            owner: None,
            comptime_params: Vec::new(),
            requirements: Vec::new(),
            generic_of: self.generic.as_ref().map(|generic| generic.fn_id),
            signature_args: self.signature_args,
        });
        id
    }

    /// Lowers code run at compile time on its own: no variables, loops or
    /// function around it.
    fn comptime_body<T>(&mut self, lower: impl FnOnce(&mut Self) -> T) -> T {
        self.locals.clear();
        self.scopes.clear();
        self.loops.clear();
        self.scopes.push(HashMap::new());
        let was_comptime = std::mem::replace(&mut self.in_comptime, true);
        let result = lower(self);
        self.in_comptime = was_comptime;
        self.scopes.pop();
        result
    }

    fn unknown_attr(&mut self, attr: &ast::Attr) {
        self.diags.push(
            Diagnostic::error(
                "resolve::unknown-attribute",
                format!("unknown attribute `#[{}]`", attr.name.name),
            )
            .label(attr.name.span, "not an attribute")
            .help("the attributes are `#[packed]` and `#[align(N)]` on structs (ADR 0022), `#[align(N)]` on statics (ADR 0030) and on functions (ADR 0087), `#[copy]` on structs and on enums with payloads (ADR 0096), `#[linear]` on structs (ADR 0101), `#[export]` on functions and statics (ADR 0051), `#[naked]` on functions (ADR 0079), `#[stack(N)]` on functions (ADR 0122), and `#[interrupts]` on an enum (ADR 0089)"),
        );
    }

    fn attr_error(&mut self, span: Span, message: &str, label: &str) {
        self.diags
            .push(Diagnostic::error("resolve::attribute-argument", message).label(span, label));
    }

    /// The vector an `interrupt fn` serves: the variant of `core::arch::Vector`
    /// or of an enum with `#[interrupts]` that `at` names, resolved from the
    /// module of the handler like any path. What it names otherwise is
    /// reported; a variant that `Vector` does not have, such as another
    /// target's, is `resolve::unknown-variant` (ADR 0080, 0084, 0089).
    ///
    /// Every enum with the attribute is the list here, not only the first:
    /// `resolve::duplicate-interrupts` reports the further ones, and a handler
    /// at one of their variants gets no second error for the same mistake.
    fn handler_vector(&mut self, at: &ast::Path) -> Option<HandlerVector> {
        let vector = self.vector;
        let not_a_vector = |this: &mut Self, what: String| {
            let name = this.enum_tys[vector.0 as usize].name;
            this.diags.push(
                Diagnostic::error(
                    "resolve::not-a-vector",
                    format!("`{}` is not a variant of `{name}`", written(at)),
                )
                .label(at.span, what)
                .help(format!(
                    "an interrupt handler names the vector it serves with a variant of `{name}`, as in `at Vector::SysTick` after `use core::arch::Vector;`, or, where the chip's interrupts are vectors, with a variant of the enum that has `#[interrupts]` (ADR 0084, 0089)"
                )),
            );
        };
        match self.lookup_path(at) {
            Named::Variant(id, variant) if id == vector || self.is_interrupt_list(id) => {
                Some(HandlerVector {
                    enum_id: id,
                    variant,
                    span: at.span,
                })
            }
            Named::Variant(id, _) => {
                let other = self.enum_tys[id.0 as usize].name;
                not_a_vector(self, format!("a variant of `{other}`"));
                None
            }
            Named::Item(def) => {
                not_a_vector(self, def.what().to_owned());
                None
            }
            Named::TypeFn(def, _) => {
                let what = self.type_fn_what(def);
                not_a_vector(self, what);
                None
            }
            Named::NoFunction(def) => {
                let diag = Diagnostic::error(
                    "resolve::unknown-path",
                    format!("cannot find `{}`", written(at)),
                );
                self.no_function(Some(diag), def, last_segment(at));
                None
            }
            Named::Missing(module) => {
                let diag = Diagnostic::error(
                    "resolve::unknown-path",
                    format!("cannot find `{}`", written(at)),
                );
                let diag = self.missing(diag, at, module, "not found");
                self.diags.push(diag);
                None
            }
            Named::Failed => None,
        }
    }

    /// Whether the enum `id` has `#[interrupts]` (ADR 0089). `core` declares
    /// no such enum, so the declarations of both parts can be asked.
    fn is_interrupt_list(&self, id: EnumId) -> bool {
        let (decl, _) = self.enum_decls[id.0 as usize];
        decl.attrs.iter().any(|attr| attr.name.name == "interrupts")
    }

    /// An `impl` block takes no attributes (ADR 0113); its functions are
    /// lowered as the functions of the type it is for.
    pub(super) fn impl_decl(&mut self, decl: &ast::ImplDecl) {
        self.no_attrs(&decl.attrs, "an `impl` block");
    }

    /// A function of a module or, with its `owner`, of a type (ADR 0113):
    /// its receiver is its first parameter, a local named `self`. A function
    /// of an `impl` whose type was reported is skipped. A function written in
    /// a made type (ADR 0130) has, before its own parameters, the `comptime`
    /// parameters of the function that makes the type, which its instances
    /// hold with the type's arguments, and `Self` is the type.
    pub(super) fn fn_decl(&mut self, decl: &ast::FnDecl, owner: Owner) -> Fn {
        let (def, made) = match owner {
            Owner::Free => (None, None),
            Owner::Type(def) => (Some(def), None),
            Owner::Skipped => return self.skipped_fn(decl),
            // The type is made when its function is lowered, which comes
            // first; a function that was skipped made none.
            Owner::Made(maker) => {
                match self.made_types.iter().position(|made| made.maker == maker) {
                    Some(index) => (None, Some(MadeTypeId(index as u32))),
                    None => return self.skipped_fn(decl),
                }
            }
        };
        self.self_ty = def;
        self.made_fn = made;
        let external = decl.body.is_none();
        // Its path and symbol: those of a function of a type are its type's
        // and its name, the symbol being the path joined by dots (ADR 0113);
        // a function written in a made type has its maker's, whose instances
        // spell the arguments of their types in their symbols (ADR 0130).
        let path = match (def, made) {
            (Some(def), _) => format!("{}::{}", self.type_name(def), decl.name.name),
            (None, Some(made)) => {
                format!(
                    "{}::{}",
                    self.made_infos[made.0 as usize].path, decl.name.name
                )
            }
            (None, None) => self.path_of(self.module, &decl.name.name),
        };
        self.current_path = path.clone();
        let FnAttrs {
            export,
            naked,
            align,
            stack,
        } = self.fn_attrs(decl, def.is_some() || made.is_some(), made.is_some());
        let vector = match &decl.kind {
            ast::FnKind::Interrupt(at) => self.handler_vector(at),
            _ => None,
        };
        // The arguments of the attributes see constants only, `Self` not
        // among them: they are evaluated once for the function, not for each
        // instance (ADR 0130).
        self.made_self = made;
        if let Some(made) = made {
            self.hidden_scopes = self.made_infos[made.0 as usize].hidden.clone();
        }
        self.locals.clear();
        self.scopes.clear();
        self.loops.clear();
        self.made_type_site = Self::made_type_site(decl);
        if self.made_type_site.is_some() {
            self.made_type_parameters(decl);
        }
        // The return type of a generic function may name its `comptime`
        // parameters, so it is lowered after them (ADR 0126).
        let generic = made.is_some() || decl.params.iter().any(|param| param.comptime.is_some());
        let early_ret = (!generic).then(|| {
            decl.ret
                .as_ref()
                .map_or(Ty::Unit, |ty| self.ty(ty, UnsizedPosition::Return))
        });
        self.scopes.push(HashMap::new());
        if generic {
            self.generic = Some(GenericScope {
                fn_id: self.current_fn,
                params: Vec::new(),
                types: Vec::new(),
            });
        }
        let mut param_names: HashMap<&str, Span> = HashMap::new();
        let mut self_ty = def.map(|def| self.def_ty(def));
        let outer: Vec<(String, Ty, Span)> = match made {
            Some(made) => self.made_infos[made.0 as usize].params.clone(),
            None => Vec::new(),
        };
        if let Some(made) = made {
            self.made_params(&outer);
            self_ty = Some(self.made_self_ty(made, decl.name.span));
            for (name, _, span) in &outer {
                param_names.insert(name, *span);
            }
        }
        if let (Some(receiver), Some(self_ty)) = (&decl.receiver, self_ty) {
            self.receiver_param(receiver, self_ty);
        }
        for param in &decl.params {
            if let Some(&first) = param_names.get(param.name.name.as_str()) {
                let from_maker = outer
                    .iter()
                    .any(|(name, _, span)| *name == param.name.name && *span == first);
                let diag = if from_maker {
                    Diagnostic::error(
                        "resolve::duplicate-param",
                        format!(
                            "the parameter `{}` has the name of a `comptime` parameter of the function that makes the type",
                            param.name.name
                        ),
                    )
                    .label(param.name.span, "declared again here")
                    .label(first, "a parameter of the function that makes the type")
                    .help("both are parameters of the instances of this function, which hold the arguments of their type and then their own: give this one another name (ADR 0130)")
                } else {
                    Diagnostic::error(
                        "resolve::duplicate-param",
                        format!(
                            "the parameter `{}` is declared more than once",
                            param.name.name
                        ),
                    )
                    .label(param.name.span, "declared again here")
                    .label(first, "first declared here")
                };
                self.diags.push(diag);
            }
            param_names.insert(&param.name.name, param.name.span);
            if param.mutable && decl.body.is_none() {
                self.diags.push(
                    Diagnostic::error(
                        "resolve::mut-extern-param",
                        "a parameter of an `extern fn` cannot be `mut`",
                    )
                    .label(param.name.span, "has no body to change it in")
                    .help("remove `mut` (ADR 0026)"),
                );
            }
            if param.comptime.is_some() {
                self.fixed_symbol_param(param, &decl.kind, external, export, naked);
            }
            // What the type of a `comptime` parameter computes depends on the
            // arguments before it and on no other (ADR 0136).
            self.signature_args = match (&self.generic, param.comptime.is_some()) {
                (Some(generic), true) => Some(generic.params.len()),
                _ => None,
            };
            let ty = self.binding_ty(&param.ty, UnsizedPosition::Parameter, param.mutable);
            self.signature_args = None;
            if param.comptime.is_some() {
                self.comptime_param_types
                    .insert(param.name.span, param.ty.span);
            }
            let local = self.declare(&param.name, ty, param.mutable);
            // Visible to the types of the parameters after it (ADR 0126).
            if param.comptime.is_some()
                && let Some(generic) = &mut self.generic
            {
                generic.params.push(local);
                generic.types.push(ty);
            }
        }
        let ret = match early_ret {
            Some(ret) => ret,
            None => decl
                .ret
                .as_ref()
                .map_or(Ty::Unit, |ty| self.ty(ty, UnsizedPosition::Return)),
        };
        // With every parameter declared: a requirement may name any
        // `comptime` one (ADR 0149).
        let requirements = decl
            .where_clause
            .as_ref()
            .map_or_else(Vec::new, |clause| self.requirements(clause, generic));
        let body = decl.body.as_ref().map(|body| self.block(body));
        self.made_type_site = None;
        self.scopes.pop();
        let kind = match &decl.kind {
            ast::FnKind::Plain if naked => FnKind::Naked,
            ast::FnKind::Plain => FnKind::Plain,
            ast::FnKind::Entry => FnKind::Entry,
            ast::FnKind::Panic => FnKind::Panic,
            // A vector that could not be resolved was reported, and
            // lowering errors stop the pipeline: any kind works.
            ast::FnKind::Interrupt(_) => vector.map_or(FnKind::Plain, FnKind::Interrupt),
        };
        let symbol = match (def, made) {
            (None, None) if external || export => decl.name.name.clone(),
            (None, None) => path_symbol(&self.modules, self.module, &decl.name.name),
            _ => path.replace("::", "."),
        };
        let owner = self_ty.map(|ty| FnOwner {
            ty,
            receiver: decl.receiver.map(|receiver| receiver.kind),
            made,
        });
        self.self_ty = None;
        self.made_self = None;
        self.made_fn = None;
        self.hidden_scopes.clear();
        let comptime_params = self
            .generic
            .take()
            .map(|generic| generic.params)
            .unwrap_or_default();
        Fn {
            name: decl.name.name.clone(),
            path,
            symbol: Some(symbol),
            name_span: decl.name.span,
            module: self.module,
            vis: visibility(decl.vis),
            kind,
            is_unsafe: decl.is_unsafe,
            is_comptime_fn: decl.is_comptime_fn,
            ret,
            ret_span: decl.ret.as_ref().map(|ty| ty.span),
            param_count: decl.params.len() + usize::from(decl.receiver.is_some()) + outer.len(),
            locals: std::mem::take(&mut self.locals),
            body,
            span: decl.span,
            runtime: false,
            comptime: None,
            align,
            stack,
            owner,
            comptime_params,
            requirements,
            generic_of: None,
            signature_args: None,
        }
    }

    /// The requirements of a function (ADR 0149), in order, each with the
    /// body that computes it: a `bool` needed at compile time that is part of
    /// the function, in its signature with all its `comptime` arguments. A
    /// function that is not `generic` has none: `where` is reported, and its
    /// expressions are not lowered, so that they give no second report.
    fn requirements(&mut self, clause: &ast::WhereClause, generic: bool) -> Vec<Requirement> {
        if !generic {
            self.diags.push(
                Diagnostic::error(
                    "resolve::where-not-generic",
                    "only a generic function takes requirements",
                )
                .label(clause.keyword, "on a function that is not generic")
                .help("requirements are about the `comptime` arguments of an instance, and a function with no `comptime` parameter, outside a made type, has one instance: remove `where`, and check a condition on constants with a `comptime { assert(..) }` item (ADR 0149)"),
            );
            return Vec::new();
        }
        // What a requirement computes, nested bodies too, depends on every
        // `comptime` argument (ADR 0149).
        self.signature_args = (self.generic.as_ref()).map(|generic| generic.params.len());
        let requirements = (clause.requirements.iter())
            .map(|requirement| Requirement {
                body: self.comptime_value(
                    &requirement.condition,
                    "requirement",
                    Ty::Bool,
                    Comptime::Requirement,
                ),
                text: requirement.text.clone(),
            })
            .collect();
        self.signature_args = None;
        requirements
    }

    /// Declares, as the first parameters of a function written in a made
    /// type, the `comptime` parameters `params` of the function that makes
    /// it, in order: constants of the instance, which the type's arguments
    /// give (ADR 0130). The function's own `comptime` parameters follow them.
    fn made_params(&mut self, params: &[(String, Ty, Span)]) {
        for (name, ty, span) in params {
            let name = ast::Ident {
                name: name.clone(),
                span: *span,
            };
            let local = self.declare(&name, *ty, false);
            if let Some(generic) = &mut self.generic {
                generic.params.push(local);
                generic.types.push(*ty);
            }
        }
    }

    /// `Self` in a function written in the made type `made`: the body that
    /// makes the type in the instance, written at `span` (ADR 0130).
    fn made_self_ty(&mut self, made: MadeTypeId, span: Span) -> Ty {
        let body = self.computed_body(span, "type", Ty::Type, Comptime::Type, |this| {
            this.new_expr(ExprKind::MadeType(made), span)
        });
        Ty::Computed(body)
    }

    /// `resolve::generic-fixed-symbol` for the `comptime` parameter `param` of
    /// a function that the target, C or assembly calls by its symbol: it has
    /// one signature and one symbol, so no instance could be called (ADR 0126).
    fn fixed_symbol_param(
        &mut self,
        param: &ast::Param,
        kind: &ast::FnKind,
        external: bool,
        export: bool,
        naked: bool,
    ) {
        let what = match kind {
            ast::FnKind::Entry => "the entry function",
            ast::FnKind::Panic => "the panic function",
            ast::FnKind::Interrupt(_) => "an interrupt handler",
            ast::FnKind::Plain if external => "an `extern fn`",
            ast::FnKind::Plain if export => "an `#[export]` function",
            ast::FnKind::Plain if naked => "a `#[naked]` function",
            ast::FnKind::Plain => return,
        };
        self.diags.push(
            Diagnostic::error(
                "resolve::generic-fixed-symbol",
                format!("{what} cannot have a `comptime` parameter"),
            )
            .label(param.name.span, "a `comptime` parameter")
            .help("the target, C or assembly calls it by its symbol, so it has one signature and one symbol, and no instance could be called; write an ordinary function that calls a generic one (ADR 0126)"),
        );
    }

    /// The receiver of a function of the type `self_ty`, declared as its
    /// first parameter, after those of a made type's function (ADR 0130): a
    /// local named `self` of type `Self`, `&Self` or `&mut Self`, assignable
    /// for `mut self` (ADR 0113). A peripheral type by value is recorded as
    /// any parameter of one is (ADR 0058).
    fn receiver_param(&mut self, receiver: &ast::Receiver, self_ty: Ty) {
        let ty = match receiver.kind {
            ast::ReceiverKind::Value | ast::ReceiverKind::MutValue => {
                if let Ty::Peripheral(_) = self_ty {
                    self.peripherals_by_value.push(PeripheralByValue {
                        span: receiver.span,
                        ty: self_ty,
                        position: UnsizedPosition::Parameter,
                    });
                    Ty::Error
                } else {
                    self_ty
                }
            }
            ast::ReceiverKind::Ref => Ty::reference(false, false, self_ty),
            ast::ReceiverKind::RefMut => Ty::reference(true, false, self_ty),
        };
        let name = ast::Ident {
            name: "self".to_owned(),
            span: receiver.span,
        };
        self.declare(&name, ty, receiver.kind == ast::ReceiverKind::MutValue);
    }

    /// The stand-in for a function of an `impl` whose type was reported:
    /// neither its signature nor its body is lowered, so that its `Self` and
    /// `self` give no further errors; lowering errors stop the pipeline.
    fn skipped_fn(&mut self, decl: &ast::FnDecl) -> Fn {
        Fn {
            name: decl.name.name.clone(),
            path: self.path_of(self.module, &decl.name.name),
            symbol: None,
            name_span: decl.name.span,
            module: self.module,
            vis: visibility(decl.vis),
            kind: FnKind::Plain,
            is_unsafe: false,
            is_comptime_fn: false,
            ret: Ty::Unit,
            ret_span: None,
            param_count: 0,
            locals: Vec::new(),
            body: Some(Block {
                stmts: Vec::new(),
                tail: None,
                span: decl.span,
            }),
            span: decl.span,
            runtime: false,
            comptime: None,
            align: None,
            stack: None,
            owner: None,
            comptime_params: Vec::new(),
            requirements: Vec::new(),
            generic_of: None,
            signature_args: None,
        }
    }
}

/// The symbol of the function or static `name` of `module`, unless it is
/// `#[export]` or `extern` (ADR 0051): its path joined by dots, and its own
/// name in the root module. A module's path is its names joined by `::`,
/// which no name contains.
fn path_symbol(modules: &[ModuleDef], module: ModuleId, name: &str) -> String {
    let prefix = &modules[module.0 as usize].path;
    if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{}.{name}", prefix.replace("::", "."))
    }
}
