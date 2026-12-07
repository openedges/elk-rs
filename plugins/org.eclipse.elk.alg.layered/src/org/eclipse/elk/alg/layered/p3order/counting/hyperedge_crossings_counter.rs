use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;

use crate::org::eclipse::elk::alg::layered::graph::{LEdgeRef, LNodeRef, LPortRef};
use crate::org::eclipse::elk::alg::layered::p3order::cross_min_snapshot::CrossMinSnapshot;

struct HyperedgeLayerCache {
    he_left_offsets: Vec<u32>,
    he_left_ports: Vec<u32>,
    he_right_offsets: Vec<u32>,
    he_right_ports: Vec<u32>,
}

pub struct HyperedgeCrossingsCounter {
    port_positions: Vec<i32>,
    /// Cached per-layer-pair static hyperedge topology built lazily from `CrossMinSnapshot`.
    /// `None` = not built yet; `Some(None)` = unsupported (fallback); `Some(Some(cache))` = ready.
    layer_caches: Vec<Option<Option<HyperedgeLayerCache>>>,
    scratch_he_keys: Vec<u64>,
    scratch_bjm_tree: Vec<i32>,
    scratch_left_corners: Vec<u64>,
    scratch_right_corners: Vec<u64>,
}

use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

static TRACE_HYPER_CALLS: AtomicUsize = AtomicUsize::new(0);

impl HyperedgeCrossingsCounter {
    /// The position array, for `AllCrossingsCounter::count_hyperedge_crossings`.
    pub(crate) fn port_positions_mut(&mut self) -> &mut Vec<i32> {
        &mut self.port_positions
    }

    pub fn new(
        _in_layer_edge_count: &[i32],
        _has_north_south_ports: &[bool],
        port_positions: Vec<i32>,
    ) -> Self {
        HyperedgeCrossingsCounter {
            port_positions,
            layer_caches: Vec::new(),
            scratch_he_keys: Vec::new(),
            scratch_bjm_tree: Vec::new(),
            scratch_left_corners: Vec::new(),
            scratch_right_corners: Vec::new(),
        }
    }

    pub(crate) fn clear_snapshot_cache(&mut self) {
        self.layer_caches.clear();
    }

    /// Lock-free, zero-allocation hyperedge crossing count using precomputed static hyperedge CSR
    /// from `CrossMinSnapshot`. Returns `None` if this layer pair requires the legacy fallback path.
    pub(crate) fn count_crossings_flats(
        &mut self,
        snap: &CrossMinSnapshot,
        layer_index: usize,
        left_flats: &[u32],
        right_flats: &[u32],
    ) -> Option<i32> {
        if left_flats.is_empty() || right_flats.is_empty() {
            return Some(0);
        }
        if ElkTrace::global().crossings_breakdown {
            return None;
        }
        if self.layer_caches.len() <= layer_index {
            self.layer_caches.resize_with(layer_index + 1, || None);
        }
        if self.layer_caches[layer_index].is_none() {
            let built = build_hyperedge_layer_cache(snap, layer_index, left_flats, right_flats);
            self.layer_caches[layer_index] = Some(built);
        }
        let cache = self.layer_caches[layer_index].as_ref()?.as_ref()?;
        let num_he = cache.he_left_offsets.len().saturating_sub(1);
        if num_he <= 1 {
            return Some(0);
        }

        let n_ports = snap.n_ports() as usize;
        if self.port_positions.len() < n_ports {
            self.port_positions.resize(n_ports, 0);
        }
        let port_positions = &mut self.port_positions;

        // 1. Index left_layer ports with >= 1 cross-layer outgoing edge
        let mut source_count = 0i32;
        for &flat in left_flats {
            for slot in snap.live_node_ports(flat) {
                let pid = slot.load(Ordering::Relaxed);
                if snap.port_has_cross_out(pid) {
                    port_positions[pid as usize] = source_count;
                    source_count += 1;
                }
            }
        }
        if source_count == 0 {
            return Some(0);
        }

        // 2. Index right_layer ports with >= 1 cross-layer incoming edge
        //    Preserves exact North-first break + reverse-pass ordering of `count_crossings`.
        let mut target_count = 0i32;
        for &flat in right_flats {
            let slots = snap.live_node_ports(flat);
            let mut north_input_ports = 0i32;
            for slot in slots {
                let pid = slot.load(Ordering::Relaxed);
                if snap.port_side_of(pid) == PortSide::North {
                    if snap.port_has_cross_in(pid) {
                        north_input_ports += 1;
                    }
                } else {
                    break;
                }
            }
            let mut other_input_ports = 0i32;
            for slot in slots.iter().rev() {
                let pid = slot.load(Ordering::Relaxed);
                if snap.port_has_cross_in(pid) {
                    if snap.port_side_of(pid) == PortSide::North {
                        port_positions[pid as usize] = target_count;
                        target_count += 1;
                    } else {
                        let assigned = target_count + north_input_ports + other_input_ports;
                        port_positions[pid as usize] = assigned;
                        other_input_ports += 1;
                    }
                }
            }
            target_count += other_input_ports;
        }
        if target_count == 0 {
            return Some(0);
        }

        self.finish_count_from_positions(layer_index, source_count, target_count)
    }

