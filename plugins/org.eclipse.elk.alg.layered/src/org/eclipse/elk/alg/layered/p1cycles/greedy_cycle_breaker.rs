use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::sync::LazyLock;

use rustc_hash::FxHashMap;

use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

static DEBUG_CYCLE_RANDOM_PREFETCH: LazyLock<Option<usize>> = LazyLock::new(|| {
    ElkTrace::global()
        .debug_cycle_random_prefetch
        .as_ref()
        .and_then(|value| value.parse::<usize>().ok())
});
static DEBUG_CYCLE_FORCE_REVERSE_ORIGINS: LazyLock<Option<HashSet<usize>>> = LazyLock::new(|| {
    let raw = ElkTrace::global().debug_cycle_force_reverse_origins.as_ref()?;
    let values = raw
        .split(',')
        .filter_map(|token| token.trim().parse::<usize>().ok())
        .collect::<HashSet<_>>();
    if values.is_empty() {
        None
    } else {
        Some(values)
    }
});

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_phase::ILayoutPhase;
use org_eclipse_elk_core::org::eclipse::elk::core::alg::layout_processor_configuration::LayoutProcessorConfiguration;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{IElkProgressMonitor, Random};

use crate::org::eclipse::elk::alg::layered::graph::{LEdgeRef, LGraph, LNodeRef, LPortRef};
use crate::org::eclipse::elk::alg::layered::options::internal_properties::Origin;
use crate::org::eclipse::elk::alg::layered::intermediate::IntermediateProcessorStrategy;
use crate::org::eclipse::elk::alg::layered::options::{
    GroupOrderStrategy, InternalProperties, LayeredOptions,
};
use crate::org::eclipse::elk::alg::layered::p1cycles::group_model_order_calculator::GroupModelOrderCalculator;
use crate::org::eclipse::elk::alg::layered::LayeredPhases;

static INTERMEDIATE_PROCESSING_CONFIGURATION: LazyLock<
    LayoutProcessorConfiguration<LayeredPhases, LGraph>,
> = LazyLock::new(|| {
    let mut config = LayoutProcessorConfiguration::create();
    config.add_after(
        LayeredPhases::P5EdgeRouting,
        Arc::new(IntermediateProcessorStrategy::ReversedEdgeRestorer),
    );
    config
});

#[derive(Clone, Copy)]
struct FlatAdjEdge {
    neighbor: u32,
    weight: i32,
    is_target: bool,
}

pub struct GreedyCycleBreaker {
    indeg: Vec<i32>,
    outdeg: Vec<i32>,
    mark: Vec<i32>,
    sources: VecDeque<usize>,
    sinks: VecDeque<usize>,
    random: Random,
    prefer_model_order: bool,
}

impl GreedyCycleBreaker {
    pub fn new() -> Self {
        GreedyCycleBreaker {
            indeg: Vec::new(),
            outdeg: Vec::new(),
            mark: Vec::new(),
            sources: VecDeque::new(),
            sinks: VecDeque::new(),
            random: Random::new(0),
            prefer_model_order: false,
        }
    }

    pub fn new_with_model_order(prefer_model_order: bool) -> Self {
        let mut cycle_breaker = Self::new();
        cycle_breaker.prefer_model_order = prefer_model_order;
        cycle_breaker
    }

