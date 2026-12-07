use std::sync::Arc;

use org_eclipse_elk_core::org::eclipse::elk::core::util::java_math::{java_max, java_min};
use rustc_hash::{FxHashMap, FxHashSet};

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::math::KVector;
use org_eclipse_elk_core::org::eclipse::elk::core::util::NullElkProgressMonitor;

use crate::org::eclipse::elk::alg::mrtree::graph::{TGraph, TGraphRef};
use crate::org::eclipse::elk::alg::mrtree::intermediate::graph_bounds_processor::GraphBoundsProcessor;
use crate::org::eclipse::elk::alg::mrtree::options::{InternalProperties, MrTreeOptions};

pub struct ComponentsProcessor;

impl ComponentsProcessor {
    pub fn new() -> Self {
        ComponentsProcessor
    }

    pub fn split(&self, graph: &TGraphRef) -> Vec<TGraphRef> {
        let (separate, nodes, edges, properties) = {
            let graph_guard = graph.lock();
            let separate = graph_guard
                .get_property(MrTreeOptions::SEPARATE_CONNECTED_COMPONENTS)
                .unwrap_or(true);
            (
                separate,
                graph_guard.nodes().clone(),
                graph_guard.edges().clone(),
                graph_guard.properties().clone(),
            )
        };

        if !separate {
            return vec![graph.clone()];
        }

        // Java: initialize(graph). Java indexes `incidence` and `visited` with `node.id`,
        // which the importer sets to the position of the node in the node list.
        let mut ptr_to_index: FxHashMap<usize, usize> =
            FxHashMap::with_capacity_and_hasher(nodes.len(), Default::default());
        for (idx, node) in nodes.iter().enumerate() {
            ptr_to_index.insert(Arc::as_ptr(node) as usize, idx);
        }

        // create incidence lists and add the edges to them
        let mut endpoints: Vec<(usize, usize)> = Vec::with_capacity(edges.len());
        let mut incidence: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
        for edge in &edges {
            let (source, target) = {
                let guard = edge.lock();
                (guard.source(), guard.target())
            };
            let (Some(source), Some(target)) = (source, target) else {
                endpoints.push((usize::MAX, usize::MAX));
                continue;
            };
            let source_key = Arc::as_ptr(&source) as usize;
            let target_key = Arc::as_ptr(&target) as usize;
            if let (Some(&s_idx), Some(&t_idx)) =
                (ptr_to_index.get(&source_key), ptr_to_index.get(&target_key))
            {
                let edge_idx = endpoints.len();
                incidence[s_idx].push(edge_idx);
                incidence[t_idx].push(edge_idx);
                endpoints.push((s_idx, t_idx));
            } else {
                endpoints.push((usize::MAX, usize::MAX));
            }
        }

        // perform DFS starting on each node, collecting connected components
        let mut visited = vec![false; nodes.len()];
        let mut components: Vec<TGraphRef> = Vec::new();
        for start_idx in 0..nodes.len() {
            let Some((comp_nodes, comp_edges)) =
                Self::dfs(start_idx, &incidence, &endpoints, &mut visited)
            else {
                continue;
            };

            let comp_graph = TGraph::new();
            {
                let mut comp_guard = comp_graph.lock();
                comp_guard.nodes_mut().reserve(comp_nodes.len());
                for idx in comp_nodes {
                    comp_guard.nodes_mut().push(nodes[idx].clone());
                }
                comp_guard.edges_mut().reserve(comp_edges.len());
                for idx in comp_edges {
                    comp_guard.edges_mut().push(edges[idx].clone());
                }
                comp_guard.properties_mut().copy_properties(&properties);
            }
            components.push(comp_graph);
        }

        // redistribute identifier numbers to each component
        if components.len() > 1 {
            for comp in &components {
                let comp_guard = comp.lock();
                for (next_id, node) in comp_guard.nodes().iter().enumerate() {
                    let mut node_guard = node.lock();
                    node_guard.set_id(next_id as i32);
                }
            }
        }

        components
    }