    /// Snapshot-backed hyperedge crossing count for non-deferred callers (e.g. GreedySwitch or
    /// compound subgraphs): reuses the static hyperedge CSR and avoids all edge locks & Union-Find.
    pub(crate) fn count_crossings_snap(
        &mut self,
        snap: &CrossMinSnapshot,
        layer_index: usize,
        left_layer: &[LNodeRef],
        right_layer: &[LNodeRef],
    ) -> Option<i32> {
        if left_layer.is_empty() || right_layer.is_empty() {
            return Some(0);
        }
        if ElkTrace::global().crossings_breakdown {
            return None;
        }
        if self.layer_caches.len() <= layer_index {
            self.layer_caches.resize_with(layer_index + 1, || None);
        }
        if self.layer_caches[layer_index].is_none() {
            let left_flats: Vec<u32> = left_layer.iter().map(|n| snap.node_flat_index(n)).collect();
            let right_flats: Vec<u32> = right_layer.iter().map(|n| snap.node_flat_index(n)).collect();
            let built = build_hyperedge_layer_cache(snap, layer_index, &left_flats, &right_flats);
            self.layer_caches[layer_index] = Some(built);
        }
        let cache = self.layer_caches[layer_index].as_ref()?.as_ref()?;
        let num_he = cache.he_left_offsets.len().saturating_sub(1);
        if num_he <= 1 {
            return Some(0);
        }

        let n_ports = snap.n_ports() as usize;
        if self.port_positions.len() < n_ports {
            self.port_positions.resize(n_ports, 0);
        }
        let port_positions = &mut self.port_positions;

        let mut source_count = 0i32;
        for node in left_layer {
            let flat = snap.node_flat_index(node);
            if snap.node_ports_immutable_order(flat) {
                for &pid in snap.node_ports(flat) {
                    if snap.port_has_cross_out(pid) {
                        port_positions[pid as usize] = source_count;
                        source_count += 1;
                    }
                }
            } else {
                let ng = node.lock();
                for port in ng.ports() {
                    let pid = snap.port_id(port);
                    if snap.port_has_cross_out(pid) {
                        port_positions[pid as usize] = source_count;
                        source_count += 1;
                    }
                }
            }
        }
        if source_count == 0 {
            return Some(0);
        }

        let mut target_count = 0i32;
        for node in right_layer {
            let flat = snap.node_flat_index(node);
            if snap.node_ports_immutable_order(flat) {
                let pids = snap.node_ports(flat);
                let mut north_input_ports = 0i32;
                for &pid in pids {
                    if snap.port_side_of(pid) == PortSide::North {
                        if snap.port_has_cross_in(pid) {
                            north_input_ports += 1;
                        }
                    } else {
                        break;
                    }
                }
                let mut other_input_ports = 0i32;
                for &pid in pids.iter().rev() {
                    if snap.port_has_cross_in(pid) {
                        if snap.port_side_of(pid) == PortSide::North {
                            port_positions[pid as usize] = target_count;
                            target_count += 1;
                        } else {
                            let assigned = target_count + north_input_ports + other_input_ports;
                            port_positions[pid as usize] = assigned;
                            other_input_ports += 1;
                        }
                    }
                }
                target_count += other_input_ports;
            } else {
                let ng = node.lock();
                let ports = ng.ports();
                let mut north_input_ports = 0i32;
                for port in ports {
                    let pid = snap.port_id(port);
                    if snap.port_side_of(pid) == PortSide::North {
                        if snap.port_has_cross_in(pid) {
                            north_input_ports += 1;
                        }
                    } else {
                        break;
                    }
                }
                let mut other_input_ports = 0i32;
                for port in ports.iter().rev() {
                    let pid = snap.port_id(port);
                    if snap.port_has_cross_in(pid) {
                        if snap.port_side_of(pid) == PortSide::North {
                            port_positions[pid as usize] = target_count;
                            target_count += 1;
                        } else {
                            let assigned = target_count + north_input_ports + other_input_ports;
                            port_positions[pid as usize] = assigned;
                            other_input_ports += 1;
                        }
                    }
                }
                target_count += other_input_ports;
            }
        }
        if target_count == 0 {
            return Some(0);
        }

        self.finish_count_from_positions(layer_index, source_count, target_count)
    }

