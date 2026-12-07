use org_eclipse_elk_alg_radial::org::eclipse::elk::alg::radial::intermediate::CalculateGraphSize;
use org_eclipse_elk_alg_radial::org::eclipse::elk::alg::radial::options::{
    RadialMetaDataProvider, RadialOptions, RadialTranslationStrategy,
};
use org_eclipse_elk_alg_radial::org::eclipse::elk::alg::radial::RadialLayoutProvider;
use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutMetaDataService;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;
use org_eclipse_elk_core::org::eclipse::elk::core::IGraphLayoutEngine;
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{ElkConnectableShapeRef, ElkNodeRef};

fn init_radial_options() {
    LayoutMetaDataService::get_instance()
        .register_layout_meta_data_provider(&RadialMetaDataProvider);
}

/// Four rotations give the same edge length up to the last bit of `Math.cos`/`Math.sin`, and
/// Java keeps the first of the shortest ones.
#[test]
fn edge_length_optimization_picks_the_java_rotation() {
    init_radial_options();
    let parent = ElkGraphUtil::create_graph();
    let root = ElkGraphUtil::create_node(Some(parent.clone()));
    let child = ElkGraphUtil::create_node(Some(parent.clone()));
    ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(root.clone()),
        ElkConnectableShapeRef::Node(child.clone()),
    );
    set_dimensions(&root, 30.0, 30.0);
    set_dimensions(&child, 60.0, 30.0);
    set_node_property(
        &parent,
        CoreOptions::ALGORITHM,
        RadialOptions::ALGORITHM_ID.to_string(),
    );
    set_node_property(
        &parent,
        RadialOptions::OPTIMIZATION_CRITERIA,
        RadialTranslationStrategy::EdgeLength,
    );
    RadialLayoutProvider::new().layout(&parent, &mut BasicProgressMonitor::new());

    // ELK 0.12.2 on a JVM.
    for (node, expected_x, expected_y) in [
        (&root, 12.0, 41.406830507847495),
        (&child, 57.29293755891091, 12.0),
    ] {
        let (x, y) = node_location(node);
        assert!(
            (x - expected_x).abs() < 1e-9,
            "x = {x}, expected {expected_x}"
        );
        assert!(
            (y - expected_y).abs() < 1e-9,
            "y = {y}, expected {expected_y}"
        );
    }
}

/// Java `Math.min`/`Math.max` keep a NaN coordinate, so the graph size becomes NaN.
#[test]
fn graph_size_is_nan_for_a_nan_position() {
    init_radial_options();
    let parent = ElkGraphUtil::create_graph();
    let first = ElkGraphUtil::create_node(Some(parent.clone()));
    let second = ElkGraphUtil::create_node(Some(parent.clone()));
    set_dimensions(&first, 30.0, 30.0);
    set_dimensions(&second, 30.0, 30.0);
    {
        let mut node_mut = second.borrow_mut();
        node_mut.connectable().shape().set_location(f64::NAN, 50.0);
    }

    let mut graph = parent.clone();
    CalculateGraphSize.process(&mut graph, &mut BasicProgressMonitor::new());

    let mut parent_mut = parent.borrow_mut();
    let shape = parent_mut.connectable().shape();
    assert!(shape.width().is_nan(), "width = {}", shape.width());
    assert!(!shape.height().is_nan(), "height = {}", shape.height());
}

fn set_dimensions(node: &ElkNodeRef, width: f64, height: f64) {
    let mut node_mut = node.borrow_mut();
    node_mut.connectable().shape().set_dimensions(width, height);
}

fn node_location(node: &ElkNodeRef) -> (f64, f64) {
    let mut node_mut = node.borrow_mut();
    let shape = node_mut.connectable().shape();
    (shape.x(), shape.y())
}

fn set_node_property<T: Clone + Send + Sync + 'static>(
    node: &ElkNodeRef,
    property: &Property<T>,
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
