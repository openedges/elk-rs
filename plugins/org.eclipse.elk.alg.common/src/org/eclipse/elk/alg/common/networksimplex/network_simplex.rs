use std::collections::VecDeque;
use std::sync::Arc;

use rustc_hash::FxHashSet;

use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;
use org_eclipse_elk_core::org::eclipse::elk::core::util::pair::Pair;
use org_eclipse_elk_core::org::eclipse::elk::core::util::progress_monitor::BasicProgressMonitor;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;

use super::incremental_pivots::{swap_tree_edge, IncrementalPivots, TreeData, FUZZY_ST_ZERO};
use super::n_edge::NEdgeRef;
use super::n_graph::NGraph;
use super::n_node::NNodeRef;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;

const REMOVE_SUBTREES_THRESH: usize = 40;

pub struct NetworkSimplex<'a> {
    graph: &'a mut NGraph,
    previous_layering_node_counts: Option<Vec<i32>>,
    balance: bool,
    iteration_limit: i32,
    edges: Vec<NEdgeRef>,
    tree_edge_ids: Vec<usize>,
    sources: Vec<NNodeRef>,
    edge_visited: Vec<bool>,
    post_order: i32,
    po_id: Vec<i32>,
    lowest_po_id: Vec<i32>,
    cutvalue: Vec<f64>,
    // Integral cut sums admit exact pivot updates without floating-point
    // reassociation. After the feasible tree, also false if the tree does not
    // span every node: the pivots then follow the Java computation.
    integral_cutvalues: bool,
    subtree_nodes_stack: Option<VecDeque<Pair<NNodeRef, NEdgeRef>>>,
    // Cached edge properties (indexed by edge internal_id, constant after initialize)
    e_src: Vec<NNodeRef>,
    e_tgt: Vec<NNodeRef>,
    e_src_id: Vec<usize>,
    e_tgt_id: Vec<usize>,
    e_delta: Vec<i32>,
    e_weight: Vec<f64>,
    e_tree: Vec<bool>,
    // Per-node adjacency: connected edge internal_ids (incoming first, then outgoing)
    node_edges: Vec<Vec<usize>>,
    // Tree-only adjacency `(opposite_nid, edge_id)` in the same incoming/outgoing edge order.
    tree_edges: Vec<Vec<(usize, usize)>>,
    // Cached node properties (indexed by node internal_id, synced during algorithm)
    n_layer: Vec<i32>,
    n_tree_node: Vec<bool>,
    // Reusable stack for iterative postorder traversal (nid, parent_eid, adj_cursor, lowest)
    postorder_stack: Vec<(usize, usize, usize, i32)>,
    // Reusable head-component membership buffer for enter_edge
    head_buf: Vec<bool>,
    // Tests compare the shortcuts (incremental pivots, feasible tree rounds) with
    // the Java computation.
    #[cfg(test)]
    java_computation_only: bool,
}

impl<'a> NetworkSimplex<'a> {
    pub fn for_graph(graph: &'a mut NGraph) -> Self {
        NetworkSimplex {
            graph,
            previous_layering_node_counts: None,
            balance: false,
            iteration_limit: i32::MAX,
            edges: Vec::new(),
            tree_edge_ids: Vec::new(),
            sources: Vec::new(),
            edge_visited: Vec::new(),
            post_order: 1,
            po_id: Vec::new(),
            lowest_po_id: Vec::new(),
            cutvalue: Vec::new(),
            integral_cutvalues: false,
            subtree_nodes_stack: None,
            e_src: Vec::new(),
            e_tgt: Vec::new(),
            e_src_id: Vec::new(),
            e_tgt_id: Vec::new(),
            e_delta: Vec::new(),
            e_weight: Vec::new(),
            e_tree: Vec::new(),
            node_edges: Vec::new(),
            tree_edges: Vec::new(),
            n_layer: Vec::new(),
            n_tree_node: Vec::new(),
            postorder_stack: Vec::new(),
            head_buf: Vec::new(),
            #[cfg(test)]
            java_computation_only: false,
        }
    }

    pub fn with_balancing(&mut self, do_balance: bool) -> &mut Self {
        self.balance = do_balance;
        self
    }

    pub fn with_previous_layering(&mut self, counts: Option<&[i32]>) -> &mut Self {
        self.previous_layering_node_counts = counts.map(|slice| slice.to_vec());
        self
    }

    pub fn with_iteration_limit(&mut self, limit: i32) -> &mut Self {
        self.iteration_limit = limit;
        self
    }

    /// Takes no shortcut, for comparison with the Java computation.
    #[cfg(test)]
    pub(super) fn with_java_computation_only(&mut self) -> &mut Self {
        self.java_computation_only = true;
        self
    }

    pub fn execute(&mut self) {
        let mut monitor = BasicProgressMonitor::new();
        self.execute_with_monitor(&mut monitor);
    }

    pub fn execute_with_monitor(&mut self, monitor: &mut dyn IElkProgressMonitor) {
        monitor.begin("Network simplex", 1.0);

        if self.graph.nodes.is_empty() {
            monitor.done();
            return;
        }

        for node in &self.graph.nodes {
            let mut node_guard = node.lock();
            node_guard.layer = 0;
        }

        let remove_subtrees = self.graph.nodes.len() >= REMOVE_SUBTREES_THRESH;
        if remove_subtrees {
            self.remove_subtrees();
        }

        self.initialize();
        self.feasible_tree();

        if self.integral_cutvalues && !self.java_computation() {
            let iteration_limit = self.iteration_limit;
            let (mut tree, incidence) = self.tree_data();
            IncrementalPivots::run(&mut tree, incidence, iteration_limit);
        } else {
            self.java_pivots();
        }

        // Pivots only need the dense layer array. Publish it once before the
        // object-based subtree and balancing passes read node layers.
        for (nid, node) in self.graph.nodes.iter().enumerate() {
            node.lock().layer = self.n_layer[nid];
        }
        if remove_subtrees {
            self.reattach_subtrees();
        }

        if self.balance {
            let filling = self.normalize();
            self.balance_layers(&filling);
        } else {
            self.normalize();
        }

        self.dispose();
        monitor.done();
    }

