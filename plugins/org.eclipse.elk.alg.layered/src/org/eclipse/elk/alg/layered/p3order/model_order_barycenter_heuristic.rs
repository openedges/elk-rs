use std::any::Any;
use std::cmp::Ordering;
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use org_eclipse_elk_core::org::eclipse::elk::core::util::java_tim_sort::java_tim_sort;
use org_eclipse_elk_core::org::eclipse::elk::core::util::Random;

use crate::org::eclipse::elk::alg::layered::graph::LNodeRef;
use crate::org::eclipse::elk::alg::layered::intermediate::{
    CMGroupModelOrderCalculator, ModelOrderGraphOptions,
};
use crate::org::eclipse::elk::alg::layered::options::{
    GroupOrderStrategy, InternalProperties, LayerConstraint, LayeredOptions,
};
use crate::org::eclipse::elk::alg::layered::p3order::barycenter_heuristic::BarycenterHeuristic;
use crate::org::eclipse::elk::alg::layered::p3order::barycenter_port_distributor::BarycenterPortDistributor;
use crate::org::eclipse::elk::alg::layered::p3order::counting::IInitializable;
use crate::org::eclipse::elk::alg::layered::p3order::cross_min_snapshot::CrossMinSnapshot;
use crate::org::eclipse::elk::alg::layered::p3order::forster_constraint_resolver::ForsterConstraintResolver;
use crate::org::eclipse::elk::alg::layered::p3order::i_crossing_minimization_heuristic::ICrossingMinimizationHeuristic;

pub struct ModelOrderBarycenterHeuristic {
    base: BarycenterHeuristic,
    bigger_than: FxHashMap<usize, FxHashSet<usize>>,
    smaller_than: FxHashMap<usize, FxHashSet<usize>>,
    force_model_order: bool,
    /// The options of the graph of the nodes (Java reads them from `n1.getGraph()`).
    model_order_options: ModelOrderGraphOptions,
    group_order_strategy: GroupOrderStrategy,
}

impl ModelOrderBarycenterHeuristic {
    pub fn new(
        constraint_resolver: ForsterConstraintResolver,
        port_distributor: Box<dyn BarycenterPortDistributor>,
        force_model_order: bool,
        model_order_options: ModelOrderGraphOptions,
        group_order_strategy: GroupOrderStrategy,
    ) -> Self {
        ModelOrderBarycenterHeuristic {
            base: BarycenterHeuristic::new(constraint_resolver, port_distributor),
            bigger_than: FxHashMap::default(),
            smaller_than: FxHashMap::default(),
            force_model_order,
            model_order_options,
            group_order_strategy,
        }
    }

    pub fn set_snapshot(&mut self, snapshot: Arc<CrossMinSnapshot>) {
        self.base.set_snapshot(snapshot);
    }

    fn compare_based_on_transitive_dependencies(&mut self, n1: &LNodeRef, n2: &LNodeRef) -> i32 {
        let id1 = node_ptr_id(n1);
        let id2 = node_ptr_id(n2);

        if let Some(set) = self.bigger_than.get(&id1) {
            if set.contains(&id2) {
                return 1;
            }
        }
        if let Some(set) = self.bigger_than.get(&id2) {
            if set.contains(&id1) {
                return -1;
            }
        }
        if let Some(set) = self.smaller_than.get(&id1) {
            if set.contains(&id2) {
                return -1;
            }
        }
        if let Some(set) = self.smaller_than.get(&id2) {
            if set.contains(&id1) {
                return 1;
            }
        }
        0
    }

    fn compare_based_on_barycenter(&mut self, n1: &LNodeRef, n2: &LNodeRef) -> i32 {
        let s1 = self.base.get_barycenter(n1);
        let s2 = self.base.get_barycenter(n2);

        match (s1, s2) {
            (Some(s1), Some(s2)) => {
                let value = match s1.partial_cmp(&s2).unwrap_or(Ordering::Equal) {
                    Ordering::Less => -1,
                    Ordering::Greater => 1,
                    Ordering::Equal => 0,
                };
                if value < 0 {
                    self.update_bigger_and_smaller_associations(n1, n2);
                } else if value > 0 {
                    self.update_bigger_and_smaller_associations(n2, n1);
                }
                value
            }
            (Some(_), None) => {
                self.update_bigger_and_smaller_associations(n1, n2);
                -1
            }
            (None, Some(_)) => {
                self.update_bigger_and_smaller_associations(n2, n1);
                1
            }
            _ => 0,
        }
    }

