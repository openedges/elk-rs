use std::collections::VecDeque;
use std::sync::Arc;

use rustc_hash::FxHashMap;

use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

use crate::org::eclipse::elk::alg::layered::graph::{ArenaSync, LNodeRef, NodeType};
use crate::org::eclipse::elk::alg::layered::options::InternalProperties;
use crate::org::eclipse::elk::alg::layered::p3order::barycenter_heuristic::BarycenterState;
use crate::org::eclipse::elk::alg::layered::p3order::counting::IInitializable;
use crate::org::eclipse::elk::alg::layered::p3order::cross_min_snapshot::CrossMinSnapshot;

pub struct ForsterConstraintResolver {
    constraints_between_non_dummies: bool,
    /// Map from layout-unit owner `Arc::as_ptr` to `(layer_index, node_index)` members
    /// in traversal order (populated once during `init_at_node_level`).
    layout_units_by_ptr: FxHashMap<usize, Vec<(usize, usize)>>,
    /// Upgraded `IN_LAYER_SUCCESSOR_CONSTRAINTS` captured once during `init_at_node_level`.
    raw_successors: Vec<Vec<Vec<LNodeRef>>>,
    /// Cached `NodeType` per `(layer_index, node_index)`.
    node_types: Vec<Vec<NodeType>>,
    /// Lazily compiled per-layer flat constraint tables.
    layer_cache: Vec<LayerConstraintCache>,
    has_any_layout_units: bool,
    has_any_successors: bool,
    pub barycenter_states: Vec<Vec<Option<BarycenterState>>>,
    snapshot: Option<Arc<CrossMinSnapshot>>,
    arena_sync: Option<Arc<ArenaSync>>,

    // Reusable per-call scratch buffers (zero steady-state allocations).
    group_arena: Vec<FlatGroup>,
    active_group_count: usize,
    groups_buf: Vec<u32>,
    pos_to_ni_buf: Vec<usize>,
    ni_to_gid_buf: Vec<u32>,
    group_pos_buf: Vec<usize>,
    active_groups_buf: VecDeque<u32>,
    perm_buf: Vec<u32>,
}

type ConstraintGroupId = u32;

enum LayerConstraintCache {
    Unbuilt,
    Empty,
    Active(ResolvedLayerCache),
}

struct ResolvedLayerCache {
    /// For each `node_index` in the layer, its in-layer successor `node_index` values.
    successors: Vec<Vec<u32>>,
    /// For each `node_index` in the layer (only populated for `NodeType::Normal` nodes),
    /// the in-layer `node_index` members belonging to its layout unit.
    layout_unit_members: Vec<Vec<u32>>,
    has_any_successors: bool,
    has_any_normal_successors: bool,
    has_any_layout_unit_pairs: bool,
}

#[derive(Default)]
struct FlatGroup {
    /// Initial positions `pos` in the input `nodes` slice at the start of the pass.
    nodes: Vec<u32>,
    barycenter: Option<f64>,
    outgoing: Vec<ConstraintGroupId>,
    /// Stored in push order; iterated in `.rev()` to match Java/original `insert(0, pred)` LIFO order.
    incoming: Vec<ConstraintGroupId>,
    incoming_count: usize,
}

impl FlatGroup {
    #[inline]
    fn reset_singleton(&mut self, pos: u32, barycenter: Option<f64>) {
        self.nodes.clear();
        self.nodes.push(pos);
        self.barycenter = barycenter;
        self.outgoing.clear();
        self.incoming.clear();
        self.incoming_count = 0;
    }

    #[inline]
    fn reset_empty(&mut self, barycenter: Option<f64>) {
        self.nodes.clear();
        self.barycenter = barycenter;
        self.outgoing.clear();
        self.incoming.clear();
        self.incoming_count = 0;
    }
}

impl ForsterConstraintResolver {
    pub fn new(
        _current_node_order: &[Vec<LNodeRef>],
        constraints_between_non_dummies: bool,
    ) -> Self {
        ForsterConstraintResolver {
            constraints_between_non_dummies,
            layout_units_by_ptr: FxHashMap::default(),
            raw_successors: Vec::new(),
            node_types: Vec::new(),
            layer_cache: Vec::new(),
            has_any_layout_units: false,
            has_any_successors: false,
            barycenter_states: Vec::new(),
            snapshot: None,
            arena_sync: None,
            group_arena: Vec::new(),
            active_group_count: 0,
            groups_buf: Vec::new(),
            pos_to_ni_buf: Vec::new(),
            ni_to_gid_buf: Vec::new(),
            group_pos_buf: Vec::new(),
            active_groups_buf: VecDeque::new(),
            perm_buf: Vec::new(),
        }
    }

