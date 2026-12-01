use org_eclipse_elk_alg_mrtree::org::eclipse::elk::alg::mrtree::options::{
    MrTreeMetaDataProvider, MrTreeOptions,
};
use org_eclipse_elk_core::org::eclipse::elk::core::data::{
    LayoutAlgorithmResolver, LayoutMetaDataService,
};
use org_eclipse_elk_core::org::eclipse::elk::core::graph_layout_engine::IGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::math::ElkPadding;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::recursive_graph_layout_engine::RecursiveGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{BasicProgressMonitor, ElkUtil};
use org_eclipse_elk_core::org::eclipse::elk::core::LayoutConfigurator;
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{ElkConnectableShapeRef, ElkNodeRef};

const DOUBLE_EQ_EPSILON: f64 = 1.0e-4;
const CASES: [(f64, f64, f64, f64, f64, f64, f64); 3] = [
    (20.0, 20.0, 10.0, 10.0, 10.0, 10.0, 10.0),
    (15.0, 30.0, 7.0, 9.0, 11.0, 13.0, 15.0),
    (25.0, 15.0, 0.0, 0.0, 0.0, 0.0, 20.0),
];

fn init_mrtree_options() {
    let service = LayoutMetaDataService::get_instance();
    service.register_layout_meta_data_provider(&MrTreeMetaDataProvider);
}

#[test]
fn graph_size_calculation_test() {
    init_mrtree_options();

    for (
        node_width,
        node_height,
        padding_left,
        padding_right,
        padding_top,
        padding_bottom,
        node_node_spacing,
    ) in CASES
    {
        let graph = ElkGraphUtil::create_graph();
        set_node_property(
            &graph,
            CoreOptions::ALGORITHM,
            MrTreeOptions::ALGORITHM_ID.to_string(),
        );
        set_node_property(
            &graph,
            CoreOptions::PADDING,
            ElkPadding::with_values(padding_top, padding_right, padding_bottom, padding_left),
        );
        set_node_property(&graph, CoreOptions::SPACING_NODE_NODE, node_node_spacing);

        let n1 = create_node(&graph, node_width, node_height);
        let n2 = create_node(&graph, node_width, node_height);
        let n3 = create_node(&graph, node_width, node_height);

        ElkGraphUtil::create_simple_edge(
            ElkConnectableShapeRef::Node(n1.clone()),
            ElkConnectableShapeRef::Node(n2),
        );
        ElkGraphUtil::create_simple_edge(
            ElkConnectableShapeRef::Node(n1),
            ElkConnectableShapeRef::Node(n3),
        );

        run_recursive_layout(&graph);

        let (graph_width, graph_height) = node_dimensions(&graph);
        let expected_width =
            padding_left + node_width + node_node_spacing + node_width + padding_right;
        let expected_height =
            padding_top + node_height + node_node_spacing + node_height + padding_bottom;

        assert_close(graph_width, expected_width, "graph width");
        assert_close(graph_height, expected_height, "graph height");
    }
}

#[test]
fn components_graph_size_calculation_test() {
    init_mrtree_options();

    for (node_width, node_height, _, _, _, _, _) in CASES {
        let graph = ElkGraphUtil::create_graph();
        set_node_property(
            &graph,
            CoreOptions::ALGORITHM,
            MrTreeOptions::ALGORITHM_ID.to_string(),
        );
        set_node_property(&graph, CoreOptions::PADDING, ElkPadding::with_any(0.0));
        set_node_property(&graph, CoreOptions::SPACING_NODE_NODE, 0.0_f64);
        // Force horizontal component packing to keep the expectation stable.
        set_node_property(&graph, CoreOptions::ASPECT_RATIO, 1000.0_f64);

        create_node(&graph, node_width, node_height);
        create_node(&graph, node_width, node_height);

        run_recursive_layout(&graph);

        let (graph_width, graph_height) = node_dimensions(&graph);
        assert_close(
            graph_width,
            node_width + node_width,
            "components graph width",
        );
        assert_close(graph_height, node_height, "components graph height");
    }
}

