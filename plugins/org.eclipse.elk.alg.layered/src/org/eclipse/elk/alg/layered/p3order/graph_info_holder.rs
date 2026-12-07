use std::sync::Arc;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::elk_mutex::Mutex;

use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

use org_eclipse_elk_core::org::eclipse::elk::core::util::{EnumSet, Random};
use crate::org::eclipse::elk::alg::layered::p3order::random_trace;

use crate::org::eclipse::elk::alg::layered::graph::{ArenaSync, LGraph, LGraphRef, LNodeRef};
use crate::org::eclipse::elk::alg::layered::intermediate::greedyswitch::greedy_switch_heuristic::GreedySwitchHeuristic;
use crate::org::eclipse::elk::alg::layered::intermediate::ModelOrderGraphOptions;
use crate::org::eclipse::elk::alg::layered::options::{
    GraphProperties, GroupOrderStrategy, InternalProperties, LayeredOptions, OrderingStrategy,
};
use crate::org::eclipse::elk::alg::layered::p3order::barycenter_heuristic::BarycenterHeuristic;
use crate::org::eclipse::elk::alg::layered::p3order::barycenter_port_distributor::BarycenterPortDistributor;
use crate::org::eclipse::elk::alg::layered::p3order::counting::SharedPortPositions;
use crate::org::eclipse::elk::alg::layered::p3order::counting::{
    init_initializables, AllCrossingsCounter, IInitializable,
};
use crate::org::eclipse::elk::alg::layered::p3order::cross_min_snapshot::CrossMinSnapshot;
use crate::org::eclipse::elk::alg::layered::p3order::forster_constraint_resolver::ForsterConstraintResolver;
use crate::org::eclipse::elk::alg::layered::p3order::i_crossing_minimization_heuristic::ICrossingMinimizationHeuristic;
use crate::org::eclipse::elk::alg::layered::p3order::i_sweep_port_distributor::ISweepPortDistributor;
use crate::org::eclipse::elk::alg::layered::p3order::layer_sweep_crossing_minimizer::CrossMinType;
use crate::org::eclipse::elk::alg::layered::p3order::layer_sweep_type_decider::LayerSweepTypeDecider;
use crate::org::eclipse::elk::alg::layered::p3order::median_heuristic::MedianHeuristic;
use crate::org::eclipse::elk::alg::layered::p3order::model_order_barycenter_heuristic::ModelOrderBarycenterHeuristic;
use crate::org::eclipse::elk::alg::layered::p3order::sweep_copy::SweepCopy;
use crate::org::eclipse::elk::alg::layered::p3order::{
    GreedyPortDistributor, LayerTotalPortDistributor, NodeRelativePortDistributor,
};

pub struct GraphInfoHolder {
    l_graph: LGraphRef,
    // Present for unconstrained flat barycenter sweeps. Sort permutations
    // update the indices and the public reference view together.
    indexed_order: Option<Vec<Vec<u32>>>,
    current_node_order: Vec<Vec<LNodeRef>>,
    currently_best_node_and_port_order: Option<SweepCopy>,
    best_node_and_port_order: Option<SweepCopy>,
    /// Java `portPositions`: the array of the parent counters of the nested graphs'
    /// `SwitchDecider`s.
    port_positions: SharedPortPositions,
    use_bottom_up: bool,
    child_graphs: Vec<LGraphRef>,
    has_external_ports: bool,
    has_parent: bool,
    parent_graph_ref: Option<LGraphRef>,
    parent_graph_index: Option<usize>,
    parent_node: Option<LNodeRef>,
    cross_minimizer: Box<dyn ICrossingMinimizationHeuristic>,
    port_distributor: Box<dyn ISweepPortDistributor>,
    crossings_counter: AllCrossingsCounter,
    n_ports: usize,
    consider_model_order_strategy: OrderingStrategy,
    group_order_strategy: GroupOrderStrategy,
    model_order_options: ModelOrderGraphOptions,
    port_model_order: bool,
    node_influence: f64,
    port_influence: f64,
    thoroughness: i32,
    random: Random,
    /// Java keeps `FIRST_TRY_WITH_INITIAL_ORDER` and `SECOND_TRY_WITH_INITIAL_ORDER` on
    /// the graph. Both properties are declared with the id `firstTryWithInitialOrder`,
    /// and Java properties are equal by id, so they are one value: a write to either
    /// name changes what both names read. The second try that keeps the initial order
    /// therefore never runs in Java, and this field is that one value.
    try_with_initial_order: bool,
    snapshot: Arc<CrossMinSnapshot>,
    arena_sync: Option<Arc<ArenaSync>>,
}

