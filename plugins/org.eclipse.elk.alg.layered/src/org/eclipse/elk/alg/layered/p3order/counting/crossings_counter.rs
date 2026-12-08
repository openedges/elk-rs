use std::collections::VecDeque;
use std::sync::atomic::Ordering as AtomicOrdering;
use std::sync::Arc;

use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;
use org_eclipse_elk_core::org::eclipse::elk::core::util::pair::Pair;

use crate::org::eclipse::elk::alg::layered::graph::{ArenaSync, LEdgeRef, LNodeRef, LPortRef, NodeType};
use crate::org::eclipse::elk::alg::layered::options::{InternalProperties, Origin};
use crate::org::eclipse::elk::alg::layered::p3order::counting::{
    in_north_south_east_west_order, BinaryIndexedTree,
};
use crate::org::eclipse::elk::alg::layered::p3order::cross_min_snapshot::CrossMinSnapshot;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::elk_mutex::Mutex;

pub struct CrossingsCounter {
    port_positions: Vec<i32>,
    index_tree: BinaryIndexedTree,
    ends: VecDeque<i32>,
    node_cardinalities: Vec<i32>,
    snapshot: Option<Arc<CrossMinSnapshot>>,
    /// The graph has an edge end that the counts do not index
    /// (`CrossMinSnapshot::reads_stale_port_positions`): write `port_positions` exactly as
    /// Java does and fail like Java for a position outside the index tree.
    java_port_positions: bool,
    arena_sync: Option<Arc<ArenaSync>>,
    /// Reusable scratch buffer for edge collection
    scratch_edge_buf: Vec<LEdgeRef>,
    /// Reusable scratch buffer for snapshot port IDs across crossing count calls
    scratch_port_ids: Vec<u32>,
    /// Reusable scratch buffer for per-node side-filtered port IDs
    scratch_filtered: Vec<u32>,
    /// Reusable flat Vec for pending Fenwick tree insertions in snapshot paths
    scratch_ends: Vec<usize>,
    /// Reusable power-of-2 Barth-Junger-Mutzel accumulator tree for branchless pure-bipartite counting
    bjm_tree: Vec<i32>,
    /// Reusable flat stack for lock-free North/South port crossing counting
    scratch_ns_stack: Vec<u32>,
}

impl CrossingsCounter {
    pub fn new(port_positions: Vec<i32>) -> Self {
        CrossingsCounter {
            port_positions,
            index_tree: BinaryIndexedTree::new(0),
            ends: VecDeque::new(),
            node_cardinalities: Vec::new(),
            snapshot: None,
            java_port_positions: false,
            arena_sync: None,
            scratch_edge_buf: Vec::new(),
            scratch_port_ids: Vec::new(),
            scratch_filtered: Vec::new(),
            scratch_ends: Vec::new(),
            bjm_tree: Vec::new(),
            scratch_ns_stack: Vec::new(),
        }
    }

    pub fn set_snapshot(&mut self, snapshot: Arc<CrossMinSnapshot>) {
        let n_ports = snapshot.n_ports() as usize;
        if self.port_positions.len() < n_ports {
            self.port_positions.resize(n_ports, 0);
        }
        self.java_port_positions = snapshot.reads_stale_port_positions();
        self.index_tree
            .set_fail_outside_tree(self.java_port_positions);
        self.snapshot = Some(snapshot);
    }

    pub fn set_arena_sync(&mut self, sync: Arc<ArenaSync>) {
        self.arena_sync = Some(sync);
    }

    /// Java indexes its arrays with every position it reads and ends with an
    /// `ArrayIndexOutOfBoundsException` for one outside the index tree. A counter whose
    /// position array holds exactly what Java's holds ends at the same place.
    pub(crate) fn set_fail_outside_tree(&mut self, fail: bool) {
        self.index_tree.set_fail_outside_tree(fail);
    }

    /// The position array. Java's `AllCrossingsCounter` gives one array to
    /// `HyperedgeCrossingsCounter` and `CrossingsCounter`.
    pub(crate) fn port_positions_mut(&mut self) -> &mut Vec<i32> {
        &mut self.port_positions
    }

    #[inline]
    fn port_id_of(&self, port: &LPortRef) -> usize {
        if let Some(ref snap) = self.snapshot {
            snap.port_id(port) as usize
        } else {
            port_id(port)
        }
    }

    #[inline]
    fn node_id_of(&self, node: &LNodeRef) -> usize {
        if let Some(ref snap) = self.snapshot {
            snap.node_id(node) as usize
        } else {
            node_id(node)
        }
    }

    pub fn count_crossings_between_layers(
        &mut self,
        left_layer: &[LNodeRef],
        right_layer: &[LNodeRef],
    ) -> i32 {
        if left_layer.is_empty() && right_layer.is_empty() {
            return 0;
        }
        let snap = self.snapshot.clone();
        if let Some(ref snap) = snap {
            if !left_layer.is_empty() && !right_layer.is_empty() {
                let left_l = snap.node_layer_index(&left_layer[0]) as usize;
                let right_l = snap.node_layer_index(&right_layer[0]) as usize;
                // The fast count numbers the ports of the right layer from zero and does not
                // write the positions of the left layer.
                if right_l == left_l + 1
                    && snap.is_layer_pair_pure_bipartite(left_l)
                    && !self.java_port_positions
                {
                    return self.count_crossings_pure_bipartite_snap(snap, left_layer, right_layer);
                }
            }
            let mut port_ids = std::mem::take(&mut self.scratch_port_ids);
            port_ids.clear();
            self.init_positions_snap(snap, left_layer, &mut port_ids, PortSide::East, true, false);
            self.init_positions_snap(snap, right_layer, &mut port_ids, PortSide::West, false, false);
            self.index_tree.reset(port_ids.len());
            let result = self.count_crossings_on_ports_snap(snap, &port_ids);
            self.scratch_port_ids = port_ids;
            result
        } else {
            let ports = self.init_port_positions_counter_clockwise(left_layer, right_layer);
            self.index_tree.reset(ports.len());
            self.count_crossings_on_ports(&ports)
        }
    }

    /// Exact fast path using pre-mapped flat node indices (`AllCrossingsCounter` hot path)
    /// and a fixed-depth branchless Barth-Junger-Mutzel power-of-2 accumulator tree.
    pub(crate) fn count_crossings_pure_bipartite_flats(
        &mut self,
        snap: &CrossMinSnapshot,
        left_flats: &[u32],
        right_flats: &[u32],
    ) -> i32 {
        let n_ports = snap.n_ports() as usize;
        if self.port_positions.len() < n_ports {
            self.port_positions.resize(n_ports, 0);
        }

        let mut right_count = 0i32;
        let all_sorted = snap.all_nodes_sorted_by_side() && !snap.live_ports_side_dirty();
        if all_sorted {
            for &flat in right_flats.iter().rev() {
                for slot in snap.live_node_west_ports(flat) {
                    let pid = slot.load(AtomicOrdering::Relaxed);
                    self.port_positions[pid as usize] = right_count;
                    right_count += 1;
                }
            }
        } else {
            for &flat in right_flats.iter().rev() {
                for slot in snap.live_node_ports(flat) {
                    let pid = slot.load(AtomicOrdering::Relaxed);
                    if snap.port_side_of(pid) == PortSide::West {
                        self.port_positions[pid as usize] = right_count;
                        right_count += 1;
                    }
                }
            }
        }

        if right_count <= 1 {
            return 0;
        }
        let rc = right_count as usize;
        let tree_len = rc + 1;
        if self.bjm_tree.len() < tree_len {
            self.bjm_tree.resize(tree_len, 0);
        }
        let tree = &mut self.bjm_tree[..tree_len];
        tree.fill(0);

        let mut crossings = 0i32;
        let port_positions = &self.port_positions;
        let ends = &mut self.scratch_ends;

        macro_rules! bjm_process_east_port {
            ($pid:expr) => {{
                let other = snap.port_single_neighbor($pid);
                if other != u32::MAX {
                    let end_pos = port_positions[other as usize] as usize;
                    if end_pos < rc {
                        let mut q = end_pos;
                        while q > 0 {
                            crossings += tree[q];
                            q &= q - 1;
                        }
                        let mut u = end_pos + 1;
                        while u <= rc {
                            tree[u] += 1;
                            u += u & u.wrapping_neg();
                        }
                    }
                } else {
                    let preds = snap.port_predecessors($pid);
                    let succs = snap.port_successors($pid);
                    if !preds.is_empty() || !succs.is_empty() {
                        ends.clear();
                        for &other_pid in preds {
                            let end_pos = port_positions[other_pid as usize] as usize;
                            if end_pos < rc {
                                let mut q = end_pos;
                                while q > 0 {
                                    crossings += tree[q];
                                    q &= q - 1;
                                }
                                ends.push(end_pos);
                            }
                        }
                        for &other_pid in succs {
                            let end_pos = port_positions[other_pid as usize] as usize;
                            if end_pos < rc {
                                let mut q = end_pos;
                                while q > 0 {
                                    crossings += tree[q];
                                    q &= q - 1;
                                }
                                ends.push(end_pos);
                            }
                        }
                        for &end_pos in ends.iter() {
                            let mut u = end_pos + 1;
                            while u <= rc {
                                tree[u] += 1;
                                u += u & u.wrapping_neg();
                            }
                        }
                    }
                }
            }};
        }

        if all_sorted {
            for &flat in left_flats {
                for slot in snap.live_node_east_ports(flat) {
                    let pid = slot.load(AtomicOrdering::Relaxed);
                    bjm_process_east_port!(pid);
                }
            }
        } else {
            for &flat in left_flats {
                for slot in snap.live_node_ports(flat) {
                    let pid = slot.load(AtomicOrdering::Relaxed);
                    if snap.port_side_of(pid) == PortSide::East {
                        bjm_process_east_port!(pid);
                    }
                }
            }
        }

        crossings
    }

