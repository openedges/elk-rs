use std::cmp::Ordering;
use std::sync::atomic::{AtomicU32, Ordering as AtomicOrdering};
use std::sync::Arc;

use org_eclipse_elk_core::org::eclipse::elk::core::options::port_constraints::PortConstraints;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;
use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

use crate::org::eclipse::elk::alg::layered::graph::{ArenaSync, LNodeRef, LPortRef};
use crate::org::eclipse::elk::alg::layered::options::{
    InternalProperties, LayeredOptions, PortType,
};
use crate::org::eclipse::elk::alg::layered::p3order::counting::IInitializable;
use crate::org::eclipse::elk::alg::layered::p3order::cross_min_snapshot::CrossMinSnapshot;
use crate::org::eclipse::elk::alg::layered::p3order::i_sweep_port_distributor::ISweepPortDistributor;

/// Truncate f64 to f32 precision, matching Java's float[] storage.
#[inline(always)]
fn f32t(v: f64) -> f64 {
    v as f32 as f64
}

/// Precomputed IEEE-754 reciprocals `1.0 / (k + 1)` for `k = 0..=16` (bit-identical to `1.0 / (k as f64 + 1.0)`).
const RECIP_PLUS_ONE: [f64; 17] = [
    1.0,
    1.0 / 2.0,
    1.0 / 3.0,
    1.0 / 4.0,
    1.0 / 5.0,
    1.0 / 6.0,
    1.0 / 7.0,
    1.0 / 8.0,
    1.0 / 9.0,
    1.0 / 10.0,
    1.0 / 11.0,
    1.0 / 12.0,
    1.0 / 13.0,
    1.0 / 14.0,
    1.0 / 15.0,
    1.0 / 16.0,
    1.0 / 17.0,
];

#[inline(always)]
fn recip_plus_one(count: usize) -> f64 {
    if count < RECIP_PLUS_ONE.len() {
        RECIP_PLUS_ONE[count]
    } else {
        1.0 / (count as f64 + 1.0)
    }
}

