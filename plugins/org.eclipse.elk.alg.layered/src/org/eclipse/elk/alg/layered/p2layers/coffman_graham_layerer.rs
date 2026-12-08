use std::cmp::Ordering;
use std::sync::Arc;
use std::sync::LazyLock;

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_phase::ILayoutPhase;
use org_eclipse_elk_core::org::eclipse::elk::core::alg::layout_processor_configuration::LayoutProcessorConfiguration;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;

use crate::org::eclipse::elk::alg::layered::graph::{
    LEdgeRef, LGraph, LGraphRef, LNode, LNodeRef, Layer, LayerRef,
};
use crate::org::eclipse::elk::alg::layered::intermediate::IntermediateProcessorStrategy;
use crate::org::eclipse::elk::alg::layered::options::LayeredOptions;
use crate::org::eclipse::elk::alg::layered::LayeredPhases;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;

static BASELINE_PROCESSING_CONFIGURATION: LazyLock<
    LayoutProcessorConfiguration<LayeredPhases, LGraph>,
> = LazyLock::new(|| {
    let mut config = LayoutProcessorConfiguration::create();
    config
        .add_before(
            LayeredPhases::P1CycleBreaking,
            Arc::new(IntermediateProcessorStrategy::EdgeAndLayerConstraintEdgeReverser),
        )
        .add_before(
            LayeredPhases::P2Layering,
            Arc::new(IntermediateProcessorStrategy::LayerConstraintPreprocessor),
        )
        .add_before(
            LayeredPhases::P3NodeOrdering,
            Arc::new(IntermediateProcessorStrategy::LayerConstraintPostprocessor),
        );
    config
});

pub struct CoffmanGrahamLayerer {
    node_mark: Vec<bool>,
    /// The nodes whose successors `dfs` is following.
    node_on_path: Vec<bool>,
    edge_mark: Vec<bool>,
    in_deg: Vec<i32>,
    out_deg: Vec<i32>,
    topo_ord: Vec<i32>,
    in_topo: Vec<Vec<i32>>,
}

impl CoffmanGrahamLayerer {
    pub fn new() -> Self {
        CoffmanGrahamLayerer {
            node_mark: Vec::new(),
            node_on_path: Vec::new(),
            edge_mark: Vec::new(),
            in_deg: Vec::new(),
            out_deg: Vec::new(),
            topo_ord: Vec::new(),
            in_topo: Vec::new(),
        }
    }

    fn transitive_reduction(&mut self, nodes: &[LNodeRef]) {
        for start in nodes {
            self.node_mark.fill(false);
            let outgoing = start
                .lock().outgoing_edges();
            for edge in outgoing {
                let target = edge
                    .lock().target()
                    .and_then(|port| port.lock().node());
                if let Some(target) = target {
                    self.dfs(start, &target);
                }
            }
        }
    }

    fn dfs(&mut self, start: &LNodeRef, node: &LNodeRef) {
        let node_index = node_id(node);
        if node_index < self.node_mark.len() && self.node_mark[node_index] {
            return;
        }
        if node_index < self.node_on_path.len() {
            // Java marks a node only after following its successors, so it follows a cycle
            // again and again until it ends with a `StackOverflowError`.
            if self.node_on_path[node_index] {
                panic!(
                    "org.eclipse.elk.core.UnsupportedGraphException: The Coffman-Graham layerer found a cycle: the cycle breaker left edges that lead back to a node."
                );
            }
            self.node_on_path[node_index] = true;
        }

        let outgoing = node
            .lock().outgoing_edges();
        for edge in outgoing {
            let target = edge
                .lock().target()
                .and_then(|port| port.lock().node());
            let Some(target) = target else {
                continue;
            };
            let incoming = target
                .lock().incoming_edges();
            for transitive in incoming {
                let source = transitive
                    .lock().source()
                    .and_then(|port| port.lock().node());
                if let Some(source) = source {
                    if Arc::ptr_eq(&source, start) {
                        let edge_index = edge_id(&transitive);
                        if edge_index < self.edge_mark.len() {
                            self.edge_mark[edge_index] = true;
                        }
                    }
                }
            }
            ensure_sufficient_stack(|| self.dfs(start, &target));
        }

        if node_index < self.node_mark.len() {
            self.node_mark[node_index] = true;
        }
        if node_index < self.node_on_path.len() {
            self.node_on_path[node_index] = false;
        }
    }