    /// Exact fast path when every edge touching East of `left_layer` connects strictly
    /// to West of `right_layer` and vice versa (no in-layer or cross-side edges).
    /// Uses a fixed-depth branchless Barth-Junger-Mutzel power-of-2 accumulator tree.
    fn count_crossings_pure_bipartite_snap(
        &mut self,
        snap: &CrossMinSnapshot,
        left_layer: &[LNodeRef],
        right_layer: &[LNodeRef],
    ) -> i32 {
        let deferred = snap.deferred_port_sync();
        let n_ports = snap.n_ports() as usize;
        if self.port_positions.len() < n_ports {
            self.port_positions.resize(n_ports, 0);
        }

        // 1. Index right_layer West ports bottom-up (need_reverse = false for West + bottom-up).
        let mut right_count = 0i32;
        let all_sorted = snap.all_nodes_sorted_by_side() && !snap.live_ports_side_dirty();
        if deferred && all_sorted {
            for node in right_layer.iter().rev() {
                let flat = snap.node_flat_index(node);
                for slot in snap.live_node_west_ports(flat) {
                    let pid = slot.load(AtomicOrdering::Relaxed);
                    self.port_positions[pid as usize] = right_count;
                    right_count += 1;
                }
            }
        } else if deferred {
            for node in right_layer.iter().rev() {
                let flat = snap.node_flat_index(node);
                for slot in snap.live_node_ports(flat) {
                    let pid = slot.load(AtomicOrdering::Relaxed);
                    if snap.port_side_of(pid) == PortSide::West {
                        self.port_positions[pid as usize] = right_count;
                        right_count += 1;
                    }
                }
            }
        } else {
            for node in right_layer.iter().rev() {
                let flat = snap.node_flat_index(node);
                if snap.node_ports_immutable_order(flat) {
                    for &pid in snap.node_ports(flat) {
                        if snap.port_side_of(pid) == PortSide::West {
                            self.port_positions[pid as usize] = right_count;
                            right_count += 1;
                        }
                    }
                } else {
                    let node_guard = node.lock();
                    for p in node_guard.ports() {
                        let pid = snap.port_id(p);
                        if snap.port_side_of(pid) == PortSide::West {
                            self.port_positions[pid as usize] = right_count;
                            right_count += 1;
                        }
                    }
                }
            }
        }

        if right_count <= 1 {
            return 0;
        }
        let rc = right_count as usize;
        let tree_len = rc + 1;
        if self.bjm_tree.len() < tree_len {
            self.bjm_tree.resize(tree_len, 0);
        }
        let tree = &mut self.bjm_tree[..tree_len];
        tree.fill(0);

        // 2. Sweep left_layer East ports top-down (need_reverse = false for East + top-down).
        let mut crossings = 0i32;
        let port_positions = &self.port_positions;
        let ends = &mut self.scratch_ends;

        macro_rules! process_east_port {
            ($pid:expr) => {{
                let other = snap.port_single_neighbor($pid);
                if other != u32::MAX {
                    let end_pos = port_positions[other as usize] as usize;
                    if end_pos < rc {
                        let mut q = end_pos;
                        while q > 0 {
                            crossings += tree[q];
                            q &= q - 1;
                        }
                        let mut u = end_pos + 1;
                        while u <= rc {
                            tree[u] += 1;
                            u += u & u.wrapping_neg();
                        }
                    }
                } else {
                    let preds = snap.port_predecessors($pid);
                    let succs = snap.port_successors($pid);
                    if !preds.is_empty() || !succs.is_empty() {
                        ends.clear();
                        for &other_pid in preds {
                            let end_pos = port_positions[other_pid as usize] as usize;
                            if end_pos < rc {
                                let mut q = end_pos;
                                while q > 0 {
                                    crossings += tree[q];
                                    q &= q - 1;
                                }
                                ends.push(end_pos);
                            }
                        }
                        for &other_pid in succs {
                            let end_pos = port_positions[other_pid as usize] as usize;
                            if end_pos < rc {
                                let mut q = end_pos;
                                while q > 0 {
                                    crossings += tree[q];
                                    q &= q - 1;
                                }
                                ends.push(end_pos);
                            }
                        }
                        for &end_pos in ends.iter() {
                            let mut u = end_pos + 1;
                            while u <= rc {
                                tree[u] += 1;
                                u += u & u.wrapping_neg();
                            }
                        }
                    }
                }
            }};
        }

        if deferred && all_sorted {
            for node in left_layer {
                let flat = snap.node_flat_index(node);
                for slot in snap.live_node_east_ports(flat) {
                    let pid = slot.load(AtomicOrdering::Relaxed);
                    process_east_port!(pid);
                }
            }
        } else if deferred {
            for node in left_layer {
                let flat = snap.node_flat_index(node);
                for slot in snap.live_node_ports(flat) {
                    let pid = slot.load(AtomicOrdering::Relaxed);
                    if snap.port_side_of(pid) == PortSide::East {
                        process_east_port!(pid);
                    }
                }
            }
        } else {
            for node in left_layer {
                let flat = snap.node_flat_index(node);
                if snap.node_ports_immutable_order(flat) {
                    for &pid in snap.node_ports(flat) {
                        if snap.port_side_of(pid) == PortSide::East {
                            process_east_port!(pid);
                        }
                    }
                } else {
                    let node_guard = node.lock();
                    for p in node_guard.ports() {
                        let pid = snap.port_id(p);
                        if snap.port_side_of(pid) == PortSide::East {
                            process_east_port!(pid);
                        }
                    }
                }
            }
        }

        crossings
    }

    pub fn count_in_layer_crossings_on_side(&mut self, nodes: &[LNodeRef], side: PortSide) -> i32 {
        if nodes.is_empty() {
            return 0;
        }
        let snap = self.snapshot.clone();
        if let Some(ref snap) = snap {
            let layer_idx = snap.node_layer_index(&nodes[0]) as usize;
            // Java writes the positions and the node cardinalities also when there is nothing
            // to count.
            if !snap.layer_side_has_in_layer_edges(layer_idx, side) && !self.java_port_positions {
                return 0;
            }
            let mut port_ids = std::mem::take(&mut self.scratch_port_ids);
            port_ids.clear();
            self.init_positions_snap(snap, nodes, &mut port_ids, side, true, true);
            self.index_tree.reset(port_ids.len());
            let result = self.count_in_layer_crossings_on_ports_snap(snap, &port_ids);
            self.scratch_port_ids = port_ids;
            result
        } else {
            let ports = self.init_port_positions_for_in_layer_crossings(nodes, side);
            self.count_in_layer_crossings_on_ports(&ports)
        }
    }

    pub(crate) fn count_in_layer_crossings_on_side_flats(
        &mut self,
        snap: &CrossMinSnapshot,
        layer_idx: usize,
        flats: &[u32],
        side: PortSide,
    ) -> i32 {
        if flats.is_empty() || !snap.layer_side_has_in_layer_edges(layer_idx, side) {
            return 0;
        }
        let n_ports = snap.n_ports() as usize;
        if self.port_positions.len() < n_ports {
            self.port_positions.resize(n_ports, 0);
        }
        let mut port_ids = std::mem::take(&mut self.scratch_port_ids);
        let mut filtered = std::mem::take(&mut self.scratch_filtered);
        port_ids.clear();
        let need_reverse = !matches!(side, PortSide::East);
        let mut num_ports = 0i32;
        for &flat in flats {
            if !need_reverse {
                for slot in snap.live_node_ports(flat) {
                    let pid = slot.load(AtomicOrdering::Relaxed);
                    if snap.port_side_of(pid) == side {
                        self.port_positions[pid as usize] = num_ports;
                        num_ports += 1;
                        port_ids.push(pid);
                    }
                }
            } else {
                filtered.clear();
                for slot in snap.live_node_ports(flat) {
                    let pid = slot.load(AtomicOrdering::Relaxed);
                    if snap.port_side_of(pid) == side {
                        filtered.push(pid);
                    }
                }
                if filtered.len() > 1 {
                    filtered.reverse();
                }
                for &pid in &filtered {
                    self.port_positions[pid as usize] = num_ports;
                    num_ports += 1;
                }
                port_ids.extend_from_slice(&filtered);
            }
        }
        self.scratch_filtered = filtered;
        self.index_tree.reset(port_ids.len());
        let result = self.count_in_layer_crossings_on_ports_snap(snap, &port_ids);
        self.scratch_port_ids = port_ids;
        result
    }