#[inline(always)]
fn compute_port_bary_inline(
    snap: &CrossMinSnapshot,
    port_ranks: &[f64],
    port_barycenter: &mut [f64],
    pid: u32,
) -> f64 {
    let enc = snap.port_single_non_in_layer_edge(pid);
    if enc != -1 {
        let v = if enc >= 0 {
            (port_ranks[enc as usize] as f32) as f64
        } else {
            (-(port_ranks[(-enc - 2) as usize] as f32)) as f64
        };
        port_barycenter[pid as usize] = v;
        v
    } else {
        let succs = snap.port_successors(pid);
        let preds = snap.port_predecessors(pid);
        let deg = succs.len() + preds.len();
        if deg > 0 {
            let mut sum: f32 = 0.0;
            for &tgt_pid in succs {
                sum += port_ranks.get(tgt_pid as usize).copied().unwrap_or(0.0) as f32;
            }
            for &src_pid in preds {
                sum -= port_ranks.get(src_pid as usize).copied().unwrap_or(0.0) as f32;
            }
            let v = (sum / deg as f32) as f64;
            port_barycenter[pid as usize] = v;
            v
        } else {
            port_barycenter[pid as usize]
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortRankStrategy {
    NodeRelative,
    LayerTotal,
}

pub struct AbstractBarycenterPortDistributor {
    strategy: PortRankStrategy,
    port_ranks: Vec<f64>,
    min_barycenter: f64,
    max_barycenter: f64,
    node_positions: Vec<Vec<usize>>,
    port_barycenter: Vec<f64>,
    in_layer_ports: Vec<LPortRef>,
    n_ports: usize,
    // Reusable buffers for ports_by_side partitioning (avoids 3x Vec alloc per node per sweep)
    side_buf: Vec<LPortRef>,
    south_buf: Vec<LPortRef>,
    north_buf: Vec<LPortRef>,
    // CSR-based u32 port ID buffers (avoids Arc clones in snapshot path)
    side_ids: Vec<u32>,
    south_ids: Vec<u32>,
    north_ids: Vec<u32>,
    in_layer_port_ids: Vec<u32>,
    port_id_buf: Vec<u32>,
    sort_port_ids_buf: Vec<u32>,
    free_flat_buf: Vec<u32>,
    fixed_flat_buf: Vec<u32>,
    pub(crate) snapshot: Option<Arc<CrossMinSnapshot>>,
    pub(crate) arena_sync: Option<Arc<ArenaSync>>,
}

impl AbstractBarycenterPortDistributor {
    pub fn new(num_layers: usize, strategy: PortRankStrategy) -> Self {
        AbstractBarycenterPortDistributor {
            strategy,
            port_ranks: Vec::new(),
            min_barycenter: 0.0,
            max_barycenter: 0.0,
            node_positions: vec![Vec::new(); num_layers],
            port_barycenter: Vec::new(),
            in_layer_ports: Vec::new(),
            n_ports: 0,
            side_buf: Vec::new(),
            south_buf: Vec::new(),
            north_buf: Vec::new(),
            side_ids: Vec::new(),
            south_ids: Vec::new(),
            north_ids: Vec::new(),
            in_layer_port_ids: Vec::new(),
            port_id_buf: Vec::new(),
            sort_port_ids_buf: Vec::new(),
            free_flat_buf: Vec::new(),
            fixed_flat_buf: Vec::new(),
            snapshot: None,
            arena_sync: None,
        }
    }

    #[inline]
    fn snap_port_id(&self, port: &LPortRef) -> usize {
        if let Some(ref snap) = self.snapshot {
            snap.port_id(port) as usize
        } else {
            port_id(port)
        }
    }

    #[inline]
    fn snap_node_id(&self, node: &LNodeRef) -> usize {
        if let Some(ref snap) = self.snapshot {
            snap.node_id(node) as usize
        } else {
            node_id(node)
        }
    }

    pub fn port_ranks(&self) -> &Vec<f64> {
        &self.port_ranks
    }

    fn calculate_port_ranks_node_relative_flat(
        &mut self,
        snap: &CrossMinSnapshot,
        node: &LNodeRef,
        flat: u32,
        rank_sum: f64,
        port_type: PortType,
    ) -> f64 {
        let n_ports = snap.n_ports() as usize;
        if self.port_ranks.len() < n_ports {
            self.port_ranks.resize(n_ports, 0.0);
            self.port_barycenter.resize(n_ports, 0.0);
        }
        let deferred = snap.deferred_port_sync();
        if deferred || snap.node_ports_immutable_order(flat) {
            let result = if deferred {
                let slots = snap.live_node_ports(flat);
                match port_type {
                    PortType::Input => {
                        let input_count = snap.node_input_port_count(flat);
                        if input_count == 0 {
                            1.0
                        } else {
                            let north_input_count = snap.node_north_input_port_count(flat);
                            let incr = 1.0 / (input_count as f64 + 1.0);
                            let mut rest_pos = rank_sum + 1.0 - incr;
                            if north_input_count == 0 {
                                for slot in slots {
                                    let pid = slot.load(AtomicOrdering::Relaxed);
                                    if snap.port_predecessors(pid).is_empty() {
                                        continue;
                                    }
                                    self.port_ranks[pid as usize] = f32t(rest_pos);
                                    rest_pos -= incr;
                                }
                            } else {
                                let mut north_pos = rank_sum + (north_input_count as f64) * incr;
                                for slot in slots {
                                    let pid = slot.load(AtomicOrdering::Relaxed);
                                    if snap.port_predecessors(pid).is_empty() {
                                        continue;
                                    }
                                    if snap.port_side_of(pid) == PortSide::North {
                                        self.port_ranks[pid as usize] = f32t(north_pos);
                                        north_pos -= incr;
                                    } else {
                                        self.port_ranks[pid as usize] = f32t(rest_pos);
                                        rest_pos -= incr;
                                    }
                                }
                            }
                            1.0
                        }
                    }
                    PortType::Output => {
                        let mut output_count = 0usize;
                        for slot in slots {
                            let pid = slot.load(AtomicOrdering::Relaxed);
                            if !snap.port_successors(pid).is_empty() {
                                output_count += 1;
                            }
                        }
                        if output_count == 0 {
                            1.0
                        } else {
                            let incr = 1.0 / (output_count as f64 + 1.0);
                            let mut pos = rank_sum + incr;
                            for slot in slots {
                                let pid = slot.load(AtomicOrdering::Relaxed);
                                if snap.port_successors(pid).is_empty() {
                                    continue;
                                }
                                self.port_ranks[pid as usize] = f32t(pos);
                                pos += incr;
                            }
                            1.0
                        }
                    }
                    _ => 1.0,
                }
            } else {
                let pids = snap.node_ports(flat);
                match port_type {
                    PortType::Input => {
                        let mut input_count = 0usize;
                        let mut north_input_count = 0usize;
                        for &pid in pids {
                            if !snap.port_predecessors(pid).is_empty() {
                                input_count += 1;
                                if snap.port_side_of(pid) == PortSide::North {
                                    north_input_count += 1;
                                }
                            }
                        }
                        if input_count == 0 {
                            1.0
                        } else {
                            let incr = 1.0 / (input_count as f64 + 1.0);
                            let mut north_pos = rank_sum + (north_input_count as f64) * incr;
                            let mut rest_pos = rank_sum + 1.0 - incr;
                            for &pid in pids {
                                if snap.port_predecessors(pid).is_empty() {
                                    continue;
                                }
                                if snap.port_side_of(pid) == PortSide::North {
                                    self.port_ranks[pid as usize] = f32t(north_pos);
                                    north_pos -= incr;
                                } else {
                                    self.port_ranks[pid as usize] = f32t(rest_pos);
                                    rest_pos -= incr;
                                }
                            }
                            1.0
                        }
                    }
                    PortType::Output => {
                        let mut output_count = 0usize;
                        for &pid in pids {
                            if !snap.port_successors(pid).is_empty() {
                                output_count += 1;
                            }
                        }
                        if output_count == 0 {
                            1.0
                        } else {
                            let incr = 1.0 / (output_count as f64 + 1.0);
                            let mut pos = rank_sum + incr;
                            for &pid in pids {
                                if snap.port_successors(pid).is_empty() {
                                    continue;
                                }
                                self.port_ranks[pid as usize] = f32t(pos);
                                pos += incr;
                            }
                            1.0
                        }
                    }
                    _ => 1.0,
                }
            };
            return result;
        }

        let mut buf = std::mem::take(&mut self.port_id_buf);
        buf.clear();
        {
            let node_guard = node.lock();
            for port in node_guard.ports() {
                buf.push(snap.port_id(port));
            }
        }
        let result = match port_type {
            PortType::Input => {
                let mut input_count = 0usize;
                let mut north_input_count = 0usize;
                for &pid in &buf {
                    if !snap.port_predecessors(pid).is_empty() {
                        input_count += 1;
                        if snap.port_side_of(pid) == PortSide::North {
                            north_input_count += 1;
                        }
                    }
                }
                if input_count == 0 {
                    1.0
                } else {
                    let incr = 1.0 / (input_count as f64 + 1.0);
                    let mut north_pos = rank_sum + (north_input_count as f64) * incr;
                    let mut rest_pos = rank_sum + 1.0 - incr;
                    for &pid in &buf {
                        if snap.port_predecessors(pid).is_empty() {
                            continue;
                        }
                        if snap.port_side_of(pid) == PortSide::North {
                            self.port_ranks[pid as usize] = f32t(north_pos);
                            north_pos -= incr;
                        } else {
                            self.port_ranks[pid as usize] = f32t(rest_pos);
                            rest_pos -= incr;
                        }
                    }
                    1.0
                }
            }
            PortType::Output => {
                let mut output_count = 0usize;
                for &pid in &buf {
                    if !snap.port_successors(pid).is_empty() {
                        output_count += 1;
                    }
                }
                if output_count == 0 {
                    1.0
                } else {
                    let incr = 1.0 / (output_count as f64 + 1.0);
                    let mut pos = rank_sum + incr;
                    for &pid in &buf {
                        if snap.port_successors(pid).is_empty() {
                            continue;
                        }
                        self.port_ranks[pid as usize] = f32t(pos);
                        pos += incr;
                    }
                    1.0
                }
            }
            _ => 1.0,
        };
        self.port_id_buf = buf;
        result
    }

    /// Hoisted layer-level port rank computation: checks strategy/port_type/deferred/capacity
    /// once per layer and uses 1-byte `port_io_flags` lookups (`port_has_in`/`port_has_out`).
    fn calculate_port_ranks_flat_layer(
        &mut self,
        snap: &CrossMinSnapshot,
        layer: &[LNodeRef],
        layer_flats: &[u32],
        port_type: PortType,
    ) {
        let n_ports = snap.n_ports() as usize;
        if self.port_ranks.len() < n_ports {
            self.port_ranks.resize(n_ports, 0.0);
            self.port_barycenter.resize(n_ports, 0.0);
        }
        if snap.deferred_port_sync() {
            let port_ranks = &mut self.port_ranks;
            let side_clean = !snap.live_ports_side_dirty();
            let all_pure_ew = side_clean && snap.all_nodes_pure_ew_io();
            let mut rank_sum = 0.0f64;
            match (self.strategy, port_type) {
                (PortRankStrategy::LayerTotal, PortType::Input) => {
                    if all_pure_ew {
                        for &flat in layer_flats {
                            let slots = snap.live_node_west_ports(flat);
                            let input_count = slots.len();
                            if input_count == 0 {
                                continue;
                            }
                            let mut rest_pos = rank_sum + input_count as f64;
                            for slot in slots {
                                let pid = slot.load(AtomicOrdering::Relaxed);
                                port_ranks[pid as usize] = f32t(rest_pos);
                                rest_pos -= 1.0;
                            }
                            rank_sum += input_count as f64;
                        }
                    } else {
                        for &flat in layer_flats {
                            let input_count = snap.node_input_port_count(flat);
                            if input_count == 0 {
                                continue;
                            }
                            let mut rest_pos = rank_sum + input_count as f64;
                            if side_clean && snap.node_is_pure_ew_io(flat) {
                                for slot in snap.live_node_west_ports(flat) {
                                    let pid = slot.load(AtomicOrdering::Relaxed);
                                    port_ranks[pid as usize] = f32t(rest_pos);
                                    rest_pos -= 1.0;
                                }
                            } else {
                                let slots = snap.live_node_ports(flat);
                                let north_input_count = snap.node_north_input_port_count(flat);
                                if north_input_count == 0 {
                                    for slot in slots {
                                        let pid = slot.load(AtomicOrdering::Relaxed);
                                        if !snap.port_has_in(pid) {
                                            continue;
                                        }
                                        port_ranks[pid as usize] = f32t(rest_pos);
                                        rest_pos -= 1.0;
                                    }
                                } else {
                                    let mut north_pos = rank_sum + north_input_count as f64;
                                    for slot in slots {
                                        let pid = slot.load(AtomicOrdering::Relaxed);
                                        if !snap.port_has_in(pid) {
                                            continue;
                                        }
                                        if snap.port_side_of(pid) == PortSide::North {
                                            port_ranks[pid as usize] = f32t(north_pos);
                                            north_pos -= 1.0;
                                        } else {
                                            port_ranks[pid as usize] = f32t(rest_pos);
                                            rest_pos -= 1.0;
                                        }
                                    }
                                }
                            }
                            rank_sum += input_count as f64;
                        }
                    }
                    return;
                }
                (PortRankStrategy::LayerTotal, PortType::Output) => {
                    if all_pure_ew {
                        for &flat in layer_flats {
                            let slots = snap.live_node_east_ports(flat);
                            let output_count = slots.len();
                            if output_count == 0 {
                                continue;
                            }
                            let mut pos = 0.0;
                            for slot in slots {
                                let pid = slot.load(AtomicOrdering::Relaxed);
                                pos += 1.0;
                                port_ranks[pid as usize] = f32t(rank_sum + pos);
                            }
                            rank_sum += pos;
                        }
                    } else {
                        for &flat in layer_flats {
                            let output_count = snap.node_output_port_count(flat);
                            if output_count == 0 {
                                continue;
                            }
                            let mut pos = 0.0;
                            if side_clean && snap.node_is_pure_ew_io(flat) {
                                for slot in snap.live_node_east_ports(flat) {
                                    let pid = slot.load(AtomicOrdering::Relaxed);
                                    pos += 1.0;
                                    port_ranks[pid as usize] = f32t(rank_sum + pos);
                                }
                            } else {
                                for slot in snap.live_node_ports(flat) {
                                    let pid = slot.load(AtomicOrdering::Relaxed);
                                    if !snap.port_has_out(pid) {
                                        continue;
                                    }
                                    pos += 1.0;
                                    port_ranks[pid as usize] = f32t(rank_sum + pos);
                                }
                            }
                            rank_sum += pos;
                        }
                    }
                    return;
                }
                (PortRankStrategy::NodeRelative, PortType::Input) => {
                    if all_pure_ew {
                        for &flat in layer_flats {
                            let slots = snap.live_node_west_ports(flat);
                            let input_count = slots.len();
                            if input_count == 1 {
                                let pid = slots[0].load(AtomicOrdering::Relaxed);
                                port_ranks[pid as usize] = f32t(rank_sum + 0.5);
                            } else if input_count != 0 {
                                let incr = recip_plus_one(input_count);
                                let mut rest_pos = rank_sum + 1.0 - incr;
                                for slot in slots {
                                    let pid = slot.load(AtomicOrdering::Relaxed);
                                    port_ranks[pid as usize] = f32t(rest_pos);
                                    rest_pos -= incr;
                                }
                            }
                            rank_sum += 1.0;
                        }
                    } else {
                        for &flat in layer_flats {
                            let input_count = snap.node_input_port_count(flat);
                            if input_count != 0 {
                                let incr = recip_plus_one(input_count);
                                let mut rest_pos = rank_sum + 1.0 - incr;
                                if side_clean && snap.node_is_pure_ew_io(flat) {
                                    for slot in snap.live_node_west_ports(flat) {
                                        let pid = slot.load(AtomicOrdering::Relaxed);
                                        port_ranks[pid as usize] = f32t(rest_pos);
                                        rest_pos -= incr;
                                    }
                                } else {
                                    let slots = snap.live_node_ports(flat);
                                    let north_input_count = snap.node_north_input_port_count(flat);
                                    if north_input_count == 0 {
                                        for slot in slots {
                                            let pid = slot.load(AtomicOrdering::Relaxed);
                                            if !snap.port_has_in(pid) {
                                                continue;
                                            }
                                            port_ranks[pid as usize] = f32t(rest_pos);
                                            rest_pos -= incr;
                                        }
                                    } else {
                                        let mut north_pos =
                                            rank_sum + (north_input_count as f64) * incr;
                                        for slot in slots {
                                            let pid = slot.load(AtomicOrdering::Relaxed);
                                            if !snap.port_has_in(pid) {
                                                continue;
                                            }
                                            if snap.port_side_of(pid) == PortSide::North {
                                                port_ranks[pid as usize] = f32t(north_pos);
                                                north_pos -= incr;
                                            } else {
                                                port_ranks[pid as usize] = f32t(rest_pos);
                                                rest_pos -= incr;
                                            }
                                        }
                                    }
                                }
                            }
                            rank_sum += 1.0;
                        }
                    }
                    return;
                }
                (PortRankStrategy::NodeRelative, PortType::Output) => {
                    if all_pure_ew {
                        for &flat in layer_flats {
                            let slots = snap.live_node_east_ports(flat);
                            let output_count = slots.len();
                            if output_count == 1 {
                                let pid = slots[0].load(AtomicOrdering::Relaxed);
                                port_ranks[pid as usize] = f32t(rank_sum + 0.5);
                            } else if output_count != 0 {
                                let incr = recip_plus_one(output_count);
                                let mut pos = rank_sum + incr;
                                for slot in slots {
                                    let pid = slot.load(AtomicOrdering::Relaxed);
                                    port_ranks[pid as usize] = f32t(pos);
                                    pos += incr;
                                }
                            }
                            rank_sum += 1.0;
                        }
                    } else {
                        for &flat in layer_flats {
                            let output_count = snap.node_output_port_count(flat);
                            if output_count != 0 {
                                let incr = recip_plus_one(output_count);
                                let mut pos = rank_sum + incr;
                                if side_clean && snap.node_is_pure_ew_io(flat) {
                                    for slot in snap.live_node_east_ports(flat) {
                                        let pid = slot.load(AtomicOrdering::Relaxed);
                                        port_ranks[pid as usize] = f32t(pos);
                                        pos += incr;
                                    }
                                } else {
                                    for slot in snap.live_node_ports(flat) {
                                        let pid = slot.load(AtomicOrdering::Relaxed);
                                        if !snap.port_has_out(pid) {
                                            continue;
                                        }
                                        port_ranks[pid as usize] = f32t(pos);
                                        pos += incr;
                                    }
                                }
                            }
                            rank_sum += 1.0;
                        }
                    }
                    return;
                }
                _ => return,
            }
        }

        let mut consumed_rank = 0.0;
        for (node, &flat) in layer.iter().zip(layer_flats.iter()) {
            consumed_rank += match self.strategy {
                PortRankStrategy::NodeRelative => self.calculate_port_ranks_node_relative_flat(
                    snap,
                    node,
                    flat,
                    consumed_rank,
                    port_type,
                ),
                PortRankStrategy::LayerTotal => self.calculate_port_ranks_layer_total_flat(
                    snap,
                    node,
                    flat,
                    consumed_rank,
                    port_type,
                ),
            };
        }
    }

    fn calculate_port_ranks_layer_total_flat(
        &mut self,
        snap: &CrossMinSnapshot,
        node: &LNodeRef,
        flat: u32,
        rank_sum: f64,
        port_type: PortType,
    ) -> f64 {
        let n_ports = snap.n_ports() as usize;
        if self.port_ranks.len() < n_ports {
            self.port_ranks.resize(n_ports, 0.0);
            self.port_barycenter.resize(n_ports, 0.0);
        }
        let deferred = snap.deferred_port_sync();
        if deferred || snap.node_ports_immutable_order(flat) {
            if deferred {
                let slots = snap.live_node_ports(flat);
                return match port_type {
                    PortType::Input => {
                        let input_count = snap.node_input_port_count(flat);
                        if input_count == 0 {
                            0.0
                        } else {
                            let north_input_count = snap.node_north_input_port_count(flat);
                            let mut rest_pos = rank_sum + input_count as f64;
                            if north_input_count == 0 {
                                for slot in slots {
                                    let pid = slot.load(AtomicOrdering::Relaxed);
                                    if snap.port_predecessors(pid).is_empty() {
                                        continue;
                                    }
                                    self.port_ranks[pid as usize] = f32t(rest_pos);
                                    rest_pos -= 1.0;
                                }
                            } else {
                                let mut north_pos = rank_sum + north_input_count as f64;
                                for slot in slots {
                                    let pid = slot.load(AtomicOrdering::Relaxed);
                                    if snap.port_predecessors(pid).is_empty() {
                                        continue;
                                    }
                                    if snap.port_side_of(pid) == PortSide::North {
                                        self.port_ranks[pid as usize] = f32t(north_pos);
                                        north_pos -= 1.0;
                                    } else {
                                        self.port_ranks[pid as usize] = f32t(rest_pos);
                                        rest_pos -= 1.0;
                                    }
                                }
                            }
                            input_count as f64
                        }
                    }
                    PortType::Output => {
                        let mut pos = 0.0;
                        for slot in slots {
                            let pid = slot.load(AtomicOrdering::Relaxed);
                            if snap.port_successors(pid).is_empty() {
                                continue;
                            }
                            pos += 1.0;
                            self.port_ranks[pid as usize] = f32t(rank_sum + pos);
                        }
                        pos
                    }
                    _ => 0.0,
                };
            }
            let pids = snap.node_ports(flat);
            return match port_type {
                PortType::Input => {
                    let mut input_count = 0usize;
                    let mut north_input_count = 0usize;
                    for &pid in pids {
                        if !snap.port_predecessors(pid).is_empty() {
                            input_count += 1;
                            if snap.port_side_of(pid) == PortSide::North {
                                north_input_count += 1;
                            }
                        }
                    }
                    if input_count == 0 {
                        0.0
                    } else {
                        let mut north_pos = rank_sum + north_input_count as f64;
                        let mut rest_pos = rank_sum + input_count as f64;
                        for &pid in pids {
                            if snap.port_predecessors(pid).is_empty() {
                                continue;
                            }
                            if snap.port_side_of(pid) == PortSide::North {
                                self.port_ranks[pid as usize] = f32t(north_pos);
                                north_pos -= 1.0;
                            } else {
                                self.port_ranks[pid as usize] = f32t(rest_pos);
                                rest_pos -= 1.0;
                            }
                        }
                        input_count as f64
                    }
                }
                PortType::Output => {
                    let mut pos = 0.0;
                    for &pid in pids {
                        if snap.port_successors(pid).is_empty() {
                            continue;
                        }
                        pos += 1.0;
                        self.port_ranks[pid as usize] = f32t(rank_sum + pos);
                    }
                    pos
                }
                _ => 0.0,
            };
        }

        let mut buf = std::mem::take(&mut self.port_id_buf);
        buf.clear();
        {
            let node_guard = node.lock();
            for port in node_guard.ports() {
                buf.push(snap.port_id(port));
            }
        }
        let result = match port_type {
            PortType::Input => {
                let mut input_count = 0usize;
                let mut north_input_count = 0usize;
                for &pid in &buf {
                    if !snap.port_predecessors(pid).is_empty() {
                        input_count += 1;
                        if snap.port_side_of(pid) == PortSide::North {
                            north_input_count += 1;
                        }
                    }
                }
                if input_count == 0 {
                    0.0
                } else {
                    let mut north_pos = rank_sum + north_input_count as f64;
                    let mut rest_pos = rank_sum + input_count as f64;
                    for &pid in &buf {
                        if snap.port_predecessors(pid).is_empty() {
                            continue;
                        }
                        if snap.port_side_of(pid) == PortSide::North {
                            self.port_ranks[pid as usize] = f32t(north_pos);
                            north_pos -= 1.0;
                        } else {
                            self.port_ranks[pid as usize] = f32t(rest_pos);
                            rest_pos -= 1.0;
                        }
                    }
                    input_count as f64
                }
            }
            PortType::Output => {
                let mut pos = 0.0;
                for &pid in &buf {
                    if snap.port_successors(pid).is_empty() {
                        continue;
                    }
                    pos += 1.0;
                    self.port_ranks[pid as usize] = f32t(rank_sum + pos);
                }
                pos
            }
            _ => 0.0,
        };
        self.port_id_buf = buf;
        result
    }

    fn calculate_port_ranks_for_node(
        &mut self,
        node: &LNodeRef,
        rank_sum: f64,
        port_type: PortType,
    ) -> f64 {
        match self.strategy {
            PortRankStrategy::NodeRelative => {
                self.calculate_port_ranks_node_relative(node, rank_sum, port_type)
            }
            PortRankStrategy::LayerTotal => {
                self.calculate_port_ranks_layer_total(node, rank_sum, port_type)
            }
        }
    }

    fn calculate_port_ranks_node_relative(
        &mut self,
        node: &LNodeRef,
        rank_sum: f64,
        port_type: PortType,
    ) -> f64 {
        let snap = self.snapshot.clone();
        if let Some(snap) = &snap {
            let flat = snap.node_flat_index(node);
            return self.calculate_port_ranks_node_relative_flat(snap, node, flat, rank_sum, port_type);
        }

        // Fallback lock path (no snapshot available)
        let ports = node
            .lock().ports().clone();
        match port_type {
            PortType::Input => {
                let mut input_count = 0usize;
                let mut north_input_count = 0usize;
                for port in &ports {
                    let incoming = {
                        let port_guard = port.lock();
                        !port_guard.incoming_edges().is_empty()
                    };
                    let side = port
                        .lock().side();
                    if incoming {
                        input_count += 1;
                        if side == PortSide::North {
                            north_input_count += 1;
                        }
                    }
                }
                if input_count == 0 {
                    return 1.0;
                }
                let incr = 1.0 / (input_count as f64 + 1.0);
                let mut north_pos = rank_sum + (north_input_count as f64) * incr;
                let mut rest_pos = rank_sum + 1.0 - incr;
                let input_ports = {
                    let node_guard = node.lock();
                    node_guard.ports_by_type(PortType::Input)
                };
                for port in input_ports {
                    let pid = port_id(&port);
                    self.ensure_port_capacity(pid);
                    let side = port
                        .lock().side();
                    if side == PortSide::North {
                        self.port_ranks[pid] = f32t(north_pos);
                        north_pos -= incr;
                    } else {
                        self.port_ranks[pid] = f32t(rest_pos);
                        rest_pos -= incr;
                    }
                }
                1.0
            }
            PortType::Output => {
                let mut output_count = 0usize;
                for port in &ports {
                    let outgoing = {
                        let port_guard = port.lock();
                        !port_guard.outgoing_edges().is_empty()
                    };
                    if outgoing {
                        output_count += 1;
                    }
                }
                if output_count == 0 {
                    return 1.0;
                }
                let incr = 1.0 / (output_count as f64 + 1.0);
                let mut pos = rank_sum + incr;
                let output_ports = {
                    let node_guard = node.lock();
                    node_guard.ports_by_type(PortType::Output)
                };
                for port in output_ports {
                    let pid = port_id(&port);
                    self.ensure_port_capacity(pid);
                    self.port_ranks[pid] = f32t(pos);
                    pos += incr;
                }
                1.0
            }
            _ => 1.0,
        }
    }

    fn calculate_port_ranks_layer_total(
        &mut self,
        node: &LNodeRef,
        rank_sum: f64,
        port_type: PortType,
    ) -> f64 {
        let snap = self.snapshot.clone();
        if let Some(snap) = &snap {
            let flat = snap.node_flat_index(node);
            return self.calculate_port_ranks_layer_total_flat(snap, node, flat, rank_sum, port_type);
        }

        // Fallback lock path (no snapshot available)
        let ports = node
            .lock().ports().clone();
        match port_type {
            PortType::Input => {
                let mut input_count = 0usize;
                let mut north_input_count = 0usize;
                for port in &ports {
                    let incoming = {
                        let port_guard = port.lock();
                        !port_guard.incoming_edges().is_empty()
                    };
                    let side = port
                        .lock().side();
                    if incoming {
                        input_count += 1;
                        if side == PortSide::North {
                            north_input_count += 1;
                        }
                    }
                }
                if input_count == 0 {
                    return 0.0;
                }
                let mut north_pos = rank_sum + north_input_count as f64;
                let mut rest_pos = rank_sum + input_count as f64;
                let input_ports = {
                    let node_guard = node.lock();
                    node_guard.ports_by_type(PortType::Input)
                };
                for port in input_ports {
                    let pid = port_id(&port);
                    self.ensure_port_capacity(pid);
                    let side = port
                        .lock().side();
                    if side == PortSide::North {
                        self.port_ranks[pid] = f32t(north_pos);
                        north_pos -= 1.0;
                    } else {
                        self.port_ranks[pid] = f32t(rest_pos);
                        rest_pos -= 1.0;
                    }
                }
                input_count as f64
            }
            PortType::Output => {
                let output_ports = {
                    let node_guard = node.lock();
                    node_guard.ports_by_type(PortType::Output)
                };
                let mut pos = 0.0;
                for port in output_ports {
                    pos += 1.0;
                    let pid = port_id(&port);
                    self.ensure_port_capacity(pid);
                    self.port_ranks[pid] = f32t(rank_sum + pos);
                }
                pos
            }
            _ => 0.0,
        }
    }

    fn distribute_ports(
        &mut self,
        node: &LNodeRef,
        side: PortSide,
        layer_index: usize,
        layer_size: usize,
    ) {
        if self.snapshot.is_some() {
            let snap = self.snapshot.take().unwrap();
            self.distribute_ports_snap(&snap, node, side, layer_index, layer_size);
            self.snapshot = Some(snap);
            return;
        }
        // Lock-based fallback
        let timing = ElkTrace::global().crossmin_timing;
        let (node_id, constraints, ports_snapshot) = {
            let mut node_guard = node.lock();
            (
                node_guard.shape().graph_element().id,
                node_guard
                    .get_property(LayeredOptions::PORT_CONSTRAINTS)
                    .unwrap_or(PortConstraints::Undefined),
                node_guard.ports().clone(),
            )
        };
        if timing {
            eprintln!(
                "crossmin: distribute_ports begin node={} side={:?} layer={} ports={} constraints={:?}",
                node_id, side, layer_index, ports_snapshot.len(), constraints
            );
        }
        self.side_buf.clear();
        self.south_buf.clear();
        self.north_buf.clear();
        for port in &ports_snapshot {
            let s = port.lock().side();
            if s == side { self.side_buf.push(port.clone()); }
            if s == PortSide::South { self.south_buf.push(port.clone()); }
            if s == PortSide::North { self.north_buf.push(port.clone()); }
        }

        if constraints.is_order_fixed() {
            if timing { eprintln!("crossmin: distribute_ports node={} fixed-order skip", node_id); }
            return;
        }

        if timing {
            eprintln!(
                "crossmin: distribute_ports node={} side_ports={} south_ports={} north_ports={}",
                node_id, self.side_buf.len(), self.south_buf.len(), self.north_buf.len()
            );
        }
        let buf = std::mem::take(&mut self.side_buf);
        self.distribute_ports_for_iter(node, &buf, node_id, layer_index, layer_size);
        self.side_buf = buf;

        let buf = std::mem::take(&mut self.south_buf);
        self.distribute_ports_for_iter(node, &buf, node_id, layer_index, layer_size);
        self.south_buf = buf;

        let buf = std::mem::take(&mut self.north_buf);
        self.distribute_ports_for_iter(node, &buf, node_id, layer_index, layer_size);
        self.north_buf = buf;
        self.sort_ports(node);
        if timing { eprintln!("crossmin: distribute_ports end node={}", node_id); }
    }

    /// CSR-based distribute_ports — zero ports().clone(), zero Arc clones for partitioning.
    fn distribute_ports_snap(
        &mut self,
        snap: &CrossMinSnapshot,
        node: &LNodeRef,
        side: PortSide,
        layer_index: usize,
        layer_size: usize,
    ) {
        let flat = snap.node_flat_index(node);
        self.distribute_ports_flat(snap, node, flat, side, layer_index, layer_size);
    }

    fn distribute_ports_flat(
        &mut self,
        snap: &CrossMinSnapshot,
        node: &LNodeRef,
        flat: u32,
        side: PortSide,
        layer_index: usize,
        layer_size: usize,
    ) {
        let timing = ElkTrace::global().crossmin_timing;

        // Fast-path: fixed port order or <= 1 port per side (already sorted by PortSide)
        // cannot change port ordering during distribution.
        // Compound parent nodes (`node_has_nested_graph`) can have PORT_CONSTRAINTS promoted
        // to FixedOrder mid-sweep by `set_port_order_on_parent_graph`, so read live property.
        let is_fixed_order = if snap.node_has_nested_graph(flat) {
            node.lock()
                .get_property(LayeredOptions::PORT_CONSTRAINTS)
                .unwrap_or(PortConstraints::Undefined)
                .is_order_fixed()
        } else {
            snap.node_ports_fixed_order(flat)
        };
        if !timing && (is_fixed_order || snap.node_ports_immutable_order(flat)) {
            return;
        }

        let node_id = snap.node_graph_id_of(flat) as i32;
        let port_ids = snap.node_ports(flat);
        if timing {
            let constraints = if snap.node_has_nested_graph(flat) {
                node.lock()
                    .get_property(LayeredOptions::PORT_CONSTRAINTS)
                    .unwrap_or(PortConstraints::Undefined)
            } else if let Some(ref sync) = self.arena_sync {
                if let Some(nid) = sync.node_id(node) {
                    sync.arena()
                        .node_properties(nid)
                        .get_property(LayeredOptions::PORT_CONSTRAINTS)
                        .unwrap_or(PortConstraints::Undefined)
                } else {
                    node.lock()
                        .get_property(LayeredOptions::PORT_CONSTRAINTS)
                        .unwrap_or(PortConstraints::Undefined)
                }
            } else {
                node.lock()
                    .get_property(LayeredOptions::PORT_CONSTRAINTS)
                    .unwrap_or(PortConstraints::Undefined)
            };
            eprintln!(
                "crossmin: distribute_ports begin node={} side={:?} layer={} ports={} constraints={:?}",
                node_id, side, layer_index, port_ids.len(), constraints
            );
            if constraints.is_order_fixed() {
                eprintln!(
                    "crossmin: distribute_ports node={} fixed-order skip",
                    node_id
                );
                return;
            }
        }

        if !snap.node_has_ns_ports(flat) && matches!(side, PortSide::East | PortSide::West) {
            if !timing
                && !snap.layer_side_has_in_layer_edges(layer_index, side)
                && snap.node_ports_sorted_by_side(flat)
            {
                // Zero-copy inline fast path: no N/S ports, no in-layer edges on this side,
                // and side ports form a contiguous sub-slice in `snap.node_port_ids`/`live_port_ids`.
                let n_ports = snap.n_ports() as usize;
                if self.port_barycenter.len() < n_ports {
                    self.port_ranks.resize(n_ports, 0.0);
                    self.port_barycenter.resize(n_ports, 0.0);
                }
                if snap.deferred_port_sync()
                    && !snap.live_ports_side_dirty()
                    && !snap.live_ports_externally_written()
                    && snap.node_has_only_ew_ports(flat)
                {
                    // Single-side fused barycenter + sortedness check + sort:
                    // the opposite side's barycenters did not change and remain sorted.
                    let side_slots = snap.live_node_side_ports(flat, side);
                    let slen = side_slots.len();
                    if slen <= 1 {
                        return;
                    }
                    let port_ranks = &self.port_ranks;
                    let port_barycenter = &mut self.port_barycenter;
                    if slen == 2 {
                        let p0 = side_slots[0].load(AtomicOrdering::Relaxed);
                        let p1 = side_slots[1].load(AtomicOrdering::Relaxed);
                        let b0 = compute_port_bary_inline(snap, port_ranks, port_barycenter, p0);
                        let b1 = compute_port_bary_inline(snap, port_ranks, port_barycenter, p1);
                        if b0 != 0.0 && (b1 == 0.0 || b0 > b1) {
                            side_slots[0].store(p1, AtomicOrdering::Relaxed);
                            side_slots[1].store(p0, AtomicOrdering::Relaxed);
                        }
                        return;
                    }
                    let p0 = side_slots[0].load(AtomicOrdering::Relaxed);
                    let mut prev_b =
                        compute_port_bary_inline(snap, port_ranks, port_barycenter, p0);
                    let mut unsorted = false;
                    for slot in &side_slots[1..] {
                        let pid = slot.load(AtomicOrdering::Relaxed);
                        let b = compute_port_bary_inline(snap, port_ranks, port_barycenter, pid);
                        if prev_b != 0.0 && (b == 0.0 || prev_b > b) {
                            unsorted = true;
                        }
                        prev_b = b;
                    }
                    if !unsorted {
                        return;
                    }
                    if slen <= 16 {
                        sort_live_ports_by_bary_unsorted(side_slots, port_barycenter);
                        return;
                    }
                    let mut port_ids = std::mem::take(&mut self.sort_port_ids_buf);
                    port_ids.clear();
                    for slot in side_slots {
                        port_ids.push(slot.load(AtomicOrdering::Relaxed));
                    }
                    port_ids.sort_by(|&a, &b| {
                        let bary_a = port_barycenter[a as usize];
                        let bary_b = port_barycenter[b as usize];
                        if bary_a == 0.0 && bary_b == 0.0 {
                            Ordering::Equal
                        } else if bary_a == 0.0 {
                            Ordering::Less
                        } else if bary_b == 0.0 {
                            Ordering::Greater
                        } else {
                            bary_a.partial_cmp(&bary_b).unwrap_or(Ordering::Equal)
                        }
                    });
                    for (slot, &pid) in side_slots.iter().zip(port_ids.iter()) {
                        slot.store(pid, AtomicOrdering::Relaxed);
                    }
                    self.sort_port_ids_buf = port_ids;
                    return;
                }
                let side_slice = snap.node_side_ports(flat, side);
                let port_ranks = &self.port_ranks;
                let port_barycenter = &mut self.port_barycenter;
                for &pid in side_slice {
                    compute_port_bary_inline(snap, port_ranks, port_barycenter, pid);
                }
                self.sort_ports_flat(snap, node, flat);
                return;
            }
            // Fast path: no North/South ports — only process `side` ports directly.
            self.side_ids.clear();
            for &pid in port_ids {
                if snap.port_side_of(pid) == side {
                    self.side_ids.push(pid);
                }
            }
            if timing {
                eprintln!(
                    "crossmin: distribute_ports node={} side_ports={} south_ports=0 north_ports=0",
                    node_id, self.side_ids.len()
                );
            }
            if !self.side_ids.is_empty() {
                let buf = std::mem::take(&mut self.side_ids);
                self.distribute_ports_for_iter_flat(
                    snap, node, flat, &buf, node_id, layer_index, layer_size,
                );
                self.side_ids = buf;
            }
        } else {
            // Partition port IDs by side using CSR (zero Arc clones)
            self.side_ids.clear();
            self.south_ids.clear();
            self.north_ids.clear();
            for &pid in port_ids {
                let s = snap.port_side_of(pid);
                if s == side {
                    self.side_ids.push(pid);
                }
                if s == PortSide::South {
                    self.south_ids.push(pid);
                }
                if s == PortSide::North {
                    self.north_ids.push(pid);
                }
            }

            if timing {
                eprintln!(
                    "crossmin: distribute_ports node={} side_ports={} south_ports={} north_ports={}",
                    node_id, self.side_ids.len(), self.south_ids.len(), self.north_ids.len()
                );
            }

            if !self.side_ids.is_empty() {
                let buf = std::mem::take(&mut self.side_ids);
                self.distribute_ports_for_iter_flat(
                    snap, node, flat, &buf, node_id, layer_index, layer_size,
                );
                self.side_ids = buf;
            }
            if !self.south_ids.is_empty() {
                let buf = std::mem::take(&mut self.south_ids);
                self.distribute_ports_for_iter_flat(
                    snap, node, flat, &buf, node_id, layer_index, layer_size,
                );
                self.south_ids = buf;
            }
            if !self.north_ids.is_empty() {
                let buf = std::mem::take(&mut self.north_ids);
                self.distribute_ports_for_iter_flat(
                    snap, node, flat, &buf, node_id, layer_index, layer_size,
                );
                self.north_ids = buf;
            }
        }

        self.sort_ports_flat(snap, node, flat);
        if timing {
            eprintln!("crossmin: distribute_ports end node={}", node_id);
        }
    }

    /// CSR-based port iteration + in-layer collection — uses u32 port IDs, zero Arc clones.
    #[allow(clippy::too_many_arguments)]
    fn distribute_ports_for_iter_flat(
        &mut self,
        snap: &CrossMinSnapshot,
        node: &LNodeRef,
        flat: u32,
        port_ids: &[u32],
        node_id: i32,
        layer_index: usize,
        layer_size: usize,
    ) {
        let timing = ElkTrace::global().crossmin_timing;
        if timing {
            eprintln!(
                "crossmin: distribute_ports_for_iter node={} layer={} ports={}",
                node_id, layer_index, port_ids.len()
            );
        }

        let n_ports = snap.n_ports() as usize;
        if self.port_barycenter.len() < n_ports {
            self.port_ranks.resize(n_ports, 0.0);
            self.port_barycenter.resize(n_ports, 0.0);
        }

        self.in_layer_port_ids.clear();
        self.min_barycenter = 0.0;
        self.max_barycenter = 0.0;
        let absurdly_large_float: f32 = (2 * layer_size + 1) as f32;
        let node_layer = snap.node_layer_of(flat);

        'port_iteration: for &pid in port_ids {
            let pid_usize = pid as usize;
            if timing { eprintln!("crossmin: iterate_ports port_id={}", pid_usize); }
            let side = snap.port_side_of(pid);
            if timing { eprintln!("crossmin: port_id={} side={:?}", pid_usize, side); }
            let north_south_port = matches!(side, PortSide::North | PortSide::South);
            let mut sum: f32 = 0.0;

            if north_south_port {
                if !timing && snap.ns_metadata_complete() {
                    let dummy_flat = snap.port_dummy_node(pid);
                    if dummy_flat == u32::MAX {
                        continue;
                    }
                    let mut input = false;
                    let mut output = false;
                    for &dpid in snap.node_ports(dummy_flat) {
                        if snap.port_origin_port(dpid) != pid {
                            continue;
                        }
                        if snap.port_has_out(dpid) {
                            output = true;
                        } else if snap.port_has_in(dpid) {
                            input = true;
                        }
                    }
                    let dummy_layer = snap.node_layer_of(dummy_flat) as usize;
                    let dummy_nid = snap.node_graph_id_of(dummy_flat) as usize;
                    let pos = self
                        .node_positions
                        .get(dummy_layer)
                        .and_then(|positions| positions.get(dummy_nid))
                        .copied()
                        .unwrap_or(dummy_nid);
                    let contribution = if input && (input ^ output) {
                        if side == PortSide::North {
                            -(pos as f64)
                        } else {
                            absurdly_large_float as f64 - pos as f64
                        }
                    } else if output && (input ^ output) {
                        pos as f64 + 1.0
                    } else if input && output {
                        if side == PortSide::North {
                            0.0
                        } else {
                            absurdly_large_float as f64 / 2.0
                        }
                    } else {
                        0.0
                    };
                    sum += contribution as f32;
                } else {
                    // PORT_DUMMY — arena path avoids lock
                    let dummy = if let Some(ref sync) = self.arena_sync {
                        if let Some(apid) = snap.port_ref_opt(pid).and_then(|p| sync.port_id(p)) {
                            sync.arena().port_properties(apid)
                                .get_property(InternalProperties::PORT_DUMMY).and_then(|value| value.upgrade())
                        } else {
                            snap.port_ref_opt(pid).and_then(|port| {
                                let pg = port.lock();
                                pg.get_property(InternalProperties::PORT_DUMMY).and_then(|value| value.upgrade())
                            })
                        }
                    } else {
                        snap.port_ref_opt(pid).and_then(|port| {
                            let pg = port.lock();
                            pg.get_property(InternalProperties::PORT_DUMMY).and_then(|value| value.upgrade())
                        })
                    };
                    let Some(dummy) = dummy else { continue; };
                    let port_ref = snap.port_ref_opt(pid).unwrap();
                    let contribution = self.deal_with_north_south_ports(absurdly_large_float as f64, port_ref, &dummy);
                    sum += contribution as f32;
                    if timing { eprintln!("crossmin: north_south contribution port_id={} sum={}", pid_usize, sum); }
                }
            } else if snap.port_has_in_layer_edge(pid) {
                for &tgt_pid in snap.port_successors(pid) {
                    if snap.port_owner_layer(tgt_pid) == node_layer {
                        self.in_layer_port_ids.push(pid);
                        continue 'port_iteration;
                    } else {
                        sum += self.port_ranks.get(tgt_pid as usize).copied().unwrap_or(0.0) as f32;
                    }
                }
                for &src_pid in snap.port_predecessors(pid) {
                    if snap.port_owner_layer(src_pid) == node_layer {
                        self.in_layer_port_ids.push(pid);
                        continue 'port_iteration;
                    } else {
                        sum -= self.port_ranks.get(src_pid as usize).copied().unwrap_or(0.0) as f32;
                    }
                }
            } else {
                let enc = snap.port_single_non_in_layer_edge(pid);
                if enc != -1 {
                    let value = if enc >= 0 {
                        (self.port_ranks[enc as usize] as f32) as f64
                    } else {
                        (-(self.port_ranks[(-enc - 2) as usize] as f32)) as f64
                    };
                    self.port_barycenter[pid_usize] = value;
                    self.min_barycenter = self.min_barycenter.min(value);
                    self.max_barycenter = self.max_barycenter.max(value);
                    continue 'port_iteration;
                }
                let succs = snap.port_successors(pid);
                let preds = snap.port_predecessors(pid);
                for &tgt_pid in succs {
                    sum += self.port_ranks.get(tgt_pid as usize).copied().unwrap_or(0.0) as f32;
                }
                for &src_pid in preds {
                    sum -= self.port_ranks.get(src_pid as usize).copied().unwrap_or(0.0) as f32;
                }
            }

            let degree = snap.port_predecessors(pid).len() as i32 + snap.port_successors(pid).len() as i32;
            if degree > 0 {
                let value = (sum / degree as f32) as f64;
                self.port_barycenter[pid_usize] = value;
                self.min_barycenter = self.min_barycenter.min(value);
                self.max_barycenter = self.max_barycenter.max(value);
            } else if north_south_port {
                self.port_barycenter[pid_usize] = sum as f64;
            }
        }

        if timing {
            eprintln!("crossmin: in_layer_ports collected node={} count={}", node_id, self.in_layer_port_ids.len());
        }
        if !self.in_layer_port_ids.is_empty() {
            self.calculate_in_layer_ports_snap(snap, node, node_id, layer_index, layer_size);
        }
    }

    /// CSR-based in-layer ports barycenter — zero Vec clone, zero connected_ports() locks.
    fn calculate_in_layer_ports_snap(
        &mut self,
        snap: &CrossMinSnapshot,
        node: &LNodeRef,
        node_id: i32,
        layer_index: usize,
        layer_size: usize,
    ) {
        let node_id_usize = if node_id < 0 { 0 } else { node_id as usize };
        let node_index_in_layer: i32 = self
            .node_positions
            .get(layer_index)
            .and_then(|positions| positions.get(node_id_usize))
            .copied()
            .unwrap_or(node_id_usize) as i32
            + 1;
        let layer_size: i32 = layer_size as i32 + 1;
        let node_flat = snap.node_flat_index(node);
        let node_layer = snap.node_layer_of(node_flat);

        // Iterate in_layer_port_ids directly (no clone!)
        let port_ids = std::mem::take(&mut self.in_layer_port_ids);
        for &pid in &port_ids {
            let mut sum: i32 = 0;
            let mut in_layer_connections: i32 = 0;

            // connected_ports = predecessors + successors (CSR, zero locks)
            for &connected_pid in snap.port_predecessors(pid) {
                if snap.port_owner_layer(connected_pid) == node_layer {
                    if snap.port_owner_flat(connected_pid) == node_flat {
                        sum += node_index_in_layer;
                    } else {
                        let connected_flat = snap.port_owner_flat(connected_pid);
                        let connected_nid = snap.node_graph_id_of(connected_flat) as usize;
                        sum += self.node_positions
                            .get(layer_index)
                            .and_then(|positions| positions.get(connected_nid))
                            .copied()
                            .unwrap_or(connected_nid) as i32
                            + 1;
                    }
                    in_layer_connections += 1;
                }
            }
            for &connected_pid in snap.port_successors(pid) {
                if snap.port_owner_layer(connected_pid) == node_layer {
                    if snap.port_owner_flat(connected_pid) == node_flat {
                        sum += node_index_in_layer;
                    } else {
                        let connected_flat = snap.port_owner_flat(connected_pid);
                        let connected_nid = snap.node_graph_id_of(connected_flat) as usize;
                        sum += self.node_positions
                            .get(layer_index)
                            .and_then(|positions| positions.get(connected_nid))
                            .copied()
                            .unwrap_or(connected_nid) as i32
                            + 1;
                    }
                    in_layer_connections += 1;
                }
            }

            if in_layer_connections == 0 { continue; }

            let barycenter: f32 = sum as f32 / in_layer_connections as f32;
            let node_index_f: f32 = node_index_in_layer as f32;
            let layer_size_f: f32 = layer_size as f32;
            let pid_usize = pid as usize;
            let side = snap.port_side_of(pid);
            self.ensure_port_capacity(pid_usize);
            if side == PortSide::East {
                if barycenter < node_index_f {
                    self.port_barycenter[pid_usize] = (self.min_barycenter as f32 - barycenter) as f64;
                } else {
                    self.port_barycenter[pid_usize] = (self.max_barycenter as f32 + (layer_size_f - barycenter)) as f64;
                }
            } else if side == PortSide::West {
                if barycenter < node_index_f {
                    self.port_barycenter[pid_usize] = (self.max_barycenter as f32 + barycenter) as f64;
                } else {
                    self.port_barycenter[pid_usize] = (self.min_barycenter as f32 - (layer_size_f - barycenter)) as f64;
                }
            }
        }
        self.in_layer_port_ids = port_ids;
    }

    fn distribute_ports_for_iter(
        &mut self,
        node: &LNodeRef,
        ports: &[LPortRef],
        node_id: i32,
        layer_index: usize,
        layer_size: usize,
    ) {
        let timing = ElkTrace::global().crossmin_timing;
        if timing {
            eprintln!(
                "crossmin: distribute_ports_for_iter node={} layer={} ports={}",
                node_id,
                layer_index,
                ports.len()
            );
        }
        self.in_layer_ports.clear();
        self.iterate_ports_and_collect_in_layer_ports(node, ports);
        if timing {
            eprintln!(
                "crossmin: in_layer_ports collected node={} count={}",
                node_id,
                self.in_layer_ports.len()
            );
        }
        if !self.in_layer_ports.is_empty() {
            self.calculate_in_layer_ports_barycenter_values(node, node_id, layer_index, layer_size);
        }
    }

    fn iterate_ports_and_collect_in_layer_ports(&mut self, node: &LNodeRef, ports: &[LPortRef]) {
        self.min_barycenter = 0.0;
        self.max_barycenter = 0.0;
        // Java: final float absurdlyLargeFloat = 2 * layer.getNodes().size() + 1;
        let absurdly_large_float: f32 = (2 * self.layer_size(node) + 1) as f32;
        let timing = ElkTrace::global().crossmin_timing;

        if self.snapshot.is_some() {
            let snap = self.snapshot.take().unwrap();
            let node_layer = snap.node_layer_index(node);
            self.iterate_ports_snap(&snap, node_layer, absurdly_large_float, timing, node, ports);
            self.snapshot = Some(snap);
        } else {
            self.iterate_ports_lock(absurdly_large_float, timing, node, ports);
        }
    }

    fn iterate_ports_snap(
        &mut self,
        snap: &CrossMinSnapshot,
        node_layer: u32,
        absurdly_large_float: f32,
        timing: bool,
        _node: &LNodeRef,
        ports: &[LPortRef],
    ) {
        'port_iteration: for port in ports {
            let pid = snap.port_id(port);
            let pid_usize = pid as usize;
            if timing {
                eprintln!("crossmin: iterate_ports port_id={}", pid_usize);
            }
            let side = snap.port_side_of(pid);
            if timing {
                eprintln!("crossmin: port_id={} side={:?}", pid_usize, side);
            }
            let north_south_port = matches!(side, PortSide::North | PortSide::South);
            let mut sum: f32 = 0.0;

            if north_south_port {
                let dummy = {
                    let port_guard = port.lock();
                    port_guard.get_property(InternalProperties::PORT_DUMMY).and_then(|value| value.upgrade())
                };
                let Some(dummy) = dummy else {
                    continue;
                };
                let contribution =
                    self.deal_with_north_south_ports(absurdly_large_float as f64, port, &dummy);
                sum += contribution as f32;
                if timing {
                    eprintln!(
                        "crossmin: north_south contribution port_id={} sum={}",
                        pid_usize, sum
                    );
                }
            } else {
                // Outgoing edges: successors in CSR
                for &tgt_pid in snap.port_successors(pid) {
                    if snap.port_owner_layer(tgt_pid) == node_layer {
                        self.in_layer_ports.push(port.clone());
                        continue 'port_iteration;
                    } else {
                        sum += self
                            .port_ranks
                            .get(tgt_pid as usize)
                            .copied()
                            .unwrap_or(0.0) as f32;
                    }
                }
                // Incoming edges: predecessors in CSR
                for &src_pid in snap.port_predecessors(pid) {
                    if snap.port_owner_layer(src_pid) == node_layer {
                        self.in_layer_ports.push(port.clone());
                        continue 'port_iteration;
                    } else {
                        sum -= self
                            .port_ranks
                            .get(src_pid as usize)
                            .copied()
                            .unwrap_or(0.0) as f32;
                    }
                }
            }

            let degree =
                snap.port_predecessors(pid).len() as i32 + snap.port_successors(pid).len() as i32;
            self.ensure_port_capacity(pid_usize);
            if degree > 0 {
                let value = (sum / degree as f32) as f64;
                self.port_barycenter[pid_usize] = value;
                self.min_barycenter = self.min_barycenter.min(value);
                self.max_barycenter = self.max_barycenter.max(value);
            } else if north_south_port {
                self.port_barycenter[pid_usize] = sum as f64;
            }
        }
    }

    fn iterate_ports_lock(
        &mut self,
        absurdly_large_float: f32,
        timing: bool,
        node: &LNodeRef,
        ports: &[LPortRef],
    ) {
        'port_iteration: for port in ports {
            let pid = port_id(port);
            if timing {
                eprintln!("crossmin: iterate_ports port_id={}", pid);
            }
            let side = port
                .lock().side();
            if timing {
                eprintln!("crossmin: port_id={} side={:?}", pid, side);
            }
            let north_south_port = matches!(side, PortSide::North | PortSide::South);
            let mut sum: f32 = 0.0;

            if north_south_port {
                let dummy = {
                    let port_guard = port.lock();
                    port_guard.get_property(InternalProperties::PORT_DUMMY).and_then(|value| value.upgrade())
                };
                let Some(dummy) = dummy else {
                    continue;
                };
                let contribution =
                    self.deal_with_north_south_ports(absurdly_large_float as f64, port, &dummy);
                sum += contribution as f32;
                if timing {
                    eprintln!(
                        "crossmin: north_south contribution port_id={} sum={}",
                        pid, sum
                    );
                }
            } else {
                let outgoing_edges = connected_outgoing_edges(port);
                for edge in outgoing_edges {
                    let connected_port =
                        edge.lock().target();
                    let Some(connected_port) = connected_port else {
                        continue;
                    };
                    if port_same_layer(&connected_port, node) {
                        self.in_layer_ports.push(port.clone());
                        continue 'port_iteration;
                    } else {
                        let pid = port_id(&connected_port);
                        sum += self.port_ranks.get(pid).copied().unwrap_or(0.0) as f32;
                    }
                }
                let incoming_edges = connected_incoming_edges(port);
                for edge in incoming_edges {
                    let connected_port =
                        edge.lock().source();
                    let Some(connected_port) = connected_port else {
                        continue;
                    };
                    let same_layer = port_same_layer(&connected_port, node);
                    if same_layer {
                        self.in_layer_ports.push(port.clone());
                        continue 'port_iteration;
                    } else {
                        let pid = port_id(&connected_port);
                        sum -= self.port_ranks.get(pid).copied().unwrap_or(0.0) as f32;
                    }
                }
            }

            let degree: i32 = {
                let port_guard = port.lock();
                port_guard.degree() as i32
            };
            let pid = port_id(port);
            self.ensure_port_capacity(pid);
            if degree > 0 {
                let value = (sum / degree as f32) as f64;
                self.port_barycenter[pid] = value;
                self.min_barycenter = self.min_barycenter.min(value);
                self.max_barycenter = self.max_barycenter.max(value);
            } else if north_south_port {
                self.port_barycenter[pid] = sum as f64;
            }
        }
    }

    fn calculate_in_layer_ports_barycenter_values(
        &mut self,
        node: &LNodeRef,
        node_id: i32,
        layer_index: usize,
        layer_size: usize,
    ) {
        // Java uses int for nodeIndexInLayer and layerSize
        let node_id_usize = if node_id < 0 { 0 } else { node_id as usize };
        let node_index_in_layer: i32 = self
            .node_positions
            .get(layer_index)
            .and_then(|positions| positions.get(node_id_usize))
            .copied()
            .unwrap_or(node_id_usize) as i32
            + 1;
        let layer_size: i32 = layer_size as i32 + 1;
        let in_layer_ports = self.in_layer_ports.clone();
        for port in &in_layer_ports {
            // Java uses int sum and int inLayerConnections
            let mut sum: i32 = 0;
            let mut in_layer_connections: i32 = 0;

            let connected = connected_ports(port);
            for connected_port in connected {
                if port_same_layer(&connected_port, node) {
                    if port_owner_is(&connected_port, node) {
                        sum += node_index_in_layer;
                    } else {
                        sum += self.position_of_node_port_owner_in_layer(
                            &connected_port,
                            layer_index,
                        ) as i32
                            + 1;
                    }
                    in_layer_connections += 1;
                }
            }

            if in_layer_connections == 0 {
                continue;
            }
            // Java: float barycenter = (float) sum / inLayerConnections;
            let barycenter: f32 = sum as f32 / in_layer_connections as f32;
            let node_index_f: f32 = node_index_in_layer as f32;
            let layer_size_f: f32 = layer_size as f32;
            let pid = self.snap_port_id(port);
            let side = if let Some(ref snap) = self.snapshot {
                snap.port_side_of(pid as u32)
            } else {
                port.lock().side()
            };
            self.ensure_port_capacity(pid);
            // Java stores directly into float[] portBarycenter, so all arithmetic is float
            if side == PortSide::East {
                if barycenter < node_index_f {
                    self.port_barycenter[pid] =
                        (self.min_barycenter as f32 - barycenter) as f64;
                } else {
                    self.port_barycenter[pid] =
                        (self.max_barycenter as f32 + (layer_size_f - barycenter)) as f64;
                }
            } else if side == PortSide::West {
                if barycenter < node_index_f {
                    self.port_barycenter[pid] =
                        (self.max_barycenter as f32 + barycenter) as f64;
                } else {
                    self.port_barycenter[pid] =
                        (self.min_barycenter as f32 - (layer_size_f - barycenter)) as f64;
                }
            }
        }
    }

    fn deal_with_north_south_ports(
        &self,
        absurdly_large_float: f64,
        port: &LPortRef,
        port_dummy: &LNodeRef,
    ) -> f64 {
        let timing = ElkTrace::global().crossmin_timing;
        let mut input = false;
        let mut output = false;

        if let Some(ref snap) = self.snapshot {
            // Snapshot path: use CSR for port iteration, connectivity; one lock for ORIGIN check
            let dummy_flat = snap.node_flat_index(port_dummy);
            let dummy_port_ids = snap.node_ports(dummy_flat);
            if timing {
                eprintln!(
                    "crossmin: deal_with_north_south_ports dummy_ports={} for port_id={}",
                    dummy_port_ids.len(),
                    snap.port_id(port)
                );
            }
            for &dpid in dummy_port_ids {
                // ORIGIN — arena path avoids lock
                let origin_matches = snap
                    .port_ref_opt(dpid)
                    .and_then(|dp| {
                        if let Some(ref sync) = self.arena_sync {
                            if let Some(apid) = sync.port_id(dp) {
                                return sync.arena().port_properties(apid)
                                    .get_property(InternalProperties::ORIGIN);
                            }
                        }
                        let pg = dp.lock();
                        pg.get_property(InternalProperties::ORIGIN)
                    })
                    .and_then(|origin| match origin {
                        crate::org::eclipse::elk::alg::layered::options::Origin::LPort(
                            port_ref,
                        ) => Some(port_ref),
                        _ => None,
                    })
                    .map(|origin| Arc::ptr_eq(&origin, port))
                    .unwrap_or(false);
                if timing {
                    eprintln!(
                        "crossmin: dummy_port origin_matches={} dummy_port_id={}",
                        origin_matches, dpid
                    );
                }
                if !origin_matches {
                    continue;
                }
                // Use snapshot CSR for connectivity (no locks)
                let has_outgoing = !snap.port_successors(dpid).is_empty();
                if timing {
                    eprintln!(
                        "crossmin: dummy_port outgoing done port_id={} has_outgoing={}",
                        dpid, has_outgoing
                    );
                }
                if has_outgoing {
                    output = true;
                } else {
                    let has_incoming = !snap.port_predecessors(dpid).is_empty();
                    if timing {
                        eprintln!(
                            "crossmin: dummy_port incoming done port_id={} has_incoming={}",
                            dpid, has_incoming
                        );
                    }
                    if has_incoming {
                        input = true;
                    }
                }
            }
        } else {
            let dummy_ports = port_dummy
                .lock().ports().clone();
            if timing {
                eprintln!(
                    "crossmin: deal_with_north_south_ports dummy_ports={} for port_id={}",
                    dummy_ports.len(),
                    port_id(port)
                );
            }
            for dummy_port in dummy_ports {
                let origin_matches = {
                    let port_guard = dummy_port.lock();
                    port_guard.get_property(InternalProperties::ORIGIN)
                }
                    .and_then(|origin| match origin {
                        crate::org::eclipse::elk::alg::layered::options::Origin::LPort(
                            port_ref,
                        ) => Some(port_ref),
                        _ => None,
                    })
                    .map(|origin| Arc::ptr_eq(&origin, port))
                    .unwrap_or(false);
                if !origin_matches {
                    continue;
                }
                let has_outgoing = {
                    let port_guard = dummy_port.lock();
                    !port_guard.outgoing_edges().is_empty()
                };
                if has_outgoing {
                    output = true;
                } else {
                    let has_incoming = {
                        let port_guard = dummy_port.lock();
                        !port_guard.incoming_edges().is_empty()
                    };
                    if has_incoming {
                        input = true;
                    }
                }
            }
        }

        let side = if let Some(ref snap) = self.snapshot {
            snap.port_side_of(snap.port_id(port))
        } else {
            port.lock().side()
        };
        if timing {
            eprintln!(
                "crossmin: deal_with_north_south_ports lock port side done port_id={} side={:?}",
                port_id(port),
                side
            );
        }
        let result = if input && input ^ output {
            if side == PortSide::North {
                if timing {
                    eprintln!(
                        "crossmin: deal_with_north_south_ports position_of start (input-only) port_id={}",
                        port_id(port)
                    );
                }
                let pos = self.position_of(port_dummy);
                if timing {
                    eprintln!(
                        "crossmin: deal_with_north_south_ports position_of (input-only) port_id={} pos={}",
                        port_id(port),
                        pos
                    );
                }
                -(pos as f64)
            } else {
                if timing {
                    eprintln!(
                        "crossmin: deal_with_north_south_ports position_of start (input-only) port_id={}",
                        port_id(port)
                    );
                }
                let pos = self.position_of(port_dummy);
                if timing {
                    eprintln!(
                        "crossmin: deal_with_north_south_ports position_of (input-only) port_id={} pos={}",
                        port_id(port),
                        pos
                    );
                }
                absurdly_large_float - pos as f64
            }
        } else if output && input ^ output {
            if timing {
                eprintln!(
                    "crossmin: deal_with_north_south_ports position_of start (output-only) port_id={}",
                    port_id(port)
                );
            }
            let pos = self.position_of(port_dummy);
            if timing {
                eprintln!(
                    "crossmin: deal_with_north_south_ports position_of (output-only) port_id={} pos={}",
                    port_id(port),
                    pos
                );
            }
            pos as f64 + 1.0
        } else if input && output {
            if side == PortSide::North {
                0.0
            } else {
                absurdly_large_float / 2.0
            }
        } else {
            0.0
        };
        if timing {
            eprintln!(
                "crossmin: deal_with_north_south_ports done port_id={} side={:?} input={} output={} result={}",
                port_id(port),
                side,
                input,
                output,
                result
            );
        }
        result
    }

    fn position_of(&self, node: &LNodeRef) -> usize {
        let layer_index = if let Some(ref snap) = self.snapshot {
            snap.node_layer_index(node) as usize
        } else {
            layer_index(node).unwrap_or(0)
        };
        let node_index = self.snap_node_id(node);
        self.node_positions
            .get(layer_index)
            .and_then(|positions| positions.get(node_index))
            .copied()
            .unwrap_or(node_index)
    }

    fn position_of_node_port_owner_in_layer(&self, port: &LPortRef, layer_index: usize) -> usize {
        if let Some(ref snap) = self.snapshot {
            let pid = snap.port_id(port);
            let flat_node = snap.port_owner_flat(pid);
            let node_index = snap.node_graph_id_of(flat_node) as usize;
            self.node_positions
                .get(layer_index)
                .and_then(|positions| positions.get(node_index))
                .copied()
                .unwrap_or(node_index)
        } else {
            port.lock().node()
                .map(|node| {
                    let node_index = node_id(&node);
                    self.node_positions
                        .get(layer_index)
                        .and_then(|positions| positions.get(node_index))
                        .copied()
                        .unwrap_or(node_index)
                })
                .unwrap_or_default()
        }
    }

    fn update_node_positions(&mut self, node_order: &[Vec<LNodeRef>], current_index: usize) {
        let snap_ref = self.snapshot.as_ref();
        if let Some(layer_positions) = self.node_positions.get_mut(current_index) {
            for (index, node) in node_order[current_index].iter().enumerate() {
                let nid = if let Some(snap) = snap_ref {
                    snap.node_id(node) as usize
                } else {
                    node_id(node)
                };
                if nid >= layer_positions.len() {
                    layer_positions.resize(nid + 1, 0);
                }
                layer_positions[nid] = index;
            }
        }
    }

    fn has_nested_graph(&self, node: &LNodeRef) -> bool {
        if let Some(ref snap) = self.snapshot {
            return snap.node_has_nested_graph(snap.node_flat_index(node));
        }
        node.lock().nested_graph().is_some()
    }

    fn is_not_first_layer(&self, length: usize, current_index: usize, is_forward: bool) -> bool {
        if is_forward {
            current_index != 0
        } else {
            current_index + 1 < length
        }
    }

    fn port_type_for(&self, is_forward: bool) -> PortType {
        if is_forward {
            PortType::Output
        } else {
            PortType::Input
        }
    }

    fn sort_ports(&mut self, node: &LNodeRef) {
        if self.snapshot.is_some() {
            let snap = self.snapshot.take().unwrap();
            let flat = snap.node_flat_index(node);
            self.sort_ports_flat(&snap, node, flat);
            self.snapshot = Some(snap);
            return;
        }
        // Lock-based fallback — pre-extract sort keys: O(n) locks instead of O(n log n)
        let ports = node
            .lock().ports().clone();
        let mut keyed: Vec<(PortSide, f64, usize, LPortRef)> = ports
            .into_iter()
            .enumerate()
            .map(|(idx, port)| {
                let (side, pid) = {
                    let mut pg = port.lock();
                    (pg.side(), pg.shape().graph_element().id as usize)
                };
                let bary = self.port_barycenter.get(pid).copied().unwrap_or(0.0);
                (side, bary, idx, port)
            })
            .collect();
        keyed.sort_by(|(side1, bary1, idx1, _), (side2, bary2, idx2, _)| {
            let ord = if side1 != side2 {
                side1.cmp(side2)
            } else if *bary1 == 0.0 && *bary2 == 0.0 {
                Ordering::Equal
            } else if *bary1 == 0.0 {
                Ordering::Less
            } else if *bary2 == 0.0 {
                Ordering::Greater
            } else {
                bary1.partial_cmp(bary2).unwrap_or(Ordering::Equal)
            };
            if ord == Ordering::Equal { idx1.cmp(idx2) } else { ord }
        });
        let ports = keyed.into_iter().map(|(_, _, _, port)| port).collect();
        {
            let mut node_guard = node.lock();
            *node_guard.ports_mut() = ports;
            node_guard.cache_port_sides();
        }
    }

    /// CSR-based port sort — lock-free when `snap.deferred_port_sync()` is active,
    /// otherwise single node lock preserving live stable tie-breaking across sweeps.
    fn sort_ports_flat(&mut self, snap: &CrossMinSnapshot, node: &LNodeRef, flat: u32) {
        let port_barycenter = &self.port_barycenter;
        let cmp_ports = |a: u32, b: u32| -> Ordering {
            let side_a = snap.port_side_of(a);
            let side_b = snap.port_side_of(b);
            if side_a != side_b {
                return side_a.cmp(&side_b);
            }
            let bary_a = port_barycenter[a as usize];
            let bary_b = port_barycenter[b as usize];
            if bary_a == 0.0 && bary_b == 0.0 {
                Ordering::Equal
            } else if bary_a == 0.0 {
                Ordering::Less
            } else if bary_b == 0.0 {
                Ordering::Greater
            } else {
                bary_a.partial_cmp(&bary_b).unwrap_or(Ordering::Equal)
            }
        };

        if snap.deferred_port_sync() {
            let slots = snap.live_node_ports(flat);
            let len = slots.len();
            if len <= 1 {
                return;
            }
            if len <= 16 {
                if !snap.live_ports_side_dirty() && snap.node_has_only_ew_ports(flat) {
                    sort_live_ports_by_bary(snap.live_node_east_ports(flat), port_barycenter);
                    sort_live_ports_by_bary(snap.live_node_west_ports(flat), port_barycenter);
                } else {
                    sort_live_ports(slots, |a, b| cmp_ports(a, b) == Ordering::Greater);
                }
                return;
            }
            let mut port_ids = std::mem::take(&mut self.sort_port_ids_buf);
            port_ids.clear();
            for slot in slots {
                port_ids.push(slot.load(AtomicOrdering::Relaxed));
            }
            let already_sorted = port_ids
                .windows(2)
                .all(|w| cmp_ports(w[0], w[1]) != Ordering::Greater);
            if !already_sorted {
                port_ids.sort_by(|&a, &b| cmp_ports(a, b));
                snap.write_live_node_ports_unchecked(flat, &port_ids);
            }
            self.sort_port_ids_buf = port_ids;
            return;
        }

        let mut port_ids = std::mem::take(&mut self.sort_port_ids_buf);

        {
            let mut node_guard = node.lock();
            let current_ports = node_guard.ports();
            if current_ports.len() <= 1 {
                if !node_guard.are_port_sides_cached() {
                    node_guard.cache_port_sides();
                }
                self.sort_port_ids_buf = port_ids;
                return;
            }
            port_ids.clear();
            for p in current_ports {
                port_ids.push(snap.port_id(p));
            }
            let already_sorted = port_ids
                .windows(2)
                .all(|w| cmp_ports(w[0], w[1]) != Ordering::Greater);
            if !already_sorted {
                // Stable sort preserves current port order on equal (side, barycenter) ties.
                port_ids.sort_by(|&a, &b| cmp_ports(a, b));
                let ports_mut = node_guard.ports_mut();
                ports_mut.clear();
                for &pid in &port_ids {
                    if let Some(p) = snap.port_ref_opt(pid) {
                        ports_mut.push(p.clone());
                    }
                }
            }
            if !node_guard.are_port_sides_cached() || !snap.node_ports_sorted_by_side(flat) {
                node_guard.cache_port_sides();
            }
        }
        self.sort_port_ids_buf = port_ids;
    }

    fn layer_size(&self, node: &LNodeRef) -> usize {
        node.lock().layer()
            .map(|layer| {
                let layer_guard = layer.lock();
                layer_guard.nodes().len()
            })
            .unwrap_or(0)
    }

    fn ensure_port_capacity(&mut self, port_id: usize) {
        if port_id >= self.port_ranks.len() {
            self.port_ranks.resize(port_id + 1, 0.0);
            self.port_barycenter.resize(port_id + 1, 0.0);
        }
    }
}

