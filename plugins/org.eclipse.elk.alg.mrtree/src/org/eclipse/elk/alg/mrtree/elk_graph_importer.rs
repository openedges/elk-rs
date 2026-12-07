use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use org_eclipse_elk_core::org::eclipse::elk::core::util::java_math::{java_max, java_min};
use rustc_hash::FxHashMap;

use org_eclipse_elk_core::org::eclipse::elk::core::math::ElkPadding;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::util::ElkUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{ElkEdgeRef, ElkGraphElementRef, ElkNodeRef};

use crate::org::eclipse::elk::alg::mrtree::graph::{TEdge, TGraph, TGraphRef, TNode};
use crate::org::eclipse::elk::alg::mrtree::i_graph_importer::IGraphImporter;
use crate::org::eclipse::elk::alg::mrtree::options::internal_properties::{Origin, OriginId};
use crate::org::eclipse::elk::alg::mrtree::options::InternalProperties;
use crate::org::eclipse::elk::alg::mrtree::options::MrTreeOptions;

pub struct ElkGraphImporter {
    node_map: FxHashMap<OriginId, ElkNodeRef>,
    /// The ElkGraph edge of each origin, and the tree edge whose bend points were last applied
    /// to it in `apply_layout` (0 before that).
    edge_map: FxHashMap<OriginId, (ElkEdgeRef, Cell<usize>)>,
}

impl ElkGraphImporter {
    pub fn new() -> Self {
        ElkGraphImporter {
            node_map: FxHashMap::default(),
            edge_map: FxHashMap::default(),
        }
    }

    fn origin_id(element: &ElkGraphElementRef) -> OriginId {
        match element {
            ElkGraphElementRef::Node(node) => Rc::as_ptr(node) as usize,
            ElkGraphElementRef::Edge(edge) => Rc::as_ptr(edge) as usize,
            ElkGraphElementRef::Port(port) => Rc::as_ptr(port) as usize,
            ElkGraphElementRef::Label(label) => Rc::as_ptr(label) as usize,
        }
    }
}

impl Default for ElkGraphImporter {
    fn default() -> Self {
        Self::new()
    }
}

impl IGraphImporter<ElkNodeRef> for ElkGraphImporter {
    fn import_graph(&mut self, elkgraph: &ElkNodeRef) -> Option<TGraphRef> {
        let t_graph = TGraph::new();

        let origin_id = Self::origin_id(&ElkGraphElementRef::Node(elkgraph.clone()));
        let children: Vec<ElkNodeRef> = {
            let mut root = elkgraph.borrow_mut();
            let children: Vec<ElkNodeRef> = root.children().iter().cloned().collect();
            let root_props = root
                .connectable()
                .shape()
                .graph_element()
                .properties();
            {
                let mut graph_guard = t_graph.lock();
                graph_guard.properties_mut().copy_properties(root_props);
                graph_guard.set_property(InternalProperties::ORIGIN, Some(Origin::ElkNode(origin_id)));
                graph_guard.nodes_mut().reserve(children.len());
            }
            children
        };
        self.node_map.reserve(children.len() + 1);
        self.node_map.insert(origin_id, elkgraph.clone());

        let mut elem_map: FxHashMap<
            OriginId,
            crate::org::eclipse::elk::alg::mrtree::graph::TNodeRef,
        > = FxHashMap::with_capacity_and_hasher(children.len(), Default::default());

        for (index, elknode) in children.iter().enumerate() {
            let node_origin = Self::origin_id(&ElkGraphElementRef::Node(elknode.clone()));
            let t_node = TNode::new(index as i32, Some(t_graph.clone()));
            {
                let mut node_mut = elknode.borrow_mut();
                let shape = node_mut.connectable().shape();
                let (x, y, w, h) = (shape.x(), shape.y(), shape.width(), shape.height());
                let graph_elem = shape.graph_element();
                let label = graph_elem
                    .labels()
                    .get(0)
                    .map(|label| label.borrow().text().to_string())
                    .unwrap_or_default();
                let elk_props = graph_elem.properties();

                let mut node_guard = t_node.lock();
                node_guard.set_label(label);
                node_guard.properties_mut().copy_properties(elk_props);
                {
                    let pos = node_guard.position();
                    pos.x = x + w / 2.0;
                    pos.y = y + h / 2.0;
                }
                {
                    let size = node_guard.size();
                    size.x = w.max(1.0);
                    size.y = h.max(1.0);
                }
                node_guard.set_property(
                    InternalProperties::ORIGIN,
                    Some(Origin::ElkNode(node_origin)),
                );
            }
            self.node_map.insert(node_origin, elknode.clone());
            elem_map.insert(node_origin, t_node);
        }

        for elknode in &children {
            let source_node = Self::origin_id(&ElkGraphElementRef::Node(elknode.clone()));
            for elkedge in ElkGraphUtil::all_outgoing_edges(elknode) {
                let origin_id = Self::origin_id(&ElkGraphElementRef::Edge(elkedge.clone()));
                let target_node = {
                    let edge_guard = elkedge.borrow();
                    // Java: "exclude hyperedges, edges that pass hierarchy bounds, and
                    // self-loops", but the condition is `!isHierarchical() &&
                    // !isHierarchical() && !isSelfloop()`: a hyperedge is not excluded. It
                    // becomes one tree edge to its first target for every source node.
                    if edge_guard.is_hierarchical() || edge_guard.is_selfloop() {
                        continue;
                    }
                    let target_shape = edge_guard.targets_ro().get(0);
                    target_shape.and_then(|shape| ElkGraphUtil::connectable_shape_to_node(&shape))
                };

                let Some(target_node) = target_node else {
                    continue;
                };
                let target_origin = Self::origin_id(&ElkGraphElementRef::Node(target_node));

                let source = elem_map.get(&source_node).cloned();
                let target = elem_map.get(&target_origin).cloned();

                if let (Some(source), Some(target)) = (source, target) {
                    let t_edge = TEdge::new(&source, &target);
                    {
                        let mut edge_mut = elkedge.borrow_mut();
                        let elk_props = edge_mut.element().properties();
                        let mut edge_guard = t_edge.lock();
                        edge_guard
                            .element_mut()
                            .properties_mut()
                            .copy_properties(elk_props);
                        edge_guard.set_property(
                            InternalProperties::ORIGIN,
                            Some(Origin::ElkEdge(origin_id)),
                        );
                    }

                    {
                        let mut graph_guard = t_graph.lock();
                        graph_guard.edges_mut().push(t_edge);
                    }

                    self.edge_map
                        .insert(origin_id, (elkedge.clone(), Cell::new(0)));
                }
            }
        }

        Some(t_graph)
    }

