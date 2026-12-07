use rustc_hash::FxHashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use org_eclipse_elk_core::org::eclipse::elk::core::options::port_constraints::PortConstraints;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;

use crate::org::eclipse::elk::alg::layered::graph::{LNodeRef, LPortRef, NodeType};
use crate::org::eclipse::elk::alg::layered::options::{InternalProperties, LayeredOptions, Origin};

/// Phase-local snapshot of graph adjacency for lock-free access during P3 crossing minimization.
///
/// Captures node/port/edge topology as flat indexed arrays (CSR format).
/// Built once after `init_initializables`; all subsequent lookups are lock-free.
///
/// Index spaces:
/// - **flat node index** (`u32`): globally unique, contiguous 0..n_nodes across all layers
/// - **port ID** (`u32`): equals `graph_element().id`, globally unique 0..n_ports
pub struct CrossMinSnapshot {
    // ── Primary lookup: Arc pointer → index ──────────────────────────
    /// Arc::as_ptr(node) as usize → flat node index
    node_map: FxHashMap<usize, u32>,
    /// Arc::as_ptr(port) as usize → port ID (= graph_element().id)
    port_map: FxHashMap<usize, u32>,

    // ── Node attributes (indexed by flat node index) ─────────────────
    /// graph_element().id of each node (= position within its layer)
    node_graph_id: Vec<u32>,
    /// Layer index of each node
    node_layer: Vec<u32>,
    /// Node type
    node_type: Vec<NodeType>,
    /// Whether node has a nested graph (cached to avoid per-node lock in distribute_ports)
    node_has_nested_graph: Vec<bool>,
    /// Whether node has fixed port order (PortConstraints::is_order_fixed)
    node_ports_fixed_order: Vec<bool>,
    /// Whether node's initial ports are already sorted in non-decreasing PortSide order
    node_ports_sorted_by_side: Vec<bool>,
    /// Whether node's port order is guaranteed immutable during P3 sweeps
    /// (!has_nested_graph && ports_sorted_by_side && <= 1 port per PortSide)
    node_ports_immutable_order: Vec<bool>,
    /// Whether node has any North or South ports
    node_has_ns_ports: Vec<bool>,
    /// Number of ports on `flat` with at least one incoming edge (predecessor)
    node_input_port_count: Vec<u32>,
    /// Number of ports on `flat` with at least one outgoing edge (successor)
    node_output_port_count: Vec<u32>,
    /// Number of North ports on `flat` with at least one incoming edge (predecessor)
    node_north_input_port_count: Vec<u32>,
    /// True iff `node_ports_sorted_by_side`, no N/S/Undefined ports, every East port is
    /// output-only (`flags == 2`) and every West port is input-only (`flags == 1`).
    node_is_pure_ew_io: Vec<bool>,
    /// Contiguous `[start, end)` range of East ports in `node_port_ids`/`live_port_ids`
    /// (valid when `node_ports_sorted_by_side[flat]` is true)
    node_east_range: Vec<(u32, u32)>,
    /// Contiguous `[start, end)` range of West ports in `node_port_ids`/`live_port_ids`
    /// (valid when `node_ports_sorted_by_side[flat]` is true)
    node_west_range: Vec<(u32, u32)>,
    /// Whether any call to `write_live_node_ports` broke a node's recorded East/West side ranges
    live_ports_side_dirty: AtomicBool,
    /// Whether any public `write_live_node_ports` call externally mutated `live_port_ids`
    live_ports_externally_written: AtomicBool,
    /// Flat node index of `IN_LAYER_LAYOUT_UNIT` per node (`u32::MAX` if none; populated iff `has_any_north_south`)
    node_in_layer_layout_unit: Vec<u32>,
    /// Flat node index of `PORT_DUMMY` per port (`u32::MAX` if none; populated iff `has_any_north_south`)
    port_dummy_node: Vec<u32>,
    /// Port ID of `ORIGIN::LPort` per port (`u32::MAX` if none; populated iff `has_any_north_south`)
    port_origin_port: Vec<u32>,
    /// True iff all North/South `IN_LAYER_LAYOUT_UNIT`, `PORT_DUMMY`, and `ORIGIN::LPort` references
    /// resolved cleanly inside this snapshot (enables 100% lock-free N/S crossing counting).
    ns_metadata_complete: bool,
    /// True iff `n_ports < (1 << 20)` and every cross-layer outgoing edge of layer `l` targets a
    /// snapshot port in layer `l + 1` (enables 100% lock-free hyperedge crossing counting).
    hyperedges_self_contained: bool,
    /// Whether every node in this snapshot has ports sorted by `PortSide`
    all_nodes_sorted_by_side: bool,
    /// Whether every node in this snapshot satisfies `node_is_pure_ew_io`
    all_nodes_pure_ew_io: bool,
    /// Whether any node in the snapshot has a nested graph
    has_any_nested_graph: bool,
    /// Whether any node in the snapshot is a NorthSouthPort dummy
    has_any_north_south: bool,
    /// Whether any port has degree > 1 (hyperedges)
    has_any_hyperedges: bool,
    /// Whether any node in the snapshot has non-empty BARYCENTER_ASSOCIATES
    has_any_barycenter_associates: bool,
    /// Whether any node in the snapshot has non-empty IN_LAYER_SUCCESSOR_CONSTRAINTS
    has_any_in_layer_constraints: bool,
    /// When true, P3 sweeps mutate `live_port_ids` directly without locking/rewriting
    /// `LNode.ports()` until `SweepCopy::transfer_node_and_port_orders_to_graph`.
    deferred_port_sync: bool,

    // ── Node → port CSR (indexed by flat node index) ─────────────────
    /// `node_port_offset[i]..node_port_offset[i+1]` indexes into `node_port_ids`
    node_port_offset: Vec<u32>,
    /// Flat list of initial port IDs belonging to each node (in iteration order)
    node_port_ids: Vec<u32>,
    /// Live mutable port order (same CSR offsets as `node_port_ids`), lock-free AtomicU32.
    live_port_ids: Vec<AtomicU32>,

