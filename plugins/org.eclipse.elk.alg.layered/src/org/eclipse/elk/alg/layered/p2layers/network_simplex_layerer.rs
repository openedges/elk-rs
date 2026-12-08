use rustc_hash::FxHashMap;
use std::sync::Arc;
use std::sync::LazyLock;

use org_eclipse_elk_alg_common::org::eclipse::elk::alg::common::networksimplex::FlatNetworkSimplex;
use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_phase::ILayoutPhase;
use org_eclipse_elk_core::org::eclipse::elk::core::alg::layout_processor_configuration::LayoutProcessorConfiguration;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;

use crate::org::eclipse::elk::alg::layered::graph::{LGraph, LNodeRef, Layer};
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

const ITER_LIMIT_FACTOR: i32 = 4;

pub struct NetworkSimplexLayerer {
    node_visited: Vec<bool>,
    component_indices: Vec<usize>,
}

impl NetworkSimplexLayerer {
    pub fn new() -> Self {
        NetworkSimplexLayerer {
            node_visited: Vec::new(),
            component_indices: Vec::new(),
        }
    }

    /// Lock-free recursive DFS over pre-built flat CSR adjacency list.
    fn dfs_flat(
        idx: usize,
        adj_off: &[usize],
        adj_data: &[usize],
        visited: &mut [bool],
        component: &mut Vec<usize>,
    ) {
        if visited[idx] {
            return;
        }
        visited[idx] = true;
        component.push(idx);

        for &neighbor in &adj_data[adj_off[idx]..adj_off[idx + 1]] {
            ensure_sufficient_stack(|| {
                Self::dfs_flat(neighbor, adj_off, adj_data, visited, component)
            });
        }
    }
}

impl Default for NetworkSimplexLayerer {
    fn default() -> Self {
        Self::new()
    }
}

