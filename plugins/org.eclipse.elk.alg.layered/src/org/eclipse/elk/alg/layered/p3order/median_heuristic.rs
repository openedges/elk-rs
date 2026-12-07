use std::any::Any;

use org_eclipse_elk_core::org::eclipse::elk::core::util::java_math::{
    java_double_compare, java_max, java_min,
};
use org_eclipse_elk_core::org::eclipse::elk::core::util::java_tim_sort::java_tim_sort;
use org_eclipse_elk_core::org::eclipse::elk::core::util::Random;

use crate::org::eclipse::elk::alg::layered::graph::{LEdgeRef, LNodeRef};
use crate::org::eclipse::elk::alg::layered::options::InternalProperties;
use crate::org::eclipse::elk::alg::layered::p3order::counting::IInitializable;
use crate::org::eclipse::elk::alg::layered::p3order::i_crossing_minimization_heuristic::ICrossingMinimizationHeuristic;

pub struct MedianHeuristic;

impl MedianHeuristic {
    pub fn new() -> Self {
        MedianHeuristic
    }

    fn weight_of(node: &LNodeRef) -> Option<f64> {
        node.lock()
            .get_property(InternalProperties::WEIGHT)
    }

    /// Java `weightComparator`. A node without a weight is greater than the other node, also
    /// when neither node has one, so the comparator is not consistent; Java sorts with it
    /// through `Collections.sort`, which is replicated by `java_tim_sort`.
    fn weight_compare(a: &LNodeRef, b: &LNodeRef) -> i32 {
        let Some(w1) = Self::weight_of(a) else {
            return 1;
        };
        let Some(w2) = Self::weight_of(b) else {
            return -1;
        };
        java_double_compare(w1, w2) as i32
    }

    fn sort_by_weight(nodes: &mut [LNodeRef]) {
        java_tim_sort(nodes, Self::weight_compare);
    }

    fn calculate_medians(&self, nodes: &[LNodeRef], reference_layer: isize) {
        // Java `Double.MIN_VALUE`, the smallest positive value.
        let mut min_weight = f64::from_bits(1);
        let mut max_weight = f64::MAX;
        let mut to_revisit: Vec<LNodeRef> = Vec::new();

        for node in nodes {
            let mut connected_nodes: Vec<LNodeRef> = Vec::new();
            let edges: Vec<LEdgeRef> = {
                let node_guard = node.lock();
                node_guard
                    .incoming_edges()
                    .iter()
                    .chain(node_guard.outgoing_edges().iter())
                    .cloned()
                    .collect()
            };

            for edge in edges {
                let (source, target) = {
                    let edge_guard = edge.lock();
                    let source_node = edge_guard.source().and_then(|port| {
                        port.lock().node()
                    });
                    let target_node = edge_guard.target().and_then(|port| {
                        port.lock().node()
                    });
                    (source_node, target_node)
                };
                // Java looks at the target before the source.
                for candidate in [target, source].into_iter().flatten() {
                    if let Some(layer_id) = layer_id(&candidate) {
                        if layer_id as isize == reference_layer {
                            connected_nodes.push(candidate);
                        }
                    }
                }
            }

            if connected_nodes.is_empty() {
                to_revisit.push(node.clone());
            } else {
                Self::sort_by_weight(&mut connected_nodes);
                let median = connected_nodes[connected_nodes.len() / 2].clone();
                // Java unboxes the weight of the median node, which fails with a
                // `NullPointerException` when the node has none: a node of a nested graph
                // whose first layer was ordered by the ports of its parent node.
                let Some(weight) = Self::weight_of(&median) else {
                    panic!(
                        "org.eclipse.elk.core.UnsupportedGraphException: The median heuristic found a node without a weight."
                    );
                };
                {
                    let mut node_guard = node.lock();
                    node_guard.set_property(InternalProperties::WEIGHT, Some(weight));
                }
                min_weight = java_min(min_weight, weight);
                max_weight = java_max(max_weight, weight);
            }
        }

        let avg_weight = (max_weight + min_weight) / 2.0;
        for node in to_revisit {
            {
                let mut node_guard = node.lock();
                node_guard.set_property(InternalProperties::WEIGHT, Some(avg_weight));
            }
        }
    }
}

impl Default for MedianHeuristic {
    fn default() -> Self {
        Self::new()
    }
}

impl ICrossingMinimizationHeuristic for MedianHeuristic {
    fn always_improves(&self) -> bool {
        false
    }

    fn set_first_layer_order(&mut self, order: &mut [Vec<LNodeRef>], forward_sweep: bool, random: &mut Random) -> bool {
        let first_index = if forward_sweep {
            0
        } else {
            order.len().saturating_sub(1)
        };
        let Some(layer) = order.get(first_index) else {
            return false;
        };
        let mut first_layer = layer.to_vec();
        for node in &first_layer {
            let weight = random.next_double();
            {
                let mut node_guard = node.lock();
                node_guard.set_property(InternalProperties::WEIGHT, Some(weight));
            }
        }
        Self::sort_by_weight(&mut first_layer);
        for (index, node) in first_layer.into_iter().enumerate() {
            if let Some(layer_slot) = order.get_mut(first_index) {
                if index < layer_slot.len() {
                    layer_slot[index] = node.clone();
                }
            }
            {
                let mut node_guard = node.lock();
                node_guard.set_property(InternalProperties::WEIGHT, Some((index + 1) as f64));
            }
        }
        false
    }

    fn minimize_crossings(
        &mut self,
        order: &mut [Vec<LNodeRef>],
        free_layer_index: usize,
        forward_sweep: bool,
        _is_first_sweep: bool,
        _random: &mut Random,
    ) -> bool {
        let reference_layer = if forward_sweep {
            free_layer_index as isize - 1
        } else {
            free_layer_index as isize + 1
        };
        if reference_layer < 0 || reference_layer as usize >= order.len() {
            return false;
        }
        let mut free_layer = order
            .get(free_layer_index)
            .map(|layer| layer.to_vec())
            .unwrap_or_default();
        self.calculate_medians(&free_layer, reference_layer);
        Self::sort_by_weight(&mut free_layer);
        if let Some(layer_slot) = order.get_mut(free_layer_index) {
            for (index, node) in free_layer.into_iter().enumerate() {
                if index < layer_slot.len() {
                    layer_slot[index] = node;
                }
            }
        }
        false
    }

    fn is_deterministic(&self) -> bool {
        true
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

impl IInitializable for MedianHeuristic {}

fn layer_id(node: &LNodeRef) -> Option<usize> {
    node.lock().layer()
        .map(|layer| {
            layer.lock().graph_element().id as usize
        })
}