    pub fn count_north_south_port_crossings_in_layer(&mut self, layer: &[LNodeRef]) -> i32 {
        let ports = self.init_positions_for_north_south_counting(layer);
        self.index_tree.reset(ports.len());
        self.count_north_south_crossings_on_ports(&ports)
    }

    /// Lock-free North/South port crossing count using precomputed `CrossMinSnapshot` metadata.
    /// Returns `None` if external metadata requires the lock-based fallback.
    pub(crate) fn count_north_south_port_crossings_in_layer_flats(
        &mut self,
        snap: &CrossMinSnapshot,
        layer_flats: &[u32],
    ) -> Option<i32> {
        if layer_flats.is_empty() {
            return Some(0);
        }
        if !snap.ns_metadata_complete() {
            return None;
        }
        let n_ports = snap.n_ports() as usize;
        if self.port_positions.len() < n_ports {
            self.port_positions.resize(n_ports, 0);
        }

        let mut port_ids = std::mem::take(&mut self.scratch_port_ids);
        let mut stack = std::mem::take(&mut self.scratch_ns_stack);
        port_ids.clear();
        stack.clear();

        let port_positions = &mut self.port_positions;
        let mut last_layout_unit = u32::MAX;
        let mut index = 0i32;

        #[inline]
        fn flush_ns_stack(
            snap: &CrossMinSnapshot,
            stack: &mut Vec<u32>,
            port_ids: &mut Vec<u32>,
            port_positions: &mut [i32],
            mut index: i32,
        ) -> i32 {
            while let Some(dummy_flat) = stack.pop() {
                for slot in snap.live_node_ports(dummy_flat) {
                    let pid = slot.load(AtomicOrdering::Relaxed);
                    if snap.port_side_of(pid) == PortSide::East {
                        port_positions[pid as usize] = index;
                        index += 1;
                        port_ids.push(pid);
                        break;
                    }
                }
            }
            index
        }

        for &flat in layer_flats {
            let ilu = snap.node_in_layer_layout_unit(flat);
            let ilu_changed = last_layout_unit != u32::MAX
                && last_layout_unit != flat
                && ilu != u32::MAX
                && ilu != last_layout_unit;
            if ilu_changed {
                index = flush_ns_stack(snap, &mut stack, &mut port_ids, port_positions, index);
            }
            if ilu != u32::MAX {
                last_layout_unit = ilu;
            }

            match snap.node_type_of(flat) {
                NodeType::Normal => {
                    let slots = snap.live_node_ports(flat);
                    for slot in slots {
                        let pid = slot.load(AtomicOrdering::Relaxed);
                        if snap.port_side_of(pid) == PortSide::North && snap.port_has_dummy(pid) {
                            port_positions[pid as usize] = index;
                            index += 1;
                            port_ids.push(pid);
                        }
                    }
                    index = flush_ns_stack(snap, &mut stack, &mut port_ids, port_positions, index);
                    for slot in slots {
                        let pid = slot.load(AtomicOrdering::Relaxed);
                        if snap.port_side_of(pid) == PortSide::South && snap.port_has_dummy(pid) {
                            port_positions[pid as usize] = index;
                            index += 1;
                            port_ids.push(pid);
                        }
                    }
                }
                NodeType::NorthSouthPort => {
                    let slots = snap.live_node_ports(flat);
                    let mut pushed_west = false;
                    let mut has_east = false;
                    for slot in slots {
                        let pid = slot.load(AtomicOrdering::Relaxed);
                        match snap.port_side_of(pid) {
                            PortSide::West if !pushed_west => {
                                port_positions[pid as usize] = index;
                                index += 1;
                                port_ids.push(pid);
                                pushed_west = true;
                            }
                            PortSide::East => {
                                has_east = true;
                            }
                            _ => {}
                        }
                    }
                    if has_east {
                        stack.push(flat);
                    }
                }
                NodeType::LongEdge => {
                    let slots = snap.live_node_ports(flat);
                    let mut has_east = false;
                    for slot in slots {
                        let pid = slot.load(AtomicOrdering::Relaxed);
                        match snap.port_side_of(pid) {
                            PortSide::West => {
                                port_positions[pid as usize] = index;
                                index += 1;
                                port_ids.push(pid);
                            }
                            PortSide::East => {
                                has_east = true;
                            }
                            _ => {}
                        }
                    }
                    if has_east {
                        stack.push(flat);
                    }
                }
                _ => {}
            }
        }
        flush_ns_stack(snap, &mut stack, &mut port_ids, port_positions, index);
        self.scratch_ns_stack = stack;

        self.index_tree.reset(port_ids.len());
        let mut crossings = 0i32;
        let port_positions = &self.port_positions;
        let index_tree = &mut self.index_tree;
        let ends = &mut self.scratch_ends;

        for &pid in &port_ids {
            let cur_pos = port_positions[pid as usize];
            index_tree.remove_all(cur_pos as usize);
            ends.clear();

            let owner_flat = snap.port_owner_flat(pid);
            match snap.node_type_of(owner_flat) {
                NodeType::Normal => {
                    let dummy_flat = snap.port_dummy_node(pid);
                    if dummy_flat != u32::MAX {
                        for &dpid in snap.node_ports(dummy_flat) {
                            let end_pos = port_positions[dpid as usize];
                            if end_pos > cur_pos {
                                let degree = (snap.port_predecessors(dpid).len()
                                    + snap.port_successors(dpid).len())
                                    as i32;
                                crossings += index_tree.rank(end_pos as usize) * degree;
                                ends.push(end_pos as usize);
                            }
                        }
                    }
                }
                NodeType::LongEdge => {
                    if let Some(&other_pid) = snap.node_ports(owner_flat).iter().find(|&&p| p != pid)
                    {
                        let end_pos = port_positions[other_pid as usize];
                        if end_pos > cur_pos {
                            let degree = (snap.port_predecessors(other_pid).len()
                                + snap.port_successors(other_pid).len())
                                as i32;
                            crossings += index_tree.rank(end_pos as usize) * degree;
                            ends.push(end_pos as usize);
                        }
                    }
                }
                NodeType::NorthSouthPort => {
                    let orig_pid = snap.port_origin_port(pid);
                    if orig_pid != u32::MAX {
                        let end_pos = port_positions[orig_pid as usize];
                        if end_pos > cur_pos {
                            let degree = (snap.port_predecessors(pid).len()
                                + snap.port_successors(pid).len())
                                as i32;
                            crossings += index_tree.rank(end_pos as usize) * degree;
                            ends.push(end_pos as usize);
                        }
                    }
                }
                _ => {}
            }

            for &end_pos in ends.iter() {
                index_tree.add(end_pos);
            }
        }

        self.scratch_port_ids = port_ids;
        Some(crossings)
    }

    pub fn count_crossings_between_ports_in_both_orders(
        &mut self,
        upper_port: &LPortRef,
        lower_port: &LPortRef,
    ) -> Pair<i32, i32> {
        let snap = self.snapshot.clone();
        if let Some(ref snap) = snap {
            let mut ports =
                self.connected_ports_sorted_by_position_snap(snap, upper_port, lower_port);
            let upper_lower_crossings = self.count_crossings_on_ports_snap(snap, &ports);
            self.index_tree.clear();
            let up_id = snap.port_id(upper_port) as usize;
            let lo_id = snap.port_id(lower_port) as usize;
            if up_id < self.port_positions.len() && lo_id < self.port_positions.len() {
                self.port_positions.swap(up_id, lo_id);
            }
            ports.sort_by_key(|&pid| *self.port_positions.get(pid as usize).unwrap_or(&0));
            let lower_upper_crossings = self.count_crossings_on_ports_snap(snap, &ports);
            self.index_tree.clear();
            if up_id < self.port_positions.len() && lo_id < self.port_positions.len() {
                self.port_positions.swap(up_id, lo_id);
            }
            Pair::of(upper_lower_crossings, lower_upper_crossings)
        } else {
            let mut ports = self.connected_ports_sorted_by_position(upper_port, lower_port);
            let upper_lower_crossings = self.count_crossings_on_ports(&ports);
            self.index_tree.clear();
            self.switch_ports(upper_port, lower_port);
            ports.sort_by_key(|port| self.position_of(port));
            let lower_upper_crossings = self.count_crossings_on_ports(&ports);
            self.index_tree.clear();
            self.switch_ports(lower_port, upper_port);
            Pair::of(upper_lower_crossings, lower_upper_crossings)
        }
    }

