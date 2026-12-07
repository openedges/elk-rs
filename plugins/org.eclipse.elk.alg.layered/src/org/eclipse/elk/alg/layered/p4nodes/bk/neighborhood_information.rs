use std::sync::Arc;

use rustc_hash::FxHashMap;

use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;

use crate::org::eclipse::elk::alg::layered::graph::{LEdgeRef, LGraph, LNodeRef, NodeType};
use crate::org::eclipse::elk::alg::layered::options::LayeredOptions;

/// Compact flat edge record used by Brandes & Koepf node placement (zero locks after build).
#[derive(Clone, Copy)]
pub struct BKFlatEdge {
    pub src_node: u32,
    pub tgt_node: u32,
    /// `position.y` of the source port. Java adds position and anchor one after the other in
    /// every formula (`a + port.getPosition().y + port.getAnchor().y`), so the two stay apart:
    /// a sum computed up front rounds differently.
    pub src_port_pos_y: f64,
    pub src_port_anchor_y: f64,
    pub tgt_port_pos_y: f64,
    pub tgt_port_anchor_y: f64,
    pub is_self_loop: bool,
    pub is_in_layer: bool,
    pub prio_straightness: i32,
}

#[derive(Default)]
pub struct NeighborhoodInformation {
    pub node_count: usize,
    pub layer_count: usize,
    pub layer_index: Vec<usize>,
    /// Contiguous node ID range for layer `l` is `layer_offsets[l]..layer_offsets[l + 1]`.
    pub layer_offsets: Vec<usize>,
    pub node_layer: Vec<usize>,
    pub node_index: Vec<usize>,
    pub nodes_by_id: Vec<LNodeRef>,
    pub node_type: Vec<NodeType>,
    pub node_size_y: Vec<f64>,
    pub node_margin_top: Vec<f64>,
    pub node_margin_bottom: Vec<f64>,
    pub node_has_individual_spacing: Vec<bool>,
    /// Deduplicated flat edge table.
    pub edges: Vec<BKFlatEdge>,
    /// Per-node incoming edge IDs CSR (exact port -> incoming_edges order).
    pub node_in_off: Vec<usize>,
    pub node_in_edges: Vec<u32>,
    /// Per-node outgoing edge IDs CSR (exact port -> outgoing_edges order).
    pub node_out_off: Vec<usize>,
    pub node_out_edges: Vec<u32>,
    /// Per-node connected edge IDs CSR (exact port -> incoming then outgoing order, matching `LNode::connected_edges`).
    pub node_conn_off: Vec<usize>,
    pub node_conn_edges: Vec<u32>,
    /// Filtered & sorted `(neighbor_node_id, edge_id)` CSR per node.
    pub left_neighbors_off: Vec<usize>,
    pub left_neighbors_data: Vec<(u32, u32)>,
    pub right_neighbors_off: Vec<usize>,
    pub right_neighbors_data: Vec<(u32, u32)>,
}