    pub fn set_snapshot(&mut self, snapshot: Arc<CrossMinSnapshot>) {
        self.snapshot = Some(snapshot);
        for cache in &mut self.layer_cache {
            *cache = LayerConstraintCache::Unbuilt;
        }
    }

    pub fn set_arena_sync(&mut self, sync: Arc<ArenaSync>) {
        self.arena_sync = Some(sync);
    }

    #[inline]
    fn snap_node_id(&self, node: &LNodeRef) -> usize {
        if let Some(ref snap) = self.snapshot {
            snap.node_id(node) as usize
        } else {
            node_id(node)
        }
    }

    #[inline]
    fn snap_layer_index(&self, node: &LNodeRef) -> usize {
        if let Some(ref snap) = self.snapshot {
            snap.node_layer_index(node) as usize
        } else {
            layer_index(node)
        }
    }

    pub(crate) fn can_reorder(&self) -> bool {
        self.has_any_layout_units || self.has_any_successors
    }

    pub fn process_constraints(&mut self, nodes: &mut [LNodeRef]) {
        self.process_constraints_with_indexed(nodes, None);
    }

    pub(crate) fn process_constraints_with_indexed(
        &mut self,
        nodes: &mut [LNodeRef],
        mut indexed: Option<&mut [u32]>,
    ) {
        if nodes.len() <= 1 || !self.can_reorder() {
            return;
        }
        let layer_idx = if let (Some(ids), Some(ref snap)) = (indexed.as_deref(), &self.snapshot) {
            snap.node_layer_of(ids[0]) as usize
        } else {
            self.snap_layer_index(&nodes[0])
        };
        if layer_idx >= self.layer_cache.len() {
            return;
        }
        self.ensure_layer_cache(layer_idx);
        if matches!(self.layer_cache[layer_idx], LayerConstraintCache::Empty) {
            return;
        }

        if self.constraints_between_non_dummies {
            self.process_constraints_internal(layer_idx, nodes, indexed.as_deref_mut(), true);
        }
        self.process_constraints_internal(layer_idx, nodes, indexed, false);
    }

    fn ensure_layer_cache(&mut self, layer_idx: usize) {
        if !matches!(self.layer_cache[layer_idx], LayerConstraintCache::Unbuilt) {
            return;
        }
        let layer_len = self.barycenter_states[layer_idx].len();
        if layer_len <= 1 {
            self.layer_cache[layer_idx] = LayerConstraintCache::Empty;
            return;
        }

        let mut successors: Vec<Vec<u32>> = vec![Vec::new(); layer_len];
        let mut has_any_successors = false;
        let mut has_any_normal_successors = false;

        if self.has_any_successors {
            for (ni, succ_slot) in successors.iter_mut().enumerate().take(layer_len) {
                let raw = &self.raw_successors[layer_idx][ni];
                if raw.is_empty() {
                    continue;
                }
                let src_is_normal = self.node_types[layer_idx][ni] == NodeType::Normal;
                let mut resolved = Vec::with_capacity(raw.len());
                for succ in raw {
                    let sli = self.snap_layer_index(succ);
                    let sni = self.snap_node_id(succ);
                    if sli == layer_idx && sni < layer_len {
                        resolved.push(sni as u32);
                        has_any_successors = true;
                        if src_is_normal && self.node_types[layer_idx][sni] == NodeType::Normal {
                            has_any_normal_successors = true;
                        }
                    }
                }
                *succ_slot = resolved;
            }
        }

        let mut layout_unit_members: Vec<Vec<u32>> = vec![Vec::new(); layer_len];
        let mut normal_nodes_with_layout_units = 0usize;
        if self.has_any_layout_units {
            for (ni, member_slot) in layout_unit_members.iter_mut().enumerate().take(layer_len) {
                if self.node_types[layer_idx][ni] != NodeType::Normal {
                    continue;
                }
                let Some(state) = self.barycenter_states[layer_idx][ni].as_ref() else {
                    continue;
                };
                let key = node_ptr_id(&state.node);
                if let Some(members) = self.layout_units_by_ptr.get(&key) {
                    let mut in_layer = Vec::with_capacity(members.len());
                    for &(mli, mni) in members {
                        if mli == layer_idx && mni < layer_len {
                            in_layer.push(mni as u32);
                        }
                    }
                    if !in_layer.is_empty() {
                        normal_nodes_with_layout_units += 1;
                        *member_slot = in_layer;
                    }
                }
            }
        }
        let has_any_layout_unit_pairs = normal_nodes_with_layout_units >= 2;

        if !has_any_successors && !has_any_layout_unit_pairs {
            self.layer_cache[layer_idx] = LayerConstraintCache::Empty;
        } else {
            self.layer_cache[layer_idx] = LayerConstraintCache::Active(ResolvedLayerCache {
                successors,
                layout_unit_members,
                has_any_successors,
                has_any_normal_successors,
                has_any_layout_unit_pairs,
            });
        }
    }