    pub fn count_in_layer_crossings_between_nodes_in_both_orders(
        &mut self,
        upper_node: &LNodeRef,
        lower_node: &LNodeRef,
        side: PortSide,
    ) -> Pair<i32, i32> {
        let snap = self.snapshot.clone();
        if let Some(ref snap) = snap {
            let mut ports = self.connected_in_layer_ports_sorted_by_position_snap(
                snap, upper_node, lower_node, side,
            );
            let upper_lower_crossings = self.count_in_layer_crossings_on_ports_snap(snap, &ports);
            self.switch_nodes(upper_node, lower_node, side);
            self.index_tree.clear();
            ports.sort_by_key(|&pid| *self.port_positions.get(pid as usize).unwrap_or(&0));
            let lower_upper_crossings = self.count_in_layer_crossings_on_ports_snap(snap, &ports);
            self.switch_nodes(lower_node, upper_node, side);
            self.index_tree.clear();
            Pair::of(upper_lower_crossings, lower_upper_crossings)
        } else {
            let mut ports =
                self.connected_in_layer_ports_sorted_by_position(upper_node, lower_node, side);
            let upper_lower_crossings = self.count_in_layer_crossings_on_ports(&ports);
            self.switch_nodes(upper_node, lower_node, side);
            self.index_tree.clear();
            ports.sort_by_key(|port| self.position_of(port));
            let lower_upper_crossings = self.count_in_layer_crossings_on_ports(&ports);
            self.switch_nodes(lower_node, upper_node, side);
            self.index_tree.clear();
            Pair::of(upper_lower_crossings, lower_upper_crossings)
        }
    }

    pub fn init_for_counting_between(&mut self, left_layer: &[LNodeRef], right_layer: &[LNodeRef]) {
        let snap = self.snapshot.clone();
        if let Some(ref snap) = snap {
            let mut port_ids = std::mem::take(&mut self.scratch_port_ids);
            port_ids.clear();
            self.init_positions_snap(snap, left_layer, &mut port_ids, PortSide::East, true, false);
            self.init_positions_snap(snap, right_layer, &mut port_ids, PortSide::West, false, false);
            self.index_tree.reset(port_ids.len());
            self.scratch_port_ids = port_ids;
        } else {
            let ports = self.init_port_positions_counter_clockwise(left_layer, right_layer);
            self.index_tree.reset(ports.len());
        }
    }

    pub fn init_port_positions_for_in_layer_crossings(
        &mut self,
        nodes: &[LNodeRef],
        side: PortSide,
    ) -> Vec<LPortRef> {
        let mut ports = Vec::new();
        self.init_positions(nodes, &mut ports, side, true, true);
        self.index_tree.reset(ports.len());
        ports
    }

    pub fn switch_ports(&mut self, top_port: &LPortRef, bottom_port: &LPortRef) {
        let top_index = self.port_id_of(top_port);
        let bottom_index = self.port_id_of(bottom_port);
        if top_index >= self.port_positions.len() || bottom_index >= self.port_positions.len() {
            return;
        }
        self.port_positions.swap(top_index, bottom_index);
    }

    pub fn switch_nodes(&mut self, was_upper: &LNodeRef, was_lower: &LNodeRef, side: PortSide) {
        let snap = self.snapshot.clone();
        if let Some(ref snap) = snap {
            self.switch_nodes_snap(snap, was_upper, was_lower, side);
        } else {
            self.switch_nodes_arc(was_upper, was_lower, side);
        }
    }

    fn switch_nodes_arc(&mut self, was_upper: &LNodeRef, was_lower: &LNodeRef, side: PortSide) {
        let upper_id = self.node_id_of(was_upper);
        let lower_id = self.node_id_of(was_lower);
        let upper_shift = *self.node_cardinalities.get(lower_id).unwrap_or(&0);
        let lower_shift = *self.node_cardinalities.get(upper_id).unwrap_or(&0);

        for port in in_north_south_east_west_order(was_upper, side) {
            let idx = self.port_id_of(&port);
            if idx < self.port_positions.len() {
                self.port_positions[idx] = self.position_of(&port) + upper_shift;
            }
        }

        for port in in_north_south_east_west_order(was_lower, side) {
            let idx = self.port_id_of(&port);
            if idx < self.port_positions.len() {
                self.port_positions[idx] = self.position_of(&port) - lower_shift;
            }
        }
    }

    /// Snapshot path: uses CSR port-by-side lists, no node lock needed.
    fn switch_nodes_snap(
        &mut self,
        snap: &CrossMinSnapshot,
        was_upper: &LNodeRef,
        was_lower: &LNodeRef,
        side: PortSide,
    ) {
        let upper_id = snap.node_id(was_upper) as usize;
        let lower_id = snap.node_id(was_lower) as usize;
        let upper_shift = *self.node_cardinalities.get(lower_id).unwrap_or(&0);
        let lower_shift = *self.node_cardinalities.get(upper_id).unwrap_or(&0);

        for pid in self.nsew_ports_snap(snap, was_upper, side) {
            let pid_usize = pid as usize;
            if pid_usize < self.port_positions.len() {
                self.port_positions[pid_usize] += upper_shift;
            }
        }

        for pid in self.nsew_ports_snap(snap, was_lower, side) {
            let pid_usize = pid as usize;
            if pid_usize < self.port_positions.len() {
                self.port_positions[pid_usize] -= lower_shift;
            }
        }
    }

    fn connected_in_layer_ports_sorted_by_position(
        &mut self,
        upper_node: &LNodeRef,
        lower_node: &LNodeRef,
        side: PortSide,
    ) -> Vec<LPortRef> {
        let mut ports: Vec<(i32, LPortRef)> = Vec::new();
        self.scratch_edge_buf.clear();
        for node in [upper_node, lower_node] {
            for port in in_north_south_east_west_order(node, side) {
                collect_connected_edges(&port, &mut self.scratch_edge_buf);
                for edge in &self.scratch_edge_buf {
                    if edge
                        .lock().is_self_loop()
                    {
                        continue;
                    }
                    add_by_position(&mut ports, self.position_of(&port), &port);
                    if is_in_layer(edge) {
                        let other = other_end_of(edge, &port);
                        add_by_position(&mut ports, self.position_of(&other), &other);
                    }
                }
            }
        }
        sorted_by_position(ports)
    }

    fn connected_ports_sorted_by_position(
        &mut self,
        upper_port: &LPortRef,
        lower_port: &LPortRef,
    ) -> Vec<LPortRef> {
        let mut ports: Vec<(i32, LPortRef)> = Vec::new();
        self.scratch_edge_buf.clear();
        for port in [upper_port, lower_port] {
            add_by_position(&mut ports, self.position_of(port), port);
            collect_connected_edges(port, &mut self.scratch_edge_buf);
            for edge in &self.scratch_edge_buf {
                if is_port_self_loop(edge) {
                    continue;
                }
                let other = other_end_of(edge, port);
                add_by_position(&mut ports, self.position_of(&other), &other);
            }
        }
        sorted_by_position(ports)
    }

    fn count_crossings_on_ports(&mut self, ports: &[LPortRef]) -> i32 {
        let mut crossings = 0;
        let mut edge_buf = Vec::new();
        for port in ports {
            let current_position = self.position_of(port);
            self.index_tree.remove_all(current_position as usize);
            collect_connected_edges(port, &mut edge_buf);
            for edge in &edge_buf {
                let end_position = self.position_of(&other_end_of(edge, port));
                if end_position > current_position {
                    crossings += self.index_tree.rank(end_position as usize);
                    self.ends.push_back(end_position);
                }
            }
            while let Some(end_pos) = self.ends.pop_back() {
                self.index_tree.add(end_pos as usize);
            }
        }
        crossings
    }

    fn count_in_layer_crossings_on_ports(&mut self, ports: &[LPortRef]) -> i32 {
        let mut crossings = 0;
        let mut edge_buf = Vec::new();
        for port in ports {
            let current_position = self.position_of(port);
            self.index_tree.remove_all(current_position as usize);
            let mut num_between_layer_edges = 0;
            collect_connected_edges(port, &mut edge_buf);
            for edge in &edge_buf {
                if is_in_layer(edge) {
                    let end_position = self.position_of(&other_end_of(edge, port));
                    if end_position > current_position {
                        crossings += self.index_tree.rank(end_position as usize);
                        self.ends.push_back(end_position);
                    }
                } else {
                    num_between_layer_edges += 1;
                }
            }
            crossings += self.index_tree.size() * num_between_layer_edges;
            while let Some(end_pos) = self.ends.pop_back() {
                self.index_tree.add(end_pos as usize);
            }
        }
        crossings
    }