    fn choose_node_with_max_outflow(
        &mut self,
        layered_graph: &mut LGraph,
        all_nodes: &[LNodeRef],
        candidates: &[usize],
    ) -> Option<usize> {
        if candidates.is_empty() {
            return None;
        }

        if self.prefer_model_order {
            let offset = std::cmp::max(
                layered_graph.layerless_nodes().len() as i32,
                layered_graph
                    .get_property(InternalProperties::MAX_MODEL_ORDER_NODES)
                    .unwrap_or(0),
            );
            let big_offset = offset
                * layered_graph
                    .get_property(InternalProperties::CB_NUM_MODEL_ORDER_GROUPS)
                    .unwrap_or(0);
            let enforce_group_model_order = layered_graph
                .get_property(LayeredOptions::GROUP_MODEL_ORDER_CB_GROUP_ORDER_STRATEGY)
                .unwrap_or(GroupOrderStrategy::OnlyWithinGroup)
                == GroupOrderStrategy::Enforced;

            let mut minimum_model_order = i32::MAX;
            let mut return_node: Option<usize> = None;
            let mut model_order_calculator = GroupModelOrderCalculator::new();

            for &idx in candidates {
                let node = &all_nodes[idx];
                let has_model_order = {
                    let mut node_guard = node.lock();
                    node_guard
                        .shape()
                        .graph_element()
                        .properties()
                        .has_property(InternalProperties::MODEL_ORDER)
                };
                if !has_model_order {
                    continue;
                }

                let model_order = if enforce_group_model_order {
                    model_order_calculator
                        .compute_constraint_group_model_order(node, big_offset, offset)
                } else {
                    model_order_calculator.compute_constraint_model_order(node, offset)
                };
                if minimum_model_order > model_order {
                    minimum_model_order = model_order;
                    return_node = Some(idx);
                }
            }

            if return_node.is_some() {
                return return_node;
            }
        }

        let trace_choices = ElkTrace::global().cycle_choices;
        let index = self.random.next_int(candidates.len() as i32) as usize;
        if trace_choices {
            let cand_str = candidates
                .iter()
                .map(|idx| idx.to_string())
                .collect::<Vec<_>>()
                .join(",");
            eprintln!(
                "[cycle-breaker-choice] candidates=[{}] picked_index={} picked_node={}",
                cand_str,
                index,
                candidates.get(index).copied().unwrap_or_default()
            );
        }
        candidates.get(index).copied()
    }

    #[inline]
    fn update_neighbors_flat(&mut self, node_idx: usize, adj_off: &[usize], adj_data: &[FlatAdjEdge]) {
        for &edge in &adj_data[adj_off[node_idx]..adj_off[node_idx + 1]] {
            let index = edge.neighbor as usize;
            if self.mark[index] != 0 {
                continue;
            }
            if edge.is_target {
                self.indeg[index] -= edge.weight;
                if self.indeg[index] <= 0 && self.outdeg[index] > 0 {
                    self.sources.push_back(index);
                }
            } else {
                self.outdeg[index] -= edge.weight;
                if self.outdeg[index] <= 0 && self.indeg[index] > 0 {
                    self.sinks.push_back(index);
                }
            }
        }
    }

    fn reverse_edges_flat(
        &mut self,
        graph: &mut LGraph,
        nodes: &[LNodeRef],
        all_out_edges: &[(usize, usize, LEdgeRef)],
    ) {
        let trace_reversals = ElkTrace::global().cycle_reversals;
        let forced_reversed = DEBUG_CYCLE_FORCE_REVERSE_ORIGINS.as_ref();
        let mut reverse_graph = None;
        let mut reversed_edges = Vec::new();
        let mut any_reversed = false;

        for (node_idx, target_index, edge) in all_out_edges {
            let node_idx = *node_idx;
            let target_index = *target_index;
            let reverse_by_mark = node_idx < self.mark.len()
                && target_index < self.mark.len()
                && self.mark[node_idx] > self.mark[target_index];
            let should_reverse = if let Some(forced) = forced_reversed {
                edge_origin_id(edge).is_some_and(|origin_id| forced.contains(&origin_id))
            } else {
                reverse_by_mark
            };
            if should_reverse {
                let rev_graph = reverse_graph.get_or_insert_with(|| {
                    nodes
                        .first()
                        .and_then(|node| node.lock().graph())
                        .unwrap_or_default()
                });
                if trace_reversals {
                    reversed_edges.push(trace_reversal_entry(
                        edge,
                        node_idx,
                        target_index,
                        self.mark[node_idx],
                        self.mark[target_index],
                    ));
                }
                crate::org::eclipse::elk::alg::layered::graph::LEdge::reverse(
                    edge,
                    rev_graph,
                    true,
                );
                any_reversed = true;
            }
        }

        if any_reversed {
            graph.set_property(InternalProperties::CYCLIC, Some(true));
        }

        if trace_reversals && !reversed_edges.is_empty() {
            reversed_edges.sort();
            eprintln!(
                "[cycle-breaker] reversed_count={} edges={}",
                reversed_edges.len(),
                reversed_edges.join(" | ")
            );
        }
    }
}

impl Default for GreedyCycleBreaker {
    fn default() -> Self {
        Self::new()
    }
}

