#![allow(clippy::mutable_key_type)]

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::sync::{Arc, LazyLock};

use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_phase::ILayoutPhase;
use org_eclipse_elk_core::org::eclipse::elk::core::alg::layout_processor_configuration::LayoutProcessorConfiguration;
use org_eclipse_elk_core::org::eclipse::elk::core::options::hierarchy_handling::HierarchyHandling;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_constraints::PortConstraints;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{IElkProgressMonitor, Random};

use crate::org::eclipse::elk::alg::layered::graph::{
    LGraph, LGraphRef, LNodeRef, LPortRef, NodeType,
};
use crate::org::eclipse::elk::alg::layered::intermediate::preserveorder::{
    ModelOrderGraphOptions, ModelOrderNodeComparator, ModelOrderPortComparator,
};
use crate::org::eclipse::elk::alg::layered::intermediate::sort_by_input_model_processor::SortByInputModelProcessor;
use crate::org::eclipse::elk::alg::layered::intermediate::IntermediateProcessorStrategy;
use crate::org::eclipse::elk::alg::layered::options::{
    GroupOrderStrategy, InternalProperties, LayeredOptions, LongEdgeOrderingStrategy,
    OrderingStrategy,
};
use crate::org::eclipse::elk::alg::layered::p3order::{
    in_north_south_east_west_order, GraphInfoHolder,
};
use crate::org::eclipse::elk::alg::layered::p3order::counting::SharedPortPositions;
use crate::org::eclipse::elk::alg::layered::p3order::cross_min_snapshot::CrossMinSnapshot;
use crate::org::eclipse::elk::alg::layered::p3order::random_trace;
use crate::org::eclipse::elk::alg::layered::LayeredPhases;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkReflect;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub enum CrossMinType {
    Barycenter,
    OneSidedGreedySwitch,
    TwoSidedGreedySwitch,
    Median,
}

#[derive(Debug)]
enum MinimizingMethod {
    CompareRandomized,
    NoCounter,
    WithCounter,
}

pub struct LayerSweepCrossingMinimizer {
    cross_min_type: CrossMinType,
    graph_info_holders: Vec<GraphInfoHolder>,
    graphs_whose_node_order_changed: BTreeSet<usize>,
    graphs_dirty_for_crossing_count: BTreeSet<usize>,
    cached_crossings_by_graph: Vec<Option<i32>>,
    crossing_count_stack: VecDeque<usize>,
    crossing_count_visited: Vec<usize>,
    crossing_count_child_indices: Vec<usize>,
    random: Random,
    random_seed: u64,
}

impl LayerSweepCrossingMinimizer {
    pub fn new(cross_min_type: CrossMinType) -> Self {
        LayerSweepCrossingMinimizer {
            cross_min_type,
            graph_info_holders: Vec::new(),
            graphs_whose_node_order_changed: BTreeSet::new(),
            graphs_dirty_for_crossing_count: BTreeSet::new(),
            cached_crossings_by_graph: Vec::new(),
            crossing_count_stack: VecDeque::new(),
            crossing_count_visited: Vec::new(),
            crossing_count_child_indices: Vec::new(),
            random: Random::default(),
            random_seed: 0,
        }
    }

    fn mark_graph_dirty_for_crossing_count(&mut self, index: usize) {
        // Crossing counts are hierarchical. If a child graph changes, parent
        // crossing totals become stale as well.
        let mut current = Some(index);
        while let Some(graph_index) = current {
            self.graphs_dirty_for_crossing_count.insert(graph_index);
            current = self
                .graph_info_holders
                .get(graph_index)
                .and_then(|holder| holder.parent_graph_index());
        }
    }

    fn choose_minimizing_method(&self, root_index: usize) -> MinimizingMethod {
        let parent = &self.graph_info_holders[root_index];
        if !parent.cross_min_deterministic() {
            MinimizingMethod::CompareRandomized
        } else if parent.cross_min_always_improves() {
            MinimizingMethod::NoCounter
        } else {
            MinimizingMethod::WithCounter
        }
    }

    fn minimize_crossings(&mut self, graphs_to_sweep_on: &[usize], method: MinimizingMethod) {
        for &index in graphs_to_sweep_on {
            let has_layers = self
                .graph_info_holders
                .get(index)
                .map(|g| !g.current_node_order().is_empty())
                .unwrap_or(false);
            if !has_layers {
                continue;
            }
            if ElkTrace::global().crossmin {
                eprintln!("crossmin: sweep graph {}", index);
            }

            match method {
                MinimizingMethod::NoCounter => self.minimize_crossings_no_counter(index),
                MinimizingMethod::CompareRandomized => {
                    self.compare_different_randomized_layouts(index)
                }
                MinimizingMethod::WithCounter => {
                    let _ = self.minimize_crossings_with_counter(index);
                }
            }

            if self
                .graph_info_holders
                .get(index)
                .map(|g| g.has_parent())
                .unwrap_or(false)
            {
                self.set_port_order_on_parent_graph(index);
            }
        }
    }

    fn minimize_crossings_no_counter(&mut self, index: usize) {
        let mut is_forward_sweep = self.next_boolean_for_graph(index);
        let mut improved = true;
        while improved {
            self.prepare_cross_minimizer(index);
            improved = {
                let graph_data = &mut self.graph_info_holders[index];
                graph_data.set_first_layer_order(is_forward_sweep)
            };
            improved |= self.sweep_reducing_crossings(index, is_forward_sweep, false);
            is_forward_sweep = !is_forward_sweep;
        }
        self.set_currently_best_node_orders();
    }