    /// Java: `dfs(node, graph)`. Collects the nodes and edges of the connected component of
    /// the start node, or returns `None` if the node was visited earlier.
    ///
    /// Java recurses: a node is added when it is first reached, and every edge of its
    /// incidence list is added after its two end nodes were followed. An edge is therefore
    /// added once from each of its end nodes and is twice in the edge list of the component
    /// (`EdgeRouter` and `moveGraph` use `distinct()` for that reason), and the order of both
    /// lists is the order of this depth-first search. The recursion is replaced by an
    /// explicit stack of `(node, position in the incidence list, step)`.
    fn dfs(
        start_idx: usize,
        incidence: &[Vec<usize>],
        endpoints: &[(usize, usize)],
        visited: &mut [bool],
    ) -> Option<(Vec<usize>, Vec<usize>)> {
        // check if node was visited earlier
        if visited[start_idx] {
            return None;
        }
        let mut comp_nodes: Vec<usize> = Vec::new();
        let mut comp_edges: Vec<usize> = Vec::new();

        visited[start_idx] = true;
        comp_nodes.push(start_idx);
        let mut stack: Vec<(usize, usize, u8)> = vec![(start_idx, 0, 0)];
        while let Some(frame) = stack.last_mut() {
            let (node, position, step) = *frame;
            let Some(&edge_idx) = incidence[node].get(position) else {
                stack.pop();
                continue;
            };
            let (source, target) = endpoints[edge_idx];
            match step {
                0 | 1 => {
                    // follow the source of the edge, then its target
                    frame.2 = step + 1;
                    let next = if step == 0 { source } else { target };
                    if next != node && !visited[next] {
                        visited[next] = true;
                        comp_nodes.push(next);
                        stack.push((next, 0, 0));
                    }
                }
                _ => {
                    // add the edge to the component
                    comp_edges.push(edge_idx);
                    frame.1 = position + 1;
                    frame.2 = 0;
                }
            }
        }
        Some((comp_nodes, comp_edges))
    }

