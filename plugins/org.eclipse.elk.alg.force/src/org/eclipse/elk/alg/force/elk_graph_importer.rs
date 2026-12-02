use std::rc::Rc;

use rustc_hash::{FxHashMap, FxHashSet};

use org_eclipse_elk_core::org::eclipse::elk::core::math::elk_padding::ElkPadding;
use org_eclipse_elk_core::org::eclipse::elk::core::math::kvector::KVector;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_constraints::PortConstraints;
use org_eclipse_elk_core::org::eclipse::elk::core::util::ElkUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{
    ElkBendPoint, ElkEdgeRef, ElkEdgeSection, ElkGraphFactory, ElkLabelRef, ElkNodeRef,
};

use crate::org::eclipse::elk::alg::force::graph::{FGraph, FNodeId};
use crate::org::eclipse::elk::alg::force::i_graph_importer::IGraphImporter;
use crate::org::eclipse::elk::alg::force::options::{
    ForceOptions, InternalProperties, Origin, OriginId,
};
use org_eclipse_elk_core::org::eclipse::elk::core::UnsupportedGraphException;

pub struct ElkGraphImporter {
    nodes: Vec<ElkNodeRef>,
    edges: Vec<ElkEdgeRef>,
    labels: Vec<ElkLabelRef>,
}

impl ElkGraphImporter {
    pub fn new() -> Self {
        ElkGraphImporter {
            nodes: Vec::new(),
            edges: Vec::new(),
            labels: Vec::new(),
        }
    }

    #[inline]
    fn store_node(&mut self, node: ElkNodeRef) -> OriginId {
        let id = self.nodes.len();
        self.nodes.push(node);
        id
    }

    #[inline]
    fn store_edge(&mut self, edge: ElkEdgeRef) -> OriginId {
        let id = self.edges.len();
        self.edges.push(edge);
        id
    }

    #[inline]
    fn store_label(&mut self, label: ElkLabelRef) -> OriginId {
        let id = self.labels.len();
        self.labels.push(label);
        id
    }

    fn ensure_single_section(
        edge: &ElkEdgeRef,
    ) -> Option<org_eclipse_elk_graph::org::eclipse::elk::graph::ElkEdgeSectionRef> {
        let mut edge_mut = edge.borrow_mut();
        let sections = edge_mut.sections();
        if sections.is_empty() {
            let section = ElkGraphFactory::instance().create_elk_edge_section();
            sections.add(section.clone());
            return Some(section);
        }
        if sections.len() > 1 {
            sections.retain_last();
        }
        let section = sections.get(0)?;
        {
            let mut section_mut = section.borrow_mut();
            section_mut.bend_points().clear();
            section_mut.set_start_x(0.0);
            section_mut.set_start_y(0.0);
            section_mut.set_end_x(0.0);
            section_mut.set_end_y(0.0);
        }
        Some(section)
    }

    fn create_bend_point(section: &mut ElkEdgeSection, x: f64, y: f64) {
        let bend = ElkBendPoint::new();
        {
            let mut bend_mut = bend.borrow_mut();
            bend_mut.set_x(x);
            bend_mut.set_y(y);
        }
        section.bend_points().push(bend);
    }
}

impl Default for ElkGraphImporter {
    fn default() -> Self {
        Self::new()
    }
}

