//! Port of `NodePromotion`.
//!
//! The node promotion heuristic of Nikola S. Nikolov and Alexandre Tarassov, with a few more
//! options for handling and stopping the promotion earlier, and the model order node promotion.
//!
//! The algorithm is described in
//! Nikola S. Nikolov, Alexandre Tarassov, and Jürgen Branke. 2005. In search for efficient
//! heuristics for minimum-width graph layering with consideration of dummy nodes. J. Exp.
//! Algorithmics 10, Article 2.7 (December 2005). DOI=10.1145/1064546.1180618
//!
//! Note that the term 'width' here refers to the maximum number of nodes in any layer.
//!
//! The goal of the node promotion is to achieve a layering with less dummy nodes. For this
//! purpose the original graph nodes are promoted recursively and the promotion is applied, if
//! and only if this reduces the determined count of dummy nodes. A promotion takes a node and
//! puts it on a higher layer, if there is a predecessor on that layer this node will be promoted
//! as well and so on.
//!
//! The arithmetic, the order of the steps and the places where Java throws are kept as in
//! Java. Where Java ends with a `NullPointerException`, an index error or a
//! `NoSuchElementException`, this port panics with an `UnsupportedGraphException` message at
//! the same step.

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::util::java_math::java_max;
use org_eclipse_elk_core::org::eclipse::elk::core::util::java_tim_sort::java_tim_sort;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;

use crate::org::eclipse::elk::alg::layered::graph::{
    LGraph, LGraphRef, LNode, LNodeRef, Layer, LayerRef, NodeType,
};
use crate::org::eclipse::elk::alg::layered::intermediate::bi_linked_hash_multi_map::BiLinkedHashMultiMap;
use crate::org::eclipse::elk::alg::layered::options::{LayeredOptions, NodePromotionStrategy};
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;

const MISSING_EDGE_MESSAGE: &str = "org.eclipse.elk.core.UnsupportedGraphException: The model \
     order node promotion needs an edge that a node does not have.";
const MISSING_EDGE_END_MESSAGE: &str = "org.eclipse.elk.core.UnsupportedGraphException: The \
     node promotion found an edge without a source or a target node.";
const NODE_WITHOUT_LAYER_ID_MESSAGE: &str = "org.eclipse.elk.core.UnsupportedGraphException: \
     The model order node promotion found an edge to a node that is not in a layer of the graph.";
const NODE_ID_OUT_OF_RANGE_MESSAGE: &str = "org.eclipse.elk.core.UnsupportedGraphException: The \
     node promotion found an edge to a node that is not in a layer of the graph.";
const LAYER_INDEX_OUT_OF_RANGE_MESSAGE: &str = "org.eclipse.elk.core.UnsupportedGraphException: \
     The node promotion computed a layer outside of the layering.";

pub struct NodePromotion;