impl GraphInfoHolder {
    pub fn new(graph: LGraphRef, cross_min_type: CrossMinType) -> Self {
        // Single lock to read all graph properties (was 13 separate locks).
        let (
            current_node_order,
            parent_node,
            graph_properties,
            mut random,
            force_model_order,
            model_order_options,
            constraints_between_non_dummies,
            hierarchical_sweepiness,
            consider_model_order_strategy,
            group_order_strategy,
            port_model_order,
            node_influence,
            port_influence,
            thoroughness,
        ) = {
            let g = graph.lock();            (
                g.to_node_array(),
                g.parent_node(),
                g.get_property(InternalProperties::GRAPH_PROPERTIES)
                    .unwrap_or_default(),
                g.get_property(InternalProperties::RANDOM)
                    .unwrap_or_default(),
                g.get_property(LayeredOptions::CROSSING_MINIMIZATION_FORCE_NODE_MODEL_ORDER)
                    .unwrap_or(false),
                ModelOrderGraphOptions::of(&g),
                g.get_property(
                    InternalProperties::IN_LAYER_SUCCESSOR_CONSTRAINTS_BETWEEN_NON_DUMMIES,
                )
                .unwrap_or(false),
                g.get_property(LayeredOptions::CROSSING_MINIMIZATION_HIERARCHICAL_SWEEPINESS)
                    .unwrap_or(0.0),
                g.get_property(LayeredOptions::CONSIDER_MODEL_ORDER_STRATEGY)
                    .unwrap_or(OrderingStrategy::None),
                g.get_property(LayeredOptions::GROUP_MODEL_ORDER_CM_GROUP_ORDER_STRATEGY)
                    .unwrap_or(GroupOrderStrategy::OnlyWithinGroup),
                g.get_property(LayeredOptions::CONSIDER_MODEL_ORDER_PORT_MODEL_ORDER)
                    .unwrap_or(false),
                g.get_property(
                    LayeredOptions::CONSIDER_MODEL_ORDER_CROSSING_COUNTER_NODE_INFLUENCE,
                )
                .unwrap_or(0.0),
                g.get_property(
                    LayeredOptions::CONSIDER_MODEL_ORDER_CROSSING_COUNTER_PORT_INFLUENCE,
                )
                .unwrap_or(0.0),
                g.get_property(LayeredOptions::THOROUGHNESS).unwrap_or(1),
            )
        };

        let mut holder = Self::build(
            graph.clone(),
            cross_min_type,
            current_node_order,
            parent_node,
            graph_properties,
            &mut random,
            force_model_order,
            model_order_options,
            constraints_between_non_dummies,
            hierarchical_sweepiness,
            consider_model_order_strategy,
            group_order_strategy,
            port_model_order,
            node_influence,
            port_influence,
            thoroughness,
            false,
        );
        // Graph lock is NOT held here — safe to use from_graph_for_p3.
        // Skip building ArenaSync completely when no P3 subcomponent will read from it.
        let needs_ns_arena = holder.snapshot.has_any_north_south()
            && !(holder.snapshot.deferred_port_sync() && holder.snapshot.ns_metadata_complete());
        let needs_arena = ElkTrace::global().crossmin_timing
            || needs_ns_arena
            || holder.snapshot.has_any_in_layer_constraints()
            || holder.snapshot.has_any_barycenter_associates();
        if needs_arena {
            holder.init_arena_sync(Arc::new(ArenaSync::from_graph_for_p3(&graph)));
        }
        holder
    }

