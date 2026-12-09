//! The limits on how far instances, signatures and evaluations go (ADR
//! 0126, 0141): the limit on instances, the depths computed from the edges
//! and the instances held for them, and the reports of an evaluation over
//! the limit, with the notes that name the instance of a report.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::diag::{Chain, Chains, Diagnostic, cmp_sites};
use crate::hir::FnId;
use crate::span::Span;

use super::needs::Need;
use super::{
    Edge, InstanceId, Item, MAX_INSTANCE_DEPTH, MAX_INSTANCES, MAX_NESTING, Made, Node, Path,
    PerNode, Queries, SignatureId, State,
};

impl Queries<'_> {
    /// `ty::too-many-instances`, once: a program that makes more than
    /// `MAX_INSTANCES` instances. It names the generic function with the most
    /// (the first of them in the program, if several), and stops the making,
    /// the checking and the release of instances (ADR 0126).
    pub(super) fn report_too_many_instances(&mut self) {
        self.stopped = true;
        let named = self.has_the_most(self.made_of.iter().map(|(&f, &count)| (f, count)));
        self.diags.push(
            Diagnostic::error(
                "ty::too-many-instances",
                format!("the program makes more than {MAX_INSTANCES} instances of generic functions{named}"),
            )
            .help("a generic function that calls itself with new arguments in two places makes a tree of instances whose size doubles with the depth, as `fn f(comptime N: u64) { f(N * 2); f(N * 2 + 1); }` does; the number of instances is limited so that compiling ends (ADR 0126)"),
        );
    }

    /// `ty::too-many-instances` for signatures, once: a program that makes
    /// more than `max_signatures` of them. It names the function with the
    /// most, and stops what the limit on instances stops (ADR 0146).
    pub(super) fn report_too_many_signatures(&mut self) {
        self.stopped = true;
        let mut signatures_of: HashMap<FnId, usize> = HashMap::new();
        for signature in &self.signatures {
            *signatures_of.entry(signature.fn_id).or_default() += 1;
        }
        let named = self.has_the_most(signatures_of.into_iter());
        let limit = self.max_signatures;
        self.diags.push(
            Diagnostic::error(
                "ty::too-many-instances",
                format!("the program makes more than {limit} signatures of generic functions{named}"),
            )
            .help("a generic function whose parameter's type calls it with new arguments in two places makes a tree of signatures whose size doubles with the depth, as `fn F(comptime N: u64, comptime x: Both(F(N * 2, 0), F(N * 2 + 1, 0))) -> type` does; the number of signatures is limited so that compiling ends (ADR 0146)"),
        );
    }

    /// How the message of a limit names, of the functions in `counts` with
    /// what each has, the one that has the most: the first of them in the
    /// program, if several have as many.
    fn has_the_most(&self, counts: impl Iterator<Item = (FnId, usize)>) -> String {
        let most = counts.max_by_key(|&(f, count)| (count, std::cmp::Reverse(f.0)));
        most.map_or(String::new(), |(f, count)| {
            format!("; `{}` has the most, {count}", self.hir.fn_(f).path)
        })
    }

    /// The shortest path to each instance of a generic function from a
    /// non-generic item, found breadth first from all the call edges known
    /// (ADR 0126). Among the edges into an instance from the level before,
    /// the path takes the one whose call site comes first, then the one whose
    /// source has the path that comes first, so that no tie depends on the
    /// order the edges were met in. `None` for an instance no edge reaches.
    fn shortest_paths(&self) -> PerNode<Option<Path>> {
        let mut paths = PerNode {
            instances: self.fn_instances.iter().map(|_| None).collect::<Vec<_>>(),
            signatures: self.signatures.iter().map(|_| None).collect::<Vec<_>>(),
        };
        let mut leaving = PerNode {
            instances: vec![Vec::new(); self.fn_instances.len()],
            signatures: vec![Vec::new(); self.signatures.len()],
        };
        let mut level: Vec<usize> = Vec::new();
        for (index, edge) in self.edges.iter().enumerate() {
            match edge.from {
                Some(from) => leaving[from].push(index),
                None => level.push(index),
            }
        }
        while !level.is_empty() {
            let mut best: HashMap<Node, usize> = HashMap::new();
            for &index in &level {
                let to = self.edges[index].to;
                if paths[to].is_some() {
                    continue;
                }
                let better = best
                    .get(&to)
                    .is_none_or(|&other| self.edge_precedes(&paths, index, other));
                if better {
                    best.insert(to, index);
                }
            }
            let mut reached = Vec::new();
            for (to, index) in best {
                let edge = self.edges[index];
                let mut sites = edge
                    .from
                    .and_then(|from| paths[from].as_ref())
                    .map_or_else(Vec::new, |path| path.sites.clone());
                sites.push(edge.at);
                paths[to] = Some(Path {
                    from: edge.from,
                    at: edge.at,
                    sites,
                });
                reached.push(to);
            }
            level = (reached.iter())
                .flat_map(|&to| leaving[to].iter().copied())
                .collect();
        }
        paths
    }

    /// Whether edge `a` is a better last edge of a shortest path than `b`,
    /// both into the same node from the same level.
    fn edge_precedes(&self, paths: &PerNode<Option<Path>>, a: usize, b: usize) -> bool {
        let (a, b) = (self.edges[a], self.edges[b]);
        let sites = |edge: Edge| -> &[Span] {
            (edge.from)
                .and_then(|from| paths[from].as_ref())
                .map_or(&[], |path| path.sites.as_slice())
        };
        (a.at.file, a.at.lo)
            .cmp(&(b.at.file, b.at.lo))
            .then_with(|| cmp_sites(sites(a), sites(b)))
            .is_lt()
    }

    /// Releases the held instances whose depth, from all the edges known, is
    /// within the limit: they are checked from now on. Their provisional depth
    /// becomes their depth, the length of a real path (ADR 0126).
    pub(super) fn release_held(&mut self) -> Vec<InstanceId> {
        let paths = self.shortest_paths();
        let mut released = Vec::new();
        for (index, path) in paths.instances.iter().enumerate() {
            let id = InstanceId(index as u32);
            let Some(path) = path else { continue };
            if self.held[id] && path.sites.len() as u32 <= MAX_INSTANCE_DEPTH {
                self.held[id] = false;
                self.provisional[id] = path.sites.len() as u32;
                released.push(id);
            }
        }
        released
    }

    /// The instances still held that a call reaches and that no instance
    /// before them on their chain is: the ones that are reported as
    /// `ty::instantiation-depth` (ADR 0142). The chain of an instance is the
    /// path `paths` gives it, through instances and signatures; a signature
    /// is never reported and never ends the walk.
    ///
    /// A signature makes an instance at the depth of its own next signature,
    /// so a chain of signatures makes held instances that none of them is on
    /// the chain of another. They are one mistake: of those whose chain has no
    /// held instance, the ones whose chain has no signature past the depth are
    /// reported, and, when one of them is made by the node that the first
    /// signature past the depth is made by, that is all; otherwise the first
    /// instance of each such signature is reported, the shallowest, then the
    /// one whose path comes first (ADR 0142).
    fn first_held(&self, paths: &PerNode<Option<Path>>) -> HashSet<InstanceId> {
        let mut first = HashSet::new();
        // The held instances with no held instance before them, whose chain
        // has a signature past the depth: by the first such signature.
        let mut after_signature: HashMap<Node, Vec<InstanceId>> = HashMap::new();
        for (index, path) in paths.instances.iter().enumerate() {
            let id = InstanceId(index as u32);
            if path.is_none() || !self.held[id] {
                continue;
            }
            let mut before = path.as_ref().and_then(|path| path.from);
            let mut held_before = false;
            let mut signature = None;
            while let Some(node) = before {
                if let Node::Instance(instance) = node
                    && self.held[instance]
                {
                    held_before = true;
                    break;
                }
                let path = paths[node].as_ref();
                if matches!(node, Node::Signature(_))
                    && path.is_some_and(|path| path.sites.len() as u32 > MAX_INSTANCE_DEPTH)
                {
                    // The walk goes to the root: the last is the first.
                    signature = Some(node);
                }
                before = path.and_then(|path| path.from);
            }
            match (held_before, signature) {
                (true, _) => {}
                (false, None) => {
                    first.insert(id);
                }
                (false, Some(signature)) => after_signature.entry(signature).or_default().push(id),
            }
        }
        // The nodes that the instances reported so far are made by.
        let made_by: HashSet<Option<Node>> = first
            .iter()
            .map(|&id| {
                paths[Node::Instance(id)]
                    .as_ref()
                    .and_then(|path| path.from)
            })
            .collect();
        for (signature, instances) in after_signature {
            let parent = paths[signature].as_ref().and_then(|path| path.from);
            if made_by.contains(&parent) {
                continue;
            }
            let sites = |id: &InstanceId| {
                paths[Node::Instance(*id)]
                    .as_ref()
                    .map_or(&[][..], |path| path.sites.as_slice())
            };
            let best = instances.iter().min_by(|a, b| {
                (sites(a).len().cmp(&sites(b).len()))
                    .then_with(|| cmp_sites(sites(a), sites(b)))
                    .then_with(|| self.instance_name(**a).cmp(&self.instance_name(**b)))
            });
            first.extend(best.copied());
        }
        first
    }

    /// What is left to do when nothing is left to check (ADR 0126, 0142): the
    /// instances still held, the first on each chain, are
    /// `ty::instantiation-depth`; those never
    /// checked, held or cut off by the limit, count as having failed; and the
    /// chains of the instances and signatures are given to the diagnostics,
    /// whose final pass adds them and orders the diagnostics of instances.
    pub(super) fn conclude_instances(&mut self) {
        let paths = self.shortest_paths();
        let too_deep = self.first_held(&paths);
        for (index, path) in paths.instances.iter().enumerate() {
            let id = InstanceId(index as u32);
            let Some(path) = path else { continue };
            if !too_deep.contains(&id) {
                continue;
            }
            let name = self.instance_name(id);
            let mut diag = Diagnostic::error(
                "ty::instantiation-depth",
                format!("`{name}` is more than {MAX_INSTANCE_DEPTH} instances deep"),
            )
            .label(path.at, format!("this call makes `{name}`"))
            .help("instances may call others only to a fixed depth, which catches a function that instantiates itself with ever new arguments, as `fn f(comptime N: usize) { f(N + 1); }` does (ADR 0028, 0126)");
            if let Some(from) = path.from {
                diag = diag.in_instance(self.node_symbol(from));
            }
            self.diags.push(diag);
        }
        for index in 0..self.fn_instances.len() {
            let id = InstanceId(index as u32);
            if !self.is_generic_instance(id) {
                continue;
            }
            if let State::NotStarted = self.checked[id] {
                self.checked[id] = State::Done(false);
                self.bodies[id] = State::Done(None);
            }
        }
        // One note for each node of a chain, made once.
        let note = |node: Node, path: &Option<Path>| -> Option<Arc<str>> {
            let path = path.as_ref()?;
            Some(Arc::from(self.call_note(&self.node_name(node), path.at)))
        };
        let levels = PerNode {
            instances: (paths.instances.iter().enumerate())
                .map(|(index, path)| note(Node::Instance(InstanceId(index as u32)), path))
                .collect::<Vec<_>>(),
            signatures: (paths.signatures.iter().enumerate())
                .map(|(index, path)| note(Node::Signature(SignatureId(index as u32)), path))
                .collect::<Vec<_>>(),
        };
        let nodes = (0..self.fn_instances.len())
            .map(|index| Node::Instance(InstanceId(index as u32)))
            .chain(
                (0..self.signatures.len()).map(|index| Node::Signature(SignatureId(index as u32))),
            );
        let mut chains = Chains::default();
        for node in nodes {
            let Some(path) = &paths[node] else { continue };
            let mut notes = Vec::new();
            let mut at = Some(node);
            while let Some(level) = at {
                let Some(own) = &paths[level] else {
                    break;
                };
                notes.extend(levels[level].clone());
                at = own.from;
            }
            chains.insert(
                self.node_symbol(node),
                Chain::new(notes, path.sites.clone()),
            );
        }
        self.diags.set_chains(chains);
        self.conclude_nesting(&too_deep);
    }

    /// Whether an evaluation was refused for the nesting of evaluations, which
    /// is reported when nothing is left to check (ADR 0141): what a failed
    /// value that has no diagnostic yet may come from.
    pub fn nesting_refused(&self) -> bool {
        !self.needs.refusals().is_empty()
    }

    /// The instances that `conclude_instances` reports as too deep.
    pub(super) fn instances_too_deep(&self) -> HashSet<InstanceId> {
        self.first_held(&self.shortest_paths())
    }

    /// The instance that `need` is computed in, or made by, if it is of a
    /// generic function: what tells whether an evaluation is in one that is
    /// reported as too deep.
    fn need_instance(&self, need: Need) -> Option<InstanceId> {
        let Need::Item(item) = need else {
            return None;
        };
        match item {
            Item::Check(id) | Item::Body(id) | Item::Comptime(id, _) | Item::Value(id) => {
                match self.chain_node(id)? {
                    Node::Instance(instance) => Some(instance),
                    Node::Signature(_) => None,
                }
            }
            Item::Members(made) => self.made_instance(made),
            Item::Copy(composite) => self
                .made_of(composite)
                .and_then(|made| self.made_instance(made)),
            Item::Layout(id) => self
                .made_index(id)
                .map(|index| self.made_structs[index].instance),
            Item::EnumLayout(id) | Item::Discriminant(id, _) => self
                .made_enum_index(id)
                .and_then(|index| self.made_instance(Made::Enum(index))),
            _ => None,
        }
    }

    /// `eval::nesting-depth` (ADR 0141, "The diagnostic"), for what was
    /// recorded so far that was not concluded yet; `too_deep` are the
    /// instances reported as `ty::instantiation-depth`, whose chains it leaves
    /// out.
    ///
    /// After a refusal, at the evaluations that were in progress; without one,
    /// at an evaluation whose height is over the limit, from the heights that
    /// the records give. Called when nothing is left to check, and again when
    /// every body is built, which may need values that checking did not.
    pub(super) fn conclude_nesting(&mut self, too_deep: &HashSet<InstanceId>) {
        let refusals: Vec<Vec<u32>> = self.needs.refusals()[self.nesting_concluded..].to_vec();
        self.nesting_concluded += refusals.len();
        for chain in refusals {
            // The positions that occur more than once are those that a chain
            // that does not end repeats: the first of them is where it is
            // told, and the outermost evaluation if none repeats.
            let positions: Vec<(u32, Span)> = (chain.iter())
                .filter_map(|&node| self.needs.span(node).map(|span| (node, span)))
                .collect();
            let repeated = positions
                .iter()
                .filter(|(_, span)| positions.iter().filter(|(_, other)| other == span).count() > 1)
                .min_by_key(|(_, span)| (span.file, span.lo, span.hi));
            let Some(&(node, span)) = repeated.or(positions.first()) else {
                continue;
            };
            if self.nesting_reported.contains(&span) || self.is_left_out(node, too_deep) {
                continue;
            }
            self.nesting_reported.push(span);
            self.report_nesting(span);
        }
        // Heights are the verdict when nothing was refused: a chain that was
        // computed from its far end is as long as one computed from its head.
        if !self.needs.refusals().is_empty() || self.nesting_height_reported {
            return;
        }
        let heights = self.needs.heights();
        let over: Vec<u32> = (0..heights.len() as u32)
            .filter(|&node| {
                self.needs.nodes()[node as usize].is_evaluation()
                    && heights[node as usize] as usize > MAX_NESTING
                    && self.needs.span(node).is_some()
            })
            .collect();
        let Some(least) = over.iter().map(|&node| heights[node as usize]).min() else {
            return;
        };
        let candidate = over
            .into_iter()
            .filter(|&node| heights[node as usize] == least)
            .filter_map(|node| {
                let span = self.needs.span(node)?;
                let symbol = self
                    .need_instance(self.needs.nodes()[node as usize])
                    .map(|instance| self.instance_symbol(instance));
                Some(((span.file, span.lo, span.hi, symbol), node, span))
            })
            .min_by(|a, b| a.0.cmp(&b.0));
        let Some((_, node, span)) = candidate else {
            return;
        };
        if self.is_left_out(node, too_deep) {
            return;
        }
        self.nesting_height_reported = true;
        self.nesting_reported.push(span);
        self.report_nesting(span);
    }

    /// Whether the evaluation `node`, or what it needs, directly or not, is in
    /// an instance that is `ty::instantiation-depth`: the chain is reported
    /// with the name of its instance and its notes, which say more (ADR 0141).
    fn is_left_out(&self, node: u32, too_deep: &HashSet<InstanceId>) -> bool {
        self.needs.reaches(node, |need| {
            self.need_instance(need)
                .is_some_and(|instance| too_deep.contains(&instance))
        })
    }

    /// `eval::nesting-depth` at `at`. It names no instance and has no chain,
    /// since the evaluations it is about have no instance in common.
    fn report_nesting(&mut self, at: Span) {
        self.diags.push(
            Diagnostic::error(
                "eval::nesting-depth",
                format!("compile-time evaluations nested more than {MAX_NESTING} deep"),
            )
            .label(
                at,
                format!("this needs others, which need others, more than {MAX_NESTING} deep"),
            )
            .help("evaluating something at compile time may need other values, which need others, to a fixed height, so that compiling ends; a chain that never ends is the usual cause (ADR 0141)")
            .unchained(),
        );
    }

    /// The note for a level of a chain: ``in `max(bool)`, called at
    /// main.ers:12:18``.
    pub fn call_note(&self, name: &str, at: Span) -> String {
        let file = &self.hir.files[at.file.index()];
        let (line, column) = file.line_column(at.lo);
        format!("in `{name}`, called at {}:{line}:{column}", file.name)
    }

    /// Says that the diagnostics pushed since `before` that are located in
    /// the code of the generic function instance `id` is, or is part of, were
    /// found in that instance (ADR 0126). A diagnostic of another instance,
    /// already tagged, is left alone.
    ///
    /// Code that computes the type of a `comptime` parameter is part of its
    /// signature, which is found in it instead (ADR 0136).
    pub fn annotate(&mut self, before: usize, id: InstanceId) {
        if self.diags.len() == before {
            return;
        }
        let Some(node) = self.chain_node(id) else {
            return;
        };
        self.annotate_node(before, node, self.generic_function(id));
    }

    /// [`Queries::annotate`] for `node`, a node of the function `generic`.
    pub(super) fn annotate_node(&mut self, before: usize, node: Node, generic: FnId) {
        if self.diags.len() == before {
            return;
        }
        let symbol = self.node_symbol(node);
        let span = self.hir.fn_(generic).span;
        self.diags.tag(before, span, &symbol);
    }
}
