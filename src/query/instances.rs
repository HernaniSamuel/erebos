//! Instances of functions (ADR 0126): interning them and the signatures
//! (ADR 0136), the context each is checked and built in, their symbols and
//! names, what is written in which, and the calls that make them.

use crate::hir::{self, ArrayLen, FnId};
use crate::mir::BodyId;
use crate::span::Span;
use crate::ty::{self, Tables};

use super::needs::Need;
use super::{
    Edge, Instance, InstanceArg, InstanceId, Item, MAX_INSTANCE_DEPTH, MAX_INSTANCES, Node,
    Queries, ReportScope, Signature, SignatureId, State, Verdict, contains,
};

impl Queries<'_> {
    /// The id of `instance`, made if it is new: asking twice for the same
    /// function and arguments gives one id (ADR 0126).
    pub fn intern_instance(&mut self, instance: Instance) -> InstanceId {
        if let Some(&id) = self.fn_instance_ids.get(&instance) {
            return id;
        }
        let id = InstanceId(self.fn_instances.len() as u32);
        self.fn_instances.push(instance.clone());
        self.fn_instance_ids.insert(instance, id);
        self.tables.push(Tables::default());
        self.provisional.push(0);
        self.held.push(false);
        self.checked.push(State::NotStarted);
        self.bodies.push(State::NotStarted);
        id
    }

    /// The instance of function `id` itself, without arguments: the only
    /// instance of a function without `comptime` parameters.
    pub fn own_instance(&self, id: FnId) -> InstanceId {
        self.own_instances[id.0 as usize]
    }

    /// The instance `id` is of.
    pub fn instance_def(&self, id: InstanceId) -> &Instance {
        &self.fn_instances[id.0 as usize]
    }

    /// The function `id` is an instance of.
    pub fn instance_fn(&self, id: InstanceId) -> FnId {
        self.instance_def(id).fn_id
    }

    /// The number that calls name the body of instance `id` by while bodies
    /// are built, and evaluated: its own. `into_mir` renumbers them in the
    /// canonical order.
    pub fn body_id(&self, id: InstanceId) -> BodyId {
        BodyId(id.0)
    }

    /// `body_id` of a function's own instance.
    pub fn fn_body_id(&self, id: FnId) -> BodyId {
        self.body_id(self.own_instance(id))
    }

    /// The instance whose body `id` names, before `into_mir` renumbers.
    pub fn body_instance(&self, id: BodyId) -> InstanceId {
        InstanceId(id.0)
    }

    /// Every instance made so far, in the order their bodies are numbered
    /// (ADR 0126, "Dumps and the order of bodies"): the functions in the
    /// order of HIR, and after each its instances with arguments, sorted by
    /// symbol. A generic function has no instance without arguments, so its
    /// instances take its place. The own instance of a body written in a
    /// branch of an `if comptime` that is not taken is not among them: that
    /// body has no MIR (ADR 0143); nor is the own instance of a value of a
    /// type that no evaluation made (`members_of_unmade_types`). Asked once
    /// every body is checked.
    pub(super) fn canonical_order(&self) -> Vec<InstanceId> {
        let mut with_args: Vec<Vec<(String, InstanceId)>> = vec![Vec::new(); self.hir.fns.len()];
        for (index, instance) in self.fn_instances.iter().enumerate() {
            let id = InstanceId(index as u32);
            if self.is_generic_instance(id) {
                with_args[instance.fn_id.0 as usize].push((self.instance_symbol(id), id));
            }
        }
        let unmade = self.members_of_unmade_types();
        let mut order = Vec::with_capacity(self.fn_instances.len());
        for (index, mut instances) in with_args.into_iter().enumerate() {
            let own = self.own_instances[index];
            if own.0 != u32::MAX
                && !unmade.contains(&FnId(index as u32))
                && self.in_checked_code(self.hir.fns[index].span)
            {
                order.push(own);
            }
            instances.sort();
            order.extend(instances.into_iter().map(|(_, id)| id));
        }
        order
    }

    /// The innermost branch of an `if comptime` that holds `span`, if any
    /// (ADR 0143): `span` is written in a branch at whatever depth if there is
    /// one.
    pub fn comptime_branch_at(&self, span: Span) -> Option<Span> {
        (self.hir.comptime_branches.iter())
            .map(|branch| branch.span)
            .filter(|&branch| contains(branch, span))
            .min_by_key(|branch| branch.hi - branch.lo)
    }

    /// The branches of the `if comptime`s that the body of function `body`
    /// writes inside `span`, at whatever depth (ADR 0143). Those of a body
    /// computed at compile time that is written there, as a length is, are
    /// that body's and not among them.
    pub fn comptime_branches_within(
        &self,
        body: FnId,
        span: Span,
    ) -> impl Iterator<Item = &hir::ComptimeBranch> {
        (self.hir.comptime_branches.iter())
            .filter(move |branch| branch.fn_id == body && contains(span, branch.span))
    }

    /// Whether the code at `span` is in the code that was checked (ADR 0143):
    /// every branch of an `if comptime` that holds it is the one its `if`
    /// takes, as the check of the body that holds the `if` recorded it. A body
    /// that was not checked takes none. For a body that is part of a generic
    /// function, the instance asked is that of the context.
    pub fn in_checked_code(&self, span: Span) -> bool {
        (self.hir.comptime_branches.iter())
            .filter(|branch| contains(branch.span, span))
            .all(|branch| {
                self.known_body_key(branch.fn_id).is_some_and(|id| {
                    self.tables[id].taken().condition(branch.if_id) == Some(Some(branch.value))
                })
            })
    }

    /// Whether a report that lowering recorded at `span` is made in the
    /// circumstances `reach` says (ADR 0126).
    pub fn reaches(&self, span: Span, reach: ReportScope) -> bool {
        // Most of what a pass over a branch looks at is not in it.
        if let ReportScope::Branch(branch) = reach
            && !contains(branch, span)
        {
            return false;
        }
        let branch = self.comptime_branch_at(span);
        // A type written in a parameter's type or in a requirement belongs to
        // it alone, but for what is written in a branch inside it.
        if let ReportScope::InSignature(part) = reach {
            return contains(part, span) && !branch.is_some_and(|branch| contains(part, branch));
        }
        // What is written in a branch is the branch's alone (ADR 0143). A
        // function or a made type that holds `span` holds the branch too
        // (`Hir::comptime_branches`), so the branch is the innermost.
        if let Some(branch) = branch {
            return reach == ReportScope::Branch(branch);
        }
        // What a function of a made type writes in its attributes is outside
        // every instance, as for any function (ADR 0130).
        if self.in_made_fn_attributes(span) {
            return matches!(reach, ReportScope::Outside);
        }
        let inside = self.generic_holding(span);
        let members = self.made_members_at(span);
        match reach {
            ReportScope::Outside => inside.is_none() && members.is_none(),
            // But for its requirements, which no instance checks (ADR 0149).
            ReportScope::Within(generic) => {
                inside == Some(generic)
                    && members.is_none()
                    && !self.is_in_requirement(generic, span)
            }
            ReportScope::Members(made) => members == Some(made),
            // Both were answered above: a `Branch` whose span holds `span`
            // is the branch `comptime_branch_at` found.
            ReportScope::InSignature(_) | ReportScope::Branch(_) => false,
        }
    }

    /// Whether `span` is written in a requirement of the generic function
    /// `generic` (ADR 0149): what is there is reported by the signature that
    /// checks the requirement, if it does.
    pub fn is_in_requirement(&self, generic: FnId, span: Span) -> bool {
        (self.hir.fn_(generic).requirements.iter())
            .any(|requirement| contains(self.hir.fn_(requirement.body).span, span))
    }

    /// The generic function that `span` is written in, if any: the
    /// innermost, since a function written in a made type is inside the
    /// function that makes it (ADR 0130).
    pub(super) fn generic_holding(&self, span: Span) -> Option<FnId> {
        self.generic_spans
            .iter()
            .filter(|(within, _)| contains(*within, span))
            .min_by_key(|(within, _)| within.hi - within.lo)
            .map(|&(_, id)| id)
    }

    /// Whether `span` is written in a requirement of any generic function.
    pub fn is_written_in_requirement(&self, span: Span) -> bool {
        (self.generic_holding(span)).is_some_and(|generic| self.is_in_requirement(generic, span))
    }

    /// Whether `span` is written in code that no instance has, in a branch of
    /// an `if comptime` or not: outside every generic function and the members
    /// of every made type, or in the attributes of a function of a made type.
    /// It is what `ReportScope::Outside` takes of what is in no branch.
    pub fn is_outside_instances(&self, span: Span) -> bool {
        self.in_made_fn_attributes(span)
            || (self.generic_holding(span).is_none() && self.made_members_at(span).is_none())
    }

    /// The made type whose members are written at `span`, if any (ADR 0129):
    /// what is written in its expression, but for its functions and their
    /// attributes, which are functions' and not members (ADR 0130).
    pub fn made_members_at(&self, span: Span) -> Option<hir::MadeTypeId> {
        (self.hir.made_types.iter().enumerate())
            .find(|(_, made)| {
                contains(made.span, span) && !made.fn_spans.iter().any(|&f| contains(f, span))
            })
            .map(|(index, _)| hir::MadeTypeId(index as u32))
    }

    /// Whether `span` is written in the attributes of a function of a made
    /// type: evaluated once for the function, whatever the instances of the
    /// type, as those of any function are (ADR 0126, 0130).
    fn in_made_fn_attributes(&self, span: Span) -> bool {
        (self.hir.made_types.iter()).any(|made| {
            (made.fns.iter().zip(&made.fn_spans)).any(|(&f, &region)| {
                contains(region, span) && !contains(self.hir.fn_(f).span, span)
            })
        })
    }

    /// The indices in `Hir::computed_uses` of the types that the generic
    /// function `id` computes from its parameters.
    pub fn generic_computed_uses(&self, id: FnId) -> &[usize] {
        self.generic_uses.get(&id).map_or(&[], Vec::as_slice)
    }

    /// The instances of function `id` that are of a generic function, sorted by
    /// symbol (ADR 0126): the function has no instance of its own.
    pub fn generic_instances_of(&self, id: FnId) -> Vec<InstanceId> {
        let mut found: Vec<(String, InstanceId)> = (self.fn_instances.iter().enumerate())
            .filter(|(_, instance)| instance.fn_id == id)
            .map(|(index, _)| InstanceId(index as u32))
            .filter(|&instance| self.is_generic_instance(instance))
            .map(|instance| (self.instance_symbol(instance), instance))
            .collect();
        found.sort();
        found.into_iter().map(|(_, instance)| instance).collect()
    }

    /// Whether `id` is an instance of a generic function, or of a body that is
    /// part of one (ADR 0126): the instances that have no own instance. They
    /// have arguments, but for those of a function of a made type whose
    /// maker has no parameters and that has none of its own (ADR 0130).
    pub(super) fn is_generic_instance(&self, id: InstanceId) -> bool {
        self.hir.fn_(self.instance_def(id).fn_id).has_instances()
    }

    /// The symbol of instance `id` (ADR 0126, "Symbols"): its function's,
    /// then its `comptime` arguments in parentheses, separated by commas with
    /// no space. A function without arguments has its own.
    pub fn instance_symbol(&self, id: InstanceId) -> String {
        let instance = self.instance_def(id);
        self.symbol_of(instance.fn_id, &instance.args)
    }

    /// `instance_symbol` of `f` with the arguments `args`. A function of a
    /// made type has the symbol of the function that makes the type, with the
    /// type's arguments in parentheses (empty ones too), a dot, its name, and
    /// its own arguments if it has any: `ring.Ring(u8,64).get(3)`, and
    /// `Point3().new` (ADR 0130).
    fn symbol_of(&self, f: FnId, args: &[InstanceArg]) -> String {
        let function = self.hir.fn_(f);
        let spelled = |args: &[InstanceArg]| -> String {
            let args: Vec<String> = (args.iter())
                .map(|arg| self.spell_arg(arg).replace("; ", ";").replace(", ", ","))
                .collect();
            args.join(",")
        };
        let (name, args) = match function.made_type() {
            Some(made) => {
                let maker = self.hir.made_types[made.0 as usize].maker;
                let (type_args, own) =
                    args.split_at(self.hir.made_prefix(function).min(args.len()));
                let ty = self.symbol_of(maker, type_args);
                // `Point3()`: a type made by a function without parameters.
                let ty = if type_args.is_empty() {
                    format!("{ty}()")
                } else {
                    ty
                };
                (format!("{ty}.{}", function.name), own)
            }
            None => (
                function
                    .symbol
                    .clone()
                    .unwrap_or_else(|| function.path.clone()),
                args,
            ),
        };
        if args.is_empty() {
            return name;
        }
        format!("{name}({})", spelled(args))
    }

    /// `instance_symbol` as diagnostics show it, with the path of the
    /// function and a space after each comma and semicolon: `fill(u8, 16)`
    /// (ADR 0126).
    pub fn instance_name(&self, id: InstanceId) -> String {
        let instance = self.instance_def(id);
        self.name_of(instance.fn_id, &instance.args)
    }

    /// `instance_name` of `f` with the arguments `args`. A function of a made
    /// type is shown as its type, `::` and its name, with its own arguments
    /// after it: `ring::Ring(u8, 64)::get(3)` (ADR 0130).
    pub fn name_of(&self, f: FnId, args: &[InstanceArg]) -> String {
        let function = self.hir.fn_(f);
        let spelled = |args: &[InstanceArg]| -> String {
            let args: Vec<String> = args.iter().map(|arg| self.spell_arg(arg)).collect();
            args.join(", ")
        };
        let (name, args) = match function.made_type() {
            Some(made) => {
                let maker = self.hir.made_types[made.0 as usize].maker;
                let (type_args, own) =
                    args.split_at(self.hir.made_prefix(function).min(args.len()));
                let ty = self.type_name_of(maker, type_args);
                (format!("{ty}::{}", function.name), own)
            }
            None => (function.path.clone(), args),
        };
        if args.is_empty() {
            return name;
        }
        format!("{name}({})", spelled(args))
    }

    /// How the type that the function `maker` makes with `args` is shown: the
    /// function as it is shown, then its arguments in parentheses, empty ones
    /// too, so that `Point3()` reads as made (ADR 0129).
    pub(super) fn type_name_of(&self, maker: FnId, args: &[InstanceArg]) -> String {
        let name = self.name_of(maker, args);
        if args.is_empty() {
            format!("{name}()")
        } else {
            name
        }
    }

    /// A `comptime` argument as ADR 0126 spells it: a type as it is shown, an
    /// integer in decimal, an enum value as the path of its variant.
    fn spell_arg(&self, arg: &InstanceArg) -> String {
        match arg {
            InstanceArg::Type(number) => self.type_of_value(*number).to_string(),
            InstanceArg::Int(value) => value.to_string(),
            InstanceArg::Bool(value) => value.to_string(),
            InstanceArg::Enum(id, variant) => self.enum_def(*id).variant_path(*variant as usize),
        }
    }

    /// Runs `f` with the `comptime` arguments `args` as the context of the
    /// types and values computed at compile time that are part of a generic
    /// function, and puts the context back (ADR 0126).
    pub fn with_args<T>(&mut self, args: Vec<InstanceArg>, f: impl FnOnce(&mut Self) -> T) -> T {
        self.with_context(args, false, f)
    }

    /// [`Queries::with_args`] for the arguments of instance `id`, whose code
    /// `f` checks or builds.
    pub fn in_instance<T>(&mut self, id: InstanceId, f: impl FnOnce(&mut Self) -> T) -> T {
        let instance = self.instance_def(id);
        let (args, queried) = (instance.args.clone(), instance.queried);
        self.with_context(args, queried, f)
    }

    /// [`Queries::with_args`], with whether the context is that of a type
    /// that a query computes (`Queries::queried`).
    fn with_context<T>(
        &mut self,
        args: Vec<InstanceArg>,
        queried: bool,
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let saved = (
            std::mem::replace(&mut self.context, args),
            std::mem::replace(&mut self.queried, queried),
        );
        let result = f(self);
        (self.context, self.queried) = saved;
        result
    }

    /// The `comptime` argument number `index` of the context.
    pub fn context_arg(&self, index: u32) -> Option<&InstanceArg> {
        self.context.get(index as usize)
    }

    /// The instance of the body `f`, a function or a body computed at
    /// compile time, in the context: its own, or with the context's
    /// arguments if it is part of a generic function. `None` outside one
    /// (ADR 0126).
    pub(super) fn body_key(&mut self, f: FnId) -> Option<InstanceId> {
        let args = self.body_args(f)?;
        match args {
            None => Some(self.own_instance(f)),
            Some(args) => {
                let queried = self.is_queried_body(f);
                Some(self.intern_instance(Instance {
                    fn_id: f,
                    args,
                    queried,
                }))
            }
        }
    }

    /// Whether the body `f`, asked for in the context, is computed for a
    /// query in a signature, apart from what an instance computes (ADR 0148):
    /// a body of the function whose type is being computed. A body that is no
    /// part of a generic function is the one it is, and a part of a signature
    /// belongs to that signature whoever asks.
    fn is_queried_body(&self, f: FnId) -> bool {
        let function = self.hir.fn_(f);
        self.queried && function.generic_of.is_some() && function.signature_args.is_none()
    }

    /// [`Queries::body_key`] if the instance exists already.
    pub(super) fn known_body_key(&self, f: FnId) -> Option<InstanceId> {
        match self.body_args(f)? {
            None => Some(self.own_instance(f)),
            Some(args) => {
                let instance = Instance {
                    fn_id: f,
                    args,
                    queried: self.is_queried_body(f),
                };
                self.fn_instance_ids.get(&instance).copied()
            }
        }
    }

    /// The arguments of the instance of the body `f` in the context, or
    /// `Some(None)` for a body that is no part of a generic function, which
    /// has the one instance it has, and `None` where there is no instance.
    ///
    /// A body that computes the type of a `comptime` parameter depends on
    /// the arguments before that parameter, as many as it is marked with, and
    /// is keyed by those: the context has them first, whether it is that of a
    /// call being checked, of an instance or of a function written in a made
    /// type (ADR 0136). A requirement is marked with all of them (ADR 0149).
    /// Any other body has the context's arguments, which are all of its
    /// function's, or the first ones while a call is being checked. One that
    /// a query computes has them all too, in an instance of its own
    /// (`is_queried_body`).
    fn body_args(&self, f: FnId) -> Option<Option<Vec<InstanceArg>>> {
        let function = self.hir.fn_(f);
        let Some(generic) = function.generic_of else {
            return Some(None);
        };
        if let Some(count) = function.signature_args {
            return Some(Some(self.context.get(..count)?.to_vec()));
        }
        // A function of a made type whose maker has no parameters, and that
        // has none of its own, has instances without arguments (ADR 0130).
        let generic = self.hir.fn_(generic);
        if self.context.is_empty() && !generic.comptime_params.is_empty() {
            return None;
        }
        debug_assert!(
            generic.comptime_params.len() >= self.context.len(),
            "the context belongs to the generic function the body is part of"
        );
        Some(Some(self.context.clone()))
    }

    /// The instance of the generic function that code in instance `id`
    /// belongs to: `id` itself for a function, the instance of the function
    /// it is part of for a body computed at compile time. `None` for a body
    /// computed in a context of the first arguments only.
    pub(super) fn generic_instance(&self, id: InstanceId) -> Option<InstanceId> {
        let instance = self.instance_def(id);
        match self.hir.fn_(instance.fn_id).generic_of {
            None => Some(id),
            Some(generic) => {
                let whole = Instance {
                    fn_id: generic,
                    args: instance.args.clone(),
                    queried: false,
                };
                self.fn_instance_ids.get(&whole).copied()
            }
        }
    }

    /// The node of the graph of calls whose code instance `id` is, or is part
    /// of: the instance of a generic function, or the signature that a body
    /// computing the type of a `comptime` parameter, a requirement or a type
    /// that a query computes belongs to (ADR 0136, 0148, 0149); `None` for
    /// the code of a non-generic item, and for a signature that nothing made,
    /// which nothing asks for.
    pub(super) fn chain_node(&self, id: InstanceId) -> Option<Node> {
        let instance = self.instance_def(id);
        let function = self.hir.fn_(instance.fn_id);
        if function.signature_args.is_some() || instance.queried {
            let signature = Signature {
                fn_id: function.generic_of?,
                args: instance.args.clone(),
            };
            return self
                .signature_ids
                .get(&signature)
                .map(|&id| Node::Signature(id));
        }
        self.generic_instance(id)
            .filter(|&whole| self.is_generic_instance(whole))
            .map(Node::Instance)
    }

    /// The symbol of the node of a chain, which is what diagnostics found
    /// there are tagged with and chains are found by (ADR 0126). That of a
    /// signature is its function's with its arguments and a suffix that no
    /// instance has.
    pub(super) fn node_symbol(&self, node: Node) -> String {
        match node {
            Node::Instance(id) => self.instance_symbol(id),
            Node::Signature(id) => {
                let signature = &self.signatures[id.0 as usize];
                format!(
                    "{}#signature",
                    self.symbol_of(signature.fn_id, &signature.args)
                )
            }
        }
    }

    /// How the note of a level of a chain names the node: an instance as it
    /// is shown, a signature as its function, without arguments (ADR 0136).
    /// A function of a made type is shown with the type's arguments in its
    /// signature with all the arguments, which holds them (ADR 0149).
    pub(super) fn node_name(&self, node: Node) -> String {
        match node {
            Node::Instance(id) => self.instance_name(id),
            Node::Signature(id) => {
                let signature = &self.signatures[id.0 as usize];
                let function = self.hir.fn_(signature.fn_id);
                if function.made_type().is_some()
                    && signature.args.len() == function.comptime_params.len()
                {
                    let type_args = &signature.args[..self.hir.made_prefix(function)];
                    self.name_of(signature.fn_id, type_args)
                } else {
                    function.path.clone()
                }
            }
        }
    }

    /// The provisional depth of a node (`Queries::provisional`).
    fn node_provisional(&self, node: Node) -> u32 {
        match node {
            Node::Instance(id) => self.provisional[id],
            Node::Signature(id) => self.signature_provisional[id.0 as usize],
        }
    }

    /// `node_name` of the node of the chain whose code instance `id` is, or
    /// is part of: how a diagnostic found there names it in its message (ADR
    /// 0144). `None` for the code of a non-generic item.
    pub fn chain_name(&self, id: InstanceId) -> Option<String> {
        self.chain_node(id).map(|node| self.node_name(node))
    }

    /// The symbol of the node of the chain whose code instance `id` is, or
    /// is part of: what a diagnostic found there is tagged with (ADR 0126,
    /// 0136). `None` for the code of a non-generic item.
    pub fn generic_symbol(&self, id: InstanceId) -> Option<String> {
        self.chain_node(id).map(|node| self.node_symbol(node))
    }

    /// `symbol` if it is the symbol of an instance of a generic function: a
    /// symbol is never shared (ADR 0126). What the evaluator tags the
    /// diagnostics of a body by.
    pub fn generic_symbol_named(&self, symbol: &str) -> Option<String> {
        let found = (self.fn_instances.iter().enumerate()).any(|(index, instance)| {
            let id = InstanceId(index as u32);
            self.is_generic_instance(id)
                && self.hir.fn_(instance.fn_id).generic_of.is_none()
                && self.instance_symbol(id) == symbol
        });
        found.then(|| symbol.to_owned())
    }

    /// The instance of `callee` with the arguments `args`, made if it is new,
    /// by a call at `at` in the code of instance `caller` (ADR 0126). The
    /// call is an edge of the graph that depths and chains come from. `None`
    /// when the instance is new and the limit on instances, which is then
    /// reported, or that on signatures was reached.
    pub fn call_instance(
        &mut self,
        caller: InstanceId,
        callee: FnId,
        args: Vec<InstanceArg>,
        at: Span,
    ) -> Option<InstanceId> {
        let from = self.chain_node(caller);
        let instance = Instance {
            fn_id: callee,
            args,
            queried: false,
        };
        let id = match self.fn_instance_ids.get(&instance) {
            Some(&id) => id,
            None => {
                if self.stopped {
                    return None;
                }
                if self.made >= MAX_INSTANCES {
                    self.report_too_many_instances();
                    return None;
                }
                let depth = from.map_or(0, |from| self.node_provisional(from)) + 1;
                let id = self.intern_instance(instance);
                self.provisional[id] = depth;
                self.held[id] = depth > MAX_INSTANCE_DEPTH;
                self.made += 1;
                *self.made_of.entry(callee).or_default() += 1;
                id
            }
        };
        self.edges.push(Edge {
            from,
            to: Node::Instance(id),
            at,
        });
        Some(id)
    }

    /// Runs `f`, which computes the type of the `comptime` parameter of
    /// `callee` that follows the arguments `args`, as the signature of
    /// `callee` with them (ADR 0136), for a call at `at` in the code of
    /// instance `caller`: the signature is made if it is new, the call is an
    /// edge to it, `args` are the context of `f`, and what `f` reports is
    /// found in the signature, as what an instance reports is found in it.
    ///
    /// `ty` is the span of the type as written. When the signature is new, the
    /// rules on where a type may be written are applied to that type, after
    /// `f` has computed it (ADR 0136). The result says whether they reported
    /// something, now or when the signature was made.
    ///
    /// Signatures have a limit of their own (ADR 0146). `None` when the
    /// signature is new and the limit on signatures, which is then reported,
    /// or that on instances was reached: it is not made, and `f` is not run.
    pub fn in_signature<T>(
        &mut self,
        caller: InstanceId,
        callee: FnId,
        args: Vec<InstanceArg>,
        ty: Option<Span>,
        at: Span,
        f: impl FnOnce(&mut Self) -> T,
    ) -> Option<(T, bool)> {
        let from = self.chain_node(caller);
        let signature = Signature {
            fn_id: callee,
            args: args.clone(),
        };
        let (id, new) = match self.signature_ids.get(&signature) {
            Some(&id) => (id, false),
            None => {
                if self.stopped {
                    return None;
                }
                if self.signatures.len() >= self.max_signatures {
                    self.report_too_many_signatures();
                    return None;
                }
                let depth = from.map_or(0, |from| self.node_provisional(from)) + 1;
                let id = SignatureId(self.signatures.len() as u32);
                self.signatures.push(signature.clone());
                self.signature_ids.insert(signature, id);
                self.signature_provisional.push(depth);
                self.signature_reported.push(false);
                (id, true)
            }
        };
        self.edges.push(Edge {
            from,
            to: Node::Signature(id),
            at,
        });
        let before = self.diags.len();
        // What computing the type asks for is what the signature needs, and
        // what asks for the signature needs it (ADR 0141).
        self.needs.need(Need::Signature(id));
        let result = self.computing(Need::Signature(id), |q| {
            q.with_args(args, |q| {
                let result = f(q);
                if let (true, Some(ty)) = (new, ty) {
                    let found = q.diags.len();
                    ty::report_signature_types(q, callee, ty);
                    q.signature_reported[id.0 as usize] = q.diags.len() > found;
                }
                result
            })
        });
        self.annotate_node(before, Node::Signature(id), callee);
        Some((result, self.signature_reported[id.0 as usize]))
    }

    /// The type `declared`, of a parameter of `callee`, a function of a made
    /// type, or its return type, written at `written` if it is written, for a
    /// query at `at` in the code of instance `caller` (ADR 0148). It is
    /// computed with `args`, those of the type, in the signature of `callee`
    /// with them, which are all its arguments: the query makes the signature
    /// if it is new, and is an edge to it. No instance is made and no
    /// requirement evaluated. What is computed is the signature's own, apart
    /// from what an instance computes. The rules on where a type may be
    /// written are applied to the type here, as there may be no instance to
    /// apply them. `{error}` if it failed or breaks a rule (reported), or if
    /// a limit, which is reported, keeps the signature from being made.
    pub(super) fn signature_type(
        &mut self,
        caller: InstanceId,
        callee: FnId,
        args: Vec<InstanceArg>,
        declared: hir::Ty,
        written: Option<Span>,
        at: Span,
    ) -> hir::Ty {
        let signature = Signature {
            fn_id: callee,
            args: args.clone(),
        };
        self.in_signature(caller, callee, args.clone(), None, at, |q| {
            let id = q.signature_ids[&signature];
            q.with_context(args, true, |q| {
                let ty = q.normalize(declared);
                match written {
                    Some(part) if q.queried_part_is_broken(id, callee, part) => hir::Ty::Error,
                    _ => ty,
                }
            })
        })
        .map_or(hir::Ty::Error, |(ty, _)| ty)
    }

    /// Whether a rule on where a type may be written is broken in the type of
    /// `callee` written at `part`, which the signature `id` computed: the
    /// rules are applied once, in the signature's context.
    fn queried_part_is_broken(&mut self, id: SignatureId, callee: FnId, part: Span) -> bool {
        if let Some(&broken) = self.queried_parts.get(&(id, part)) {
            return broken;
        }
        let broken = ty::report_signature_types(self, callee, part);
        self.queried_parts.insert((id, part), broken);
        broken
    }

    /// Whether the `comptime` arguments `args`, all those of `callee`, meet
    /// its requirements, for a call at `at` in the code of instance `caller`
    /// (ADR 0149). The requirements are evaluated in the signature of
    /// `callee` with `args`, which the call is an edge to, the first time
    /// that a call asks; every later call gets the verdict kept. `Failed` too
    /// if the signature is new and a limit, which is reported, keeps it from
    /// being made.
    pub fn requirements(
        &mut self,
        caller: InstanceId,
        callee: FnId,
        args: Vec<InstanceArg>,
        at: Span,
    ) -> Verdict {
        let signature = Signature {
            fn_id: callee,
            args: args.clone(),
        };
        self.in_signature(caller, callee, args, None, at, |q| {
            let id = q.signature_ids[&signature];
            q.verdict(id, &signature)
        })
        .map_or(Verdict::Failed, |(verdict, _)| verdict)
    }

    /// `requirements` for the signature `id`, in its context. The
    /// requirements are evaluated in order, up to the first that is `false`
    /// or fails, and each is an evaluation of its own. One whose evaluation
    /// needs the verdict it is part of is `ty::cycle` (ADR 0149).
    fn verdict(&mut self, id: SignatureId, signature: &Signature) -> Verdict {
        self.needs.need(Need::Item(Item::Requirements(id)));
        if let Some(&verdict) = self.verdicts.get(&id) {
            return verdict;
        }
        let function = self.hir.fn_(signature.fn_id);
        let what = format!(
            "the verdict on the requirements of `{}`",
            self.name_of(signature.fn_id, &signature.args)
        );
        if !self.start(Item::Requirements(id), function.name_span, what) {
            return Verdict::Failed;
        }
        let mut verdict = Verdict::Met;
        for (index, requirement) in function.requirements.iter().enumerate() {
            // A `bool`, of one byte.
            verdict = match self.comptime_int(ArrayLen::Comptime(requirement.body), 1) {
                Some(0) => Verdict::NotMet(index),
                Some(_) => continue,
                None => Verdict::Failed,
            };
            break;
        }
        self.finish(Item::Requirements(id));
        self.verdicts.insert(id, verdict);
        verdict
    }

    /// What a failure of the evaluator outside every instance is found in,
    /// while it evaluates `id` or a `comptime` expression in it: for a
    /// requirement or a body written in one, its signature (ADR 0149). So for
    /// a body of a type of a function that a query may compute, the signature
    /// where a query does and the instance where one does, so that the two
    /// report one diagnostic, which is shown once (ADR 0148). `None` for any
    /// other body.
    pub(super) fn found_in_symbol(&self, id: InstanceId) -> Option<String> {
        let function = self.hir.fn_(self.instance_fn(id));
        (self.hir.is_part_of_requirement(function)
            || (function.signature_args.is_none()
                && (function.generic_of)
                    .is_some_and(|generic| self.is_in_queried_type(generic, function.span))))
        .then(|| self.generic_symbol(id))
        .flatten()
    }

    /// The generic function that instance `id` is of, or is part of.
    pub fn generic_function(&self, id: InstanceId) -> FnId {
        let fn_id = self.instance_fn(id);
        self.hir.fn_(fn_id).generic_of.unwrap_or(fn_id)
    }
}