impl ILayoutPhase<LayeredPhases, LGraph> for GreedyCycleBreaker {
    fn type_name(&self) -> &'static str {
        if self.prefer_model_order {
            "GreedyModelOrderCycleBreaker"
        } else {
            "GreedyCycleBreaker"
        }
    }

    fn process(&mut self, layered_graph: &mut LGraph, monitor: &mut dyn IElkProgressMonitor) {
        monitor.begin("Greedy cycle removal", 1.0);

        let nodes = layered_graph.layerless_nodes().clone();
        let unprocessed_total = nodes.len();
        self.indeg.clear();
        self.indeg.resize(unprocessed_total, 0);
        self.outdeg.clear();
        self.outdeg.resize(unprocessed_total, 0);
        self.mark.clear();
        self.mark.resize(unprocessed_total, 0);
        self.sources.clear();
        self.sinks.clear();
        self.random = layered_graph
            .get_property(InternalProperties::RANDOM)
            .unwrap_or_else(|| Random::new(0));
        if let Some(prefetch) = *DEBUG_CYCLE_RANDOM_PREFETCH {
            for _ in 0..prefetch {
                let _ = self.random.next_int(2);
            }
            if ElkTrace::global().cycle_choices {
                eprintln!("[cycle-breaker-choice] random_prefetch={prefetch}");
            }
        }

        if unprocessed_total == 0 {
            monitor.done();
            return;
        }

        // Pass 1: set node IDs and map Arc pointer -> dense index.
        let mut ptr_to_idx: FxHashMap<usize, usize> =
            FxHashMap::with_capacity_and_hasher(unprocessed_total, Default::default());
        for (index, node) in nodes.iter().enumerate() {
            ptr_to_idx.insert(Arc::as_ptr(node) as usize, index);
            node.lock().shape().graph_element().id = index as i32;
        }

        // Pass 2: build flat CSR adjacency (exact port -> incoming -> outgoing order) and
        // collect outgoing edges for reversal in one single lock pass.
        let mut adj_off = Vec::with_capacity(unprocessed_total + 1);
        let mut adj_data = Vec::with_capacity(unprocessed_total * 4);
        let mut all_out_edges: Vec<(usize, usize, LEdgeRef)> =
            Vec::with_capacity(unprocessed_total * 2);
        adj_off.push(0);

        for (index, node) in nodes.iter().enumerate() {
            let node_ptr = Arc::as_ptr(node) as usize;
            let node_guard = node.lock();
            for port in node_guard.ports() {
                let port_guard = port.lock();
                for edge in port_guard.incoming_edges() {
                    let (src_ptr, priority) = {
                        let edge_guard = edge.lock();
                        (
                            edge_guard.source_node_ptr_cached(),
                            edge_guard
                                .get_property(LayeredOptions::PRIORITY_DIRECTION)
                                .unwrap_or(0),
                        )
                    };
                    if src_ptr == node_ptr {
                        continue;
                    }
                    let weight = if priority > 0 { priority + 1 } else { 1 };
                    self.indeg[index] += weight;
                    if src_ptr != 0 {
                        if let Some(&src_idx) = ptr_to_idx.get(&src_ptr) {
                            adj_data.push(FlatAdjEdge {
                                neighbor: src_idx as u32,
                                weight,
                                is_target: false,
                            });
                        }
                    }
                }
                for edge in port_guard.outgoing_edges() {
                    let (tgt_ptr, priority) = {
                        let edge_guard = edge.lock();
                        (
                            edge_guard.target_node_ptr_cached(),
                            edge_guard
                                .get_property(LayeredOptions::PRIORITY_DIRECTION)
                                .unwrap_or(0),
                        )
                    };
                    if tgt_ptr != 0 {
                        if let Some(&tgt_idx) = ptr_to_idx.get(&tgt_ptr) {
                            all_out_edges.push((index, tgt_idx, edge.clone()));
                            if tgt_ptr != node_ptr {
                                let weight = if priority > 0 { priority + 1 } else { 1 };
                                self.outdeg[index] += weight;
                                adj_data.push(FlatAdjEdge {
                                    neighbor: tgt_idx as u32,
                                    weight,
                                    is_target: true,
                                });
                            }
                        } else if tgt_ptr != node_ptr {
                            let weight = if priority > 0 { priority + 1 } else { 1 };
                            self.outdeg[index] += weight;
                        }
                    } else if tgt_ptr != node_ptr {
                        let weight = if priority > 0 { priority + 1 } else { 1 };
                        self.outdeg[index] += weight;
                    }
                }
            }
            adj_off.push(adj_data.len());

            if self.outdeg[index] == 0 {
                self.sinks.push_back(index);
            } else if self.indeg[index] == 0 {
                self.sources.push_back(index);
            }
        }

        // Main greedy loop: 100% lock-free over dense u32/usize indices.
        let mut unprocessed = unprocessed_total;
        let mut next_right: i32 = -1;
        let mut next_left: i32 = 1;
        let mut max_nodes: Vec<usize> = Vec::new();

        while unprocessed > 0 {
            while let Some(sink) = self.sinks.pop_front() {
                self.mark[sink] = next_right;
                next_right -= 1;
                self.update_neighbors_flat(sink, &adj_off, &adj_data);
                unprocessed -= 1;
            }

            while let Some(source) = self.sources.pop_front() {
                self.mark[source] = next_left;
                next_left += 1;
                self.update_neighbors_flat(source, &adj_off, &adj_data);
                unprocessed -= 1;
            }

            if unprocessed > 0 {
                let mut max_outflow = i32::MIN;
                max_nodes.clear();
                for index in 0..unprocessed_total {
                    if self.mark[index] == 0 {
                        let outflow = self.outdeg[index] - self.indeg[index];
                        if outflow >= max_outflow {
                            if outflow > max_outflow {
                                max_nodes.clear();
                                max_outflow = outflow;
                            }
                            max_nodes.push(index);
                        }
                    }
                }

                if let Some(max_idx) =
                    self.choose_node_with_max_outflow(layered_graph, &nodes, &max_nodes)
                {
                    self.mark[max_idx] = next_left;
                    next_left += 1;
                    self.update_neighbors_flat(max_idx, &adj_off, &adj_data);
                    unprocessed -= 1;
                }
            }
        }

        let shift_base = unprocessed_total as i32 + 1;
        for value in &mut self.mark {
            if *value < 0 {
                *value += shift_base;
            }
        }

        self.reverse_edges_flat(layered_graph, &nodes, &all_out_edges);
        monitor.done();
    }

    fn get_layout_processor_configuration(
        &self,
        _graph: &LGraph,
    ) -> Option<LayoutProcessorConfiguration<LayeredPhases, LGraph>> {
        Some(LayoutProcessorConfiguration::create_from(
            &INTERMEDIATE_PROCESSING_CONFIGURATION,
        ))
    }
}