    fn compare_different_randomized_layouts(&mut self, index: usize) {
        let trace = ElkTrace::global().crossmin;
        self.reset_random_for_all_graphs();
        self.graphs_whose_node_order_changed.clear();

        let (node_influence, port_influence, consider_model_order_strategy, thoroughness) = {
            let graph_data = &self.graph_info_holders[index];
            (
                graph_data.node_influence(),
                graph_data.port_influence(),
                graph_data.consider_model_order_strategy(),
                graph_data.thoroughness(),
            )
        };
        if trace {
            eprintln!(
                "crossmin: compare randomized node_infl={} port_infl={} model_order_strategy={:?}",
                node_influence, port_influence, consider_model_order_strategy
            );
        }

        if node_influence != 0.0 || port_influence != 0.0 {
            let mut best_crossings = f64::MAX;
            let consider_model_order = consider_model_order_strategy != OrderingStrategy::None;
            if consider_model_order {
                self.graph_info_holders[index].set_first_try_with_initial_order(true);
                if trace {
                    eprintln!("crossmin: compare randomized set first_try_with_initial_order=true");
                }
            }
            if trace {
                eprintln!("crossmin: compare randomized thoroughness={}", thoroughness);
            }
            self.graph_info_holders[index].reset_sweep_iteration();
            for _ in 0..thoroughness {
                if trace {
                    eprintln!("crossmin: compare randomized iter");
                }
                let crossings = self.minimize_crossings_node_port_order_with_counter(index);
                self.graph_info_holders[index].increment_sweep_iteration();
                if crossings < best_crossings {
                    best_crossings = crossings;
                    self.save_all_node_orders_of_changed_graphs();
                    if best_crossings == 0.0 {
                        break;
                    }
                }
            }
        } else {
            let mut best_crossings = i32::MAX;
            let consider_model_order = consider_model_order_strategy != OrderingStrategy::None;
            if consider_model_order {
                self.graph_info_holders[index].set_first_try_with_initial_order(true);
                if trace {
                    eprintln!("crossmin: compare randomized set first_try_with_initial_order=true");
                }
            }
            if trace {
                eprintln!("crossmin: compare randomized thoroughness={}", thoroughness);
            }
            self.graph_info_holders[index].reset_sweep_iteration();
            for _ in 0..thoroughness {
                if trace {
                    eprintln!("crossmin: compare randomized iter");
                }
                let crossings = self.minimize_crossings_with_counter(index);
                self.graph_info_holders[index].increment_sweep_iteration();
                if crossings < best_crossings {
                    best_crossings = crossings;
                    self.save_all_node_orders_of_changed_graphs();
                    if best_crossings == 0 {
                        break;
                    }
                }
            }
        }
        if trace {
            eprintln!("crossmin: compare randomized done");
        }
    }

    fn minimize_crossings_with_counter(&mut self, index: usize) -> i32 {
        let trace = ElkTrace::global().crossmin;
        let mut is_forward_sweep = self.next_boolean_for_graph(index);

        let initial_crossings = self.count_current_number_of_crossings(index) as f64;
        if trace {
            eprintln!(
                "crossmin: with_counter initial_crossings={}",
                initial_crossings
            );
        }
        let try_initial = self
            .graph_info_holders
            .get(index)
            .map(|g| g.first_try_with_initial_order())
            .unwrap_or(false);
        // Java: if (initialCrossings == 0 && FIRST_TRY_WITH_INITIAL_ORDER) { return 0; }
        if initial_crossings == 0.0 && try_initial {
            return 0;
        }

        let (first_try, second_try, model_order) = {
            let graph_data = &self.graph_info_holders[index];
            (
                graph_data.first_try_with_initial_order(),
                graph_data.second_try_with_initial_order(),
                graph_data.consider_model_order_strategy(),
            )
        };
        let use_initial = (first_try || second_try) && model_order != OrderingStrategy::None;
        if !use_initial {
            self.prepare_cross_minimizer(index);
            let graph_data = &mut self.graph_info_holders[index];
            graph_data.set_first_layer_order(is_forward_sweep);
            self.mark_graph_dirty_for_crossing_count(index);
        } else {
            is_forward_sweep = first_try;
        }

        self.sweep_reducing_crossings(index, is_forward_sweep, true);
        if trace {
            eprintln!("crossmin: with_counter after first sweep");
        }

        {
            let graph_data = &mut self.graph_info_holders[index];
            if graph_data.second_try_with_initial_order() {
                graph_data.set_second_try_with_initial_order(false);
            }
            if graph_data.first_try_with_initial_order() {
                graph_data.set_first_try_with_initial_order(false);
                graph_data.set_second_try_with_initial_order(true);
            }
        }

        let mut crossings_in_graph = self.count_current_number_of_crossings(index);
        if trace {
            eprintln!(
                "crossmin: with_counter crossings_in_graph={}",
                crossings_in_graph
            );
        }
        let mut old_number_of_crossings;
        loop {
            self.set_currently_best_node_orders();
            if crossings_in_graph == 0 {
                return 0;
            }
            is_forward_sweep = !is_forward_sweep;
            old_number_of_crossings = crossings_in_graph;
            self.sweep_reducing_crossings(index, is_forward_sweep, false);
            crossings_in_graph = self.count_current_number_of_crossings(index);
            if trace {
                eprintln!(
                    "crossmin: with_counter sweep done old={} new={}",
                    old_number_of_crossings, crossings_in_graph
                );
            }
            if old_number_of_crossings <= crossings_in_graph {
                break;
            }
        }
        old_number_of_crossings
    }

    fn minimize_crossings_node_port_order_with_counter(&mut self, index: usize) -> f64 {
        let trace = ElkTrace::global().crossmin;
        let mut is_forward_sweep = self.next_boolean_for_graph(index);

        let initial_crossings = self.count_current_number_of_crossings_node_port_order(index);
        if trace {
            eprintln!(
                "crossmin: node_port_with_counter initial_crossings={}",
                initial_crossings
            );
        }
        let try_initial = self
            .graph_info_holders
            .get(index)
            .map(|g| g.first_try_with_initial_order())
            .unwrap_or(false);
        // Java: if (initialCrossings == 0 && FIRST_TRY_WITH_INITIAL_ORDER) { return 0; }
        if initial_crossings == 0.0 && try_initial {
            return 0.0;
        }

        let (first_try, second_try, model_order) = {
            let graph_data = &self.graph_info_holders[index];
            (
                graph_data.first_try_with_initial_order(),
                graph_data.second_try_with_initial_order(),
                graph_data.consider_model_order_strategy(),
            )
        };
        let use_initial = (first_try || second_try) && model_order != OrderingStrategy::None;
        if !use_initial {
            self.prepare_cross_minimizer(index);
            let graph_data = &mut self.graph_info_holders[index];
            graph_data.set_first_layer_order(is_forward_sweep);
            self.mark_graph_dirty_for_crossing_count(index);
        } else {
            is_forward_sweep = first_try;
        }

        self.sweep_reducing_crossings(index, is_forward_sweep, true);
        if trace {
            eprintln!("crossmin: node_port_with_counter after first sweep");
        }

        {
            let graph_data = &mut self.graph_info_holders[index];
            if graph_data.second_try_with_initial_order() {
                graph_data.set_second_try_with_initial_order(false);
            }
            if graph_data.first_try_with_initial_order() {
                graph_data.set_first_try_with_initial_order(false);
                graph_data.set_second_try_with_initial_order(true);
            }
        }

        let mut crossings_in_graph = self.count_current_number_of_crossings_node_port_order(index);
        if trace {
            eprintln!(
                "crossmin: node_port_with_counter crossings_in_graph={}",
                crossings_in_graph
            );
        }
        let mut old_number_of_crossings;
        loop {
            self.set_currently_best_node_orders();
            if crossings_in_graph == 0.0 {
                return 0.0;
            }
            is_forward_sweep = !is_forward_sweep;
            old_number_of_crossings = crossings_in_graph;
            self.sweep_reducing_crossings(index, is_forward_sweep, false);
            crossings_in_graph = self.count_current_number_of_crossings_node_port_order(index);
            if trace {
                eprintln!(
                    "crossmin: node_port_with_counter sweep done old={} new={}",
                    old_number_of_crossings, crossings_in_graph
                );
            }
            if old_number_of_crossings <= crossings_in_graph {
                break;
            }
        }
        old_number_of_crossings
    }

