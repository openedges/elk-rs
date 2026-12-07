use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::org::eclipse::elk::alg::layered::p3order::cross_min_snapshot::CrossMinSnapshot;

use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;

use crate::org::eclipse::elk::alg::layered::graph::{ArenaSync, LEdgeRef, LNodeRef, LPortRef, NodeType};
use crate::org::eclipse::elk::alg::layered::p3order::counting::i_initializable::IInitializable;
use crate::org::eclipse::elk::alg::layered::p3order::counting::{
    CrossingsCounter, HyperedgeCrossingsCounter,
};

pub struct AllCrossingsCounter {
    crossing_counter: CrossingsCounter,
    has_hyper_edges_east_of_index: Vec<bool>,
    hyperedge_crossings_counter: HyperedgeCrossingsCounter,
    in_layer_edge_counts: Vec<i32>,
    has_north_south_ports: Vec<bool>,
    n_ports: i32,
    snapshot: Option<Arc<CrossMinSnapshot>>,
    scratch_left_flats: Vec<u32>,
    scratch_right_flats: Vec<u32>,
}

use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

static TRACE_CROSSINGS_CALLS: AtomicUsize = AtomicUsize::new(0);

impl AllCrossingsCounter {
    pub fn new(graph: &[Vec<LNodeRef>]) -> Self {
        let length = graph.len();
        AllCrossingsCounter {
            crossing_counter: CrossingsCounter::new(Vec::new()),
            has_hyper_edges_east_of_index: vec![false; length],
            hyperedge_crossings_counter: HyperedgeCrossingsCounter::new(&[], &[], Vec::new()),
            in_layer_edge_counts: vec![0; length],
            has_north_south_ports: vec![false; length],
            n_ports: 0,
            snapshot: None,
            scratch_left_flats: Vec::new(),
            scratch_right_flats: Vec::new(),
        }
    }

    pub fn set_snapshot(&mut self, snapshot: Arc<CrossMinSnapshot>) {
        self.snapshot = Some(snapshot.clone());
        self.crossing_counter.set_snapshot(snapshot);
        self.hyperedge_crossings_counter.clear_snapshot_cache();
    }

    pub fn set_arena_sync(&mut self, sync: Arc<ArenaSync>) {
        self.crossing_counter.set_arena_sync(sync);
    }

    pub fn count_all_crossings(&mut self, current_order: &[Vec<LNodeRef>]) -> i32 {
        self.count_in_order(current_order, None)
    }