    pub fn new_with_graph(
        graph_ref: LGraphRef,
        graph: &mut LGraph,
        cross_min_type: CrossMinType,
        shared_random: &mut Random,
    ) -> Self {
        let trace = ElkTrace::global().crossmin;
        if trace {
            eprintln!("crossmin: graph_info_holder new_with_graph start");
        }
        let current_node_order = graph.to_node_array();
        if trace {
            eprintln!("crossmin: graph_info_holder new_with_graph node_order");
        }
        let parent_node = graph.parent_node();
        let graph_properties = graph
            .get_property(InternalProperties::GRAPH_PROPERTIES)
            .unwrap_or_default();
        if trace {
            eprintln!("crossmin: graph_info_holder new_with_graph properties");
        }
        let force_model_order = graph
            .get_property(LayeredOptions::CROSSING_MINIMIZATION_FORCE_NODE_MODEL_ORDER)
            .unwrap_or(false);
        let model_order_options = ModelOrderGraphOptions::of(graph);
        let constraints_between_non_dummies = graph
            .get_property(InternalProperties::IN_LAYER_SUCCESSOR_CONSTRAINTS_BETWEEN_NON_DUMMIES)
            .unwrap_or(false);
        let hierarchical_sweepiness = graph
            .get_property(LayeredOptions::CROSSING_MINIMIZATION_HIERARCHICAL_SWEEPINESS)
            .unwrap_or(0.0);
        let consider_model_order_strategy = graph
            .get_property(LayeredOptions::CONSIDER_MODEL_ORDER_STRATEGY)
            .unwrap_or(OrderingStrategy::None);
        let group_order_strategy = graph
            .get_property(LayeredOptions::GROUP_MODEL_ORDER_CM_GROUP_ORDER_STRATEGY)
            .unwrap_or(GroupOrderStrategy::OnlyWithinGroup);
        let port_model_order = graph
            .get_property(LayeredOptions::CONSIDER_MODEL_ORDER_PORT_MODEL_ORDER)
            .unwrap_or(false);
        let node_influence = graph
            .get_property(LayeredOptions::CONSIDER_MODEL_ORDER_CROSSING_COUNTER_NODE_INFLUENCE)
            .unwrap_or(0.0);
        let port_influence = graph
            .get_property(LayeredOptions::CONSIDER_MODEL_ORDER_CROSSING_COUNTER_PORT_INFLUENCE)
            .unwrap_or(0.0);
        let thoroughness = graph
            .get_property(LayeredOptions::THOROUGHNESS)
            .unwrap_or(1);

        let mut holder = Self::build(
            graph_ref,
            cross_min_type,
            current_node_order,
            parent_node,
            graph_properties,
            shared_random,
            force_model_order,
            model_order_options,
            constraints_between_non_dummies,
            hierarchical_sweepiness,
            consider_model_order_strategy,
            group_order_strategy,
            port_model_order,
            node_influence,
            port_influence,
            thoroughness,
            true,
        );
        // Graph is borrowed as &mut LGraph — only build P3 ArenaSync when needed.
        let needs_ns_arena = holder.snapshot.has_any_north_south()
            && !(holder.snapshot.deferred_port_sync() && holder.snapshot.ns_metadata_complete());
        let needs_arena = ElkTrace::global().crossmin_timing
            || needs_ns_arena
            || holder.snapshot.has_any_in_layer_constraints()
            || holder.snapshot.has_any_barycenter_associates();
        if needs_arena {
            holder.init_arena_sync(Arc::new(ArenaSync::from_lgraph_for_p3(graph)));
        }
        holder
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        graph: LGraphRef,
        cross_min_type: CrossMinType,
        current_node_order: Vec<Vec<LNodeRef>>,
        parent_node: Option<LNodeRef>,
        graph_properties: EnumSet<GraphProperties>,
        random: &mut Random,
        force_model_order: bool,
        model_order_options: ModelOrderGraphOptions,
        constraints_between_non_dummies: bool,
        hierarchical_sweepiness: f64,
        consider_model_order_strategy: OrderingStrategy,
        group_order_strategy: GroupOrderStrategy,
        port_model_order: bool,
        node_influence: f64,
        port_influence: f64,
        thoroughness: i32,
        allow_deferred_port_sync: bool,
    ) -> Self {
        let trace = ElkTrace::global().crossmin;
        if trace {
            eprintln!("crossmin: graph_info_holder build start");
        }
        trace_in_layer_constraints(&current_node_order);
        let has_parent = parent_node.is_some();
        let parent_graph_ref = parent_node
            .as_ref()
            .and_then(|node| node.lock().graph());
        // Parent graph indices are resolved by the caller once graph holders are collected.
        let parent_graph_index = None;

        let has_external_ports = graph_properties.contains(&GraphProperties::ExternalPorts);

        let (port_distributor, mut barycenter_port_distributor) =
            create_port_distributors(cross_min_type, random, current_node_order.len());
        if trace {
            eprintln!("crossmin: graph_info_holder port distributors ready");
        }

        let crossings_counter = AllCrossingsCounter::new(&current_node_order);
        if trace {
            eprintln!("crossmin: graph_info_holder crossings counter ready");
        }

        let cross_minimizer: Box<dyn ICrossingMinimizationHeuristic> = match cross_min_type {
            CrossMinType::Barycenter => {
                let resolver = ForsterConstraintResolver::new(
                    &current_node_order,
                    constraints_between_non_dummies,
                );
                let distributor = barycenter_port_distributor
                    .take()
                    .expect("barycenter distributor missing");
                if force_model_order {
                    Box::new(ModelOrderBarycenterHeuristic::new(
                        resolver,
                        distributor,
                        force_model_order,
                        model_order_options.clone(),
                        group_order_strategy,
                    ))
                } else {
                    Box::new(BarycenterHeuristic::new(resolver, distributor))
                }
            }
            CrossMinType::Median => Box::new(MedianHeuristic::new()),
            CrossMinType::OneSidedGreedySwitch | CrossMinType::TwoSidedGreedySwitch => {
                Box::new(GreedySwitchHeuristic::new(cross_min_type, has_parent))
            }
        };
        if trace {
            eprintln!("crossmin: graph_info_holder cross minimizer ready");
        }

        let cross_min_deterministic = cross_minimizer.is_deterministic();
        let mut layer_sweep_type_decider = LayerSweepTypeDecider::new(
            graph.clone(),
            parent_node.clone(),
            has_parent,
            cross_min_deterministic,
        );
        if trace {
            eprintln!("crossmin: graph_info_holder sweep type decider ready");
        }

        // Placeholder snapshot; replaced after init assigns all IDs.
        let empty_snapshot = Arc::new(CrossMinSnapshot::build(&[], 0));

        let mut holder = GraphInfoHolder {
            l_graph: graph,
            current_node_order,
            indexed_order: None,
            currently_best_node_and_port_order: None,
            best_node_and_port_order: None,
            port_positions: SharedPortPositions::default(),
            use_bottom_up: false,
            child_graphs: Vec::new(),
            has_external_ports,
            has_parent,
            parent_graph_ref,
            parent_graph_index,
            parent_node,
            cross_minimizer,
            port_distributor,
            crossings_counter,
            n_ports: 0,
            consider_model_order_strategy,
            group_order_strategy,
            model_order_options,
            port_model_order,
            node_influence,
            port_influence,
            thoroughness,
            random: random.clone(),
            try_with_initial_order: false,
            snapshot: empty_snapshot,
            arena_sync: None,
        };

        let order = holder.current_node_order.clone();
        {
            let mut holder_initializables: [&mut dyn IInitializable; 1] = [&mut holder];
            init_initializables(&mut holder_initializables, &order);
        }
        if trace {
            eprintln!("crossmin: graph_info_holder init holder done");
        }

        let mut initializables: Vec<&mut dyn IInitializable> = vec![
            &mut holder.crossings_counter,
            &mut layer_sweep_type_decider,
            &mut *holder.port_distributor,
            &mut *holder.cross_minimizer,
        ];

        init_initializables(&mut initializables, &order);
        if trace {
            eprintln!("crossmin: graph_info_holder init components done");
        }

        // Build snapshot now that all graph_element().id values are finalized.
        let et = ElkTrace::global();
        let can_defer_base = allow_deferred_port_sync
            && !has_parent
            && cross_min_type == CrossMinType::Barycenter
            && !force_model_order
            && node_influence == 0.0
            && port_influence == 0.0
            && !et.crossmin
            && !et.crossmin_stats
            && !et.crossmin_timing
            && !et.port_ranks
            && !et.crossings_breakdown;
        let mut snapshot =
            CrossMinSnapshot::build_with_options(&order, holder.n_ports, can_defer_base);
        if can_defer_base
            && !snapshot.reads_stale_port_positions()
            && !snapshot.has_any_nested_graph()
            && (!snapshot.has_any_north_south() || snapshot.ns_metadata_complete())
            && (!snapshot.has_any_hyperedges() || snapshot.hyperedges_self_contained())
        {
            snapshot.enable_deferred_port_sync();
        }
        let snapshot = Arc::new(snapshot);
        if trace {
            eprintln!("crossmin: graph_info_holder snapshot built (nodes={}, ports={})",
                snapshot.n_nodes(), snapshot.n_ports());
        }

        if trace {
            eprintln!("crossmin: graph_info_holder arena_sync deferred to caller");
        }

        // Propagate snapshot to components for lock-free ID lookups.
        holder.crossings_counter.set_snapshot(snapshot.clone());
        if let Some(bary) = holder
            .cross_minimizer
            .as_any_mut()
            .downcast_mut::<BarycenterHeuristic>()
        {
            bary.set_snapshot(snapshot.clone());
            if snapshot.deferred_port_sync() && snapshot.has_unique_nodes() {
                let mut next = 0u32;
                holder.indexed_order = Some(order.iter().map(|layer| {
                    let start = next;
                    next += layer.len() as u32;
                    (start..next).collect()
                }).collect());
            }
        }
        if let Some(model_bary) = holder
            .cross_minimizer
            .as_any_mut()
            .downcast_mut::<ModelOrderBarycenterHeuristic>()
        {
            model_bary.set_snapshot(snapshot.clone());
        }

        holder.snapshot = snapshot;

        holder.use_bottom_up =
            layer_sweep_type_decider.use_bottom_up_with_boundary(&order, hierarchical_sweepiness);
        if trace {
            eprintln!(
                "crossmin: graph_info_holder use_bottom_up={}",
                holder.use_bottom_up
            );
        }
        holder.update_greedy_context(None);

        holder
    }