    fn count_model_order_node_changes(
        &self,
        options: &ModelOrderGraphOptions,
        layers: &[Vec<LNodeRef>],
        strategy: OrderingStrategy,
        group_strategy: GroupOrderStrategy,
    ) -> i32 {
        let mut previous_layer_index: Option<usize> = None;
        let mut wrong_model_order = 0;
        let mut active_indices = Vec::new();
        let mut comp = ModelOrderNodeComparator::new(
            options.clone(),
            Vec::new(),
            strategy,
            LongEdgeOrderingStrategy::Equal,
            group_strategy,
            false,
        );
        for (layer_index, layer) in layers.iter().enumerate() {
            // Java: `previousLayer == -1 ? layers[0] : layers[previousLayer]`.
            let prev_layer = layers[previous_layer_index.unwrap_or(0)].as_slice();
            comp.reset_for_previous_layer_slice(prev_layer);
            active_indices.clear();
            for (index, node) in layer.iter().enumerate() {
                let has_model_order = {
                    let node_guard = node.lock();
                    node_guard.get_property(InternalProperties::MODEL_ORDER)
                        .is_some()
                };
                if has_model_order {
                    active_indices.push(index);
                }
            }
            for (active_pos, &i) in active_indices.iter().enumerate() {
                for &j in active_indices.iter().skip(active_pos + 1) {
                    if comp.compare(&layer[i], &layer[j]) > 0 {
                        wrong_model_order += 1;
                    }
                }
            }
            previous_layer_index = Some(layer_index);
        }
        wrong_model_order
    }

    fn count_model_order_port_changes(
        &self,
        options: &ModelOrderGraphOptions,
        layers: &[Vec<LNodeRef>],
        strategy: OrderingStrategy,
        port_model_order: bool,
        group_strategy: GroupOrderStrategy,
    ) -> i32 {
        let _ = group_strategy;
        let mut previous_layer_index: Option<usize> = None;
        let mut wrong_model_order = 0;
        let mut comp = ModelOrderPortComparator::new(
            options.clone(),
            Vec::new(),
            strategy,
            None,
            port_model_order,
        );
        for (layer_index, layer) in layers.iter().enumerate() {
            // Java: `previousLayer == -1 ? layers[0] : layers[previousLayer]`.
            let prev_layer = layers[previous_layer_index.unwrap_or(0)].as_slice();
            comp.reset_for_previous_layer_slice(prev_layer);
            for node in layer {
                // Java builds a comparator, and so runs the preprocessing, for every node.
                let long_edge_targets =
                    SortByInputModelProcessor::long_edge_target_node_preprocessing(node);
                let ports = {
                    let node_guard = node.lock();
                    if node_guard.ports().len() < 2 {
                        continue;
                    }
                    node_guard.ports().clone()
                };
                comp.reset_for_node_target_model_order(Some(long_edge_targets));
                for i in 0..ports.len() {
                    for j in (i + 1)..ports.len() {
                        if comp.compare(&ports[i], &ports[j]) > 0 {
                            wrong_model_order += 1;
                        }
                    }
                }
            }
            previous_layer_index = Some(layer_index);
        }
        wrong_model_order
    }

    fn count_current_number_of_crossings(&mut self, start_index: usize) -> i32 {
        let trace = ElkTrace::global().crossmin_timing;
        let start = if trace {
            Some(std::time::Instant::now())
        } else {
            None
        };

        if self.cached_crossings_by_graph.len() != self.graph_info_holders.len() {
            self.cached_crossings_by_graph = vec![None; self.graph_info_holders.len()];
            self.graphs_dirty_for_crossing_count.clear();
        }

        let mut total_crossings = 0;
        let mut stack = std::mem::take(&mut self.crossing_count_stack);
        let mut visited = std::mem::take(&mut self.crossing_count_visited);
        let mut child_indices = std::mem::take(&mut self.crossing_count_child_indices);
        stack.clear();
        visited.clear();
        child_indices.clear();
        stack.push_back(start_index);
        while let Some(index) = stack.pop_back() {
            visited.push(index);
            let needs_recompute = self
                .cached_crossings_by_graph
                .get(index)
                .and_then(|value| *value)
                .is_none()
                || self.graphs_dirty_for_crossing_count.contains(&index);
            if needs_recompute {
                let crossings = {
                    let graph_data = &mut self.graph_info_holders[index];
                    graph_data.count_current_crossings()
                };
                self.cached_crossings_by_graph[index] = Some(crossings);
            }
            let crossings = self.cached_crossings_by_graph[index].unwrap_or(0);
            total_crossings += crossings;
            self.collect_child_graph_indices(index, &mut child_indices);
            for &child_index in &child_indices {
                if !self.graph_info_holders[child_index].dont_sweep_into() {
                    stack.push_back(child_index);
                }
            }
        }
        for index in visited.drain(..) {
            self.graphs_dirty_for_crossing_count.remove(&index);
        }
        stack.clear();
        visited.clear();
        child_indices.clear();
        self.crossing_count_stack = stack;
        self.crossing_count_visited = visited;
        self.crossing_count_child_indices = child_indices;
        if let Some(start) = start {
            eprintln!(
                "crossmin: count_crossings index={} total={} took {} ms",
                start_index,
                total_crossings,
                start.elapsed().as_millis()
            );
        }
        total_crossings
    }