impl ILayoutProcessor<LGraph> for NodePromotion {
    fn process(&mut self, layered_graph: &mut LGraph, monitor: &mut dyn IElkProgressMonitor) {
        monitor.begin("Node promotion heuristic", 1.0);

        let mut promotion = NodePromotionRun::new(
            layered_graph
                .get_property(LayeredOptions::LAYERING_NODE_PROMOTION_STRATEGY)
                .unwrap_or_default(),
        );
        if !promotion.is_model_order_strategy() {
            promotion.precalculate_and_set_information(layered_graph);
        } else {
            promotion.precalculate_and_set_information_model_order(layered_graph);
        }

        // If the promotion strategy is set to DUMMYNODE_PERCENTAGE or NODECOUNT_PERCENTAGE this
        // value will have an effect on the termination criterion of the node promotion.
        let promote_until = layered_graph
            .get_property(LayeredOptions::LAYERING_NODE_PROMOTION_MAX_ITERATIONS)
            .unwrap_or(0);

        match promotion.promotion_strategy {
            NodePromotionStrategy::Nikolov | NodePromotionStrategy::NikolovPixel => {
                promotion.promotion_magic(|_, _| true);
            }
            NodePromotionStrategy::NikolovImproved => {
                promotion.promotion_strategy = NodePromotionStrategy::NoBoundary;
                promotion.promotion_magic(|_, _| true);
                // Determine if the max width of original plus dummy nodes is bigger than before
                // the promotion. If so, use a more cautious style of promotion.
                let mut new_max_width = 0_i32;
                for &martha in promotion.current_width.borrow().iter() {
                    new_max_width = new_max_width.max(martha);
                }
                if new_max_width > promotion.max_width {
                    promotion.promotion_strategy = NodePromotionStrategy::Nikolov;
                    promotion.promotion_magic(|_, _| true);
                }
            }
            NodePromotionStrategy::NikolovImprovedPixel => {
                promotion.promotion_strategy = NodePromotionStrategy::NoBoundary;
                promotion.promotion_magic(|_, _| true);
                // Determine if the approximated max width of original plus dummy nodes in
                // pixels is bigger than before the promotion. If so, use a more cautious style
                // of promotion.
                let mut new_max_width_pixel = 0.0_f64;
                for &donna in promotion.current_width_pixel.borrow().iter() {
                    new_max_width_pixel = java_max(new_max_width_pixel, donna);
                }
                if new_max_width_pixel > promotion.max_width_pixel {
                    promotion.promotion_strategy = NodePromotionStrategy::NikolovPixel;
                    promotion.promotion_magic(|_, _| true);
                }
            }
            NodePromotionStrategy::NodecountPercentage => {
                // Set maximal number of iterations till stopping the node promotion depending on
                // the number of nodes in the graph. (It's possible the number is never reached.)
                let promote_until_n = java_ceil_to_int(
                    f64::from((promotion.layers.len() as i32).wrapping_mul(promote_until)) / 100.0,
                );
                promotion.promotion_magic(|_, iterations| iterations < promote_until_n);
            }
            NodePromotionStrategy::DummynodePercentage => {
                // Calculate number of dummy nodes the algorithm shall ideally reduce until it's
                // forced to stop. (It's possible the number is never reached.)
                let promote_until_d = java_ceil_to_int(
                    f64::from(promotion.dummy_node_count.wrapping_mul(promote_until)) / 100.0,
                );
                promotion.promotion_magic(|reduced_dummies, _| reduced_dummies < promote_until_d);
            }
            NodePromotionStrategy::ModelOrderLeftToRight => {
                promotion.model_order_node_promotion(true);
            }
            NodePromotionStrategy::ModelOrderRightToLeft => {
                promotion.model_order_node_promotion(false);
            }
            NodePromotionStrategy::None | NodePromotionStrategy::NoBoundary => {
                promotion.promotion_magic(|_, _| true);
            }
        }

        if !promotion.is_model_order_strategy() {
            promotion.set_new_layering(layered_graph);
        } else {
            promotion.set_new_layering_model_order(layered_graph);
        }

        monitor.done();
    }
}

/// A Java `List` field: assigning it shares the list, `Lists.newArrayList(list)` copies it.
///
/// `promotionMagic` starts with a backup that is the same list object as the current width
/// list, so changes to the current widths also change the backup until the first promotion is
/// applied. This type keeps that sharing.
type SharedList<T> = Rc<RefCell<Vec<T>>>;

fn copy_list<T: Clone>(list: &SharedList<T>) -> SharedList<T> {
    Rc::new(RefCell::new(list.borrow().clone()))
}

/// The fields of the Java `NodePromotion` object for one run of `process`.
struct NodePromotionRun {
    /// The strategy which is used for the node promotion. `NIKOLOV_IMPROVED` and
    /// `NIKOLOV_IMPROVED_PIXEL` change it while they run.
    promotion_strategy: NodePromotionStrategy,
    /// The ids of all nodes of the graph that have incoming edges, in layer order.
    nodes_with_incoming_edges: Vec<usize>,
    /// All nodes of the graph in layer order. The node at index i has the id i.
    nodes: Vec<LNodeRef>,
    /// For each layer the current number of original and dummy nodes inside it.
    current_width: SharedList<i32>,
    /// For each layer the current approximated width in pixels of its original and dummy nodes.
    current_width_pixel: SharedList<f64>,
    /// For the node with the id i, `layers[i]` is the (reversed) id of its current layer.
    layers: Vec<i32>,
    /// Per node id: outgoing minus incoming edges, incoming edges, outgoing edges.
    degree_diff: Vec<[i32; 3]>,
    /// Per node id: `node.getSize().y`.
    node_height: Vec<f64>,
    /// Per node id: the `id` field of the source node of each incoming edge, in the order of
    /// `node.getIncomingEdges()`. `None` for an edge whose source node Java cannot reach.
    incoming_source_ids: Vec<Vec<Option<i32>>>,
    /// The maximal accepted width of the graph before processing.
    max_width: i32,
    /// The approximated maximal accepted width in pixels of the graph before processing.
    max_width_pixel: f64,
    /// Current number of dummy nodes in the graph.
    dummy_node_count: i32,
    /// The current height of the graph.
    max_height: i32,
    /// Approximated pixels that are added to the width of a node.
    node_size_affix: f64,
    /// Approximated size in pixels of a dummy node.
    dummy_size: f64,
    /// The layer map of the model order node promotion.
    bi_layer_map: BiLinkedHashMultiMap,
}

