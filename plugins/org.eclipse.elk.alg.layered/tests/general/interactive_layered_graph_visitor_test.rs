use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::options::LayeredOptions;
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout;
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::InteractiveLayeredGraphVisitor;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::options::direction::Direction;
use org_eclipse_elk_core::org::eclipse::elk::core::recursive_graph_layout_engine::RecursiveGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;
use org_eclipse_elk_core::org::eclipse::elk::core::IGraphLayoutEngine;
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{ElkConnectableShapeRef, ElkNodeRef};

const DIRECTIONS: [Direction; 4] = [
    Direction::Right,
    Direction::Left,
    Direction::Down,
    Direction::Up,
];

fn set_prop<T: Clone + Send + Sync + 'static>(
    node: &ElkNodeRef,
    property: &Property<T>,
    value: T,
) {
    node.borrow_mut()
        .connectable()
        .shape()
        .graph_element()
        .properties_mut()
        .set_property(property, Some(value));
}

fn graph(direction: Direction) -> (ElkNodeRef, Vec<ElkNodeRef>) {
    let parent = ElkGraphUtil::create_graph();
    set_prop(
        &parent,
        CoreOptions::ALGORITHM,
        LayeredOptions::ALGORITHM_ID.to_string(),
    );
    set_prop(&parent, CoreOptions::DIRECTION, direction);
    set_prop(
        &parent,
        LayeredOptions::GENERATE_POSITION_AND_LAYER_IDS,
        true,
    );

    let mut nodes = Vec::with_capacity(6);
    for i in 0..6 {
        let n = ElkGraphUtil::create_node(Some(parent.clone()));
        {
            let mut n_mut = n.borrow_mut();
            n_mut
                .connectable()
                .shape()
                .graph_element()
                .set_identifier(Some(format!("n{i}")));
            n_mut.connectable().shape().set_dimensions(30.0, 30.0);
        }
        nodes.push(n);
    }

    for &(src, tgt) in &[(0, 1), (0, 2), (1, 3), (2, 3), (3, 4), (3, 5)] {
        ElkGraphUtil::create_simple_edge(
            ElkConnectableShapeRef::Node(nodes[src].clone()),
            ElkConnectableShapeRef::Node(nodes[tgt].clone()),
        );
    }

    (parent, nodes)
}

fn layout_visit_layout(parent: &ElkNodeRef) {
    initialize_plain_java_layout();
    let mut engine = RecursiveGraphLayoutEngine::new();
    let mut monitor = BasicProgressMonitor::new();
    engine.layout(parent, &mut monitor);
    InteractiveLayeredGraphVisitor::new().visit_node(parent);
    let mut monitor2 = BasicProgressMonitor::new();
    engine.layout(parent, &mut monitor2);
}

fn horizontal(direction: Direction) -> bool {
    matches!(direction, Direction::Right | Direction::Left)
}

fn layer_coordinate(node: &ElkNodeRef, direction: Direction) -> f64 {
    let mut n = node.borrow_mut();
    if horizontal(direction) {
        n.connectable().shape().x()
    } else {
        n.connectable().shape().y()
    }
}

fn in_layer_coordinate(node: &ElkNodeRef, direction: Direction) -> f64 {
    let mut n = node.borrow_mut();
    if horizontal(direction) {
        n.connectable().shape().y()
    } else {
        n.connectable().shape().x()
    }
}

#[test]
fn test_successor_constraint_to_connected_node_is_ignored() {
    for direction in DIRECTIONS {
        let (parent, n) = graph(direction);
        set_prop(
            &n[3],
            LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF,
            "n4".to_string(),
        );
        layout_visit_layout(&parent);
        assert_ne!(
            layer_coordinate(&n[3], direction),
            layer_coordinate(&n[4], direction),
            "{direction:?}"
        );
    }
}

#[test]
fn test_predecessor_and_successor_constraints_to_connected_nodes_are_ignored() {
    for direction in DIRECTIONS {
        let (parent, n) = graph(direction);
        set_prop(
            &n[3],
            LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF,
            "n2".to_string(),
        );
        set_prop(
            &n[3],
            LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF,
            "n4".to_string(),
        );
        layout_visit_layout(&parent);
        assert_ne!(
            layer_coordinate(&n[3], direction),
            layer_coordinate(&n[2], direction),
            "{direction:?}"
        );
        assert_ne!(
            layer_coordinate(&n[3], direction),
            layer_coordinate(&n[4], direction),
            "{direction:?}"
        );
    }
}

#[test]
fn test_successor_constraint_in_layer_is_kept() {
    for direction in DIRECTIONS {
        let (parent, n) = graph(direction);
        set_prop(
            &n[4],
            LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF,
            "n5".to_string(),
        );
        layout_visit_layout(&parent);
        assert!(
            in_layer_coordinate(&n[5], direction) < in_layer_coordinate(&n[4], direction),
            "{direction:?}: expected n5 < n4"
        );
    }
}