impl ISweepPortDistributor for AbstractBarycenterPortDistributor {
    fn distribute_ports_while_sweeping(
        &mut self,
        node_order: &[Vec<LNodeRef>],
        current_index: usize,
        is_forward_sweep: bool,
    ) -> bool {
        self.distribute_in_order(node_order, None, current_index, is_forward_sweep)
    }
}

impl AbstractBarycenterPortDistributor {
    pub(crate) fn distribute_in_order(
        &mut self,
        node_order: &[Vec<LNodeRef>],
        indexed: Option<&[Vec<u32>]>,
        current_index: usize,
        is_forward_sweep: bool,
    ) -> bool {
        let timing = ElkTrace::global().crossmin_timing;
        let trace_ranks = ElkTrace::global().port_ranks;
        if !timing && !trace_ranks && self.snapshot.is_some() {
            let snap = self.snapshot.take().unwrap();
            let n_ports = snap.n_ports() as usize;
            if self.port_ranks.len() < n_ports {
                self.port_ranks.resize(n_ports, 0.0);
                self.port_barycenter.resize(n_ports, 0.0);
            }

            let free_layer = &node_order[current_index];
            let mut free_buf = std::mem::take(&mut self.free_flat_buf);
            let free_flat = snap.layer_indices(free_layer, indexed.map(|o| o[current_index].as_slice()), &mut free_buf);
            // Update node_positions[current_index] from flat IDs (0 extra hash lookups).
            if current_index >= self.node_positions.len() {
                self.node_positions.resize_with(current_index + 1, Vec::new);
            }
            let layer_pos = &mut self.node_positions[current_index];
            if layer_pos.len() < free_flat.len() {
                layer_pos.resize(free_flat.len(), 0);
            }
            for (pos, &flat) in free_flat.iter().enumerate() {
                let nid = snap.node_graph_id_of(flat) as usize;
                if nid >= layer_pos.len() {
                    layer_pos.resize(nid + 1, 0);
                }
                layer_pos[nid] = pos;
            }

            let side = if is_forward_sweep {
                PortSide::West
            } else {
                PortSide::East
            };
            let free_layer_size = free_layer.len();

            if self.is_not_first_layer(node_order.len(), current_index, is_forward_sweep) {
                let fixed_layer_index = if is_forward_sweep {
                    current_index - 1
                } else {
                    current_index + 1
                };
                let fixed_layer = &node_order[fixed_layer_index];
                let mut fixed_buf = std::mem::take(&mut self.fixed_flat_buf);
                let fixed_flat = snap.layer_indices(fixed_layer, indexed.map(|o| o[fixed_layer_index].as_slice()), &mut fixed_buf);

                let fixed_port_type = self.port_type_for(is_forward_sweep);
                self.calculate_port_ranks_flat_layer(
                    &snap,
                    fixed_layer,
                    fixed_flat,
                    fixed_port_type,
                );

                for (node, &flat) in free_layer.iter().zip(free_flat.iter()) {
                    self.distribute_ports_flat(
                        &snap,
                        node,
                        flat,
                        side,
                        current_index,
                        free_layer_size,
                    );
                }

                let free_port_type = self.port_type_for(!is_forward_sweep);
                self.calculate_port_ranks_flat_layer(
                    &snap,
                    free_layer,
                    free_flat,
                    free_port_type,
                );

                let fixed_layer_size = fixed_layer.len();
                let opp_side = side.opposed();
                for (node, &flat) in fixed_layer.iter().zip(fixed_flat.iter()) {
                    if !snap.node_has_nested_graph(flat) {
                        self.distribute_ports_flat(
                            &snap,
                            node,
                            flat,
                            opp_side,
                            fixed_layer_index,
                            fixed_layer_size,
                        );
                    }
                }
                self.fixed_flat_buf = fixed_buf;
            } else {
                for (node, &flat) in free_layer.iter().zip(free_flat.iter()) {
                    self.distribute_ports_flat(
                        &snap,
                        node,
                        flat,
                        side,
                        current_index,
                        free_layer_size,
                    );
                }
            }

            self.free_flat_buf = free_buf;
            self.snapshot = Some(snap);
            return false;
        }

        self.update_node_positions(node_order, current_index);
        let free_layer = &node_order[current_index];
        let side = if is_forward_sweep {
            PortSide::West
        } else {
            PortSide::East
        };

        if self.is_not_first_layer(node_order.len(), current_index, is_forward_sweep) {
            let fixed_layer_index = if is_forward_sweep {
                current_index - 1
            } else {
                current_index + 1
            };
            let fixed_layer = &node_order[fixed_layer_index];
            let start = if timing {
                Some(std::time::Instant::now())
            } else {
                None
            };
            self.calculate_port_ranks(fixed_layer, self.port_type_for(is_forward_sweep));
            if let Some(start) = start {
                eprintln!(
                    "crossmin: port_ranks fixed_layer={} done in {} ms",
                    fixed_layer_index,
                    start.elapsed().as_millis()
                );
            }
            let free_layer_size = free_layer.len();
            for node in free_layer {
                let start = if timing {
                    Some(std::time::Instant::now())
                } else {
                    None
                };
                self.distribute_ports(node, side, current_index, free_layer_size);
                if let Some(start) = start {
                    let node_id = {
                        let mut node_guard = node.lock();
                        node_guard.shape().graph_element().id
                    };
                    eprintln!(
                        "crossmin: distribute_ports node={} layer={} done in {} ms",
                        node_id,
                        current_index,
                        start.elapsed().as_millis()
                    );
                }
            }

            let start = if timing {
                Some(std::time::Instant::now())
            } else {
                None
            };
            self.calculate_port_ranks(free_layer, self.port_type_for(!is_forward_sweep));
            if let Some(start) = start {
                eprintln!(
                    "crossmin: port_ranks free_layer={} done in {} ms",
                    current_index,
                    start.elapsed().as_millis()
                );
            }
            let fixed_layer_size = fixed_layer.len();
            for node in fixed_layer {
                if !self.has_nested_graph(node) {
                    let start = if timing {
                        Some(std::time::Instant::now())
                    } else {
                        None
                    };
                    self.distribute_ports(
                        node,
                        side.opposed(),
                        fixed_layer_index,
                        fixed_layer_size,
                    );
                    if let Some(start) = start {
                        let node_id = {
                            let mut node_guard = node.lock();
                            node_guard.shape().graph_element().id
                        };
                        eprintln!(
                            "crossmin: distribute_ports node={} layer={} done in {} ms",
                            node_id,
                            fixed_layer_index,
                            start.elapsed().as_millis()
                        );
                    }
                }
            }
        } else {
            let free_layer_size = free_layer.len();
            for node in free_layer {
                let start = if timing {
                    Some(std::time::Instant::now())
                } else {
                    None
                };
                self.distribute_ports(node, side, current_index, free_layer_size);
                if let Some(start) = start {
                    let node_id = {
                        let mut node_guard = node.lock();
                        node_guard.shape().graph_element().id
                    };
                    eprintln!(
                        "crossmin: distribute_ports node={} layer={} done in {} ms",
                        node_id,
                        current_index,
                        start.elapsed().as_millis()
                    );
                }
            }
        }

        false
    }
}