    fn update_bigger_and_smaller_associations(&mut self, bigger: &LNodeRef, smaller: &LNodeRef) {
        let big_id = node_ptr_id(bigger);
        let small_id = node_ptr_id(smaller);

        // Capture the current state of all four sets BEFORE any modifications
        // In Java these are references, but we clone to avoid borrow checker issues
        // Java: biggerNodeBiggerThan, smallerNodeBiggerThan, biggerNodeSmallerThan, smallerNodeSmallerThan
        let smaller_node_bigger_than = self.bigger_than.get(&small_id).cloned().unwrap_or_default();
        let bigger_node_smaller_than = self.smaller_than.get(&big_id).cloned().unwrap_or_default();

        // biggerNodeBiggerThan.add(smaller)
        self.bigger_than.entry(big_id).or_default().insert(small_id);
        // smallerNodeSmallerThan.add(bigger)
        self.smaller_than
            .entry(small_id)
            .or_default()
            .insert(big_id);

        // for (LNode verySmall : smallerNodeBiggerThan)
        for very_small in smaller_node_bigger_than.iter() {
            // biggerNodeBiggerThan.add(verySmall)
            self.bigger_than
                .entry(big_id)
                .or_default()
                .insert(*very_small);
            // smallerThan.get(verySmall).add(bigger)
            self.smaller_than
                .entry(*very_small)
                .or_default()
                .insert(big_id);
            // smallerThan.get(verySmall).addAll(biggerNodeSmallerThan)
            self.smaller_than
                .entry(*very_small)
                .or_default()
                .extend(bigger_node_smaller_than.iter().copied());
        }

        // for (LNode veryBig : biggerNodeSmallerThan)
        for very_big in bigger_node_smaller_than.iter() {
            // smallerNodeSmallerThan.add(veryBig)
            self.smaller_than
                .entry(small_id)
                .or_default()
                .insert(*very_big);
            // biggerThan.get(veryBig).add(smaller)
            self.bigger_than
                .entry(*very_big)
                .or_default()
                .insert(small_id);
            // biggerThan.get(veryBig).addAll(smallerNodeBiggerThan)
            self.bigger_than
                .entry(*very_big)
                .or_default()
                .extend(smaller_node_bigger_than.iter().copied());
        }
    }

    fn compare_nodes(&mut self, n1: &LNodeRef, n2: &LNodeRef) -> i32 {
        let constraint1 = {
            let node_guard = n1.lock();
            node_guard.get_property(LayeredOptions::LAYERING_LAYER_CONSTRAINT)
                .unwrap_or(LayerConstraint::None)
        };
        let constraint2 = {
            let node_guard = n2.lock();
            node_guard.get_property(LayeredOptions::LAYERING_LAYER_CONSTRAINT)
                .unwrap_or(LayerConstraint::None)
        };
        if matches!(
            constraint1,
            LayerConstraint::FirstSeparate | LayerConstraint::LastSeparate
        ) || matches!(
            constraint2,
            LayerConstraint::FirstSeparate | LayerConstraint::LastSeparate
        ) {
            return 0;
        }

        let transitive = self.compare_based_on_transitive_dependencies(n1, n2);
        if transitive != 0 {
            return transitive;
        }

        let n1_has_model_order = {
            let node_guard = n1.lock();
            node_guard
                .get_property(InternalProperties::MODEL_ORDER)
                .is_some()
        };
        let n2_has_model_order = {
            let node_guard = n2.lock();
            node_guard
                .get_property(InternalProperties::MODEL_ORDER)
                .is_some()
        };

        if n1_has_model_order && n2_has_model_order {
            let options = &self.model_order_options;
            let max_nodes = options.max_model_order_nodes;
            let value = CMGroupModelOrderCalculator::calculate_model_order_or_group_model_order(
                n1, n2, options, max_nodes,
            )
            .cmp(
                &CMGroupModelOrderCalculator::calculate_model_order_or_group_model_order(
                    n2, n1, options, max_nodes,
                ),
            );
            let mut value = match value {
                Ordering::Less => -1,
                Ordering::Greater => 1,
                Ordering::Equal => 0,
            };

            if self.group_order_strategy == GroupOrderStrategy::OnlyWithinGroup {
                let group_of = |node: &LNodeRef| {
                    let node_guard = node.lock();
                    (
                        node_guard
                            .get_property(
                                LayeredOptions::GROUP_MODEL_ORDER_CROSSING_MINIMIZATION_ID,
                            )
                            .unwrap_or(0),
                        node_guard
                            .get_property(
                                InternalProperties::CROSSING_MINIMIZATION_GROUP_ID_IS_SHARED,
                            )
                            .unwrap_or(false),
                    )
                };
                let (n1_group, n1_shared) = group_of(n1);
                let (n2_group, n2_shared) = group_of(n2);
                // Java compares the two `Integer` objects with `!=`. Two equal ids are
                // the same object only inside the range that the JVM caches (-128 to
                // 127); outside it, two nodes with the same id count as two groups,
                // unless both got the one object of a global option.
                let same_integer_object = n1_group == n2_group
                    && ((-128..=127).contains(&n1_group) || (n1_shared && n2_shared));
                if !same_integer_object {
                    value = 0;
                }
            }

            if value < 0 {
                self.update_bigger_and_smaller_associations(n1, n2);
                return value;
            } else if value > 0 {
                self.update_bigger_and_smaller_associations(n2, n1);
                return value;
            }
        }

        self.compare_based_on_barycenter(n1, n2)
    }