impl NeighborhoodInformation {
    pub fn build_for(graph: &mut LGraph) -> Self {
        let layers = graph.layers();
        let layer_count = layers.len();

        let mut layer_offsets = Vec::with_capacity(layer_count + 1);
        layer_offsets.push(0);
        let mut layer_nodes_all: Vec<LNodeRef> = Vec::new();
        for (layer_idx, layer) in layers.iter().enumerate() {
            let mut layer_guard = layer.lock();
            layer_guard.graph_element().id = layer_idx as i32;
            layer_nodes_all.extend(layer_guard.nodes().iter().cloned());
            layer_offsets.push(layer_nodes_all.len());
        }

        let node_count = layer_nodes_all.len();
        let layer_index: Vec<usize> = (0..layer_count).collect();
        let mut node_layer = vec![0usize; node_count];
        let mut node_index = vec![0usize; node_count];
        let mut node_type = Vec::with_capacity(node_count);
        let mut node_size_y = Vec::with_capacity(node_count);
        let mut node_margin_top = Vec::with_capacity(node_count);
        let mut node_margin_bottom = Vec::with_capacity(node_count);
        let mut node_has_individual_spacing = Vec::with_capacity(node_count);

        let mut port_info: FxHashMap<usize, (u32, f64, f64)> =
            FxHashMap::with_capacity_and_hasher(node_count * 2, Default::default());

        // Temporary per-node port edge lists collected in the same single node/port lock pass.
        // We store `(edge_ref, is_outgoing)` in exact `connected_edges()` order (`port -> incoming, outgoing`).
        let mut node_conn_off = Vec::with_capacity(node_count + 1);
        let mut node_in_off = Vec::with_capacity(node_count + 1);
        let mut node_out_off = Vec::with_capacity(node_count + 1);
        node_conn_off.push(0);
        node_in_off.push(0);
        node_out_off.push(0);
        let mut raw_conn: Vec<(LEdgeRef, bool)> = Vec::with_capacity(node_count * 4);
        let mut raw_in: Vec<LEdgeRef> = Vec::with_capacity(node_count * 2);
        let mut raw_out: Vec<LEdgeRef> = Vec::with_capacity(node_count * 2);

        for (l_idx, win) in layer_offsets.windows(2).enumerate() {
            let start = win[0];
            let end = win[1];
            for (local_idx, uid) in (start..end).enumerate() {
                node_layer[uid] = l_idx;
                node_index[uid] = local_idx;
                let node = &layer_nodes_all[uid];
                let mut node_guard = node.lock();
                node_guard.shape().graph_element().id = uid as i32;
                let nt = node_guard.node_type();
                let sy = node_guard.shape().size_ref().y;
                let mt = node_guard.margin().top;
                let mb = node_guard.margin().bottom;
                let has_ind = node_guard
                    .shape()
                    .graph_element()
                    .properties()
                    .has_property(CoreOptions::SPACING_INDIVIDUAL);
                node_type.push(nt);
                node_size_y.push(sy);
                node_margin_top.push(mt);
                node_margin_bottom.push(mb);
                node_has_individual_spacing.push(has_ind);

                for port in node_guard.ports() {
                    let port_ptr = Arc::as_ptr(port) as usize;
                    let mut port_guard = port.lock();
                    let pos_y = port_guard.shape().position_ref().y;
                    let anchor_y = port_guard.anchor_ref().y;
                    port_info.insert(port_ptr, (uid as u32, pos_y, anchor_y));
                    for e in port_guard.incoming_edges() {
                        raw_conn.push((e.clone(), false));
                        raw_in.push(e.clone());
                    }
                    for e in port_guard.outgoing_edges() {
                        raw_conn.push((e.clone(), true));
                        raw_out.push(e.clone());
                    }
                }
                node_conn_off.push(raw_conn.len());
                node_in_off.push(raw_in.len());
                node_out_off.push(raw_out.len());
            }
        }

        // Deduplicate all incident edges into flat `edges` table (1 lock per unique edge).
        let est_edges = raw_out.len().max(raw_in.len());
        let mut edge_ptr_to_id: FxHashMap<usize, u32> =
            FxHashMap::with_capacity_and_hasher(est_edges, Default::default());
        let mut edges: Vec<BKFlatEdge> = Vec::with_capacity(est_edges);

        let mut intern_edge = |edge: &LEdgeRef| -> u32 {
            let ptr = Arc::as_ptr(edge) as usize;
            if let Some(&id) = edge_ptr_to_id.get(&ptr) {
                return id;
            }
            let (src_port, tgt_port, prio) = {
                let eg = edge.lock();
                (
                    eg.source(),
                    eg.target(),
                    eg.get_property(LayeredOptions::PRIORITY_STRAIGHTNESS)
                        .unwrap_or(0),
                )
            };
            let (src_node, src_port_pos_y, src_port_anchor_y) = src_port
                .as_ref()
                .and_then(|p| port_info.get(&(Arc::as_ptr(p) as usize)).copied())
                .unwrap_or((u32::MAX, 0.0, 0.0));
            let (tgt_node, tgt_port_pos_y, tgt_port_anchor_y) = tgt_port
                .as_ref()
                .and_then(|p| port_info.get(&(Arc::as_ptr(p) as usize)).copied())
                .unwrap_or((u32::MAX, 0.0, 0.0));
            let is_self_loop = src_node != u32::MAX && src_node == tgt_node;
            let is_in_layer = !is_self_loop
                && src_node != u32::MAX
                && tgt_node != u32::MAX
                && node_layer[src_node as usize] == node_layer[tgt_node as usize];
            let id = edges.len() as u32;
            edges.push(BKFlatEdge {
                src_node,
                tgt_node,
                src_port_pos_y,
                src_port_anchor_y,
                tgt_port_pos_y,
                tgt_port_anchor_y,
                is_self_loop,
                is_in_layer,
                prio_straightness: prio,
            });
            edge_ptr_to_id.insert(ptr, id);
            id
        };

        let mut node_conn_edges = Vec::with_capacity(raw_conn.len());
        for (edge, _) in &raw_conn {
            node_conn_edges.push(intern_edge(edge));
        }
        let mut node_in_edges = Vec::with_capacity(raw_in.len());
        for edge in &raw_in {
            node_in_edges.push(intern_edge(edge));
        }
        let mut node_out_edges = Vec::with_capacity(raw_out.len());
        for edge in &raw_out {
            node_out_edges.push(intern_edge(edge));
        }

        // Build filtered & sorted left/right neighbor CSRs (zero locks).
        let mut left_neighbors_off = Vec::with_capacity(node_count + 1);
        let mut left_neighbors_data: Vec<(u32, u32)> = Vec::with_capacity(raw_in.len());
        let mut right_neighbors_off = Vec::with_capacity(node_count + 1);
        let mut right_neighbors_data: Vec<(u32, u32)> = Vec::with_capacity(raw_out.len());
        left_neighbors_off.push(0);
        right_neighbors_off.push(0);

        let mut tmp: Vec<(u32, u32)> = Vec::new();
        for uid in 0..node_count {
            // Right neighbors (outgoing edges)
            tmp.clear();
            let mut max_prio = 0;
            for &eid in &node_out_edges[node_out_off[uid]..node_out_off[uid + 1]] {
                let e = edges[eid as usize];
                if e.is_self_loop || e.is_in_layer {
                    continue;
                }
                if e.prio_straightness > max_prio {
                    max_prio = e.prio_straightness;
                    tmp.clear();
                }
                if e.prio_straightness == max_prio && (e.tgt_node as usize) < node_count {
                    tmp.push((e.tgt_node, eid));
                }
            }
            if tmp.len() > 1 {
                tmp.sort_by(|a, b| node_index[a.0 as usize].cmp(&node_index[b.0 as usize]));
            }
            right_neighbors_data.extend_from_slice(&tmp);
            right_neighbors_off.push(right_neighbors_data.len());

            // Left neighbors (incoming edges)
            tmp.clear();
            let mut max_prio = 0;
            for &eid in &node_in_edges[node_in_off[uid]..node_in_off[uid + 1]] {
                let e = edges[eid as usize];
                if e.is_self_loop || e.is_in_layer {
                    continue;
                }
                if e.prio_straightness > max_prio {
                    max_prio = e.prio_straightness;
                    tmp.clear();
                }
                if e.prio_straightness == max_prio && (e.src_node as usize) < node_count {
                    tmp.push((e.src_node, eid));
                }
            }
            if tmp.len() > 1 {
                tmp.sort_by(|a, b| node_index[a.0 as usize].cmp(&node_index[b.0 as usize]));
            }
            left_neighbors_data.extend_from_slice(&tmp);
            left_neighbors_off.push(left_neighbors_data.len());
        }

        NeighborhoodInformation {
            node_count,
            layer_count,
            layer_index,
            layer_offsets,
            node_layer,
            node_index,
            nodes_by_id: layer_nodes_all,
            node_type,
            node_size_y,
            node_margin_top,
            node_margin_bottom,
            node_has_individual_spacing,
            edges,
            node_in_off,
            node_in_edges,
            node_out_off,
            node_out_edges,
            node_conn_off,
            node_conn_edges,
            left_neighbors_off,
            left_neighbors_data,
            right_neighbors_off,
            right_neighbors_data,
        }
    }

