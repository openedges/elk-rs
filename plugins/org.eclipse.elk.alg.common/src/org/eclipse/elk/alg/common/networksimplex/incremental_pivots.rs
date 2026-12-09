//! Pivots of the network simplex that update only what a pivot changes.
//!
//! After each pivot, `NetworkSimplex.exchange` in ELK Java numbers the whole
//! spanning tree again and computes every cut value again. `leaveEdge` scans the
//! tree edges from the start, and `enterEdge` scans every edge. A pivot thus costs
//! O(nodes + edges). Graphs with many long edges need many pivots
//! (openedges/elk-rs#6).
//!
//! [`IncrementalPivots`] makes the same pivots as Java: the same leaving edge and
//! the same entering edge, so the result is the same layers. It keeps the
//! bookkeeping up to date the way Graphviz `ns.c` does:
//!
//! - Cut values change only on the fundamental cycle of the entering edge
//!   (Graphviz `treeupdate`).
//! - Postorder numbers change only in the subtree of the top node of that cycle
//!   (Graphviz `dfs_range`). Only the nodes on the cycle are traversed again. A
//!   subtree off the cycle keeps its nodes and their order, so its numbers move by
//!   the same amount, or stay.
//! - The leaving edge is the first tree edge with a negative cut value in the
//!   insertion order of Java's `LinkedHashSet`. The tree edges with a negative cut
//!   value are kept in an ordered set, keyed by that order.
//! - The entering edge is searched among the edges of the smaller of the two
//!   components.
//! - Java moves the component that is not the head. Only the smaller component is
//!   moved here. When that is the head, it moves the opposite way, and the shift
//!   of all nodes that makes up the difference is added at the end.
//!
//! This is used only when every cut value is an exact integer and the tree spans
//! every node. Otherwise the solvers keep the Java computation.

use std::collections::BTreeSet;

use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

/// A cut value below this is negative, as in Java.
pub(super) const FUZZY_ST_ZERO: f64 = -1e-10;

const NO_EDGE: usize = usize::MAX;

/// The edges incident to a node: incoming edges, then outgoing edges.
pub(super) trait Incidence {
    fn edges_of(&self, node: usize) -> &[usize];
}

impl Incidence for [Vec<usize>] {
    fn edges_of(&self, node: usize) -> &[usize] {
        &self[node]
    }
}

/// Incident edges stored as one array with an offset for each node.
pub(super) struct Csr<'a> {
    pub offsets: &'a [usize],
    pub edges: &'a [usize],
}

impl Incidence for Csr<'_> {
    fn edges_of(&self, node: usize) -> &[usize] {
        &self.edges[self.offsets[node]..self.offsets[node + 1]]
    }
}

/// The data of a solver that the pivots read and change.
pub(super) struct TreeData<'a> {
    pub e_src_id: &'a [usize],
    pub e_tgt_id: &'a [usize],
    pub e_delta: &'a [i32],
    pub e_tree: &'a mut [bool],
    /// Tree edges of each node as `(opposite node, edge)`, in incidence order.
    pub tree_edges: &'a mut [Vec<(usize, usize)>],
    /// Tree edges in the insertion order of Java's `treeEdges`.
    pub tree_edge_ids: &'a mut Vec<usize>,
    pub po_id: &'a mut [i32],
    pub lowest_po_id: &'a mut [i32],
    pub cutvalue: &'a mut [f64],
    pub n_layer: &'a mut [i32],
}