    /// The sort and the constraint resolution of Java `minimizeCrossings(List, ...)`.
    fn sort_layer(&mut self, nodes: &mut Vec<LNodeRef>) {
        if nodes.len() <= 1 {
            return;
        }
        if self.force_model_order {
            self.insertion_sort(nodes);
        } else {
            // Java sorts the layer with `Collections.sort`. The comparator mixes the
            // model order with the barycenters and remembers its answers, so it is
            // not a consistent order and the result depends on the comparisons that
            // the sort makes.
            java_tim_sort(nodes.as_mut_slice(), |a, b| self.compare_nodes(a, b));
            self.base.constraint_resolver.process_constraints(nodes);
        }
    }

    fn insertion_sort(&mut self, layer: &mut [LNodeRef]) {
        for i in 1..layer.len() {
            let temp = layer[i].clone();
            let mut j = i;
            while j > 0 && self.compare_nodes(&layer[j - 1], &temp) > 0 {
                layer[j] = layer[j - 1].clone();
                j -= 1;
            }
            layer[j] = temp;
        }
        self.clear_transitive_ordering();
    }

    pub fn clear_transitive_ordering(&mut self) {
        self.bigger_than.clear();
        self.smaller_than.clear();
    }
}

impl ICrossingMinimizationHeuristic for ModelOrderBarycenterHeuristic {
    fn always_improves(&self) -> bool {
        self.base.always_improves()
    }

    fn set_first_layer_order(&mut self, order: &mut [Vec<LNodeRef>], forward_sweep: bool, random: &mut Random) -> bool {
        // Java inherits `setFirstLayerOrder` from `BarycenterHeuristic`, and that method
        // calls the `minimizeCrossings` of this class. The first layer gets random
        // barycenters and is sorted with the comparator of this class, so that nodes
        // with a model order keep their order.
        let start_index = if forward_sweep {
            0
        } else {
            order.len().saturating_sub(1)
        };
        let Some(layer) = order.get_mut(start_index) else {
            return false;
        };
        let mut nodes = std::mem::take(layer);
        self.base.randomize_barycenters(&nodes, None, random);
        self.sort_layer(&mut nodes);
        order[start_index] = nodes;
        false
    }

    fn minimize_crossings(
        &mut self,
        order: &mut [Vec<LNodeRef>],
        free_layer_index: usize,
        forward_sweep: bool,
        is_first_sweep: bool,
        random: &mut Random,
    ) -> bool {
        if !self
            .base
            .is_first_layer(order, free_layer_index, forward_sweep)
        {
            let fixed_layer_index = if forward_sweep {
                free_layer_index.saturating_sub(1)
            } else {
                free_layer_index + 1
            };
            let port_type = if forward_sweep {
                crate::org::eclipse::elk::alg::layered::options::PortType::Output
            } else {
                crate::org::eclipse::elk::alg::layered::options::PortType::Input
            };
            if let Some(layer) = order.get(fixed_layer_index) {
                self.base
                    .port_distributor
                    .calculate_port_ranks(layer, port_type);
                self.base
                    .port_distributor
                    .copy_port_ranks_into(&mut self.base.port_ranks);
            }
        }

        let pre_ordered = !is_first_sweep
            || order
                .get(free_layer_index)
                .and_then(|layer| layer.first())
                .map(|node| self.base.is_external_port_dummy(node))
                .unwrap_or(false);

        let mut nodes = order[free_layer_index].clone();
        self.base.calculate_barycenters(&nodes, None, forward_sweep, random);
        self.base.fill_in_unknown_barycenters(&nodes, None, pre_ordered, random);

        self.sort_layer(&mut nodes);

        order[free_layer_index] = nodes;
        false
    }

    fn is_deterministic(&self) -> bool {
        self.base.is_deterministic()
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

impl IInitializable for ModelOrderBarycenterHeuristic {
    fn init_after_traversal(&mut self) {
        self.base.init_after_traversal();
    }

    fn init_at_layer_level(&mut self, layer_index: usize, node_order: &[Vec<LNodeRef>]) {
        self.base.init_at_layer_level(layer_index, node_order);
    }

    fn init_at_node_level(
        &mut self,
        layer_index: usize,
        node_index: usize,
        node_order: &[Vec<LNodeRef>],
    ) {
        self.base
            .init_at_node_level(layer_index, node_index, node_order);
    }

    fn init_at_port_level(
        &mut self,
        layer_index: usize,
        node_index: usize,
        port_index: usize,
        node_order: &[Vec<LNodeRef>],
    ) {
        self.base
            .init_at_port_level(layer_index, node_index, port_index, node_order);
    }

    fn init_at_edge_level(
        &mut self,
        layer_index: usize,
        node_index: usize,
        port_index: usize,
        edge_index: usize,
        edge: &crate::org::eclipse::elk::alg::layered::graph::LEdgeRef,
        node_order: &[Vec<LNodeRef>],
    ) {
        self.base.init_at_edge_level(
            layer_index,
            node_index,
            port_index,
            edge_index,
            edge,
            node_order,
        );
    }
}

fn node_ptr_id(node: &LNodeRef) -> usize {
    std::sync::Arc::as_ptr(node) as usize
}