    pub(crate) fn count_in_order(&mut self, current_order: &[Vec<LNodeRef>], indexed: Option<&[Vec<u32>]>) -> i32 {
        if current_order.is_empty() {
            return 0;
        }
        let trace = ElkTrace::global().crossings_breakdown;
        let trace_this_call = if trace {
            let _ = TRACE_CROSSINGS_CALLS.fetch_add(1, Ordering::SeqCst);
            true
        } else {
            false
        };

        // Fast path: roll pre-mapped flat node indices across layers so each interior layer's
        // FxHashMap lookup is done once instead of twice, and avoid per-layer Arc::clone on snap.
        if !trace_this_call {
            if let Some(snap) = self.snapshot.take() {
                if snap.deferred_port_sync() {
                    let mut left_flats = std::mem::take(&mut self.scratch_left_flats);
                    let mut right_flats = std::mem::take(&mut self.scratch_right_flats);
                    if indexed.is_none() {
                        snap.layer_indices(&current_order[0], None, &mut left_flats);
                    }
                    let num_layers = current_order.len();
                    let first_ids = indexed.map_or(left_flats.as_slice(), |ids| ids[0].as_slice());
                    let mut crossings = self
                        .crossing_counter
                        .count_in_layer_crossings_on_side_flats(&snap, 0, first_ids, PortSide::West);
                    if num_layers == 1 {
                        crossings += self
                            .crossing_counter
                            .count_in_layer_crossings_on_side_flats(
                                &snap,
                                0,
                                first_ids,
                                PortSide::East,
                            );
                    }
                    for layer_index in 0..num_layers {
                        let left_layer = &current_order[layer_index];
                        let left_ids = indexed
                            .map_or(left_flats.as_slice(), |ids| ids[layer_index].as_slice());
                        if layer_index + 1 < num_layers {
                            let right_layer = &current_order[layer_index + 1];
                            let right_ids = snap.layer_indices(
                                right_layer,
                                indexed.map(|ids| ids[layer_index + 1].as_slice()),
                                &mut right_flats,
                            );
                            if layer_index + 2 == num_layers {
                                crossings += self
                                    .crossing_counter
                                    .count_in_layer_crossings_on_side_flats(
                                        &snap,
                                        layer_index + 1,
                                        right_ids,
                                        PortSide::East,
                                    );
                            }
                            if self
                                .has_hyper_edges_east_of_index
                                .get(layer_index)
                                .copied()
                                .unwrap_or(false)
                            {
                                crossings += self
                                    .hyperedge_crossings_counter
                                    .count_crossings_flats(&snap, layer_index, left_ids, right_ids)
                                    .unwrap_or_else(|| {
                                        self.hyperedge_crossings_counter
                                            .count_crossings(left_layer, right_layer)
                                    });
                                crossings += self
                                    .crossing_counter
                                    .count_in_layer_crossings_on_side_flats(
                                        &snap,
                                        layer_index,
                                        left_ids,
                                        PortSide::East,
                                    );
                                crossings += self
                                    .crossing_counter
                                    .count_in_layer_crossings_on_side_flats(
                                        &snap,
                                        layer_index + 1,
                                        right_ids,
                                        PortSide::West,
                                    );
                            } else if !left_ids.is_empty()
                                && !right_ids.is_empty()
                                && snap.node_layer_of(left_ids[0]) as usize == layer_index
                                && snap.node_layer_of(right_ids[0]) as usize == layer_index + 1
                                && snap.is_layer_pair_pure_bipartite(layer_index)
                            {
                                crossings += self
                                    .crossing_counter
                                    .count_crossings_pure_bipartite_flats(
                                        &snap,
                                        left_ids,
                                        right_ids,
                                    );
                            } else {
                                crossings += self
                                    .crossing_counter
                                    .count_crossings_between_layers(left_layer, right_layer);
                            }
                        }
                        if self
                            .has_north_south_ports
                            .get(layer_index)
                            .copied()
                            .unwrap_or(false)
                        {
                            crossings += self
                                .crossing_counter
                                .count_north_south_port_crossings_in_layer_flats(&snap, left_ids)
                                .unwrap_or_else(|| {
                                    self.crossing_counter
                                        .count_north_south_port_crossings_in_layer(left_layer)
                                });
                        }
                        std::mem::swap(&mut left_flats, &mut right_flats);
                    }
                    self.scratch_left_flats = left_flats;
                    self.scratch_right_flats = right_flats;
                    self.snapshot = Some(snap);
                    return crossings;
                }
                self.snapshot = Some(snap);
            }
        }

        let west = self
            .crossing_counter
            .count_in_layer_crossings_on_side(&current_order[0], PortSide::West);
        let east = self.crossing_counter.count_in_layer_crossings_on_side(
            &current_order[current_order.len() - 1],
            PortSide::East,
        );
        let mut crossings = west + east;
        if trace_this_call {
            eprintln!("rust-crossings: west={} east={}", west, east);
            eprintln!(
                "rust-crossings: has_hyper_edges={:?} has_north_south={:?} in_layer_edge_counts={:?}",
                self.has_hyper_edges_east_of_index,
                self.has_north_south_ports,
                self.in_layer_edge_counts
            );
        }

        for layer_index in 0..current_order.len() {
            let at = self.count_crossings_at(layer_index, current_order, trace_this_call);
            if trace_this_call {
                eprintln!("rust-crossings: layer[{}]={}", layer_index, at);
            }
            crossings += at;
        }
        if trace_this_call {
            eprintln!("rust-crossings: total={}", crossings);
        }
        crossings
    }

    /// Java's `AllCrossingsCounter` gives one `portPos` array to `HyperedgeCrossingsCounter`
    /// and `CrossingsCounter`, so a count of the one changes what the other reads for a port
    /// it did not index (`CrossMinSnapshot::reads_stale_port_positions`). The two counters
    /// here own their arrays; for such a graph the hyperedge count runs on the array of the
    /// crossings counter.
    fn count_hyperedge_crossings(
        &mut self,
        layer_index: usize,
        left_layer: &[LNodeRef],
        right_layer: &[LNodeRef],
        use_snapshot: bool,
    ) -> i32 {
        let share_positions = self
            .snapshot
            .as_ref()
            .is_some_and(|snap| snap.reads_stale_port_positions());
        if share_positions {
            std::mem::swap(
                self.hyperedge_crossings_counter.port_positions_mut(),
                self.crossing_counter.port_positions_mut(),
            );
        }
        let crossings = match self.snapshot.as_ref().filter(|_| use_snapshot) {
            Some(snap) => self
                .hyperedge_crossings_counter
                .count_crossings_snap(snap, layer_index, left_layer, right_layer)
                .unwrap_or_else(|| {
                    self.hyperedge_crossings_counter
                        .count_crossings(left_layer, right_layer)
                }),
            None => self
                .hyperedge_crossings_counter
                .count_crossings(left_layer, right_layer),
        };
        if share_positions {
            std::mem::swap(
                self.hyperedge_crossings_counter.port_positions_mut(),
                self.crossing_counter.port_positions_mut(),
            );
        }
        crossings
    }