    fn count_north_south_crossings_on_ports(&mut self, ports: &[LPortRef]) -> i32 {
        let mut crossings = 0;
        let mut targets_and_degrees: Vec<(LPortRef, i32)> = Vec::new();
        let snap = self.snapshot.clone();

        for port in ports {
            self.index_tree.remove_all(self.position_of(port) as usize);
            targets_and_degrees.clear();

            let node_type = if let Some(ref snap) = snap {
                let pid = snap.port_id(port);
                snap.node_type_of(snap.port_owner_flat(pid))
            } else {
                port.lock().node()
                    .map(|node| node.lock().node_type())
                    .unwrap_or(NodeType::Normal)
            };

            match node_type {
                NodeType::Normal => {
                    // PORT_DUMMY — arena path avoids lock
                    let dummy = if let Some(ref sync) = self.arena_sync {
                        if let Some(pid) = sync.port_id(port) {
                            sync.arena().port_properties(pid)
                                .get_property(InternalProperties::PORT_DUMMY).and_then(|value| value.upgrade())
                        } else {
                            port.lock().get_property(InternalProperties::PORT_DUMMY).and_then(|value| value.upgrade())
                        }
                    } else {
                        port.lock().get_property(InternalProperties::PORT_DUMMY).and_then(|value| value.upgrade())
                    };
                    if let Some(dummy) = dummy {
                        if let Some(ref snap) = snap {
                            // Snapshot path: use CSR for ports + degree
                            let dummy_flat = snap.node_flat_index(&dummy);
                            for &dpid in snap.node_ports(dummy_flat) {
                                let degree = (snap.port_predecessors(dpid).len()
                                    + snap.port_successors(dpid).len())
                                    as i32;
                                if let Some(dp_ref) = snap.port_ref_opt(dpid) {
                                    targets_and_degrees.push((dp_ref.clone(), degree));
                                }
                            }
                        } else {
                            let dummy_ports = dummy
                                .lock().ports().clone();
                            for dummy_port in dummy_ports {
                                let degree = {
                                    let port_guard = dummy_port.lock();
                                    port_guard.degree() as i32
                                };
                                targets_and_degrees.push((dummy_port, degree));
                            }
                        }
                    }
                }
                NodeType::LongEdge => {
                    if let Some(ref snap) = snap {
                        // Snapshot path: find other port on same node via CSR
                        let pid = snap.port_id(port);
                        let flat = snap.port_owner_flat(pid);
                        let other = snap
                            .node_ports(flat)
                            .iter()
                            .find(|&&p| p != pid)
                            .copied();
                        if let Some(other_pid) = other {
                            let degree = (snap.port_predecessors(other_pid).len()
                                + snap.port_successors(other_pid).len())
                                as i32;
                            if let Some(op_ref) = snap.port_ref_opt(other_pid) {
                                targets_and_degrees.push((op_ref.clone(), degree));
                            }
                        }
                    } else {
                        let other_port = port
                            .lock().node()
                            .and_then(|node| {
                                let node_guard = node.lock();
                                let ports = node_guard.ports().clone();
                                ports.into_iter().find(|p| !Arc::ptr_eq(p, port))
                            });
                        if let Some(other_port) = other_port {
                            let degree = {
                                let port_guard = other_port.lock();
                                port_guard.degree() as i32
                            };
                            targets_and_degrees.push((other_port, degree));
                        }
                    }
                }
                NodeType::NorthSouthPort => {
                    // ORIGIN — arena path avoids lock
                    let origin_port = if let Some(ref sync) = self.arena_sync {
                        if let Some(pid) = sync.port_id(port) {
                            sync.arena().port_properties(pid)
                                .get_property(InternalProperties::ORIGIN)
                                .and_then(|origin| match origin {
                                    Origin::LPort(port) => Some(port),
                                    _ => None,
                                })
                        } else {
                            port.lock().get_property(InternalProperties::ORIGIN)
                                .and_then(|origin| match origin {
                                    Origin::LPort(port) => Some(port),
                                    _ => None,
                                })
                        }
                    } else {
                        port.lock().get_property(InternalProperties::ORIGIN)
                            .and_then(|origin| match origin {
                                Origin::LPort(port) => Some(port),
                                _ => None,
                            })
                    };
                    if let Some(origin_port) = origin_port {
                        let degree = if let Some(ref snap) = snap {
                            let pid = snap.port_id(port);
                            (snap.port_predecessors(pid).len()
                                + snap.port_successors(pid).len())
                                as i32
                        } else {
                            let port_guard = port.lock();
                            port_guard.degree() as i32
                        };
                        targets_and_degrees.push((origin_port, degree));
                    }
                }
                _ => {}
            }

            for (target_port, degree) in &targets_and_degrees {
                let end_position = self.position_of(target_port);
                if end_position > self.position_of(port) {
                    crossings += self.index_tree.rank(end_position as usize) * *degree;
                    self.ends.push_back(end_position);
                }
            }

            while let Some(end_pos) = self.ends.pop_back() {
                self.index_tree.add(end_pos as usize);
            }
        }

        crossings
    }

    fn init_positions(
        &mut self,
        nodes: &[LNodeRef],
        ports: &mut Vec<LPortRef>,
        side: PortSide,
        top_down: bool,
        get_cardinalities: bool,
    ) {
        if nodes.is_empty() {
            return;
        }
        let mut num_ports = ports.len() as i32;
        if get_cardinalities {
            self.node_cardinalities.clear();
            self.node_cardinalities.resize(nodes.len(), 0);
        }
        let mut i = if top_down {
            0
        } else {
            nodes.len() as isize - 1
        };
        while if top_down {
            i < nodes.len() as isize
        } else {
            i >= 0
        } {
            let node = nodes[i as usize].clone();
            let node_ports = self.get_ports(&node, side, top_down);
            if get_cardinalities {
                let nid = self.node_id_of(&node);
                self.node_cardinalities[nid] = node_ports.len() as i32;
            }
            for port in &node_ports {
                let pid = self.port_id_of(port);
                if pid >= self.port_positions.len() {
                    self.port_positions.resize(pid + 1, 0);
                }
                self.port_positions[pid] = num_ports;
                num_ports += 1;
            }
            ports.extend(node_ports);
            if top_down {
                i += 1;
            } else {
                i -= 1;
            }
        }
    }

    fn init_port_positions_counter_clockwise(
        &mut self,
        left_layer: &[LNodeRef],
        right_layer: &[LNodeRef],
    ) -> Vec<LPortRef> {
        let mut ports = Vec::new();
        self.init_positions(left_layer, &mut ports, PortSide::East, true, false);
        self.init_positions(right_layer, &mut ports, PortSide::West, false, false);
        ports
    }

    // ── Snapshot-specialized init methods (direct Vec<u32>, no Arc clones) ───

    fn init_positions_snap(
        &mut self,
        snap: &CrossMinSnapshot,
        nodes: &[LNodeRef],
        port_ids: &mut Vec<u32>,
        side: PortSide,
        top_down: bool,
        get_cardinalities: bool,
    ) {
        let len = nodes.len();
        if len == 0 {
            return;
        }
        let mut num_ports = port_ids.len() as i32;
        if get_cardinalities {
            self.node_cardinalities.clear();
            self.node_cardinalities.resize(len, 0);
        }
        let need_reverse = match side {
            PortSide::East => !top_down,
            _ => top_down,
        };
        let deferred = snap.deferred_port_sync();
        let n_ports = snap.n_ports() as usize;
        if self.port_positions.len() < n_ports {
            self.port_positions.resize(n_ports, 0);
        }
        let mut filtered = std::mem::take(&mut self.scratch_filtered);
        for step in 0..len {
            let i = if top_down { step } else { len - 1 - step };
            let node = &nodes[i];
            let flat = snap.node_flat_index(node);
            if !need_reverse {
                let start_count = num_ports;
                if deferred {
                    for slot in snap.live_node_ports(flat) {
                        let pid = slot.load(AtomicOrdering::Relaxed);
                        if snap.port_side_of(pid) == side {
                            self.port_positions[pid as usize] = num_ports;
                            num_ports += 1;
                            port_ids.push(pid);
                        }
                    }
                } else if snap.node_ports_immutable_order(flat) {
                    for &pid in snap.node_ports(flat) {
                        if snap.port_side_of(pid) == side {
                            self.port_positions[pid as usize] = num_ports;
                            num_ports += 1;
                            port_ids.push(pid);
                        }
                    }
                } else {
                    let node_guard = node.lock();
                    for p in node_guard.ports() {
                        let pid = snap.port_id(p);
                        if snap.port_side_of(pid) == side {
                            self.port_positions[pid as usize] = num_ports;
                            num_ports += 1;
                            port_ids.push(pid);
                        }
                    }
                }
                if get_cardinalities {
                    let nid = snap.node_graph_id_of(flat) as usize;
                    if nid < self.node_cardinalities.len() {
                        self.node_cardinalities[nid] = num_ports - start_count;
                    }
                }
                continue;
            }

            filtered.clear();
            if deferred {
                for slot in snap.live_node_ports(flat) {
                    let pid = slot.load(AtomicOrdering::Relaxed);
                    if snap.port_side_of(pid) == side {
                        filtered.push(pid);
                    }
                }
            } else if snap.node_ports_immutable_order(flat) {
                for &pid in snap.node_ports(flat) {
                    if snap.port_side_of(pid) == side {
                        filtered.push(pid);
                    }
                }
            } else {
                let node_guard = node.lock();
                for p in node_guard.ports() {
                    let pid = snap.port_id(p);
                    if snap.port_side_of(pid) == side {
                        filtered.push(pid);
                    }
                }
            }
            if filtered.len() > 1 {
                filtered.reverse();
            }

            if get_cardinalities {
                let nid = snap.node_graph_id_of(flat) as usize;
                if nid < self.node_cardinalities.len() {
                    self.node_cardinalities[nid] = filtered.len() as i32;
                }
            }

            for &pid in &filtered {
                self.port_positions[pid as usize] = num_ports;
                num_ports += 1;
            }
            port_ids.extend_from_slice(&filtered);
        }
        self.scratch_filtered = filtered;
    }