impl TreeData<'_> {
    /// Returns `(low, high, is_head)` for a tree edge: the postorder numbers of the
    /// subtree below the edge, and whether that subtree is the head component.
    /// A node is in the head component if
    /// `(low..=high).contains(&po) == is_head`.
    #[inline(always)]
    pub(super) fn head_interval(&self, edge: usize) -> (i32, i32, bool) {
        let source = self.e_src_id[edge];
        let target = self.e_tgt_id[edge];
        let po_source = self.po_id[source];
        let po_target = self.po_id[target];
        if po_source >= po_target {
            (self.lowest_po_id[target], po_target, true)
        } else {
            (self.lowest_po_id[source], po_source, false)
        }
    }

    /// `target.layer - source.layer - edge.delta` with Java `int` arithmetic.
    #[inline(always)]
    fn slack(&self, edge: usize) -> i32 {
        self.n_layer[self.e_tgt_id[edge]]
            .wrapping_sub(self.n_layer[self.e_src_id[edge]])
            .wrapping_sub(self.e_delta[edge])
    }
}

/// Replaces the tree edge `leave` with `enter` in the tree adjacency of their end
/// nodes. The adjacency keeps the incidence order: incoming edges, then outgoing
/// edges, each by edge number. The postorder traversal follows this order.
pub(super) fn swap_tree_edge(
    tree_edges: &mut [Vec<(usize, usize)>],
    e_src_id: &[usize],
    e_tgt_id: &[usize],
    leave: usize,
    enter: usize,
) {
    for node in [e_src_id[leave], e_tgt_id[leave]] {
        tree_edges[node].retain(|&(_, edge)| edge != leave);
    }
    let source = e_src_id[enter];
    let target = e_tgt_id[enter];
    for (node, opposite) in [(source, target), (target, source)] {
        let key = (source == node, enter);
        let at =
            tree_edges[node].partition_point(|&(_, edge)| (e_src_id[edge] == node, edge) < key);
        tree_edges[node].insert(at, (opposite, enter));
    }
}

/// Pivot state that the Java algorithm does not keep. See the module documentation.
pub(super) struct IncrementalPivots {
    /// Tree edge from each node to its parent, `NO_EDGE` for the root (node 0).
    parent_edge: Vec<usize>,
    /// Node of each postorder number `1..=nodes`.
    po_node: Vec<usize>,
    /// Position of each tree edge in the insertion order of Java's `treeEdges`.
    position: Vec<usize>,
    /// Edge at each position. A position whose edge has left the tree is stale.
    position_edge: Vec<usize>,
    /// Positions of the tree edges with a negative cut value.
    negative: BTreeSet<usize>,
    /// `cycle_mark[node] == pivot` for the nodes on the cycle of the current pivot.
    cycle_mark: Vec<u32>,
    pivot: u32,
    /// Added to every layer at the end.
    layer_offset: i32,
    stack: Vec<(usize, usize, usize, i32)>,
    /// Subtrees off the cycle whose numbers move: `(old first, new first, size)`.
    moves: Vec<(i32, i32, i32)>,
    /// Nodes on the cycle with their new numbers.
    numbered: Vec<(usize, i32)>,
    moved_nodes: Vec<usize>,
}

impl IncrementalPivots {
    /// Makes pivots until no tree edge has a negative cut value, or until
    /// `iteration_limit` pivots, as the loop in Java `NetworkSimplex.execute`.
    /// The tree must span every node, and every cut value must be an exact integer.
    pub(super) fn run(
        tree: &mut TreeData,
        incidence: &(impl Incidence + ?Sized),
        iteration_limit: i32,
    ) {
        // An optimal tree needs no pivot and none of the state below.
        if iteration_limit <= 0
            || !tree
                .tree_edge_ids
                .iter()
                .any(|&edge| tree.cutvalue[edge] < FUZZY_ST_ZERO)
        {
            return;
        }
        let mut pivots = Self::new(tree);
        let mut iteration = 0;
        while let Some(leave) = pivots.leave_edge() {
            if iteration >= iteration_limit {
                break;
            }
            let Some(enter) = pivots.enter_edge(tree, incidence, leave) else {
                if ElkTrace::global().network_simplex {
                    eprintln!(
                        "[network-simplex] break: missing entering edge at iter={iteration} leave_edge_id={leave}"
                    );
                }
                break;
            };
            pivots.exchange(tree, leave, enter);
            iteration += 1;
        }
        pivots.finish(tree);
    }