    fn count_current_number_of_crossings_node_port_order(&mut self, start_index: usize) -> f64 {
        let trace = ElkTrace::global().crossmin_timing;
        let start = if trace {
            Some(std::time::Instant::now())
        } else {
            None
        };
        let mut total_crossings = 0.0;
        // Match Java's implementation details for parity:
        // - Use the root graph's model-order settings for all counted layers.
        // - Recurse into children with plain crossing count (without model-order influence).
        let (
            root_model_order_options,
            root_model_order_strategy,
            root_group_strategy,
            root_port_model_order,
            root_node_influence,
            root_port_influence,
        ) = {
            let graph_data = &self.graph_info_holders[start_index];
            (
                graph_data.model_order_options().clone(),
                graph_data.consider_model_order_strategy(),
                graph_data.group_order_strategy(),
                graph_data.port_model_order(),
                graph_data.node_influence(),
                graph_data.port_influence(),
            )
        };
        let crossings = self.count_current_number_of_crossings(start_index) as f64;
        let mut model_order_influence = 0.0;
        if root_model_order_strategy != OrderingStrategy::None {
            let order = self.graph_info_holders[start_index].current_node_order();
            model_order_influence += root_node_influence
                * self.count_model_order_node_changes(
                    &root_model_order_options,
                    order,
                    root_model_order_strategy,
                    root_group_strategy,
                ) as f64;
            model_order_influence += root_port_influence
                * self.count_model_order_port_changes(
                    &root_model_order_options,
                    order,
                    root_model_order_strategy,
                    root_port_model_order,
                    root_group_strategy,
                ) as f64;
        }
        total_crossings += crossings + model_order_influence;
        if let Some(start) = start {
            eprintln!(
                "crossmin: count_crossings_node_port index={} total={} took {} ms",
                start_index,
                total_crossings,
                start.elapsed().as_millis()
            );
        }
        total_crossings
    }

    fn sweep_reducing_crossings(&mut self, index: usize, forward: bool, first_sweep: bool) -> bool {
        let trace = ElkTrace::global().crossmin;
        let length = self.graph_info_holders[index].current_node_order().len();
        if length == 0 {
            return false;
        }
        self.prepare_cross_minimizer(index);
        let timing = ElkTrace::global().crossmin_timing;
        let mut improved = {
            let graph_data = &mut self.graph_info_holders[index];
            if trace {
                eprintln!(
                    "crossmin: distribute_ports layer={} forward={} first={}",
                    first_index(forward, length),
                    forward,
                    first_sweep
                );
            }
            let start = if timing {
                Some(std::time::Instant::now())
            } else {
                None
            };
            let improved =
                graph_data.distribute_ports_while_sweeping(first_index(forward, length), forward);
            if let Some(start) = start {
                eprintln!(
                    "crossmin: distribute_ports layer={} done in {} ms",
                    first_index(forward, length),
                    start.elapsed().as_millis()
                );
            }
            improved
        };
        if trace {
            let order = self.graph_info_holders[index].current_node_order();
            let first = first_index(forward, length);
            eprintln!(
                "crossmin: sweep layer={} order=[{}]",
                first,
                format_layer_nodes(&order[first])
            );
        }
        let has_children = !self.graph_info_holders[index].child_graphs().is_empty();
        let mut hierarchical_targets = Vec::new();
        if has_children {
            let order = self.graph_info_holders[index].current_node_order();
            collect_hierarchical_targets(
                &order[first_index(forward, length)],
                &mut hierarchical_targets,
            );
            let start = if timing {
                Some(std::time::Instant::now())
            } else {
                None
            };
            improved |= self.sweep_in_hierarchical_nodes(&hierarchical_targets, forward, first_sweep);
            if let Some(start) = start {
                eprintln!(
                    "crossmin: sweep_in_hierarchical_nodes layer={} done in {} ms",
                    first_index(forward, length),
                    start.elapsed().as_millis()
                );
            }
        }

        let mut i = first_free(forward, length);
        while is_not_end(length, i, forward) {
            let i_usize = i as usize;
            let allow_first_sweep = {
                let graph_data = &self.graph_info_holders[index];
                let first_try = graph_data.first_try_with_initial_order();
                let second_try = graph_data.second_try_with_initial_order();
                first_sweep && !first_try && !second_try
            };

            self.prepare_cross_minimizer(index);
            {
                let graph_data = &mut self.graph_info_holders[index];
                if trace {
                    eprintln!(
                        "crossmin: minimize layer={} forward={} allow_first={}",
                        i_usize, forward, allow_first_sweep
                    );
                }
                improved |=
                    graph_data.minimize_crossings_on_layer(i_usize, forward, allow_first_sweep);
                if trace {
                    eprintln!(
                        "crossmin: distribute_ports layer={} forward={} first={}",
                        i_usize, forward, first_sweep
                    );
                }
                let start = if timing {
                    Some(std::time::Instant::now())
                } else {
                    None
                };
                let distributed = graph_data.distribute_ports_while_sweeping(i_usize, forward);
                if let Some(start) = start {
                    eprintln!(
                        "crossmin: distribute_ports layer={} done in {} ms",
                        i_usize,
                        start.elapsed().as_millis()
                    );
                }
                improved |= distributed;
            }
            if trace {
                let order = self.graph_info_holders[index].current_node_order();
                eprintln!(
                    "crossmin: sweep layer={} order=[{}]",
                    i_usize,
                    format_layer_nodes(&order[i_usize])
                );
            }
            if has_children {
                let order = self.graph_info_holders[index].current_node_order();
                collect_hierarchical_targets(&order[i_usize], &mut hierarchical_targets);
                let start = if timing {
                    Some(std::time::Instant::now())
                } else {
                    None
                };
                improved |= self.sweep_in_hierarchical_nodes(&hierarchical_targets, forward, first_sweep);
                if let Some(start) = start {
                    eprintln!(
                        "crossmin: sweep_in_hierarchical_nodes layer={} done in {} ms",
                        i_usize,
                        start.elapsed().as_millis()
                    );
                }
            }
            i += next(forward);
        }

        self.graphs_whose_node_order_changed.insert(index);
        self.mark_graph_dirty_for_crossing_count(index);
        improved
    }