impl IGraphImporter<ElkNodeRef> for ElkGraphImporter {
    fn import_graph(&mut self, elkgraph: &ElkNodeRef) -> Option<FGraph> {
        let mut fgraph = FGraph::new();

        let children: Vec<ElkNodeRef> = {
            let mut root = elkgraph.borrow_mut();
            let props = root.connectable().shape().graph_element().properties();
            fgraph.copy_properties(props);
            root.children().iter().cloned().collect()
        };

        let root_origin = self.store_node(elkgraph.clone());
        fgraph.set_property(InternalProperties::ORIGIN, Some(Origin::ElkNode(root_origin)));

        let n_children = children.len();
        self.nodes.reserve(n_children);
        fgraph.nodes.reserve(n_children);
        // Map from ElkNode Rc pointer -> FNodeId (arena index)
        let mut elem_map: FxHashMap<usize, FNodeId> =
            FxHashMap::with_capacity_and_hasher(n_children, Default::default());

        for (index, elknode) in children.iter().enumerate() {
            let nid = fgraph.arena.add_node();
            fgraph.arena.node_id[nid.0] = index;

            let (label, x, y, w, h) = {
                let mut node_mut = elknode.borrow_mut();
                let shape = node_mut.connectable().shape();
                let (x, y, w, h) = (shape.x(), shape.y(), shape.width(), shape.height());
                let ge = shape.graph_element();
                let label = ge
                    .labels()
                    .get(0)
                    .map(|l| l.borrow().text().to_string())
                    .unwrap_or_default();
                let props = ge.properties_mut();
                fgraph.arena.node_properties[nid.0].copy_properties(props);
                let port_constraints = if props.has_property(ForceOptions::PORT_CONSTRAINTS) {
                    props
                        .get_property(ForceOptions::PORT_CONSTRAINTS)
                        .unwrap_or(PortConstraints::Undefined)
                } else {
                    PortConstraints::Undefined
                };
                if port_constraints == PortConstraints::Undefined {
                    props.set_property(ForceOptions::PORT_CONSTRAINTS, Some(PortConstraints::Free));
                }
                (label, x, y, w, h)
            };

            fgraph.arena.node_label[nid.0] = Some(label);
            fgraph.arena.node_position[nid.0].x = x + w / 2.0;
            fgraph.arena.node_position[nid.0].y = y + h / 2.0;
            fgraph.arena.node_size[nid.0].x = w.max(1.0);
            fgraph.arena.node_size[nid.0].y = h.max(1.0);

            let node_origin = self.store_node(elknode.clone());
            fgraph.arena.node_properties[nid.0].set_property(
                InternalProperties::ORIGIN,
                Some(Origin::ElkNode(node_origin)),
            );
            elem_map.insert(Rc::as_ptr(elknode) as usize, nid);
            fgraph.nodes.push(nid);
        }

        let mut seen_edges: FxHashSet<usize> =
            FxHashSet::with_capacity_and_hasher(n_children * 2, Default::default());
        for elknode in &children {
            let source_ptr = Rc::as_ptr(elknode) as usize;
            let Some(&source_nid) = elem_map.get(&source_ptr) else {
                continue;
            };
            for elkedge in ElkGraphUtil::all_outgoing_edges(elknode) {
                let target_node = {
                    let edge_guard = elkedge.borrow();
                    if edge_guard.is_hyperedge() {
                        panic!(
                            "{}",
                            UnsupportedGraphException::new("Graph must not contain hyperedges.")
                        );
                    }
                    if edge_guard.is_hierarchical() || edge_guard.is_selfloop() {
                        continue;
                    }
                    let target_shape = edge_guard.targets_ro().get(0);
                    target_shape.and_then(|shape| ElkGraphUtil::connectable_shape_to_node(&shape))
                };

                let edge_ptr = Rc::as_ptr(&elkedge) as usize;
                if seen_edges.contains(&edge_ptr) {
                    continue;
                }
                let Some(target_node) = target_node else {
                    continue;
                };
                let target_ptr = Rc::as_ptr(&target_node) as usize;

                if let Some(&target_nid) = elem_map.get(&target_ptr) {
                    let eid = fgraph.arena.add_edge();
                    let labels: Vec<ElkLabelRef> = {
                        let mut edge_mut = elkedge.borrow_mut();
                        let elem = edge_mut.element();
                        fgraph.arena.edge_properties[eid.0].copy_properties(elem.properties());
                        if elem.labels().is_empty() {
                            Vec::new()
                        } else {
                            elem.labels().iter().cloned().collect()
                        }
                    };
                    let edge_origin = self.store_edge(elkedge.clone());
                    fgraph.arena.edge_properties[eid.0].set_property(
                        InternalProperties::ORIGIN,
                        Some(Origin::ElkEdge(edge_origin)),
                    );
                    fgraph.arena.set_edge_source(eid, source_nid);
                    fgraph.arena.set_edge_target(eid, target_nid);

                    fgraph.edges.push(eid);
                    seen_edges.insert(edge_ptr);

                    for label in labels {
                        let lid = fgraph.arena.add_label(eid);
                        let (label_text, w, h) = {
                            let mut label_mut = label.borrow_mut();
                            let text = label_mut.text().to_string();
                            let shape = label_mut.shape();
                            let (w, h) = (shape.width(), shape.height());
                            fgraph.arena.label_properties[lid.0]
                                .copy_properties(shape.graph_element().properties());
                            (text, w, h)
                        };
                        fgraph.arena.label_text[lid.0] = Some(label_text);
                        let label_origin = self.store_label(label.clone());
                        fgraph.arena.label_properties[lid.0].set_property(
                            InternalProperties::ORIGIN,
                            Some(Origin::ElkLabel(label_origin)),
                        );
                        fgraph.arena.label_size[lid.0].x = w.max(1.0);
                        fgraph.arena.label_size[lid.0].y = h.max(1.0);
                        fgraph.refresh_label_position(lid);

                        fgraph.labels.push(lid);
                    }
                }
            }
        }

        Some(fgraph)
    }