    fn init_positions_for_north_south_counting(&mut self, nodes: &[LNodeRef]) -> Vec<LPortRef> {
        const INDEXING_SIDE: PortSide = PortSide::West;
        const STACK_SIDE: PortSide = PortSide::East;

        let mut ports: Vec<LPortRef> = Vec::new();
        let mut stack: Vec<LNodeRef> = Vec::new();
        let mut last_layout_unit: Option<LNodeRef> = None;
        let mut index: i32 = 0;

        for current in nodes {
            // ── Single lock per node: extract node_type, layout_unit, and side ports ──
            // Replaces 5-8 separate locks per node with 1.
            let (node_type_val, layout_unit, north_ports, south_ports, west_ports, east_nonempty) = {
                let mut ng = current.lock();
                let nt = if let Some(ref snap) = self.snapshot {
                    snap.node_type_of(snap.node_flat_index(current))
                } else {
                    ng.node_type()
                };
                let ilu = ng.get_property(InternalProperties::IN_LAYER_LAYOUT_UNIT).and_then(|value| value.upgrade());
                match nt {
                    NodeType::Normal => {
                        let n = ng.port_side_view(PortSide::North);
                        let s = ng.port_side_view(PortSide::South);
                        (nt, ilu, n, s, Vec::new(), false)
                    }
                    NodeType::NorthSouthPort => {
                        let w = ng.port_side_view(INDEXING_SIDE);
                        let e_ne = !ng.port_side_view(STACK_SIDE).is_empty();
                        (nt, ilu, Vec::new(), Vec::new(), w, e_ne)
                    }
                    NodeType::LongEdge => {
                        let w = ng.port_side_view(PortSide::West);
                        let e_ne = !ng.port_side_view(PortSide::East).is_empty();
                        (nt, ilu, Vec::new(), Vec::new(), w, e_ne)
                    }
                    _ => (nt, ilu, Vec::new(), Vec::new(), Vec::new(), false),
                }
            };

            // Layout unit change check (zero locks)
            let ilu_changed = match &last_layout_unit {
                None => false,
                Some(last) => {
                    if Arc::ptr_eq(last, current) {
                        false
                    } else {
                        layout_unit.as_ref().is_some_and(|u| !Arc::ptr_eq(u, last))
                    }
                }
            };
            if ilu_changed {
                index = empty_stack(
                    &mut stack,
                    &mut ports,
                    STACK_SIDE,
                    index,
                    &mut self.port_positions,
                    &self.snapshot,
                );
            }
            if layout_unit.is_some() {
                last_layout_unit = layout_unit;
            }

            match node_type_val {
                NodeType::Normal => {
                    for port in north_ports.into_iter()
                        .filter(|p| port_has_property(p, InternalProperties::PORT_DUMMY))
                    {
                        let pid = self.port_id_of(&port);
                        set_port_position(&mut self.port_positions, pid, index);
                        index += 1;
                        ports.push(port);
                    }

                    index = empty_stack(
                        &mut stack,
                        &mut ports,
                        STACK_SIDE,
                        index,
                        &mut self.port_positions,
                        &self.snapshot,
                    );

                    for port in south_ports.into_iter()
                        .filter(|p| port_has_property(p, InternalProperties::PORT_DUMMY))
                    {
                        let pid = self.port_id_of(&port);
                        set_port_position(&mut self.port_positions, pid, index);
                        index += 1;
                        ports.push(port);
                    }
                }
                NodeType::NorthSouthPort => {
                    if let Some(port) = west_ports.first() {
                        let pid = self.port_id_of(port);
                        set_port_position(&mut self.port_positions, pid, index);
                        index += 1;
                        ports.push(port.clone());
                    }
                    if east_nonempty {
                        stack.push(current.clone());
                    }
                }
                NodeType::LongEdge => {
                    for port in &west_ports {
                        let pid = self.port_id_of(port);
                        set_port_position(&mut self.port_positions, pid, index);
                        index += 1;
                        ports.push(port.clone());
                    }
                    if east_nonempty {
                        stack.push(current.clone());
                    }
                }
                _ => {}
            }
        }

        empty_stack(
            &mut stack,
            &mut ports,
            STACK_SIDE,
            index,
            &mut self.port_positions,
            &self.snapshot,
        );

        ports
    }

    fn get_ports(&self, node: &LNodeRef, side: PortSide, top_down: bool) -> Vec<LPortRef> {
        if let Some(ref snap) = self.snapshot {
            // Snapshot path: get port IDs filtered by side (no Arc clone of ports list),
            // then convert to LPortRef via reverse map. Still needs one node lock to get
            // current port order (port distributor may have reordered).
            let mut port_refs: Vec<LPortRef> = {
                let node_guard = node.lock();
                node_guard
                    .ports()
                    .iter()
                    .filter_map(|p| {
                        let pid = snap.port_id(p);
                        if snap.port_side_of(pid) == side {
                            snap.port_ref_opt(pid).cloned()
                        } else {
                            None
                        }
                    })
                    .collect::<Vec<_>>()
            };
            let need_reverse = if side == PortSide::East { !top_down } else { top_down };
            if need_reverse {
                port_refs.reverse();
            }
            port_refs
        } else {
            let mut ports = {
                let mut node_guard = node.lock();
                node_guard.port_side_view(side)
            };
            let need_reverse = if side == PortSide::East { !top_down } else { top_down };
            if need_reverse {
                ports.reverse();
            }
            ports
        }
    }

    // ── Snapshot-based methods (lock-free CSR adjacency) ────────────────

    fn nsew_ports_snap(
        &self,
        snap: &CrossMinSnapshot,
        node: &LNodeRef,
        side: PortSide,
    ) -> Vec<u32> {
        let flat = snap.node_flat_index(node);
        let all_ports = snap.node_ports(flat);
        let mut ports: Vec<u32> = all_ports
            .iter()
            .copied()
            .filter(|&pid| snap.port_side_of(pid) == side)
            .collect();
        match side {
            PortSide::South | PortSide::West => ports.reverse(),
            _ => {}
        }
        ports
    }

    fn count_crossings_on_ports_snap(
        &mut self,
        snap: &CrossMinSnapshot,
        ports: &[u32],
    ) -> i32 {
        let mut crossings = 0;
        let port_positions = &self.port_positions;
        let index_tree = &mut self.index_tree;
        let ends = &mut self.scratch_ends;
        for &pid in ports {
            let current_position = port_positions.get(pid as usize).copied().unwrap_or(0);
            index_tree.remove_all(current_position as usize);
            let preds = snap.port_predecessors(pid);
            let succs = snap.port_successors(pid);
            let deg = preds.len() + succs.len();
            if deg == 1 {
                let other_pid = if !succs.is_empty() { succs[0] } else { preds[0] };
                let end_position = port_positions.get(other_pid as usize).copied().unwrap_or(0);
                if end_position > current_position {
                    crossings += index_tree.rank(end_position as usize);
                    index_tree.add(end_position as usize);
                }
            } else if deg > 1 {
                ends.clear();
                for &other_pid in preds {
                    let end_position = port_positions.get(other_pid as usize).copied().unwrap_or(0);
                    if end_position > current_position {
                        crossings += index_tree.rank(end_position as usize);
                        ends.push(end_position as usize);
                    }
                }
                for &other_pid in succs {
                    let end_position = port_positions.get(other_pid as usize).copied().unwrap_or(0);
                    if end_position > current_position {
                        crossings += index_tree.rank(end_position as usize);
                        ends.push(end_position as usize);
                    }
                }
                for &end_pos in ends.iter() {
                    index_tree.add(end_pos);
                }
            }
        }
        crossings
    }