    #[inline]
    fn alloc_empty_group(&mut self, barycenter: Option<f64>) -> ConstraintGroupId {
        let gid = self.active_group_count;
        self.active_group_count += 1;
        if gid < self.group_arena.len() {
            self.group_arena[gid].reset_empty(barycenter);
        } else {
            let mut g = FlatGroup::default();
            g.reset_empty(barycenter);
            self.group_arena.push(g);
        }
        gid as ConstraintGroupId
    }

    fn process_constraints_internal(
        &mut self,
        layer_idx: usize,
        nodes: &mut [LNodeRef],
        indexed: Option<&mut [u32]>,
        only_between_normal_nodes: bool,
    ) {
        let (has_any_successors, has_any_normal_successors, has_any_layout_unit_pairs) =
            match &self.layer_cache[layer_idx] {
                LayerConstraintCache::Active(c) => (
                    c.has_any_successors,
                    c.has_any_normal_successors,
                    c.has_any_layout_unit_pairs,
                ),
                _ => return,
            };

        if only_between_normal_nodes && !has_any_normal_successors {
            return;
        }
        if !only_between_normal_nodes && !has_any_successors && !has_any_layout_unit_pairs {
            return;
        }

        let len = nodes.len();
        let layer_len = self.barycenter_states[layer_idx].len();

        // Map each current position `pos` in `0..len` to its `node_index` in `0..layer_len`,
        // and build the reverse map `ni -> singleton group id` (which equals `pos as u32`).
        self.pos_to_ni_buf.clear();
        self.pos_to_ni_buf.reserve(len);
        self.ni_to_gid_buf.clear();
        self.ni_to_gid_buf.resize(layer_len, u32::MAX);
        self.active_group_count = 0;

        let mut groups = std::mem::take(&mut self.groups_buf);
        groups.clear();
        groups.reserve(len);

        if let (Some(ids), Some(ref snap)) = (indexed.as_deref(), &self.snapshot) {
            for (pos, &flat_id) in ids.iter().enumerate() {
                let ni = snap.node_graph_id_of(flat_id) as usize;
                self.pos_to_ni_buf.push(ni);
                let bary = self.barycenter_states[layer_idx]
                    .get(ni)
                    .and_then(|s| s.as_ref())
                    .and_then(|s| s.barycenter);
                let gid = alloc_singleton_group(
                    &mut self.group_arena,
                    &mut self.active_group_count,
                    pos as u32,
                    bary,
                );
                if ni < layer_len {
                    self.ni_to_gid_buf[ni] = gid;
                }
                groups.push(gid);
            }
        } else {
            for (pos, node) in nodes.iter().enumerate() {
                let ni = self.snap_node_id(node);
                self.pos_to_ni_buf.push(ni);
                let bary = self.barycenter_states[layer_idx]
                    .get(ni)
                    .and_then(|s| s.as_ref())
                    .and_then(|s| s.barycenter);
                let gid = alloc_singleton_group(
                    &mut self.group_arena,
                    &mut self.active_group_count,
                    pos as u32,
                    bary,
                );
                if ni < layer_len {
                    self.ni_to_gid_buf[ni] = gid;
                }
                groups.push(gid);
            }
        }

        let trace = ElkTrace::global().forster_groups
            && nodes
                .iter()
                .any(|node| node.lock().to_string().contains("pumpOutletPressure"));
        if trace {
            eprintln!(
                "crossmin: forster start only_between_normal_nodes={} groups=[{}]",
                only_between_normal_nodes,
                format_group_list(self, nodes, &groups)
            );
        }

        let has_any_edges =
            self.build_constraints_graph(layer_idx, len, only_between_normal_nodes, trace, nodes, &groups);
        if !has_any_edges {
            self.groups_buf = groups;
            return;
        }

        let mut any_merged = false;
        while let Some((first, second)) = self.find_violated_constraint(&groups) {
            any_merged = true;
            if trace {
                eprintln!(
                    "crossmin: forster violated first={} second={}",
                    format_group(self, nodes, first),
                    format_group(self, nodes, second)
                );
            }
            self.handle_violated_constraint(first, second, &mut groups);
            if trace {
                eprintln!(
                    "crossmin: forster after_merge groups=[{}]",
                    format_group_list(self, nodes, &groups)
                );
            }
        }

        if any_merged {
            let mut perm = std::mem::take(&mut self.perm_buf);
            perm.clear();
            perm.reserve(len);
            let mut is_identity = true;

            for &gid in &groups {
                let group = &self.group_arena[gid as usize];
                let group_barycenter = group.barycenter;
                for &pos in &group.nodes {
                    if pos as usize != perm.len() {
                        is_identity = false;
                    }
                    perm.push(pos);
                    let ni = self.pos_to_ni_buf[pos as usize];
                    if let Some(state) = self.barycenter_states[layer_idx]
                        .get_mut(ni)
                        .and_then(|o| o.as_mut())
                    {
                        state.barycenter = group_barycenter;
                    }
                }
            }

            if !is_identity && perm.len() == len {
                let mut indexed_opt = indexed;
                for start in 0..perm.len() {
                    let mut position = start;
                    while perm[position] as usize != start {
                        let source = perm[position] as usize;
                        if let Some(ids) = indexed_opt.as_deref_mut() {
                            ids.swap(position, source);
                        }
                        nodes.swap(position, source);
                        perm[position] = position as u32;
                        position = source;
                    }
                    perm[position] = position as u32;
                }
            }
            self.perm_buf = perm;
        }

        self.groups_buf = groups;
    }