    fn sweep_in_hierarchical_nodes(
        &mut self,
        hierarchical_nodes: &[(LNodeRef, usize)],
        is_forward_sweep: bool,
        is_first_sweep: bool,
    ) -> bool {
        let mut improved = false;
        for (node, nested_index) in hierarchical_nodes {
            if !self.graph_info_holders[*nested_index].dont_sweep_into() {
                improved |= self.sweep_in_hierarchical_node(
                    is_forward_sweep,
                    node,
                    *nested_index,
                    is_first_sweep,
                );
            }
        }
        improved
    }

    fn sweep_in_hierarchical_node(
        &mut self,
        is_forward_sweep: bool,
        node: &LNodeRef,
        nested_index: usize,
        is_first_sweep: bool,
    ) -> bool {
        let start_index = {
            let order = self.graph_info_holders[nested_index].current_node_order();
            first_index(is_forward_sweep, order.len())
        };
        // Java reads `nestedGraphNodeOrder[startIndex][0]`, which fails with an
        // `ArrayIndexOutOfBoundsException` when the nested graph has no layers.
        let first_node = self.graph_info_holders[nested_index]
            .current_node_order()
            .get(start_index)
            .unwrap_or_else(|| {
                panic!(
                    "org.eclipse.elk.core.UnsupportedGraphException: The crossing minimization swept into a nested graph without layers."
                )
            })
            .first()
            .cloned();

        if let Some(first_node) = first_node {
            if is_external_port_dummy(&first_node) {
                let sorted = {
                    let order = self.graph_info_holders[nested_index].current_node_order();
                    let layer = &order[start_index];
                    sort_port_dummies_by_port_positions(
                        node,
                        layer,
                        side_opposed_sweep_direction(is_forward_sweep),
                    )
                };
                self.graph_info_holders[nested_index].current_node_order_mut()[start_index] =
                    sorted;
                self.mark_graph_dirty_for_crossing_count(nested_index);
            } else {
                self.prepare_cross_minimizer(nested_index);
                let graph_data = &mut self.graph_info_holders[nested_index];
                graph_data.set_first_layer_order(is_forward_sweep);
                self.mark_graph_dirty_for_crossing_count(nested_index);
            }
        }

        let improved =
            self.sweep_reducing_crossings(nested_index, is_forward_sweep, is_first_sweep);
        if let Some(parent) = self.graph_info_holders[nested_index].parent() {
            sort_ports_by_dummy_positions_in_last_layer(
                self.graph_info_holders[nested_index].current_node_order(),
                &parent,
                is_forward_sweep,
            );
        }

        improved
    }

    fn set_port_order_on_parent_graph(&mut self, index: usize) {
        let has_external_ports = self.graph_info_holders[index].has_external_ports();
        let parent_index = self.graph_info_holders[index].parent_graph_index();
        // Scope the immutable borrow of graph_info_holders[index]
        {
            let holder = &self.graph_info_holders[index];
            let best = holder.best_sweep();
            if !has_external_ports || best.is_none() {
                return;
            }
            let best = best.unwrap();
            let Some(parent) = holder.parent() else {
                return;
            };
            let snapshot = holder.snapshot();
            let nodes = best.node_indices();

            sort_ports_by_dummy_positions_in_last_layer_snap(nodes, &parent, true, snapshot);
            sort_ports_by_dummy_positions_in_last_layer_snap(nodes, &parent, false, snapshot);
            {
                let mut parent_guard = parent.lock();
                parent_guard.set_property(
                    LayeredOptions::PORT_CONSTRAINTS,
                    Some(PortConstraints::FixedOrder),
                );
            };
        }
        if let Some(parent_index) = parent_index {
            self.mark_graph_dirty_for_crossing_count(parent_index);
        }
    }

    fn save_all_node_orders_of_changed_graphs(&mut self) {
        for &index in &self.graphs_whose_node_order_changed {
            self.graph_info_holders[index].update_best_from_currently_best_or_current();
        }
    }

    fn set_currently_best_node_orders(&mut self) {
        for &index in &self.graphs_whose_node_order_changed {
            self.graph_info_holders[index].update_currently_best_from_current();
        }
    }

    fn prepare_cross_minimizer(&mut self, index: usize) {
        // Parent snapshot cloning is only needed for greedy-switch variants.
        if !matches!(
            self.cross_min_type,
            CrossMinType::OneSidedGreedySwitch | CrossMinType::TwoSidedGreedySwitch
        ) {
            return;
        }
        let has_parent = self
            .graph_info_holders
            .get(index)
            .map(|holder| holder.has_parent())
            .unwrap_or(false);
        let parent_snapshot = if has_parent {
            self.parent_snapshot_for(index)
        } else {
            None
        };
        if let Some(graph_data) = self.graph_info_holders.get_mut(index) {
            graph_data.update_greedy_context(parent_snapshot);
        }
    }

    fn parent_snapshot_for(
        &self,
        index: usize,
    ) -> Option<(Vec<Vec<LNodeRef>>, SharedPortPositions, LNodeRef)> {
        let parent_index = self.graph_info_holders.get(index)?.parent_graph_index()?;
        let parent = self.graph_info_holders.get(parent_index)?;
        let parent_node = self.graph_info_holders.get(index)?.parent()?;
        Some((
            parent.current_node_order().clone(),
            parent.port_positions().clone(),
            parent_node,
        ))
    }

    fn collect_child_graph_indices(&self, index: usize, out: &mut Vec<usize>) {
        out.clear();
        for child in self.graph_info_holders[index].child_graphs() {
            if let Some(child_index) = graph_id(child) {
                out.push(child_index);
            }
        }
    }

