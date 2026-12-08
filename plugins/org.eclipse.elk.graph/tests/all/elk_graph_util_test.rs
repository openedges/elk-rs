use std::rc::Rc;

use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkConnectableShapeRef;

#[test]
fn test_connectable_shape_to_node() {
    let node = ElkGraphUtil::create_node(None);
    let result =
        ElkGraphUtil::connectable_shape_to_node(&ElkConnectableShapeRef::Node(node.clone()))
            .expect("node");
    assert!(Rc::ptr_eq(&node, &result));

    let port = ElkGraphUtil::create_port(Some(node.clone()));
    let result = ElkGraphUtil::connectable_shape_to_node(&ElkConnectableShapeRef::Port(port))
        .expect("parent");
    assert!(Rc::ptr_eq(&node, &result));
}

#[test]
fn test_connectable_shape_to_port() {
    let node = ElkGraphUtil::create_node(None);
    let result = ElkGraphUtil::connectable_shape_to_port(&ElkConnectableShapeRef::Node(node));
    assert!(result.is_none());

    let parent = ElkGraphUtil::create_node(None);
    let port = ElkGraphUtil::create_port(Some(parent));
    let result =
        ElkGraphUtil::connectable_shape_to_port(&ElkConnectableShapeRef::Port(port.clone()))
            .expect("port");
    assert!(Rc::ptr_eq(&port, &result));
}

fn create_edge_without_containment(
    source: Option<ElkConnectableShapeRef>,
    target: Option<ElkConnectableShapeRef>,
) -> org_eclipse_elk_graph::org::eclipse::elk::graph::ElkEdgeRef {
    let edge = ElkGraphUtil::create_edge(None);
    if let Some(source) = source {
        edge.borrow_mut().sources().add(source);
    }
    if let Some(target) = target {
        edge.borrow_mut().targets().add(target);
    }
    edge
}

#[test]
fn test_find_best_edge_containment() {
    let graph1 = ElkGraphUtil::create_graph();

    let node1 = ElkGraphUtil::create_node(Some(graph1.clone()));
    let node2 = ElkGraphUtil::create_node(Some(graph1.clone()));
    let node3 = ElkGraphUtil::create_node(Some(graph1.clone()));
    let node3_1 = ElkGraphUtil::create_node(Some(node3.clone()));
    let node3_1_1 = ElkGraphUtil::create_node(Some(node3_1.clone()));
    let node4 = ElkGraphUtil::create_node(Some(graph1.clone()));
    let node4_1 = ElkGraphUtil::create_node(Some(node4.clone()));

    let graph2 = ElkGraphUtil::create_graph();
    let node_a = ElkGraphUtil::create_node(Some(graph2.clone()));

    let same_level_edge = create_edge_without_containment(
        Some(ElkConnectableShapeRef::Node(node1.clone())),
        Some(ElkConnectableShapeRef::Node(node2.clone())),
    );
    let containment =
        ElkGraphUtil::find_best_edge_containment(&same_level_edge).expect("containment");
    assert!(Rc::ptr_eq(&graph1, &containment));

    let self_loop_edge = create_edge_without_containment(
        Some(ElkConnectableShapeRef::Node(node1.clone())),
        Some(ElkConnectableShapeRef::Node(node1.clone())),
    );
    let containment =
        ElkGraphUtil::find_best_edge_containment(&self_loop_edge).expect("containment");
    assert!(Rc::ptr_eq(&graph1, &containment));

    let down_level_edge = create_edge_without_containment(
        Some(ElkConnectableShapeRef::Node(node1.clone())),
        Some(ElkConnectableShapeRef::Node(node3_1.clone())),
    );
    let containment =
        ElkGraphUtil::find_best_edge_containment(&down_level_edge).expect("containment");
    assert!(Rc::ptr_eq(&graph1, &containment));

    let up_level_edge = create_edge_without_containment(
        Some(ElkConnectableShapeRef::Node(node3_1.clone())),
        Some(ElkConnectableShapeRef::Node(node2.clone())),
    );
    let containment =
        ElkGraphUtil::find_best_edge_containment(&up_level_edge).expect("containment");
    assert!(Rc::ptr_eq(&graph1, &containment));

    let to_child_edge = create_edge_without_containment(
        Some(ElkConnectableShapeRef::Node(node3.clone())),
        Some(ElkConnectableShapeRef::Node(node3_1.clone())),
    );
    let containment =
        ElkGraphUtil::find_best_edge_containment(&to_child_edge).expect("containment");
    assert!(Rc::ptr_eq(&node3, &containment));

    let to_parent_edge = create_edge_without_containment(
        Some(ElkConnectableShapeRef::Node(node3_1.clone())),
        Some(ElkConnectableShapeRef::Node(node3.clone())),
    );
    let containment =
        ElkGraphUtil::find_best_edge_containment(&to_parent_edge).expect("containment");
    assert!(Rc::ptr_eq(&node3, &containment));

    let to_grand_child_edge = create_edge_without_containment(
        Some(ElkConnectableShapeRef::Node(node3.clone())),
        Some(ElkConnectableShapeRef::Node(node3_1_1.clone())),
    );
    let containment =
        ElkGraphUtil::find_best_edge_containment(&to_grand_child_edge).expect("containment");
    assert!(Rc::ptr_eq(&node3, &containment));

    let to_grand_parent_edge = create_edge_without_containment(
        Some(ElkConnectableShapeRef::Node(node3_1_1.clone())),
        Some(ElkConnectableShapeRef::Node(node3.clone())),
    );
    let containment =
        ElkGraphUtil::find_best_edge_containment(&to_grand_parent_edge).expect("containment");
    assert!(Rc::ptr_eq(&node3, &containment));

    let cross_hierarchy_edge = create_edge_without_containment(
        Some(ElkConnectableShapeRef::Node(node3_1.clone())),
        Some(ElkConnectableShapeRef::Node(node4_1.clone())),
    );
    let containment =
        ElkGraphUtil::find_best_edge_containment(&cross_hierarchy_edge).expect("containment");
    assert!(Rc::ptr_eq(&graph1, &containment));

    let cross_graph_edge = create_edge_without_containment(
        Some(ElkConnectableShapeRef::Node(node1)),
        Some(ElkConnectableShapeRef::Node(node_a)),
    );
    assert!(ElkGraphUtil::find_best_edge_containment(&cross_graph_edge).is_none());

    let source_missing_edge =
        create_edge_without_containment(None, Some(ElkConnectableShapeRef::Node(node2.clone())));
    let containment =
        ElkGraphUtil::find_best_edge_containment(&source_missing_edge).expect("containment");
    assert!(Rc::ptr_eq(&graph1, &containment));

    let target_missing_edge =
        create_edge_without_containment(Some(ElkConnectableShapeRef::Node(node2)), None);
    let containment =
        ElkGraphUtil::find_best_edge_containment(&target_missing_edge).expect("containment");
    assert!(Rc::ptr_eq(&graph1, &containment));
}