    pub(super) fn new(tree: &mut TreeData) -> Self {
        let nodes = tree.po_id.len();
        let mut pivots = IncrementalPivots {
            parent_edge: vec![NO_EDGE; nodes],
            po_node: vec![0; nodes + 1],
            position: vec![0; tree.e_tree.len()],
            position_edge: Vec::with_capacity(tree.tree_edge_ids.len() * 2),
            negative: BTreeSet::new(),
            cycle_mark: vec![0; nodes],
            pivot: 0,
            layer_offset: 0,
            stack: Vec::new(),
            moves: Vec::new(),
            numbered: Vec::new(),
            moved_nodes: Vec::new(),
        };
        // The same traversal as the solver's, which also records the parent edges.
        let end = pivots.number(tree, 0, NO_EDGE, 1);
        debug_assert_eq!(end as usize, nodes + 1, "the tree spans every node");
        for &edge in tree.tree_edge_ids.iter() {
            let position = pivots.position_edge.len();
            pivots.position[edge] = position;
            pivots.position_edge.push(edge);
            if tree.cutvalue[edge] < FUZZY_ST_ZERO {
                pivots.negative.insert(position);
            }
        }
        pivots
    }

    /// Java `leaveEdge`: the first tree edge with a negative cut value.
    pub(super) fn leave_edge(&self) -> Option<usize> {
        self.negative
            .first()
            .map(|&position| self.position_edge[position])
    }

    /// Java `enterEdge`: of the edges from the head component to the other one,
    /// the one with the least slack, and of those the first in edge order.
    pub(super) fn enter_edge(
        &self,
        tree: &TreeData,
        incidence: &(impl Incidence + ?Sized),
        leave: usize,
    ) -> Option<usize> {
        let (low, high, is_head) = tree.head_interval(leave);
        let in_head = |node: usize| (low..=high).contains(&tree.po_id[node]) == is_head;
        let mut best = None;
        let mut best_slack = i32::MAX;
        // Every edge between the components has exactly one end node in the
        // smaller one.
        for (first, last) in self.smaller_component(tree, low, high).0 {
            for po in first..=last {
                for &edge in incidence.edges_of(self.po_node[po as usize]) {
                    if in_head(tree.e_src_id[edge]) && !in_head(tree.e_tgt_id[edge]) {
                        let slack = tree.slack(edge);
                        // Java keeps the first edge of the least slack, and an
                        // edge of slack `Integer.MAX_VALUE` never.
                        if slack < best_slack
                            || (slack == best_slack && best.is_some_and(|best| edge < best))
                        {
                            best_slack = slack;
                            best = Some(edge);
                        }
                    }
                }
            }
        }
        best
    }