    #[inline]
    pub fn layer_range(&self, layer_idx: usize) -> std::ops::Range<usize> {
        self.layer_offsets[layer_idx]..self.layer_offsets[layer_idx + 1]
    }

    #[inline]
    pub fn layer_size(&self, layer_idx: usize) -> usize {
        self.layer_offsets[layer_idx + 1] - self.layer_offsets[layer_idx]
    }

    #[inline]
    pub fn left_neighbors(&self, uid: usize) -> &[(u32, u32)] {
        &self.left_neighbors_data[self.left_neighbors_off[uid]..self.left_neighbors_off[uid + 1]]
    }

    #[inline]
    pub fn right_neighbors(&self, uid: usize) -> &[(u32, u32)] {
        &self.right_neighbors_data[self.right_neighbors_off[uid]..self.right_neighbors_off[uid + 1]]
    }

    #[inline]
    pub fn in_edges(&self, uid: usize) -> &[u32] {
        &self.node_in_edges[self.node_in_off[uid]..self.node_in_off[uid + 1]]
    }

    #[inline]
    pub fn out_edges(&self, uid: usize) -> &[u32] {
        &self.node_out_edges[self.node_out_off[uid]..self.node_out_off[uid + 1]]
    }

    #[inline]
    pub fn conn_edges(&self, uid: usize) -> &[u32] {
        &self.node_conn_edges[self.node_conn_off[uid]..self.node_conn_off[uid + 1]]
    }