impl ILayoutPhase<LayeredPhases, LGraph> for NetworkSimplexLayerer {
    fn process(&mut self, layered_graph: &mut LGraph, monitor: &mut dyn IElkProgressMonitor) {
        monitor.begin("Network simplex layering", 1.0);

        let thoroughness = layered_graph
            .get_property(LayeredOptions::THOROUGHNESS)
            .unwrap_or(7)
            * ITER_LIMIT_FACTOR;
        let nodes = layered_graph.layerless_nodes().clone();
        let num_nodes = nodes.len();
        if num_nodes == 0 {
            monitor.done();
            return;
        }

        // Single pass: set node IDs and map node Arc pointer -> dense index.
        let mut ptr_to_idx: FxHashMap<usize, usize> =
            FxHashMap::with_capacity_and_hasher(num_nodes, Default::default());
        for (index, node) in nodes.iter().enumerate() {
            ptr_to_idx.insert(Arc::as_ptr(node) as usize, index);
            node.lock().shape().graph_element().id = index as i32;
        }

        // Single pass: build flat undirected adjacency CSR (for connected components) AND
        // flat directed outgoing edge CSR (for FlatNetworkSimplex), preserving exact port/edge order.
        let mut adj_off = Vec::with_capacity(num_nodes + 1);
        let mut adj_data = Vec::with_capacity(num_nodes * 4);
        let mut out_off = Vec::with_capacity(num_nodes + 1);
        let mut out_edges: Vec<(usize, f64)> = Vec::with_capacity(num_nodes * 2);
        adj_off.push(0);
        out_off.push(0);

        for (i, node) in nodes.iter().enumerate() {
            let node_guard = node.lock();
            for port in node_guard.ports() {
                let port_guard = port.lock();
                for edge in port_guard.incoming_edges() {
                    let src_ptr = edge.lock().source_node_ptr_cached();
                    if src_ptr != 0 {
                        if let Some(&j) = ptr_to_idx.get(&src_ptr) {
                            adj_data.push(j);
                        }
                    }
                }
                for edge in port_guard.outgoing_edges() {
                    let (src_ptr, tgt_ptr, priority) = {
                        let e = edge.lock();
                        (
                            e.source_node_ptr_cached(),
                            e.target_node_ptr_cached(),
                            e.get_property(LayeredOptions::PRIORITY_SHORTNESS)
                                .unwrap_or(1),
                        )
                    };
                    if tgt_ptr != 0 {
                        if let Some(&j) = ptr_to_idx.get(&tgt_ptr) {
                            adj_data.push(j);
                            if src_ptr != tgt_ptr && i != j {
                                let weight = (priority.max(1)) as f64;
                                out_edges.push((j, weight));
                            }
                        }
                    }
                }
            }
            adj_off.push(adj_data.len());
            out_off.push(out_edges.len());
        }

        // Find connected components via lock-free DFS (largest component first, Java parity).
        if self.node_visited.len() < num_nodes {
            self.node_visited = vec![false; num_nodes];
        } else {
            self.node_visited.fill(false);
        }
        let mut connected_components: Vec<Vec<usize>> = Vec::new();
        for start in 0..num_nodes {
            if self.node_visited[start] {
                continue;
            }
            self.component_indices.clear();
            Self::dfs_flat(
                start,
                &adj_off,
                &adj_data,
                &mut self.node_visited,
                &mut self.component_indices,
            );
            if connected_components.is_empty()
                || connected_components[0].len() < self.component_indices.len()
            {
                connected_components.insert(0, self.component_indices.clone());
            } else {
                connected_components.push(self.component_indices.clone());
            }
        }

        let mut global_to_local = vec![usize::MAX; num_nodes];
        let mut previous_layering_node_counts: Option<Vec<i32>> = None;

        for (idx, component) in connected_components.iter().enumerate() {
            let comp_len = component.len();
            // Java parity: (int) Math.sqrt(connComp.size()) -> floor(sqrt(n)) for n >= 1
            let iter_limit = thoroughness * (comp_len as f64).sqrt() as i32;

            for (local_i, &global_u) in component.iter().enumerate() {
                global_to_local[global_u] = local_i;
            }

            let mut simplex_edges = Vec::with_capacity(comp_len * 2);
            for (local_u, &global_u) in component.iter().enumerate() {
                for &(global_v, weight) in &out_edges[out_off[global_u]..out_off[global_u + 1]] {
                    let local_v = global_to_local[global_v];
                    if local_v != usize::MAX {
                        simplex_edges.push((local_u, local_v, 1, weight));
                    }
                }
            }

            let mut simplex = FlatNetworkSimplex::new(comp_len, simplex_edges);
            simplex
                .with_iteration_limit(iter_limit)
                .with_previous_layering(previous_layering_node_counts.as_deref())
                .with_balancing(true);

            let mut sub_monitor = monitor.sub_task(1.0 / connected_components.len() as f32);
            sub_monitor.begin("Network simplex", 1.0);
            let result = simplex.execute();
            sub_monitor.done();

            // Clear global_to_local entries for next component.
            for &global_u in component {
                global_to_local[global_u] = usize::MAX;
            }

            // Assign layers in exact post-reattachment node order (preserving intra-layer node order).
            for &local_u in &result.node_order {
                let layer = result.layers[local_u] as usize;
                let l_node: &LNodeRef = &nodes[component[local_u]];

                while layered_graph.layers().len() <= layer {
                    let graph_ref = l_node.lock().graph().unwrap_or_default();
                    layered_graph.layers_mut().push(Layer::new(&graph_ref));
                }

                if let Some(layer_ref) = layered_graph.layers().get(layer).cloned() {
                    crate::org::eclipse::elk::alg::layered::graph::LNode::set_layer(
                        l_node,
                        Some(layer_ref),
                    );
                }
            }

            if connected_components.len() > 1 {
                let mut counts = vec![0i32; layered_graph.layers().len()];
                for (layer_idx, layer) in layered_graph.layers().iter().enumerate() {
                    let layer_guard = layer.lock();
                    counts[layer_idx] = layer_guard.nodes().len() as i32;
                }
                previous_layering_node_counts = Some(counts);
            }

            if idx + 1 == connected_components.len() {
                previous_layering_node_counts = None;
            }
        }

        layered_graph.layerless_nodes_mut().clear();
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
