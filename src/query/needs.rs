//! What each result of the queries needs (ADR 0141, "Evaluations, and what
//! they need"): the graph of results that ask for each other, and the height
//! of each evaluation in it.
//!
//! A result is a node: an [`Item`], or a result that the queries remember
//! without one (a signature, whether an enum's values are sound, the MIR type
//! of a struct, ...). Whatever is being computed is at the top of a stack of
//! nodes, and a result that is asked for, found or computed, is an edge from
//! that node to it. A node that is no evaluation weighs 0 and one that is
//! weighs 1, so that a result that needs another through a layout or a body
//! counts what the evaluations behind it count.
//!
//! The heights are computed from the whole graph, not while it is built, and
//! without recursion on the compiler's stack: the chains it holds may be as
//! long as the program makes them.

use std::collections::{HashMap, HashSet};

use super::{Item, SignatureId};
use crate::hir::{EnumId, FnId, PeripheralId, PeripheralTypeId, StaticId, StructId};

/// A result that can be asked for: a node of the graph of needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Need {
    Item(Item),
    /// What computes the type of a `comptime` parameter (ADR 0136).
    Signature(SignatureId),
    /// Whether the values of an enum are all there and differ (`enum_ok`).
    EnumOk(EnumId),
    /// The alignment of a static and of a function (`static_align`,
    /// `fn_align`).
    StaticAlign(StaticId),
    FnAlign(FnId),
    /// The MIR type of a struct, of an enum with payloads, of a peripheral
    /// type, and the MIR view of a peripheral and of a static.
    MirStruct(StructId),
    MirEnum(EnumId),
    MirPeripheralType(PeripheralTypeId),
    MirPeripheral(PeripheralId),
    MirStatic(StaticId),
    /// The walk that finds which peripheral types have an explained failure
    /// (`peripheral_explained`).
    PeripheralsExplained,
}

impl Need {
    /// Whether the result is an evaluation (ADR 0141): the computation of a
    /// value at compile time, or of the members of a made type. The others
    /// only ask for results and count what those count.
    fn is_evaluation(self) -> bool {
        match self {
            Need::Item(item) => matches!(
                item,
                Item::Const(_)
                    | Item::Static(_)
                    | Item::Comptime(..)
                    | Item::Value(_)
                    | Item::Discriminant(..)
                    | Item::Copy(_)
                    | Item::Members(_)
                    | Item::BitDefault(..)
                    | Item::Block(_)
            ),
            _ => false,
        }
    }
}

/// The graph of needs, and the stack of what is being computed.
#[derive(Default)]
pub(super) struct Needs {
    /// The index of each node that is in the graph.
    index: HashMap<Need, u32>,
    nodes: Vec<Need>,
    /// What each node needs, without repeats.
    needed: Vec<Vec<u32>>,
    edges: HashSet<(u32, u32)>,
    /// The nodes being computed, outermost first: the one that asks is the
    /// last.
    stack: Vec<u32>,
}

impl Needs {
    fn node(&mut self, need: Need) -> u32 {
        if let Some(&index) = self.index.get(&need) {
            return index;
        }
        let index = self.nodes.len() as u32;
        self.index.insert(need, index);
        self.nodes.push(need);
        self.needed.push(Vec::new());
        index
    }

    /// Records that what is being computed needs `need`, which is computed now
    /// or was before. Nothing is recorded outside a computation, and a result
    /// that asks for itself needs no more than it does.
    pub(super) fn need(&mut self, need: Need) {
        let Some(&from) = self.stack.last() else {
            return;
        };
        let to = self.node(need);
        if from != to && self.edges.insert((from, to)) {
            self.needed[from as usize].push(to);
        }
    }

    /// Begins the computation of `need`: what is asked for until `leave` is
    /// what it needs. It is a node of the graph from here on.
    pub(super) fn enter(&mut self, need: Need) {
        let index = self.node(need);
        self.stack.push(index);
    }

    /// Ends the computation of `need`, the innermost.
    pub(super) fn leave(&mut self, need: Need) {
        let left = self.stack.pop();
        debug_assert_eq!(
            left.map(|index| self.nodes[index as usize]),
            Some(need),
            "computations end in the reverse order they began"
        );
    }

    /// Every node of the graph.
    #[allow(dead_code, reason = "read by the tests, and by the limit on nesting")]
    pub(super) fn nodes(&self) -> &[Need] {
        &self.nodes
    }