    // ── Port attributes (indexed by port ID) ─────────────────────────
    port_side: Vec<PortSide>,
    /// flat node index of the port's owning node
    port_owner: Vec<u32>,
    /// Whether this port has at least one incident in-layer edge
    port_has_in_layer_edge: Vec<bool>,
    /// Compact 1-byte IO bitmask per port: bit 0 = has incoming, bit 1 = has outgoing
    port_io_flags: Vec<u8>,
    /// Single connected neighbor port ID when total degree == 1 (`u32::MAX` otherwise)
    port_single_neighbor: Vec<u32>,
    /// Encoded single cross-layer neighbor when total degree == 1 and `!port_has_in_layer_edge`:
    /// `>= 0` => outgoing target port ID; `<= -2` => incoming source port ID `(-v - 2) as u32`;
    /// `-1` => fallback (degree 0, degree > 1, or in-layer edge).
    port_single_non_in_layer_edge: Vec<i32>,

    // ── Layer-level precomputed flags ────────────────────────────────
    /// Whether layer `l` has any in-layer edge incident to West ports (`[l*2]`) or East ports (`[l*2+1]`)
    layer_side_has_in_layer: Vec<bool>,
    /// Whether all edges touching East of layer `l` go strictly to West of layer `l+1` and vice versa
    layer_pure_bipartite: Vec<bool>,
    /// Whether a crossing count can read the position of a port it did not index itself. See
    /// [`CrossMinSnapshot::reads_stale_port_positions`].
    reads_stale_port_positions: bool,

    // ── Port → incoming predecessor CSR (indexed by port ID) ─────────
    /// `port_in_offset[p]..port_in_offset[p+1]` indexes into `port_in_src`
    port_in_offset: Vec<u32>,
    /// Source port IDs (predecessors) for all ports
    port_in_src: Vec<u32>,

    // ── Port → outgoing successor CSR (indexed by port ID) ───────────
    /// `port_out_offset[p]..port_out_offset[p+1]` indexes into `port_out_tgt`
    port_out_offset: Vec<u32>,
    /// Target port IDs (successors) for all ports
    port_out_tgt: Vec<u32>,

    // ── Reverse maps (index → Arc ref) ────────────────────────────────
    /// flat node index → LNodeRef (for transferring results back to Arc graph)
    node_refs: Vec<LNodeRef>,
    /// port ID → LPortRef (for transferring results back to Arc graph)
    port_refs: Vec<Option<LPortRef>>,

    n_nodes: u32,
    n_ports: u32,
}

impl CrossMinSnapshot {
    /// Build a snapshot from the current node order.
    ///
    /// Must be called AFTER `init_initializables` so that all `graph_element().id`
    /// values are finalized. Locks each node/port/edge once during construction.
    pub fn build(order: &[Vec<LNodeRef>], n_ports: usize) -> Self {
        Self::build_with_options(order, n_ports, true)
    }