    #[allow(dead_code)] // Java parity: used in Java but not yet wired in Rust
    fn has_single_external_port_boundaries(&self, index: usize) -> bool {
        let Some(order) = self
            .graph_info_holders
            .get(index)
            .map(|holder| holder.current_node_order())
        else {
            return false;
        };
        if order.len() < 5 {
            return false;
        }
        let (Some(first_layer), Some(last_layer)) = (order.first(), order.last()) else {
            return false;
        };
        if first_layer.len() != 1 || last_layer.len() != 1 {
            return false;
        }
        is_external_port_dummy(&first_layer[0]) && is_external_port_dummy(&last_layer[0])
    }

    fn reset_random_for_all_graphs(&mut self) {
        if ElkTrace::global().crossmin {
            eprintln!("crossmin: reset_random_for_all_graphs");
        }
        // Java only resets the shared random object, NOT individual heuristic seeds
        self.random.set_seed(self.random_seed);
    }

    fn next_boolean_for_graph(&mut self, _index: usize) -> bool {
        if let Some(force) = ElkTrace::global().debug_crossmin_force_sweep.as_deref() {
            match force {
                "forward" => return true,
                "backward" => return false,
                _ => {}
            }
        }
        // Java uses the shared LayerSweepCrossingMinimizer random directly for sweep direction.
        let v = self.random.next_boolean();
        random_trace::trace_next_boolean(v, "crossing_min::sweep_direction")
    }

    fn initialize(&mut self, root_graph: &LGraphRef, root_graph_guard: &mut LGraph) -> Vec<usize> {
        self.graph_info_holders.clear();
        self.graphs_whose_node_order_changed.clear();
        self.graphs_dirty_for_crossing_count.clear();
        self.cached_crossings_by_graph.clear();
        let trace = ElkTrace::global().crossmin;

        self.random = root_graph_guard
            .get_property(InternalProperties::RANDOM)
            .unwrap_or_default();
        // Reset the random-trace counter at the start of each new graph layout.
        random_trace::reset_counter();
        let raw_seed = self.random.next_long();
        self.random_seed =
            random_trace::trace_next_long(raw_seed, "graph_info_holder::initialize") as u64;
        if trace {
            eprintln!(
                "crossmin:init root_ptr={:p} random_seed={}",
                Arc::as_ptr(root_graph),
                self.random_seed as i64
            );
            eprintln!(
                "[CROSSMIN] initialize: random_seed={} (i64={})",
                self.random_seed,
                self.random_seed as i64
            );
        }

        let mut graphs_to_sweep_on: Vec<usize> = Vec::new();
        let mut queue: VecDeque<LGraphRef> = VecDeque::new();
        queue.push_back(root_graph.clone());

        while let Some(graph) = queue.pop_front() {
            let index = self.graph_info_holders.len();
            if trace {
                eprintln!("crossmin:init graph {}", index);
            }
            if Arc::ptr_eq(&graph, root_graph) {
                root_graph_guard.graph_element().id = index as i32;
            } else {
                let mut graph_guard = graph.lock();
                graph_guard.graph_element().id = index as i32;
            }
            let mut g_data = if Arc::ptr_eq(&graph, root_graph) {
                GraphInfoHolder::new_with_graph(
                    graph.clone(),
                    root_graph_guard,
                    self.cross_min_type,
                    &mut self.random,
                )
            } else {
                GraphInfoHolder::new(graph.clone(), self.cross_min_type)
            };
            // Java keeps `FIRST_TRY_WITH_INITIAL_ORDER` on the graph, so a crossing minimizer
            // starts with the value that the one before it left there: the greedy switch
            // processor with the value of the crossing minimization phase.
            let try_with_initial_order = if Arc::ptr_eq(&graph, root_graph) {
                root_graph_guard.get_property(InternalProperties::FIRST_TRY_WITH_INITIAL_ORDER)
            } else {
                graph
                    .lock()
                    .get_property(InternalProperties::FIRST_TRY_WITH_INITIAL_ORDER)
            };
            g_data.set_first_try_with_initial_order(try_with_initial_order.unwrap_or(false));
            if ElkTrace::global().crossmin_stats {
                Self::log_graph_stats(index, &g_data);
            }
            let parent_index = g_data.parent_graph_ref().and_then(|parent_graph| {
                self.graph_info_holders
                    .iter()
                    .position(|holder| Arc::ptr_eq(holder.l_graph(), parent_graph))
            });
            g_data.set_parent_graph_index(parent_index);
            if trace {
                eprintln!(
                    "crossmin:init graph {} child_graphs={}",
                    index,
                    g_data.child_graphs().len()
                );
            }
            for child_graph in g_data.child_graphs().iter().cloned() {
                queue.push_back(child_graph);
            }
            self.graph_info_holders.push(g_data);
            if self.graph_info_holders[index].dont_sweep_into() {
                graphs_to_sweep_on.insert(0, index);
            }
        }

        graphs_to_sweep_on
    }

    fn log_graph_stats(index: usize, holder: &GraphInfoHolder) {
        let layers = holder.current_node_order();
        let layer_count = layers.len();
        let node_count: usize = layers.iter().map(|layer| layer.len()).sum();
        let mut port_count = 0usize;
        let mut edges: HashSet<usize> = HashSet::new();

        for layer in layers {
            for node in layer {
                let ports = node
                    .lock().ports().clone();
                port_count += ports.len();
                for port in ports {
                    let connected = port
                        .lock().connected_edges().clone();
                    for edge in connected {
                        edges.insert(Arc::as_ptr(&edge) as usize);
                    }
                }
            }
        }

        eprintln!(
            "crossmin: graph_stats index={} layers={} nodes={} ports={} edges={}",
            index,
            layer_count,
            node_count,
            port_count,
            edges.len()
        );
    }

    fn transfer_node_and_port_orders_to_graph(
        &mut self,
        root_graph: &LGraphRef,
        root_graph_guard: &mut LGraph,
    ) {
        for graph_data in &self.graph_info_holders {
            if let Some(best_sweep) = graph_data.best_sweep() {
                let snapshot = graph_data.snapshot();
                if Arc::ptr_eq(graph_data.l_graph(), root_graph) {
                    best_sweep.transfer_node_and_port_orders_to_graph_guard(root_graph_guard, true, snapshot);
                } else {
                    best_sweep.transfer_node_and_port_orders_to_graph(graph_data.l_graph(), true, snapshot);
                }
            }
        }
    }
}