    pub fn pack(&self, components: &[TGraphRef]) -> TGraphRef {
        if components.is_empty() {
            return TGraph::new();
        }
        if components.len() == 1 {
            self.apply_padding_and_normalize_positions(&components[0]);
            return components[0].clone();
        }

        for graph in components {
            let nodes = {
                let g = graph.lock();
                g.nodes().clone()
            };
            let mut priority = 0;
            let mut minx = JAVA_INT_MAX;
            let mut miny = JAVA_INT_MAX;
            let mut maxx = JAVA_INT_MIN;
            let mut maxy = JAVA_INT_MIN;
            for node in nodes {
                let node_guard = node.lock();
                priority += node_guard
                    .get_property(MrTreeOptions::PRIORITY)
                    .unwrap_or(0);
                let pos = node_guard.position_ref();
                let size = node_guard.size_ref();
                minx = java_min(minx, pos.x);
                miny = java_min(miny, pos.y);
                maxx = java_max(maxx, pos.x + size.x);
                maxy = java_max(maxy, pos.y + size.y);
            }
            {
                let mut graph_guard = graph.lock();
                graph_guard.set_property(MrTreeOptions::PRIORITY, Some(priority));
                graph_guard.set_property(
                    InternalProperties::BB_UPLEFT,
                    Some(KVector::with_values(minx, miny)),
                );
                graph_guard.set_property(
                    InternalProperties::BB_LOWRIGHT,
                    Some(KVector::with_values(maxx, maxy)),
                );
            }
        }

        let mut components_sorted: Vec<TGraphRef> = components.to_vec();
        components_sorted.sort_by(|a, b| {
            let (prio_a, size_a) = component_sort_values(a);
            let (prio_b, size_b) = component_sort_values(b);
            let prio_cmp = prio_b.cmp(&prio_a);
            if prio_cmp == std::cmp::Ordering::Equal {
                size_a
                    .partial_cmp(&size_b)
                    .unwrap_or(std::cmp::Ordering::Equal)
            } else {
                prio_cmp
            }
        });

        let result = TGraph::new();
        {
            let mut result_guard = result.lock();
            let first_guard = components_sorted[0].lock();
            result_guard
                .properties_mut()
                .copy_properties(first_guard.properties());
        }

        let (max_row_width, spacing) = {
            let mut max_row_width: f64 = 0.0;
            let mut total_area: f64 = 0.0;
            for graph in &components_sorted {
                let graph_guard = graph.lock();
                let size = graph_guard
                    .get_property(InternalProperties::BB_LOWRIGHT)
                    .unwrap_or_default();
                let min = graph_guard
                    .get_property(InternalProperties::BB_UPLEFT)
                    .unwrap_or_default();
                let mut diff = size;
                diff.sub(&min);
                max_row_width = max_row_width.max(diff.x);
                total_area += diff.x * diff.y;
            }
            let aspect = {
                let g = result.lock();
                g.get_property(MrTreeOptions::ASPECT_RATIO).unwrap_or(1.0)
            };
            max_row_width = max_row_width.max(total_area.sqrt() * aspect);
            let spacing = {
                let g = result.lock();
                g.get_property(MrTreeOptions::SPACING_NODE_NODE).unwrap_or(0.0)
            };
            (max_row_width, spacing)
        };

        let mut xpos = 0.0;
        let mut ypos = 0.0;
        let mut highest_box = 0.0;
        for graph in &components_sorted {
            let size = {
                let graph_guard = graph.lock();
                let mut size = graph_guard
                    .get_property(InternalProperties::BB_LOWRIGHT)
                    .unwrap_or_default();
                let min = graph_guard
                    .get_property(InternalProperties::BB_UPLEFT)
                    .unwrap_or_default();
                size.sub(&min);
                size
            };
            if xpos + size.x > max_row_width {
                xpos = 0.0;
                ypos += highest_box + spacing;
                highest_box = 0.0;
            }
            self.move_graph(&result, graph, xpos, ypos);
            highest_box = highest_box.max(size.y);
            xpos += size.x + spacing;
        }

        let mut bounds_processor = GraphBoundsProcessor;
        let mut monitor = NullElkProgressMonitor;
        let mut result_ref = result.clone();
        bounds_processor.process(&mut result_ref, &mut monitor);
        self.apply_padding_and_normalize_positions(&result);

        result
    }

    fn apply_padding_and_normalize_positions(&self, graph: &TGraphRef) {
        let (padding, xmin, ymin) = {
            let mut graph_guard = graph.lock();
            let padding = graph_guard
                .get_property(MrTreeOptions::PADDING)
                .unwrap_or_default();
            graph_guard.set_property(
                InternalProperties::BB_UPLEFT,
                Some(KVector::with_values(0.0, 0.0)),
            );
            let xmin = graph_guard
                .get_property(InternalProperties::GRAPH_XMIN)
                .unwrap_or(0.0);
            let ymin = graph_guard
                .get_property(InternalProperties::GRAPH_YMIN)
                .unwrap_or(0.0);
            (padding, xmin, ymin)
        };

        let offset_x = padding.left - xmin;
        let offset_y = padding.top - ymin;
        self.shift_graph_in_place(graph, offset_x, offset_y);
    }

    fn shift_graph_in_place(&self, source_graph: &TGraphRef, offsetx: f64, offsety: f64) {
        let source_guard = source_graph.lock();
        let source_min = source_guard
            .get_property(InternalProperties::BB_UPLEFT)
            .unwrap_or_default();
        let mut graph_offset = KVector::with_values(offsetx, offsety);
        graph_offset.sub(&source_min);

        for node in source_guard.nodes() {
            let mut node_guard = node.lock();
            node_guard.position().add(&graph_offset);
        }

        let mut seen_edges: FxHashSet<usize> =
            FxHashSet::with_capacity_and_hasher(source_guard.edges().len(), Default::default());
        for edge in source_guard.edges() {
            let edge_key = Arc::as_ptr(edge) as usize;
            if !seen_edges.insert(edge_key) {
                continue;
            }
            let mut edge_guard = edge.lock();
            for bendpoint in edge_guard.bend_points().iter_mut() {
                bendpoint.add(&graph_offset);
            }
        }
    }