impl NodePromotionRun {
    fn new(promotion_strategy: NodePromotionStrategy) -> Self {
        NodePromotionRun {
            promotion_strategy,
            nodes_with_incoming_edges: Vec::new(),
            nodes: Vec::new(),
            current_width: Rc::new(RefCell::new(Vec::new())),
            current_width_pixel: Rc::new(RefCell::new(Vec::new())),
            layers: Vec::new(),
            degree_diff: Vec::new(),
            node_height: Vec::new(),
            incoming_source_ids: Vec::new(),
            max_width: 0,
            max_width_pixel: 0.0,
            dummy_node_count: 0,
            max_height: 0,
            node_size_affix: 0.0,
            dummy_size: 0.0,
            bi_layer_map: BiLinkedHashMultiMap::new(),
        }
    }

    fn is_model_order_strategy(&self) -> bool {
        matches!(
            self.promotion_strategy,
            NodePromotionStrategy::ModelOrderLeftToRight
                | NodePromotionStrategy::ModelOrderRightToLeft
        )
    }

    /// Calculates the information that the heuristic needs: ids of layers and nodes, the
    /// difference between incoming and outgoing edges of each node, the approximated width in
    /// pixels of each (dummy) node and layer, and the estimated width (original plus dummy
    /// nodes).
    fn precalculate_and_set_information(&mut self, master_graph: &LGraph) {
        // The sizes (in pixels) are approximated, because the layering isn't final in this
        // phase.
        self.node_size_affix = master_graph
            .get_property(LayeredOptions::SPACING_NODE_NODE)
            .unwrap_or(20.0);
        self.dummy_size = master_graph
            .get_property(LayeredOptions::SPACING_EDGE_NODE_BETWEEN_LAYERS)
            .unwrap_or(10.0);

        let graph_layers = master_graph.layers().clone();
        self.max_height = graph_layers.len() as i32;
        let mut layer_id = self.max_height - 1;
        let mut node_id = 0_i32;
        self.max_width = 0;
        self.max_width_pixel = 0.0;
        // `Lists.newArrayList(new Integer[maxHeight])`: every layer id is set below.
        self.current_width = Rc::new(RefCell::new(vec![0; graph_layers.len()]));
        self.current_width_pixel = Rc::new(RefCell::new(vec![0.0; graph_layers.len()]));

        // Set ids for all layers and nodes. Layer ids are reversed for easier handling in the
        // heuristic.
        for layer in &graph_layers {
            let layer_nodes = {
                let mut layer_guard = layer.lock();
                layer_guard.graph_element().id = layer_id;
                layer_guard.nodes().clone()
            };
            for node in &layer_nodes {
                node.lock().shape().graph_element().id = node_id;
                node_id += 1;
            }
            layer_id -= 1;
        }

        let node_count = node_id as usize;
        self.layers = vec![0; node_count];
        self.degree_diff = vec![[0; 3]; node_count];
        self.node_height = vec![0.0; node_count];
        self.incoming_source_ids = vec![Vec::new(); node_count];
        self.nodes = Vec::with_capacity(node_count);
        self.nodes_with_incoming_edges = Vec::new();
        // Will contain the number of dummy nodes between the layers.
        let mut dummy_baggage = 0_i32;
        self.dummy_node_count = 0;

        // Calculate the differences and determine all nodes with incoming edges.
        for layer in &graph_layers {
            let (layer_id, layer_nodes) = {
                let mut layer_guard = layer.lock();
                let id = layer_guard.graph_element().id;
                (id, layer_guard.nodes().clone())
            };
            let mut incoming = 0_i32;
            let mut outcoming = 0_i32;
            let layer_size = layer_nodes.len() as i32;
            let mut layer_size_pixel = 0.0_f64;

            for node in &layer_nodes {
                let (node_id, height, incoming_edges, outgoing_edges) = {
                    let mut node_guard = node.lock();
                    let id = node_guard.shape().graph_element().id;
                    let height = node_guard.shape().size_ref().y;
                    (
                        id,
                        height,
                        node_guard.incoming_edges(),
                        node_guard.outgoing_edges(),
                    )
                };
                let node_index = node_id as usize;
                self.layers[node_index] = layer_id;
                // Accumulate the width of every node.
                layer_size_pixel += height + self.node_size_affix;
                let in_degree = incoming_edges.len() as i32;
                let out_degree = outgoing_edges.len() as i32;
                self.degree_diff[node_index] = [out_degree - in_degree, in_degree, out_degree];
                incoming += in_degree;
                outcoming += out_degree;
                if in_degree > 0 {
                    self.nodes_with_incoming_edges.push(node_index);
                }
                self.node_height[node_index] = height;
                self.incoming_source_ids[node_index] = incoming_edges
                    .iter()
                    .map(|edge| {
                        let source = edge.lock().source();
                        let source_node = source.and_then(|port| port.lock().node());
                        source_node.map(|source_node| source_node.lock().shape().graph_element().id)
                    })
                    .collect();
                self.nodes.push(node.clone());
            }

            // Edges that end here don't create dummy nodes in this layer.
            dummy_baggage -= incoming;
            // The actual width considering original plus dummy nodes.
            let nodes_n_dummies = layer_size + dummy_baggage;
            // Add the width of the dummy nodes in the layer.
            layer_size_pixel += f64::from(dummy_baggage) * self.dummy_size;

            list_set(&self.current_width, layer_id, nodes_n_dummies);
            list_set(&self.current_width_pixel, layer_id, layer_size_pixel);
            self.max_width = self.max_width.max(nodes_n_dummies);
            self.max_width_pixel = java_max(self.max_width_pixel, layer_size_pixel);
            // Calculate the number of dummy nodes in the graph.
            self.dummy_node_count += dummy_baggage;
            // All outgoing edges of this layer might create dummy nodes in other layers.
            dummy_baggage += outcoming;
        }
    }