impl AbstractBarycenterPortDistributor {
    pub(crate) fn calculate_indexed_ranks(&mut self, layer: &[LNodeRef], indices: &[u32], port_type: PortType) {
        let snapshot = self.snapshot.take().expect("indexed sweep requires a snapshot");
        self.calculate_port_ranks_flat_layer(&snapshot, layer, indices, port_type);
        self.snapshot = Some(snapshot);
    }

    pub fn calculate_port_ranks(&mut self, layer: &[LNodeRef], port_type: PortType) {
        let mut consumed_rank = 0.0;
        for node in layer {
            consumed_rank += self.calculate_port_ranks_for_node(node, consumed_rank, port_type);
        }
        if ElkTrace::global().port_ranks {
            self.trace_port_ranks(layer);
        }
    }

    fn trace_port_ranks(&self, layer: &[LNodeRef]) {
        for node in layer {
            let mut node_guard = node.lock();
            let nid = node_guard.shape().graph_element().id;
            let layer_idx = node_guard
                .layer()
                .map(|l| {
                    let mut lg = l.lock();
                    lg.graph_element().id
                })
                .unwrap_or(-1);
            let ports = node_guard.ports().clone();
            drop(node_guard);
            for port in &ports {
                {
                    let mut port_guard = port.lock();
                    let pid = port_guard.shape().graph_element().id as usize;
                    let rank = self.port_ranks.get(pid).copied().unwrap_or(0.0);
                    eprintln!(
                        "[PORT_RANK]\t0\t{}\t{}\t{}\t{}",
                        layer_idx, nid, pid, rank
                    );
                }
            }
        }
    }
}