    fn count_crossings_at(
        &mut self,
        layer_index: usize,
        current_order: &[Vec<LNodeRef>],
        trace_this_call: bool,
    ) -> i32 {
        let mut total_crossings = 0;
        let mut hyper = 0;
        let mut left_east = 0;
        let mut right_west = 0;
        let mut between = 0;
        let mut north_south = 0;
        let left_layer = &current_order[layer_index];
        if trace_this_call {
            let left_nodes = node_names(left_layer);
            let right_nodes = if layer_index + 1 < current_order.len() {
                node_names(&current_order[layer_index + 1])
            } else {
                String::from("<none>")
            };
            eprintln!(
                "rust-crossings: layer[{}] nodes_left=[{}] nodes_right=[{}]",
                layer_index, left_nodes, right_nodes
            );
        }
        if layer_index + 1 < current_order.len() {
            let right_layer = &current_order[layer_index + 1];
            if self
                .has_hyper_edges_east_of_index
                .get(layer_index)
                .copied()
                .unwrap_or(false)
            {
                hyper = self.count_hyperedge_crossings(
                    layer_index,
                    left_layer,
                    right_layer,
                    !trace_this_call,
                );
                left_east = self
                    .crossing_counter
                    .count_in_layer_crossings_on_side(left_layer, PortSide::East);
                right_west = self
                    .crossing_counter
                    .count_in_layer_crossings_on_side(right_layer, PortSide::West);
                total_crossings = hyper + left_east + right_west;
            } else {
                between = self
                    .crossing_counter
                    .count_crossings_between_layers(left_layer, right_layer);
                total_crossings = between;
            }
        }

        if self
            .has_north_south_ports
            .get(layer_index)
            .copied()
            .unwrap_or(false)
        {
            north_south = self
                .crossing_counter
                .count_north_south_port_crossings_in_layer(left_layer);
            total_crossings += north_south;
        }

        if trace_this_call {
            eprintln!(
                "rust-crossings: layer[{}] detail hyper={} left_east={} right_west={} between={} north_south={} total={}",
                layer_index,
                hyper,
                left_east,
                right_west,
                between,
                north_south,
                total_crossings
            );
        }
        total_crossings
    }
}

fn node_names(layer: &[LNodeRef]) -> String {
    layer
        .iter()
        .map(|node| {
            let node_guard = node.lock();
            node_guard.to_string()
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl IInitializable for AllCrossingsCounter {
    fn init_at_node_level(
        &mut self,
        layer_index: usize,
        node_index: usize,
        node_order: &[Vec<LNodeRef>],
    ) {
        let node = &node_order[layer_index][node_index];
        let node_type = node
            .lock().node_type();
        if node_type == NodeType::NorthSouthPort {
            if let Some(flag) = self.has_north_south_ports.get_mut(layer_index) {
                *flag = true;
            }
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
        let Some(port) = port else {
            return;
        };
        set_port_id(&port, self.n_ports);
        self.n_ports += 1;

        let degree = {
            let port_guard = port.lock();
            port_guard.outgoing_edges().len() + port_guard.incoming_edges().len()
        };
        if degree > 1 {
            let side = port
                .lock().side();
            if side == PortSide::East {
                if let Some(flag) = self.has_hyper_edges_east_of_index.get_mut(layer_index) {
                    *flag = true;
                }
            } else if side == PortSide::West && layer_index > 0 {
                if let Some(flag) = self.has_hyper_edges_east_of_index.get_mut(layer_index - 1) {
                    *flag = true;
                }
            }
        }
    }

    fn init_at_edge_level(
        &mut self,
        layer_index: usize,
        node_index: usize,
        port_index: usize,
        _edge_index: usize,
        edge: &LEdgeRef,
        node_order: &[Vec<LNodeRef>],
    ) {
        let port = {
            let node_guard = node_order[layer_index][node_index].lock();
            node_guard.ports().get(port_index).cloned()
        };
        let Some(port) = port else {
            return;
        };
        let source = edge.lock().source();
        if let Some(source) = source {
            if Arc::ptr_eq(&source, &port) {
                let source_layer = source
                    .lock().node()
                    .and_then(|node| node.lock().layer());
                let target_layer = edge
                    .lock().target()
                    .and_then(|port| port.lock().node())
                    .and_then(|node| node.lock().layer());
                if let (Some(source_layer), Some(target_layer)) = (source_layer, target_layer) {
                    if Arc::ptr_eq(&source_layer, &target_layer) {
                        if let Some(count) = self.in_layer_edge_counts.get_mut(layer_index) {
                            *count += 1;
                        }
                    }
                }
            }
        }
    }

    fn init_after_traversal(&mut self) {
        let port_positions = vec![0; self.n_ports as usize];
        let port_positions_hyper = vec![0; self.n_ports as usize];
        self.hyperedge_crossings_counter = HyperedgeCrossingsCounter::new(
            &self.in_layer_edge_counts,
            &self.has_north_south_ports,
            port_positions_hyper,
        );
        self.crossing_counter = CrossingsCounter::new(port_positions);
    }
}

fn set_port_id(port: &LPortRef, value: i32) {
    {
        let mut port_guard = port.lock();
        port_guard.shape().graph_element().id = value;
    }
}