    /// Sets the layer and node ids and builds the layer map for the model order node promotion.
    fn precalculate_and_set_information_model_order(&mut self, master_graph: &LGraph) {
        self.bi_layer_map = BiLinkedHashMultiMap::new();
        let graph_layers = master_graph.layers().clone();
        let mut node_id = 0_i32;
        for (layer_id, layer) in (0_i32..).zip(&graph_layers) {
            let layer_nodes = {
                let mut layer_guard = layer.lock();
                layer_guard.graph_element().id = layer_id;
                layer_guard.nodes().clone()
            };
            for node in &layer_nodes {
                node.lock().shape().graph_element().id = node_id;
                node_id += 1;
            }
        }

        // Build the layer map. Java sorts the node list of each layer itself with
        // `List.sort`. The comparator answers 0 when one of the nodes has no model order, so it
        // is not a total order and only Java's `TimSort` gives the Java result.
        let left_to_right = self.promotion_strategy == NodePromotionStrategy::ModelOrderLeftToRight;
        for layer in &graph_layers {
            let layer_nodes = layer.lock().nodes().clone();
            let mut keyed_nodes: Vec<(LNodeRef, Option<i32>)> = layer_nodes
                .into_iter()
                .map(|node| {
                    let model_order = node.lock().model_order();
                    (node, model_order)
                })
                .collect();
            java_tim_sort(&mut keyed_nodes, |o1, o2| match (o1.1, o2.1) {
                (Some(first), Some(second)) => {
                    if left_to_right {
                        // MODEL_ORDER_NODE_COMPARATOR_DESC
                        second.wrapping_sub(first)
                    } else {
                        // MODEL_ORDER_NODE_COMPARATOR_ASC
                        first.wrapping_sub(second)
                    }
                }
                _ => 0,
            });
            let sorted_nodes: Vec<LNodeRef> =
                keyed_nodes.into_iter().map(|(node, _)| node).collect();
            let key = {
                let mut layer_guard = layer.lock();
                *layer_guard.nodes_mut() = sorted_nodes.clone();
                layer_guard.graph_element().id
            };
            let boxed_key = self.bi_layer_map.box_key(key);
            self.bi_layer_map.put_all(boxed_key, &sorted_nodes);
        }
    }

    /// A node is promoted by model order if all nodes in its layer have a smaller model order
    /// and a node in the next layer has a smaller model order. Nodes are only moved to a higher
    /// layer (a layer with a smaller id for right to left).
    fn model_order_node_promotion(&mut self, left_to_right: bool) {
        loop {
            let mut something_changed = false;
            let mut current_layer_id: i32 = if left_to_right {
                (self.bi_layer_map.key_count() as i32).wrapping_sub(2)
            } else {
                1
            };
            while if left_to_right {
                current_layer_id >= 0
            } else {
                current_layer_id < self.bi_layer_map.key_count() as i32
            } {
                // Java holds the list of the layer while nodes leave it. The list of a key is
                // never replaced, so reading it again by key gives the same list. For a key
                // without a list Java gets a new empty list, and nothing is read from it.
                let mut node_index: i32 = 0;
                while (node_index as usize) < self.bi_layer_map.values_len(current_layer_id) {
                    let node = self
                        .bi_layer_map
                        .value_at(current_layer_id, node_index as usize);
                    if self.promote_by_model_order_if_allowed(
                        &node,
                        current_layer_id,
                        left_to_right,
                    ) {
                        // Select the next node, which is now at the same index.
                        node_index -= 1;
                        something_changed = true;
                    }
                    node_index += 1;
                }
                current_layer_id =
                    current_layer_id.wrapping_add(if left_to_right { -1 } else { 1 });
            }
            if !something_changed {
                break;
            }
        }
    }