    fn finish_count_from_positions(
        &mut self,
        layer_index: usize,
        source_count: i32,
        target_count: i32,
    ) -> Option<i32> {
        let cache = self.layer_caches[layer_index].as_ref()?.as_ref()?;
        let num_he = cache.he_left_offsets.len().saturating_sub(1);
        let port_positions = &self.port_positions;

        let can_pack_corners =
            (source_count as usize) < (1 << 20)
                && (target_count as usize) < (1 << 20)
                && num_he < (1 << 20);
        if !can_pack_corners {
            return None;
        }

        // 3. Compute (ul, ll, ur, lr) per hyperedge and emit packed sort keys + corners
        let he_keys = &mut self.scratch_he_keys;
        let left_corners = &mut self.scratch_left_corners;
        let right_corners = &mut self.scratch_right_corners;
        he_keys.clear();
        he_keys.reserve(num_he);
        left_corners.clear();
        left_corners.reserve(num_he * 2);
        right_corners.clear();
        right_corners.reserve(num_he * 2);

        for h in 0..num_he {
            let ls = cache.he_left_offsets[h] as usize;
            let le = cache.he_left_offsets[h + 1] as usize;
            let mut ul = source_count;
            let mut ll = 0i32;
            for &pid in &cache.he_left_ports[ls..le] {
                let pos = port_positions[pid as usize];
                if pos < ul {
                    ul = pos;
                }
                if pos > ll {
                    ll = pos;
                }
            }

            let rs = cache.he_right_offsets[h] as usize;
            let re = cache.he_right_offsets[h + 1] as usize;
            let mut ur = target_count;
            let mut lr = 0i32;
            for &pid in &cache.he_right_ports[rs..re] {
                let pos = port_positions[pid as usize];
                if pos < ur {
                    ur = pos;
                }
                if pos > lr {
                    lr = pos;
                }
            }

            he_keys.push(((ul as u64) << 32) | (ur as u64));
            let h_bits = (h as u64) << 1;
            left_corners.push(((ul as u64) << 42) | ((ll as u64) << 21) | h_bits);
            left_corners.push(((ll as u64) << 42) | ((ul as u64) << 21) | h_bits | 1);
            right_corners.push(((ur as u64) << 42) | ((lr as u64) << 21) | h_bits);
            right_corners.push(((lr as u64) << 42) | ((ur as u64) << 21) | h_bits | 1);
        }

        // 4. Straight crossings via branchless 1-indexed BJM tree on top-down `ur`
        he_keys.sort_unstable();
        let first_index = (target_count as usize).next_power_of_two();
        let tree_len = first_index * 2;
        if self.scratch_bjm_tree.len() < tree_len {
            self.scratch_bjm_tree.resize(tree_len, 0);
        }
        let tree = &mut self.scratch_bjm_tree[..tree_len];
        tree.fill(0);

        let mut crossings = 0i32;
        for &key in he_keys.iter() {
            let mut idx = (key as u32 as usize) + first_index;
            tree[idx] += 1;
            while idx > 1 {
                let mask = ((idx & 1) as i32) - 1;
                crossings += tree[idx ^ 1] & mask;
                idx >>= 1;
                tree[idx] += 1;
            }
        }

        // 5. Left & right overlap crossings
        left_corners.sort_unstable();
        let mut open = 0i32;
        for &c in left_corners.iter() {
            if (c & 1) == 0 {
                open += 1;
            } else {
                open -= 1;
                crossings += open;
            }
        }

        right_corners.sort_unstable();
        open = 0;
        for &c in right_corners.iter() {
            if (c & 1) == 0 {
                open += 1;
            } else {
                open -= 1;
                crossings += open;
            }
        }

        Some(crossings)
    }

