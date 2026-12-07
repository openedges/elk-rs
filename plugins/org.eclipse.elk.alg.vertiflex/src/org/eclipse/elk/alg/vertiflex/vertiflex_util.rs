use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{
    ElkConnectableShapeRef, ElkEdgeRef, ElkNodeRef,
};

pub struct VertiFlexUtil;

impl VertiFlexUtil {
    pub fn find_root(graph: &ElkNodeRef) -> Option<ElkNodeRef> {
        let children: Vec<ElkNodeRef> = {
            let mut graph_mut = graph.borrow_mut();
            graph_mut.children().iter().cloned().collect()
        };

        children
            .into_iter()
            .find(|child| ElkGraphUtil::all_incoming_edges(child).is_empty())
    }

    /// Java: `node.getOutgoingEdges()`, the edges that leave the node itself. The edges that
    /// leave one of its ports are not among them (`ElkGraphUtil.allOutgoingEdges`).
    pub fn outgoing_edges(node: &ElkNodeRef) -> Vec<ElkEdgeRef> {
        let mut node_mut = node.borrow_mut();
        node_mut.connectable().outgoing_edges().iter().collect()
    }

    /// Java: `node.getIncomingEdges()`, the edges that end at the node itself.
    pub fn incoming_edges(node: &ElkNodeRef) -> Vec<ElkEdgeRef> {
        let mut node_mut = node.borrow_mut();
        node_mut.connectable().incoming_edges().iter().collect()
    }

    /// Java: `(ElkNode) edge.getTargets().get(0)`. For an edge that ends at a port the cast
    /// ends with a `ClassCastException`.
    pub fn target_node(edge: &ElkEdgeRef) -> ElkNodeRef {
        let target = edge.borrow().targets_ro().get(0);
        match target {
            Some(ElkConnectableShapeRef::Node(node)) => node,
            _ => panic!(
                "org.eclipse.elk.core.UnsupportedGraphException: An edge of the tree ends at a \
                 port, VertiFlex only supports edges that end at a node."
            ),
        }
    }
}