fn trace_reversal_entry(
    edge: &LEdgeRef,
    source_node_idx: usize,
    target_node_idx: usize,
    source_mark: i32,
    target_mark: i32,
) -> String {
    let (edge_origin, source_port_origin, target_port_origin) = {
        let edge_guard = edge.lock();
        let edge_origin = edge_guard
            .get_property(InternalProperties::ORIGIN)
            .and_then(|origin| match origin {
                Origin::ElkEdge(origin_id) => Some(origin_id),
                _ => None,
            });
        let source_port_origin = edge_guard.source().and_then(|port| trace_port_origin(&port));
        let target_port_origin = edge_guard.target().and_then(|port| trace_port_origin(&port));
        (edge_origin, source_port_origin, target_port_origin)
    };

    format!(
        "edge_origin={:?},source_port_origin={:?},target_port_origin={:?},src_node={},tgt_node={},src_mark={},tgt_mark={}",
        edge_origin,
        source_port_origin,
        target_port_origin,
        source_node_idx,
        target_node_idx,
        source_mark,
        target_mark
    )
}

fn trace_port_origin(port: &LPortRef) -> Option<usize> {
    let port_guard = port.lock();
    let origin = port_guard.get_property(InternalProperties::ORIGIN)?;
    match origin {
        Origin::ElkPort(origin_id) => Some(origin_id),
        _ => None,
    }
}

fn edge_origin_id(edge: &LEdgeRef) -> Option<usize> {
    let edge_guard = edge.lock();
    let origin = edge_guard.get_property(InternalProperties::ORIGIN)?;
    match origin {
        Origin::ElkEdge(origin_id) => Some(origin_id),
        _ => None,
    }
}
