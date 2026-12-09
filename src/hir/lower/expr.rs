//! Lowering blocks, statements and expressions, with the scopes of
//! locals.

use std::collections::HashMap;

use crate::diag::Diagnostic;
use crate::hir::literal;
use crate::hir::{
    Asm, AsmOperand, AsmOperandKind, AsmOption, AsmReg, AsmSym, BitStructId, Block, BuiltinEnum,
    Comptime, EnumId, Expr, ExprId, ExprKind, FnId, IntTy, Local, LocalId, LoopVariant, MadeTypeId,
    MadeTypeKind, MemberQuery, ModuleId, NeverPosition, Stmt, StructId, Ty, TypeQuery,
    UnsizedPosition,
};
use crate::span::Span;
use crate::syntax::ast;

use super::resolve::{MadeName, MadeUse};
use super::{
    Def, EnclosingLoop, LoopKind, Lowerer, Named, last_segment, made_type_of, plain_name, written,
};

impl Lowerer<'_> {
    /// `Name { field: value, ... }`: every field exactly once, in any order;
    /// or, for a bit-field struct, ending with `..` (`rest`), which gives
    /// every field it leaves out its default, or for a field with a write
    /// effect the value whose write has no effect (ADR 0059).
    fn struct_lit(
        &mut self,
        expr: &ast::Expr,
        path: &ast::Path,
        inits: &[ast::FieldInit],
        rest: Option<Span>,
    ) -> ExprKind {
        // A constant or a `comptime` parameter of type `type` names the
        // struct: which one it is, if any, is for type checking to find in
        // each instance (ADR 0130).
        if let Some(ty) = self.type_value_named(&path.segments) {
            let fields = inits
                .iter()
                .map(|init| {
                    (
                        init.name.name.clone(),
                        init.name.span,
                        self.expr(&init.value),
                    )
                })
                .collect();
            return ExprKind::TypeLit {
                ty,
                ty_span: path.span,
                fields,
                rest,
            };
        }
        let of = match self.made_literal(path) {
            Some(of) => of,
            None => match self.lookup_path(path) {
                Named::Item(Def::Struct(id)) => Some(LitOf::Struct(id)),
                Named::Item(Def::BitStruct(id)) => Some(LitOf::BitStruct(id)),
                Named::Item(Def::Module(_)) => {
                    self.misused_module(path, "a struct");
                    None
                }
                Named::Failed => None,
                named => {
                    let diag = Diagnostic::error(
                        "resolve::unknown-type",
                        format!("unknown struct `{}`", written(path)),
                    );
                    let help = self.computed_type_help(&path.segments);
                    let diag = match named {
                        Named::Missing(module) => self.missing(diag, path, module, "not a struct"),
                        Named::Item(def) => {
                            diag.label(path.span, format!("{}, not a struct", def.what()))
                        }
                        Named::TypeFn(def, _) => diag.label(
                            path.span,
                            format!("{}, not a struct", self.type_fn_what(def)),
                        ),
                        Named::NoFunction(def) => {
                            self.no_function(Some(diag), def, last_segment(path));
                            return ExprKind::Unit;
                        }
                        _ => diag.label(path.span, "a variant, not a struct"),
                    };
                    let diag = match help {
                        Some(help) => diag.help(help),
                        None => diag,
                    };
                    self.diags.push(diag);
                    None
                }
            },
        };
        let decl = of.map(|of| self.lit_decl(of));
        let fields: Vec<(Option<u32>, Expr)> = inits
            .iter()
            .map(|init| {
                let index = decl.as_ref().and_then(|decl| {
                    decl.fields
                        .iter()
                        .position(|f| f.name.name == init.name.name)
                });
                (index.map(|i| i as u32), self.expr(&init.value))
            })
            .collect();
        let (Some(of), Some(decl)) = (of, decl) else {
            return ExprKind::Unit;
        };
        let name = decl.name;
        let mut given: Vec<Option<Span>> = vec![None; decl.fields.len()];
        for (init, (index, _)) in inits.iter().zip(&fields) {
            match index {
                None => self.diags.push(literal::unknown_field(
                    name,
                    &init.name.name,
                    init.name.span,
                    decl.name_span,
                )),
                Some(i) => match given[*i as usize] {
                    Some(first) => self.diags.push(literal::duplicate_field(
                        &init.name.name,
                        init.name.span,
                        first,
                    )),
                    None => given[*i as usize] = Some(init.name.span),
                },
            }
        }
        // Only a bit-field struct's fields have defaults (ADR 0059).
        let bit_struct = matches!(of, LitOf::BitStruct(_));
        if let Some(rest) = rest
            && !bit_struct
        {
            self.diags.push(literal::no_defaults(name, rest));
        }
        // A field declared twice was reported; only its first counts.
        let first = |i: usize| {
            decl.fields[..i]
                .iter()
                .all(|earlier| earlier.name.name != decl.fields[i].name.name)
        };
        // Without `..`, a literal gives every field (ADR 0021), so outside
        // the visibility of a private field it cannot be written, whether
        // it gives that field or not (ADR 0050); what it misses is not
        // reported then. With `..`, it may leave out a private field that
        // has a default or a write effect (ADR 0059). A private struct is
        // named from outside its module only by a path already reported as
        // private (ADR 0050); its fields are not reported again.
        if !self.is_within(self.module, decl.module) && decl.vis != ast::Visibility::Private {
            let private: Vec<(&LitField, Option<Span>)> = (decl.fields.iter().zip(&given))
                .enumerate()
                .filter(|&(i, (field, given))| {
                    field.vis == ast::Visibility::Private
                        && first(i)
                        && (rest.is_none() || given.is_some() || !field.fillable)
                })
                .map(|(_, (field, &given))| (field, given))
                .collect();
            if !private.is_empty() {
                self.private_fields(path, name, decl.module, &private, bit_struct, rest);
                return ExprKind::Unit;
            }
        }
        let missing: Vec<&LitField> = (decl.fields.iter().zip(&given))
            .enumerate()
            .filter(|&(i, (_, given))| given.is_none() && first(i))
            .map(|(_, (field, _))| field)
            .collect();
        match rest {
            None if !missing.is_empty() => {
                let mut diag = literal::missing_fields(name, &named(&missing), expr.span);
                if bit_struct && missing.iter().all(|field| field.fillable) {
                    diag = diag.help("each field left out has a default or a write effect: end the literal with `..` to give each its default, or the value whose write has no effect (ADR 0059)");
                }
                self.diags.push(diag);
            }
            Some(rest) if bit_struct => {
                let unfilled: Vec<&LitField> = (missing.into_iter())
                    .filter(|field| !field.fillable)
                    .collect();
                if !unfilled.is_empty() {
                    let (message, left_out) = match unfilled.as_slice() {
                        [field] => (
                            format!("the field `{}` of `{name}` has no default", field.name.name),
                            "leaves out a field without a default",
                        ),
                        _ => {
                            let names = named(&unfilled);
                            let (last, others) = names.split_last().expect("several fields");
                            let message = format!(
                                "the fields {} and {last} of `{name}` have no default",
                                others.join(", ")
                            );
                            (message, "leaves out fields without a default")
                        }
                    };
                    let mut diag = Diagnostic::error("resolve::missing-default", message)
                        .label(rest, left_out);
                    for field in &unfilled {
                        diag = diag.label(field.name.span, "declared here without a default");
                    }
                    self.diags.push(diag.help(
                        "`..` gives each field it leaves out its default, written `= value` after the field's bits, or for a field with a write effect the value whose write has no effect: name such a field in the literal, or declare a default for it (ADR 0059)",
                    ));
                }
            }
            _ => {}
        }
        match of {
            LitOf::Struct(id) => {
                let fields = (fields.into_iter())
                    .filter_map(|(index, value)| Some((index?, value)))
                    .collect();
                ExprKind::StructLit(self.struct_tys[id.0 as usize], fields)
            }
            // With each field's name, where the check of its value is
            // located (ADR 0053, 0059).
            LitOf::BitStruct(id) => {
                let fields = (inits.iter().zip(fields))
                    .filter_map(|(init, (index, value))| Some((index?, init.name.span, value)))
                    .collect();
                ExprKind::BitStructLit(self.bit_struct_tys[id.0 as usize], fields, rest)
            }
            LitOf::Made(id) => {
                let fields = (fields.into_iter())
                    .filter_map(|(index, value)| Some((index?, value)))
                    .collect();
                ExprKind::MadeStructLit(id, fields)
            }
        }
    }

    /// `Self { .. }` in a function of a made struct: what its literal builds
    /// (ADR 0130). `None` where the path is not that, for `lookup_path`;
    /// `Some(None)` for a made enum, which has no literal, reported as a
    /// literal of an enum is. The fields are those lowered with the type, the
    /// same in every instance.
    fn made_literal(&mut self, path: &ast::Path) -> Option<Option<LitOf>> {
        let id = self.made_fn.filter(|&id| self.made_self == Some(id))?;
        if plain_name(path).is_none_or(|name| name.name != "Self") {
            return None;
        }
        let made = &self.made_types[id.0 as usize];
        if matches!(made.kind, MadeTypeKind::Struct { .. }) {
            return Some(Some(LitOf::Made(id)));
        }
        let keyword = made.keyword;
        self.diags.push(
            Diagnostic::error("resolve::unknown-type", "unknown struct `Self`")
                .label(path.span, "a made enum, not a struct")
                .label(keyword, "`Self` is made here"),
        );
        Some(None)
    }

    /// `resolve::private-field` for a literal, written at `path`, of the
    /// struct or bit-field struct `name` of `module`, outside the
    /// visibility of its fields `private`, each with where the literal
    /// gives it, if it does (ADR 0050); `rest` is the literal's `..`, which
    /// leaves out only the private fields of a bit-field struct that have
    /// a default or a write effect (ADR 0059).
    fn private_fields(
        &mut self,
        path: &ast::Path,
        name: &str,
        module: ModuleId,
        private: &[(&LitField, Option<Span>)],
        bit_struct: bool,
        rest: Option<Span>,
    ) {
        let fields: Vec<literal::PrivateField> = private
            .iter()
            .map(|(field, given)| literal::PrivateField {
                name: &field.name.name,
                declared: field.name.span,
                given: *given,
                public: false,
            })
            .collect();
        let module = self.module_name(module);
        self.diags.push(literal::private_fields(
            name, &module, path.span, &fields, bit_struct, rest,
        ));
    }

    /// An expression of kind `kind` written at `span`, with an id of its own.
    pub(super) fn new_expr(&mut self, kind: ExprKind, span: Span) -> Expr {
        let id = ExprId(self.next_expr);
        self.next_expr += 1;
        Expr { id, kind, span }
    }

    pub(super) fn block(&mut self, block: &ast::Block) -> Block {
        self.scopes.push(HashMap::new());
        let stmts = block.stmts.iter().map(|stmt| self.stmt(stmt)).collect();
        let tail = block.tail.as_ref().map(|e| Box::new(self.expr(e)));
        self.scopes.pop();
        Block {
            stmts,
            tail,
            span: block.span,
        }
    }

    fn stmt(&mut self, stmt: &ast::Stmt) -> Stmt {
        match stmt {
            ast::Stmt::Let(let_) => {
                // The initializer is resolved before the new name exists, so
                // `let x: u32 = x;` refers to an outer `x`.
                let init = self.expr(&let_.init);
                let ty = self.binding_ty(&let_.ty, UnsizedPosition::Variable, let_.mutable);
                let local = self.declare(&let_.name, ty, let_.mutable);
                Stmt::Let { local, init }
            }
            ast::Stmt::Expr { expr, semi } => Stmt::Expr {
                expr: self.expr(expr),
                semi: *semi,
            },
        }
    }

    /// Adds a local to the innermost scope, shadowing earlier ones.
    pub(super) fn declare(&mut self, name: &ast::Ident, ty: Ty, mutable: bool) -> LocalId {
        let local = self.new_local(name, ty, mutable);
        self.scopes
            .last_mut()
            .expect("locals are declared inside a scope")
            .insert(name.name.clone(), local);
        local
    }

    /// A local, not yet visible in any scope.
    pub(super) fn new_local(&mut self, name: &ast::Ident, ty: Ty, mutable: bool) -> LocalId {
        let local = LocalId(self.locals.len() as u32);
        self.locals.push(Local {
            name: name.name.clone(),
            ty,
            mutable,
            span: name.span,
        });
        local
    }

    /// The number of the `comptime` parameter that the local `local`, found
    /// in the scope `depth`, is, if it is one: the function's parameters are
    /// in its first scope (ADR 0126).
    pub(super) fn comptime_param(&self, local: LocalId, depth: usize) -> Option<u32> {
        let generic = self.generic.as_ref()?;
        if depth != 0 {
            return None;
        }
        generic
            .params
            .iter()
            .position(|&param| param == local)
            .map(|index| index as u32)
    }

    /// [`Lowerer::comptime_param`] for the name `name` as a path would find it.
    pub(super) fn comptime_param_named(&self, name: &str) -> Option<u32> {
        let (local, depth) = self.find_local_scope(name)?;
        self.comptime_param(local, depth)
    }

    pub(super) fn find_local(&self, name: &str) -> Option<LocalId> {
        self.find_local_scope(name).map(|(local, _)| local)
    }

    /// The local `name` refers to, and the index of its scope.
    fn find_local_scope(&self, name: &str) -> Option<(LocalId, usize)> {
        self.scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(depth, scope)| scope.get(name).map(|&local| (local, depth)))
    }

    /// The type value that `segments`, the names of a path, are, if they
    /// name a constant of type `type`, alone or behind a path of modules, or
    /// are one `comptime` parameter of type `type` (ADR 0130): the body that
    /// computes it, whose value type checking finds in each instance. `None`
    /// for any other path, which the caller resolves as it always has. A
    /// constant that is not visible here is reported (`resolve::private-item`)
    /// and still names its type.
    pub(super) fn type_value_named(&mut self, segments: &[ast::Ident]) -> Option<Ty> {
        let (first, last) = (segments.first()?, segments.last()?);
        let span = first.span.to(last.span);
        if let [name] = segments
            && let Some((local, depth)) = self.find_local_scope(&name.name)
        {
            let index = self.comptime_param(local, depth)?;
            let is_type = self
                .generic
                .as_ref()
                .and_then(|generic| generic.types.get(index as usize))
                == Some(&Ty::Type);
            return is_type.then(|| self.computed_value(span, ExprKind::ComptimeParam(index)));
        }
        // Looked up without reporting what is not a constant: that is the
        // caller's to report, as the error of its position.
        let reported = self.diags.len();
        let path = ast::Path {
            segments: segments.to_vec(),
            span,
        };
        match self.lookup_path(&path) {
            Named::Item(Def::Const(id))
                if matches!(self.const_decls[id.0 as usize].0.ty.kind, ast::TyKind::Type) =>
            {
                Some(self.computed_value(span, ExprKind::Const(id)))
            }
            _ => {
                self.diags.truncate(reported);
                None
            }
        }
    }

    /// `A::name`, where `A`, the path before the last name, is a type value
    /// (`type_value_named`): the type value, with where `A` is written and
    /// the name (ADR 0130).
    pub(super) fn type_value_path(&mut self, path: &ast::Path) -> Option<(Ty, Span, ast::Ident)> {
        let (last, init) = path.segments.split_last()?;
        let span = init.first()?.span.to(init.last()?.span);
        let ty = self.type_value_named(init)?;
        Some((ty, span, last.clone()))
    }

    /// The help of ADR 0137 for `segments`, the names of what a path goes
    /// through or a struct literal names, if they are a constant or a `comptime`
    /// parameter whose declared type needs computing (ADR 0136): a path goes
    /// through one only if its type is written `type`, and lowering does not
    /// know what a computed type is. `None` for any other name.
    pub(super) fn computed_type_help(&mut self, segments: &[ast::Ident]) -> Option<&'static str> {
        const HELP: &str = "its type is computed, and a path goes through a constant or a `comptime` parameter only if its type is written `type` (ADR 0137)";
        let (first, last) = (segments.first()?, segments.last()?);
        if let [name] = segments
            && let Some((local, depth)) = self.find_local_scope(&name.name)
        {
            let index = self.comptime_param(local, depth)?;
            let ty = *self.generic.as_ref()?.types.get(index as usize)?;
            return (!ty.is_normal()).then_some(HELP);
        }
        // Looked up as `type_value_named` does, without reporting.
        let reported = self.diags.len();
        let path = ast::Path {
            segments: segments.to_vec(),
            span: first.span.to(last.span),
        };
        let named = self.lookup_path(&path);
        self.diags.truncate(reported);
        let Named::Item(Def::Const(id)) = named else {
            return None;
        };
        let (decl, module) = self.const_decls[id.0 as usize];
        let outer = std::mem::replace(&mut self.module, module);
        let computed = self.written_needs_computing(&decl.ty);
        self.module = outer;
        computed.then_some(HELP)
    }

    /// Whether the type `ty`, as written in the current module, needs
    /// computing (ADR 0136): it holds a name of a constant, a call, or an
    /// array length that is not an integer literal. The names of a
    /// `comptime` parameter and `Self` of a made type are no case here: the
    /// type of a constant has neither.
    fn written_needs_computing(&mut self, ty: &ast::Ty) -> bool {
        match &ty.kind {
            ast::TyKind::Never | ast::TyKind::Unit | ast::TyKind::Type => false,
            ast::TyKind::Applied(..) | ast::TyKind::CallChain(_) => true,
            ast::TyKind::Ptr { pointee, .. } => self.written_needs_computing(pointee),
            ast::TyKind::Ref { referent, .. } => self.written_needs_computing(referent),
            ast::TyKind::Slice(elem) => self.written_needs_computing(elem),
            ast::TyKind::Array { elem, len } => {
                // A literal the lexer rejected is lowered as a known length
                // (`comptime_int`), and reported by the lexer alone.
                !matches!(len.kind, ast::ExprKind::Int(value) if value.is_none_or(|value| value <= IntTy::Usize.max()))
                    || self.written_needs_computing(elem)
            }
            ast::TyKind::Named(path) => {
                let builtin = plain_name(path).is_some_and(|name| {
                    name.name == "bool"
                        || IntTy::from_name(&name.name).is_some()
                        || BuiltinEnum::from_name(&name.name).is_some()
                });
                if builtin {
                    return false;
                }
                let reported = self.diags.len();
                let named = self.lookup_path(path);
                self.diags.truncate(reported);
                matches!(named, Named::Item(Def::Const(_)))
            }
        }
    }

    /// [`Lowerer::computed_type_help`] for a path that goes through the name
    /// before its last segment: `A::name`.
    fn computed_type_help_through(&mut self, path: &ast::Path) -> Option<&'static str> {
        let (_, init) = path.segments.split_last()?;
        if init.is_empty() {
            return None;
        }
        self.computed_type_help(init)
    }

    /// Gives the help of ADR 0137 to what looking up `path` reported after
    /// the first `reported` diagnostics, if `path` goes through a constant or
    /// a `comptime` parameter whose type needs computing.
    pub(super) fn computed_type_help_since(&mut self, path: &ast::Path, reported: usize) {
        if self.diags.len() > reported
            && let Some(help) = self.computed_type_help_through(path)
        {
            self.diags.set_help_from(reported, help);
        }
    }

    /// A path used as a value: a local, shadowing an item of the same name,
    /// a constant, a static, a peripheral (ADR 0058), or `Enum::Variant`
    /// (ADR 0035).
    fn resolve(&mut self, path: &ast::Path) -> Option<ExprKind> {
        if let Some(name) = plain_name(path)
            && let Some((local, depth)) = self.find_local_scope(&name.name)
        {
            // A `comptime` parameter is a constant of the instance, known
            // wherever the function's code is (ADR 0126).
            if let Some(index) = self.comptime_param(local, depth) {
                return Some(ExprKind::ComptimeParam(index));
            }
            if self.comptime_floor.is_some_and(|floor| depth < floor) {
                self.diags.push(
                    Diagnostic::error(
                        "ty::not-comptime",
                        format!("`{}` is only known at run time", name.name),
                    )
                    .label(name.span, "a variable of the running program, used at compile time")
                    .help("compile-time code can use constants, literals and function calls (ADR 0029)"),
                );
                return None;
            }
            return Some(ExprKind::Local(local));
        }
        // A receiver is a local named `self` (ADR 0113).
        if let Some(name) = path.as_single()
            && name.name == "self"
        {
            self.unknown_self(name);
            return None;
        }
        // In the members of a made type, `Self` is the type itself
        // (ADR 0129).
        if let Some(name) = plain_name(path)
            && name.name == "Self"
            && let Some(id) = self.made_self
        {
            return Some(ExprKind::MadeType(id));
        }
        // A built-in type is a value of type `type` (ADR 0125).
        if let Some(name) = plain_name(path) {
            if name.name == "bool" {
                return Some(ExprKind::TypeValue(Ty::Bool));
            }
            if let Some(int) = IntTy::from_name(&name.name) {
                return Some(ExprKind::TypeValue(Ty::Int(int)));
            }
        }
        if let Some(found) = self.made_self_path(path, MadeUse::Value) {
            return match found {
                Some(MadeName::Variant((id, index))) => {
                    Some(ExprKind::MadeVariant(id, index, None))
                }
                Some(MadeName::Fn(_)) => {
                    self.diags.push(
                        Diagnostic::error(
                            "resolve::unknown-name",
                            format!("cannot find `{}`", written(path)),
                        )
                        .label(path.span, "a function of `Self`, which is not a value")
                        .help(format!("call it: `{}(...)`", written(path))),
                    );
                    None
                }
                None => None,
            };
        }
        // `A::V` through a constant or a `comptime` parameter of type `type`
        // (ADR 0130).
        if let Some((ty, ty_span, name)) = self.type_value_path(path) {
            return Some(ExprKind::TypePath {
                ty,
                ty_span,
                name: name.name,
                name_span: name.span,
                args: None,
            });
        }
        let reported = self.diags.len();
        let named = self.lookup_path(path);
        self.computed_type_help_since(path, reported);
        let message = if path.segments.len() == 1 {
            format!("cannot find `{}` in this scope", written(path))
        } else {
            format!("cannot find `{}`", written(path))
        };
        let diag = Diagnostic::error("resolve::unknown-name", message);
        let diag = match named {
            Named::Item(Def::Const(id)) => return Some(ExprKind::Const(id)),
            // So is a declared type (ADR 0125).
            Named::Item(Def::Struct(id)) => {
                return Some(ExprKind::TypeValue(Ty::Struct(
                    self.struct_tys[id.0 as usize],
                )));
            }
            Named::Item(Def::BitStruct(id)) => {
                return Some(ExprKind::TypeValue(Ty::BitStruct(
                    self.bit_struct_tys[id.0 as usize],
                )));
            }
            Named::Item(Def::Enum(id)) => {
                return Some(ExprKind::TypeValue(Ty::Enum(self.enum_tys[id.0 as usize])));
            }
            Named::Item(Def::PeripheralType(id)) => {
                return Some(ExprKind::TypeValue(Ty::Peripheral(
                    self.peripheral_tys[id.0 as usize],
                )));
            }
            Named::Item(Def::Static(id)) => return Some(ExprKind::Static(id)),
            Named::Item(Def::Peripheral(id)) => return Some(ExprKind::Peripheral(id)),
            Named::Variant(id, index) => return Some(ExprKind::Variant(id, index, None)),
            Named::Failed => return None,
            Named::Item(Def::Module(_)) => {
                self.misused_module(path, "a value");
                return None;
            }
            Named::Item(Def::Fn(_)) => diag
                .label(path.span, "a function, which is not a value")
                .help(format!("call it: `{}(...)`", written(path))),
            Named::TypeFn(def, _) => diag
                .label(
                    path.span,
                    format!("{}, which is not a value", self.type_fn_what(def)),
                )
                .help(format!("call it: `{}(...)`", written(path))),
            Named::Missing(module) => {
                if let Some(name) = self.hidden_local(path) {
                    self.hidden_local_error(&name);
                    return None;
                }
                self.missing(diag, path, module, "not found")
            }
            Named::NoFunction(def) => {
                self.no_function(Some(diag), def, last_segment(path));
                return None;
            }
        };
        self.diags.push(diag);
        None
    }

    /// The variable of the function around the made type being lowered that
    /// `path` is the name of, if it is one: the members of a made type do not
    /// see it (ADR 0129).
    pub(super) fn hidden_local(&self, path: &ast::Path) -> Option<ast::Ident> {
        let name = plain_name(path)?;
        (self.hidden_scopes.iter())
            .any(|scope| scope.contains_key(&name.name))
            .then(|| name.clone())
    }

    /// `resolve::unknown-name` for `name`, a variable of the function that a
    /// made type, and a function written in it, do not see (ADR 0129, 0130).
    pub(super) fn hidden_local_error(&mut self, name: &ast::Ident) {
        let help = if self.made_fn.is_some() && self.made_fn == self.made_self {
            "a function of a made type sees the items of the module, `Self` and the `comptime` parameters of the function that makes the type, but none of its variables: pass the value as an argument, or compute it with a function (ADR 0130)"
        } else {
            "the members of a made type see the items of the module, the `comptime` parameters of its function and `Self`, but none of its variables: write the expression in the member, or compute it with a function (ADR 0129)"
        };
        self.diags.push(
            Diagnostic::error(
                "resolve::unknown-name",
                format!("cannot find `{}` in this scope", name.name),
            )
            .label(
                name.span,
                "a variable of the function, which a made type does not see",
            )
            .help(help),
        );
    }

    /// Resolves the callee of a call: a function, or a variant built with
    /// its payload's values (ADR 0039). Locals shadow functions, as in
    /// Rust.
    fn resolve_fn(&mut self, path: &ast::Path) -> Option<Callee> {
        if let Some(name) = plain_name(path)
            && let Some(local) = self.find_local(&name.name)
        {
            let declared = self.locals[local.0 as usize].span;
            self.diags.push(
                Diagnostic::error(
                    "resolve::not-a-function",
                    format!("`{}` is a variable, not a function", name.name),
                )
                .label(name.span, "called here")
                .label(declared, "declared here"),
            );
            return None;
        }
        if let Some(found) = self.made_self_path(path, MadeUse::Call) {
            return match found {
                Some(MadeName::Fn(id)) => Some(Callee::Fn(id)),
                Some(MadeName::Variant((id, index))) => Some(Callee::MadeVariant(id, index)),
                None => None,
            };
        }
        // `A::f(..)` and `A::V(..)` through a constant or a `comptime`
        // parameter of type `type` (ADR 0130).
        if let Some((ty, ty_span, name)) = self.type_value_path(path) {
            return Some(Callee::TypeValue(ty, ty_span, name));
        }
        let diag = Diagnostic::error(
            "resolve::unknown-function",
            format!("cannot find function `{}`", written(path)),
        );
        let reported = self.diags.len();
        let named = self.lookup_path(path);
        self.computed_type_help_since(path, reported);
        let diag = match named {
            Named::Item(Def::Fn(id)) => {
                match &self.fn_decl_of(id).0.kind {
                    ast::FnKind::Entry => {
                        self.diags.push(
                            Diagnostic::error(
                                "resolve::call-entry",
                                "the entry function cannot be called",
                            )
                            .label(path.span, "called here")
                            .help("execution starts there; it is not a function to call"),
                        );
                        return None;
                    }
                    ast::FnKind::Interrupt(_) => {
                        self.diags.push(
                            Diagnostic::error(
                                "resolve::call-interrupt",
                                "an interrupt handler cannot be called",
                            )
                            .label(path.span, "called here")
                            .help("the hardware runs it when the vector it serves is taken; it is not a function to call, although `sym` may name it for its address (ADR 0084)"),
                        );
                        return None;
                    }
                    ast::FnKind::Plain | ast::FnKind::Panic => {}
                }
                return Some(Callee::Fn(id));
            }
            Named::Variant(id, index) => return Some(Callee::Variant(id, index)),
            Named::Failed => return None,
            Named::Item(Def::Module(_)) => {
                self.misused_module(path, "a function");
                return None;
            }
            Named::Item(def) => diag.label(path.span, format!("{}, not a function", def.what())),
            Named::TypeFn(_, id) => return Some(Callee::Fn(id)),
            Named::Missing(module) => self.missing(diag, path, module, "not found"),
            Named::NoFunction(def) => {
                self.no_function(None, def, last_segment(path));
                return None;
            }
        };
        self.diags.push(diag);
        None
    }

    /// The type that `head` gives, and where it is written (ADR 0140): the
    /// first call is read as a type position reads it, and each call after it
    /// is a call of a type function of the type before it, a body of its own
    /// that computes the type. `{error}`, reported, if one failed; the
    /// arguments of the calls after it are still read, for their own errors.
    /// This is what a type position holds when it is `Pair(u8, u16)::First()`.
    pub(super) fn type_call(&mut self, head: &ast::TypeCall) -> (Ty, Span) {
        let start = head.path.span;
        let mut ty_span = start.to(head.close);
        let mut ty = self.applied_at(ty_span, &head.path, &head.args);
        for then in &head.then {
            if ty == Ty::Error {
                for arg in &then.args {
                    self.expr(arg);
                }
                continue;
            }
            let (inner, inner_span) = (ty, ty_span);
            ty_span = start.to(then.close);
            let body = self.computed_body(ty_span, "type", Ty::Type, Comptime::Type, |this| {
                let args = then.args.iter().map(|arg| this.expr(arg)).collect();
                let kind = ExprKind::TypePath {
                    ty: inner,
                    ty_span: inner_span,
                    name: then.name.name.clone(),
                    name_span: then.name.span,
                    args: Some(args),
                };
                this.new_expr(kind, ty_span)
            });
            ty = Ty::Computed(body);
        }
        (ty, ty_span)
    }

    /// `Ring(u8, 8)::new(0)`, `Option(u32)::None`, `Pair(u8, u16)::First()::max()`
    /// (ADR 0140): a path through a type value, as one through a constant is
    /// (ADR 0130). What comes before the last `::` is read as a type position
    /// reads the same text (ADR 0125): the first call, and each call of a type
    /// function of the type before it, as a body of its own that computes the
    /// type. What is named in it is for type checking, in each instance.
    fn call_path(
        &mut self,
        head: &ast::TypeCall,
        name: &ast::Ident,
        args: Option<&[ast::Expr]>,
    ) -> ExprKind {
        let (ty, ty_span) = self.type_call(head);
        let args = args.map(|args| args.iter().map(|arg| self.expr(arg)).collect());
        if ty == Ty::Error {
            return ExprKind::Unit;
        }
        ExprKind::TypePath {
            ty,
            ty_span,
            name: name.name.clone(),
            name_span: name.span,
            args,
        }
    }

    /// The call `path(args)` of `builtin`, `Option` or `Result`, written at
    /// `span` as the expression `id`, with types written as expressions as
    /// arguments (ADR 0045, 0125). A count that is not its arity is
    /// `resolve::type-argument-count`, whichever way the function is named.
    fn applied_call(
        &mut self,
        id: ExprId,
        span: Span,
        path: &ast::Path,
        builtin: BuiltinEnum,
        args: &[ast::Expr],
    ) -> Expr {
        if args.len() != builtin.arity() {
            self.type_argument_count(span, path, Some(builtin), args.len());
            for arg in args {
                self.expr(arg);
            }
            return Expr {
                id,
                kind: ExprKind::Unit,
                span,
            };
        }
        let args = args.iter().map(|arg| self.expr(arg)).collect();
        Expr {
            id,
            kind: ExprKind::AppliedTy(builtin, args),
            span,
        }
    }

    /// The call, written at `span`, of the built-in function that asks
    /// `query` (ADR 0148). Its second argument is the name of the member,
    /// read from the syntax tree and never resolved; `fn_param` takes the
    /// number of a parameter after it. A placeholder if the call is not well
    /// formed, reported.
    pub(super) fn member_query(
        &mut self,
        query: MemberQuery,
        span: Span,
        args: &[ast::Expr],
    ) -> ExprKind {
        let (ty, name, index) = match args {
            [ty, name] if !query.takes_index() => (ty, name, None),
            [ty, name, index] if query.takes_index() => (ty, name, Some(index)),
            _ => {
                // The others are read for their own errors, but not the one
                // where the name goes, which names nothing here.
                for (_, arg) in args.iter().enumerate().filter(|&(i, _)| i != 1) {
                    self.expr(arg);
                }
                let given = if args.len() == 1 { "was" } else { "were" };
                self.diags.push(
                    Diagnostic::error(
                        "ty::wrong-arg-count",
                        format!(
                            "`{}` takes {} arguments, but {} {given} given",
                            query.name(),
                            query.arguments(),
                            args.len()
                        ),
                    )
                    .label(span, "in this call")
                    .help(member_query_arguments_help(query)),
                );
                return ExprKind::Unit;
            }
        };
        let ty = self.boxed(ty);
        let member = member_name(name);
        if member.is_none() {
            let rest = if query.takes_index() { ", 0" } else { "" };
            self.diags.push(
                Diagnostic::error(
                    "resolve::member-name",
                    "the name of a member is written as one identifier",
                )
                .label(name.span, "not a name")
                .help(format!(
                    "write the name as it is declared, as in `{}(T, read{rest})`: it is not resolved, and no path, string or constant gives it (ADR 0148)",
                    query.name()
                )),
            );
        }
        // Read after the name is judged, as it is written after it.
        let index = index.map(|index| self.boxed(index));
        let Some(member) = member else {
            return ExprKind::Unit;
        };
        ExprKind::MemberQuery {
            query,
            ty,
            name: member.name.clone(),
            index,
        }
    }

    /// The call `compile_error(arg)` (ADR 0144): its message is read here
    /// from `arg`, if that is a borrowed byte string literal.
    fn compile_error(&mut self, arg: &ast::Expr) -> ExprKind {
        let message = match &arg.kind {
            ast::ExprKind::Ref {
                mutable: false,
                volatile: false,
                expr: referent,
            } => match &referent.kind {
                // A rejected one was reported by the lexer.
                ast::ExprKind::ByteString(bytes) => Some(bytes.clone().unwrap_or_default()),
                _ => None,
            },
            _ => None,
        };
        if message.is_none() {
            // Its names are resolved, as those of all code are, and then it
            // is dropped. So are its variables: no walk of the body finds
            // them, so they would be taken for variables of the code that
            // was checked (`Fn::checked_locals`) even where the call is not.
            let locals = self.locals.len();
            let kept = self.recorded();
            self.expr(arg);
            self.locals.truncate(locals);
            // What it recorded, its lengths and the types written in it, is
            // no more code than it is: nothing checks it (ADR 0144).
            self.forget_recorded_since(kept);
        }
        ExprKind::CompileError {
            message,
            argument: arg.span,
        }
    }

    pub(super) fn expr(&mut self, expr: &ast::Expr) -> Expr {
        let id = ExprId(self.next_expr);
        self.next_expr += 1;
        let kind = match &expr.kind {
            // Rejected literals were reported by the lexer, and the pipeline
            // stops before HIR when there are syntax errors.
            ast::ExprKind::Int(value) => ExprKind::Int(value.unwrap_or(0)),
            ast::ExprKind::Byte(value) => ExprKind::Byte(value.unwrap_or(0)),
            // A rejected one was reported by the lexer.
            ast::ExprKind::ByteString(bytes) => {
                ExprKind::ByteString(bytes.clone().unwrap_or_default())
            }
            ast::ExprKind::Bool(value) => ExprKind::Bool(*value),
            ast::ExprKind::Unit => ExprKind::Unit,
            ast::ExprKind::TypeKw => ExprKind::TypeValue(Ty::Type),
            ast::ExprKind::NeverTy => ExprKind::TypeValue(Ty::Never),
            ast::ExprKind::PtrTy {
                mutable,
                volatile,
                pointee,
            } => ExprKind::PtrTy {
                mutable: *mutable,
                volatile: *volatile,
                pointee: self.boxed(pointee),
            },
            ast::ExprKind::Array(elems) => {
                ExprKind::Array(elems.iter().map(|e| self.expr(e)).collect())
            }
            ast::ExprKind::Repeat(value, len) => {
                let value = self.boxed(value);
                ExprKind::Repeat(value, self.array_len(len))
            }
            ast::ExprKind::Name(path) => match self.resolve(path) {
                Some(kind) => kind,
                // Reported; any placeholder works since lowering errors
                // stop the pipeline.
                None => ExprKind::Unit,
            },
            // Its enum is the expected type, known to type checking
            // (ADR 0044).
            ast::ExprKind::ContextVariant(variant, args) => ExprKind::ContextVariant(
                variant.name.clone(),
                variant.span,
                args.as_ref()
                    .map(|args| args.iter().map(|arg| self.expr(arg)).collect()),
            ),
            ast::ExprKind::Call(path, args)
                if let Some(name) = plain_name(path)
                    && name.name == "assert" =>
            {
                let mut args: Vec<Expr> = args.iter().map(|arg| self.expr(arg)).collect();
                if !matches!(args.len(), 1 | 2) {
                    let given = if args.len() == 1 { "was" } else { "were" };
                    self.diags.push(
                        Diagnostic::error(
                            "ty::wrong-arg-count",
                            format!(
                                "`assert` takes 1 or 2 arguments, but {} {given} given",
                                args.len()
                            ),
                        )
                        .label(expr.span, "in this call")
                        .help(
                            "`assert(cond)` checks one `bool`, and `assert(cond, msg)` adds a message, a `&[u8]` (ADR 0029, 0116)",
                        ),
                    );
                    return Expr {
                        id,
                        kind: ExprKind::Unit,
                        span: expr.span,
                    };
                }
                let message = (args.len() == 2).then(|| Box::new(args.remove(1)));
                ExprKind::Assert(Box::new(args.remove(0)), message, name.span)
            }
            // Built in, whatever else has the name (ADR 0031).
            ast::ExprKind::Call(path, args)
                if let Some(name) = plain_name(path)
                    && (matches!(name.name.as_str(), "len" | "slice" | "end")
                        || TypeQuery::from_name(&name.name).is_some()) =>
            {
                let mut args: Vec<Expr> = args.iter().map(|arg| self.expr(arg)).collect();
                let query = TypeQuery::from_name(&name.name);
                let (params, help) = match query {
                    Some(query) => (1, query_arguments_help(query)),
                    None => match name.name.as_str() {
                        "len" => (1, "`len(s)` gives the length of one slice (ADR 0031)"),
                        "end" => (
                            1,
                            "`end(e)` ends one value of a `#[linear]` struct (ADR 0102)",
                        ),
                        _ => (2, "`slice(p, n)` takes a pointer and a length (ADR 0031)"),
                    },
                };
                if args.len() != params {
                    let plural = if params == 1 { "" } else { "s" };
                    let given = if args.len() == 1 { "was" } else { "were" };
                    self.diags.push(
                        Diagnostic::error(
                            "ty::wrong-arg-count",
                            format!(
                                "`{}` takes {params} argument{plural}, but {} {given} given",
                                name.name,
                                args.len()
                            ),
                        )
                        .label(expr.span, "in this call")
                        .help(help),
                    );
                    return Expr {
                        id,
                        kind: ExprKind::Unit,
                        span: expr.span,
                    };
                }
                let first = Box::new(args.remove(0));
                match (query, args.pop()) {
                    (Some(query), _) => ExprKind::TypeQuery(query, first),
                    (None, Some(len)) => ExprKind::Slice(first, Box::new(len)),
                    (None, None) if name.name == "end" => ExprKind::End(first),
                    (None, None) => ExprKind::Len(first),
                }
            }
            // Built in too (ADR 0148).
            ast::ExprKind::Call(path, args)
                if let Some(query) =
                    plain_name(path).and_then(|name| MemberQuery::from_name(&name.name)) =>
            {
                self.member_query(query, expr.span, args)
            }
            // Built in too (ADR 0144).
            ast::ExprKind::Call(path, args)
                if let Some(name) = plain_name(path)
                    && name.name == "compile_error" =>
            {
                let [arg] = args.as_slice() else {
                    for arg in args {
                        self.expr(arg);
                    }
                    self.diags.push(
                        Diagnostic::error(
                            "ty::wrong-arg-count",
                            format!(
                                "`compile_error` takes 1 argument, but {} were given",
                                args.len()
                            ),
                        )
                        .label(expr.span, "in this call")
                        .help(
                            "`compile_error(msg)` rejects the code it is in when that is checked, with the message `msg`, a `&b\"...\"` (ADR 0144)",
                        ),
                    );
                    return Expr {
                        id,
                        kind: ExprKind::Unit,
                        span: expr.span,
                    };
                };
                self.compile_error(arg)
            }
            // `Option(e)` and `Result(e, f)`: the built-in enums, with types
            // written as expressions as arguments (ADR 0045, 0125).
            ast::ExprKind::Call(path, args)
                if let Some(name) = plain_name(path)
                    && let Some(builtin) = BuiltinEnum::from_name(&name.name)
                    && self.find_local(&name.name).is_none() =>
            {
                return self.applied_call(id, expr.span, path, builtin, args);
            }
            // A function's arguments, or the values of a variant's payload
            // (ADR 0039), which type checking counts.
            ast::ExprKind::Call(path, args) => {
                let callee = self.resolve_fn(path);
                // `core::Option(e)`, or the name a `use` gives it: the same
                // call as `Option(e)` (ADR 0139).
                if let Some(Callee::Fn(callee)) = callee
                    && let Some(builtin) = self.builtin_enum_of(callee)
                {
                    return self.applied_call(id, expr.span, path, builtin, args);
                }
                let args = args.iter().map(|arg| self.expr(arg)).collect();
                match callee {
                    Some(Callee::Fn(callee)) => ExprKind::Call { callee, args },
                    Some(Callee::Variant(id, index)) => ExprKind::Variant(id, index, Some(args)),
                    Some(Callee::MadeVariant(id, index)) => {
                        ExprKind::MadeVariant(id, index, Some(args))
                    }
                    Some(Callee::TypeValue(ty, ty_span, name)) => ExprKind::TypePath {
                        ty,
                        ty_span,
                        name: name.name,
                        name_span: name.span,
                        args: Some(args),
                    },
                    // Reported; lowering errors stop the pipeline.
                    None => ExprKind::Unit,
                }
            }
            ast::ExprKind::CallPath { head, name, args } => {
                self.call_path(head, name, args.as_deref())
            }
            ast::ExprKind::Unary(op, operand) => ExprKind::Unary(*op, self.boxed(operand)),
            ast::ExprKind::Deref(operand) => ExprKind::Deref(self.boxed(operand)),
            ast::ExprKind::StructLit(path, fields, rest) => {
                self.struct_lit(expr, path, fields, *rest)
            }
            ast::ExprKind::Field(base, field) => {
                ExprKind::Field(self.boxed(base), field.name.clone(), field.span)
            }
            // The receiver first, then the arguments, in the order they run
            // (ADR 0114).
            ast::ExprKind::MethodCall(receiver, name, args) => ExprKind::MethodCall {
                receiver: self.boxed(receiver),
                name: name.name.clone(),
                name_span: name.span,
                args: args.iter().map(|arg| self.expr(arg)).collect(),
            },
            ast::ExprKind::SizeOf(ty) => {
                ExprKind::SizeOf(self.memory_ty(ty, NeverPosition::LayoutQuery("size_of")))
            }
            ast::ExprKind::AlignOf(ty) => {
                ExprKind::AlignOf(self.memory_ty(ty, NeverPosition::LayoutQuery("align_of")))
            }
            ast::ExprKind::OffsetOf(ty, field) => {
                let ty = self.memory_ty(ty, NeverPosition::LayoutQuery("offset_of"));
                ExprKind::OffsetOf(ty, field.name.clone(), field.span)
            }
            ast::ExprKind::Index(base, index, open) => {
                ExprKind::Index(self.boxed(base), self.boxed(index), *open)
            }
            ast::ExprKind::Subslice {
                base,
                from,
                to,
                open,
            } => ExprKind::Subslice {
                base: self.boxed(base),
                from: from.as_ref().map(|bound| self.boxed(bound)),
                to: to.as_ref().map(|bound| self.boxed(bound)),
                open: *open,
            },
            ast::ExprKind::AddrOf { mutable, place } => ExprKind::AddrOf {
                mutable: *mutable,
                place: self.boxed(place),
            },
            ast::ExprKind::Ref {
                mutable,
                volatile,
                expr,
            } => ExprKind::Ref {
                mutable: *mutable,
                volatile: *volatile,
                place: self.boxed(expr),
            },
            ast::ExprKind::Binary(op, lhs, rhs, op_span) => {
                ExprKind::Binary(*op, self.boxed(lhs), self.boxed(rhs), *op_span)
            }
            ast::ExprKind::Logical(op, lhs, rhs) => {
                ExprKind::Logical(*op, self.boxed(lhs), self.boxed(rhs))
            }
            ast::ExprKind::Cast(operand, ty) => {
                let operand = self.boxed(operand);
                ExprKind::Cast(operand, self.ty(ty, UnsizedPosition::Cast), ty.span)
            }
            ast::ExprKind::Assign(place, value) => {
                ExprKind::Assign(self.boxed(place), self.boxed(value))
            }
            ast::ExprKind::CompoundAssign(op, place, value, op_span) => {
                ExprKind::CompoundAssign(*op, self.boxed(place), self.boxed(value), *op_span)
            }
            ast::ExprKind::Block(block) => ExprKind::Block(self.block(block)),
            ast::ExprKind::Critical(block) => ExprKind::Critical(self.block(block)),
            ast::ExprKind::Unsafe(block) => ExprKind::Unsafe(self.block(block)),
            ast::ExprKind::If {
                comptime,
                cond,
                then,
                else_,
            } => ExprKind::If {
                comptime: *comptime,
                cond: self.boxed(cond),
                then: self.block(then),
                else_: else_.as_ref().map(|e| self.boxed(e)),
            },
            // The condition and the variant are resolved outside the loop,
            // so a `break` or a `continue` in them names the loop around,
            // and this loop's own label is not visible there (ADR 0153,
            // 0154).
            ast::ExprKind::While {
                label,
                cond,
                variant,
                body,
            } => {
                let cond = self.boxed(cond);
                let variant = self.loop_variant(variant);
                self.push_loop(id, LoopKind::While, label);
                let body = self.block(body);
                self.loops.pop();
                ExprKind::While {
                    cond,
                    variant,
                    body,
                }
            }
            // The bounds are resolved outside the loop and before the
            // variable exists, so `for n: u32 in 0..n` reads an outer `n`;
            // the variable is in a scope of its own around the body, where a
            // `let` of the body may shadow it (ADR 0152).
            ast::ExprKind::For {
                label,
                name,
                ty,
                start,
                end,
                body,
            } => {
                let start = self.boxed(start);
                let end = self.boxed(end);
                let ty_span = ty.span;
                let ty = self.binding_ty(ty, UnsizedPosition::Variable, false);
                self.scopes.push(HashMap::new());
                let local = self.declare(name, ty, false);
                self.push_loop(id, LoopKind::For, label);
                let body = self.block(body);
                self.loops.pop();
                self.scopes.pop();
                ExprKind::For {
                    local,
                    ty_span,
                    start,
                    end,
                    body,
                }
            }
            ast::ExprKind::Loop {
                label,
                variant,
                body,
            } => {
                let variant = self.loop_variant(variant);
                self.push_loop(id, LoopKind::Loop, label);
                let body = self.block(body);
                self.loops.pop();
                ExprKind::Loop { variant, body }
            }
            ast::ExprKind::Match {
                scrutinee,
                arms,
                keyword,
            } => {
                let scrutinee = self.boxed(scrutinee);
                let arms = arms.iter().map(|arm| self.arm(arm)).collect();
                ExprKind::Match {
                    scrutinee,
                    arms,
                    keyword: *keyword,
                }
            }
            ast::ExprKind::Break { label, value } => {
                let target = self.loop_target(expr.span, "break", label.as_deref());
                if let (Some(target), Some(value)) = (&target, value) {
                    self.break_value_check(target, label.is_some(), value);
                }
                ExprKind::Break {
                    target: target.map_or(ExprId(0), |l| l.id),
                    value: value.as_ref().map(|e| self.boxed(e)),
                }
            }
            ast::ExprKind::Continue { label } => ExprKind::Continue {
                target: self
                    .loop_target(expr.span, "continue", label.as_deref())
                    .map_or(ExprId(0), |l| l.id),
            },
            ast::ExprKind::Return(value) => {
                if self.in_comptime {
                    self.diags.push(
                        Diagnostic::error(
                            "resolve::return-in-comptime",
                            "`return` cannot leave code that runs at compile time",
                        )
                        .label(expr.span, "no function to return from")
                        .help(
                            "compile-time code gives its value as its last expression (ADR 0029)",
                        ),
                    );
                }
                ExprKind::Return(value.as_ref().map(|e| self.boxed(e)))
            }
            // It may return from the enclosing function, as `return` does
            // (ADR 0046).
            ast::ExprKind::Try(operand, question) => {
                if self.in_comptime {
                    self.diags.push(
                        Diagnostic::error(
                            "resolve::return-in-comptime",
                            "`?` cannot leave code that runs at compile time",
                        )
                        .label(expr.span, "returns on a failure, with no function to return from")
                        .help(
                            "compile-time code gives its value as its last expression; take the value apart with a `match`, or call a function that uses `?` (ADR 0029, 0046)",
                        ),
                    );
                }
                ExprKind::Try(self.boxed(operand), *question)
            }
            ast::ExprKind::Comptime(inner) => ExprKind::Comptime(self.comptime_operand(inner)),
            ast::ExprKind::Asm(asm) => ExprKind::Asm(Box::new(self.asm(asm))),
            ast::ExprKind::MadeType(made) => self.made_type(expr, made),
        };
        Expr {
            id,
            kind,
            span: expr.span,
        }
    }

    /// The operand of `comptime`, or of `const` in `asm`: it runs at compile
    /// time, where the enclosing function's variables and loops do not exist
    /// (ADR 0029).
    fn comptime_operand(&mut self, inner: &ast::Expr) -> Box<Expr> {
        let floor = self.comptime_floor.replace(self.scopes.len());
        let loops = std::mem::take(&mut self.loops);
        let was_comptime = std::mem::replace(&mut self.in_comptime, true);
        self.scopes.push(HashMap::new());
        let inner = self.boxed(inner);
        self.scopes.pop();
        self.in_comptime = was_comptime;
        self.loops = loops;
        self.comptime_floor = floor;
        inner
    }

    /// An `asm` expression (ADR 0079): the operands' expressions and `sym`'s
    /// path are resolved, in the order written. A `const` operand is a
    /// `comptime` expression, with an expression of its own.
    fn asm(&mut self, asm: &ast::AsmExpr) -> Asm {
        let operands = asm
            .operands
            .iter()
            .map(|operand| {
                let kind = match &operand.kind {
                    ast::AsmOperandKind::In { reg, expr } => AsmOperandKind::In {
                        reg: asm_reg(reg),
                        expr: self.expr(expr),
                    },
                    ast::AsmOperandKind::Out { reg, late, place } => AsmOperandKind::Out {
                        reg: asm_reg(reg),
                        late: *late,
                        place: place.as_ref().map(|place| self.expr(place)),
                    },
                    ast::AsmOperandKind::InOut { reg, expr, out } => AsmOperandKind::InOut {
                        reg: asm_reg(reg),
                        expr: self.expr(expr),
                        out: out
                            .as_ref()
                            .map(|place| place.as_ref().map(|place| self.expr(place))),
                    },
                    ast::AsmOperandKind::Sym(ast::SymTarget::Path(path)) => {
                        AsmOperandKind::Sym(self.asm_sym(path))
                    }
                    ast::AsmOperandKind::Sym(ast::SymTarget::Entry) => {
                        AsmOperandKind::Sym(AsmSym::Entry)
                    }
                    ast::AsmOperandKind::Const(value) => {
                        let id = ExprId(self.next_expr);
                        self.next_expr += 1;
                        AsmOperandKind::Const(Expr {
                            id,
                            kind: ExprKind::Comptime(self.comptime_operand(value)),
                            span: value.span,
                        })
                    }
                    ast::AsmOperandKind::ClobberAbi(abi) => AsmOperandKind::ClobberAbi(abi.clone()),
                };
                AsmOperand {
                    name: operand
                        .name
                        .as_ref()
                        .map(|name| (name.name.clone(), name.span)),
                    kind,
                    span: operand.span,
                }
            })
            .collect();
        Asm {
            templates: asm.templates.clone(),
            operands,
            options: asm
                .options
                .iter()
                .map(|option| AsmOption {
                    kind: option.kind,
                    span: option.span,
                })
                .collect(),
        }
    }

    /// What `sym` names: an item, looked up as any path is. A function or a
    /// static is what it takes; another item is left to the type checker,
    /// which reports it (`ty::asm-sym`).
    fn asm_sym(&mut self, path: &ast::Path) -> AsmSym {
        let other = |what| AsmSym::Other(what, path.span);
        match self.lookup_path(path) {
            Named::Item(Def::Fn(id)) | Named::TypeFn(_, id) => AsmSym::Fn(id),
            Named::Item(Def::Static(id)) => AsmSym::Static(id),
            Named::Item(def) => other(def.what()),
            Named::Variant(..) => other("an enum variant"),
            // Reported; lowering errors stop the pipeline.
            Named::Failed => other("an item"),
            Named::NoFunction(def) => {
                let message = format!("cannot find `{}`", written(path));
                let diag = Diagnostic::error("resolve::unknown-name", message)
                    .help("`sym` names a function or a static by its path (ADR 0079)");
                self.no_function(Some(diag), def, last_segment(path));
                other("an item")
            }
            Named::Missing(module) => {
                let message = if path.segments.len() == 1 {
                    format!("cannot find `{}` in this scope", written(path))
                } else {
                    format!("cannot find `{}`", written(path))
                };
                let diag = Diagnostic::error("resolve::unknown-name", message);
                let diag = self.missing(diag, path, module, "not found");
                self.diags
                    .push(diag.help("`sym` names a function or a static by its path (ADR 0079)"));
                other("an item")
            }
        }
    }

    /// Enters a loop, whose label (ADR 0153) an enclosing loop may not have.
    fn push_loop(&mut self, id: ExprId, kind: LoopKind, label: &Option<ast::Label>) {
        if let Some(label) = label
            && let Some(outer) = self
                .loops
                .iter()
                .find_map(|l| l.label.as_ref().filter(|o| o.name == label.name))
        {
            self.diags.push(
                Diagnostic::error(
                    "resolve::duplicate-label",
                    format!("the label `'{}` is already used by an enclosing loop", label.name),
                )
                .label(label.span, "repeated label")
                .label(outer.span, "the enclosing loop has it")
                .help("give the inner loop another label; a `break 'name` must name one loop (ADR 0153)"),
            );
        }
        self.loops.push(EnclosingLoop {
            id,
            kind,
            label: label.clone(),
        });
    }

    /// The loop that a `break` or `continue` leaves: the one with `label`,
    /// or the innermost. Without one this reports an error and returns
    /// `None`, since lowering errors stop the pipeline.
    fn loop_target(
        &mut self,
        span: Span,
        keyword: &str,
        label: Option<&ast::Ident>,
    ) -> Option<EnclosingLoop> {
        let Some(label) = label else {
            let target = self.loops.last().cloned();
            if target.is_none() {
                self.diags.push(
                    Diagnostic::error(
                        "resolve::outside-loop",
                        format!("`{keyword}` outside of a loop"),
                    )
                    .label(span, "not inside `loop`, `while` or `for`"),
                );
            }
            return target;
        };
        let target = self
            .loops
            .iter()
            .rev()
            .find(|l| l.label.as_ref().is_some_and(|o| o.name == label.name))
            .cloned();
        if target.is_none() {
            let help = if self.loops.iter().all(|l| l.label.is_none()) {
                "a label names an enclosing `loop`, `while` or `for`, written `'name: loop ...` (ADR 0153)".to_owned()
            } else {
                let names: Vec<String> = self
                    .loops
                    .iter()
                    .filter_map(|l| l.label.as_ref())
                    .map(|l| format!("`'{}`", l.name))
                    .collect();
                format!("the enclosing labels are {} (ADR 0153)", names.join(", "))
            };
            self.diags.push(
                Diagnostic::error(
                    "resolve::unknown-label",
                    format!("no enclosing loop has the label `'{}`", label.name),
                )
                .label(label.span, "unknown label")
                .help(help),
            );
        }
        target
    }

    /// A `break` with a value names a `loop`; a `while` and a `for` have
    /// none. The check is against the loop `break` names, which `labelled`
    /// then shows (ADR 0153).
    fn break_value_check(&mut self, target: &EnclosingLoop, labelled: bool, value: &ast::Expr) {
        let (code, name) = match target.kind {
            LoopKind::Loop => return,
            LoopKind::While => ("resolve::break-value-in-while", "while"),
            LoopKind::For => ("resolve::break-value-in-for", "for"),
        };
        let help = match target.kind {
            LoopKind::For => "use `loop` with an `if` to break with a value (ADR 0152)",
            _ => "use `loop` with an `if` to break with a value",
        };
        let mut diag = Diagnostic::error(code, "`break` with a value is only allowed in `loop`")
            .label(value.span, format!("a `{name}` loop has no value"));
        if let (true, Some(label)) = (labelled, &target.label) {
            diag = diag.label(label.span, format!("the `{name}` loop this `break` leaves"));
        }
        self.diags.push(diag.help(help));
    }

    fn boxed(&mut self, expr: &ast::Expr) -> Box<Expr> {
        Box::new(self.expr(expr))
    }

    /// The variant of a loop (ADR 0154), if it has one.
    fn loop_variant(
        &mut self,
        variant: &Option<Box<ast::LoopVariant>>,
    ) -> Option<Box<LoopVariant>> {
        let variant = variant.as_deref()?;
        Some(Box::new(LoopVariant {
            keyword: variant.keyword,
            expr: self.expr(&variant.expr),
        }))
    }
}