    /// The pivots of Java `NetworkSimplex.execute`, with Java's computation.
    fn java_pivots(&mut self) {
        let mut leave_opt = self.leave_edge();
        let mut iter = 0;
        while let Some(leave_id) = leave_opt {
            if iter >= self.iteration_limit {
                break;
            }
            if let Some(enter_id) = self.enter_edge(leave_id) {
                self.exchange(leave_id, enter_id);
            } else {
                if ElkTrace::global().network_simplex {
                    eprintln!(
                        "[network-simplex] break: missing entering edge at iter={iter} leave_edge_id={}",
                        leave_id
                    );
                }
                break;
            }
            leave_opt = self.leave_edge();
            iter += 1;
        }
    }

    /// Whether to take no shortcut. Only tests set it.
    #[cfg(test)]
    fn java_computation(&self) -> bool {
        self.java_computation_only
    }

    #[cfg(not(test))]
    #[inline(always)]
    fn java_computation(&self) -> bool {
        false
    }

    fn tree_data(&mut self) -> (TreeData<'_>, &[Vec<usize>]) {
        (
            TreeData {
                e_src_id: &self.e_src_id,
                e_tgt_id: &self.e_tgt_id,
                e_delta: &self.e_delta,
                e_tree: &mut self.e_tree,
                tree_edges: &mut self.tree_edges,
                tree_edge_ids: &mut self.tree_edge_ids,
                po_id: &mut self.po_id,
                lowest_po_id: &mut self.lowest_po_id,
                cutvalue: &mut self.cutvalue,
                n_layer: &mut self.n_layer,
            },
            &self.node_edges,
        )
    }

    fn initialize(&mut self) {
        let num_nodes = self.graph.nodes.len();
        // tree_node sync to underlying NNode deferred — algorithm uses SoA cache only
        self.po_id = vec![0; num_nodes];
        self.lowest_po_id = vec![0; num_nodes];
        self.sources.clear();

        let mut edges = Vec::new();
        for (index, node) in self.graph.nodes.iter().enumerate() {
            let mut node_guard = node.lock();
            node_guard.internal_id = index;
            if node_guard.incoming_edges().is_empty() {
                self.sources.push(node.clone());
            }
            edges.extend(node_guard.outgoing_edges().clone());
        }

        // Build edge property cache (one lock per edge, all properties extracted)
        let num_edges = edges.len();
        self.e_src.clear();
        self.e_tgt.clear();
        self.e_src_id.clear();
        self.e_tgt_id.clear();
        self.e_delta.clear();
        self.e_weight.clear();
        self.e_tree.clear();
        self.e_src.reserve(num_edges);
        self.e_tgt.reserve(num_edges);
        self.e_src_id.resize(num_edges, 0);
        self.e_tgt_id.resize(num_edges, 0);
        self.e_delta.resize(num_edges, 0);
        self.e_weight.resize(num_edges, 0.0);
        self.e_tree.resize(num_edges, false);

        for (index, edge) in edges.iter().enumerate() {
            let mut edge_guard = edge.lock();
            edge_guard.internal_id = index;
            self.e_src.push(edge_guard.source());
            self.e_tgt.push(edge_guard.target());
            self.e_delta[index] = edge_guard.delta;
            self.e_weight[index] = edge_guard.weight;
            self.e_tree[index] = false;
            // source/target internal_ids are already set above
            let src_id = edge_guard.source().lock().internal_id;
            let tgt_id = edge_guard.target().lock().internal_id;
            self.e_src_id[index] = src_id;
            self.e_tgt_id[index] = tgt_id;
        }

        // Every signed cut sum stays exactly representable, including the
        // intermediate sum in a pivot update. Fractional weights retain the
        // original leaf-elimination arithmetic and its rounding/tie behaviour.
        self.integral_cutvalues = self
            .e_weight
            .iter()
            .try_fold(0.0, |sum, weight| {
                let sum = sum + weight.abs();
                (weight.is_finite() && weight.fract() == 0.0 && sum <= (1_u64 << 52) as f64)
                    .then_some(sum)
            })
            .is_some();

        // Build node property cache (layers are all 0 at this point, tree_node all false)
        self.n_layer.clear();
        self.n_layer.resize(num_nodes, 0);
        self.n_tree_node.clear();
        self.n_tree_node.resize(num_nodes, false);

        // Build per-node adjacency list (incoming first, then outgoing — Java parity)
        self.node_edges.clear();
        self.node_edges.resize(num_nodes, Vec::new());
        self.tree_edges = vec![Vec::new(); num_nodes];
        for eid in 0..num_edges {
            self.node_edges[self.e_tgt_id[eid]].push(eid); // incoming to target
        }
        for eid in 0..num_edges {
            self.node_edges[self.e_src_id[eid]].push(eid); // outgoing from source
        }

        if self.cutvalue.len() < num_edges {
            self.cutvalue = vec![0.0; num_edges];
            self.edge_visited = vec![false; num_edges];
        } else {
            self.edge_visited.fill(false);
        }

        self.edges = edges;
        self.tree_edge_ids.clear();
        self.post_order = 1;
    }

    fn dispose(&mut self) {
        self.cutvalue.clear();
        self.edges.clear();
        self.tree_edge_ids.clear();
        self.edge_visited.clear();
        self.e_src.clear();
        self.e_tgt.clear();
        self.e_src_id.clear();
        self.e_tgt_id.clear();
        self.e_delta.clear();
        self.e_weight.clear();
        self.e_tree.clear();
        self.node_edges.clear();
        self.tree_edges.clear();
        self.n_layer.clear();
        self.n_tree_node.clear();
        self.lowest_po_id.clear();
        self.po_id.clear();
        self.sources.clear();
        self.head_buf.clear();
        self.subtree_nodes_stack = None;
    }