    #[inline]
    pub fn upper_neighbor(&self, uid: usize) -> Option<usize> {
        if self.node_index[uid] > 0 {
            Some(uid - 1)
        } else {
            None
        }
    }

    #[inline]
    pub fn lower_neighbor(&self, uid: usize) -> Option<usize> {
        let l = self.node_layer[uid];
        if self.node_index[uid] + 1 < self.layer_size(l) {
            Some(uid + 1)
        } else {
            None
        }
    }

    /// Finds the first edge connecting `source` and `target` in exact `edge_between` order.
    #[inline]
    pub fn edge_between(&self, source: usize, target: usize) -> Option<u32> {
        let src = source as u32;
        let tgt = target as u32;
        for &eid in self.conn_edges(source) {
            let e = self.edges[eid as usize];
            if (e.src_node == src && e.tgt_node == tgt)
                || (e.src_node == tgt && e.tgt_node == src)
            {
                return Some(eid);
            }
        }
        for &eid in self.conn_edges(target) {
            let e = self.edges[eid as usize];
            if (e.src_node == src && e.tgt_node == tgt)
                || (e.src_node == tgt && e.tgt_node == src)
            {
                return Some(eid);
            }
        }
        None
    }

    pub fn cleanup(&mut self) {
        self.layer_index.clear();
        self.layer_offsets.clear();
        self.node_layer.clear();
        self.node_index.clear();
        self.nodes_by_id.clear();
        self.node_type.clear();
        self.node_size_y.clear();
        self.node_margin_top.clear();
        self.node_margin_bottom.clear();
        self.node_has_individual_spacing.clear();
        self.edges.clear();
        self.node_in_off.clear();
        self.node_in_edges.clear();
        self.node_out_off.clear();
        self.node_out_edges.clear();
        self.node_conn_off.clear();
        self.node_conn_edges.clear();
        self.left_neighbors_off.clear();
        self.left_neighbors_data.clear();
        self.right_neighbors_off.clear();
        self.right_neighbors_data.clear();
        self.node_count = 0;
        self.layer_count = 0;
    }
}