    fn count_in_layer_crossings_on_ports_snap(
        &mut self,
        snap: &CrossMinSnapshot,
        ports: &[u32],
    ) -> i32 {
        let mut crossings = 0;
        for &pid in ports {
            let current_position = *self.port_positions.get(pid as usize).unwrap_or(&0);
            self.index_tree.remove_all(current_position as usize);
            let pid_layer = snap.port_owner_layer(pid);
            let mut num_between_layer_edges = 0;
            for &other_pid in snap.port_predecessors(pid) {
                if snap.port_owner_layer(other_pid) == pid_layer {
                    let end_position =
                        *self.port_positions.get(other_pid as usize).unwrap_or(&0);
                    if end_position > current_position {
                        crossings += self.index_tree.rank(end_position as usize);
                        self.ends.push_back(end_position);
                    }
                } else {
                    num_between_layer_edges += 1;
                }
            }
            for &other_pid in snap.port_successors(pid) {
                if snap.port_owner_layer(other_pid) == pid_layer {
                    let end_position =
                        *self.port_positions.get(other_pid as usize).unwrap_or(&0);
                    if end_position > current_position {
                        crossings += self.index_tree.rank(end_position as usize);
                        self.ends.push_back(end_position);
                    }
                } else {
                    num_between_layer_edges += 1;
                }
            }
            crossings += self.index_tree.size() * num_between_layer_edges;
            while let Some(end_pos) = self.ends.pop_back() {
                self.index_tree.add(end_pos as usize);
            }
        }
        crossings
    }

    fn connected_ports_sorted_by_position_snap(
        &self,
        snap: &CrossMinSnapshot,
        upper_port: &LPortRef,
        lower_port: &LPortRef,
    ) -> Vec<u32> {
        let mut ports: Vec<(i32, u32)> = Vec::new();
        for port in [upper_port, lower_port] {
            let pid = snap.port_id(port);
            add_by_position(&mut ports, self.position_of_id(pid), &pid);
            for &other_pid in snap
                .port_predecessors(pid)
                .iter()
                .chain(snap.port_successors(pid))
            {
                if other_pid == pid {
                    continue;
                }
                add_by_position(&mut ports, self.position_of_id(other_pid), &other_pid);
            }
        }
        sorted_by_position(ports)
    }

    fn connected_in_layer_ports_sorted_by_position_snap(
        &self,
        snap: &CrossMinSnapshot,
        upper_node: &LNodeRef,
        lower_node: &LNodeRef,
        side: PortSide,
    ) -> Vec<u32> {
        let mut ports: Vec<(i32, u32)> = Vec::new();
        for node in [upper_node, lower_node] {
            let node_ports = self.nsew_ports_snap(snap, node, side);
            for pid in node_ports {
                for &other_pid in snap
                    .port_predecessors(pid)
                    .iter()
                    .chain(snap.port_successors(pid))
                {
                    if snap.port_owner_flat(pid) == snap.port_owner_flat(other_pid) {
                        continue;
                    }
                    add_by_position(&mut ports, self.position_of_id(pid), &pid);
                    if snap.port_owner_layer(pid) == snap.port_owner_layer(other_pid) {
                        add_by_position(&mut ports, self.position_of_id(other_pid), &other_pid);
                    }
                }
            }
        }
        sorted_by_position(ports)
    }

    #[inline]
    fn position_of_id(&self, pid: u32) -> i32 {
        self.port_positions.get(pid as usize).copied().unwrap_or(0)
    }

    fn position_of(&self, port: &LPortRef) -> i32 {
        let pid = self.port_id_of(port);
        *self.port_positions.get(pid).unwrap_or(&0)
    }
}

/// Java collects the ports to count on in a `TreeSet` ordered by position, so a port whose
/// position equals that of a port already in the set is not added. Positions are distinct
/// unless a port has one that the count did not write
/// (`CrossMinSnapshot::reads_stale_port_positions`).
fn add_by_position<T: Clone>(ports: &mut Vec<(i32, T)>, position: i32, port: &T) {
    ports.push((position, port.clone()));
}

/// The ports in the order of a Java `TreeSet` by position: of the ports with one position,
/// the set keeps the one that was added first.
fn sorted_by_position<T>(mut ports: Vec<(i32, T)>) -> Vec<T> {
    // Stable, so the first port that was added leads the ports of its position.
    ports.sort_by_key(|(position, _)| *position);
    ports.dedup_by_key(|(position, _)| *position);
    ports.into_iter().map(|(_, port)| port).collect()
}

/// A `portPositions` array that several [`CrossingsCounter`]s write. Java hands one `int[]` to
/// the two in-layer counters of every `SwitchDecider` of a `GreedySwitchHeuristic`, and the
/// array of the parent graph's `GraphInfoHolder` to the parent counter of every
/// `SwitchDecider` of its nested graphs. What one counter leaves in the array is what the
/// next one reads for a port it did not index.
#[derive(Clone, Default)]
pub struct SharedPortPositions(Arc<Mutex<Vec<i32>>>);

impl SharedPortPositions {
    pub fn new(port_count: usize) -> Self {
        SharedPortPositions(Arc::new(Mutex::new(vec![0; port_count])))
    }

    /// Runs `f` with this array as the position array of `counter`. The arrays are swapped back
    /// also when `f` panics (a counter fails like Java where an edge has no position).
    pub fn with<R>(
        &self,
        counter: &mut CrossingsCounter,
        f: impl FnOnce(&mut CrossingsCounter) -> R,
    ) -> R {
        struct Lent<'a, P: std::ops::DerefMut<Target = Vec<i32>>> {
            counter: &'a mut CrossingsCounter,
            positions: P,
        }
        impl<P: std::ops::DerefMut<Target = Vec<i32>>> Drop for Lent<'_, P> {
            fn drop(&mut self) {
                std::mem::swap(&mut self.counter.port_positions, &mut *self.positions);
            }
        }

        let mut positions = self.0.lock();
        std::mem::swap(&mut counter.port_positions, &mut *positions);
        let lent = Lent { counter, positions };
        f(&mut *lent.counter)
    }
}

fn port_id(port: &LPortRef) -> usize {
    let mut port_guard = port.lock();
    port_guard.shape().graph_element().id as usize
}

fn node_id(node: &LNodeRef) -> usize {
    let mut node_guard = node.lock();
    node_guard.shape().graph_element().id as usize
}

fn collect_connected_edges(port: &LPortRef, out: &mut Vec<LEdgeRef>) {
    out.clear();
    {
        let port_guard = port.lock();
        out.extend(port_guard.incoming_edges().iter().cloned());
        out.extend(port_guard.outgoing_edges().iter().cloned());
    }
}

fn is_in_layer(edge: &LEdgeRef) -> bool {
    let (source_layer, target_layer) = {
        let edge_guard = edge.lock();
        let source_layer = edge_guard
            .source()
            .and_then(|port| port.lock().node())
            .and_then(|node| node.lock().layer());
        let target_layer = edge_guard
            .target()
            .and_then(|port| port.lock().node())
            .and_then(|node| node.lock().layer());
        (source_layer, target_layer)
    };
    if let (Some(source_layer), Some(target_layer)) = (source_layer, target_layer) {
        Arc::ptr_eq(&source_layer, &target_layer)
    } else {
        if ElkTrace::global().crossings_breakdown {
            eprintln!("rust-crossings: is_in_layer missing layer endpoint");
        }
        false
    }
}

fn other_end_of(edge: &LEdgeRef, from_port: &LPortRef) -> LPortRef {
    let edge_guard = edge.lock();
    let source = edge_guard.source();
    let target = edge_guard.target();
    match (source, target) {
        (Some(source), Some(target)) => {
            if Arc::ptr_eq(&source, from_port) {
                target
            } else {
                source
            }
        }
        _ => panic!("edge endpoint missing"),
    }
}

fn is_port_self_loop(edge: &LEdgeRef) -> bool {
    let edge_guard = edge.lock();
    let source = edge_guard.source();
    let target = edge_guard.target();
    match (source, target) {
        (Some(source), Some(target)) => Arc::ptr_eq(&source, &target),
        _ => false,
    }
}

fn port_has_property<T: Clone + Send + Sync + 'static>(
    port: &LPortRef,
    property: &org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property<T>,
) -> bool {
    let mut port_guard = port.lock();
    port_guard
        .shape()
        .graph_element()
        .properties()
        .has_property(property)
}