#[test]
#[should_panic(expected = "edge must have at least one source or target")]
fn test_find_best_edge_containment_with_unconnected_edge() {
    let edge = ElkGraphUtil::create_edge(None);
    ElkGraphUtil::find_best_edge_containment(&edge);
}

#[test]
fn test_all_incident_edges_for_shape_lists_incoming_edges_first() {
    // Java `ElkGraphUtil.allIncidentEdges(ElkConnectableShape)`: the incoming edges of the
    // shape, then its outgoing edges, without the edges of the ports of a node.
    let graph = ElkGraphUtil::create_graph();
    let node = ElkGraphUtil::create_node(Some(graph.clone()));
    let other = ElkGraphUtil::create_node(Some(graph.clone()));
    let port = ElkGraphUtil::create_port(Some(node.clone()));
    let node_shape = ElkConnectableShapeRef::Node(node.clone());
    let port_shape = ElkConnectableShapeRef::Port(port.clone());
    let other_shape = ElkConnectableShapeRef::Node(other.clone());

    let out_of_node =
        create_edge_without_containment(Some(node_shape.clone()), Some(other_shape.clone()));
    let into_node =
        create_edge_without_containment(Some(other_shape.clone()), Some(node_shape.clone()));
    let out_of_port =
        create_edge_without_containment(Some(port_shape.clone()), Some(other_shape.clone()));
    let into_port = create_edge_without_containment(Some(other_shape), Some(port_shape.clone()));

    let same =
        |actual: Vec<org_eclipse_elk_graph::org::eclipse::elk::graph::ElkEdgeRef>,
         expected: &[&org_eclipse_elk_graph::org::eclipse::elk::graph::ElkEdgeRef]| {
            assert_eq!(actual.len(), expected.len());
            for (actual, expected) in actual.iter().zip(expected) {
                assert!(Rc::ptr_eq(actual, expected));
            }
        };
    same(
        ElkGraphUtil::all_incident_edges_for_shape(&node_shape),
        &[&into_node, &out_of_node],
    );
    same(
        ElkGraphUtil::all_incident_edges_for_shape(&port_shape),
        &[&into_port, &out_of_port],
    );
}