    /// Propagate ArenaSync to subcomponents for lock-free property reads (D-1.5).
    fn init_arena_sync(&mut self, sync: Arc<ArenaSync>) {
        self.crossings_counter.set_arena_sync(sync.clone());
        if let Some(bary) = self
            .cross_minimizer
            .as_any_mut()
            .downcast_mut::<BarycenterHeuristic>()
        {
            bary.set_arena_sync(sync.clone());
        }
        self.arena_sync = Some(sync);
    }

    pub fn dont_sweep_into(&self) -> bool {
        self.use_bottom_up
    }

    pub fn l_graph(&self) -> &LGraphRef {
        &self.l_graph
    }

    pub fn current_node_order(&self) -> &Vec<Vec<LNodeRef>> {
        &self.current_node_order
    }

    pub fn current_node_order_mut(&mut self) -> &mut Vec<Vec<LNodeRef>> {
        self.indexed_order = None;
        &mut self.current_node_order
    }

    pub fn currently_best_node_and_port_order(&self) -> Option<&SweepCopy> {
        self.currently_best_node_and_port_order.as_ref()
    }

    pub fn set_currently_best_node_and_port_order(&mut self, sweep: SweepCopy) {
        self.currently_best_node_and_port_order = Some(sweep);
    }

    /// Reuse existing allocation when updating currently_best from current_node_order.
    pub fn update_currently_best_from_current(&mut self) {
        if let Some(ids) = &self.indexed_order {
            SweepCopy::save_indexed(&mut self.currently_best_node_and_port_order, ids, &self.snapshot);
            return;
        }
        match &mut self.currently_best_node_and_port_order {
            Some(existing) => existing.copy_from(&self.current_node_order, &self.snapshot),
            None => {
                self.currently_best_node_and_port_order =
                    Some(SweepCopy::new(&self.current_node_order, &self.snapshot));
            }
        }
    }

    pub fn best_node_and_port_order(&self) -> Option<&SweepCopy> {
        self.best_node_and_port_order.as_ref()
    }

    pub fn set_best_node_and_port_order(&mut self, sweep: SweepCopy) {
        self.best_node_and_port_order = Some(sweep);
    }

    /// Reuse existing allocation when updating best from currently_best (or current_node_order).
    pub fn update_best_from_currently_best_or_current(&mut self) {
        if self.currently_best_node_and_port_order.is_some() {
            // Take source temporarily to avoid simultaneous borrows of two Option fields
            let src = self.currently_best_node_and_port_order.take().unwrap();
            match &mut self.best_node_and_port_order {
                Some(existing) => existing.copy_from_sweep(&src),
                None => {
                    self.best_node_and_port_order = Some(src.clone());
                }
            }
            self.currently_best_node_and_port_order = Some(src);
        } else if let Some(ids) = &self.indexed_order {
            SweepCopy::save_indexed(&mut self.best_node_and_port_order, ids, &self.snapshot);
        } else {
            match &mut self.best_node_and_port_order {
                Some(existing) => existing.copy_from(&self.current_node_order, &self.snapshot),
                None => {
                    self.best_node_and_port_order =
                        Some(SweepCopy::new(&self.current_node_order, &self.snapshot));
                }
            }
        }
    }

    pub fn cross_counter(&mut self) -> &mut AllCrossingsCounter {
        self.indexed_order = None;
        &mut self.crossings_counter
    }

    pub fn count_current_crossings(&mut self) -> i32 {
        self.crossings_counter
            .count_in_order(&self.current_node_order, self.indexed_order.as_deref())
    }

    pub fn cross_minimizer(&mut self) -> &mut dyn ICrossingMinimizationHeuristic {
        self.indexed_order = None;
        &mut *self.cross_minimizer
    }

    pub fn reset_sweep_iteration(&mut self) {
        self.cross_minimizer.reset_sweep_iteration();
    }

    pub fn increment_sweep_iteration(&mut self) {
        self.cross_minimizer.increment_sweep_iteration();
    }

    pub fn port_distributor(&mut self) -> &mut dyn ISweepPortDistributor {
        &mut *self.port_distributor
    }

    pub fn set_first_layer_order(&mut self, forward_sweep: bool) -> bool {
        let random = &mut self.random;
        if let Some(ids) = &mut self.indexed_order {
            let bary = self.cross_minimizer.as_any_mut().downcast_mut::<BarycenterHeuristic>().unwrap();
            return bary.first_in_order(&mut self.current_node_order, Some(ids), forward_sweep, random);
        }
        self.cross_minimizer
            .set_first_layer_order(&mut self.current_node_order, forward_sweep, random)
    }

    pub fn minimize_crossings_on_layer(
        &mut self,
        free_layer_index: usize,
        forward_sweep: bool,
        is_first_sweep: bool,
    ) -> bool {
        let random = &mut self.random;
        if let Some(ids) = &mut self.indexed_order {
            let bary = self.cross_minimizer.as_any_mut().downcast_mut::<BarycenterHeuristic>().unwrap();
            return bary.minimize_in_order(&mut self.current_node_order, Some(ids), free_layer_index, forward_sweep, is_first_sweep, random);
        }
        self.cross_minimizer.minimize_crossings(
            &mut self.current_node_order,
            free_layer_index,
            forward_sweep,
            is_first_sweep,
            random,
        )
    }

    pub fn distribute_ports_while_sweeping(
        &mut self,
        current_index: usize,
        is_forward_sweep: bool,
    ) -> bool {
        if let Some(ids) = &self.indexed_order {
            return self.port_distributor.distribute_ports_indexed(&self.current_node_order, ids, current_index, is_forward_sweep);
        }
        self.port_distributor.distribute_ports_while_sweeping(
            &self.current_node_order,
            current_index,
            is_forward_sweep,
        )
    }

    pub fn parent(&self) -> Option<LNodeRef> {
        self.parent_node.clone()
    }

    pub fn has_parent(&self) -> bool {
        self.has_parent
    }

    pub fn child_graphs(&self) -> &Vec<LGraphRef> {
        &self.child_graphs
    }

    pub fn has_external_ports(&self) -> bool {
        self.has_external_ports
    }

    pub fn best_sweep(&self) -> Option<&SweepCopy> {
        if self.cross_minimizer.is_deterministic() {
            self.currently_best_node_and_port_order.as_ref()
        } else {
            self.best_node_and_port_order.as_ref()
        }
    }

    pub fn parent_graph_index(&self) -> Option<usize> {
        self.parent_graph_index
    }