impl IInitializable for AbstractBarycenterPortDistributor {
    fn init_at_layer_level(&mut self, layer_index: usize, node_order: &[Vec<LNodeRef>]) {
        if layer_index >= self.node_positions.len() {
            self.node_positions.resize_with(layer_index + 1, Vec::new);
        }
        self.node_positions[layer_index] = vec![0; node_order[layer_index].len()];
    }

    fn init_at_node_level(
        &mut self,
        layer_index: usize,
        node_index: usize,
        node_order: &[Vec<LNodeRef>],
    ) {
        let node = &node_order[layer_index][node_index];
        set_node_id(node, node_index);
        if let Some(layer_positions) = self.node_positions.get_mut(layer_index) {
            if node_index >= layer_positions.len() {
                layer_positions.resize(node_index + 1, 0);
            }
            layer_positions[node_index] = node_index;
        }
    }

    fn init_at_port_level(
        &mut self,
        layer_index: usize,
        node_index: usize,
        port_index: usize,
        node_order: &[Vec<LNodeRef>],
    ) {
        let port = {
            let node_guard = node_order[layer_index][node_index].lock();
            node_guard.ports().get(port_index).cloned()
        };
        if let Some(port) = port {
            set_port_id(&port, self.n_ports);
            self.n_ports += 1;
        }
    }