    fn apply_layout(&self, fgraph: &FGraph) {
        let origin = fgraph.properties.get_property(InternalProperties::ORIGIN);
        let Some(Origin::ElkNode(root_id)) = origin else {
            return;
        };
        let Some(elkgraph) = self.nodes.get(root_id) else {
            return;
        };

        let mut min_x = f64::MAX;
        let mut min_y = f64::MAX;
        let mut max_x = f64::MIN;
        let mut max_y = f64::MIN;

        for &nid in &fgraph.nodes {
            let pos = &fgraph.arena.node_position[nid.0];
            let size = &fgraph.arena.node_size[nid.0];
            min_x = min_x.min(pos.x - size.x / 2.0);
            min_y = min_y.min(pos.y - size.y / 2.0);
            max_x = max_x.max(pos.x + size.x / 2.0);
            max_y = max_y.max(pos.y + size.y / 2.0);
        }
        for &bid in &fgraph.bendpoints {
            let pos = &fgraph.arena.bend_position[bid.0];
            let size = &fgraph.arena.bend_size[bid.0];
            min_x = min_x.min(pos.x - size.x / 2.0);
            min_y = min_y.min(pos.y - size.y / 2.0);
            max_x = max_x.max(pos.x + size.x / 2.0);
            max_y = max_y.max(pos.y + size.y / 2.0);
        }

        let padding = {
            let mut root_mut = elkgraph.borrow_mut();
            root_mut
                .connectable()
                .shape()
                .graph_element()
                .properties_mut()
                .get_property_cached(ForceOptions::PADDING)
                .unwrap_or_else(|| ElkPadding::with_any(0.0))
        };
        let offset = KVector::with_values(padding.left - min_x, padding.top - min_y);

        for &nid in &fgraph.nodes {
            let origin = fgraph.arena.node_properties[nid.0]
                .get_property(InternalProperties::ORIGIN);
            let Some(Origin::ElkNode(node_id)) = origin else {
                continue;
            };
            let Some(elknode) = self.nodes.get(node_id) else {
                continue;
            };

            let mut node_pos = KVector::from_vector(&fgraph.arena.node_position[nid.0]);
            node_pos.add(&offset);
            let mut elk_mut = elknode.borrow_mut();
            let shape = elk_mut.connectable().shape();
            let (width, height) = (shape.width(), shape.height());
            shape.set_location(node_pos.x - width / 2.0, node_pos.y - height / 2.0);
        }

        for &eid in &fgraph.edges {
            let origin = fgraph.arena.edge_properties[eid.0]
                .get_property(InternalProperties::ORIGIN);
            let Some(Origin::ElkEdge(edge_id)) = origin else {
                continue;
            };
            let Some(elkedge) = self.edges.get(edge_id) else {
                continue;
            };

            let Some(section) = Self::ensure_single_section(elkedge) else {
                continue;
            };
            let mut section_mut = section.borrow_mut();

            if let Some(mut start_location) = fgraph.edge_source_point(eid) {
                start_location.add(&offset);
                section_mut.set_start_x(start_location.x);
                section_mut.set_start_y(start_location.y);
            }

            for &bid in &fgraph.arena.edge_bendpoints[eid.0] {
                let mut position = KVector::from_vector(&fgraph.arena.bend_position[bid.0]);
                position.add(&offset);
                Self::create_bend_point(&mut section_mut, position.x, position.y);
            }

            if let Some(mut end_location) = fgraph.edge_target_point(eid) {
                end_location.add(&offset);
                section_mut.set_end_x(end_location.x);
                section_mut.set_end_y(end_location.y);
            }
        }

        for &lid in &fgraph.labels {
            let origin = fgraph.arena.label_properties[lid.0]
                .get_property(InternalProperties::ORIGIN);
            let Some(Origin::ElkLabel(label_id)) = origin else {
                continue;
            };
            let Some(elklabel) = self.labels.get(label_id) else {
                continue;
            };

            let mut label_pos = KVector::from_vector(&fgraph.arena.label_position[lid.0]);
            label_pos.add(&offset);
            elklabel
                .borrow_mut()
                .shape()
                .set_location(label_pos.x, label_pos.y);
        }

        let horizontal = padding.left + padding.right;
        let vertical = padding.top + padding.bottom;
        let width = (max_x - min_x) + horizontal;
        let height = (max_y - min_y) + vertical;
        let fixed_graph_size = {
            let mut root_mut = elkgraph.borrow_mut();
            root_mut
                .connectable()
                .shape()
                .graph_element()
                .properties_mut()
                .get_property(CoreOptions::NODE_SIZE_FIXED_GRAPH_SIZE)
                .unwrap_or(false)
        };
        if !fixed_graph_size {
            ElkUtil::resize_node_with(elkgraph, width, height, false, true);
        }
        {
            let mut root_mut = elkgraph.borrow_mut();
            root_mut
                .connectable()
                .shape()
                .graph_element()
                .properties_mut()
                .set_property(CoreOptions::CHILD_AREA_WIDTH, Some(width - horizontal));
            root_mut
                .connectable()
                .shape()
                .graph_element()
                .properties_mut()
                .set_property(CoreOptions::CHILD_AREA_HEIGHT, Some(height - vertical));
        }
    }
}