    /// The body of the node loop of `modelOrderNodePromotion`. Returns true if it promoted the
    /// node.
    fn promote_by_model_order_if_allowed(
        &mut self,
        node: &LNodeRef,
        current_layer_id: i32,
        left_to_right: bool,
    ) -> bool {
        // Only nodes that have a model order can sensibly be promoted using model order.
        let Some(node_model_order) = node.lock().model_order() else {
            return false;
        };
        // The last/first node shall not be promoted if no other node is there to compare it to.
        if self.bi_layer_map.is_maximal_key(current_layer_id)
            && self.promotion_strategy == NodePromotionStrategy::ModelOrderLeftToRight
            || self.bi_layer_map.is_minimal_key(current_layer_id)
                && self.promotion_strategy == NodePromotionStrategy::ModelOrderRightToLeft
        {
            return false;
        }
        // Check whether this layer has a model order that prevents node promotion.
        let mut shall_be_promoted = true;
        for other_node in self.bi_layer_map.values(current_layer_id) {
            if let Some(other_model_order) = other_node.lock().model_order() {
                if left_to_right && node_model_order < other_model_order
                    || !left_to_right && node_model_order > other_model_order
                {
                    // If one node in the same layer as the current node exists with a bigger
                    // model order the current node cannot be promoted.
                    shall_be_promoted = false;
                }
            }
        }
        if !shall_be_promoted {
            return false;
        }

        // All nodes of the current layer of the node have a smaller/bigger model order. If the
        // next layer has a node with a smaller/bigger model order, promote the current node.
        let next_layer_id = if left_to_right {
            current_layer_id.wrapping_add(1)
        } else {
            current_layer_id.wrapping_sub(1)
        };
        let node_id = node_id_field(node);
        let mut model_order_allows_promotion = false;
        let mut promote_through_dummy_layer = true;
        let mut contains_labels = false;
        // The layers of the graph are only changed at the end, so the map is read.
        for next_layer_node in self.bi_layer_map.values(next_layer_id) {
            let (next_model_order, next_node_type) = {
                let guard = next_layer_node.lock();
                (guard.model_order(), guard.node_type())
            };
            if let Some(next_model_order) = next_model_order {
                if node_id_field(next_layer_node) != node_id {
                    model_order_allows_promotion |= if left_to_right {
                        next_model_order < node_model_order
                    } else {
                        next_model_order > node_model_order
                    };
                    promote_through_dummy_layer = false;
                }
            } else if !model_order_allows_promotion && promote_through_dummy_layer {
                // If the promotion status of the current node is unclear, check whether the
                // node can be promoted through a label layer. There are currently no dummy
                // nodes, only label nodes.
                if next_node_type == NodeType::Label {
                    contains_labels = true;
                    // Check whether this label node is connected to the current node and
                    // whether it cannot be moved, i.e. its target is in the next layer and the
                    // node is in the previous one.
                    let node_connected_to_next_layer = if left_to_right {
                        first_incoming_source_node(next_layer_node)
                    } else {
                        first_outgoing_target_node(next_layer_node)
                    };
                    if Arc::ptr_eq(&node_connected_to_next_layer, node) {
                        // The next layer is a label layer. The current node can be promoted over
                        // it if the connected node is more than 2 layers away.
                        let connected_node = if left_to_right {
                            first_outgoing_target_node(next_layer_node)
                        } else {
                            first_incoming_source_node(next_layer_node)
                        };
                        let distance = if left_to_right {
                            let connected = self.layer_key_value(&connected_node);
                            connected
                                .wrapping_sub(self.layer_key_value(&node_connected_to_next_layer))
                        } else {
                            let source = self.layer_key_value(&node_connected_to_next_layer);
                            source.wrapping_sub(self.layer_key_value(&connected_node))
                        };
                        if distance <= 2 {
                            promote_through_dummy_layer = false;
                        }
                    }
                }
            }
        }
        if contains_labels && promote_through_dummy_layer {
            // Check whether the current node has a long enough edge to move through the whole
            // label layer.
            let connected_node = if left_to_right {
                first_outgoing_target_node(node)
            } else {
                first_incoming_source_node(node)
            };
            let distance = if left_to_right {
                let connected = self.layer_key_value(&connected_node);
                connected.wrapping_sub(self.layer_key_value(node))
            } else {
                let own = self.layer_key_value(node);
                own.wrapping_sub(self.layer_key_value(&connected_node))
            };
            if distance <= 2 && connected_node.lock().node_type() == NodeType::Normal {
                promote_through_dummy_layer = false;
            }
        }
        // If the node can be promoted from a normal or mixed layer or from a label layer, it is
        // promoted.
        if model_order_allows_promotion || promote_through_dummy_layer {
            let mut nodes_to_promote = self.promote_node_by_model_order(node, left_to_right);
            // Promote the nodes to promote, which again give other nodes to promote, until all
            // nodes are promoted.
            while let Some(node_to_promote) = nodes_to_promote.pop_first() {
                let more = self.promote_node_by_model_order(&node_to_promote, left_to_right);
                nodes_to_promote.add_all(more);
            }
            return true;
        }
        false
    }