    fn init_after_traversal(&mut self) {
        self.port_ranks = vec![0.0; self.n_ports];
        self.port_barycenter = vec![0.0; self.n_ports];
    }
}

#[inline]
fn sort_live_ports_by_bary(slots: &[AtomicU32], port_barycenter: &[f64]) {
    let len = slots.len();
    if len <= 1 {
        return;
    }
    if len == 2 {
        let p0 = slots[0].load(AtomicOrdering::Relaxed);
        let p1 = slots[1].load(AtomicOrdering::Relaxed);
        let b0 = port_barycenter[p0 as usize];
        let b1 = port_barycenter[p1 as usize];
        if b0 != 0.0 && (b1 == 0.0 || b0 > b1) {
            slots[0].store(p1, AtomicOrdering::Relaxed);
            slots[1].store(p0, AtomicOrdering::Relaxed);
        }
        return;
    }
    let mut prev_b = port_barycenter[slots[0].load(AtomicOrdering::Relaxed) as usize];
    let mut unsorted = false;
    for slot in &slots[1..len] {
        let b = port_barycenter[slot.load(AtomicOrdering::Relaxed) as usize];
        if prev_b != 0.0 && (b == 0.0 || prev_b > b) {
            unsorted = true;
            break;
        }
        prev_b = b;
    }
    if !unsorted {
        return;
    }
    sort_live_ports_by_bary_unsorted(slots, port_barycenter);
}

