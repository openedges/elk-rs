use std::collections::VecDeque;

use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;

use super::incremental_pivots::{swap_tree_edge, Csr, IncrementalPivots, TreeData, FUZZY_ST_ZERO};

const REMOVE_SUBTREES_THRESH: usize = 40;

/// Result of running [`FlatNetworkSimplex`].
pub struct FlatSimplexResult {
    /// Final normalized (and optionally balanced) layer per original node index `0..num_nodes`.
    pub layers: Vec<i32>,
    /// Final node order matching `NGraph::nodes` after subtree removal and LIFO reattachment
    /// (`[survivors..., reattached_in_lifo_order]`).
    pub node_order: Vec<usize>,
}

/// Zero-copy flat SoA arena Network Simplex solver.
///
/// Produces bit-for-bit identical layers, cut values, pivots, and post-reattachment node order
/// to [`super::NetworkSimplex`] without allocating `Arc<Mutex<NNode>>` or `Arc<Mutex<NEdge>>`.
pub struct FlatNetworkSimplex {
    num_nodes: usize,
    /// Original edges `(src, tgt, delta, weight)`.
    orig_edges: Vec<(usize, usize, i32, f64)>,
    previous_layering_node_counts: Option<Vec<i32>>,
    balance: bool,
    iteration_limit: i32,
}