    fn build_constraints_graph(
        &mut self,
        layer_idx: usize,
        len: usize,
        only_between_normal_nodes: bool,
        trace: bool,
        nodes: &[LNodeRef],
        groups: &[ConstraintGroupId],
    ) -> bool {
        let LayerConstraintCache::Active(ref cache) = self.layer_cache[layer_idx] else {
            return false;
        };
        let node_types = &self.node_types[layer_idx];
        let check_successors = if only_between_normal_nodes {
            cache.has_any_normal_successors
        } else {
            cache.has_any_successors
        };
        let check_layout_units = !only_between_normal_nodes && cache.has_any_layout_unit_pairs;

        let mut has_any_edges = false;
        let mut last_normal_ni: Option<usize> = None;

        for pos in 0..len {
            let gid = pos as ConstraintGroupId;
            let ni = self.pos_to_ni_buf[pos];
            if ni >= node_types.len() {
                continue;
            }
            let node_type = node_types[ni];
            if only_between_normal_nodes && node_type != NodeType::Normal {
                continue;
            }

            if check_successors {
                let succs = &cache.successors[ni];
                for &succ_ni_u32 in succs {
                    let succ_ni = succ_ni_u32 as usize;
                    if only_between_normal_nodes && node_types[succ_ni] != NodeType::Normal {
                        continue;
                    }
                    let succ_gid = self.ni_to_gid_buf[succ_ni];
                    if succ_gid == u32::MAX {
                        continue;
                    }
                    self.group_arena[gid as usize].outgoing.push(succ_gid);
                    self.group_arena[succ_gid as usize].incoming_count += 1;
                    has_any_edges = true;
                }
            }

            if check_layout_units && node_type == NodeType::Normal {
                if let Some(last_ni) = last_normal_ni {
                    let last_members = &cache.layout_unit_members[last_ni];
                    let curr_members = &cache.layout_unit_members[ni];
                    if !last_members.is_empty() && !curr_members.is_empty() {
                        for &last_u in last_members {
                            let last_gid = self.ni_to_gid_buf[last_u as usize];
                            if last_gid == u32::MAX {
                                continue;
                            }
                            for &curr_u in curr_members {
                                let curr_gid = self.ni_to_gid_buf[curr_u as usize];
                                if curr_gid == u32::MAX {
                                    continue;
                                }
                                self.group_arena[last_gid as usize].outgoing.push(curr_gid);
                                self.group_arena[curr_gid as usize].incoming_count += 1;
                                has_any_edges = true;
                            }
                        }
                    }
                }
                last_normal_ni = Some(ni);
            }
        }

        if trace {
            for &gid in groups {
                let g = &self.group_arena[gid as usize];
                let outgoing = g
                    .outgoing
                    .iter()
                    .map(|&target| format_group(self, nodes, target))
                    .collect::<Vec<_>>()
                    .join(", ");
                eprintln!(
                    "crossmin: forster graph group={} incoming_count={} outgoing=[{}]",
                    format_group(self, nodes, gid),
                    g.incoming_count,
                    outgoing
                );
            }
        }

        has_any_edges
    }

