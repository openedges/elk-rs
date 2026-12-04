use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::graph::transform::elk_graph_importer::ElkGraphImporter;
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::graph::transform::elk_graph_transformer::OriginStore;
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout;
use org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutMetaDataService;
use org_eclipse_elk_core::org::eclipse::elk::core::math::ElkPadding;
use org_eclipse_elk_core::org::eclipse::elk::core::options::{CoreOptions, NodeLabelPlacement};
use org_eclipse_elk_core::org::eclipse::elk::core::util::{EnumSet, IndividualSpacings};
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{
    ElkConnectableShapeRef, ElkGraphElementRef,
};

fn approx_eq(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "expected {expected}, got {actual}"
    );
}

#[test]
fn importer_adds_inside_node_label_padding_to_graph_padding() {
    LayoutMetaDataService::get_instance();
    initialize_plain_java_layout();

    let graph = ElkGraphUtil::create_graph();
    graph
        .borrow_mut()
        .connectable()
        .shape()
        .graph_element()
        .properties_mut()
        .set_property(
            CoreOptions::PADDING,
            Some(ElkPadding::with_values(1.0, 2.0, 3.0, 4.0)),
        );
    let mut spacing_overrides = IndividualSpacings::new();
    spacing_overrides.properties_mut().set_property(
        CoreOptions::NODE_LABELS_PADDING,
        Some(ElkPadding::with_values(2.0, 3.0, 4.0, 5.0)),
    );
    spacing_overrides
        .properties_mut()
        .set_property(CoreOptions::SPACING_LABEL_LABEL, Some(1.0));
    graph
        .borrow_mut()
        .connectable()
        .shape()
        .graph_element()
        .properties_mut()
        .set_property(CoreOptions::SPACING_INDIVIDUAL, Some(spacing_overrides));

    let label = ElkGraphUtil::create_label(Some(ElkGraphElementRef::Node(graph.clone())));
    label.borrow_mut().shape().set_dimensions(10.0, 5.0);
    label
        .borrow_mut()
        .shape()
        .graph_element()
        .properties_mut()
        .set_property(
            CoreOptions::NODE_LABELS_PLACEMENT,
            Some(EnumSet::of(&[
                NodeLabelPlacement::Inside,
                NodeLabelPlacement::VTop,
                NodeLabelPlacement::HCenter,
            ])),
        );

    let mut origin_store = OriginStore::new();
    let mut importer = ElkGraphImporter::new(&mut origin_store);
    let lgraph = importer.import_graph(&graph);

    let mut graph_guard = lgraph.lock();    let padding = graph_guard.padding().clone();
    drop(graph_guard);

    // Top: base(1) + labelHeight(5) + nodeLabelsPadding.top(2) + cellGap(2)
    approx_eq(padding.top, 10.0);
    approx_eq(padding.right, 2.0);
    approx_eq(padding.bottom, 3.0);
    approx_eq(padding.left, 4.0);
}

#[test]
fn flat_importer_skips_active_inside_self_loop_but_imports_yo_only_self_loop() {
    LayoutMetaDataService::get_instance();
    initialize_plain_java_layout();

    let graph = ElkGraphUtil::create_graph();
    let active_node = ElkGraphUtil::create_node(Some(graph.clone()));
    active_node
        .borrow_mut()
        .connectable()
        .shape()
        .graph_element()
        .properties_mut()
        .set_property(CoreOptions::INSIDE_SELF_LOOPS_ACTIVATE, Some(true));
    let ap1 = ElkGraphUtil::create_port(Some(active_node.clone()));
    let ap2 = ElkGraphUtil::create_port(Some(active_node.clone()));
    let active_loop = ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Port(ap1),
        ElkConnectableShapeRef::Port(ap2),
    );
    active_loop
        .borrow_mut()
        .element()
        .properties_mut()
        .set_property(CoreOptions::INSIDE_SELF_LOOPS_YO, Some(true));

    let inactive_node = ElkGraphUtil::create_node(Some(graph.clone()));
    let yo_only_loop = ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(inactive_node.clone()),
        ElkConnectableShapeRef::Node(inactive_node.clone()),
    );
    yo_only_loop
        .borrow_mut()
        .element()
        .properties_mut()
        .set_property(CoreOptions::INSIDE_SELF_LOOPS_YO, Some(true));

    let mut origin_store = OriginStore::new();
    let mut importer = ElkGraphImporter::new(&mut origin_store);
    let lgraph = importer.import_graph(&graph);

    let nodes = lgraph.lock().layerless_nodes().clone();
    assert_eq!(nodes.len(), 2);

    let active_edges: usize = nodes[0]
        .lock()
        .ports()
        .iter()
        .map(|p| p.lock().outgoing_edges().len())
        .sum();
    let inactive_edges: usize = nodes[1]
        .lock()
        .ports()
        .iter()
        .map(|p| p.lock().outgoing_edges().len())
        .sum();

    assert_eq!(
        active_edges, 0,
        "flat importer must skip inside self-loop when insideSelfLoops.activate is enabled"
    );
    assert_eq!(
        inactive_edges, 1,
        "flat importer must import yo-only self-loop when insideSelfLoops.activate is not enabled"
    );
}