    pub fn count_crossings(&mut self, left_layer: &[LNodeRef], right_layer: &[LNodeRef]) -> i32 {
        let trace = ElkTrace::global().crossings_breakdown;
        let trace_call = if trace {
            Some(TRACE_HYPER_CALLS.fetch_add(1, Ordering::SeqCst))
        } else {
            None
        };
        if left_layer.is_empty() || right_layer.is_empty() {
            return 0;
        }

        // ── Pre-compute node membership sets for O(1) layer checks ──
        // Replaces edge_is_in_layer() (5 locks/call) with 2-lock inline check.
        let left_node_set: FxHashSet<usize> = left_layer.iter()
            .map(|n| Arc::as_ptr(n) as usize).collect();
        let right_node_set: FxHashSet<usize> = right_layer.iter()
            .map(|n| Arc::as_ptr(n) as usize).collect();

        // Inline in-layer check for outgoing edges from left_layer.
        // Source is known to be in left_layer; in-layer iff target node is also in left_layer.
        // 2 locks (edge + target_port) instead of 5 in edge_is_in_layer.
        let is_out_in_layer = |edge: &LEdgeRef| -> bool {
            let eg = edge.lock();
            eg.target()
                .and_then(|tp| tp.lock().node())
                .is_some_and(|n| left_node_set.contains(&(Arc::as_ptr(&n) as usize)))
        };

        // Inline in-layer check for incoming edges to right_layer.
        // Target is known to be in right_layer; in-layer iff source node is also in right_layer.
        let is_in_in_layer = |edge: &LEdgeRef| -> bool {
            let eg = edge.lock();
            eg.source()
                .and_then(|sp| sp.lock().node())
                .is_some_and(|n| right_node_set.contains(&(Arc::as_ptr(&n) as usize)))
        };

        let mut source_count = 0i32;
        for node in left_layer {
            let ports = node
                .lock().ports().clone();
            for port in ports {
                let (outgoing, port_name) = {
                    let port_guard = port.lock();
                    let edges = port_guard.outgoing_edges().clone();
                    let name = if trace_call.is_some_and(|c| c < 64) {
                        Some(port_guard.to_string())
                    } else {
                        None
                    };
                    (edges, name)
                };
                let mut port_edges = 0;
                for edge in outgoing {
                    if !is_out_in_layer(&edge) {
                        port_edges += 1;
                    }
                }
                if port_edges > 0 {
                    set_port_position(&mut self.port_positions, &port, source_count);
                    if let (Some(call_idx), Some(name)) = (trace_call, &port_name) {
                        if call_idx < 64 {
                            eprintln!(
                                "rust-hyper: call={} source_pos {} <- {}",
                                call_idx, source_count, name
                            );
                        }
                    }
                    source_count += 1;
                }
            }
        }

        let mut target_count = 0i32;
        let do_trace_name = trace_call.is_some_and(|c| c < 64);
        for node in right_layer {
            let ports = node
                .lock().ports().clone();

            let mut north_input_ports = 0i32;
            for port in &ports {
                let (side, incoming) = {
                    let port_guard = port.lock();
                    (port_guard.side(), port_guard.incoming_edges().clone())
                };
                if side == PortSide::North {
                    for edge in incoming {
                        if !is_in_in_layer(&edge) {
                            north_input_ports += 1;
                            break;
                        }
                    }
                } else {
                    break;
                }
            }

            let mut other_input_ports = 0i32;
            for port in ports.iter().rev() {
                let (incoming, side, port_name) = {
                    let port_guard = port.lock();
                    let inc = port_guard.incoming_edges().clone();
                    let s = port_guard.side();
                    let name = if do_trace_name {
                        Some(port_guard.to_string())
                    } else {
                        None
                    };
                    (inc, s, name)
                };
                let mut port_edges = 0;
                for edge in incoming {
                    if !is_in_in_layer(&edge) {
                        port_edges += 1;
                    }
                }
                if port_edges > 0 {
                    if side == PortSide::North {
                        set_port_position(&mut self.port_positions, port, target_count);
                        if let (Some(call_idx), Some(name)) = (trace_call, &port_name) {
                            eprintln!(
                                "rust-hyper: call={} target_pos {} <- {}",
                                call_idx, target_count, name
                            );
                        }
                        target_count += 1;
                    } else {
                        let assigned = target_count + north_input_ports + other_input_ports;
                        set_port_position(&mut self.port_positions, port, assigned);
                        if let (Some(call_idx), Some(name)) = (trace_call, &port_name) {
                            eprintln!(
                                "rust-hyper: call={} target_pos {} <- {}",
                                call_idx, assigned, name
                            );
                        }
                        other_input_ports += 1;
                    }
                }
            }
            target_count += other_input_ports;
        }

        let mut port_to_hyperedge: FxHashMap<usize, usize> = FxHashMap::default();
        let mut hyperedges: Vec<Hyperedge> = Vec::new();
        let mut active: Vec<bool> = Vec::new();

        for node in left_layer {
            let ports = node
                .lock().ports().clone();
            for source_port in ports {
                let outgoing = source_port
                    .lock().outgoing_edges().clone();
                for edge in outgoing {
                    // Combined: get target port + in-layer check in single edge lock.
                    // Saves 1 edge lock vs separate target() + is_out_in_layer() calls.
                    let (target_port, in_layer) = {
                        let eg = edge.lock();
                        let t = eg.target();
                        let il = t.as_ref()
                            .and_then(|tp| tp.lock().node())
                            .is_some_and(|n| left_node_set.contains(&(Arc::as_ptr(&n) as usize)));
                        (t, il)
                    };
                    let Some(target_port) = target_port else {
                        continue;
                    };
                    if in_layer {
                        continue;
                    }
                    let source_key = port_ptr_id(&source_port);
                    let target_key = port_ptr_id(&target_port);
                    let source_he = port_to_hyperedge.get(&source_key).copied();
                    let target_he = port_to_hyperedge.get(&target_key).copied();
                    match (source_he, target_he) {
                        (None, None) => {
                            let id = hyperedges.len();
                            let mut hyperedge = Hyperedge::new(source_key);
                            hyperedge.edges.push(edge.clone());
                            hyperedge.ports.push(source_port.clone());
                            hyperedge.ports.push(target_port.clone());
                            hyperedges.push(hyperedge);
                            active.push(true);
                            port_to_hyperedge.insert(source_key, id);
                            port_to_hyperedge.insert(target_key, id);
                        }
                        (None, Some(target_id)) => {
                            if let Some(hyperedge) = hyperedges.get_mut(target_id) {
                                hyperedge.edges.push(edge.clone());
                                hyperedge.ports.push(source_port.clone());
                                port_to_hyperedge.insert(source_key, target_id);
                            }
                        }
                        (Some(source_id), None) => {
                            if let Some(hyperedge) = hyperedges.get_mut(source_id) {
                                hyperedge.edges.push(edge.clone());
                                hyperedge.ports.push(target_port.clone());
                                port_to_hyperedge.insert(target_key, source_id);
                            }
                        }
                        (Some(source_id), Some(target_id)) => {
                            if source_id == target_id {
                                if let Some(hyperedge) = hyperedges.get_mut(source_id) {
                                    hyperedge.edges.push(edge.clone());
                                }
                            } else if source_id < hyperedges.len() && target_id < hyperedges.len() {
                                let (source_he, target_he) = if source_id < target_id {
                                    let (left, right) = hyperedges.split_at_mut(target_id);
                                    (&mut left[source_id], &mut right[0])
                                } else {
                                    let (left, right) = hyperedges.split_at_mut(source_id);
                                    (&mut right[0], &mut left[target_id])
                                };
                                source_he.edges.push(edge.clone());
                                for port in &target_he.ports {
                                    port_to_hyperedge.insert(port_ptr_id(port), source_id);
                                }
                                source_he.edges.append(&mut target_he.edges);
                                source_he.ports.append(&mut target_he.ports);
                                active[target_id] = false;
                            }
                        }
                    }
                }
            }
        }

        let mut hyperedge_list: Vec<Hyperedge> = active
            .iter()
            .enumerate()
            .filter(|(_, &is_active)| is_active)
            .filter_map(|(id, _)| hyperedges.get(id).cloned())
            .collect();

        // Boundary computation: use node membership sets instead of port_layer() (2 locks).
        // port_layer(port) → port.lock().node() → node.lock().layer() → Arc::ptr_eq
        // Replaced with: port.lock().node() → Arc::as_ptr → set.contains()  (1 lock, no layer lock)
        for hyperedge in &mut hyperedge_list {
            hyperedge.upper_left = source_count;
            hyperedge.upper_right = target_count;
            for port in &hyperedge.ports {
                let pos = port_position(&self.port_positions, port);
                let node_ptr = port.lock().node()
                    .map(|n| Arc::as_ptr(&n) as usize);
                let in_left = node_ptr.is_some_and(|p| left_node_set.contains(&p));
                let in_right = node_ptr.is_some_and(|p| right_node_set.contains(&p));
                if in_left {
                    hyperedge.upper_left = hyperedge.upper_left.min(pos);
                    hyperedge.lower_left = hyperedge.lower_left.max(pos);
                } else if in_right {
                    hyperedge.upper_right = hyperedge.upper_right.min(pos);
                    hyperedge.lower_right = hyperedge.lower_right.max(pos);
                }
            }
        }

        hyperedge_list.sort_by(|a, b| a.compare(b));

        let mut south_sequence: Vec<i32> = Vec::with_capacity(hyperedge_list.len());
        let mut compress_deltas = vec![0i32; (target_count + 1) as usize];
        for hyperedge in &hyperedge_list {
            south_sequence.push(hyperedge.upper_right);
            compress_deltas[hyperedge.upper_right as usize] = 1;
        }
        let mut delta = 0;
        for entry in compress_deltas.iter_mut() {
            if *entry == 1 {
                *entry = delta;
            } else {
                delta -= 1;
            }
        }
        let mut q = 0;
        for value in south_sequence.iter_mut() {
            let idx = *value as usize;
            *value += compress_deltas[idx];
            q = q.max(*value + 1);
        }

        let mut first_index = 1;
        while first_index < q {
            first_index *= 2;
        }
        let tree_size = 2 * first_index - 1;
        first_index -= 1;
        let mut tree = vec![0i32; tree_size as usize];

        let mut crossings = 0;
        let mut straight_crossings = 0;
        for value in &south_sequence {
            let mut index = *value + first_index;
            tree[index as usize] += 1;
            while index > 0 {
                if index % 2 > 0 {
                    let delta = tree[(index + 1) as usize];
                    crossings += delta;
                    straight_crossings += delta;
                }
                index = (index - 1) / 2;
                tree[index as usize] += 1;
            }
        }

        let mut left_corners: Vec<HyperedgeCorner> = Vec::with_capacity(hyperedge_list.len() * 2);
        for hyperedge in &hyperedge_list {
            left_corners.push(HyperedgeCorner {
                identity_hash: hyperedge.identity_hash,
                position: hyperedge.upper_left,
                opposite_position: hyperedge.lower_left,
                corner_type: CornerType::Upper,
            });
            left_corners.push(HyperedgeCorner {
                identity_hash: hyperedge.identity_hash,
                position: hyperedge.lower_left,
                opposite_position: hyperedge.upper_left,
                corner_type: CornerType::Lower,
            });
        }
        left_corners.sort_by(|a, b| a.compare(b));

        let mut open_hyperedges = 0;
        let mut left_overlap_crossings = 0;
        for corner in &left_corners {
            match corner.corner_type {
                CornerType::Upper => open_hyperedges += 1,
                CornerType::Lower => {
                    open_hyperedges -= 1;
                    crossings += open_hyperedges;
                    left_overlap_crossings += open_hyperedges;
                }
            }
        }

        let mut right_corners: Vec<HyperedgeCorner> = Vec::with_capacity(hyperedge_list.len() * 2);
        for hyperedge in &hyperedge_list {
            right_corners.push(HyperedgeCorner {
                identity_hash: hyperedge.identity_hash,
                position: hyperedge.upper_right,
                opposite_position: hyperedge.lower_right,
                corner_type: CornerType::Upper,
            });
            right_corners.push(HyperedgeCorner {
                identity_hash: hyperedge.identity_hash,
                position: hyperedge.lower_right,
                opposite_position: hyperedge.upper_right,
                corner_type: CornerType::Lower,
            });
        }
        right_corners.sort_by(|a, b| a.compare(b));

        open_hyperedges = 0;
        let mut right_overlap_crossings = 0;
        for corner in &right_corners {
            match corner.corner_type {
                CornerType::Upper => open_hyperedges += 1,
                CornerType::Lower => {
                    open_hyperedges -= 1;
                    crossings += open_hyperedges;
                    right_overlap_crossings += open_hyperedges;
                }
            }
        }

        if let Some(call_idx) = trace_call {
            if call_idx < 64 {
                eprintln!(
                    "rust-hyper: call={} source_count={} target_count={} hyperedges={} straight={} left_overlap={} right_overlap={} total={}",
                    call_idx,
                    source_count,
                    target_count,
                    hyperedge_list.len(),
                    straight_crossings,
                    left_overlap_crossings,
                    right_overlap_crossings,
                    crossings
                );
                for (idx, hyperedge) in hyperedge_list.iter().enumerate() {
                    eprintln!(
                        "rust-hyper: call={} edge[{}] ul={} ll={} ur={} lr={} ports={} edges={}",
                        call_idx,
                        idx,
                        hyperedge.upper_left,
                        hyperedge.lower_left,
                        hyperedge.upper_right,
                        hyperedge.lower_right,
                        hyperedge.ports.len(),
                        hyperedge.edges.len()
                    );
                }
            }
        }

        crossings
    }
}