    /// The height (ADR 0141, "Height") of each node, in the order of `nodes`.
    ///
    /// Nodes that need each other, directly or not, form a group, found with
    /// Tarjan's algorithm; the groups come out each after those that its nodes
    /// need, so the height of a group is known when it comes out: the number of
    /// evaluations in it, plus the greatest height among the groups it needs.
    #[allow(dead_code, reason = "read by the tests, and by the limit on nesting")]
    pub(super) fn heights(&self) -> Vec<u32> {
        const NONE: u32 = u32::MAX;
        let count = self.nodes.len();
        // The order each node was reached in, and the lowest order that it
        // reaches.
        let mut order = vec![NONE; count];
        let mut low = vec![0; count];
        let mut on_stack = vec![false; count];
        let mut group = vec![NONE; count];
        let mut height: Vec<u32> = Vec::new();
        let mut next = 0;
        let mut open: Vec<usize> = Vec::new();
        for root in 0..count {
            if order[root] != NONE {
                continue;
            }
            // The calls that recursion would be, each with the next of its
            // node's edges to look at.
            let mut calls = vec![(root, 0)];
            order[root] = next;
            low[root] = next;
            next += 1;
            open.push(root);
            on_stack[root] = true;
            while let Some(&(node, edge)) = calls.last() {
                if let Some(&to) = self.needed[node].get(edge) {
                    let to = to as usize;
                    if let Some(call) = calls.last_mut() {
                        call.1 += 1;
                    }
                    if order[to] == NONE {
                        order[to] = next;
                        low[to] = next;
                        next += 1;
                        open.push(to);
                        on_stack[to] = true;
                        calls.push((to, 0));
                    } else if on_stack[to] {
                        low[node] = low[node].min(order[to]);
                    }
                    continue;
                }
                calls.pop();
                if let Some(&(parent, _)) = calls.last() {
                    low[parent] = low[parent].min(low[node]);
                }
                if low[node] != order[node] {
                    continue;
                }
                // `node` is where its group was first reached: the group is
                // what was reached since and is still open.
                let id = height.len() as u32;
                let mut members = Vec::new();
                while let Some(member) = open.pop() {
                    on_stack[member] = false;
                    group[member] = id;
                    members.push(member);
                    if member == node {
                        break;
                    }
                }
                let evaluations = members
                    .iter()
                    .filter(|&&member| self.nodes[member].is_evaluation())
                    .count() as u32;
                let below = (members.iter())
                    .flat_map(|&member| &self.needed[member])
                    .map(|&to| group[to as usize])
                    .filter(|&other| other != id)
                    .map(|other| height[other as usize])
                    .max()
                    .unwrap_or(0);
                height.push(evaluations + below);
            }
        }
        group.into_iter().map(|id| height[id as usize]).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::ConstId;
    use crate::query::InstanceId;

    /// An evaluation, numbered.
    fn eval(index: u32) -> Need {
        Need::Item(Item::Const(ConstId(index)))
    }

    /// A result that is no evaluation, numbered: the check of a body.
    fn plain(index: u32) -> Need {
        Need::Item(Item::Check(InstanceId(index)))
    }

    /// The graph that has an edge from the first of each pair to the second.
    fn graph(edges: &[(Need, Need)]) -> Needs {
        let mut needs = Needs::default();
        for &(from, to) in edges {
            needs.enter(from);
            needs.need(to);
            needs.leave(from);
        }
        needs
    }

    fn height(needs: &Needs, need: Need) -> u32 {
        let found = needs.nodes().iter().position(|&node| node == need);
        needs.heights()[found.expect("the node is in the graph")]
    }

    /// Each evaluation needing the next is as high as the chain is long, the
    /// last one counting 1.
    #[test]
    fn a_chain_is_as_high_as_it_is_long() {
        let needs = graph(&[
            (eval(1), eval(2)),
            (eval(2), eval(3)),
            (eval(3), eval(4)),
            (eval(4), eval(5)),
        ]);
        let heights: Vec<u32> = (1..=5).map(|index| height(&needs, eval(index))).collect();
        assert_eq!(heights, [5, 4, 3, 2, 1]);
    }

    /// Two paths to one evaluation count it once, and the height is that of
    /// the longer path.
    #[test]
    fn a_diamond_counts_the_longer_path() {
        let needs = graph(&[
            (eval(1), eval(2)),
            (eval(1), eval(3)),
            (eval(3), eval(4)),
            (eval(2), eval(5)),
            (eval(4), eval(5)),
        ]);
        // 1, 3, 4, 5 and not 1, 2, 5, and 5 once.
        assert_eq!(height(&needs, eval(1)), 4);
        assert_eq!(height(&needs, eval(2)), 2);
        assert_eq!(height(&needs, eval(5)), 1);
    }

    /// A group of two in the middle of a chain counts both of its
    /// evaluations, and whatever it needs below, once.
    #[test]
    fn a_cycle_of_two_in_a_chain_counts_both() {
        let needs = graph(&[
            (eval(1), eval(2)),
            (eval(2), eval(3)),
            (eval(3), eval(2)),
            (eval(3), eval(4)),
            (eval(4), eval(5)),
        ]);
        assert_eq!(height(&needs, eval(5)), 1);
        assert_eq!(height(&needs, eval(4)), 2);
        // 2 and 3 are one group: 2 evaluations plus 2 below.
        assert_eq!(height(&needs, eval(3)), 4);
        assert_eq!(height(&needs, eval(2)), 4);
        assert_eq!(height(&needs, eval(1)), 5);
    }

    /// A group needed from two groups is looked at once and gives each the
    /// same height to add to.
    #[test]
    fn a_group_needed_by_two_groups_is_counted_for_each() {
        let needs = graph(&[
            (eval(1), eval(2)),
            (eval(2), eval(1)),
            (eval(1), eval(5)),
            (eval(3), eval(4)),
            (eval(4), eval(3)),
            (eval(3), eval(6)),
            (eval(6), eval(5)),
            (eval(5), eval(7)),
            (eval(7), eval(5)),
            (eval(5), eval(8)),
        ]);
        // The group of 5 and 7 holds 2 evaluations over 8, which is 1.
        assert_eq!(height(&needs, eval(5)), 3);
        assert_eq!(height(&needs, eval(1)), 2 + 3);
        assert_eq!(height(&needs, eval(3)), 2 + 1 + 3);
    }

    /// The same need recorded twice is one edge, and a result that asks for
    /// itself adds none.
    #[test]
    fn an_edge_recorded_twice_is_one() {
        let needs = graph(&[
            (eval(1), eval(2)),
            (eval(1), eval(2)),
            (eval(1), eval(1)),
            (eval(1), eval(2)),
        ]);
        assert_eq!(needs.needed[needs.index[&eval(1)] as usize].len(), 1);
        assert!(needs.needed[needs.index[&eval(2)] as usize].is_empty());
        assert_eq!(height(&needs, eval(1)), 2);
    }

    /// What is asked for outside any computation is no part of the graph.
    #[test]
    fn a_need_outside_a_computation_is_not_recorded() {
        let mut needs = Needs::default();
        needs.need(eval(1));
        assert!(needs.nodes().is_empty());
    }

    /// A result that is no evaluation weighs 0: two evaluations with any
    /// number of those between them are 2 high, and 1 between them or none is
    /// the same.
    #[test]
    fn a_result_that_is_no_evaluation_weighs_nothing() {
        let needs = graph(&[
            (eval(1), plain(1)),
            (plain(1), plain(2)),
            (plain(2), plain(3)),
            (plain(3), eval(2)),
        ]);
        assert_eq!(height(&needs, eval(2)), 1);
        assert_eq!(height(&needs, eval(1)), 2);
        assert_eq!(height(&needs, plain(1)), 1);
        // A group of results that are no evaluations weighs 0 as well, and a
        // group of evaluations through them counts its evaluations only.
        let needs = graph(&[
            (eval(1), plain(1)),
            (plain(1), eval(2)),
            (eval(2), plain(2)),
            (plain(2), eval(1)),
        ]);
        assert_eq!(height(&needs, eval(1)), 2);
    }

    /// A chain a hundred thousand long is no recursion: the heights are the
    /// same as for a short one.
    #[test]
    fn a_very_long_chain_is_no_recursion() {
        let mut needs = Needs::default();
        for index in 0..100_000 {
            needs.enter(eval(index));
            needs.need(eval(index + 1));
            needs.leave(eval(index));
        }
        assert_eq!(height(&needs, eval(0)), 100_001);
    }
}