    fn find_violated_constraint(
        &mut self,
        groups: &[ConstraintGroupId],
    ) -> Option<(ConstraintGroupId, ConstraintGroupId)> {
        let mut active_groups = std::mem::take(&mut self.active_groups_buf);
        active_groups.clear();

        let mut group_pos = std::mem::take(&mut self.group_pos_buf);
        if group_pos.len() < self.active_group_count {
            group_pos.resize(self.active_group_count, 0);
        }

        for (index, &gid) in groups.iter().enumerate() {
            let idx = gid as usize;
            group_pos[idx] = index;
            let group = &mut self.group_arena[idx];
            group.incoming.clear();
            if !group.outgoing.is_empty() && group.incoming_count == 0 {
                active_groups.push_back(gid);
            }
        }

        let mut result = None;
        while let Some(gid) = active_groups.pop_front() {
            let idx = gid as usize;
            let group_bary = self.group_arena[idx].barycenter.unwrap_or(0.0);
            let group_bary_f32 = group_bary as f32;
            let group_index = group_pos[idx];

            // Iterate in reverse to preserve the exact LIFO order of `insert(0, pred)`.
            let incoming_len = self.group_arena[idx].incoming.len();
            if incoming_len > 0 {
                let mut found = None;
                for rev_i in (0..incoming_len).rev() {
                    let pred_gid = self.group_arena[idx].incoming[rev_i];
                    let pred_idx = pred_gid as usize;
                    let pred_bary = self.group_arena[pred_idx].barycenter.unwrap_or(0.0);
                    // Java compares via .floatValue() (f32 truncation)
                    if (pred_bary as f32) == group_bary_f32 {
                        if group_pos[pred_idx] > group_index {
                            found = Some((pred_gid, gid));
                            break;
                        }
                    } else if pred_bary > group_bary {
                        found = Some((pred_gid, gid));
                        break;
                    }
                }
                if found.is_some() {
                    result = found;
                    break;
                }
            }

            let outgoing_len = self.group_arena[idx].outgoing.len();
            for out_i in 0..outgoing_len {
                let succ_gid = self.group_arena[idx].outgoing[out_i];
                let succ = &mut self.group_arena[succ_gid as usize];
                succ.incoming.push(gid);
                if succ.incoming_count == succ.incoming.len() {
                    active_groups.push_back(succ_gid);
                }
            }
        }

        self.active_groups_buf = active_groups;
        self.group_pos_buf = group_pos;
        result
    }