    fn feasible_tree(&mut self) {
        self.layering_topological_numbering();
        if self.edges.is_empty() {
            return;
        }

        self.edge_visited.fill(false);
        let num_nodes = self.graph.nodes.len();
        if num_nodes > 0 {
            let mut count = self.tight_tree_dfs(0);
            while count < num_nodes {
                let Some((eid, only_tight)) = self.minimal_slack() else {
                    break;
                };
                let src_layer = self.n_layer[self.e_src_id[eid]];
                let tgt_layer = self.n_layer[self.e_tgt_id[eid]];
                let tgt_tree = self.n_tree_node[self.e_tgt_id[eid]];
                let mut slack = tgt_layer - src_layer - self.e_delta[eid];
                if tgt_tree {
                    slack = -slack;
                }
                for (i, layer) in self.n_layer.iter_mut().enumerate() {
                    if self.n_tree_node[i] {
                        *layer += slack;
                    }
                }
                if only_tight && !self.java_computation() {
                    // A round starts with no tight edge between the tree and the
                    // other nodes. With a positive least slack, the shift makes only
                    // the edges of that slack in the same direction tight. If that is
                    // `eid` alone, the walk from node 0 adds `eid` and then the nodes
                    // it reaches, and nothing else: walk from there only.
                    self.edge_visited[eid] = true;
                    self.e_tree[eid] = true;
                    self.tree_edge_ids.push(eid);
                    let opp_id = if tgt_tree {
                        self.e_src_id[eid]
                    } else {
                        self.e_tgt_id[eid]
                    };
                    count += self.tight_tree_dfs(opp_id);
                } else {
                    self.edge_visited.fill(false);
                    count = self.tight_tree_dfs(0);
                }
            }
        }

        for (nid, edges) in self.node_edges.iter().enumerate() {
            self.tree_edges[nid].extend(edges.iter().copied().filter(|&eid| self.e_tree[eid]).map(
                |eid| {
                    let opp = if self.e_src_id[eid] == nid {
                        self.e_tgt_id[eid]
                    } else {
                        self.e_src_id[eid]
                    };
                    (opp, eid)
                },
            ));
        }
        if !self.graph.nodes.is_empty() {
            self.postorder_traversal(0);
            self.cutvalues();
        }
    }

    fn layering_topological_numbering(&mut self) {
        let num_nodes = self.graph.nodes.len();
        let mut incident = vec![0usize; num_nodes];
        // Count incoming edges using cached edge data — zero locks
        for eid in 0..self.edges.len() {
            incident[self.e_tgt_id[eid]] += 1;
        }

        let mut roots: VecDeque<usize> = VecDeque::new();
        for (nid, &inc) in incident.iter().enumerate().take(num_nodes) {
            if inc == 0 {
                roots.push_back(nid);
            }
        }

        while let Some(nid) = roots.pop_front() {
            let node_layer = self.n_layer[nid];
            // Iterate outgoing edges from cached adjacency — zero locks
            let num_adj = self.node_edges[nid].len();
            for i in 0..num_adj {
                let eid = self.node_edges[nid][i];
                if self.e_src_id[eid] != nid {
                    continue; // skip incoming edges
                }
                let tgt_id = self.e_tgt_id[eid];
                let new_layer = self.n_layer[tgt_id].max(node_layer + self.e_delta[eid]);
                self.n_layer[tgt_id] = new_layer;
                if incident[tgt_id] > 0 {
                    incident[tgt_id] -= 1;
                }
                if incident[tgt_id] == 0 {
                    roots.push_back(tgt_id);
                }
            }
        }
    }

    fn minimal_span(&self, node: &NNodeRef) -> Pair<i32, i32> {
        let mut min_span_out = i32::MAX;
        let mut min_span_in = i32::MAX;

        // Must release node lock before calling edge_target_layer/edge_source_layer,
        // because those functions lock edge→target/source which may be `node` itself
        // (incoming edges: target == node; outgoing edges: source == node).
        // parking_lot::Mutex is non-reentrant → deadlock if re-locked.
        let edges = {
            let node_guard = node.lock();
            node_guard.connected_edges()
        };

        for edge in &edges {
            let span = edge_target_layer(edge) - edge_source_layer(edge);
            let target_is_node = edge_target_is(edge, node);
            if target_is_node && span < min_span_in {
                min_span_in = span;
            } else if span < min_span_out {
                min_span_out = span;
            }
        }

        if min_span_in == i32::MAX {
            min_span_in = -1;
        }
        if min_span_out == i32::MAX {
            min_span_out = -1;
        }

        Pair::of(min_span_in, min_span_out)
    }

    fn tight_tree_dfs(&mut self, nid: usize) -> usize {
        let mut node_count = 1;
        self.n_tree_node[nid] = true;

        // Use cached adjacency list — zero Vec alloc, zero edge locks
        let num_adj = self.node_edges[nid].len();
        for i in 0..num_adj {
            let eid = self.node_edges[nid][i];
            if self.edge_visited[eid] {
                continue;
            }
            self.edge_visited[eid] = true;

            let opp_id = if self.e_src_id[eid] == nid {
                self.e_tgt_id[eid]
            } else {
                self.e_src_id[eid]
            };

            if self.e_tree[eid] {
                node_count += ensure_sufficient_stack(|| self.tight_tree_dfs(opp_id));
            } else if !self.n_tree_node[opp_id] {
                let src_layer = self.n_layer[self.e_src_id[eid]];
                let tgt_layer = self.n_layer[self.e_tgt_id[eid]];
                if self.e_delta[eid] == tgt_layer - src_layer {
                    self.e_tree[eid] = true;
                    self.tree_edge_ids.push(eid);
                    node_count += ensure_sufficient_stack(|| self.tight_tree_dfs(opp_id));
                }
            }
        }

        node_count
    }

    /// Java `minimalSlack`: of the edges between the tree and the other nodes, the
    /// first one of the least slack. Also whether the shift by that slack makes
    /// only this edge tight: the least slack is positive and no other edge in the
    /// same direction has it.
    fn minimal_slack(&self) -> Option<(usize, bool)> {
        let mut min_slack = i32::MAX;
        let mut min_eid: Option<usize> = None;
        // Edges of the least slack, by direction: from the tree, into the tree.
        let mut ties = [0usize; 2];
        for eid in 0..self.edges.len() {
            let src_tree = self.n_tree_node[self.e_src_id[eid]];
            let tgt_tree = self.n_tree_node[self.e_tgt_id[eid]];
            if src_tree ^ tgt_tree {
                let slack = self.n_layer[self.e_tgt_id[eid]]
                    - self.n_layer[self.e_src_id[eid]]
                    - self.e_delta[eid];
                if slack < min_slack {
                    min_slack = slack;
                    min_eid = Some(eid);
                    ties = [0; 2];
                }
                if slack == min_slack {
                    ties[usize::from(tgt_tree)] += 1;
                }
            }
        }
        min_eid.map(|eid| {
            let into_tree = self.n_tree_node[self.e_tgt_id[eid]];
            (eid, min_slack > 0 && ties[usize::from(into_tree)] == 1)
        })
    }