impl<'a> Lowerer<'a> {
    /// The declaration of what a literal builds, as the literal checks it.
    fn lit_decl(&self, of: LitOf) -> LitDecl<'a> {
        match of {
            LitOf::Struct(id) => {
                let (decl, module) = self.struct_decls[id.0 as usize];
                LitDecl {
                    name: self.struct_tys[id.0 as usize].name,
                    name_span: decl.name.span,
                    module,
                    vis: decl.vis,
                    fields: (decl.fields.iter())
                        .map(|field| LitField {
                            name: &field.name,
                            vis: field.vis,
                            fillable: false,
                        })
                        .collect(),
                }
            }
            LitOf::BitStruct(id) => {
                let (decl, module) = self.bit_struct_decls[id.0 as usize];
                LitDecl {
                    name: self.bit_struct_tys[id.0 as usize].name,
                    name_span: decl.name.span,
                    module,
                    vis: decl.vis,
                    fields: (decl.fields.iter())
                        .map(|field| LitField {
                            name: &field.name,
                            vis: field.vis,
                            fillable: field.default.is_some() || field.write_effect.is_some(),
                        })
                        .collect(),
                }
            }
            // The fields as the expression of the made type wrote them, found
            // through the function that makes it.
            LitOf::Made(id) => {
                let made = &self.made_types[id.0 as usize];
                let (maker, _) = self.fn_decl_of(made.maker);
                let fields = match made_type_of(maker).map(|written| &written.kind) {
                    Some(ast::MadeTypeKind::Struct(fields)) => fields.as_slice(),
                    _ => &[],
                };
                LitDecl {
                    name: "Self",
                    name_span: made.keyword,
                    module: made.module,
                    vis: ast::Visibility::Pub,
                    fields: (fields.iter())
                        .map(|field| LitField {
                            name: &field.name,
                            vis: field.vis,
                            fillable: false,
                        })
                        .collect(),
                }
            }
        }
    }
}