#[derive(Clone)]
struct Hyperedge {
    identity_hash: usize,
    edges: Vec<LEdgeRef>,
    ports: Vec<LPortRef>,
    upper_left: i32,
    lower_left: i32,
    upper_right: i32,
    lower_right: i32,
}

impl Hyperedge {
    fn new(identity_hash: usize) -> Self {
        Hyperedge {
            identity_hash,
            edges: Vec::new(),
            ports: Vec::new(),
            upper_left: 0,
            lower_left: 0,
            upper_right: 0,
            lower_right: 0,
        }
    }

    fn compare(&self, other: &Self) -> std::cmp::Ordering {
        self.upper_left
            .cmp(&other.upper_left)
            .then_with(|| self.upper_right.cmp(&other.upper_right))
            .then_with(|| self.identity_hash.cmp(&other.identity_hash))
    }
}

#[derive(Clone, Copy)]
enum CornerType {
    Upper,
    Lower,
}

#[derive(Clone, Copy)]
struct HyperedgeCorner {
    identity_hash: usize,
    position: i32,
    opposite_position: i32,
    corner_type: CornerType,
}

impl HyperedgeCorner {
    fn compare(&self, other: &Self) -> std::cmp::Ordering {
        self.position
            .cmp(&other.position)
            .then_with(|| self.opposite_position.cmp(&other.opposite_position))
            .then_with(|| self.identity_hash.cmp(&other.identity_hash))
            .then_with(|| match (self.corner_type, other.corner_type) {
                (CornerType::Upper, CornerType::Lower) => std::cmp::Ordering::Less,
                (CornerType::Lower, CornerType::Upper) => std::cmp::Ordering::Greater,
                _ => std::cmp::Ordering::Equal,
            })
    }
}