    fn postorder_traversal(&mut self, start_nid: usize) {
        // Iterative post-order DFS using explicit stack: (nid, parent_eid, adj_cursor, lowest).
        // `tree_edges` is guaranteed acyclic (spanning tree/forest), so skipping `parent_eid`
        // avoids `edge_visited` array lookups and `edge_visited.fill(false)` on every pivot.
        let mut stack = std::mem::take(&mut self.postorder_stack);
        stack.clear();
        stack.push((start_nid, usize::MAX, 0, i32::MAX));

        while let Some(frame) = stack.last_mut() {
            let nid = frame.0;
            let parent_eid = frame.1;
            let adj = &self.tree_edges[nid];
            let num_adj = adj.len();

            let mut pushed = false;
            while frame.2 < num_adj {
                let (opp_id, eid) = adj[frame.2];
                frame.2 += 1;
                if eid != parent_eid {
                    stack.push((opp_id, eid, 0, i32::MAX));
                    pushed = true;
                    break;
                }
            }

            if !pushed {
                let (nid, _, _, lowest) = stack.pop().unwrap();
                let my_lowest = lowest.min(self.post_order);
                if nid < self.po_id.len() {
                    self.po_id[nid] = self.post_order;
                    self.lowest_po_id[nid] = my_lowest;
                }
                self.post_order += 1;
                if let Some(parent) = stack.last_mut() {
                    parent.3 = parent.3.min(my_lowest);
                }
            }
        }

        self.postorder_stack = stack;
        // Fundamental-cycle cut updates require intervals for every node in
        // one spanning tree. Disconnected or source-free cyclic inputs can
        // leave nodes outside the traversal rooted at 0.
        if self.post_order as usize != self.graph.nodes.len() + 1 {
            self.integral_cutvalues = false;
        }
    }

    /// Returns `(sub_lo, sub_hi, sub_is_head)` for a spanning-tree edge `(source_id, target_id)`.
    /// Since one endpoint is the DFS child of the other, `is_in_head(u)` reduces to a single
    /// interval check `(po[u] >= sub_lo && po[u] <= sub_hi) == sub_is_head`.
    #[inline(always)]
    fn tree_edge_head_interval(&self, source_id: usize, target_id: usize) -> (i32, i32, bool) {
        let po_s = self.po_id[source_id];
        let po_t = self.po_id[target_id];
        if po_s >= po_t {
            (self.lowest_po_id[target_id], po_t, true)
        } else {
            (self.lowest_po_id[source_id], po_s, false)
        }
    }

    fn cutvalues(&mut self) {
        let mut leafs = Vec::new();
        let mut unknown = vec![(0_usize, 0_usize); self.node_edges.len()];
        // Preserve the graph-node and incoming/outgoing edge order used by
        // leaf elimination. Only the representation changes: edge IDs replace
        // Arc handles, with the same floating-point operations in the same order.
        // Count and XOR summarize the remaining incident tree-edge IDs.
        // Only a singleton is read, whose XOR is exactly its sole edge ID.
        // Removing a determined edge updates both endpoint summaries, as the
        // reference's retain does, without allocating a list for every node.
        for (nid, pending) in unknown.iter_mut().enumerate() {
            for &eid in &self.node_edges[nid] {
                if self.e_tree[eid] {
                    pending.0 += 1;
                    pending.1 ^= eid;
                }
            }
            if pending.0 == 1 {
                leafs.push(nid);
            }
        }

        for mut node in leafs {
            loop {
                if unknown[node].0 != 1 {
                    break;
                }
                let td_id = unknown[node].1;
                if td_id >= self.cutvalue.len() {
                    break;
                }
                let td_weight = self.e_weight[td_id];
                let source = self.e_src_id[td_id];
                let target = self.e_tgt_id[td_id];
                self.cutvalue[td_id] = td_weight;

                // Use cached adjacency list for connected edges
                let nid = node;
                let num_adj = self.node_edges[nid].len();
                for i in 0..num_adj {
                    let eid = self.node_edges[nid][i];
                    if eid == td_id {
                        continue;
                    }
                    // All properties from cache — zero edge locks
                    let e_weight = self.e_weight[eid];
                    if self.e_tree[eid] {
                        let same_direction =
                            self.e_src_id[eid] == source || self.e_tgt_id[eid] == target;
                        if same_direction {
                            self.cutvalue[td_id] -= self.cutvalue[eid] - e_weight;
                        } else {
                            self.cutvalue[td_id] += self.cutvalue[eid] - e_weight;
                        }
                    } else if node == source {
                        if self.e_src_id[eid] == node {
                            self.cutvalue[td_id] += e_weight;
                        } else {
                            self.cutvalue[td_id] -= e_weight;
                        }
                    } else if self.e_src_id[eid] == node {
                        self.cutvalue[td_id] -= e_weight;
                    } else {
                        self.cutvalue[td_id] += e_weight;
                    }
                }

                for endpoint in [source, target] {
                    unknown[endpoint].0 -= 1;
                    unknown[endpoint].1 ^= td_id;
                }

                if source == node {
                    node = target;
                } else {
                    node = source;
                }
            }
        }
    }