    pub fn parent_graph_ref(&self) -> Option<&LGraphRef> {
        self.parent_graph_ref.as_ref()
    }

    pub fn cross_min_deterministic(&self) -> bool {
        self.cross_minimizer.is_deterministic()
    }

    pub fn cross_min_always_improves(&self) -> bool {
        self.cross_minimizer.always_improves()
    }

    pub fn consider_model_order_strategy(&self) -> OrderingStrategy {
        self.consider_model_order_strategy
    }

    pub fn group_order_strategy(&self) -> GroupOrderStrategy {
        self.group_order_strategy
    }

    /// The options that the model order comparisons read from the graph.
    pub fn model_order_options(&self) -> &ModelOrderGraphOptions {
        &self.model_order_options
    }

    pub fn port_model_order(&self) -> bool {
        self.port_model_order
    }

    pub fn node_influence(&self) -> f64 {
        self.node_influence
    }

    pub fn port_influence(&self) -> f64 {
        self.port_influence
    }

    pub fn thoroughness(&self) -> i32 {
        self.thoroughness
    }

    pub fn first_try_with_initial_order(&self) -> bool {
        self.try_with_initial_order
    }

    /// Reads the same value as [`Self::first_try_with_initial_order`], as in Java.
    pub fn second_try_with_initial_order(&self) -> bool {
        self.try_with_initial_order
    }

    pub fn set_first_try_with_initial_order(&mut self, value: bool) {
        self.try_with_initial_order = value;
    }

    /// Writes the same value as [`Self::set_first_try_with_initial_order`], as in Java.
    pub fn set_second_try_with_initial_order(&mut self, value: bool) {
        self.try_with_initial_order = value;
    }

    pub fn set_parent_graph_index(&mut self, value: Option<usize>) {
        self.parent_graph_index = value;
    }

    pub fn port_positions(&self) -> &SharedPortPositions {
        &self.port_positions
    }

    pub fn snapshot(&self) -> &CrossMinSnapshot {
        &self.snapshot
    }

    pub fn snapshot_arc(&self) -> &Arc<CrossMinSnapshot> {
        &self.snapshot
    }

    pub fn update_greedy_context(
        &mut self,
        parent_snapshot: Option<(Vec<Vec<LNodeRef>>, SharedPortPositions, LNodeRef)>,
    ) {
        let Some(greedy) = self
            .cross_minimizer
            .as_any_mut()
            .downcast_mut::<GreedySwitchHeuristic>()
        else {
            return;
        };
        greedy.set_dont_sweep_into(self.use_bottom_up);
        if let Some((parent_node_order, parent_port_positions, parent_node)) = parent_snapshot {
            greedy.update_parent_context(parent_node_order, parent_port_positions, parent_node);
        }
    }
}

impl IInitializable for GraphInfoHolder {
    fn init_at_node_level(
        &mut self,
        layer_index: usize,
        node_index: usize,
        node_order: &[Vec<LNodeRef>],
    ) {
        let node = node_order
            .get(layer_index)
            .and_then(|layer| layer.get(node_index))
            .cloned();
        if let Some(node) = node {
            let node_guard = node.lock();
            if let Some(nested_graph) = node_guard.nested_graph() {
                self.child_graphs.push(nested_graph);
            }
        }
    }

    fn init_at_port_level(
        &mut self,
        _layer_index: usize,
        _node_index: usize,
        _port_index: usize,
        _node_order: &[Vec<LNodeRef>],
    ) {
        self.n_ports += 1;
    }

    fn init_after_traversal(&mut self) {
        self.port_positions = SharedPortPositions::new(self.n_ports);
    }
}

fn trace_in_layer_constraints(node_order: &[Vec<LNodeRef>]) {
    if !ElkTrace::global().crossmin_constraints {
        return;
    }

    for (layer_index, layer) in node_order.iter().enumerate() {
        let layer_nodes = layer
            .iter()
            .map(node_debug_name)
            .collect::<Vec<_>>()
            .join(", ");
        eprintln!("rust-crossmin: layer[{layer_index}] nodes=[{layer_nodes}]");

        for node in layer {
            let (node_name, successors) = {
                let node_guard = node.lock();
                let name = node_guard.to_string();
                let successors: Vec<LNodeRef> = node_guard
                    .get_property(InternalProperties::IN_LAYER_SUCCESSOR_CONSTRAINTS).map(|nodes| nodes.iter().filter_map(std::sync::Weak::upgrade).collect::<Vec<_>>())
                    .unwrap_or_default();
                (name, successors)
            };

            if successors.is_empty() {
                continue;
            }

            let successor_names = successors
                .iter()
                .map(node_debug_name)
                .collect::<Vec<_>>()
                .join(", ");
            eprintln!("rust-crossmin:   constraint {node_name} -> [{successor_names}]");
        }
    }
}

fn node_debug_name(node: &LNodeRef) -> String {
    node.lock().to_string()
}

#[derive(Clone)]
struct SharedNodeRelativePortDistributor {
    inner: Arc<Mutex<NodeRelativePortDistributor>>,
}

impl SharedNodeRelativePortDistributor {
    fn from_inner(inner: Arc<Mutex<NodeRelativePortDistributor>>) -> Self {
        Self { inner }
    }
}

impl ISweepPortDistributor for SharedNodeRelativePortDistributor {
    fn distribute_ports_indexed(
        &mut self, order: &[Vec<LNodeRef>], ids: &[Vec<u32>], layer: usize, forward: bool,
    ) -> bool {
        self.inner.lock().inner.distribute_in_order(order, Some(ids), layer, forward)
    }

    fn distribute_ports_while_sweeping(
        &mut self,
        order: &[Vec<LNodeRef>],
        free_layer_index: usize,
        is_forward_sweep: bool,
    ) -> bool {
        self.inner
            .lock()
            .distribute_ports_while_sweeping(
                order,
                free_layer_index,
                is_forward_sweep,
            )
    }
}

impl BarycenterPortDistributor for SharedNodeRelativePortDistributor {
    fn set_snapshot(&mut self, snapshot: Arc<CrossMinSnapshot>) {
        {
            let mut distributor = self.inner.lock();
            BarycenterPortDistributor::set_snapshot(&mut *distributor, snapshot);
        }
    }