#[inline]
fn sort_live_ports_by_bary_unsorted(slots: &[AtomicU32], port_barycenter: &[f64]) {
    let len = slots.len();
    let mut buf = [(0u32, 0.0f64); 16];
    for (dst, slot) in buf[..len].iter_mut().zip(slots.iter()) {
        let p = slot.load(AtomicOrdering::Relaxed);
        *dst = (p, port_barycenter[p as usize]);
    }
    for i in 1..len {
        let entry = buf[i];
        let b = entry.1;
        let mut pos = i;
        while pos > 0 {
            let prev = buf[pos - 1];
            if !(prev.1 != 0.0 && (b == 0.0 || prev.1 > b)) {
                break;
            }
            buf[pos] = prev;
            pos -= 1;
        }
        if pos != i {
            buf[pos] = entry;
        }
    }
    for (slot, &(pid, _)) in slots.iter().zip(buf[..len].iter()) {
        slot.store(pid, AtomicOrdering::Relaxed);
    }
}

fn sort_live_ports(slots: &[AtomicU32], greater: impl Fn(u32, u32) -> bool) {
    for i in 1..slots.len() {
        let port = slots[i].load(AtomicOrdering::Relaxed);
        let mut pos = i;
        while pos > 0 {
            let prev = slots[pos - 1].load(AtomicOrdering::Relaxed);
            if !greater(prev, port) {
                break;
            }
            slots[pos].store(prev, AtomicOrdering::Relaxed);
            pos -= 1;
        }
        if pos != i {
            slots[pos].store(port, AtomicOrdering::Relaxed);
        }
    }
}

fn set_port_id(port: &LPortRef, value: usize) {
    {
        let mut port_guard = port.lock();
        port_guard.shape().graph_element().id = value as i32;
    }
}

fn set_node_id(node: &LNodeRef, value: usize) {
    {
        let mut node_guard = node.lock();
        node_guard.shape().graph_element().id = value as i32;
    }
}

fn node_id(node: &LNodeRef) -> usize {
    let mut node_guard = node.lock();
    node_guard.shape().graph_element().id as usize
}

fn port_id(port: &LPortRef) -> usize {
    let mut port_guard = port.lock();
    port_guard.shape().graph_element().id as usize
}

fn layer_index(node: &LNodeRef) -> Option<usize> {
    node.lock().layer()
        .map(|layer| {
            let mut layer_guard = layer.lock();
            layer_guard.graph_element().id as usize
        })
}

