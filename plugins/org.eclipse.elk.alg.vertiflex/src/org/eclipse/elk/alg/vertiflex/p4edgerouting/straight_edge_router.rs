use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_phase::ILayoutPhase;
use org_eclipse_elk_core::org::eclipse::elk::core::alg::layout_processor_configuration::LayoutProcessorConfiguration;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkEdgeRef;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef;

use crate::org::eclipse::elk::alg::vertiflex::vertiflex_layout_phases::VertiFlexLayoutPhases;
use crate::org::eclipse::elk::alg::vertiflex::vertiflex_util::VertiFlexUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;

pub struct StraightEdgeRouter;

impl StraightEdgeRouter {
    pub fn new() -> Self {
        StraightEdgeRouter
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

            ensure_sufficient_stack(|| Self::route_edges(&target, path));
        }
        path.pop();
    }
}

impl Default for StraightEdgeRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl ILayoutPhase<VertiFlexLayoutPhases, ElkNodeRef> for StraightEdgeRouter {
    fn process(&mut self, graph: &mut ElkNodeRef, progress_monitor: &mut dyn IElkProgressMonitor) {
        progress_monitor.begin("StraightEdgeRouter", 1.0);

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

fn edge_target_node(edge: &ElkEdgeRef) -> Option<ElkNodeRef> {
    let edge_borrow = edge.borrow();
    let target = edge_borrow.targets_ro().get(0)?;
    drop(edge_borrow);
    ElkGraphUtil::connectable_shape_to_node(&target)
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