    #[cfg(test)]
    fn cutvalues_reference(&mut self) {
        let mut leafs: Vec<NNodeRef> = Vec::new();
        for node in &self.graph.nodes {
            let mut tree_edge_count = 0;
            {
                let mut node_guard = node.lock();
                let nid = node_guard.internal_id;
                node_guard.unknown_cutvalues.clear();
                // Use cached adjacency list + e_tree to avoid per-edge locks
                for &eid in &self.node_edges[nid] {
                    if self.e_tree[eid] {
                        node_guard.unknown_cutvalues.push(self.edges[eid].clone());
                        tree_edge_count += 1;
                    }
                }
            }
            if tree_edge_count == 1 {
                leafs.push(node.clone());
            }
        }

        for mut node in leafs {
            loop {
                let to_determine = {
                    let guard = node.lock();
                    if guard.unknown_cutvalues.len() != 1 {
                        break;
                    }
                    guard.unknown_cutvalues[0].clone()
                };

                let td_id = to_determine.lock().internal_id;
                if td_id >= self.cutvalue.len() {
                    break;
                }
                // Use cached weight, source, target — zero extra locks
                let td_weight = self.e_weight[td_id];
                let source = self.e_src[td_id].clone();
                let target = self.e_tgt[td_id].clone();
                self.cutvalue[td_id] = td_weight;

                // Use cached adjacency list for connected edges
                let nid = node.lock().internal_id;
                let num_adj = self.node_edges[nid].len();
                for i in 0..num_adj {
                    let eid = self.node_edges[nid][i];
                    if eid == td_id {
                        continue;
                    }
                    // All properties from cache — zero edge locks
                    let e_weight = self.e_weight[eid];
                    if self.e_tree[eid] {
                        let same_direction = Arc::ptr_eq(&self.e_src[eid], &source)
                            || Arc::ptr_eq(&self.e_tgt[eid], &target);
                        if same_direction {
                            self.cutvalue[td_id] -= self.cutvalue[eid] - e_weight;
                        } else {
                            self.cutvalue[td_id] += self.cutvalue[eid] - e_weight;
                        }
                    } else if Arc::ptr_eq(&node, &source) {
                        if Arc::ptr_eq(&self.e_src[eid], &node) {
                            self.cutvalue[td_id] += e_weight;
                        } else {
                            self.cutvalue[td_id] -= e_weight;
                        }
                    } else if Arc::ptr_eq(&self.e_src[eid], &node) {
                        self.cutvalue[td_id] -= e_weight;
                    } else {
                        self.cutvalue[td_id] += e_weight;
                    }
                }

                remove_unknown_cutvalue(&source, &to_determine);
                remove_unknown_cutvalue(&target, &to_determine);

                if Arc::ptr_eq(&source, &node) {
                    node = target;
                } else {
                    node = source;
                }
            }
        }
    }

    fn leave_edge(&self) -> Option<usize> {
        // Must iterate tree_edge_ids in insertion order (Java parity) — zero locks
        self.tree_edge_ids
            .iter()
            .find(|&&eid| {
                self.e_tree[eid] && eid < self.cutvalue.len() && self.cutvalue[eid] < FUZZY_ST_ZERO
            })
            .copied()
    }

    fn enter_edge(&mut self, leave_id: usize) -> Option<usize> {
        if !self.e_tree[leave_id] {
            return None;
        }
        let leave_src_id = self.e_src_id[leave_id];
        let leave_tgt_id = self.e_tgt_id[leave_id];
        let (sub_lo, sub_hi, sub_is_head) =
            self.tree_edge_head_interval(leave_src_id, leave_tgt_id);

        let n = self.n_layer.len();
        self.head_buf.clear();
        self.head_buf.reserve(n);
        if sub_is_head {
            for &po in &self.po_id[..n] {
                self.head_buf.push(po >= sub_lo && po <= sub_hi);
            }
        } else {
            for &po in &self.po_id[..n] {
                self.head_buf.push(!(po >= sub_lo && po <= sub_hi));
            }
        }
        let head = &self.head_buf;
        let mut replace: Option<usize> = None;
        let mut rep_slack = i32::MAX;
        for eid in 0..self.edges.len() {
            let src_id = self.e_src_id[eid];
            let tgt_id = self.e_tgt_id[eid];
            if head[src_id] && !head[tgt_id] {
                let slack = self.n_layer[tgt_id] - self.n_layer[src_id] - self.e_delta[eid];
                if slack < rep_slack {
                    rep_slack = slack;
                    replace = Some(eid);
                }
            }
        }

        replace
    }

    fn exchange(&mut self, leave_id: usize, enter_id: usize) {
        if !self.e_tree[leave_id] || self.e_tree[enter_id] {
            return;
        }

        // Toggle tree membership — SoA cache only (no underlying edge sync needed)
        self.e_tree[leave_id] = false;
        if let Some(pos) = self.tree_edge_ids.iter().position(|&eid| eid == leave_id) {
            self.tree_edge_ids.remove(pos);
        }

        self.e_tree[enter_id] = true;
        self.tree_edge_ids.push(enter_id);
        let leave_src_id = self.e_src_id[leave_id];
        let leave_tgt_id = self.e_tgt_id[leave_id];
        let enter_src_id = self.e_src_id[enter_id];
        let enter_tgt_id = self.e_tgt_id[enter_id];
        swap_tree_edge(
            &mut self.tree_edges,
            &self.e_src_id,
            &self.e_tgt_id,
            leave_id,
            enter_id,
        );

        let (sub_lo, sub_hi, sub_is_head) =
            self.tree_edge_head_interval(leave_src_id, leave_tgt_id);
        let enter_tgt_po = self.po_id[enter_tgt_id];
        let enter_tgt_in_head = (enter_tgt_po >= sub_lo && enter_tgt_po <= sub_hi) == sub_is_head;

        let mut delta =
            self.n_layer[enter_tgt_id] - self.n_layer[enter_src_id] - self.e_delta[enter_id];
        if !enter_tgt_in_head {
            delta = -delta;
        }

        if sub_is_head {
            for (layer, &po) in self.n_layer.iter_mut().zip(self.po_id.iter()) {
                if !(po >= sub_lo && po <= sub_hi) {
                    *layer += delta;
                }
            }
        } else {
            for (layer, &po) in self.n_layer.iter_mut().zip(self.po_id.iter()) {
                if po >= sub_lo && po <= sub_hi {
                    *layer += delta;
                }
            }
        }

        self.post_order = 1;
        if !self.graph.nodes.is_empty() {
            self.postorder_traversal(0);
        }
        self.cutvalues();
    }