impl LayerSweepCrossingMinimizer {
    /// Writes `FIRST_TRY_WITH_INITIAL_ORDER` back to the graphs, where Java keeps it. See
    /// `initialize`.
    fn keep_try_with_initial_order_on_graphs(
        &self,
        root_graph: &LGraphRef,
        root_graph_guard: &mut LGraph,
    ) {
        for graph_data in &self.graph_info_holders {
            let value = Some(graph_data.first_try_with_initial_order());
            if Arc::ptr_eq(graph_data.l_graph(), root_graph) {
                root_graph_guard
                    .set_property(InternalProperties::FIRST_TRY_WITH_INITIAL_ORDER, value);
            } else {
                graph_data
                    .l_graph()
                    .lock()
                    .set_property(InternalProperties::FIRST_TRY_WITH_INITIAL_ORDER, value);
            }
        }
    }
}

impl Default for LayerSweepCrossingMinimizer {
    fn default() -> Self {
        LayerSweepCrossingMinimizer::new(CrossMinType::Barycenter)
    }
}

static INTERMEDIATE_PROCESSING_CONFIGURATION: LazyLock<
    LayoutProcessorConfiguration<LayeredPhases, LGraph>,
> = LazyLock::new(|| {
    let mut config = LayoutProcessorConfiguration::create();
    config
        .add_before(
            LayeredPhases::P3NodeOrdering,
            Arc::new(IntermediateProcessorStrategy::LongEdgeSplitter),
        )
        .add_before(
            LayeredPhases::P4NodePlacement,
            Arc::new(IntermediateProcessorStrategy::InLayerConstraintProcessor),
        )
        .after(LayeredPhases::P5EdgeRouting)
        .add(Arc::new(IntermediateProcessorStrategy::LongEdgeJoiner));
    config
});

impl LayerSweepCrossingMinimizer {
    fn process_graph(&mut self, graph: &mut LGraph, monitor: &mut dyn IElkProgressMonitor) {
        monitor.begin(
            &format!("Minimize Crossings {:?}", self.cross_min_type),
            1.0,
        );
        let trace = ElkTrace::global().crossmin;
        if trace {
            eprintln!("crossmin: start");
        }
        if !ElkReflect::has_clone::<Vec<LNodeRef>>() {
            ElkReflect::register_default_clone::<Vec<LNodeRef>>();
        }

        let empty_graph = graph.layers().is_empty()
            || graph.layers().iter().all(|layer| {
                let layer_guard = layer.lock();
                layer_guard.nodes().is_empty()
            });
        if trace {
            eprintln!("crossmin: empty_graph={}", empty_graph);
        }
        let single_node = graph.layers().len() == 1
            && graph
                .layers()
                .first()
                .map(|layer| {
                    let layer_guard = layer.lock();
                    layer_guard.nodes().len()
                })
                .unwrap_or(0)
                == 1;
        if trace {
            eprintln!("crossmin: single_node={}", single_node);
        }
        let hierarchical_layout = graph
            .get_property(LayeredOptions::HIERARCHY_HANDLING)
            .unwrap_or(HierarchyHandling::Inherit)
            == HierarchyHandling::IncludeChildren;
        if trace {
            eprintln!("crossmin: hierarchical_layout={}", hierarchical_layout);
        }

        if empty_graph || (single_node && !hierarchical_layout) {
            monitor.done();
            return;
        }

        let root_graph = match root_graph_ref(graph) {
            Some(graph_ref) => graph_ref,
            None => {
                monitor.done();
                return;
            }
        };

        let graphs_to_sweep_on = self.initialize(&root_graph, graph);
        if graphs_to_sweep_on.is_empty() {
            monitor.done();
            return;
        }
        if trace {
            eprintln!(
                "crossmin: graphs={}, sweep_targets={:?}",
                self.graph_info_holders.len(),
                graphs_to_sweep_on
            );
            // Trace 1: layer structure at start of process()
            for (gi, holder) in self.graph_info_holders.iter().enumerate() {
                let order = holder.current_node_order();
                eprintln!("[CROSSMIN] process: graph={} layers={}", gi, order.len());
                for (li, layer) in order.iter().enumerate() {
                    let node_ids: Vec<String> = layer
                        .iter()
                        .map(|n| {
                            {
                                let mut g = n.lock();
                                format!("id:{}", g.shape().graph_element().id)
                            }
                        })
                        .collect();
                    eprintln!(
                        "[CROSSMIN] process: graph={} layer={} nodes={} ids=[{}]",
                        gi,
                        li,
                        layer.len(),
                        node_ids.join(", ")
                    );
                }
            }
        }
        let method = self.choose_minimizing_method(graphs_to_sweep_on[0]);
        if trace {
            eprintln!("crossmin: method={:?}", method);
        }
        self.minimize_crossings(&graphs_to_sweep_on, method);
        if trace {
            eprintln!("crossmin: minimize_crossings done");
        }
        self.transfer_node_and_port_orders_to_graph(&root_graph, graph);
        if trace {
            eprintln!("crossmin: transfer done");
        }
        self.keep_try_with_initial_order_on_graphs(&root_graph, graph);

        monitor.done();
    }
}

impl ILayoutPhase<LayeredPhases, LGraph> for LayerSweepCrossingMinimizer {
    fn process(&mut self, graph: &mut LGraph, monitor: &mut dyn IElkProgressMonitor) {
        // Processors are cached in graph properties. Keep graph-owning state local
        // so it is released on normal return, early return, and unwinding.
        let mut run = Self::new(self.cross_min_type);
        run.process_graph(graph, monitor);
    }

    fn get_layout_processor_configuration(
        &self,
        _graph: &LGraph,
    ) -> Option<LayoutProcessorConfiguration<LayeredPhases, LGraph>> {
        let mut config =
            LayoutProcessorConfiguration::create_from(&INTERMEDIATE_PROCESSING_CONFIGURATION);
        config.add_before(
            LayeredPhases::P3NodeOrdering,
            Arc::new(IntermediateProcessorStrategy::PortListSorter),
        );
        Some(config)
    }

    fn is_hierarchy_aware(&self) -> bool {
        true
    }
}

fn first_index(is_forward: bool, length: usize) -> usize {
    if is_forward {
        0
    } else {
        length.saturating_sub(1)
    }
}

fn end_index(is_forward: bool, length: usize) -> usize {
    if is_forward {
        length.saturating_sub(1)
    } else {
        0
    }
}