fn empty_stack(
    stack: &mut Vec<LNodeRef>,
    ports: &mut Vec<LPortRef>,
    side: PortSide,
    mut index: i32,
    port_positions: &mut Vec<i32>,
    snapshot: &Option<Arc<CrossMinSnapshot>>,
) -> i32 {
    while let Some(dummy) = stack.pop() {
        let dummy_ports = {
            let mut node_guard = dummy.lock();
            node_guard.port_side_view(side)
        };
        if let Some(port) = dummy_ports.first() {
            let pid = if let Some(ref snap) = snapshot {
                snap.port_id(port) as usize
            } else {
                port_id(port)
            };
            set_port_position(port_positions, pid, index);
            index += 1;
            ports.push(port.clone());
        }
    }
    index
}

fn set_port_position(port_positions: &mut Vec<i32>, pid: usize, position: i32) {
    if pid >= port_positions.len() {
        port_positions.resize(pid + 1, 0);
    }
    port_positions[pid] = position;
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::org::eclipse::elk::alg::layered::graph::{LEdge, LGraph, LNode, LPort, Layer};
    use crate::org::eclipse::elk::alg::layered::p3order::cross_min_snapshot::CrossMinSnapshot;

    fn add_node(
        graph: &crate::org::eclipse::elk::alg::layered::graph::LGraphRef,
        layer: &crate::org::eclipse::elk::alg::layered::graph::LayerRef,
    ) -> LNodeRef {
        let node = LNode::new(graph);
        LNode::set_layer(&node, Some(layer.clone()));
        node
    }

    fn add_port(node: &LNodeRef, side: PortSide) -> LPortRef {
        let port = LPort::new();
        port.lock().set_side(side);
        LPort::set_node(&port, Some(node.clone()));
        port
    }

    fn connect(source: &LPortRef, target: &LPortRef) {
        let edge = LEdge::new();
        LEdge::set_source(&edge, Some(source.clone()));
        LEdge::set_target(&edge, Some(target.clone()));
    }

    fn assign_ids(order: &[Vec<LNodeRef>]) -> usize {
        let mut next_pid = 0i32;
        for layer in order {
            for (ni, node) in layer.iter().enumerate() {
                let mut ng = node.lock();
                ng.shape().graph_element().id = ni as i32;
                for port in ng.ports_mut() {
                    port.lock().shape().graph_element().id = next_pid;
                    next_pid += 1;
                }
            }
        }
        next_pid as usize
    }

    #[test]
    fn count_crossings_between_layers_counts_east_in_layer_when_right_empty() {
        let graph = LGraph::new();
        let layer = Layer::new(&graph);
        graph.lock().layers_mut().push(layer.clone());

        let n0 = add_node(&graph, &layer);
        let n1 = add_node(&graph, &layer);
        let n2 = add_node(&graph, &layer);
        let n3 = add_node(&graph, &layer);

        // Two crossing East in-layer edges: n0 -> n2 and n1 -> n3.
        let p0 = add_port(&n0, PortSide::East);
        let p1 = add_port(&n1, PortSide::East);
        let p2 = add_port(&n2, PortSide::East);
        let p3 = add_port(&n3, PortSide::East);
        connect(&p0, &p2);
        connect(&p1, &p3);

        let left = vec![n0, n1, n2, n3];
        let order = vec![left.clone()];
        let n_ports = assign_ids(&order);

        let mut counter_no_snap = CrossingsCounter::new(vec![0; n_ports]);
        assert_eq!(counter_no_snap.count_crossings_between_layers(&left, &[]), 1);
        assert_eq!(counter_no_snap.count_crossings_between_layers(&[], &[]), 0);

        let snap = Arc::new(CrossMinSnapshot::build(&order, n_ports));
        let mut counter_snap = CrossingsCounter::new(vec![0; n_ports]);
        counter_snap.set_snapshot(snap);
        assert_eq!(counter_snap.count_crossings_between_layers(&left, &[]), 1);
        assert_eq!(counter_snap.count_crossings_between_layers(&[], &[]), 0);
    }

    #[test]
    fn count_crossings_between_layers_counts_west_in_layer_when_left_empty() {
        let graph = LGraph::new();
        let layer = Layer::new(&graph);
        graph.lock().layers_mut().push(layer.clone());

        let n0 = add_node(&graph, &layer);
        let n1 = add_node(&graph, &layer);
        let n2 = add_node(&graph, &layer);
        let n3 = add_node(&graph, &layer);

        // Two crossing West in-layer edges: n0 -> n2 and n1 -> n3.
        let p0 = add_port(&n0, PortSide::West);
        let p1 = add_port(&n1, PortSide::West);
        let p2 = add_port(&n2, PortSide::West);
        let p3 = add_port(&n3, PortSide::West);
        connect(&p0, &p2);
        connect(&p1, &p3);

        let right = vec![n0, n1, n2, n3];
        let order = vec![right.clone()];
        let n_ports = assign_ids(&order);

        let mut counter_no_snap = CrossingsCounter::new(vec![0; n_ports]);
        assert_eq!(counter_no_snap.count_crossings_between_layers(&[], &right), 1);

        let snap = Arc::new(CrossMinSnapshot::build(&order, n_ports));
        let mut counter_snap = CrossingsCounter::new(vec![0; n_ports]);
        counter_snap.set_snapshot(snap);
        assert_eq!(counter_snap.count_crossings_between_layers(&[], &right), 1);
    }

    #[test]
    fn count_crossings_on_ports_snap_handles_out_of_snapshot_neighbor_ports() {
        let graph = LGraph::new();
        let layer0 = Layer::new(&graph);
        let layer1 = Layer::new(&graph);
        {
            let mut g = graph.lock();
            g.layers_mut().push(layer0.clone());
            g.layers_mut().push(layer1.clone());
        }

        let l0 = add_node(&graph, &layer0);
        let l1 = add_node(&graph, &layer0);
        let r0 = add_node(&graph, &layer1);
        let r1 = add_node(&graph, &layer1);

        let l0_e = add_port(&l0, PortSide::East);
        let l0_e_single_ext = add_port(&l0, PortSide::East);
        let l1_e = add_port(&l1, PortSide::East);
        let r0_w = add_port(&r0, PortSide::West);
        let r1_w = add_port(&r1, PortSide::West);

        // Crossing between-layer edges inside the snapshot: l0_e -> r1_w and l1_e -> r0_w.
        connect(&l0_e, &r1_w);
        connect(&l1_e, &r0_w);

        // External ports NOT present in the snapshot: one with id = -1 (u32::MAX) and one >= n_ports.
        let ext_graph = LGraph::new();
        let ext_layer = Layer::new(&ext_graph);
        let ext_node = add_node(&ext_graph, &ext_layer);
        let ext_neg = add_port(&ext_node, PortSide::West);
        ext_neg.lock().shape().graph_element().id = -1;
        let ext_oob = add_port(&ext_node, PortSide::West);
        ext_oob.lock().shape().graph_element().id = 999;

        // deg == 1 out-of-snapshot edge (u32::MAX) and deg > 1 mixed edges (both pred and succ).
        connect(&l0_e_single_ext, &ext_neg);
        connect(&l0_e, &ext_oob);
        connect(&ext_neg, &l1_e);

        let left = vec![l0, l1];
        let right = vec![r0, r1];
        let order = vec![left.clone(), right.clone()];
        let n_ports = assign_ids(&order);

        let mut counter_no_snap = CrossingsCounter::new(vec![0; n_ports]);
        let expected = counter_no_snap.count_crossings_between_layers(&left, &right);
        assert_eq!(expected, 1);

        let snap = Arc::new(CrossMinSnapshot::build(&order, n_ports));
        assert!(!snap.is_layer_pair_pure_bipartite(0));
        let mut counter_snap = CrossingsCounter::new(vec![0; n_ports]);
        counter_snap.set_snapshot(snap);
        let actual = counter_snap.count_crossings_between_layers(&left, &right);
        assert_eq!(actual, expected);
    }

    #[test]
    fn shared_positions_return_to_their_owners_after_a_panic() {
        let shared = SharedPortPositions::new(2);
        let mut counter = CrossingsCounter::new(vec![7, 8, 9]);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            shared.with(&mut counter, |counter| {
                counter.port_positions[0] = 5;
                panic!("a counter fails");
            })
        }));
        assert!(result.is_err());
        assert_eq!(counter.port_positions, vec![7, 8, 9]);
        assert_eq!(*shared.0.lock(), vec![5, 0]);
        assert_eq!(
            shared.with(&mut counter, |counter| counter.port_positions.len()),
            2
        );
        assert_eq!(counter.port_positions, vec![7, 8, 9]);
    }
}