    /// `biLayerMap.getKey(node)` unboxed to an `int`.
    fn layer_key_value(&self, node: &LNodeRef) -> i32 {
        match self.bi_layer_map.get_key(node) {
            Some(key) => key.value(),
            None => panic!("{NODE_WITHOUT_LAYER_ID_MESSAGE}"),
        }
    }

    /// Promotes a node and returns the connected nodes that must be promoted with it.
    fn promote_node_by_model_order(
        &mut self,
        node: &LNodeRef,
        left_to_right: bool,
    ) -> LinkedNodeSet {
        // Promote the node.
        let old_layer_id = self.layer_key_value(node);
        let new_layer_id = if left_to_right {
            old_layer_id.wrapping_add(1)
        } else {
            old_layer_id.wrapping_sub(1)
        };
        let boxed_key = self.bi_layer_map.box_key(new_layer_id);
        self.bi_layer_map.put(boxed_key, node);

        // Recursively promote connected nodes if necessary.
        let mut nodes_to_promote = LinkedNodeSet::default();
        let edges = if left_to_right {
            node.lock().outgoing_edges()
        } else {
            node.lock().incoming_edges()
        };
        for edge in edges {
            let end_port = if left_to_right {
                edge.lock().target()
            } else {
                edge.lock().source()
            };
            let next_node = end_port
                .and_then(|port| port.lock().node())
                .unwrap_or_else(|| panic!("{MISSING_EDGE_END_MESSAGE}"));
            // If the current node is now in the same layer as a node connected to it, promote
            // the connected node. Java compares the two `Integer` objects with `==`.
            let next_key = self.bi_layer_map.get_key(&next_node);
            let node_key = self.bi_layer_map.get_key(node);
            let same_object = match (next_key, node_key) {
                (Some(next_key), Some(node_key)) => next_key.same_object(node_key),
                (None, None) => true,
                _ => false,
            };
            if same_object {
                nodes_to_promote.add(next_node);
            }
        }
        nodes_to_promote
    }

    /// Handles the promotion: the outer loop of Nikolov et al. with more criteria.
    ///
    /// `funky` gets the number of reduced dummy nodes and the number of iterations and says
    /// whether the promotion may go on after the running iteration.
    fn promotion_magic(&mut self, funky: impl Fn(i32, i32) -> bool) {
        let mut iteration_counter = 0_i32;
        let mut reduced_dummies = 0_i32;

        let mut layering_backup = self.layers.clone();
        let mut dummy_backup = self.dummy_node_count;
        let mut height_backup = self.max_height;
        // Java assigns the lists themselves here, not copies.
        let mut current_width_backup = Rc::clone(&self.current_width);
        let mut current_width_pixel_backup = Rc::clone(&self.current_width_pixel);

        loop {
            let mut promotions = 0_i32;
            // Start the promotion for all nodes with incoming edges.
            for index in 0..self.nodes_with_incoming_edges.len() {
                let node_id = self.nodes_with_incoming_edges[index];
                let promotion_pair = self.promote_node(node_id);

                // NIKOLOV and NIKOLOV_PIXEL consider the actual width while the nodes are
                // promoted, so they can cancel a legitimate promotion because of an exceeded
                // maximal width.
                let mut apply = true;
                if self.promotion_strategy == NodePromotionStrategy::Nikolov
                    || self.promotion_strategy == NodePromotionStrategy::NikolovPixel
                {
                    apply = promotion_pair.1;
                }

                if promotion_pair.0 < 0 && apply {
                    // The promotion is valid and is applied.
                    promotions += 1;
                    layering_backup = self.layers.clone();
                    self.dummy_node_count = self.dummy_node_count.wrapping_add(promotion_pair.0);
                    reduced_dummies = reduced_dummies
                        .wrapping_add(dummy_backup.wrapping_sub(self.dummy_node_count));
                    dummy_backup = self.dummy_node_count.wrapping_add(promotion_pair.0);
                    height_backup = self.max_height;
                    current_width_backup = copy_list(&self.current_width);
                    current_width_pixel_backup = copy_list(&self.current_width_pixel);
                } else {
                    // The promotion is invalid and the last valid state is restored.
                    self.layers = layering_backup.clone();
                    self.dummy_node_count = dummy_backup;
                    self.current_width = copy_list(&current_width_backup);
                    self.current_width_pixel = copy_list(&current_width_pixel_backup);
                    self.max_height = height_backup;
                }
            }
            iteration_counter = iteration_counter.wrapping_add(1);
            // The stopping criterion of Nikolov et al. and the criterion for earlier stopping.
            let promotion_flag = promotions != 0 && funky(reduced_dummies, iteration_counter);
            if !promotion_flag {
                break;
            }
        }
    }