fn first_free(is_forward: bool, length: usize) -> isize {
    if is_forward {
        1
    } else {
        length as isize - 2
    }
}

fn next(is_forward: bool) -> isize {
    if is_forward {
        1
    } else {
        -1
    }
}

fn is_not_end(length: usize, index: isize, is_forward: bool) -> bool {
    if is_forward {
        index < length as isize
    } else {
        index >= 0
    }
}

fn side_opposed_sweep_direction(is_forward: bool) -> PortSide {
    if is_forward {
        PortSide::West
    } else {
        PortSide::East
    }
}

fn is_external_port_dummy(node: &LNodeRef) -> bool {
    let node_guard = node.lock();
    node_guard.node_type() == NodeType::ExternalPort
}

fn is_hierarchical(port: &LPortRef) -> bool {
    let port_guard = port.lock();
    port_guard.get_property(InternalProperties::INSIDE_CONNECTIONS)
        .unwrap_or(false)
}

fn origin_port(node: &LNodeRef) -> Option<LPortRef> {
    let node_guard = node.lock();
    node_guard.get_property(InternalProperties::ORIGIN)
        .and_then(|origin| match origin {
            crate::org::eclipse::elk::alg::layered::options::Origin::LPort(port) => Some(port),
            _ => None,
        })
}

fn dummy_node_for(port: &LPortRef) -> Option<LNodeRef> {
    let port_guard = port.lock();
    port_guard.get_property(InternalProperties::PORT_DUMMY).and_then(|value| value.upgrade())
}

fn is_on_end_of_sweep_side(port: &LPortRef, on_right_most_layer: bool) -> bool {
    let side = port
        .lock().side();
    if on_right_most_layer {
        side == PortSide::East
    } else {
        side == PortSide::West
    }
}

fn sort_ports_by_dummy_positions_in_last_layer(
    node_order: &[Vec<LNodeRef>],
    parent: &LNodeRef,
    on_right_most_layer: bool,
) {
    let end_index = end_index(on_right_most_layer, node_order.len());
    let last_layer = match node_order.get(end_index) {
        Some(layer) => layer,
        None => return,
    };
    let mut j = first_index(on_right_most_layer, last_layer.len());
    if last_layer.is_empty() || !is_external_port_dummy(&last_layer[j]) {
        return;
    }

    {
        let mut parent_guard = parent.lock();
        let ports = parent_guard.ports_mut();
        for i in 0..ports.len() {
            let port = ports.get(i).cloned();
            let Some(port) = port else {
                continue;
            };
            if is_on_end_of_sweep_side(&port, on_right_most_layer) && is_hierarchical(&port) {
                if let Some(origin) = origin_port(&last_layer[j]) {
                    ports[i] = origin;
                    j = ((j as isize) + next(on_right_most_layer)) as usize;
                }
            }
        }
    }
}

/// Snapshot-based variant of [`sort_ports_by_dummy_positions_in_last_layer`]
/// that takes `&[Vec<u32>]` (flat node indices) instead of `&[Vec<LNodeRef>]`.
fn sort_ports_by_dummy_positions_in_last_layer_snap(
    node_order: &[Vec<u32>],
    parent: &LNodeRef,
    on_right_most_layer: bool,
    snapshot: &CrossMinSnapshot,
) {
    let end_index = end_index(on_right_most_layer, node_order.len());
    let last_layer = match node_order.get(end_index) {
        Some(layer) => layer,
        None => return,
    };
    let mut j = first_index(on_right_most_layer, last_layer.len());
    if last_layer.is_empty()
        || snapshot.node_type_of(last_layer[j]) != NodeType::ExternalPort
    {
        return;
    }

    {
        let mut parent_guard = parent.lock();
        let ports = parent_guard.ports_mut();
        for i in 0..ports.len() {
            let port = ports.get(i).cloned();
            let Some(port) = port else {
                continue;
            };
            if is_on_end_of_sweep_side(&port, on_right_most_layer) && is_hierarchical(&port) {
                let node_ref = snapshot.node_ref(last_layer[j]);
                if let Some(origin) = origin_port(node_ref) {
                    ports[i] = origin;
                    j = ((j as isize) + next(on_right_most_layer)) as usize;
                }
            }
        }
    }
}

fn sort_port_dummies_by_port_positions(
    parent_node: &LNodeRef,
    layer_close_to_edge: &[LNodeRef],
    side: PortSide,
) -> Vec<LNodeRef> {
    let ports = in_north_south_east_west_order(parent_node, side);
    let mut sorted_dummies: Vec<LNodeRef> = Vec::with_capacity(layer_close_to_edge.len());
    for port in ports {
        if is_hierarchical(&port) {
            if let Some(dummy) = dummy_node_for(&port) {
                sorted_dummies.push(dummy);
            }
        }
    }
    if sorted_dummies.len() < layer_close_to_edge.len() {
        panic!(
            "Expected {} hierarchical ports, but found only {}.",
            layer_close_to_edge.len(),
            sorted_dummies.len()
        );
    }
    sorted_dummies
}

fn graph_id(graph: &LGraphRef) -> Option<usize> {
    let mut graph_guard = graph.lock();
    Some(graph_guard.graph_element().id as usize)
}

fn collect_hierarchical_targets(layer: &[LNodeRef], out: &mut Vec<(LNodeRef, usize)>) {
    out.clear();
    for node in layer {
        let Some(nested_graph) = node
            .lock().nested_graph()
        else {
            continue;
        };
        let Some(nested_index) = graph_id(&nested_graph) else {
            continue;
        };
        out.push((node.clone(), nested_index));
    }
}

fn root_graph_ref(graph: &mut LGraph) -> Option<LGraphRef> {
    if let Some(layer) = graph.layers().first() {
        {
            let layer_guard = layer.lock();
            return layer_guard.graph();
        }
    }
    if let Some(node) = graph.layerless_nodes().first() {
        {
            let node_guard = node.lock();
            return node_guard.graph();
        }
    }
    None
}

fn format_layer_nodes(layer: &[LNodeRef]) -> String {
    layer
        .iter()
        .map(|node| {
            let guard = node.lock();
            guard.to_string()
        })
        .collect::<Vec<_>>()
        .join(", ")
}