fn port_same_layer(port: &LPortRef, node: &LNodeRef) -> bool {
    let port_node = port.lock().node();
    let Some(port_node) = port_node else {
        return false;
    };
    let port_layer = port_node
        .lock().layer();
    let node_layer = if Arc::ptr_eq(&port_node, node) {
        port_layer.clone()
    } else {
        node.lock().layer()
    };
    match (port_layer, node_layer) {
        (Some(port_layer), Some(node_layer)) => Arc::ptr_eq(&port_layer, &node_layer),
        _ => false,
    }
}

fn connected_outgoing_edges(
    port: &LPortRef,
) -> Vec<crate::org::eclipse::elk::alg::layered::graph::LEdgeRef> {
    port.lock().outgoing_edges().clone()
}

fn connected_incoming_edges(
    port: &LPortRef,
) -> Vec<crate::org::eclipse::elk::alg::layered::graph::LEdgeRef> {
    port.lock().incoming_edges().clone()
}

fn connected_ports(port: &LPortRef) -> Vec<LPortRef> {
    port.lock().connected_ports()
}

fn port_owner_is(port: &LPortRef, node: &LNodeRef) -> bool {
    port.lock().node()
        .map(|owner| Arc::ptr_eq(&owner, node))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::org::eclipse::elk::alg::layered::graph::{LEdge, LGraph, LNode, LPort, Layer};
    use crate::org::eclipse::elk::alg::layered::p3order::counting::init_initializables;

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

    #[test]
    fn sort_live_ports_restores_side_order_after_public_write() {
        crate::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout();
        let graph = LGraph::new();
        let layer = Layer::new(&graph);
        let node = add_node(&graph, &layer);
        for (id, side) in [PortSide::East, PortSide::East, PortSide::West, PortSide::West]
            .into_iter()
            .enumerate()
        {
            set_port_id(&add_port(&node, side), id);
        }

        let mut snapshot = CrossMinSnapshot::build(&[vec![node.clone()]], 4);
        snapshot.enable_deferred_port_sync();
        snapshot.write_live_node_ports(0, &[3, 1, 2, 0]);
        let mut distributor =
            AbstractBarycenterPortDistributor::new(1, PortRankStrategy::NodeRelative);
        distributor.port_barycenter = vec![1.0, 1.0, 2.0, -0.0];
        distributor.sort_ports_flat(&snapshot, &node, 0);

        let mut actual = Vec::new();
        snapshot.read_live_node_ports(0, &mut actual);
        assert_eq!(actual, [1, 0, 3, 2]);
    }

    #[test]
    fn distribute_ports_flat_handles_out_of_snapshot_neighbor_ports() {
        // External ports outside any snapshot: id = -1 (u32::MAX) and id = 999 (>= n_ports).
        let ext_graph = LGraph::new();
        let ext_layer = Layer::new(&ext_graph);
        let ext_node = add_node(&ext_graph, &ext_layer);
        let ext_neg = add_port(&ext_node, PortSide::East);
        ext_neg.lock().shape().graph_element().id = -1;
        let ext_oob = add_port(&ext_node, PortSide::East);
        ext_oob.lock().shape().graph_element().id = 999;

        // Part 1: Inline fast path (!node_has_ns_ports && !layer_side_has_in_layer_edges && sorted).
        {
            let graph = LGraph::new();
            let layer0 = Layer::new(&graph);
            let layer1 = Layer::new(&graph);
            {
                let mut g = graph.lock();
                g.layers_mut().push(layer0.clone());
                g.layers_mut().push(layer1.clone());
            }
            layer0.lock().graph_element().id = 0;
            layer1.lock().graph_element().id = 1;

            let l0_top = add_node(&graph, &layer0);
            let l0_bot = add_node(&graph, &layer0);
            let l0_top_e = add_port(&l0_top, PortSide::East);
            let l0_bot_e = add_port(&l0_bot, PortSide::East);

            let n_inline = add_node(&graph, &layer1);
            let n_inline_w0 = add_port(&n_inline, PortSide::West);
            let n_inline_w1 = add_port(&n_inline, PortSide::West);

            // Both outgoing and incoming out-of-snapshot neighbors on the inline fast path.
            connect(&l0_bot_e, &n_inline_w0);
            connect(&ext_neg, &n_inline_w0);
            connect(&n_inline_w0, &ext_oob);
            connect(&l0_top_e, &n_inline_w1);
            connect(&n_inline_w1, &ext_neg);

            let order = vec![vec![l0_top, l0_bot], vec![n_inline.clone()]];
            let mut baseline_dist =
                AbstractBarycenterPortDistributor::new(order.len(), PortRankStrategy::NodeRelative);
            {
                let mut inits: [&mut dyn IInitializable; 1] = [&mut baseline_dist];
                init_initializables(&mut inits, &order);
            }
            let n_ports = baseline_dist.n_ports;
            baseline_dist.distribute_ports_while_sweeping(&order, 1, true);
            let expected: Vec<i32> = n_inline
                .lock()
                .ports()
                .iter()
                .map(|p| p.lock().shape().graph_element().id)
                .collect();

            *n_inline.lock().ports_mut() = vec![n_inline_w0.clone(), n_inline_w1.clone()];
            let snap = Arc::new(CrossMinSnapshot::build(&order, n_ports));
            let inline_flat = snap.node_flat_index(&n_inline);
            assert!(!snap.node_has_ns_ports(inline_flat));
            assert!(!snap.layer_side_has_in_layer_edges(1, PortSide::West));
            assert!(snap.node_ports_sorted_by_side(inline_flat));

            let mut snap_dist =
                AbstractBarycenterPortDistributor::new(order.len(), PortRankStrategy::NodeRelative);
            {
                let mut inits: [&mut dyn IInitializable; 1] = [&mut snap_dist];
                init_initializables(&mut inits, &order);
            }
            snap_dist.snapshot = Some(snap);
            snap_dist.distribute_ports_while_sweeping(&order, 1, true);
            let actual: Vec<i32> = n_inline
                .lock()
                .ports()
                .iter()
                .map(|p| p.lock().shape().graph_element().id)
                .collect();
            assert_eq!(actual, expected);
        }

        // Part 2: General distribute_ports_for_iter_flat paths (both port_has_in_layer_edge
        // succ/pred loops and non-in-layer succ/pred loops).
        {
            let graph = LGraph::new();
            let layer0 = Layer::new(&graph);
            let layer1 = Layer::new(&graph);
            {
                let mut g = graph.lock();
                g.layers_mut().push(layer0.clone());
                g.layers_mut().push(layer1.clone());
            }
            layer0.lock().graph_element().id = 0;
            layer1.lock().graph_element().id = 1;

            let l0_top = add_node(&graph, &layer0);
            let l0_top_e = add_port(&l0_top, PortSide::East);

            let n_general = add_node(&graph, &layer1);
            let n_general_n = add_port(&n_general, PortSide::North);
            let n_general_w0 = add_port(&n_general, PortSide::West);
            let n_general_w1 = add_port(&n_general, PortSide::West);
            let n_general_w2 = add_port(&n_general, PortSide::West);

            let n_peer = add_node(&graph, &layer1);
            let n_peer_w0 = add_port(&n_peer, PortSide::West);
            let n_peer_w1 = add_port(&n_peer, PortSide::West);

            // w0: no in-layer edge, out-of-snapshot pred + succ -> non-in-layer general loop.
            connect(&ext_neg, &n_general_w0);
            connect(&n_general_w0, &ext_oob);
            connect(&l0_top_e, &n_general_w0);

            // w1: out-of-snapshot succ before in-layer succ -> port_has_in_layer_edge succ loop.
            connect(&n_general_w1, &ext_oob);
            connect(&n_general_w1, &n_peer_w0);

            // w2: out-of-snapshot pred before in-layer pred -> port_has_in_layer_edge pred loop.
            connect(&ext_neg, &n_general_w2);
            connect(&n_peer_w1, &n_general_w2);

            let order = vec![vec![l0_top], vec![n_general.clone(), n_peer]];
            let mut baseline_dist =
                AbstractBarycenterPortDistributor::new(order.len(), PortRankStrategy::NodeRelative);
            {
                let mut inits: [&mut dyn IInitializable; 1] = [&mut baseline_dist];
                init_initializables(&mut inits, &order);
            }
            let n_ports = baseline_dist.n_ports;
            baseline_dist.distribute_ports_while_sweeping(&order, 1, true);
            let expected: Vec<i32> = n_general
                .lock()
                .ports()
                .iter()
                .map(|p| p.lock().shape().graph_element().id)
                .collect();

            *n_general.lock().ports_mut() = vec![
                n_general_n.clone(),
                n_general_w0.clone(),
                n_general_w1.clone(),
                n_general_w2.clone(),
            ];
            let snap = Arc::new(CrossMinSnapshot::build(&order, n_ports));
            assert!(!snap.port_has_in_layer_edge(snap.port_id(&n_general_w0)));
            assert!(snap.port_has_in_layer_edge(snap.port_id(&n_general_w1)));
            assert!(snap.port_has_in_layer_edge(snap.port_id(&n_general_w2)));

            let mut snap_dist =
                AbstractBarycenterPortDistributor::new(order.len(), PortRankStrategy::NodeRelative);
            {
                let mut inits: [&mut dyn IInitializable; 1] = [&mut snap_dist];
                init_initializables(&mut inits, &order);
            }
            snap_dist.snapshot = Some(snap);
            snap_dist.distribute_ports_while_sweeping(&order, 1, true);
            let actual: Vec<i32> = n_general
                .lock()
                .ports()
                .iter()
                .map(|p| p.lock().shape().graph_element().id)
                .collect();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn fused_single_side_deferred_matches_non_deferred_and_respects_external_write() {
        let build = || {
            let graph = LGraph::new();
            let layer0 = Layer::new(&graph);
            let layer1 = Layer::new(&graph);
            {
                let mut g = graph.lock();
                g.layers_mut().push(layer0.clone());
                g.layers_mut().push(layer1.clone());
            }
            layer0.lock().graph_element().id = 0;
            layer1.lock().graph_element().id = 1;

            let l0_a = add_node(&graph, &layer0);
            let l0_b = add_node(&graph, &layer0);
            let l0_c = add_node(&graph, &layer0);
            let e_a = add_port(&l0_a, PortSide::East);
            let e_b = add_port(&l0_b, PortSide::East);
            let e_c = add_port(&l0_c, PortSide::East);

            let l1_n = add_node(&graph, &layer1);
            let l1_e0 = add_port(&l1_n, PortSide::East);
            let l1_e1 = add_port(&l1_n, PortSide::East);
            let l1_w0 = add_port(&l1_n, PortSide::West);
            let l1_w1 = add_port(&l1_n, PortSide::West);
            let l1_w2 = add_port(&l1_n, PortSide::West);

            // Reverse order connections so West ports must reorder [w2, w1, w0].
            connect(&e_c, &l1_w0);
            connect(&e_b, &l1_w1);
            connect(&e_a, &l1_w2);

            let order = vec![vec![l0_a, l0_b, l0_c], vec![l1_n.clone()]];
            (order, l1_n, [l1_e0, l1_e1, l1_w0, l1_w1, l1_w2])
        };

        // Non-deferred reference
        let (order_ref, n_ref, _) = build();
        let mut dist_ref =
            AbstractBarycenterPortDistributor::new(order_ref.len(), PortRankStrategy::NodeRelative);
        {
            let mut inits: [&mut dyn IInitializable; 1] = [&mut dist_ref];
            init_initializables(&mut inits, &order_ref);
        }
        let n_ports = dist_ref.n_ports;
        let snap_ref = Arc::new(CrossMinSnapshot::build(&order_ref, n_ports));
        dist_ref.snapshot = Some(snap_ref);
        dist_ref.distribute_ports_while_sweeping(&order_ref, 1, true);
        let expected: Vec<u32> = n_ref
            .lock()
            .ports()
            .iter()
            .map(|p| p.lock().shape().graph_element().id as u32)
            .collect();

        // Deferred fused fast path
        let (order_def, n_def, _) = build();
        let mut dist_def =
            AbstractBarycenterPortDistributor::new(order_def.len(), PortRankStrategy::NodeRelative);
        {
            let mut inits: [&mut dyn IInitializable; 1] = [&mut dist_def];
            init_initializables(&mut inits, &order_def);
        }
        let mut snap_def = CrossMinSnapshot::build(&order_def, dist_def.n_ports);
        snap_def.enable_deferred_port_sync();
        assert!(!snap_def.live_ports_externally_written());
        let snap_def = Arc::new(snap_def);
        dist_def.snapshot = Some(snap_def.clone());
        dist_def.distribute_ports_while_sweeping(&order_def, 1, true);
        let flat = snap_def.node_flat_index(&n_def);
        let mut actual = Vec::new();
        snap_def.read_live_node_ports(flat, &mut actual);
        assert_eq!(actual, expected);

        // Public write_live_node_ports marks snapshot as externally written.
        snap_def.write_live_node_ports(flat, &actual);
        assert!(snap_def.live_ports_externally_written());
    }
}