    fn set_arena_sync(&mut self, sync: Arc<ArenaSync>) {
        {
            let mut distributor = self.inner.lock();
            BarycenterPortDistributor::set_arena_sync(&mut *distributor, sync);
        }
    }

    fn calculate_port_ranks(
        &mut self,
        layer: &[LNodeRef],
        port_type: crate::org::eclipse::elk::alg::layered::options::PortType,
    ) {
        {
            let mut distributor = self.inner.lock();
            distributor.calculate_port_ranks(layer, port_type);
        }
    }

    fn calculate_port_ranks_indexed(
        &mut self, layer: &[LNodeRef], ids: &[u32], port_type: crate::org::eclipse::elk::alg::layered::options::PortType,
    ) {
        self.inner.lock().inner.calculate_indexed_ranks(layer, ids, port_type);
    }

    fn port_ranks(&self) -> Vec<f64> {
        self.inner
            .lock().port_ranks().clone()
    }

    fn copy_port_ranks_into(&self, dst: &mut Vec<f64>) {
        let guard = self.inner.lock();
        dst.clear();
        dst.extend_from_slice(guard.port_ranks());
    }
}

impl IInitializable for SharedNodeRelativePortDistributor {
    fn init_at_layer_level(&mut self, layer_index: usize, node_order: &[Vec<LNodeRef>]) {
        {
            let mut distributor = self.inner.lock();
            distributor.init_at_layer_level(layer_index, node_order);
        }
    }

    fn init_at_node_level(
        &mut self,
        layer_index: usize,
        node_index: usize,
        node_order: &[Vec<LNodeRef>],
    ) {
        {
            let mut distributor = self.inner.lock();
            distributor.init_at_node_level(layer_index, node_index, node_order);
        }
    }

    fn init_at_port_level(
        &mut self,
        layer_index: usize,
        node_index: usize,
        port_index: usize,
        node_order: &[Vec<LNodeRef>],
    ) {
        {
            let mut distributor = self.inner.lock();
            distributor.init_at_port_level(layer_index, node_index, port_index, node_order);
        }
    }

    fn init_after_traversal(&mut self) {
        {
            let mut distributor = self.inner.lock();
            distributor.init_after_traversal();
        }
    }
}

#[derive(Clone)]
struct SharedLayerTotalPortDistributor {
    inner: Arc<Mutex<LayerTotalPortDistributor>>,
}

impl SharedLayerTotalPortDistributor {
    fn from_inner(inner: Arc<Mutex<LayerTotalPortDistributor>>) -> Self {
        Self { inner }
    }
}

impl ISweepPortDistributor for SharedLayerTotalPortDistributor {
    fn distribute_ports_indexed(
        &mut self, order: &[Vec<LNodeRef>], ids: &[Vec<u32>], layer: usize, forward: bool,
    ) -> bool {
        self.inner.lock().inner.distribute_in_order(order, Some(ids), layer, forward)
    }

    fn distribute_ports_while_sweeping(
        &mut self,
        order: &[Vec<LNodeRef>],
        free_layer_index: usize,
        is_forward_sweep: bool,
    ) -> bool {
        self.inner
            .lock()
            .distribute_ports_while_sweeping(
                order,
                free_layer_index,
                is_forward_sweep,
            )
    }
}

impl BarycenterPortDistributor for SharedLayerTotalPortDistributor {
    fn set_snapshot(&mut self, snapshot: Arc<CrossMinSnapshot>) {
        {
            let mut distributor = self.inner.lock();
            BarycenterPortDistributor::set_snapshot(&mut *distributor, snapshot);
        }
    }

    fn set_arena_sync(&mut self, sync: Arc<ArenaSync>) {
        {
            let mut distributor = self.inner.lock();
            BarycenterPortDistributor::set_arena_sync(&mut *distributor, sync);
        }
    }

    fn calculate_port_ranks(
        &mut self,
        layer: &[LNodeRef],
        port_type: crate::org::eclipse::elk::alg::layered::options::PortType,
    ) {
        {
            let mut distributor = self.inner.lock();
            distributor.calculate_port_ranks(layer, port_type);
        }
    }

    fn calculate_port_ranks_indexed(
        &mut self, layer: &[LNodeRef], ids: &[u32], port_type: crate::org::eclipse::elk::alg::layered::options::PortType,
    ) {
        self.inner.lock().inner.calculate_indexed_ranks(layer, ids, port_type);
    }

    fn port_ranks(&self) -> Vec<f64> {
        self.inner
            .lock().port_ranks().clone()
    }

    fn copy_port_ranks_into(&self, dst: &mut Vec<f64>) {
        let guard = self.inner.lock();
        dst.clear();
        dst.extend_from_slice(guard.port_ranks());
    }
}

impl IInitializable for SharedLayerTotalPortDistributor {
    fn init_at_layer_level(&mut self, layer_index: usize, node_order: &[Vec<LNodeRef>]) {
        {
            let mut distributor = self.inner.lock();
            distributor.init_at_layer_level(layer_index, node_order);
        }
    }

    fn init_at_node_level(
        &mut self,
        layer_index: usize,
        node_index: usize,
        node_order: &[Vec<LNodeRef>],
    ) {
        {
            let mut distributor = self.inner.lock();
            distributor.init_at_node_level(layer_index, node_index, node_order);
        }
    }

    fn init_at_port_level(
        &mut self,
        layer_index: usize,
        node_index: usize,
        port_index: usize,
        node_order: &[Vec<LNodeRef>],
    ) {
        {
            let mut distributor = self.inner.lock();
            distributor.init_at_port_level(layer_index, node_index, port_index, node_order);
        }
    }

    fn init_after_traversal(&mut self) {
        {
            let mut distributor = self.inner.lock();
            distributor.init_after_traversal();
        }
    }
}