/// What a struct literal builds (ADR 0021, 0059).
#[derive(Clone, Copy)]
enum LitOf {
    Struct(StructId),
    BitStruct(BitStructId),
    /// The made struct written in a function of it, `Self` (ADR 0130).
    Made(MadeTypeId),
}

/// The declaration of what a struct literal builds, as the literal checks
/// it.
struct LitDecl<'d> {
    /// Its path, as diagnostics show it.
    name: &'static str,
    name_span: Span,
    module: ModuleId,
    vis: ast::Visibility,
    fields: Vec<LitField<'d>>,
}

/// A field of what a struct literal builds.
struct LitField<'d> {
    name: &'d ast::Ident,
    vis: ast::Visibility,
    /// Whether `..` may leave it out: a field of a bit-field struct with a
    /// default or a write effect (ADR 0059).
    fillable: bool,
}

/// The names of `fields`, as messages write them: "`a`".
fn named(fields: &[&LitField]) -> Vec<String> {
    (fields.iter())
        .map(|field| format!("`{}`", field.name.name))
        .collect()
}

/// The help of a call of the query `query` with another number of arguments:
/// what it takes and what it says (ADR 0131, 0145).
fn query_arguments_help(query: TypeQuery) -> &'static str {
    match query {
        TypeQuery::Copy => "`is_copy(t)` takes one type and says whether it is copy (ADR 0131)",
        TypeQuery::Integer => {
            "`is_integer(t)` takes one type and says whether it is an integer type (ADR 0145)"
        }
        TypeQuery::Signed => {
            "`is_signed(t)` takes one type and says whether it is a signed integer type (ADR 0145)"
        }
        TypeQuery::Pointer => {
            "`is_pointer(t)` takes one type and says whether it is a raw pointer type (ADR 0145)"
        }
        TypeQuery::Reference => {
            "`is_reference(t)` takes one type and says whether it is a reference type (ADR 0145)"
        }
        TypeQuery::Array => {
            "`is_array(t)` takes one type and says whether it is an array type, `[T; N]` (ADR 0145)"
        }
        TypeQuery::Slice => {
            "`is_slice(t)` takes one type and says whether it is a pointer or a reference to a slice type (ADR 0145)"
        }
        TypeQuery::Struct => {
            "`is_struct(t)` takes one type and says whether it is a struct, other than a bit-field struct (ADR 0145)"
        }
        TypeQuery::Enum => "`is_enum(t)` takes one type and says whether it is an enum (ADR 0145)",
    }
}

