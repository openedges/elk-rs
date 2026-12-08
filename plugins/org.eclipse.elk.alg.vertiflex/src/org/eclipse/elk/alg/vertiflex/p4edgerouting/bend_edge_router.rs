use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_phase::ILayoutPhase;
use org_eclipse_elk_core::org::eclipse::elk::core::alg::layout_processor_configuration::LayoutProcessorConfiguration;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkEdgeRef;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkEdgeSectionRef;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkGraphFactory;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef;

use crate::org::eclipse::elk::alg::vertiflex::internal_properties::InternalProperties;
use crate::org::eclipse::elk::alg::vertiflex::vertiflex_layout_phases::VertiFlexLayoutPhases;
use crate::org::eclipse::elk::alg::vertiflex::vertiflex_util::VertiFlexUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;

pub struct BendEdgeRouter;

impl BendEdgeRouter {
    pub fn new() -> Self {
        BendEdgeRouter
    }

    /// Java recurses into the target of every edge that leaves the node or one of its ports
    /// (`ElkGraphUtil.allOutgoingEdges`). The placement phases only follow edges between
    /// nodes, so edges between ports can lead back to a node that is still being routed;
    /// Java then recurses until it ends with a `StackOverflowError`. `path` holds the nodes
    /// that are being routed.
    fn route_edges(node: &ElkNodeRef, path: &mut Vec<usize>) {
        let key = std::rc::Rc::as_ptr(node) as usize;
        if path.contains(&key) {
            panic!(
                "org.eclipse.elk.core.UnsupportedGraphException: The edges of the graph form a \
                 cycle, VertiFlex can only route the edges of a tree."
            );
        }
        path.push(key);
        for edge in ElkGraphUtil::all_outgoing_edges(node) {
            let Some(target) = edge_target_node(&edge) else {
                continue;
            };
            let section = ElkGraphUtil::first_edge_section(&edge, true, true);

            let start_x = node_x(node) + node_width(node) / 2.0;
            let start_y = node_y(node) + node_height(node);
            let end_x = node_x(&target) + node_width(&target) / 2.0;
            let end_y = node_y(&target);

            {
                let mut section_mut = section.borrow_mut();
                section_mut.set_start_x(start_x);
                section_mut.set_start_y(start_y);
                section_mut.set_end_x(end_x);
                section_mut.set_end_y(end_y);
                section_mut.bend_points().clear();
            }

            // Java unboxes `target.getProperty(InternalProperties.EDGE_BEND_HEIGHT)`. The
            // property has no default value and is only set for the nodes that
            // RelativeXPlacer places as children of the tree.
            let Some(bend_height) =
                node_get_property(&target, InternalProperties::EDGE_BEND_HEIGHT)
            else {
                panic!(
                    "org.eclipse.elk.core.UnsupportedGraphException: An edge that leaves a port \
                     ends at a node that is not a child of its source in the tree, VertiFlex \
                     cannot route it with bend points."
                );
            };
            let epsilon = 0.0001;
            let parent_spacing = target
                .borrow()
                .parent()
                .and_then(|parent| node_get_property(&parent, CoreOptions::SPACING_NODE_NODE))
                .unwrap_or(0.0);
            if (bend_height - (end_y - parent_spacing / 2.0)).abs() > epsilon {
                create_bend_point(&section, end_x, bend_height);
            }

            ensure_sufficient_stack(|| Self::route_edges(&target, path));
        }
        path.pop();
    }
}

impl Default for BendEdgeRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl ILayoutPhase<VertiFlexLayoutPhases, ElkNodeRef> for BendEdgeRouter {
    fn process(&mut self, graph: &mut ElkNodeRef, progress_monitor: &mut dyn IElkProgressMonitor) {
        progress_monitor.begin("BendEdgeRouter", 1.0);

        let has_children = {
            let mut graph_mut = graph.borrow_mut();
            !graph_mut.children().is_empty()
        };
        if has_children {
            if let Some(parent) = VertiFlexUtil::find_root(graph) {
                Self::route_edges(&parent, &mut Vec::new());
            }
        }

        progress_monitor.done();
    }

    fn get_layout_processor_configuration(
        &self,
        _graph: &ElkNodeRef,
    ) -> Option<LayoutProcessorConfiguration<VertiFlexLayoutPhases, ElkNodeRef>> {
        None
    }
}

fn create_bend_point(section: &ElkEdgeSectionRef, x: f64, y: f64) {
    let bend_point = ElkGraphFactory::instance().create_elk_bend_point();
    {
        let mut bend_mut = bend_point.borrow_mut();
        bend_mut.set_x(x);
        bend_mut.set_y(y);
    }
    section.borrow_mut().bend_points().push(bend_point);
}

fn edge_target_node(edge: &ElkEdgeRef) -> Option<ElkNodeRef> {
    let edge_borrow = edge.borrow();
    let target = edge_borrow.targets_ro().get(0)?;
    drop(edge_borrow);
    ElkGraphUtil::connectable_shape_to_node(&target)
}

fn node_get_property<T: Clone + Send + Sync + 'static>(
    node: &ElkNodeRef,
    property: &Property<T>,
) -> Option<T> {
    let mut node_mut = node.borrow_mut();
    let props = node_mut
        .connectable()
        .shape()
        .graph_element()
        .properties_mut();
    props.get_property(property)
}

fn node_x(node: &ElkNodeRef) -> f64 {
    let mut node_mut = node.borrow_mut();
    node_mut.connectable().shape().x()
}

fn node_y(node: &ElkNodeRef) -> f64 {
    let mut node_mut = node.borrow_mut();
    node_mut.connectable().shape().y()
}

fn node_width(node: &ElkNodeRef) -> f64 {
    let mut node_mut = node.borrow_mut();
    node_mut.connectable().shape().width()
}

fn node_height(node: &ElkNodeRef) -> f64 {
    let mut node_mut = node.borrow_mut();
    node_mut.connectable().shape().height()
}