    fn normalize(&mut self) -> Vec<i32> {
        let mut highest = i32::MIN;
        let mut lowest = i32::MAX;
        for node in &self.graph.nodes {
            let node_guard = node.lock();
            highest = highest.max(node_guard.layer);
            lowest = lowest.min(node_guard.layer);
        }

        let size = (highest - lowest + 1).max(1) as usize;
        let mut filling = vec![0i32; size];
        for node in &self.graph.nodes {
            let mut node_guard = node.lock();
            node_guard.layer -= lowest;
            let idx = node_guard.layer.max(0) as usize;
            if idx < filling.len() {
                filling[idx] += 1;
            }
        }

        if let Some(previous) = self.previous_layering_node_counts.as_ref() {
            for (idx, count) in previous.iter().enumerate() {
                if idx >= filling.len() {
                    break;
                }
                filling[idx] += *count;
            }
        }
        filling
    }

    fn balance_layers(&mut self, filling: &[i32]) {
        let mut filling = filling.to_vec();
        for node in &self.graph.nodes {
            let (incoming_count, outgoing_count, current_layer) = {
                let node_guard = node.lock();
                (
                    node_guard.incoming_edges().len(),
                    node_guard.outgoing_edges().len(),
                    node_guard.layer,
                )
            };

            if incoming_count != outgoing_count {
                continue;
            }

            let range = self.minimal_span(node);
            let mut new_layer = current_layer;
            for idx in (current_layer - range.first + 1)..(current_layer + range.second) {
                if idx < 0 || idx as usize >= filling.len() {
                    continue;
                }
                if filling[idx as usize] < filling[new_layer as usize] {
                    new_layer = idx;
                }
            }

            if new_layer != current_layer
                && filling[new_layer as usize] < filling[current_layer as usize]
            {
                filling[current_layer as usize] -= 1;
                filling[new_layer as usize] += 1;
                let mut node_guard = node.lock();
                node_guard.layer = new_layer;
            }
        }
    }

    fn remove_subtrees(&mut self) {
        let mut leafs: VecDeque<NNodeRef> = VecDeque::new();
        for node in &self.graph.nodes {
            let edge_count = node.lock().connected_edge_count();
            if edge_count == 1 {
                leafs.push_back(node.clone());
            }
        }

        let mut stack: VecDeque<Pair<NNodeRef, NEdgeRef>> = VecDeque::new();
        let mut removed = FxHashSet::default();
        while let Some(node) = leafs.pop_front() {
            let (edge, is_out_edge) = {
                let node_guard = node.lock();
                if node_guard.connected_edge_count() == 0 {
                    continue;
                }
                // First connected edge: incoming first, then outgoing (Java parity)
                let is_out = node_guard.incoming_edges().is_empty();
                let e = if !node_guard.incoming_edges().is_empty() {
                    node_guard.incoming_edges()[0].clone()
                } else {
                    node_guard.outgoing_edges()[0].clone()
                };
                (e, is_out)
            };
            let other = edge.lock().other(&node);
            if is_out_edge {
                remove_edge_from_node(&other, &edge, false);
            } else {
                remove_edge_from_node(&other, &edge, true);
            }
            let other_edges = other.lock().connected_edge_count();
            if other_edges == 1 {
                leafs.push_back(other);
            }
            stack.push_back(Pair::of(node.clone(), edge));
            removed.insert(Arc::as_ptr(&node) as usize);
        }
        // No pruning step reads the node vector. Compact once, preserving its
        // survivor order and the queue/stack order used for reattachment.
        self.graph
            .nodes
            .retain(|node| !removed.contains(&(Arc::as_ptr(node) as usize)));
        self.subtree_nodes_stack = Some(stack);
    }

    fn reattach_subtrees(&mut self) {
        let Some(stack) = self.subtree_nodes_stack.as_mut() else {
            return;
        };
        while let Some(pair) = stack.pop_back() {
            let node = pair.first;
            let edge = pair.second;
            let placed = edge.lock().other(&node);

            let node_is_target = edge_target_is(&edge, &node);
            if node_is_target {
                add_edge_to_node(&placed, &edge, true);
                {
                    let mut node_guard = node.lock();
                    let placed_guard = placed.lock();
                    node_guard.layer = placed_guard.layer + edge_delta(&edge);
                }
            } else {
                add_edge_to_node(&placed, &edge, false);
                {
                    let mut node_guard = node.lock();
                    let placed_guard = placed.lock();
                    node_guard.layer = placed_guard.layer - edge_delta(&edge);
                }
            }
            self.graph.nodes.push(node);
        }
    }
}

fn edge_delta(edge: &NEdgeRef) -> i32 {
    edge.lock().delta
}

fn edge_source(edge: &NEdgeRef) -> NNodeRef {
    edge.lock().source()
}

fn edge_target(edge: &NEdgeRef) -> NNodeRef {
    edge.lock().target()
}

fn edge_source_layer(edge: &NEdgeRef) -> i32 {
    edge_source(edge).lock().layer
}

fn edge_target_layer(edge: &NEdgeRef) -> i32 {
    edge_target(edge).lock().layer
}

fn edge_target_is(edge: &NEdgeRef, node: &NNodeRef) -> bool {
    Arc::ptr_eq(&edge_target(edge), node)
}

#[cfg(test)]
fn remove_unknown_cutvalue(node: &NNodeRef, edge: &NEdgeRef) {
    let mut node_guard = node.lock();
    node_guard
        .unknown_cutvalues
        .retain(|candidate| !Arc::ptr_eq(candidate, edge));
}

fn remove_edge_from_node(node: &NNodeRef, edge: &NEdgeRef, outgoing: bool) {
    let mut node_guard = node.lock();
    if outgoing {
        node_guard
            .outgoing_edges_mut()
            .retain(|candidate| !Arc::ptr_eq(candidate, edge));
    } else {
        node_guard
            .incoming_edges_mut()
            .retain(|candidate| !Arc::ptr_eq(candidate, edge));
    }
}