    /// Java `exchange`: makes `enter` a tree edge in place of `leave`.
    pub(super) fn exchange(&mut self, tree: &mut TreeData, leave: usize, enter: usize) {
        debug_assert!(tree.e_tree[leave] && !tree.e_tree[enter]);
        self.pivot += 1;
        let cut = tree.cutvalue[leave];
        let enter_source = tree.e_src_id[enter];
        let enter_target = tree.e_tgt_id[enter];
        let po_enter_source = tree.po_id[enter_source];
        let po_enter_target = tree.po_id[enter_target];

        // The cut values of the other tree edges on the cycle of `enter` change by
        // the cut value of `leave`. Walk up from both end nodes of `enter` to the
        // top node of the cycle, the first node whose subtree has both.
        let mut top = [enter_source; 2];
        for (index, (start, other)) in [
            (enter_source, po_enter_target),
            (enter_target, po_enter_source),
        ]
        .into_iter()
        .enumerate()
        {
            let mut node = start;
            loop {
                self.cycle_mark[node] = self.pivot;
                if (tree.lowest_po_id[node]..=tree.po_id[node]).contains(&other) {
                    break;
                }
                let edge = self.parent_edge[node];
                if edge != leave {
                    // The target of `enter` is in the head component of `edge`:
                    // the cut value grows by the cut value of `leave`.
                    let (low, high, is_head) = tree.head_interval(edge);
                    let value = if (low..=high).contains(&po_enter_target) == is_head {
                        tree.cutvalue[edge] + cut
                    } else {
                        tree.cutvalue[edge] - cut
                    };
                    self.set_cutvalue(tree, edge, value);
                }
                node = if tree.e_src_id[edge] == node {
                    tree.e_tgt_id[edge]
                } else {
                    tree.e_src_id[edge]
                };
            }
            top[index] = node;
        }
        debug_assert_eq!(top[0], top[1], "both walks end at the top of the cycle");
        let top = top[0];

        // Java removes `leave` from `treeEdges` and adds `enter` at the end.
        self.negative.remove(&self.position[leave]);
        tree.e_tree[leave] = false;
        tree.e_tree[enter] = true;
        let position = self.position_edge.len();
        self.position[enter] = position;
        self.position_edge.push(enter);
        tree.cutvalue[enter] = -cut;
        if -cut < FUZZY_ST_ZERO {
            self.negative.insert(position);
        }
        swap_tree_edge(tree.tree_edges, tree.e_src_id, tree.e_tgt_id, leave, enter);

        // Java adds `delta` to the layer of every node outside the head component.
        // The postorder numbers are still those of the old tree here.
        let (low, high, is_head) = tree.head_interval(leave);
        let mut delta = tree.slack(enter);
        if (low..=high).contains(&po_enter_target) != is_head {
            delta = delta.wrapping_neg();
        }
        let (ranges, smaller_is_subtree) = self.smaller_component(tree, low, high);
        let smaller_is_head = smaller_is_subtree == is_head;
        let shift = if smaller_is_head {
            self.layer_offset = self.layer_offset.wrapping_add(delta);
            delta.wrapping_neg()
        } else {
            delta
        };
        for (first, last) in ranges {
            for po in first..=last {
                let layer = &mut tree.n_layer[self.po_node[po as usize]];
                *layer = layer.wrapping_add(shift);
            }
        }

        // The subtree of the top node has the same nodes in the new tree, so it
        // takes the same postorder numbers.
        let first = tree.lowest_po_id[top];
        let _end = self.number(tree, top, self.parent_edge[top], first);
        debug_assert_eq!(_end, tree.po_id[top] + 1);
    }

    /// Adds the layer offset and puts the tree edges back in Java's order.
    pub(super) fn finish(self, tree: &mut TreeData) {
        if self.layer_offset != 0 {
            for layer in tree.n_layer.iter_mut() {
                *layer = layer.wrapping_add(self.layer_offset);
            }
        }
        tree.tree_edge_ids.clear();
        for (position, &edge) in self.position_edge.iter().enumerate() {
            if tree.e_tree[edge] && self.position[edge] == position {
                tree.tree_edge_ids.push(edge);
            }
        }
    }

    /// The layer of `node` as Java has it.
    #[cfg(test)]
    pub(super) fn java_layer(&self, tree: &TreeData, node: usize) -> i32 {
        tree.n_layer[node].wrapping_add(self.layer_offset)
    }

    /// The tree edges in Java's order.
    #[cfg(test)]
    pub(super) fn java_tree_edge_order(&self, tree: &TreeData) -> Vec<usize> {
        self.position_edge
            .iter()
            .enumerate()
            .filter(|&(position, &edge)| tree.e_tree[edge] && self.position[edge] == position)
            .map(|(_, &edge)| edge)
            .collect()
    }