    fn handle_violated_constraint(
        &mut self,
        first: ConstraintGroupId,
        second: ConstraintGroupId,
        groups: &mut Vec<ConstraintGroupId>,
    ) {
        let new_group = self.merge_groups(first, second);
        let new_barycenter = self.group_arena[new_group as usize].barycenter.unwrap_or(0.0);

        let mut already_inserted = false;
        let mut index = 0usize;
        while index < groups.len() {
            let group = groups[index];
            if group == first || group == second {
                groups.remove(index);
                continue;
            }

            let group_barycenter = self.group_arena[group as usize].barycenter.unwrap_or(0.0);
            if !already_inserted && group_barycenter > new_barycenter {
                groups.insert(index, new_group);
                already_inserted = true;
                continue;
            }

            let g = &mut self.group_arena[group as usize];
            if !g.outgoing.is_empty() {
                let first_removed = remove_group(&mut g.outgoing, first);
                let second_removed = remove_group(&mut g.outgoing, second);
                if first_removed || second_removed {
                    g.outgoing.push(new_group);
                    self.group_arena[new_group as usize].incoming_count += 1;
                }
            }
            index += 1;
        }

        if !already_inserted {
            groups.push(new_group);
        }
    }

    fn merge_groups(
        &mut self,
        group1: ConstraintGroupId,
        group2: ConstraintGroupId,
    ) -> ConstraintGroupId {
        let g1 = group1 as usize;
        let g2 = group2 as usize;

        let b1 = self.group_arena[g1].barycenter;
        let b2 = self.group_arena[g2].barycenter;
        let barycenter = match (b1, b2) {
            (Some(b1), Some(b2)) => Some((b1 + b2) / 2.0),
            (Some(b1), None) => Some(b1),
            (None, Some(b2)) => Some(b2),
            _ => None,
        };

        let new_gid = self.alloc_empty_group(barycenter);
        let new_idx = new_gid as usize;

        // Reuse the target slot's existing Vec allocations via `split_at_mut` (`g1, g2 < new_idx`).
        let (head, tail) = self.group_arena.split_at_mut(new_idx);
        let new_group = &mut tail[0];
        new_group.nodes.extend_from_slice(&head[g1].nodes);
        new_group.nodes.extend_from_slice(&head[g2].nodes);

        let has_out1 = !head[g1].outgoing.is_empty();
        let has_out2 = !head[g2].outgoing.is_empty();
        if has_out1 {
            new_group.outgoing.extend_from_slice(&head[g1].outgoing);
            remove_group(&mut new_group.outgoing, group2);
            let out2_len = head[g2].outgoing.len();
            for i in 0..out2_len {
                let candidate = head[g2].outgoing[i];
                if candidate == group1 {
                    continue;
                }
                if new_group.outgoing.contains(&candidate) {
                    head[candidate as usize].incoming_count =
                        head[candidate as usize].incoming_count.saturating_sub(1);
                } else {
                    new_group.outgoing.push(candidate);
                }
            }
        } else if has_out2 {
            new_group.outgoing.extend_from_slice(&head[g2].outgoing);
            remove_group(&mut new_group.outgoing, group1);
        }

        new_gid
    }
}

impl IInitializable for ForsterConstraintResolver {
    fn init_at_layer_level(&mut self, layer_index: usize, node_order: &[Vec<LNodeRef>]) {
        if layer_index == 0 {
            self.layout_units_by_ptr.clear();
            self.raw_successors.clear();
            self.node_types.clear();
            self.layer_cache.clear();
            self.has_any_layout_units = false;
            self.has_any_successors = false;
        }
        if layer_index >= self.barycenter_states.len() {
            self.barycenter_states
                .resize_with(layer_index + 1, Vec::new);
        }
        if layer_index >= self.raw_successors.len() {
            self.raw_successors.resize_with(layer_index + 1, Vec::new);
        }
        if layer_index >= self.node_types.len() {
            self.node_types.resize_with(layer_index + 1, Vec::new);
        }
        if layer_index >= self.layer_cache.len() {
            self.layer_cache
                .resize_with(layer_index + 1, || LayerConstraintCache::Unbuilt);
        }

        let layer_len = node_order[layer_index].len();
        self.barycenter_states[layer_index] = vec![None; layer_len];
        self.raw_successors[layer_index] = vec![Vec::new(); layer_len];
        self.node_types[layer_index] = vec![NodeType::Normal; layer_len];
        self.layer_cache[layer_index] = LayerConstraintCache::Unbuilt;

        if let Some(first_node) = node_order[layer_index].first() {
            if let Some(layer) = first_node.lock().layer() {
                let mut layer_guard = layer.lock();
                layer_guard.graph_element().id = layer_index as i32;
            }
        }
    }