    fn compare_nodes_in_topo(&self, u: &LNodeRef, v: &LNodeRef) -> Ordering {
        let uid = node_id(u);
        let vid = node_id(v);
        let in_list_u: &[i32] = self
            .in_topo
            .get(uid)
            .map(|list| list.as_slice())
            .unwrap_or(&[]);
        let in_list_v: &[i32] = self
            .in_topo
            .get(vid)
            .map(|list| list.as_slice())
            .unwrap_or(&[]);
        let common = in_list_u.len().min(in_list_v.len());
        if common == 0 {
            return uid.cmp(&vid);
        }
        for k in 1..=common {
            let iu = in_list_u[in_list_u.len() - k];
            let iv = in_list_v[in_list_v.len() - k];
            // Java compares the boxed values with `!=`. Equal values in the `Integer` cache
            // (-128 to 127) are one object; equal values outside it are two objects, for
            // which `Integer.compare` gives 0.
            if iu != iv || !(-128..=127).contains(&iu) {
                return iu.cmp(&iv);
            }
        }
        // Java tests `hasNext()` after reading the lists backwards, so once it has read an
        // element of both lists without a difference, it says that `u` is greater than `v`.
        Ordering::Greater
    }

    fn create_layer(&self, graph_ref: &LGraphRef, layers: &mut Vec<LayerRef>) -> LayerRef {
        let layer = Layer::new(graph_ref);
        layers.push(layer.clone());
        layer
    }

    fn is_layer_full(&self, layer: &LayerRef, bound: i32) -> bool {
        let bound = if bound < 0 { 0 } else { bound as usize };
        layer.lock().nodes().len() >= bound
    }

    fn can_add(&self, node: &LNodeRef, layer: &LayerRef) -> bool {
        let outgoing = node
            .lock().outgoing_edges();
        for edge in outgoing {
            let target_layer = edge
                .lock().target()
                .and_then(|port| port.lock().node())
                .and_then(|node| node.lock().layer());
            if let Some(target_layer) = target_layer {
                if Arc::ptr_eq(&target_layer, layer) {
                    return false;
                }
            }
        }
        true
    }
}

impl Default for CoffmanGrahamLayerer {
    fn default() -> Self {
        Self::new()
    }
}

impl ILayoutPhase<LayeredPhases, LGraph> for CoffmanGrahamLayerer {
    fn process(&mut self, graph: &mut LGraph, monitor: &mut dyn IElkProgressMonitor) {
        monitor.begin("Coffman-Graham Layering", 1.0);

        let nodes = graph.layerless_nodes().clone();
        if nodes.is_empty() {
            monitor.done();
            return;
        }

        let graph_ref = nodes
            .first()
            .and_then(|node| node.lock().graph())
            .unwrap_or_default();

        let bound = graph
            .get_property(LayeredOptions::LAYERING_COFFMAN_GRAHAM_LAYER_BOUND)
            .unwrap_or(i32::MAX);

        let mut edge_index = 0usize;
        for (index, node) in nodes.iter().enumerate() {
            set_node_id(node, index as i32);
            let outgoing = node
                .lock().outgoing_edges();
            for edge in outgoing {
                set_edge_id(&edge, edge_index as i32);
                edge_index += 1;
            }
        }

        let node_count = nodes.len();
        self.node_mark = vec![false; node_count];
        self.node_on_path = vec![false; node_count];
        self.edge_mark = vec![false; edge_index];
        self.in_deg = vec![0; node_count];
        self.out_deg = vec![0; node_count];
        self.topo_ord = vec![0; node_count];
        self.in_topo = vec![Vec::new(); node_count];

        self.transitive_reduction(&nodes);

        let mut sources = JavaPriorityQueue::new();
        for node in &nodes {
            let incoming = node
                .lock().incoming_edges();
            let node_index = node_id(node);
            for edge in incoming {
                let edge_index = edge_id(&edge);
                if edge_index < self.edge_mark.len() && !self.edge_mark[edge_index] {
                    self.in_deg[node_index] += 1;
                }
            }
            if self.in_deg[node_index] == 0 {
                sources.offer(node.clone(), |a, b| self.compare_nodes_in_topo(a, b));
            }
        }

        let mut topo_index = 0;
        while let Some(node) = sources.poll(|a, b| self.compare_nodes_in_topo(a, b)) {
            let node_index = node_id(&node);
            self.topo_ord[node_index] = topo_index;
            topo_index += 1;

            let outgoing = node
                .lock().outgoing_edges();
            for edge in outgoing {
                let edge_index = edge_id(&edge);
                if edge_index < self.edge_mark.len() && self.edge_mark[edge_index] {
                    continue;
                }
                let target = edge
                    .lock().target()
                    .and_then(|port| port.lock().node());
                let Some(target) = target else {
                    continue;
                };
                let target_index = node_id(&target);
                self.in_deg[target_index] -= 1;
                self.in_topo[target_index].push(self.topo_ord[node_index]);
                if self.in_deg[target_index] == 0 {
                    sources.offer(target, |a, b| self.compare_nodes_in_topo(a, b));
                }
            }
        }

        let mut sinks = JavaPriorityQueue::new();
        let compare_sinks = |topo_ord: &[i32], a: &LNodeRef, b: &LNodeRef| {
            topo_ord[node_id(b)].cmp(&topo_ord[node_id(a)])
        };
        for node in &nodes {
            let outgoing = node
                .lock().outgoing_edges();
            let node_index = node_id(node);
            for edge in outgoing {
                let edge_index = edge_id(&edge);
                if edge_index < self.edge_mark.len() && !self.edge_mark[edge_index] {
                    self.out_deg[node_index] += 1;
                }
            }
            if self.out_deg[node_index] == 0 {
                sinks.offer(node.clone(), |a, b| compare_sinks(&self.topo_ord, a, b));
            }
        }

        let mut layers: Vec<LayerRef> = Vec::new();
        let mut current_layer = self.create_layer(&graph_ref, &mut layers);
        while let Some(node) = sinks.poll(|a, b| compare_sinks(&self.topo_ord, a, b)) {
            if self.is_layer_full(&current_layer, bound) || !self.can_add(&node, &current_layer) {
                current_layer = self.create_layer(&graph_ref, &mut layers);
            }

            LNode::set_layer(&node, Some(current_layer.clone()));

            let incoming = node
                .lock().incoming_edges();
            for edge in incoming {
                let edge_index = edge_id(&edge);
                if edge_index < self.edge_mark.len() && self.edge_mark[edge_index] {
                    continue;
                }
                let source = edge
                    .lock().source()
                    .and_then(|port| port.lock().node());
                let Some(source) = source else {
                    continue;
                };
                let source_index = node_id(&source);
                self.out_deg[source_index] -= 1;
                if self.out_deg[source_index] == 0 {
                    sinks.offer(source, |a, b| compare_sinks(&self.topo_ord, a, b));
                }
            }
        }

        for layer in layers.iter().rev() {
            graph.layers_mut().push(layer.clone());
        }
        graph.layerless_nodes_mut().clear();

        monitor.done();
    }