fn build_hyperedge_layer_cache(
    snap: &CrossMinSnapshot,
    layer_index: usize,
    left_flats: &[u32],
    right_flats: &[u32],
) -> Option<HyperedgeLayerCache> {
    let left_layer_u32 = layer_index as u32;
    let right_layer_u32 = (layer_index + 1) as u32;
    if left_flats
        .iter()
        .any(|&f| snap.node_layer_of(f) != left_layer_u32)
        || right_flats
            .iter()
            .any(|&f| snap.node_layer_of(f) != right_layer_u32)
    {
        return None;
    }

    let n_ports = snap.n_ports() as usize;
    // Map each participating port ID to a dense local index 0..local_n for Union-Find.
    let mut port_to_local = vec![u32::MAX; n_ports];
    let mut local_ports: Vec<u32> = Vec::new();
    let mut local_is_left: Vec<bool> = Vec::new();
    let mut parent: Vec<u32> = Vec::new();

    #[inline]
    fn uf_find(parent: &mut [u32], mut x: u32) -> u32 {
        while parent[x as usize] != x {
            let gp = parent[parent[x as usize] as usize];
            parent[x as usize] = gp;
            x = gp;
        }
        x
    }

    #[inline]
    fn get_or_add(
        pid: u32,
        is_left: bool,
        port_to_local: &mut [u32],
        local_ports: &mut Vec<u32>,
        local_is_left: &mut Vec<bool>,
        parent: &mut Vec<u32>,
    ) -> u32 {
        let existing = port_to_local[pid as usize];
        if existing != u32::MAX {
            return existing;
        }
        let idx = local_ports.len() as u32;
        port_to_local[pid as usize] = idx;
        local_ports.push(pid);
        local_is_left.push(is_left);
        parent.push(idx);
        idx
    }

    for &flat in left_flats {
        for &src_pid in snap.node_ports(flat) {
            if !snap.port_has_cross_out(src_pid) {
                continue;
            }
            for &tgt_pid in snap.port_successors(src_pid) {
                let tu = tgt_pid as usize;
                if tu >= n_ports || snap.port_ref_opt(tgt_pid).is_none() {
                    return None;
                }
                let tgt_layer = snap.port_owner_layer(tgt_pid);
                if tgt_layer == left_layer_u32 {
                    continue;
                }
                if tgt_layer != right_layer_u32 {
                    return None;
                }
                let ls = get_or_add(
                    src_pid,
                    true,
                    &mut port_to_local,
                    &mut local_ports,
                    &mut local_is_left,
                    &mut parent,
                );
                let lt = get_or_add(
                    tgt_pid,
                    false,
                    &mut port_to_local,
                    &mut local_ports,
                    &mut local_is_left,
                    &mut parent,
                );
                let rs = uf_find(&mut parent, ls);
                let rt = uf_find(&mut parent, lt);
                if rs != rt {
                    parent[rt as usize] = rs;
                }
            }
        }
    }

    // Group ports by Union-Find root into dense hyperedge CSR.
    let local_n = local_ports.len();
    let mut root_to_he = vec![u32::MAX; local_n];
    let mut left_counts: Vec<u32> = Vec::new();
    let mut right_counts: Vec<u32> = Vec::new();
    let mut local_he = vec![0u32; local_n];

    for i in 0..local_n {
        let r = uf_find(&mut parent, i as u32) as usize;
        let he = if root_to_he[r] == u32::MAX {
            let id = left_counts.len() as u32;
            root_to_he[r] = id;
            left_counts.push(0);
            right_counts.push(0);
            id
        } else {
            root_to_he[r]
        };
        local_he[i] = he;
        if local_is_left[i] {
            left_counts[he as usize] += 1;
        } else {
            right_counts[he as usize] += 1;
        }
    }

    let num_he = left_counts.len();
    let mut he_left_offsets = Vec::with_capacity(num_he + 1);
    let mut he_right_offsets = Vec::with_capacity(num_he + 1);
    let mut l_sum = 0u32;
    let mut r_sum = 0u32;
    he_left_offsets.push(0);
    he_right_offsets.push(0);
    for h in 0..num_he {
        l_sum += left_counts[h];
        r_sum += right_counts[h];
        he_left_offsets.push(l_sum);
        he_right_offsets.push(r_sum);
    }

    let mut he_left_ports = vec![0u32; l_sum as usize];
    let mut he_right_ports = vec![0u32; r_sum as usize];
    let mut l_cursor = he_left_offsets[..num_he].to_vec();
    let mut r_cursor = he_right_offsets[..num_he].to_vec();

    for i in 0..local_n {
        let he = local_he[i] as usize;
        let pid = local_ports[i];
        if local_is_left[i] {
            let pos = l_cursor[he] as usize;
            he_left_ports[pos] = pid;
            l_cursor[he] += 1;
        } else {
            let pos = r_cursor[he] as usize;
            he_right_ports[pos] = pid;
            r_cursor[he] += 1;
        }
    }

    Some(HyperedgeLayerCache {
        he_left_offsets,
        he_left_ports,
        he_right_offsets,
        he_right_ports,
    })
}