    fn move_graph(
        &self,
        dest_graph: &TGraphRef,
        source_graph: &TGraphRef,
        offsetx: f64,
        offsety: f64,
    ) {
        let (nodes, edges, source_min) = {
            let source_guard = source_graph.lock();
            let nodes = source_guard.nodes().clone();
            let edges = source_guard.edges().clone();
            let source_min = source_guard
                .get_property(InternalProperties::BB_UPLEFT)
                .unwrap_or_default();
            (nodes, edges, source_min)
        };

        let mut graph_offset = KVector::with_values(offsetx, offsety);
        graph_offset.sub(&source_min);

        {
            let mut dest_guard = dest_graph.lock();
            for node in &nodes {
                {
                    let mut node_guard = node.lock();
                    node_guard.position().add(&graph_offset);
                }
                dest_guard.nodes_mut().push(node.clone());
            }

            let mut seen_edges: FxHashSet<usize> =
                FxHashSet::with_capacity_and_hasher(edges.len(), Default::default());
            for edge in edges {
                let edge_key = Arc::as_ptr(&edge) as usize;
                if !seen_edges.insert(edge_key) {
                    continue;
                }
                {
                    let mut edge_guard = edge.lock();
                    for bendpoint in edge_guard.bend_points().iter_mut() {
                        bendpoint.add(&graph_offset);
                    }
                }
                dest_guard.edges_mut().push(edge);
            }
        }
    }
}

impl Default for ComponentsProcessor {
    fn default() -> Self {
        Self::new()
    }
}

fn component_sort_values(graph: &TGraphRef) -> (i32, f64) {
    let guard = graph.lock();
    let priority = guard.get_property(MrTreeOptions::PRIORITY).unwrap_or(0);
    let mut size = guard
        .get_property(InternalProperties::BB_LOWRIGHT)
        .unwrap_or_default();
    let min = guard
        .get_property(InternalProperties::BB_UPLEFT)
        .unwrap_or_default();
    size.sub(&min);
    (priority, size.x * size.y)
}

/// Java starts the bounds with `Integer.MAX_VALUE` and `Integer.MIN_VALUE` (as `double`)
/// and takes them with `Math.min` and `Math.max`.
const JAVA_INT_MAX: f64 = i32::MAX as f64;
const JAVA_INT_MIN: f64 = i32::MIN as f64;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::org::eclipse::elk::alg::mrtree::graph::{TEdge, TNode};

    #[test]
    fn split_preserves_components_and_edges_with_duplicate_node_ids() {
        org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutMetaDataService::get_instance();
        let graph = TGraph::new();
        let a = TNode::new(0, Some(graph.clone()));
        let b = TNode::new(0, Some(graph.clone()));
        let c = TNode::new(0, Some(graph.clone()));
        let e1 = TEdge::new(&a, &b);
        graph.lock().edges_mut().push(e1);

        let comps = ComponentsProcessor::new().split(&graph);
        assert_eq!(comps.len(), 2);
        let mut sizes: Vec<(usize, usize)> = comps
            .iter()
            .map(|g| {
                let guard = g.lock();
                (guard.nodes().len(), guard.edges().len())
            })
            .collect();
        sizes.sort();
        // Java's dfs adds an edge once from each of its two end nodes.
        assert_eq!(sizes, vec![(1, 0), (2, 2)]);
        // Verify node c is isolated and (a, b) share one component
        drop((a, b, c));
    }
}