fn create_port_distributors(
    cross_min_type: CrossMinType,
    random: &mut Random,
    num_layers: usize,
) -> (
    Box<dyn ISweepPortDistributor>,
    Option<Box<dyn BarycenterPortDistributor>>,
) {
    let trace = ElkTrace::global().crossmin;
    if cross_min_type == CrossMinType::TwoSidedGreedySwitch {
        if trace {
            eprintln!("crossmin: port_distributor=GreedySwitch");
        }
        return (Box::new(GreedyPortDistributor::new()), None);
    }

    let use_node_relative_raw = random.next_boolean();
    let use_node_relative =
        random_trace::trace_next_boolean(use_node_relative_raw, "graph_info_holder::create_port_distributor");
    let needs_barycenter = cross_min_type == CrossMinType::Barycenter;
    if trace {
        eprintln!(
            "[CROSSMIN] initialize: port_distributor={} (next_boolean={})",
            if use_node_relative { "NodeRelative" } else { "LayerTotal" },
            use_node_relative
        );
    }
    if use_node_relative {
        if trace {
            eprintln!(
                "crossmin: port_distributor=NodeRelative (barycenter={})",
                needs_barycenter
            );
        }
        let inner = Arc::new(Mutex::new(NodeRelativePortDistributor::new(num_layers)));
        let sweep = Box::new(SharedNodeRelativePortDistributor::from_inner(inner.clone()))
            as Box<dyn ISweepPortDistributor>;
        let barycenter = if needs_barycenter {
            Some(
                Box::new(SharedNodeRelativePortDistributor::from_inner(inner))
                    as Box<dyn BarycenterPortDistributor>,
            )
        } else {
            None
        };
        (sweep, barycenter)
    } else {
        if trace {
            eprintln!(
                "crossmin: port_distributor=LayerTotal (barycenter={})",
                needs_barycenter
            );
        }
        let inner = Arc::new(Mutex::new(LayerTotalPortDistributor::new(num_layers)));
        let sweep = Box::new(SharedLayerTotalPortDistributor::from_inner(inner.clone()))
            as Box<dyn ISweepPortDistributor>;
        let barycenter = if needs_barycenter {
            Some(Box::new(SharedLayerTotalPortDistributor::from_inner(inner))
                as Box<dyn BarycenterPortDistributor>)
        } else {
            None
        };
        (sweep, barycenter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::org::eclipse::elk::alg::layered::graph::{LEdge, LNode, LPort, Layer};
    use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;

    #[test]
    fn replacing_a_component_snapshot_uses_its_node_indices() {
        crate::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout();
        let graph = LGraph::new();
        let layers: Vec<_> = (0..2)
            .map(|_| {
                let layer = Layer::new(&graph);
                graph.lock().layers_mut().push(layer.clone());
                (0..2)
                    .map(|_| {
                        let node = LNode::new(&graph);
                        LNode::set_layer(&node, Some(layer.clone()));
                        node
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let add_port = |node: &LNodeRef, side| {
            let port = LPort::new();
            port.lock().set_side(side);
            LPort::set_node(&port, Some(node.clone()));
            port
        };
        for i in 0..2 {
            let edge = LEdge::new();
            LEdge::set_source(&edge, Some(add_port(&layers[0][i], PortSide::East)));
            LEdge::set_target(&edge, Some(add_port(&layers[1][1 - i], PortSide::West)));
        }
        let make_holder = || {
            GraphInfoHolder::new_with_graph(
                graph.clone(),
                &mut graph.lock(),
                CrossMinType::Barycenter,
                &mut Random::new(0),
            )
        };
        let mut counter_holder = make_holder();
        let mut minimizer_holder = make_holder();
        assert!(counter_holder.indexed_order.is_some());
        assert!(minimizer_holder.indexed_order.is_some());

        // Same node references and graph IDs, but the first layer has different
        // flat snapshot indices.
        let mut different_order = layers.clone();
        different_order[0].reverse();
        let mut snapshot = CrossMinSnapshot::build(
            &different_order,
            counter_holder.snapshot().n_ports() as usize,
        );
        snapshot.enable_deferred_port_sync();
        let snapshot = Arc::new(snapshot);

        counter_holder.cross_counter().set_snapshot(snapshot.clone());
        assert_eq!(counter_holder.count_current_crossings(), 1);

        minimizer_holder
            .cross_minimizer()
            .as_any_mut()
            .downcast_mut::<BarycenterHeuristic>()
            .unwrap()
            .set_snapshot(snapshot);
        minimizer_holder.minimize_crossings_on_layer(1, true, true);
        assert!(Arc::ptr_eq(
            &minimizer_holder.current_node_order()[1][0],
            &layers[1][1],
        ));
    }

    #[test]
    fn duplicate_nodes_use_reference_order() {
        crate::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout();
        let graph = LGraph::new();
        let layer = Layer::new(&graph);
        graph.lock().layers_mut().push(layer.clone());
        let node = LNode::new(&graph);
        LNode::set_layer(&node, Some(layer.clone()));
        layer.lock().nodes_mut().push(node);

        let holder = GraphInfoHolder::new_with_graph(
            graph.clone(),
            &mut graph.lock(),
            CrossMinType::Barycenter,
            &mut Random::new(0),
        );
        assert!(holder.snapshot().deferred_port_sync());
        assert!(holder.indexed_order.is_none());
    }

    #[test]
    fn indexed_sweeps_match_reference_order_in_both_directions() {
        crate::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout();
        let graph = LGraph::new();
        let layers: Vec<_> = (0..3)
            .map(|_| {
                let layer = Layer::new(&graph);
                graph.lock().layers_mut().push(layer.clone());
                (0..4)
                    .map(|_| {
                        let node = LNode::new(&graph);
                        LNode::set_layer(&node, Some(layer.clone()));
                        node
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let add_port = |node: &LNodeRef, side| {
            let port = LPort::new();
            port.lock().set_side(side);
            LPort::set_node(&port, Some(node.clone()));
            port
        };
        for pair in layers.windows(2) {
            for (i, source) in pair[0].iter().enumerate() {
                for j in [3 - i, (i + 1) % 4] {
                    let edge = LEdge::new();
                    LEdge::set_source(&edge, Some(add_port(source, PortSide::East)));
                    LEdge::set_target(&edge, Some(add_port(&pair[1][j], PortSide::West)));
                }
            }
        }
        // Consecutive seeds in Java's generator can choose the same distributor;
        // these seeds choose both node-relative and layer-total ranking.
        for seed in [0, 4096] {
            let make_holder = || GraphInfoHolder::new_with_graph(
                graph.clone(), &mut graph.lock(), CrossMinType::Barycenter, &mut Random::new(seed),
            );
            let mut indexed = make_holder();
            let mut references = make_holder();
            assert!(indexed.indexed_order.is_some());
            references.current_node_order_mut();
            assert!(references.indexed_order.is_none());

            for forward in [true, false, true] {
                let indices = if forward { [0, 1, 2] } else { [2, 1, 0] };
                for holder in [&mut indexed, &mut references] {
                    holder.set_first_layer_order(forward);
                    holder.distribute_ports_while_sweeping(indices[0], forward);
                    for &layer in &indices[1..] {
                        holder.minimize_crossings_on_layer(layer, forward, true);
                        holder.distribute_ports_while_sweeping(layer, forward);
                    }
                    holder.update_currently_best_from_current();
                }
                assert_eq!(indexed.count_current_crossings(), references.count_current_crossings());
                let expected = references.currently_best_node_and_port_order().unwrap().node_indices();
                assert_eq!(indexed.indexed_order.as_ref().unwrap(), expected);
                assert_eq!(indexed.currently_best_node_and_port_order().unwrap().node_indices(), expected);
                let mut ports = Vec::new();
                let mut expected_ports = Vec::new();
                indexed.snapshot().copy_all_live_ports(&mut ports);
                references.snapshot().copy_all_live_ports(&mut expected_ports);
                assert_eq!(ports, expected_ports);
            }
        }
    }

    #[test]
    fn indexed_sweeps_with_forster_constraints_match_reference_order() {
        use crate::org::eclipse::elk::alg::layered::graph::NodeType;
        crate::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout();
        for between_non_dummies in [false, true] {
            let graph = LGraph::new();
            graph.lock().set_property(
                InternalProperties::IN_LAYER_SUCCESSOR_CONSTRAINTS_BETWEEN_NON_DUMMIES,
                Some(between_non_dummies),
            );
            let layers: Vec<_> = (0..3)
                .map(|_| {
                    let layer = Layer::new(&graph);
                    graph.lock().layers_mut().push(layer.clone());
                    (0..5)
                        .map(|_| {
                            let node = LNode::new(&graph);
                            LNode::set_layer(&node, Some(layer.clone()));
                            node
                        })
                        .collect::<Vec<_>>()
                })
                .collect();

            // Set up a layout unit (node 1 + NorthSouthPort dummy node 0, and node 3 + dummy node 4)
            // plus in-layer successor constraints forcing reversed barycenter order to merge & reorder.
            {
                let mut d0 = layers[1][0].lock();
                d0.set_node_type(NodeType::NorthSouthPort);
                d0.set_property(
                    InternalProperties::IN_LAYER_LAYOUT_UNIT,
                    Some(Arc::downgrade(&layers[1][1])),
                );
                d0.set_property(
                    InternalProperties::IN_LAYER_SUCCESSOR_CONSTRAINTS,
                    Some(vec![Arc::downgrade(&layers[1][1])]),
                );
            }
            {
                let mut n1 = layers[1][1].lock();
                n1.set_property(
                    InternalProperties::IN_LAYER_LAYOUT_UNIT,
                    Some(Arc::downgrade(&layers[1][1])),
                );
                n1.set_property(
                    InternalProperties::IN_LAYER_SUCCESSOR_CONSTRAINTS,
                    Some(vec![Arc::downgrade(&layers[1][2])]),
                );
            }
            {
                let mut n3 = layers[1][3].lock();
                n3.set_property(
                    InternalProperties::IN_LAYER_LAYOUT_UNIT,
                    Some(Arc::downgrade(&layers[1][3])),
                );
                n3.set_property(
                    InternalProperties::IN_LAYER_SUCCESSOR_CONSTRAINTS,
                    Some(vec![Arc::downgrade(&layers[1][4])]),
                );
            }
            {
                let mut d4 = layers[1][4].lock();
                d4.set_node_type(NodeType::NorthSouthPort);
                d4.set_property(
                    InternalProperties::IN_LAYER_LAYOUT_UNIT,
                    Some(Arc::downgrade(&layers[1][3])),
                );
            }

            let add_port = |node: &LNodeRef, side| {
                let port = LPort::new();
                port.lock().set_side(side);
                LPort::set_node(&port, Some(node.clone()));
                port
            };
            // Connect crossing edges that incentivize reversing layer 1 against its constraints.
            for i in 0..5 {
                let e1 = LEdge::new();
                LEdge::set_source(&e1, Some(add_port(&layers[0][i], PortSide::East)));
                LEdge::set_target(&e1, Some(add_port(&layers[1][4 - i], PortSide::West)));
                let e2 = LEdge::new();
                LEdge::set_source(&e2, Some(add_port(&layers[1][i], PortSide::East)));
                LEdge::set_target(&e2, Some(add_port(&layers[2][4 - i], PortSide::West)));
            }

            let make_holder = || {
                GraphInfoHolder::new_with_graph(
                    graph.clone(),
                    &mut graph.lock(),
                    CrossMinType::Barycenter,
                    &mut Random::new(7),
                )
            };
            let mut indexed = make_holder();
            let mut references = make_holder();
            assert!(indexed.indexed_order.is_some());
            references.current_node_order_mut();
            assert!(references.indexed_order.is_none());

            for forward in [true, false, true] {
                let indices = if forward { [0, 1, 2] } else { [2, 1, 0] };
                for holder in [&mut indexed, &mut references] {
                    holder.set_first_layer_order(forward);
                    holder.distribute_ports_while_sweeping(indices[0], forward);
                    for &layer in &indices[1..] {
                        holder.minimize_crossings_on_layer(layer, forward, true);
                        holder.distribute_ports_while_sweeping(layer, forward);
                    }
                    holder.update_currently_best_from_current();
                }
                assert_eq!(
                    indexed.count_current_crossings(),
                    references.count_current_crossings()
                );
                let expected = references
                    .currently_best_node_and_port_order()
                    .unwrap()
                    .node_indices();
                assert_eq!(indexed.indexed_order.as_ref().unwrap(), expected);
                // Verify constraints actually held in layer 1: d0 before n1 before n2, n3 before d4
                let l1 = &indexed.current_node_order()[1];
                let pos_of = |target: &LNodeRef| l1.iter().position(|n| Arc::ptr_eq(n, target)).unwrap();
                assert!(pos_of(&layers[1][0]) < pos_of(&layers[1][1]));
                assert!(pos_of(&layers[1][1]) < pos_of(&layers[1][2]));
                assert!(pos_of(&layers[1][3]) < pos_of(&layers[1][4]));
            }
        }
    }
}