    fn init_at_node_level(
        &mut self,
        layer_index: usize,
        node_index: usize,
        node_order: &[Vec<LNodeRef>],
    ) {
        if let Some(node) = node_order
            .get(layer_index)
            .and_then(|layer| layer.get(node_index))
        {
            let (node_type, layout_unit, successors) = {
                let mut node_guard = node.lock();
                node_guard.shape().graph_element().id = node_index as i32;
                let node_type = node_guard.node_type();
                let layout_unit = node_guard
                    .get_property(InternalProperties::IN_LAYER_LAYOUT_UNIT)
                    .and_then(|value| value.upgrade());
                let successors = node_guard
                    .get_property(InternalProperties::IN_LAYER_SUCCESSOR_CONSTRAINTS)
                    .map(|nodes| {
                        nodes
                            .iter()
                            .filter_map(std::sync::Weak::upgrade)
                            .collect::<Vec<_>>()
                    });
                (node_type, layout_unit, successors)
            };

            if let Some(layer_states) = self.barycenter_states.get_mut(layer_index) {
                if node_index >= layer_states.len() {
                    layer_states.resize(node_index + 1, None);
                }
                layer_states[node_index] = Some(BarycenterState::new(node.clone()));
            }
            if let Some(types) = self.node_types.get_mut(layer_index) {
                if node_index >= types.len() {
                    types.resize(node_index + 1, NodeType::Normal);
                }
                types[node_index] = node_type;
            }
            if let Some(layout_unit) = layout_unit {
                let key = node_ptr_id(&layout_unit);
                self.layout_units_by_ptr
                    .entry(key)
                    .or_default()
                    .push((layer_index, node_index));
                self.has_any_layout_units = true;
            }
            if let Some(layer_succs) = self.raw_successors.get_mut(layer_index) {
                if node_index >= layer_succs.len() {
                    layer_succs.resize_with(node_index + 1, Vec::new);
                }
                if let Some(succs) = successors {
                    if !succs.is_empty() {
                        layer_succs[node_index] = succs;
                        self.has_any_successors = true;
                    }
                }
            }
        }
    }
}

#[inline]
fn alloc_singleton_group(
    group_arena: &mut Vec<FlatGroup>,
    active_group_count: &mut usize,
    pos: u32,
    barycenter: Option<f64>,
) -> ConstraintGroupId {
    let gid = *active_group_count;
    *active_group_count += 1;
    if gid < group_arena.len() {
        group_arena[gid].reset_singleton(pos, barycenter);
    } else {
        let mut g = FlatGroup::default();
        g.reset_singleton(pos, barycenter);
        group_arena.push(g);
    }
    gid as ConstraintGroupId
}

#[inline]
fn remove_group(list: &mut Vec<ConstraintGroupId>, target: ConstraintGroupId) -> bool {
    if let Some(index) = list.iter().position(|candidate| *candidate == target) {
        list.remove(index);
        return true;
    }
    false
}

fn node_id(node: &LNodeRef) -> usize {
    node.lock().shape().graph_element().id as usize
}

fn layer_index(node: &LNodeRef) -> usize {
    let layer = node.lock().layer();
    if let Some(layer) = layer {
        let mut layer_guard = layer.lock();
        return layer_guard.graph_element().id as usize;
    }
    0
}

#[inline]
fn node_ptr_id(node: &LNodeRef) -> usize {
    Arc::as_ptr(node) as usize
}

fn format_group_list(
    resolver: &ForsterConstraintResolver,
    nodes: &[LNodeRef],
    groups: &[ConstraintGroupId],
) -> String {
    groups
        .iter()
        .map(|&group| format_group(resolver, nodes, group))
        .collect::<Vec<_>>()
        .join(" | ")
}

fn format_group(
    resolver: &ForsterConstraintResolver,
    nodes: &[LNodeRef],
    group: ConstraintGroupId,
) -> String {
    let g = &resolver.group_arena[group as usize];
    let names = g
        .nodes
        .iter()
        .map(|&pos| nodes[pos as usize].lock().to_string())
        .collect::<Vec<_>>()
        .join(",");
    format!("[{}]<{:?}>", names, g.barycenter)
}