    fn set_cutvalue(&mut self, tree: &mut TreeData, edge: usize, value: f64) {
        let was_negative = tree.cutvalue[edge] < FUZZY_ST_ZERO;
        let is_negative = value < FUZZY_ST_ZERO;
        tree.cutvalue[edge] = value;
        if was_negative != is_negative {
            if is_negative {
                self.negative.insert(self.position[edge]);
            } else {
                self.negative.remove(&self.position[edge]);
            }
        }
    }

    /// The postorder ranges of the smaller of the subtree `low..=high` and the rest
    /// of the tree, and whether that is the subtree. An empty range has
    /// `first > last`.
    fn smaller_component(&self, tree: &TreeData, low: i32, high: i32) -> ([(i32, i32); 2], bool) {
        let nodes = tree.po_id.len() as i64;
        let subtree = i64::from(high) - i64::from(low) + 1;
        if subtree * 2 <= nodes {
            ([(low, high), (1, 0)], true)
        } else {
            ([(1, low - 1), (high + 1, nodes as i32)], false)
        }
    }

    /// Numbers the subtree of `start` in postorder from `first`, as the solver's
    /// postorder traversal, and returns the next number.
    ///
    /// During a pivot, only the nodes on the cycle are traversed. A child off the
    /// cycle has the same subtree as before, so the numbers of the subtree move
    /// by the same amount. They are moved after the traversal, because the
    /// traversal reads `po_node` at the old numbers. Before the first pivot every
    /// node counts as on the cycle.
    fn number(
        &mut self,
        tree: &mut TreeData,
        start: usize,
        start_parent: usize,
        first: i32,
    ) -> i32 {
        let mut next = first;
        let mut stack = std::mem::take(&mut self.stack);
        stack.clear();
        self.moves.clear();
        self.numbered.clear();
        stack.push((start, start_parent, 0, i32::MAX));
        while let Some(frame) = stack.last_mut() {
            let node = frame.0;
            let parent = frame.1;
            let adjacent = &tree.tree_edges[node];
            let mut child = None;
            while frame.2 < adjacent.len() {
                let (opposite, edge) = adjacent[frame.2];
                frame.2 += 1;
                if edge == parent {
                    continue;
                }
                if self.cycle_mark[opposite] != self.pivot {
                    debug_assert_eq!(self.parent_edge[opposite], edge);
                    let old_first = tree.lowest_po_id[opposite];
                    let size = tree.po_id[opposite] - old_first + 1;
                    if old_first != next {
                        self.moves.push((old_first, next, size));
                    }
                    frame.3 = frame.3.min(next);
                    next += size;
                    continue;
                }
                child = Some((opposite, edge));
                break;
            }
            if let Some((opposite, edge)) = child {
                stack.push((opposite, edge, 0, i32::MAX));
                continue;
            }
            let (node, parent, _, lowest) = stack.pop().expect("frame");
            let lowest = lowest.min(next);
            tree.po_id[node] = next;
            tree.lowest_po_id[node] = lowest;
            self.parent_edge[node] = parent;
            self.numbered.push((node, next));
            next += 1;
            if let Some(up) = stack.last_mut() {
                up.3 = up.3.min(lowest);
            }
        }
        self.stack = stack;

        // Read the moved nodes at their old numbers before writing any new number.
        self.moved_nodes.clear();
        for &(old_first, _, size) in &self.moves {
            let old_first = old_first as usize;
            self.moved_nodes
                .extend_from_slice(&self.po_node[old_first..old_first + size as usize]);
        }
        let mut moved = self.moved_nodes.iter();
        for &(old_first, new_first, size) in &self.moves {
            let shift = new_first - old_first;
            for po in new_first..new_first + size {
                let node = *moved.next().expect("moved node");
                tree.po_id[node] += shift;
                tree.lowest_po_id[node] += shift;
                self.po_node[po as usize] = node;
            }
        }
        for &(node, po) in &self.numbered {
            self.po_node[po as usize] = node;
        }
        next
    }
}