    fn apply_layout(&self, tgraph: &TGraphRef) {
        let origin = {
            let g = tgraph.lock();
            g.get_property(InternalProperties::ORIGIN)
        };
        let Some(Origin::ElkNode(root_id)) = origin else {
            return;
        };
        let Some(elkgraph) = self.node_map.get(&root_id) else {
            return;
        };

        let nodes = tgraph
            .lock().nodes().clone();
        let mut min_x = JAVA_INT_MAX;
        let mut min_y = JAVA_INT_MAX;
        let mut max_x = JAVA_INT_MIN;
        let mut max_y = JAVA_INT_MIN;
        for node in &nodes {
            {
                let node_guard = node.lock();
                let pos = node_guard.position_ref();
                let size = node_guard.size_ref();
                min_x = java_min(min_x, pos.x - size.x / 2.0);
                min_y = java_min(min_y, pos.y - size.y / 2.0);
                max_x = java_max(max_x, pos.x + size.x / 2.0);
                max_y = java_max(max_y, pos.y + size.y / 2.0);
            }
        }

        let padding = {
            let mut root_mut = elkgraph.borrow_mut();
            let props = root_mut
                .connectable()
                .shape()
                .graph_element()
                .properties_mut();
            props
                .get_property_cached(MrTreeOptions::PADDING)
                .unwrap_or_else(ElkPadding::new)
        };

        for node in &nodes {
            let node_guard = node.lock();
            let Some(Origin::ElkNode(node_id)) = node_guard.get_property(InternalProperties::ORIGIN)
            else {
                continue;
            };
            let Some(elk_node) = self.node_map.get(&node_id) else {
                continue;
            };
            let pos = node_guard.position_ref();
            let mut elk_node_mut = elk_node.borrow_mut();
            let shape = elk_node_mut.connectable().shape();
            shape.set_location(pos.x, pos.y);
            shape
                .graph_element()
                .properties_mut()
                .copy_properties(node_guard.properties());
        }

        let tgraph_guard = tgraph.lock();
        for edge in tgraph_guard.edges() {
            let guard = edge.lock();
            let Some(Origin::ElkEdge(edge_id)) = guard.get_property(InternalProperties::ORIGIN)
            else {
                continue;
            };
            let Some((elk_edge, last_applied)) = self.edge_map.get(&edge_id) else {
                continue;
            };
            // `ComponentsProcessor.split` puts every edge twice into the edge list, as in Java.
            // Applying the same tree edge again resets the section and writes the same points,
            // so it is skipped. A different tree edge of the same ElkGraph edge (one for each
            // source of a hyperedge) is applied, and the last one stays, as in Java.
            let tree_edge = Arc::as_ptr(edge) as usize;
            if last_applied.replace(tree_edge) == tree_edge {
                continue;
            }
            // Java: ElkGraphUtil.firstEdgeSection(elkedge, true, true) and
            // ElkUtil.applyVectorChain(bendPoints, edgeSection), which fails for a chain with
            // fewer than two points (edge routing mode NONE).
            let section = ElkGraphUtil::first_edge_section(elk_edge, true, true);
            ElkUtil::apply_vector_chain(guard.bend_points_ref(), &section);
        }
        drop(tgraph_guard);

        let padding_horizontal = padding.left + padding.right;
        let padding_vertical = padding.top + padding.bottom;
        let width = max_x - min_x + padding_horizontal;
        let height = max_y - min_y + padding_vertical;
        let fixed_size = {
            let mut root_mut = elkgraph.borrow_mut();
            let props = root_mut
                .connectable()
                .shape()
                .graph_element()
                .properties_mut();
            props
                .get_property(CoreOptions::NODE_SIZE_FIXED_GRAPH_SIZE)
                .unwrap_or(false)
        };
        if !fixed_size {
            ElkUtil::resize_node_with(elkgraph, width, height, false, false);
        }

        let mut root_mut = elkgraph.borrow_mut();
        root_mut
            .connectable()
            .shape()
            .graph_element()
            .properties_mut()
            .set_property(
                CoreOptions::CHILD_AREA_WIDTH,
                Some(width - padding_horizontal),
            );
        root_mut
            .connectable()
            .shape()
            .graph_element()
            .properties_mut()
            .set_property(
                CoreOptions::CHILD_AREA_HEIGHT,
                Some(height - padding_vertical),
            );
    }
}

/// Java starts the bounds with `Integer.MAX_VALUE` and `Integer.MIN_VALUE` (as `double`)
/// and takes them with `Math.min` and `Math.max`.
const JAVA_INT_MAX: f64 = i32::MAX as f64;
const JAVA_INT_MIN: f64 = i32::MIN as f64;