impl FlatNetworkSimplex {
    pub fn new(num_nodes: usize, orig_edges: Vec<(usize, usize, i32, f64)>) -> Self {
        FlatNetworkSimplex {
            num_nodes,
            orig_edges,
            previous_layering_node_counts: None,
            balance: false,
            iteration_limit: i32::MAX,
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

    pub fn execute(&mut self) -> FlatSimplexResult {
        let num_nodes = self.num_nodes;
        if num_nodes == 0 {
            return FlatSimplexResult {
                layers: Vec::new(),
                node_order: Vec::new(),
            };
        }

        let num_orig_edges = self.orig_edges.len();

        // Build flat CSR for original graph incoming & outgoing edges (preserving insertion order).
        let mut orig_in_deg = vec![0usize; num_nodes];
        let mut orig_out_deg = vec![0usize; num_nodes];
        for &(src, tgt, _, _) in &self.orig_edges {
            orig_out_deg[src] += 1;
            orig_in_deg[tgt] += 1;
        }

        let mut orig_in_off = Vec::with_capacity(num_nodes + 1);
        let mut orig_out_off = Vec::with_capacity(num_nodes + 1);
        orig_in_off.push(0);
        orig_out_off.push(0);
        for i in 0..num_nodes {
            orig_in_off.push(orig_in_off[i] + orig_in_deg[i]);
            orig_out_off.push(orig_out_off[i] + orig_out_deg[i]);
        }
        let mut orig_in_edges = vec![0usize; num_orig_edges];
        let mut orig_out_edges = vec![0usize; num_orig_edges];
        let mut in_cur = orig_in_off[..num_nodes].to_vec();
        let mut out_cur = orig_out_off[..num_nodes].to_vec();
        for (eid, &(src, tgt, _, _)) in self.orig_edges.iter().enumerate() {
            orig_out_edges[out_cur[src]] = eid;
            out_cur[src] += 1;
            orig_in_edges[in_cur[tgt]] = eid;
            in_cur[tgt] += 1;
        }

        // Step 1: Subtree pruning when num_nodes >= REMOVE_SUBTREES_THRESH.
        let remove_subtrees = num_nodes >= REMOVE_SUBTREES_THRESH;
        let mut active_edge = vec![true; num_orig_edges];
        let mut removed_node = vec![false; num_nodes];
        let mut subtree_stack: Vec<(usize, usize)> = Vec::new();

        if remove_subtrees {
            let mut rem_in = orig_in_deg.clone();
            let mut rem_out = orig_out_deg.clone();
            let mut edge_xor = vec![0usize; num_nodes];
            for (eid, &(src, tgt, _, _)) in self.orig_edges.iter().enumerate() {
                edge_xor[src] ^= eid;
                edge_xor[tgt] ^= eid;
            }

            let mut leafs: VecDeque<usize> = VecDeque::new();
            for u in 0..num_nodes {
                if rem_in[u] + rem_out[u] == 1 {
                    leafs.push_back(u);
                }
            }

            while let Some(u) = leafs.pop_front() {
                if rem_in[u] + rem_out[u] == 0 {
                    continue;
                }
                let eid = edge_xor[u];
                let (src, tgt, _, _) = self.orig_edges[eid];
                let is_out_edge = rem_in[u] == 0;
                let other = if src == u { tgt } else { src };

                active_edge[eid] = false;
                removed_node[u] = true;
                if is_out_edge {
                    rem_out[u] -= 1;
                    rem_in[other] -= 1;
                } else {
                    rem_in[u] -= 1;
                    rem_out[other] -= 1;
                }
                edge_xor[u] ^= eid;
                edge_xor[other] ^= eid;

                if rem_in[other] + rem_out[other] == 1 {
                    leafs.push_back(other);
                }
                subtree_stack.push((u, eid));
            }
        }

        // Compact surviving nodes preserving original order.
        let mut survivor_nodes = Vec::with_capacity(num_nodes - subtree_stack.len());
        let mut orig_to_active = vec![usize::MAX; num_nodes];
        for (orig_id, &is_removed) in removed_node.iter().enumerate() {
            if !is_removed {
                orig_to_active[orig_id] = survivor_nodes.len();
                survivor_nodes.push(orig_id);
            }
        }

        let n_active = survivor_nodes.len();

        // Collect active edges in survivor outgoing order (exact match to NGraph::initialize).
        let mut e_src_id = Vec::with_capacity(num_orig_edges);
        let mut e_tgt_id = Vec::with_capacity(num_orig_edges);
        let mut e_delta = Vec::with_capacity(num_orig_edges);
        let mut e_weight = Vec::with_capacity(num_orig_edges);
        for &orig_u in &survivor_nodes {
            for &orig_eid in &orig_out_edges[orig_out_off[orig_u]..orig_out_off[orig_u + 1]] {
                if !active_edge[orig_eid] {
                    continue;
                }
                let (s, t, d, w) = self.orig_edges[orig_eid];
                let as_id = orig_to_active[s];
                let at_id = orig_to_active[t];
                debug_assert!(as_id < n_active && at_id < n_active);
                e_src_id.push(as_id);
                e_tgt_id.push(at_id);
                e_delta.push(d);
                e_weight.push(w);
            }
        }

        let num_edges = e_src_id.len();
        let mut n_layer = vec![0i32; n_active];

        if n_active > 0 && num_edges > 0 {
            let mut solver = FlatCoreSolver::new(
                n_active,
                e_src_id,
                e_tgt_id,
                e_delta,
                e_weight,
                self.iteration_limit,
            );
            solver.solve();
            n_layer = solver.n_layer;
        }

        // Publish survivor layers into original node space.
        let mut layers = vec![0i32; num_nodes];
        for (active_id, &orig_u) in survivor_nodes.iter().enumerate() {
            layers[orig_u] = n_layer[active_id];
        }

        // Reattach pruned subtrees in LIFO order, maintaining exact post-reattachment node_order.
        let mut node_order = survivor_nodes;
        if remove_subtrees {
            node_order.reserve(subtree_stack.len());
            while let Some((u, eid)) = subtree_stack.pop() {
                let (src, tgt, delta, _) = self.orig_edges[eid];
                if tgt == u {
                    layers[u] = layers[src] + delta;
                } else {
                    layers[u] = layers[tgt] - delta;
                }
                node_order.push(u);
            }
        }

        // Normalize layers to 0-based and compute filling counts.
        let mut highest = i32::MIN;
        let mut lowest = i32::MAX;
        for &u in &node_order {
            highest = highest.max(layers[u]);
            lowest = lowest.min(layers[u]);
        }
        let size = (highest - lowest + 1).max(1) as usize;
        let mut filling = vec![0i32; size];
        for &u in &node_order {
            layers[u] -= lowest;
            let idx = layers[u].max(0) as usize;
            if idx < filling.len() {
                filling[idx] += 1;
            }
        }
        if let Some(previous) = self.previous_layering_node_counts.as_ref() {
            for (idx, &count) in previous.iter().enumerate() {
                if idx >= filling.len() {
                    break;
                }
                filling[idx] += count;
            }
        }

        // Optional layer balancing (matches NetworkSimplex::balance_layers + minimal_span verbatim).
        if self.balance {
            for &u in &node_order {
                if orig_in_deg[u] != orig_out_deg[u] {
                    continue;
                }
                let current_layer = layers[u];

                // Exact parity with NetworkSimplex::minimal_span (incoming then outgoing,
                // preserving the original `if target_is_node && span < min_span_in ... else if span < min_span_out`).
                let mut min_span_in = i32::MAX;
                let mut min_span_out = i32::MAX;
                for &eid in &orig_in_edges[orig_in_off[u]..orig_in_off[u + 1]] {
                    let (s, t, _, _) = self.orig_edges[eid];
                    let span = layers[t] - layers[s];
                    // target_is_node is true because eid is in orig_in_edges[u] (t == u).
                    if span < min_span_in {
                        min_span_in = span;
                    } else if span < min_span_out {
                        min_span_out = span;
                    }
                }
                for &eid in &orig_out_edges[orig_out_off[u]..orig_out_off[u + 1]] {
                    let (s, t, _, _) = self.orig_edges[eid];
                    let span = layers[t] - layers[s];
                    let target_is_node = t == u;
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

                let mut new_layer = current_layer;
                for idx in (current_layer - min_span_in + 1)..(current_layer + min_span_out) {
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
                    layers[u] = new_layer;
                }
            }
        }

        FlatSimplexResult { layers, node_order }
    }
}

struct FlatCoreSolver {
    num_nodes: usize,
    num_edges: usize,
    iteration_limit: i32,
    e_src_id: Vec<usize>,
    e_tgt_id: Vec<usize>,
    e_delta: Vec<i32>,
    e_weight: Vec<f64>,
    e_tree: Vec<bool>,
    /// Flat CSR of incident edges per node: incoming first, then outgoing (ascending eid).
    node_edges_off: Vec<usize>,
    node_edges_data: Vec<usize>,
    /// Outgoing edge start offset within each node's CSR slice (`node_edges_data[out_start[u]..off[u+1]]`).
    node_out_start: Vec<usize>,
    /// Tree-only adjacency `(opposite_nid, edge_id)` in incoming/outgoing ascending eid order.
    tree_edges: Vec<Vec<(usize, usize)>>,
    tree_edge_ids: Vec<usize>,
    edge_visited: Vec<bool>,
    n_layer: Vec<i32>,
    n_tree_node: Vec<bool>,
    po_id: Vec<i32>,
    lowest_po_id: Vec<i32>,
    post_order: i32,
    cutvalue: Vec<f64>,
    integral_cutvalues: bool,
    postorder_stack: Vec<(usize, usize, usize, i32)>,
    head_buf: Vec<bool>,
}

impl FlatCoreSolver {
    fn new(
        num_nodes: usize,
        e_src_id: Vec<usize>,
        e_tgt_id: Vec<usize>,
        e_delta: Vec<i32>,
        e_weight: Vec<f64>,
        iteration_limit: i32,
    ) -> Self {
        let num_edges = e_src_id.len();
        let integral_cutvalues = e_weight
            .iter()
            .try_fold(0.0, |sum, weight| {
                let sum = sum + weight.abs();
                (weight.is_finite() && weight.fract() == 0.0 && sum <= (1_u64 << 52) as f64)
                    .then_some(sum)
            })
            .is_some();

        // Build flat CSR: incoming edges first, then outgoing edges (matching NetworkSimplex::initialize).
        let mut in_cnt = vec![0usize; num_nodes];
        let mut out_cnt = vec![0usize; num_nodes];
        for eid in 0..num_edges {
            in_cnt[e_tgt_id[eid]] += 1;
            out_cnt[e_src_id[eid]] += 1;
        }
        let mut node_edges_off = Vec::with_capacity(num_nodes + 1);
        let mut node_out_start = Vec::with_capacity(num_nodes);
        node_edges_off.push(0);
        for i in 0..num_nodes {
            let base = node_edges_off[i];
            node_out_start.push(base + in_cnt[i]);
            node_edges_off.push(base + in_cnt[i] + out_cnt[i]);
        }
        let mut node_edges_data = vec![0usize; num_edges * 2];
        let mut in_cur = node_edges_off[..num_nodes].to_vec();
        let mut out_cur = node_out_start.clone();
        for (eid, &t) in e_tgt_id.iter().enumerate() {
            node_edges_data[in_cur[t]] = eid;
            in_cur[t] += 1;
        }
        for (eid, &s) in e_src_id.iter().enumerate() {
            node_edges_data[out_cur[s]] = eid;
            out_cur[s] += 1;
        }

        FlatCoreSolver {
            num_nodes,
            num_edges,
            iteration_limit,
            e_src_id,
            e_tgt_id,
            e_delta,
            e_weight,
            e_tree: vec![false; num_edges],
            node_edges_off,
            node_edges_data,
            node_out_start,
            tree_edges: vec![Vec::new(); num_nodes],
            tree_edge_ids: Vec::with_capacity(num_nodes),
            edge_visited: vec![false; num_edges],
            n_layer: vec![0; num_nodes],
            n_tree_node: vec![false; num_nodes],
            po_id: vec![0; num_nodes],
            lowest_po_id: vec![0; num_nodes],
            post_order: 1,
            cutvalue: vec![0.0; num_edges],
            integral_cutvalues,
            postorder_stack: Vec::with_capacity(num_nodes),
            head_buf: Vec::with_capacity(num_nodes),
        }
    }

    fn solve(&mut self) {
        self.feasible_tree();

        if self.integral_cutvalues {
            let incidence = Csr {
                offsets: &self.node_edges_off,
                edges: &self.node_edges_data,
            };
            let mut tree = TreeData {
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
            };
            IncrementalPivots::run(&mut tree, &incidence, self.iteration_limit);
            return;
        }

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

    fn feasible_tree(&mut self) {
        self.layering_topological_numbering();
        if self.num_edges == 0 {
            return;
        }

        self.edge_visited.fill(false);
        if self.num_nodes > 0 {
            let mut count = self.tight_tree_dfs(0);
            while count < self.num_nodes {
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
                for i in 0..self.num_nodes {
                    if self.n_tree_node[i] {
                        self.n_layer[i] += slack;
                    }
                }
                if only_tight {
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

        for nid in 0..self.num_nodes {
            let start = self.node_edges_off[nid];
            let end = self.node_edges_off[nid + 1];
            let te = &mut self.tree_edges[nid];
            for &eid in &self.node_edges_data[start..end] {
                if self.e_tree[eid] {
                    let opp = if self.e_src_id[eid] == nid {
                        self.e_tgt_id[eid]
                    } else {
                        self.e_src_id[eid]
                    };
                    te.push((opp, eid));
                }
            }
        }
        if self.num_nodes > 0 {
            self.postorder_traversal(0);
            self.cutvalues();
        }
    }

    fn layering_topological_numbering(&mut self) {
        let mut incident = vec![0usize; self.num_nodes];
        for eid in 0..self.num_edges {
            incident[self.e_tgt_id[eid]] += 1;
        }

        let mut roots: VecDeque<usize> = VecDeque::new();
        for (nid, &inc) in incident.iter().enumerate() {
            if inc == 0 {
                roots.push_back(nid);
            }
        }

        while let Some(nid) = roots.pop_front() {
            let node_layer = self.n_layer[nid];
            let start = self.node_out_start[nid];
            let end = self.node_edges_off[nid + 1];
            for pos in start..end {
                let eid = self.node_edges_data[pos];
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

    fn tight_tree_dfs(&mut self, nid: usize) -> usize {
        let mut node_count = 1;
        self.n_tree_node[nid] = true;

        let start = self.node_edges_off[nid];
        let end = self.node_edges_off[nid + 1];
        for pos in start..end {
            let eid = self.node_edges_data[pos];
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
        for eid in 0..self.num_edges {
            let s = self.e_src_id[eid];
            let t = self.e_tgt_id[eid];
            if self.n_tree_node[s] ^ self.n_tree_node[t] {
                let slack = self.n_layer[t] - self.n_layer[s] - self.e_delta[eid];
                if slack < min_slack {
                    min_slack = slack;
                    min_eid = Some(eid);
                    ties = [0; 2];
                }
                if slack == min_slack {
                    ties[usize::from(self.n_tree_node[t])] += 1;
                }
            }
        }
        min_eid.map(|eid| {
            let into_tree = self.n_tree_node[self.e_tgt_id[eid]];
            (eid, min_slack > 0 && ties[usize::from(into_tree)] == 1)
        })
    }

    fn postorder_traversal(&mut self, start_nid: usize) {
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
                self.po_id[nid] = self.post_order;
                self.lowest_po_id[nid] = my_lowest;
                self.post_order += 1;
                if let Some(parent) = stack.last_mut() {
                    parent.3 = parent.3.min(my_lowest);
                }
            }
        }

        self.postorder_stack = stack;
        if self.post_order as usize != self.num_nodes + 1 {
            self.integral_cutvalues = false;
        }
    }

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
        let mut unknown = vec![(0_usize, 0_usize); self.num_nodes];
        for (nid, pending) in unknown.iter_mut().enumerate() {
            let start = self.node_edges_off[nid];
            let end = self.node_edges_off[nid + 1];
            for &eid in &self.node_edges_data[start..end] {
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
                let mut cv = td_weight;

                let start = self.node_edges_off[node];
                let end = self.node_edges_off[node + 1];
                for &eid in &self.node_edges_data[start..end] {
                    if eid == td_id {
                        continue;
                    }
                    let e_weight = self.e_weight[eid];
                    if self.e_tree[eid] {
                        let same_direction =
                            self.e_src_id[eid] == source || self.e_tgt_id[eid] == target;
                        if same_direction {
                            cv -= self.cutvalue[eid] - e_weight;
                        } else {
                            cv += self.cutvalue[eid] - e_weight;
                        }
                    } else if node == source {
                        if self.e_src_id[eid] == node {
                            cv += e_weight;
                        } else {
                            cv -= e_weight;
                        }
                    } else if self.e_src_id[eid] == node {
                        cv -= e_weight;
                    } else {
                        cv += e_weight;
                    }
                }
                self.cutvalue[td_id] = cv;

                for endpoint in [source, target] {
                    unknown[endpoint].0 -= 1;
                    unknown[endpoint].1 ^= td_id;
                }

                node = if source == node { target } else { source };
            }
        }
    }

    fn leave_edge(&self) -> Option<usize> {
        self.tree_edge_ids
            .iter()
            .find(|&&eid| self.e_tree[eid] && self.cutvalue[eid] < FUZZY_ST_ZERO)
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

        let n = self.num_nodes;
        self.head_buf.clear();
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
        for eid in 0..self.num_edges {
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
        if self.num_nodes > 0 {
            self.postorder_traversal(0);
        }
        self.cutvalues();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::org::eclipse::elk::alg::common::networksimplex::{
        NEdge, NGraph, NNode, NetworkSimplex,
    };

    #[test]
    fn flat_network_simplex_matches_ngraph_exactly() {
        for &count in &[1, 6, 20, 45, 80] {
            for &balance in &[false, true] {
                for seed in 0..12u64 {
                    let mut state = seed.wrapping_add(1);
                    let mut edges = Vec::new();
                    let mut graph = NGraph::new();
                    let mut orig_nodes = Vec::with_capacity(count);
                    for _ in 0..count {
                        orig_nodes.push(NNode::of().create(&mut graph));
                    }
                    // Build connected DAG + dangling tree leaves to exercise remove_subtrees.
                    for target in 1..count {
                        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                        let src = (state as usize) % target;
                        let delta = 1 + ((state >> 32) % 3) as i32;
                        let weight = 1.0 + ((state >> 16) % 7) as f64;
                        edges.push((src, target, delta, weight));
                        NEdge::of()
                            .source(orig_nodes[src].clone())
                            .target(orig_nodes[target].clone())
                            .delta(delta)
                            .weight(weight)
                            .create();
                    }
                    // Add extra forward edges on the first 70% of nodes (leaving leaves for pruning).
                    let core = (count * 7) / 10;
                    for s in 0..core {
                        for t in (s + 1)..core {
                            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                            if (state >> 60) < 2 {
                                let delta = 1 + ((state >> 32) % 3) as i32;
                                let weight = 1.0 + ((state >> 16) % 5) as f64;
                                edges.push((s, t, delta, weight));
                                NEdge::of()
                                    .source(orig_nodes[s].clone())
                                    .target(orig_nodes[t].clone())
                                    .delta(delta)
                                    .weight(weight)
                                    .create();
                            }
                        }
                    }

                    let prev_counts = if seed % 3 == 0 {
                        Some(vec![2, 1, 3, 0, 1])
                    } else {
                        None
                    };

                    let mut ref_solver = NetworkSimplex::for_graph(&mut graph);
                    ref_solver
                        .with_java_computation_only()
                        .with_balancing(balance)
                        .with_iteration_limit(200)
                        .with_previous_layering(prev_counts.as_deref())
                        .execute();

                    let expected_layers: Vec<i32> =
                        orig_nodes.iter().map(|n| n.lock().layer).collect();
                    let expected_order: Vec<usize> = graph
                        .nodes
                        .iter()
                        .map(|n| {
                            orig_nodes
                                .iter()
                                .position(|orig| Arc::ptr_eq(orig, n))
                                .unwrap()
                        })
                        .collect();

                    let mut flat = FlatNetworkSimplex::new(count, edges);
                    let res = flat
                        .with_balancing(balance)
                        .with_iteration_limit(200)
                        .with_previous_layering(prev_counts.as_deref())
                        .execute();

                    assert_eq!(
                        res.layers, expected_layers,
                        "layer mismatch count={count} balance={balance} seed={seed}"
                    );
                    assert_eq!(
                        res.node_order, expected_order,
                        "node_order mismatch count={count} balance={balance} seed={seed}"
                    );
                }
            }
        }
    }

    #[test]
    fn flat_network_simplex_matches_java_pivots_on_long_paths() {
        use crate::org::eclipse::elk::alg::common::networksimplex::network_simplex::tests::integral_graph;
        for placer in [false, true] {
            for count in [30, 90, 200] {
                for seed in 0..8u64 {
                    let mut graph = integral_graph(count, seed, placer);
                    let originals = graph.nodes.clone();
                    let index =
                        |node: &crate::org::eclipse::elk::alg::common::networksimplex::NNodeRef| {
                            originals
                                .iter()
                                .position(|original| Arc::ptr_eq(original, node))
                                .unwrap()
                        };
                    let mut edges = Vec::new();
                    for node in &originals {
                        for edge in node.lock().outgoing_edges().clone() {
                            let edge = edge.lock();
                            edges.push((
                                index(&edge.source()),
                                index(&edge.target()),
                                edge.delta,
                                edge.weight,
                            ));
                        }
                    }
                    let mut java = NetworkSimplex::for_graph(&mut graph);
                    java.with_java_computation_only().execute();
                    let expected: Vec<i32> =
                        originals.iter().map(|node| node.lock().layer).collect();
                    let result = FlatNetworkSimplex::new(originals.len(), edges).execute();
                    assert_eq!(
                        result.layers, expected,
                        "placer={placer} count={count} seed={seed}"
                    );
                }
            }
        }
    }
}