    fn get_layout_processor_configuration(
        &self,
        _graph: &LGraph,
    ) -> Option<LayoutProcessorConfiguration<LayeredPhases, LGraph>> {
        Some(LayoutProcessorConfiguration::create_from(
            &BASELINE_PROCESSING_CONFIGURATION,
        ))
    }
}

/// OpenJDK `java.util.PriorityQueue` with a comparator: a binary heap that makes the same
/// comparisons in the same order. Java's comparator of the sources is not consistent, so the
/// order in which the queue gives the nodes depends on the heap.
struct JavaPriorityQueue<T> {
    queue: Vec<T>,
}

impl<T> JavaPriorityQueue<T> {
    fn new() -> Self {
        JavaPriorityQueue { queue: Vec::new() }
    }

    /// Java `offer`: `siftUpUsingComparator`.
    fn offer(&mut self, element: T, cmp: impl Fn(&T, &T) -> Ordering) {
        let mut k = self.queue.len();
        self.queue.push(element);
        while k > 0 {
            let parent = (k - 1) >> 1;
            if cmp(&self.queue[k], &self.queue[parent]) != Ordering::Less {
                break;
            }
            self.queue.swap(k, parent);
            k = parent;
        }
    }

    /// Java `poll`: `siftDownUsingComparator` of the last element from the root.
    fn poll(&mut self, cmp: impl Fn(&T, &T) -> Ordering) -> Option<T> {
        let last = self.queue.pop()?;
        if self.queue.is_empty() {
            return Some(last);
        }
        let result = std::mem::replace(&mut self.queue[0], last);
        let n = self.queue.len();
        let half = n >> 1;
        let mut k = 0;
        while k < half {
            let mut child = (k << 1) + 1;
            let right = child + 1;
            if right < n && cmp(&self.queue[child], &self.queue[right]) == Ordering::Greater {
                child = right;
            }
            if cmp(&self.queue[k], &self.queue[child]) != Ordering::Greater {
                break;
            }
            self.queue.swap(k, child);
            k = child;
        }
        Some(result)
    }
}

fn node_id(node: &LNodeRef) -> usize {
    node.lock().shape().graph_element().id as usize
}

fn set_node_id(node: &LNodeRef, value: i32) {
    {
        let mut node_guard = node.lock();
        node_guard.shape().graph_element().id = value;
    }
}

fn edge_id(edge: &LEdgeRef) -> usize {
    edge.lock().graph_element().id as usize
}

fn set_edge_id(edge: &LEdgeRef, value: i32) {
    {
        let mut edge_guard = edge.lock();
        edge_guard.graph_element().id = value;
    }
}