#[test]
fn crossed_components_match_java_with_compaction_and_parallel_edges() {
    use org_eclipse_elk_core::org::eclipse::elk::core::options::direction::Direction;

    init_mrtree_options();
    let graph = ElkGraphUtil::create_graph();
    set_node_property(
        &graph,
        CoreOptions::ALGORITHM,
        MrTreeOptions::ALGORITHM_ID.to_string(),
    );
    set_node_property(&graph, CoreOptions::DIRECTION, Direction::Left);
    set_node_property(&graph, MrTreeOptions::COMPACTION, true);
    let nodes: Vec<_> = (0..8)
        .map(|i| create_node(&graph, 25.0 + 3.0 * i as f64, 20.0 + 5.0 * i as f64))
        .collect();
    let edges: Vec<_> = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 4),
        (0, 4),
        (4, 1),
        (0, 5),
        (5, 2),
        (1, 2),
        (6, 7),
    ]
    .into_iter()
    .map(|(source, target)| {
        ElkGraphUtil::create_simple_edge(
            ElkConnectableShapeRef::Node(nodes[source].clone()),
            ElkConnectableShapeRef::Node(nodes[target].clone()),
        )
    })
    .collect();

    run_recursive_layout(&graph);

    // Coordinates and bends from ELK v0.12.2 with the same eight nodes and ten edges.
    let mut compacted = nodes[3].borrow_mut();
    let shape = compacted.connectable().shape();
    assert_eq!((shape.x(), shape.y()), (22.5, 22.5));
    let mut second_component = nodes[6].borrow_mut();
    let shape = second_component.connectable().shape();
    assert_eq!((shape.x(), shape.y()), (86.5, 140.0));
    let first = edges[1].borrow_mut().sections().get(0).unwrap();
    assert_eq!(first.borrow_mut().bend_points().len(), 3);
    let parallel = edges[8].borrow_mut().sections().get(0).unwrap();
    let mut section = parallel.borrow_mut();
    assert_eq!((section.start_x(), section.start_y()), (254.5, 40.0));
    assert_eq!((section.end_x(), section.end_y()), (254.5, 40.0));
    assert!(section.bend_points().is_empty());
}

fn create_node(parent: &ElkNodeRef, width: f64, height: f64) -> ElkNodeRef {
    let node = ElkGraphUtil::create_node(Some(parent.clone()));
    {
        let mut node_mut = node.borrow_mut();
        node_mut.connectable().shape().set_dimensions(width, height);
    }
    node
}

fn run_recursive_layout(graph: &ElkNodeRef) {
    let mut configurator = LayoutConfigurator::new();
    let mut resolver = LayoutAlgorithmResolver::new();
    ElkUtil::apply_visitors(graph, &mut [&mut configurator, &mut resolver]);

    let mut engine = RecursiveGraphLayoutEngine::new();
    let mut monitor = BasicProgressMonitor::new();
    engine.layout(graph, &mut monitor);
}

fn node_dimensions(node: &ElkNodeRef) -> (f64, f64) {
    let mut node_mut = node.borrow_mut();
    let shape = node_mut.connectable().shape();
    (shape.width(), shape.height())
}

fn assert_close(actual: f64, expected: f64, context: &str) {
    assert!(
        (actual - expected).abs() <= DOUBLE_EQ_EPSILON,
        "{context} mismatch: actual={actual}, expected={expected}, eps={DOUBLE_EQ_EPSILON}"
    );
}

fn set_node_property<T: Clone + Send + Sync + 'static>(
    node: &ElkNodeRef,
    property: &'static std::sync::LazyLock<Property<T>>,
    value: T,
) {
    let mut node_mut = node.borrow_mut();
    node_mut
        .connectable()
        .shape()
        .graph_element()
        .properties_mut()
        .set_property(property, Some(value));
}