    pub(crate) fn build_with_options(
        order: &[Vec<LNodeRef>],
        n_ports: usize,
        collect_ns_metadata: bool,
    ) -> Self {
        let total_nodes: usize = order.iter().map(|l| l.len()).sum();

        let mut node_map = FxHashMap::with_capacity_and_hasher(total_nodes, Default::default());
        let mut port_map = FxHashMap::with_capacity_and_hasher(n_ports, Default::default());

        let mut node_graph_id = Vec::with_capacity(total_nodes);
        let mut node_layer = Vec::with_capacity(total_nodes);
        let mut node_type_vec = Vec::with_capacity(total_nodes);
        let mut node_has_nested_graph = Vec::with_capacity(total_nodes);
        let mut node_ports_fixed_order = Vec::with_capacity(total_nodes);
        let mut node_ports_sorted_by_side = Vec::with_capacity(total_nodes);
        let mut node_ports_immutable_order = Vec::with_capacity(total_nodes);
        let mut node_has_ns_ports = Vec::with_capacity(total_nodes);
        let mut has_any_nested_graph = false;
        let mut has_any_north_south = false;
        let mut has_any_barycenter_associates = false;
        let mut has_any_in_layer_constraints = false;
        let mut node_port_offset = Vec::with_capacity(total_nodes + 1);
        let mut node_port_ids = Vec::with_capacity(n_ports);
        let mut node_refs_vec: Vec<LNodeRef> = Vec::with_capacity(total_nodes);
        let mut port_refs_vec: Vec<Option<LPortRef>> = vec![None; n_ports];

        let mut port_side = vec![PortSide::Undefined; n_ports];
        let mut port_owner = vec![u32::MAX; n_ports];

        // Temp storage for per-port edge lists (converted to CSR after traversal)
        let mut port_in_lists: Vec<Vec<u32>> = vec![Vec::new(); n_ports];
        let mut port_out_lists: Vec<Vec<u32>> = vec![Vec::new(); n_ports];

        let mut flat_node_idx: u32 = 0;

        for (layer_index, layer_nodes) in order.iter().enumerate() {
            for node_ref in layer_nodes {
                let node_ptr = Arc::as_ptr(node_ref) as usize;
                node_map.insert(node_ptr, flat_node_idx);
                node_refs_vec.push(node_ref.clone());

                {
                    let mut node_guard = node_ref.lock();
                    node_graph_id.push(node_guard.shape().graph_element().id as u32);
                    node_layer.push(layer_index as u32);
                    let nt = node_guard.node_type();
                    node_type_vec.push(nt);
                    if nt == NodeType::NorthSouthPort {
                        has_any_north_south = true;
                    }
                    let has_nested = node_guard.nested_graph().is_some();
                    if has_nested {
                        has_any_nested_graph = true;
                    }
                    node_has_nested_graph.push(has_nested);
                    let constraints = node_guard
                        .get_property(LayeredOptions::PORT_CONSTRAINTS)
                        .unwrap_or(PortConstraints::Undefined);
                    node_ports_fixed_order.push(constraints.is_order_fixed());
                    if !has_any_barycenter_associates
                        && node_guard
                            .get_property(InternalProperties::BARYCENTER_ASSOCIATES)
                            .is_some_and(|v| !v.is_empty())
                    {
                        has_any_barycenter_associates = true;
                    }
                    if !has_any_in_layer_constraints
                        && node_guard
                            .get_property(InternalProperties::IN_LAYER_SUCCESSOR_CONSTRAINTS)
                            .is_some_and(|v| !v.is_empty())
                    {
                        has_any_in_layer_constraints = true;
                    }

                    node_port_offset.push(node_port_ids.len() as u32);
                    let mut ports_sorted = true;
                    let mut prev_side: Option<PortSide> = None;
                    let mut side_counts = [0u32; 5];

                    for port_ref in node_guard.ports() {
                        let port_ptr = Arc::as_ptr(port_ref) as usize;

                        {
                            let mut port_guard = port_ref.lock();
                            let pid = port_guard.shape().graph_element().id as u32;
                            let pid_usize = pid as usize;
                            let side = port_guard.side();
                            if let Some(prev) = prev_side {
                                if side < prev {
                                    ports_sorted = false;
                                }
                            }
                            prev_side = Some(side);
                            let side_idx = side as usize;
                            if side_idx < side_counts.len() {
                                side_counts[side_idx] += 1;
                            }

                            port_map.insert(port_ptr, pid);
                            node_port_ids.push(pid);

                            if pid_usize < n_ports {
                                port_side[pid_usize] = side;
                                port_owner[pid_usize] = flat_node_idx;
                                port_refs_vec[pid_usize] = Some(port_ref.clone());

                                // Collect incoming edge source ports. An edge may connect
                                // this port with itself: the port is locked already, and
                                // its id is `pid`.
                                for edge in port_guard.incoming_edges() {
                                    {
                                        let edge_guard = edge.lock();
                                        if let Some(src_port) = edge_guard.source() {
                                            let src_pid = if Arc::ptr_eq(&src_port, port_ref) {
                                                pid
                                            } else {
                                                let mut src_guard = src_port.lock();
                                                src_guard.shape().graph_element().id as u32
                                            };
                                            port_in_lists[pid_usize].push(src_pid);
                                        }
                                    }
                                }

                                // Collect outgoing edge target ports
                                for edge in port_guard.outgoing_edges() {
                                    {
                                        let edge_guard = edge.lock();
                                        if let Some(tgt_port) = edge_guard.target() {
                                            let tgt_pid = if Arc::ptr_eq(&tgt_port, port_ref) {
                                                pid
                                            } else {
                                                let mut tgt_guard = tgt_port.lock();
                                                tgt_guard.shape().graph_element().id as u32
                                            };
                                            port_out_lists[pid_usize].push(tgt_pid);
                                        }
                                    }
                                }
                            }
                        }
                    }

                    let max_per_side = side_counts.into_iter().max().unwrap_or(0);
                    let has_ns = side_counts[PortSide::North as usize] > 0
                        || side_counts[PortSide::South as usize] > 0;
                    node_ports_sorted_by_side.push(ports_sorted);
                    node_ports_immutable_order
                        .push(!has_nested && ports_sorted && max_per_side <= 1);
                    node_has_ns_ports.push(has_ns);
                }

                flat_node_idx += 1;
            }
        }
        // Sentinel for last node
        node_port_offset.push(node_port_ids.len() as u32);

        let live_port_ids: Vec<AtomicU32> = node_port_ids.iter().map(|&p| AtomicU32::new(p)).collect();

        // Convert per-port edge lists to CSR and precompute in-layer / pure-bipartite flags
        let mut has_any_hyperedges = false;
        let mut hyperedges_self_contained = n_ports < (1 << 20);
        let n_layers = order.len();
        let mut port_has_in_layer_edge = vec![false; n_ports];
        let mut layer_side_has_in_layer = vec![false; n_layers * 2];
        let mut layer_pure_bipartite = vec![true; n_layers];
        let mut reads_stale_port_positions = false;
        if n_layers > 0 {
            layer_pure_bipartite[n_layers - 1] = false;
        }

        for pid in 0..n_ports {
            if port_refs_vec[pid].is_none() {
                continue;
            }
            let in_list = &port_in_lists[pid];
            let out_list = &port_out_lists[pid];
            if in_list.len() + out_list.len() > 1 {
                has_any_hyperedges = true;
            }
            let p_layer = node_layer[port_owner[pid] as usize] as usize;
            let p_side = port_side[pid];
            for &other_pid in out_list {
                let o_usize = other_pid as usize;
                if o_usize >= n_ports || port_refs_vec[o_usize].is_none() {
                    hyperedges_self_contained = false;
                } else {
                    let o_layer = node_layer[port_owner[o_usize] as usize] as usize;
                    if o_layer != p_layer && o_layer != p_layer + 1 {
                        hyperedges_self_contained = false;
                    }
                }
            }
            for &other_pid in in_list.iter().chain(out_list.iter()) {
                let o_usize = other_pid as usize;
                if o_usize >= n_ports || port_refs_vec[o_usize].is_none() {
                    reads_stale_port_positions = true;
                    if p_layer < n_layers {
                        layer_pure_bipartite[p_layer] = false;
                    }
                    if p_layer > 0 && p_layer - 1 < n_layers {
                        layer_pure_bipartite[p_layer - 1] = false;
                    }
                    continue;
                }
                let o_layer = node_layer[port_owner[o_usize] as usize] as usize;
                let o_side = port_side[o_usize];
                // The counts index the EAST ports of the left layer and the WEST ports of the
                // right layer (between two layers), or the ports of one side (inside a layer).
                let both_ends_indexed = if o_layer == p_layer {
                    p_side == o_side && matches!(p_side, PortSide::East | PortSide::West)
                } else if o_layer == p_layer + 1 {
                    p_side == PortSide::East && o_side == PortSide::West
                } else if o_layer + 1 == p_layer {
                    p_side == PortSide::West && o_side == PortSide::East
                } else {
                    false
                };
                if !both_ends_indexed {
                    reads_stale_port_positions = true;
                }
                if o_layer == p_layer {
                    port_has_in_layer_edge[pid] = true;
                    if p_side == PortSide::West {
                        layer_side_has_in_layer[p_layer * 2] = true;
                    } else if p_side == PortSide::East {
                        layer_side_has_in_layer[p_layer * 2 + 1] = true;
                    }
                }
                if p_side == PortSide::East {
                    if o_layer != p_layer + 1 || o_side != PortSide::West {
                        layer_pure_bipartite[p_layer] = false;
                    }
                } else if p_side == PortSide::West && p_layer > 0
                    && (o_layer != p_layer - 1 || o_side != PortSide::East)
                {
                    layer_pure_bipartite[p_layer - 1] = false;
                }
            }
        }

        let mut port_in_offset = Vec::with_capacity(n_ports + 1);
        let mut port_in_src = Vec::new();
        port_in_offset.push(0);
        for list in &port_in_lists {
            port_in_src.extend_from_slice(list);
            port_in_offset.push(port_in_src.len() as u32);
        }

        let mut port_out_offset = Vec::with_capacity(n_ports + 1);
        let mut port_out_tgt = Vec::new();
        port_out_offset.push(0);
        for list in &port_out_lists {
            port_out_tgt.extend_from_slice(list);
            port_out_offset.push(port_out_tgt.len() as u32);
        }

        // Precompute per-port single-edge fast-path tables and 1-byte IO bitmask:
        // bit 0 (1): has incoming edge
        // bit 1 (2): has outgoing edge
        // bit 2 (4): has cross-layer incoming edge (source not in port's own layer)
        // bit 3 (8): has cross-layer outgoing edge (target not in port's own layer)
        // bit 4 (16): has PORT_DUMMY property (populated when has_any_north_south)
        let mut port_io_flags = vec![0u8; n_ports];
        let mut port_single_neighbor = vec![u32::MAX; n_ports];
        let mut port_single_non_in_layer_edge = vec![-1i32; n_ports];
        for pid in 0..n_ports {
            let in_start = port_in_offset[pid] as usize;
            let in_end = port_in_offset[pid + 1] as usize;
            let out_start = port_out_offset[pid] as usize;
            let out_end = port_out_offset[pid + 1] as usize;
            let in_len = in_end - in_start;
            let out_len = out_end - out_start;
            let mut flags = 0u8;
            let p_layer = if port_refs_vec[pid].is_some() {
                node_layer[port_owner[pid] as usize]
            } else {
                u32::MAX
            };
            if in_len > 0 {
                flags |= 1;
                if !port_has_in_layer_edge[pid] {
                    flags |= 4;
                } else {
                    for &src_pid in &port_in_src[in_start..in_end] {
                        let su = src_pid as usize;
                        if su >= n_ports
                            || port_refs_vec[su].is_none()
                            || node_layer[port_owner[su] as usize] != p_layer
                        {
                            flags |= 4;
                            break;
                        }
                    }
                }
            }
            if out_len > 0 {
                flags |= 2;
                if !port_has_in_layer_edge[pid] {
                    flags |= 8;
                } else {
                    for &tgt_pid in &port_out_tgt[out_start..out_end] {
                        let tu = tgt_pid as usize;
                        if tu >= n_ports
                            || port_refs_vec[tu].is_none()
                            || node_layer[port_owner[tu] as usize] != p_layer
                        {
                            flags |= 8;
                            break;
                        }
                    }
                }
            }
            port_io_flags[pid] = flags;
            if in_len + out_len == 1 {
                if out_len == 1 {
                    let other = port_out_tgt[out_start];
                    let other_in_snap = (other as usize) < n_ports
                        && port_refs_vec[other as usize].is_some();
                    if other_in_snap && other != u32::MAX {
                        port_single_neighbor[pid] = other;
                        if !port_has_in_layer_edge[pid] && other < i32::MAX as u32 - 1 {
                            port_single_non_in_layer_edge[pid] = other as i32;
                        }
                    }
                } else {
                    let other = port_in_src[in_start];
                    let other_in_snap = (other as usize) < n_ports
                        && port_refs_vec[other as usize].is_some();
                    if other_in_snap && other != u32::MAX {
                        port_single_neighbor[pid] = other;
                        if !port_has_in_layer_edge[pid] && other < i32::MAX as u32 - 1 {
                            port_single_non_in_layer_edge[pid] = -(other as i32) - 2;
                        }
                    }
                }
            }
        }

        // Precompute per-node input/output counts and contiguous East/West port sub-ranges
        let num_nodes = flat_node_idx as usize;
        let mut node_input_port_count = Vec::with_capacity(num_nodes);
        let mut node_output_port_count = Vec::with_capacity(num_nodes);
        let mut node_north_input_port_count = Vec::with_capacity(num_nodes);
        let mut node_is_pure_ew_io = Vec::with_capacity(num_nodes);
        let mut node_east_range = Vec::with_capacity(num_nodes);
        let mut node_west_range = Vec::with_capacity(num_nodes);
        let mut all_nodes_sorted_by_side = true;
        let mut all_nodes_pure_ew_io = true;
        for ni in 0..num_nodes {
            let start = node_port_offset[ni] as usize;
            let end = node_port_offset[ni + 1] as usize;
            let mut in_cnt = 0u32;
            let mut out_cnt = 0u32;
            let mut north_in_cnt = 0u32;
            let mut east_s = end as u32;
            let mut east_e = end as u32;
            let mut west_s = end as u32;
            let mut west_e = end as u32;
            let sorted = node_ports_sorted_by_side[ni];
            let mut pure_ew_io = sorted && !node_has_ns_ports[ni];
            if !sorted {
                all_nodes_sorted_by_side = false;
            }
            for (pos, &pid) in node_port_ids[start..end].iter().enumerate() {
                let abs_pos = (start + pos) as u32;
                let pid_u = pid as usize;
                let side = if pid_u < port_side.len() {
                    port_side[pid_u]
                } else {
                    PortSide::Undefined
                };
                let io = if pid_u < n_ports {
                    port_io_flags[pid_u] & 3
                } else {
                    0
                };
                if (io & 1) != 0 {
                    in_cnt += 1;
                    if side == PortSide::North {
                        north_in_cnt += 1;
                    }
                }
                if (io & 2) != 0 {
                    out_cnt += 1;
                }
                if sorted {
                    if side == PortSide::East {
                        if east_s == end as u32 {
                            east_s = abs_pos;
                        }
                        east_e = abs_pos + 1;
                        if io != 2 {
                            pure_ew_io = false;
                        }
                    } else if side == PortSide::West {
                        if west_s == end as u32 {
                            west_s = abs_pos;
                        }
                        west_e = abs_pos + 1;
                        if io != 1 {
                            pure_ew_io = false;
                        }
                    } else {
                        pure_ew_io = false;
                    }
                }
            }
            node_input_port_count.push(in_cnt);
            node_output_port_count.push(out_cnt);
            node_north_input_port_count.push(north_in_cnt);
            if !pure_ew_io {
                all_nodes_pure_ew_io = false;
            }
            node_is_pure_ew_io.push(pure_ew_io);
            node_east_range.push(if east_s < east_e { (east_s, east_e) } else { (0, 0) });
            node_west_range.push(if west_s < west_e { (west_s, west_e) } else { (0, 0) });
        }

        // Populate North/South crossing metadata only when requested and NorthSouthPort dummies exist.
        let mut node_in_layer_layout_unit = Vec::new();
        let mut port_dummy_node = Vec::new();
        let mut port_origin_port = Vec::new();
        let mut ns_metadata_complete = false;
        if collect_ns_metadata && has_any_north_south {
            ns_metadata_complete = true;
            node_in_layer_layout_unit.resize(num_nodes, u32::MAX);
            port_dummy_node.resize(n_ports, u32::MAX);
            port_origin_port.resize(n_ports, u32::MAX);
            for (ni, node_ref) in node_refs_vec.iter().enumerate() {
                let ng = node_ref.lock();
                if let Some(ilu) = ng
                    .get_property(InternalProperties::IN_LAYER_LAYOUT_UNIT)
                    .and_then(|w| w.upgrade())
                {
                    if let Some(&ilu_flat) = node_map.get(&(Arc::as_ptr(&ilu) as usize)) {
                        node_in_layer_layout_unit[ni] = ilu_flat;
                    } else {
                        ns_metadata_complete = false;
                    }
                }
                let nt = node_type_vec[ni];
                let start = node_port_offset[ni] as usize;
                let end = node_port_offset[ni + 1] as usize;
                match nt {
                    NodeType::Normal => {
                        for &pid in &node_port_ids[start..end] {
                            let pid_u = pid as usize;
                            if pid_u >= n_ports {
                                continue;
                            }
                            let side = port_side[pid_u];
                            if !matches!(side, PortSide::North | PortSide::South) {
                                continue;
                            }
                            if let Some(ref port_ref) = port_refs_vec[pid_u] {
                                let pg = port_ref.lock();
                                if let Some(dummy) = pg
                                    .get_property(InternalProperties::PORT_DUMMY)
                                    .and_then(|w| w.upgrade())
                                {
                                    port_io_flags[pid_u] |= 16;
                                    if let Some(&dummy_flat) =
                                        node_map.get(&(Arc::as_ptr(&dummy) as usize))
                                    {
                                        port_dummy_node[pid_u] = dummy_flat;
                                    } else {
                                        ns_metadata_complete = false;
                                    }
                                }
                            }
                        }
                    }
                    NodeType::NorthSouthPort => {
                        for &pid in &node_port_ids[start..end] {
                            let pid_u = pid as usize;
                            if pid_u >= n_ports {
                                continue;
                            }
                            if let Some(ref port_ref) = port_refs_vec[pid_u] {
                                let pg = port_ref.lock();
                                if let Some(Origin::LPort(orig)) =
                                    pg.get_property(InternalProperties::ORIGIN)
                                {
                                    if let Some(&orig_pid) =
                                        port_map.get(&(Arc::as_ptr(&orig) as usize))
                                    {
                                        port_origin_port[pid_u] = orig_pid;
                                    } else {
                                        ns_metadata_complete = false;
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        CrossMinSnapshot {
            node_map,
            port_map,
            node_graph_id,
            node_layer,
            node_type: node_type_vec,
            node_has_nested_graph,
            node_ports_fixed_order,
            node_ports_sorted_by_side,
            node_ports_immutable_order,
            node_has_ns_ports,
            node_input_port_count,
            node_output_port_count,
            node_north_input_port_count,
            node_is_pure_ew_io,
            node_east_range,
            node_west_range,
            live_ports_side_dirty: AtomicBool::new(false),
            live_ports_externally_written: AtomicBool::new(false),
            node_in_layer_layout_unit,
            port_dummy_node,
            port_origin_port,
            ns_metadata_complete,
            hyperedges_self_contained,
            all_nodes_sorted_by_side,
            all_nodes_pure_ew_io,
            has_any_nested_graph,
            has_any_north_south,
            has_any_hyperedges,
            has_any_barycenter_associates,
            has_any_in_layer_constraints,
            deferred_port_sync: false,
            node_port_offset,
            node_port_ids,
            live_port_ids,
            node_refs: node_refs_vec,
            port_refs: port_refs_vec,
            port_side,
            port_owner,
            port_has_in_layer_edge,
            port_io_flags,
            port_single_neighbor,
            port_single_non_in_layer_edge,
            layer_side_has_in_layer,
            layer_pure_bipartite,
            reads_stale_port_positions,
            port_in_offset,
            port_in_src,
            port_out_offset,
            port_out_tgt,
            n_nodes: flat_node_idx,
            n_ports: n_ports as u32,
        }
    }

    /// Enable lock-free deferred port order updates inside `live_port_ids` during P3 sweeps.
    pub fn enable_deferred_port_sync(&mut self) {
        self.deferred_port_sync = true;
    }

    // ── Lock-free ID lookups (replaces port_id() / node_id() / layer_index()) ──

    /// Get port's `graph_element().id` from its Arc pointer, without locking.
    #[inline]
    pub fn port_id(&self, port: &crate::org::eclipse::elk::alg::layered::graph::LPortRef) -> u32 {
        let ptr = Arc::as_ptr(port) as usize;
        self.port_map.get(&ptr).copied().unwrap_or(0)
    }

    /// Get node's `graph_element().id` (per-layer position) from its Arc pointer.
    #[inline]
    pub fn node_id(&self, node: &LNodeRef) -> u32 {
        let ptr = Arc::as_ptr(node) as usize;
        self.node_map
            .get(&ptr)
            .map(|&flat| self.node_graph_id[flat as usize])
            .unwrap_or(0)
    }

    /// Get node's layer index from its Arc pointer.
    #[inline]
    pub fn node_layer_index(&self, node: &LNodeRef) -> u32 {
        let ptr = Arc::as_ptr(node) as usize;
        self.node_map
            .get(&ptr)
            .map(|&flat| self.node_layer[flat as usize])
            .unwrap_or(0)
    }

    /// Get the flat (global) node index from its Arc pointer.
    #[inline]
    pub fn node_flat_index(&self, node: &LNodeRef) -> u32 {
        let ptr = Arc::as_ptr(node) as usize;
        self.node_map.get(&ptr).copied().unwrap_or(0)
    }

    pub(crate) fn has_unique_nodes(&self) -> bool {
        self.node_map.len() == self.n_nodes as usize
    }

    /// Resolve a caller-supplied reference order only when no live index order
    /// accompanies it (e.g. greedy switching or hierarchical sweeps).
    pub(crate) fn layer_indices<'a>(
        &self,
        nodes: &[LNodeRef],
        indexed: Option<&'a [u32]>,
        scratch: &'a mut Vec<u32>,
    ) -> &'a [u32] {
        if let Some(indexed) = indexed {
            return indexed;
        }
        scratch.clear();
        scratch.extend(nodes.iter().map(|n| self.node_flat_index(n)));
        scratch
    }

    /// Check if two nodes are in the same layer, without locking.
    #[inline]
    pub fn same_layer(&self, a: &LNodeRef, b: &LNodeRef) -> bool {
        self.node_layer_index(a) == self.node_layer_index(b)
    }

    // ── CSR accessors ──────────────────────────────────────────────────

    /// Port IDs belonging to a node (by flat node index).
    #[inline]
    pub fn node_ports(&self, flat_node: u32) -> &[u32] {
        let start = self.node_port_offset[flat_node as usize] as usize;
        let end = self.node_port_offset[flat_node as usize + 1] as usize;
        &self.node_port_ids[start..end]
    }

    /// Live mutable port IDs slice (AtomicU32) belonging to a node.
    #[inline]
    pub fn live_node_ports(&self, flat_node: u32) -> &[AtomicU32] {
        let start = self.node_port_offset[flat_node as usize] as usize;
        let end = self.node_port_offset[flat_node as usize + 1] as usize;
        &self.live_port_ids[start..end]
    }

    /// Read live port IDs of `flat_node` into `out` (zero locks, zero hash lookups).
    #[inline]
    pub fn read_live_node_ports(&self, flat_node: u32, out: &mut Vec<u32>) {
        out.clear();
        for slot in self.live_node_ports(flat_node) {
            out.push(slot.load(Ordering::Relaxed));
        }
    }

    /// Write updated port order for `flat_node` into `live_port_ids`.
    #[inline]
    pub fn write_live_node_ports(&self, flat_node: u32, pids: &[u32]) {
        self.live_ports_externally_written
            .store(true, Ordering::Relaxed);
        self.write_live_node_ports_unchecked(flat_node, pids);
    }

    /// Internal write from the port distributor after full-node sorting (does not mark external write).
    #[inline]
    pub(crate) fn write_live_node_ports_unchecked(&self, flat_node: u32, pids: &[u32]) {
        let ni = flat_node as usize;
        let base = self.node_port_offset[ni] as usize;
        let end = self.node_port_offset[ni + 1] as usize;
        let slots = &self.live_port_ids[base..end];
        assert_eq!(slots.len(), pids.len());
        if !self.live_ports_side_dirty.load(Ordering::Relaxed)
            && self.node_ports_sorted_by_side[ni]
        {
            let (es, ee) = self.node_east_range[ni];
            let (ws, we) = self.node_west_range[ni];
            let mut dirty = false;
            if es < ee {
                let s = es as usize - base;
                let e = ee as usize - base;
                if pids.len() < e
                    || pids[s..e].iter().any(|&p| self.port_side_of(p) != PortSide::East)
                {
                    dirty = true;
                }
            }
            if !dirty && ws < we {
                let s = ws as usize - base;
                let e = we as usize - base;
                if pids.len() < e
                    || pids[s..e].iter().any(|&p| self.port_side_of(p) != PortSide::West)
                {
                    dirty = true;
                }
            }
            if dirty {
                self.live_ports_side_dirty.store(true, Ordering::Relaxed);
            }
        }
        for (slot, &pid) in slots.iter().zip(pids.iter()) {
            slot.store(pid, Ordering::Relaxed);
        }
    }

    /// Whether any `write_live_node_ports` call wrote ports outside their recorded side ranges.
    #[inline]
    pub fn live_ports_side_dirty(&self) -> bool {
        self.live_ports_side_dirty.load(Ordering::Relaxed)
    }

    /// Whether any public `write_live_node_ports` call externally mutated `live_port_ids`.
    #[inline]
    pub fn live_ports_externally_written(&self) -> bool {
        self.live_ports_externally_written.load(Ordering::Relaxed)
    }

    /// Whether P3 sweeps update `live_port_ids` directly without mutating `LNode.ports()`.
    #[inline]
    pub fn deferred_port_sync(&self) -> bool {
        self.deferred_port_sync
    }

    /// Whether any node in this graph has a nested graph.
    #[inline]
    pub fn has_any_nested_graph(&self) -> bool {
        self.has_any_nested_graph
    }

    /// Whether any node in this graph is a NorthSouthPort dummy.
    #[inline]
    pub fn has_any_north_south(&self) -> bool {
        self.has_any_north_south
    }

    /// Whether any port in this graph has degree > 1 (hyperedge).
    #[inline]
    pub fn has_any_hyperedges(&self) -> bool {
        self.has_any_hyperedges
    }

    /// Whether a node has any North or South ports.
    #[inline]
    pub fn node_has_ns_ports(&self, flat_node: u32) -> bool {
        let idx = flat_node as usize;
        idx < self.node_has_ns_ports.len() && self.node_has_ns_ports[idx]
    }

    /// Number of ports on `flat_node` with at least one incoming edge.
    #[inline]
    pub fn node_input_port_count(&self, flat_node: u32) -> usize {
        self.node_input_port_count[flat_node as usize] as usize
    }

    /// Number of ports on `flat_node` with at least one outgoing edge.
    #[inline]
    pub fn node_output_port_count(&self, flat_node: u32) -> usize {
        self.node_output_port_count[flat_node as usize] as usize
    }

    /// Number of North ports on `flat_node` with at least one incoming edge.
    #[inline]
    pub fn node_north_input_port_count(&self, flat_node: u32) -> usize {
        self.node_north_input_port_count[flat_node as usize] as usize
    }

    /// True iff `flat_node` has sorted E/W-only ports where all East are out-only and all West are in-only.
    #[inline]
    pub fn node_is_pure_ew_io(&self, flat_node: u32) -> bool {
        self.node_is_pure_ew_io[flat_node as usize]
    }

    /// True iff `flat_node` has sorted ports consisting exclusively of East and West ports.
    #[inline]
    pub fn node_has_only_ew_ports(&self, flat_node: u32) -> bool {
        let i = flat_node as usize;
        if !self.node_ports_sorted_by_side[i] {
            return false;
        }
        let total = self.node_port_offset[i + 1] - self.node_port_offset[i];
        let (es, ee) = self.node_east_range[i];
        let (ws, we) = self.node_west_range[i];
        (ee - es) + (we - ws) == total
    }

    /// Flat node index of `IN_LAYER_LAYOUT_UNIT` (or `u32::MAX` if none).
    #[inline]
    pub fn node_in_layer_layout_unit(&self, flat_node: u32) -> u32 {
        self.node_in_layer_layout_unit
            .get(flat_node as usize)
            .copied()
            .unwrap_or(u32::MAX)
    }

    /// Flat node index of `PORT_DUMMY` for `port_id` (or `u32::MAX` if none).
    #[inline]
    pub fn port_dummy_node(&self, port_id: u32) -> u32 {
        self.port_dummy_node
            .get(port_id as usize)
            .copied()
            .unwrap_or(u32::MAX)
    }

    /// Port ID of `ORIGIN::LPort` for `port_id` (or `u32::MAX` if none).
    #[inline]
    pub fn port_origin_port(&self, port_id: u32) -> u32 {
        self.port_origin_port
            .get(port_id as usize)
            .copied()
            .unwrap_or(u32::MAX)
    }

    /// Whether North/South crossing metadata is complete for lock-free counting.
    #[inline]
    pub fn ns_metadata_complete(&self) -> bool {
        self.ns_metadata_complete
    }

    /// Whether all cross-layer outgoing edges target adjacent snapshot layers within packed corner bounds.
    #[inline]
    pub fn hyperedges_self_contained(&self) -> bool {
        self.hyperedges_self_contained
    }

    /// Whether every node in this snapshot has ports grouped in `PortSide` order.
    #[inline]
    pub fn all_nodes_sorted_by_side(&self) -> bool {
        self.all_nodes_sorted_by_side
    }

    /// Whether every node in this snapshot satisfies `node_is_pure_ew_io`.
    #[inline]
    pub fn all_nodes_pure_ew_io(&self) -> bool {
        self.all_nodes_pure_ew_io
    }

    /// Contiguous live East or West ports slice for `flat_node` (valid when `node_ports_sorted_by_side`).
    #[inline]
    pub fn live_node_side_ports(&self, flat_node: u32, side: PortSide) -> &[AtomicU32] {
        let (s, e) = match side {
            PortSide::East => self.node_east_range[flat_node as usize],
            PortSide::West => self.node_west_range[flat_node as usize],
            _ => (0, 0),
        };
        &self.live_port_ids[s as usize..e as usize]
    }

    /// Contiguous live East ports slice for `flat_node` (valid when `node_ports_sorted_by_side`).
    #[inline]
    pub fn live_node_east_ports(&self, flat_node: u32) -> &[AtomicU32] {
        let (s, e) = self.node_east_range[flat_node as usize];
        &self.live_port_ids[s as usize..e as usize]
    }

    /// Contiguous live West ports slice for `flat_node` (valid when `node_ports_sorted_by_side`).
    #[inline]
    pub fn live_node_west_ports(&self, flat_node: u32) -> &[AtomicU32] {
        let (s, e) = self.node_west_range[flat_node as usize];
        &self.live_port_ids[s as usize..e as usize]
    }

    /// Contiguous static East or West ports slice for `flat_node` (valid when `node_ports_sorted_by_side`).
    #[inline]
    pub fn node_side_ports(&self, flat_node: u32, side: PortSide) -> &[u32] {
        let (s, e) = match side {
            PortSide::East => self.node_east_range[flat_node as usize],
            PortSide::West => self.node_west_range[flat_node as usize],
            _ => (0, 0),
        };
        &self.node_port_ids[s as usize..e as usize]
    }

    /// Single connected neighbor port ID when total degree == 1 (`u32::MAX` otherwise).
    #[inline]
    pub fn port_single_neighbor(&self, port_id: u32) -> u32 {
        let pid = port_id as usize;
        if pid < self.port_single_neighbor.len() {
            self.port_single_neighbor[pid]
        } else {
            u32::MAX
        }
    }

    /// Whether `port_id` has at least one incoming edge (1-byte lookup).
    #[inline]
    pub fn port_has_in(&self, port_id: u32) -> bool {
        let pid = port_id as usize;
        pid < self.port_io_flags.len() && (self.port_io_flags[pid] & 1) != 0
    }

    /// Whether `port_id` has at least one outgoing edge (1-byte lookup).
    #[inline]
    pub fn port_has_out(&self, port_id: u32) -> bool {
        let pid = port_id as usize;
        pid < self.port_io_flags.len() && (self.port_io_flags[pid] & 2) != 0
    }

    /// Whether `port_id` has at least one cross-layer incoming edge (1-byte lookup).
    #[inline]
    pub fn port_has_cross_in(&self, port_id: u32) -> bool {
        let pid = port_id as usize;
        pid < self.port_io_flags.len() && (self.port_io_flags[pid] & 4) != 0
    }

    /// Whether `port_id` has at least one cross-layer outgoing edge (1-byte lookup).
    #[inline]
    pub fn port_has_cross_out(&self, port_id: u32) -> bool {
        let pid = port_id as usize;
        pid < self.port_io_flags.len() && (self.port_io_flags[pid] & 8) != 0
    }

    /// Whether `port_id` has a `PORT_DUMMY` property (1-byte lookup; valid when `has_any_north_south`).
    #[inline]
    pub fn port_has_dummy(&self, port_id: u32) -> bool {
        let pid = port_id as usize;
        pid < self.port_io_flags.len() && (self.port_io_flags[pid] & 16) != 0
    }

    /// Contiguous `[start, end)` range in `node_port_ids` / `live_port_ids` for `flat_node`.
    #[inline]
    pub fn node_port_range(&self, flat_node: u32) -> (usize, usize) {
        let i = flat_node as usize;
        (
            self.node_port_offset[i] as usize,
            self.node_port_offset[i + 1] as usize,
        )
    }

    /// Snapshot all live port IDs into a single flat buffer in one contiguous pass.
    #[inline]
    pub fn copy_all_live_ports(&self, dst: &mut Vec<u32>) {
        dst.clear();
        dst.reserve(self.live_port_ids.len());
        for slot in &self.live_port_ids {
            dst.push(slot.load(Ordering::Relaxed));
        }
    }

    /// Encoded single cross-layer neighbor (`>= 0` outgoing target, `<= -2` incoming `(-v-2)`, `-1` fallback).
    #[inline]
    pub fn port_single_non_in_layer_edge(&self, port_id: u32) -> i32 {
        let pid = port_id as usize;
        if pid < self.port_single_non_in_layer_edge.len() {
            self.port_single_non_in_layer_edge[pid]
        } else {
            -1
        }
    }

    /// Whether a port has at least one incident in-layer edge.
    #[inline]
    pub fn port_has_in_layer_edge(&self, port_id: u32) -> bool {
        let pid = port_id as usize;
        pid < self.port_has_in_layer_edge.len() && self.port_has_in_layer_edge[pid]
    }

    /// Whether layer `layer_idx` has any in-layer edges on `side` (West/East).
    #[inline]
    pub fn layer_side_has_in_layer_edges(&self, layer_idx: usize, side: PortSide) -> bool {
        let offset = match side {
            PortSide::West => 0,
            PortSide::East => 1,
            _ => return true,
        };
        let idx = layer_idx * 2 + offset;
        idx < self.layer_side_has_in_layer.len() && self.layer_side_has_in_layer[idx]
    }

    /// Whether the graph has an edge with an end that the crossing counts do not index: an edge
    /// between two layers that does not run from an EAST port to a WEST port, or an edge inside
    /// a layer with its ends on different sides. A port with incoming and outgoing edges on a
    /// node with free port sides gives such an edge.
    ///
    /// Java's `CrossingsCounter` reads the position of every edge end from its `portPositions`
    /// array. For such an end it reads what an earlier count left there, and it ends with an
    /// `ArrayIndexOutOfBoundsException` if that position is outside the index tree. The result
    /// then depends on every earlier write to the array, so the counters write it exactly as
    /// Java does: no deferred port order, no count that skips or renumbers positions, and one
    /// array for `HyperedgeCrossingsCounter` and `CrossingsCounter` as in `AllCrossingsCounter`.
    #[inline]
    pub fn reads_stale_port_positions(&self) -> bool {
        self.reads_stale_port_positions
    }

    /// Whether every edge between East of `left_layer` and West of `left_layer + 1` is strictly bipartite.
    #[inline]
    pub fn is_layer_pair_pure_bipartite(&self, left_layer: usize) -> bool {
        left_layer < self.layer_pure_bipartite.len() && self.layer_pure_bipartite[left_layer]
    }

    /// Source port IDs of incoming edges to a port (predecessors).
    #[inline]
    pub fn port_predecessors(&self, port_id: u32) -> &[u32] {
        let pid = port_id as usize;
        if pid >= self.n_ports as usize {
            return &[];
        }
        let start = self.port_in_offset[pid] as usize;
        let end = self.port_in_offset[pid + 1] as usize;
        &self.port_in_src[start..end]
    }

    /// Target port IDs of outgoing edges from a port (successors).
    #[inline]
    pub fn port_successors(&self, port_id: u32) -> &[u32] {
        let pid = port_id as usize;
        if pid >= self.n_ports as usize {
            return &[];
        }
        let start = self.port_out_offset[pid] as usize;
        let end = self.port_out_offset[pid + 1] as usize;
        &self.port_out_tgt[start..end]
    }

    /// Get the flat node index of a port's owning node (`u32::MAX` if outside snapshot).
    #[inline]
    pub fn port_owner_flat(&self, port_id: u32) -> u32 {
        let pid = port_id as usize;
        if pid < self.n_ports as usize {
            self.port_owner[pid]
        } else {
            u32::MAX
        }
    }

    /// Get the layer index of a port's owning node (`u32::MAX` if outside snapshot).
    #[inline]
    pub fn port_owner_layer(&self, port_id: u32) -> u32 {
        let flat = self.port_owner_flat(port_id) as usize;
        if flat < self.n_nodes as usize {
            self.node_layer[flat]
        } else {
            u32::MAX
        }
    }

    /// Get the side of a port.
    #[inline]
    pub fn port_side_of(&self, port_id: u32) -> PortSide {
        let pid = port_id as usize;
        if pid < self.n_ports as usize {
            self.port_side[pid]
        } else {
            PortSide::Undefined
        }
    }

    /// Check if a node has a nested graph (cached, no lock needed).
    #[inline]
    pub fn node_has_nested_graph(&self, flat_node: u32) -> bool {
        let idx = flat_node as usize;
        idx < self.node_has_nested_graph.len() && self.node_has_nested_graph[idx]
    }

    /// Check if a node has fixed port order (cached, no lock needed).
    #[inline]
    pub fn node_ports_fixed_order(&self, flat_node: u32) -> bool {
        let idx = flat_node as usize;
        idx < self.node_ports_fixed_order.len() && self.node_ports_fixed_order[idx]
    }

    /// Check if a node's initial ports were already sorted by PortSide.
    #[inline]
    pub fn node_ports_sorted_by_side(&self, flat_node: u32) -> bool {
        let idx = flat_node as usize;
        idx < self.node_ports_sorted_by_side.len() && self.node_ports_sorted_by_side[idx]
    }

    /// Check if a node's port order is immutable during P3 sweeps.
    #[inline]
    pub fn node_ports_immutable_order(&self, flat_node: u32) -> bool {
        let idx = flat_node as usize;
        idx < self.node_ports_immutable_order.len() && self.node_ports_immutable_order[idx]
    }

    /// Whether any node in this graph has BARYCENTER_ASSOCIATES.
    #[inline]
    pub fn has_any_barycenter_associates(&self) -> bool {
        self.has_any_barycenter_associates
    }

    /// Whether any node in this graph has IN_LAYER_SUCCESSOR_CONSTRAINTS.
    #[inline]
    pub fn has_any_in_layer_constraints(&self) -> bool {
        self.has_any_in_layer_constraints
    }

    /// Get the node type for a flat node index.
    #[inline]
    pub fn node_type_of(&self, flat_node: u32) -> NodeType {
        let idx = flat_node as usize;
        if idx < self.n_nodes as usize {
            self.node_type[idx]
        } else {
            NodeType::Normal
        }
    }

    /// Get the graph_element().id (per-layer position) for a flat node index.
    #[inline]
    pub fn node_graph_id_of(&self, flat_node: u32) -> u32 {
        let idx = flat_node as usize;
        if idx < self.n_nodes as usize {
            self.node_graph_id[idx]
        } else {
            0
        }
    }

    /// Get the layer index for a flat node index.
    #[inline]
    pub fn node_layer_of(&self, flat_node: u32) -> u32 {
        let idx = flat_node as usize;
        if idx < self.n_nodes as usize {
            self.node_layer[idx]
        } else {
            0
        }
    }

    /// Total number of ports in the snapshot.
    #[inline]
    pub fn n_ports(&self) -> u32 {
        self.n_ports
    }

    /// Total number of nodes in the snapshot.
    #[inline]
    pub fn n_nodes(&self) -> u32 {
        self.n_nodes
    }

    // ── Reverse maps (index → Arc ref) ──────────────────────────────────

    /// Get the Arc node reference for a flat node index.
    #[inline]
    pub fn node_ref(&self, flat_idx: u32) -> &LNodeRef {
        &self.node_refs[flat_idx as usize]
    }

    /// Get the Arc port reference for a port ID.
    #[inline]
    pub fn port_ref_opt(&self, port_id: u32) -> Option<&LPortRef> {
        self.port_refs.get(port_id as usize)?.as_ref()
    }
}