    /// The node promotion heuristic of the paper, on the array that holds the layer of each
    /// node.
    ///
    /// Returns the estimated difference of dummy nodes after the promotion (negative for fewer
    /// dummy nodes) and whether the maximal accepted width was kept while promoting the node.
    fn promote_node(&mut self, node_id: usize) -> (i32, bool) {
        let mut max_width_not_exceeded = true;
        let mut dummydiff = 0_i32;
        let mut node_layer_pos = self.layers[node_id];
        let node_size = self.node_height[node_id] + self.node_size_affix;
        let dummies_built = self.degree_diff[node_id][2];

        // The width of the layer the node comes from loses the node and gains the dummy nodes
        // of its outgoing edges.
        let width = list_get(&self.current_width, node_layer_pos);
        list_set(
            &self.current_width,
            node_layer_pos,
            width.wrapping_sub(1).wrapping_add(dummies_built),
        );
        let width_pixel = list_get(&self.current_width_pixel, node_layer_pos);
        list_set(
            &self.current_width_pixel,
            node_layer_pos,
            width_pixel - node_size + f64::from(dummies_built) * self.dummy_size,
        );

        // The index of the layer for the promoted node.
        node_layer_pos = node_layer_pos.wrapping_add(1);
        if node_layer_pos >= self.max_height {
            self.max_height = self.max_height.wrapping_add(1);
            self.current_width.borrow_mut().push(1);
            self.current_width_pixel.borrow_mut().push(node_size);
        } else {
            // The width of the layer the node is promoted to gains the node and loses the dummy
            // nodes of its incoming edges.
            let dummies_reduced = self.degree_diff[node_id][1];
            let width = list_get(&self.current_width, node_layer_pos);
            list_set(
                &self.current_width,
                node_layer_pos,
                width.wrapping_add(1).wrapping_sub(dummies_reduced),
            );
            let width_pixel = list_get(&self.current_width_pixel, node_layer_pos);
            list_set(
                &self.current_width_pixel,
                node_layer_pos,
                width_pixel + node_size - f64::from(dummies_reduced) * self.dummy_size,
            );
        }

        // If the width is considered, a promotion that exceeds the maximal width in the
        // previous or the new layer is not applied.
        if (self.promotion_strategy == NodePromotionStrategy::Nikolov
            && (list_get(&self.current_width, node_layer_pos) > self.max_width
                || list_get(&self.current_width, node_layer_pos.wrapping_sub(1)) > self.max_width))
            || (self.promotion_strategy == NodePromotionStrategy::NikolovPixel
                && (list_get(&self.current_width_pixel, node_layer_pos) > self.max_width_pixel
                    || list_get(&self.current_width_pixel, node_layer_pos.wrapping_sub(1))
                        > self.max_width_pixel))
        {
            max_width_not_exceeded = false;
        }

        // Promote the preceding nodes in the neighbouring layer recursively and calculate the
        // difference of dummy nodes.
        for edge_index in 0..self.incoming_source_ids[node_id].len() {
            let master_node_id = match self.incoming_source_ids[node_id][edge_index] {
                Some(id) => id,
                None => panic!("{MISSING_EDGE_END_MESSAGE}"),
            };
            let master_node_index = node_index_in_range(master_node_id, self.layers.len());
            if self.layers[master_node_index] == node_layer_pos {
                let promotion = ensure_sufficient_stack(|| self.promote_node(master_node_index));
                dummydiff = dummydiff.wrapping_add(promotion.0);
                max_width_not_exceeded = max_width_not_exceeded && promotion.1;
            }
        }

        self.layers[node_id] = node_layer_pos;
        dummydiff = dummydiff.wrapping_add(self.degree_diff[node_id][0]);

        (dummydiff, max_width_not_exceeded)
    }

    /// Applies the layering of the node promotion heuristic to the graph.
    fn set_new_layering(&self, layered_graph: &mut LGraph) {
        let graph_ref = graph_ref_for(layered_graph);
        // The layers get reversed ids so that they fit to the ids stored for the nodes.
        let mut lay_list: Vec<LayerRef> = Vec::new();
        let mut i = 0_i32;
        while i <= self.max_height {
            let la_la_layer = Layer::new(&graph_ref);
            la_la_layer.lock().graph_element().id = self.max_height - i;
            lay_list.push(la_la_layer);
            i += 1;
        }

        // Assign all nodes to the layers created before.
        for (node_id, node) in self.nodes.iter().enumerate() {
            let index = self.max_height.wrapping_sub(self.layers[node_id]);
            let layer = usize::try_from(index)
                .ok()
                .and_then(|index| lay_list.get(index))
                .cloned()
                .unwrap_or_else(|| panic!("{LAYER_INDEX_OUT_OF_RANGE_MESSAGE}"));
            LNode::set_layer(node, Some(layer));
        }

        // Remove the layers that don't contain any nodes.
        lay_list.retain(|layer| !layer.lock().nodes().is_empty());
        layered_graph.layers_mut().clear();
        layered_graph.layers_mut().extend(lay_list);
    }