fn port_ptr_id(port: &LPortRef) -> usize {
    Arc::as_ptr(port) as usize
}

fn port_id(port: &LPortRef) -> usize {
    let mut port_guard = port.lock();
    port_guard.shape().graph_element().id as usize
}

fn set_port_position(port_positions: &mut Vec<i32>, port: &LPortRef, position: i32) {
    let pid = port_id(port);
    if pid >= port_positions.len() {
        port_positions.resize(pid + 1, 0);
    }
    port_positions[pid] = position;
}

fn port_position(port_positions: &[i32], port: &LPortRef) -> i32 {
    let pid = port_id(port);
    *port_positions.get(pid).unwrap_or(&0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::org::eclipse::elk::alg::layered::graph::{LEdge, LGraph, LNode, LPort, Layer};

    #[test]
    fn flat_hyperedge_counter_matches_legacy_across_reorders_and_north_ports() {
        let graph = LGraph::new();
        let l0 = Layer::new(&graph);
        let l1 = Layer::new(&graph);

        let mk_node = |layer: &crate::org::eclipse::elk::alg::layered::graph::LayerRef, id: i32| {
            let n = LNode::new(&graph);
            n.lock().shape().graph_element().id = id;
            LNode::set_layer(&n, Some(layer.clone()));
            n
        };
        let mut next_pid = 0i32;
        let mut mk_port = |node: &LNodeRef, side: PortSide| {
            let p = LPort::new();
            p.lock().set_side(side);
            p.lock().shape().graph_element().id = next_pid;
            next_pid += 1;
            LPort::set_node(&p, Some(node.clone()));
            p
        };
        let connect = |s: &LPortRef, t: &LPortRef| {
            let e = LEdge::new();
            LEdge::set_source(&e, Some(s.clone()));
            LEdge::set_target(&e, Some(t.clone()));
        };

        let a0 = mk_node(&l0, 0);
        let a1 = mk_node(&l0, 1);
        let a2 = mk_node(&l0, 2);
        let b0 = mk_node(&l1, 0);
        let b1 = mk_node(&l1, 1);
        let b2 = mk_node(&l1, 2);

        let a0_e0 = mk_port(&a0, PortSide::East);
        let a0_e1 = mk_port(&a0, PortSide::East);
        let a1_e0 = mk_port(&a1, PortSide::East);
        let a2_e0 = mk_port(&a2, PortSide::East);
        let b0_n = mk_port(&b0, PortSide::North);
        let b0_w0 = mk_port(&b0, PortSide::West);
        let b0_w1 = mk_port(&b0, PortSide::West);
        let b1_w0 = mk_port(&b1, PortSide::West);
        let b2_w0 = mk_port(&b2, PortSide::West);

        // Fan-out hyperedge from a0_e0 -> {b0_n, b1_w0, b2_w0}
        connect(&a0_e0, &b0_n);
        connect(&a0_e0, &b1_w0);
        connect(&a0_e0, &b2_w0);
        // Crossing hyperedge from {a0_e1, a2_e0} -> b0_w1
        connect(&a0_e1, &b0_w1);
        connect(&a2_e0, &b0_w1);
        // Point-to-point edge crossing inside both hyperedges
        connect(&a1_e0, &b0_w0);
        // In-layer edge on left layer (must be ignored by hyperedge counter)
        connect(&a1_e0, &a2_e0);

        let left = vec![a0.clone(), a1.clone(), a2.clone()];
        let right = vec![b0.clone(), b1.clone(), b2.clone()];
        let mut snap = CrossMinSnapshot::build(&[left.clone(), right.clone()], next_pid as usize);
        snap.enable_deferred_port_sync();

        let mut legacy = HyperedgeCrossingsCounter::new(&[], &[], vec![0; next_pid as usize]);
        let mut flat = HyperedgeCrossingsCounter::new(&[], &[], vec![0; next_pid as usize]);

        let perms_l = [
            vec![0usize, 1, 2],
            vec![2, 0, 1],
            vec![1, 2, 0],
            vec![2, 1, 0],
        ];
        let perms_r = [
            vec![0usize, 1, 2],
            vec![1, 0, 2],
            vec![2, 1, 0],
        ];
        for pl in &perms_l {
            for pr in &perms_r {
                let l_nodes: Vec<LNodeRef> = pl.iter().map(|&i| left[i].clone()).collect();
                let r_nodes: Vec<LNodeRef> = pr.iter().map(|&i| right[i].clone()).collect();
                let l_ids: Vec<u32> = l_nodes.iter().map(|n| snap.node_flat_index(n)).collect();
                let r_ids: Vec<u32> = r_nodes.iter().map(|n| snap.node_flat_index(n)).collect();
                let expected = legacy.count_crossings(&l_nodes, &r_nodes);
                let actual = flat
                    .count_crossings_flats(&snap, 0, &l_ids, &r_ids)
                    .expect("cache should be built");
                assert_eq!(actual, expected, "mismatch for pl={pl:?}, pr={pr:?}");
            }
        }
    }
}
