use std::collections::VecDeque;
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::math::KVector;
use org_eclipse_elk_core::org::eclipse::elk::core::util::NullElkProgressMonitor;

use crate::org::eclipse::elk::alg::mrtree::graph::{TEdgeRef, TGraph, TGraphRef};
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

        let mut ptr_to_index: FxHashMap<usize, usize> =
            FxHashMap::with_capacity_and_hasher(nodes.len(), Default::default());
        for (idx, node) in nodes.iter().enumerate() {
            ptr_to_index.insert(Arc::as_ptr(node) as usize, idx);
        }

        let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
        for edge in &edges {
            let (source, target) = {
                let guard = edge.lock();
                (guard.source(), guard.target())
            };
            let (Some(source), Some(target)) = (source, target) else {
                continue;
            };
            let source_key = Arc::as_ptr(&source) as usize;
            let target_key = Arc::as_ptr(&target) as usize;
            if let (Some(&s_idx), Some(&t_idx)) =
                (ptr_to_index.get(&source_key), ptr_to_index.get(&target_key))
            {
                adjacency[s_idx].push(t_idx);
                adjacency[t_idx].push(s_idx);
            }
        }

        let mut visited = vec![false; nodes.len()];
        let mut components: Vec<TGraphRef> = Vec::new();
        let mut ptr_to_comp: FxHashMap<usize, usize> =
            FxHashMap::with_capacity_and_hasher(nodes.len(), Default::default());

        for start_idx in 0..nodes.len() {
            if visited[start_idx] {
                continue;
            }
            let comp_id = components.len();
            let mut queue = VecDeque::new();
            let mut comp_indices: Vec<usize> = Vec::new();
            visited[start_idx] = true;
            queue.push_back(start_idx);

            while let Some(idx) = queue.pop_front() {
                comp_indices.push(idx);
                ptr_to_comp.insert(Arc::as_ptr(&nodes[idx]) as usize, comp_id);
                for &neighbor in &adjacency[idx] {
                    if !visited[neighbor] {
                        visited[neighbor] = true;
                        queue.push_back(neighbor);
                    }
                }
            }

            let comp_graph = TGraph::new();
            {
                let mut comp_guard = comp_graph.lock();
                comp_guard.properties_mut().copy_properties(&properties);
                comp_guard.nodes_mut().reserve(comp_indices.len());
                for &idx in &comp_indices {
                    comp_guard.nodes_mut().push(nodes[idx].clone());
                }
            }

            components.push(comp_graph);
        }

        let mut comp_edges: Vec<Vec<TEdgeRef>> = vec![Vec::new(); components.len()];
        let mut seen_edges: FxHashSet<usize> =
            FxHashSet::with_capacity_and_hasher(edges.len(), Default::default());
        for edge in &edges {
            let (source, target) = {
                let guard = edge.lock();
                (guard.source(), guard.target())
            };
            let (Some(source), Some(target)) = (source, target) else {
                continue;
            };
            let source_key = Arc::as_ptr(&source) as usize;
            let target_key = Arc::as_ptr(&target) as usize;
            if let (Some(&sc), Some(&tc)) =
                (ptr_to_comp.get(&source_key), ptr_to_comp.get(&target_key))
            {
                if sc == tc {
                    let edge_key = Arc::as_ptr(edge) as usize;
                    if seen_edges.insert(edge_key) {
                        comp_edges[sc].push(edge.clone());
                    }
                }
            }
        }
        for (comp_graph, edges_for_comp) in components.iter().zip(comp_edges) {
            if !edges_for_comp.is_empty() {
                let mut comp_guard = comp_graph.lock();
                comp_guard.edges_mut().extend(edges_for_comp);
            }
        }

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
            let mut minx = f64::MAX;
            let mut miny = f64::MAX;
            let mut maxx = f64::MIN;
            let mut maxy = f64::MIN;
            for node in nodes {
                let node_guard = node.lock();
                priority += node_guard
                    .get_property(MrTreeOptions::PRIORITY)
                    .unwrap_or(0);
                let pos = node_guard.position_ref();
                let size = node_guard.size_ref();
                minx = minx.min(pos.x);
                miny = miny.min(pos.y);
                maxx = maxx.max(pos.x + size.x);
                maxy = maxy.max(pos.y + size.y);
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
        assert_eq!(sizes, vec![(1, 0), (2, 1)]);
        // Verify node c is isolated and (a, b) share one component
        drop((a, b, c));
    }
}