fn add_edge_to_node(node: &NNodeRef, edge: &NEdgeRef, outgoing: bool) {
    let mut node_guard = node.lock();
    if outgoing {
        node_guard.outgoing_edges_mut().push(edge.clone());
    } else {
        node_guard.incoming_edges_mut().push(edge.clone());
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::org::eclipse::elk::alg::common::networksimplex::{NEdge, NNode};

    fn dag(count: usize, mut seed: u64, fraction: f64) -> NGraph {
        let mut graph = NGraph::new();
        for _ in 0..count {
            NNode::of().create(&mut graph);
        }
        for source in 0..count {
            for target in source + 1..count {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                if source == 0 || seed >> 60 < 2 {
                    NEdge::of()
                        .source(graph.nodes[source].clone())
                        .target(graph.nodes[target].clone())
                        .delta(1 + ((seed >> 32) % 5) as i32)
                        .weight(1.0 + (seed % 17) as f64 + fraction)
                        .create();
                }
            }
        }
        graph
    }

    #[test]
    fn indexed_fractional_cuts_match_reference_bits_at_every_pivot() {
        let mut pivots = 0;
        for count in [8, 24, 48, 80] {
            for seed in 0..24 {
                for fraction in [0.01, 0.5] {
                    let mut graph = dag(count, seed, fraction);
                    let mut simplex = NetworkSimplex::for_graph(&mut graph);
                    simplex.initialize();
                    assert!(!simplex.integral_cutvalues);
                    simplex.feasible_tree();
                    for _ in 0..512 {
                        let actual: Vec<_> = simplex.cutvalue.iter().map(|v| v.to_bits()).collect();
                        simplex.cutvalues_reference();
                        let expected: Vec<_> =
                            simplex.cutvalue.iter().map(|v| v.to_bits()).collect();
                        assert_eq!(
                            actual, expected,
                            "count={count} seed={seed} fraction={fraction}"
                        );
                        let Some(leave) = simplex.leave_edge() else {
                            break;
                        };
                        let enter = simplex.enter_edge(leave).expect("feasible pivot");
                        simplex.exchange(leave, enter);
                        pivots += 1;
                    }
                }
            }
        }
        assert!(pivots > 100, "exercise fractional tree exchanges: {pivots}");
    }

    fn next(seed: &mut u64) -> u64 {
        *seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        *seed >> 33
    }

    fn edge(graph: &NGraph, source: usize, target: usize, delta: i32, weight: f64) {
        NEdge::of()
            .source(graph.nodes[source].clone())
            .target(graph.nodes[target].clone())
            .delta(delta)
            .weight(weight)
            .create();
    }

    /// A connected acyclic graph with integral weights. Without `placer`: a random
    /// earlier node for every node, extra forward edges, and parallel edges. With
    /// `placer`: the auxiliary graph of the node placer, with separations of weight 0
    /// between neighbours in a layer and an edge node for each edge between
    /// consecutive layers, so long edges become long paths.
    pub(crate) fn integral_graph(count: usize, mut seed: u64, placer: bool) -> NGraph {
        let mut graph = NGraph::new();
        if !placer {
            for _ in 0..count {
                NNode::of().create(&mut graph);
            }
            for target in 1..count {
                let source = next(&mut seed) as usize % target;
                let delta = (next(&mut seed) % 3) as i32;
                let weight = (next(&mut seed) % 3) as f64;
                edge(&graph, source, target, delta, weight);
                for _ in 0..next(&mut seed) % 3 {
                    let source = next(&mut seed) as usize % target;
                    let delta = (next(&mut seed) % 4) as i32;
                    let weight = (1 + next(&mut seed) % 2) as f64;
                    edge(&graph, source, target, delta, weight);
                }
            }
            return graph;
        }
        let mut layers: Vec<Vec<usize>> = Vec::new();
        let mut nodes = 0;
        while nodes < count {
            let size = 1 + next(&mut seed) as usize % 5;
            layers.push((nodes..nodes + size).collect());
            nodes += size;
        }
        for _ in 0..nodes {
            NNode::of().create(&mut graph);
        }
        for layer in &layers {
            for pair in layer.windows(2) {
                let delta = 1 + (next(&mut seed) % 30) as i32;
                edge(&graph, pair[0], pair[1], delta, 0.0);
            }
        }
        for index in 1..layers.len() {
            for &target in &layers[index] {
                for _ in 0..1 + next(&mut seed) % 2 {
                    let previous = &layers[index - 1];
                    let source = previous[next(&mut seed) as usize % previous.len()];
                    let edge_node = graph.nodes.len();
                    NNode::of().create(&mut graph);
                    let weight = [1.0, 2.0, 8.0][next(&mut seed) as usize % 3];
                    edge(
                        &graph,
                        edge_node,
                        source,
                        (next(&mut seed) % 20) as i32,
                        weight,
                    );
                    edge(
                        &graph,
                        edge_node,
                        target,
                        (next(&mut seed) % 20) as i32,
                        weight,
                    );
                }
            }
        }
        graph
    }

    #[test]
    fn incremental_pivots_are_the_java_pivots() {
        let mut pivots_made = 0;
        for placer in [false, true] {
            for count in [6, 20, 60, 150] {
                for seed in 0..16 {
                    let context = format!("placer={placer} count={count} seed={seed}");
                    let mut java_graph = integral_graph(count, seed, placer);
                    let mut graph = integral_graph(count, seed, placer);
                    let mut java = NetworkSimplex::for_graph(&mut java_graph);
                    java.java_computation_only = true;
                    java.initialize();
                    java.feasible_tree();
                    let mut simplex = NetworkSimplex::for_graph(&mut graph);
                    simplex.initialize();
                    simplex.feasible_tree();
                    assert!(simplex.integral_cutvalues, "{context}");
                    assert_eq!(simplex.tree_edge_ids, java.tree_edge_ids, "{context}");
                    assert_eq!(simplex.n_layer, java.n_layer, "{context}");
                    assert_eq!(simplex.e_tree, java.e_tree, "{context}");
                    assert_eq!(simplex.tree_edges, java.tree_edges, "{context}");
                    let (mut tree, incidence) = simplex.tree_data();
                    let mut pivots = IncrementalPivots::new(&mut tree);
                    loop {
                        let leave = java.leave_edge();
                        assert_eq!(pivots.leave_edge(), leave, "{context}");
                        let Some(leave) = leave else {
                            break;
                        };
                        let enter = java.enter_edge(leave);
                        assert_eq!(
                            pivots.enter_edge(&tree, incidence, leave),
                            enter,
                            "{context}"
                        );
                        let enter = enter.expect("entering edge");
                        java.exchange(leave, enter);
                        pivots.exchange(&mut tree, leave, enter);
                        pivots_made += 1;

                        assert_eq!(*tree.po_id, java.po_id[..], "{context}");
                        assert_eq!(*tree.lowest_po_id, java.lowest_po_id[..], "{context}");
                        assert_eq!(*tree.e_tree, java.e_tree[..], "{context}");
                        assert_eq!(*tree.tree_edges, java.tree_edges[..], "{context}");
                        assert_eq!(
                            pivots.java_tree_edge_order(&tree),
                            java.tree_edge_ids,
                            "{context}"
                        );
                        for &edge in &java.tree_edge_ids {
                            assert_eq!(
                                tree.cutvalue[edge].to_bits(),
                                java.cutvalue[edge].to_bits(),
                                "{context} edge={edge}"
                            );
                        }
                        for node in 0..java.n_layer.len() {
                            assert_eq!(
                                pivots.java_layer(&tree, node),
                                java.n_layer[node],
                                "{context} node={node}"
                            );
                        }
                    }
                    pivots.finish(&mut tree);
                    assert_eq!(*tree.n_layer, java.n_layer[..], "{context}");
                    assert_eq!(*tree.tree_edge_ids, java.tree_edge_ids, "{context}");
                }
            }
        }
        assert!(pivots_made > 2000, "exercise pivots: {pivots_made}");
    }

    /// The layers and node order after `execute`, with the incremental pivots or
    /// with Java's computation.
    fn execute_layers(
        graph: &mut NGraph,
        java_computation_only: bool,
        balance: bool,
        iteration_limit: i32,
    ) -> (Vec<i32>, Vec<usize>) {
        let originals = graph.nodes.clone();
        let mut simplex = NetworkSimplex::for_graph(graph);
        simplex.java_computation_only = java_computation_only;
        simplex
            .with_balancing(balance)
            .with_iteration_limit(iteration_limit)
            .execute();
        let layers = originals.iter().map(|node| node.lock().layer).collect();
        let order = graph
            .nodes
            .iter()
            .map(|node| {
                originals
                    .iter()
                    .position(|original| Arc::ptr_eq(original, node))
                    .unwrap()
            })
            .collect();
        (layers, order)
    }

    #[test]
    fn execute_with_incremental_pivots_gives_the_java_layers() {
        for placer in [false, true] {
            for count in [10, 45, 120] {
                for seed in 0..6 {
                    for balance in [false, true] {
                        for limit in [0, 1, 7, i32::MAX] {
                            let java = execute_layers(
                                &mut integral_graph(count, seed, placer),
                                true,
                                balance,
                                limit,
                            );
                            let incremental = execute_layers(
                                &mut integral_graph(count, seed, placer),
                                false,
                                balance,
                                limit,
                            );
                            assert_eq!(
                                incremental, java,
                                "placer={placer} count={count} seed={seed} balance={balance} limit={limit}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn incomplete_postorder_keeps_full_cut_computation() {
        for source_free_cycle in [false, true] {
            let mut graph = NGraph::new();
            let nodes: Vec<_> = (0..6).map(|_| NNode::of().create(&mut graph)).collect();
            let edges = if source_free_cycle {
                vec![(0, 1), (1, 2), (2, 0), (3, 4), (4, 5), (5, 3)]
            } else {
                vec![(0, 1), (1, 2), (0, 2), (3, 4), (4, 5), (3, 5)]
            };
            for (source, target) in edges {
                NEdge::of()
                    .source(nodes[source].clone())
                    .target(nodes[target].clone())
                    .delta(1)
                    .weight(1.0)
                    .create();
            }
            let mut simplex = NetworkSimplex::for_graph(&mut graph);
            simplex.initialize();
            assert!(simplex.integral_cutvalues);
            simplex.feasible_tree();
            assert!(simplex.post_order as usize <= simplex.graph.nodes.len());
            assert!(!simplex.integral_cutvalues);
            let cuts = simplex.cutvalue.clone();
            simplex.cutvalues();
            assert_eq!(simplex.cutvalue, cuts);
        }
    }

    #[test]
    fn fractional_or_large_weights_keep_original_cut_arithmetic() {
        for fraction in [0.01, (1_u64 << 53) as f64] {
            let mut graph = dag(8, 17, fraction);
            let mut simplex = NetworkSimplex::for_graph(&mut graph);
            simplex.initialize();
            assert!(!simplex.integral_cutvalues);
        }
    }

    #[test]
    fn subtree_compaction_preserves_survivor_and_reattachment_order() {
        let mut graph = NGraph::new();
        let nodes: Vec<_> = (0..7).map(|_| NNode::of().create(&mut graph)).collect();
        for (source, target) in [(0, 1), (1, 2), (0, 2), (2, 3), (3, 4), (0, 5), (1, 6)] {
            NEdge::of()
                .source(nodes[source].clone())
                .target(nodes[target].clone())
                .delta(1)
                .create();
        }
        let mut simplex = NetworkSimplex::for_graph(&mut graph);
        simplex.remove_subtrees();
        let ordinals = |graph: &NGraph| {
            graph
                .nodes
                .iter()
                .map(|node| {
                    nodes
                        .iter()
                        .position(|original| Arc::ptr_eq(original, node))
                        .unwrap()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(ordinals(simplex.graph), [0, 1, 2]);
        nodes[1].lock().layer = 1;
        nodes[2].lock().layer = 2;
        simplex.reattach_subtrees();
        assert_eq!(ordinals(simplex.graph), [0, 1, 2, 3, 6, 5, 4]);
        assert_eq!(
            nodes
                .iter()
                .map(|node| node.lock().layer)
                .collect::<Vec<_>>(),
            [0, 1, 2, 3, 4, 1, 2]
        );
    }
}