/// The help of a call of the query `query` on a member with another number
/// of arguments (ADR 0148).
fn member_query_arguments_help(query: MemberQuery) -> &'static str {
    match query {
        MemberQuery::HasField => {
            "`has_field(t, name)` takes a type and a name, and says whether the type is a struct with a field of that name visible here (ADR 0148)"
        }
        MemberQuery::FieldType => {
            "`field_type(t, name)` takes a type and a name, and gives the type of that field of the type (ADR 0148)"
        }
        MemberQuery::HasFn => {
            "`has_fn(t, name)` takes a type and a name, and says whether the type has a function of that name visible here (ADR 0148)"
        }
        MemberQuery::IsGenericFn => {
            "`is_generic_fn(t, name)` takes a type and a name, and says whether that function of the type has `comptime` parameters of its own (ADR 0148)"
        }
        MemberQuery::FnParams => {
            "`fn_params(t, name)` takes a type and a name, and gives the number of parameters of that function of the type, the receiver included (ADR 0148)"
        }
        MemberQuery::FnParam => {
            "`fn_param(t, name, i)` takes a type, a name and a `usize`, and gives the type of parameter number `i`, from 0, of that function of the type (ADR 0148)"
        }
        MemberQuery::FnReturn => {
            "`fn_return(t, name)` takes a type and a name, and gives the return type of that function of the type (ADR 0148)"
        }
    }
}