    /// Applies the layering of the model order node promotion to the graph.
    fn set_new_layering_model_order(&self, layered_graph: &mut LGraph) {
        let graph_ref = graph_ref_for(layered_graph);
        let mut layer_list: Vec<LayerRef> = Vec::new();
        layered_graph.layers_mut().clear();
        for layer_index in self.bi_layer_map.sorted_keys() {
            let layer_nodes = self.bi_layer_map.values(layer_index);
            if !layer_nodes.is_empty() {
                let new_layer = Layer::new(&graph_ref);
                layer_list.push(new_layer.clone());
                new_layer.lock().graph_element().id = layer_index;
                for node in layer_nodes {
                    LNode::set_layer(node, Some(new_layer.clone()));
                }
            }
        }
        // Apply the new layering.
        layered_graph.layers_mut().extend(layer_list);
    }
}

/// `LinkedHashSet<LNode>` as `promoteNodeByModelOrder` and its caller use it: insertion order,
/// no duplicates, the first element is taken out with `iterator().next()` and `remove`.
#[derive(Default)]
struct LinkedNodeSet {
    order: VecDeque<LNodeRef>,
    members: HashSet<usize>,
}

impl LinkedNodeSet {
    fn add(&mut self, node: LNodeRef) {
        if self.members.insert(Arc::as_ptr(&node) as usize) {
            self.order.push_back(node);
        }
    }

    fn add_all(&mut self, other: LinkedNodeSet) {
        for node in other.order {
            self.add(node);
        }
    }

    fn pop_first(&mut self) -> Option<LNodeRef> {
        let node = self.order.pop_front()?;
        self.members.remove(&(Arc::as_ptr(&node) as usize));
        Some(node)
    }
}

/// The graph that new layers belong to.
fn graph_ref_for(layered_graph: &LGraph) -> LGraphRef {
    if let Some(layer) = layered_graph.layers().first() {
        if let Some(graph_ref) = layer.lock().graph() {
            return graph_ref;
        }
    }
    for layer in layered_graph.layers() {
        let first_node = layer.lock().nodes().first().cloned();
        if let Some(graph_ref) = first_node.and_then(|node| node.lock().graph()) {
            return graph_ref;
        }
    }
    // A graph without layers has no nodes: the new layers stay empty and are dropped.
    LGraph::new()
}

/// The `id` field of a node.
fn node_id_field(node: &LNodeRef) -> i32 {
    node.lock().shape().graph_element().id
}

/// `node.getIncomingEdges().iterator().next().getSource().getNode()`.
fn first_incoming_source_node(node: &LNodeRef) -> LNodeRef {
    let edge = node
        .lock()
        .incoming_edges()
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("{MISSING_EDGE_MESSAGE}"));
    let source = edge.lock().source();
    source
        .and_then(|port| port.lock().node())
        .unwrap_or_else(|| panic!("{MISSING_EDGE_END_MESSAGE}"))
}

/// `node.getOutgoingEdges().iterator().next().getTarget().getNode()`.
fn first_outgoing_target_node(node: &LNodeRef) -> LNodeRef {
    let edge = node
        .lock()
        .outgoing_edges()
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("{MISSING_EDGE_MESSAGE}"));
    let target = edge.lock().target();
    target
        .and_then(|port| port.lock().node())
        .unwrap_or_else(|| panic!("{MISSING_EDGE_END_MESSAGE}"))
}

/// An `int` node id as an index into the arrays of the heuristic.
fn node_index_in_range(id: i32, len: usize) -> usize {
    match usize::try_from(id) {
        Ok(index) if index < len => index,
        _ => panic!("{NODE_ID_OUT_OF_RANGE_MESSAGE}"),
    }
}

/// `list.get(index)` of a Java list.
fn list_get<T: Copy>(list: &SharedList<T>, index: i32) -> T {
    let list = list.borrow();
    match usize::try_from(index)
        .ok()
        .and_then(|index| list.get(index))
    {
        Some(value) => *value,
        None => panic!("{LAYER_INDEX_OUT_OF_RANGE_MESSAGE}"),
    }
}

/// `list.set(index, value)` of a Java list.
fn list_set<T>(list: &SharedList<T>, index: i32, value: T) {
    let mut list = list.borrow_mut();
    match usize::try_from(index)
        .ok()
        .and_then(|index| list.get_mut(index))
    {
        Some(slot) => *slot = value,
        None => panic!("{LAYER_INDEX_OUT_OF_RANGE_MESSAGE}"),
    }
}

/// `(int) Math.ceil(value)`: Java's cast saturates and maps NaN to 0, as `as` does.
fn java_ceil_to_int(value: f64) -> i32 {
    value.ceil() as i32
}