/// The identifier that `arg` is, if it is one name written alone, as the
/// field of `offset_of` is (ADR 0148): not a longer path, and not in
/// parentheses, which widen the span past the path's.
fn member_name(arg: &ast::Expr) -> Option<&ast::Ident> {
    match &arg.kind {
        // `self`, `Self`, `crate` and `super` are keywords, no identifiers.
        ast::ExprKind::Name(path) if arg.span == path.span => path
            .as_single()
            .filter(|name| !matches!(name.name.as_str(), "self" | "Self" | "crate" | "super")),
        _ => None,
    }
}

/// How `asm` writes where an operand lives.
fn asm_reg(reg: &ast::AsmReg) -> AsmReg {
    match reg {
        ast::AsmReg::Class(word) => AsmReg::Class(word.span),
        ast::AsmReg::Explicit(name) => AsmReg::Explicit(name.clone()),
    }
}

/// What a call's path names: a function, or a variant built with its
/// payload's values (ADR 0039).
enum Callee {
    Fn(FnId),
    Variant(EnumId, u32),
    /// `Self::V` in a function of the made enum (ADR 0130).
    MadeVariant(MadeTypeId, u32),
    /// `A::name(..)`, through the type value `A`, written at the span (ADR
    /// 0130).
    TypeValue(Ty, Span, ast::Ident),
}
