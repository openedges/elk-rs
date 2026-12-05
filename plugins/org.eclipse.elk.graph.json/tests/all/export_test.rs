use serde_json::Value;

use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::options::LayeredOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::math::{
    ElkPadding, ElkRectangle, KVector, KVectorChain,
};
use org_eclipse_elk_core::org::eclipse::elk::core::options::{
    BoxLayouterOptions, CoreOptions, Direction, PackingMode,
};
use org_eclipse_elk_core::org::eclipse::elk::core::util::IndividualSpacings;
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkConnectableShapeRef;
use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::layout_api::ensure_initialized;
use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::ElkGraphJson;

use super::common::*;

#[test]
fn export_portless_edge() {
    let graph = ElkGraphUtil::create_graph();
    let node1 = ElkGraphUtil::create_node(Some(graph.clone()));
    let node2 = ElkGraphUtil::create_node(Some(graph.clone()));
    ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(node1),
        ElkConnectableShapeRef::Node(node2),
    );

    ElkGraphJson::for_elk(graph).to_json();
}

#[test]
fn export_unique_ids() {
    let graph = ElkGraphUtil::create_graph();
    let node1 = ElkGraphUtil::create_node(Some(graph.clone()));
    let node2 = ElkGraphUtil::create_node(Some(graph.clone()));
    set_node_identifier(&node1, "foo");
    set_node_identifier(&node2, "foo");

    let json = ElkGraphJson::for_elk(graph).to_json();
    assert!(json.contains("foo_g"));
}

#[test]
fn export_ids_increasing() {
    let graph = ElkGraphUtil::create_graph();
    ElkGraphUtil::create_node(Some(graph.clone()));
    let node2 = ElkGraphUtil::create_node(Some(graph.clone()));
    set_node_identifier(&node2, "foo");
    ElkGraphUtil::create_node(Some(graph.clone()));

    let json = ElkGraphJson::for_elk(graph).to_json();
    assert!(json.contains("n1"));
    assert!(json.contains("foo"));
    assert!(json.contains("n2"));
    assert!(!json.contains("n3"));
}

#[test]
fn export_omit_unknown_properties() {
    ensure_initialized();
    let graph = ElkGraphUtil::create_graph();
    set_node_property(&graph, CoreOptions::DIRECTION, Direction::Right);

    let dummy = Property::<i32>::new("foo.bar.dummy");
    {
        let mut graph_mut = graph.borrow_mut();
        graph_mut
            .connectable()
            .shape()
            .graph_element()
            .properties_mut()
            .set_property(&dummy, Some(0));
    }

    let json1 = ElkGraphJson::for_elk(graph.clone())
        .omit_unknown_layout_options(true)
        .to_json();
    assert!(json1.contains("direction"));
    assert!(!json1.contains("foo.bar.dummy"));

    let json2 = ElkGraphJson::for_elk(graph)
        .omit_unknown_layout_options(false)
        .to_json();
    assert!(json2.contains("direction"));
    assert!(json2.contains("foo.bar.dummy"));
}

#[test]
fn export_dont_write_empty_junction_points() {
    let graph = ElkGraphUtil::create_graph();
    let n1 = ElkGraphUtil::create_node(Some(graph.clone()));
    let n2 = ElkGraphUtil::create_node(Some(graph.clone()));
    ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(n1),
        ElkConnectableShapeRef::Node(n2),
    );

    let json = ElkGraphJson::for_elk(graph).omit_layout(false).to_json();
    assert!(!json.contains("layoutOptions"));
    assert!(!json.contains("junctionPoints"));
}

#[test]
fn export_junction_points() {
    let graph = ElkGraphUtil::create_graph();
    let n1 = ElkGraphUtil::create_node(Some(graph.clone()));
    let n2 = ElkGraphUtil::create_node(Some(graph.clone()));
    let edge = ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(n1),
        ElkConnectableShapeRef::Node(n2),
    );

    let junctions = KVectorChain::from_vectors(&[
        KVector::with_values(1.0, 2.0),
        KVector::with_values(3.0, 4.0),
    ]);
    set_edge_property(&edge, CoreOptions::JUNCTION_POINTS, junctions);

    let json = ElkGraphJson::for_elk(graph).omit_layout(false).to_json();
    let value: Value = serde_json::from_str(&json).unwrap();
    let edge_obj = value["edges"]
        .as_array()
        .and_then(|edges| edges.first())
        .expect("edge");
    let points = edge_obj["junctionPoints"]
        .as_array()
        .expect("junctionPoints");
    assert_eq!(points.len(), 2);
    assert_eq!(points[0]["x"].as_f64().unwrap(), 1.0);
    assert_eq!(points[0]["y"].as_f64().unwrap(), 2.0);
    assert_eq!(points[1]["x"].as_f64().unwrap(), 3.0);
    assert_eq!(points[1]["y"].as_f64().unwrap(), 4.0);
}

#[test]
fn export_short_option_keys_and_java_double_formatting() {
    ensure_initialized();

    let graph = ElkGraphUtil::create_graph();
    let node_a = ElkGraphUtil::create_node(Some(graph.clone()));
    set_node_identifier(&node_a, "a");

    // Exact options from openedges/elk-lean#4 items 1 & 2
    set_node_property(&node_a, CoreOptions::ASPECT_RATIO, 2.0);
    set_node_property(
        &node_a,
        CoreOptions::NODE_SIZE_MINIMUM,
        KVector::with_values(10.0, 20.0),
    );
    set_node_property(&node_a, LayeredOptions::LAYERING_LAYER_ID, 3);
    set_node_property(
        &node_a,
        LayeredOptions::CROSSING_MINIMIZATION_POSITION_ID,
        4,
    );
    // Ambiguous leaves preserve distinguishing prefix / immediate group
    set_node_property(&node_a, CoreOptions::DIRECTION, Direction::Down);
    set_node_property(&node_a, LayeredOptions::PRIORITY_DIRECTION, 2);
    set_node_property(
        &node_a,
        CoreOptions::PADDING,
        ElkPadding::with_values(1.0, 2.5, 0.0, 1e7),
    );

    // Boundary double formatting cases (matching JDK 21 Double.toString)
    let p_neg_zero = Property::<f64>::new("test.negZero");
    let p_milli = Property::<f64>::new("test.milli");
    let p_sub_milli = Property::<f64>::new("test.subMilli");
    let p_sci_frac = Property::<f64>::new("test.sciFrac");
    let p_max_plain = Property::<f64>::new("test.maxPlain");
    let p_neg_ten_mil = Property::<f64>::new("test.negTenMil");
    let p_below_milli = Property::<f64>::new("test.belowMilli");
    let p_below_ten_mil = Property::<f64>::new("test.belowTenMil");
    let p_min_val = Property::<f64>::new("test.minVal");
    let p_neg_min_val = Property::<f64>::new("test.negMinVal");
    let p_sub_2 = Property::<f64>::new("test.sub2");
    let p_sub_20 = Property::<f64>::new("test.sub20");
    let p_nan = Property::<f64>::new("test.nan");
    let p_inf = Property::<f64>::new("test.inf");
    let p_neg_inf = Property::<f64>::new("test.negInf");
    let p_double_list = Property::<Vec<f64>>::new("test.doubleList");
    let p_rect = Property::<ElkRectangle>::new("test.rect");
    let p_indiv = Property::<IndividualSpacings>::new("test.indiv");
    let p_legacy_layer = Property::<i32>::new("org.eclipse.elk.layered.layering.layerChoiceConstraint");
    let mut indiv = IndividualSpacings::new();
    indiv
        .properties_mut()
        .set_property(CoreOptions::SPACING_NODE_NODE, Some(5.0));
    set_node_property(&node_a, &p_neg_zero, -0.0);
    set_node_property(&node_a, &p_milli, 0.001);
    set_node_property(&node_a, &p_sub_milli, 1e-4);
    set_node_property(&node_a, &p_sci_frac, 1.5e-4);
    set_node_property(&node_a, &p_max_plain, 9_999_999.0);
    set_node_property(&node_a, &p_neg_ten_mil, -1e7);
    set_node_property(&node_a, &p_below_milli, 0.001_f64.next_down());
    set_node_property(&node_a, &p_below_ten_mil, 1e7_f64.next_down());
    set_node_property(&node_a, &p_min_val, f64::from_bits(1));
    set_node_property(&node_a, &p_neg_min_val, -f64::from_bits(1));
    set_node_property(&node_a, &p_sub_2, f64::from_bits(2));
    set_node_property(&node_a, &p_sub_20, f64::from_bits(20));
    set_node_property(&node_a, &p_nan, f64::NAN);
    set_node_property(&node_a, &p_inf, f64::INFINITY);
    set_node_property(&node_a, &p_neg_inf, f64::NEG_INFINITY);
    set_node_property(&node_a, &p_double_list, vec![0.0, 2.0, 1.5, 1e-4, 1e7]);
    set_node_property(&node_a, &p_rect, ElkRectangle::with_values(1.0, 2.0, 3.0, 4.0));
    set_node_property(&node_a, &p_indiv, indiv);
    set_node_property(&node_a, &p_legacy_layer, 7);

    let json = ElkGraphJson::for_elk(graph.clone())
        .omit_unknown_layout_options(false)
        .to_json();
    let value: Value = serde_json::from_str(&json).unwrap();
    let opts = value["children"][0]["layoutOptions"]
        .as_object()
        .expect("layoutOptions");

    assert_eq!(opts.get("aspectRatio").and_then(Value::as_str), Some("2.0"));
    assert_eq!(
        opts.get("nodeSize.minimum").and_then(Value::as_str),
        Some("(10.0,20.0)")
    );
    assert_eq!(
        opts.get("layering.layerId").and_then(Value::as_str),
        Some("3")
    );
    assert_eq!(
        opts.get("crossingMinimization.positionId")
            .and_then(Value::as_str),
        Some("4")
    );
    assert_eq!(
        opts.get("elk.direction").and_then(Value::as_str),
        Some("DOWN")
    );
    assert_eq!(
        opts.get("priority.direction").and_then(Value::as_str),
        Some("2")
    );
    assert_eq!(
        opts.get("elk.padding").and_then(Value::as_str),
        Some("[top=1.0,left=1.0E7,bottom=0.0,right=2.5]")
    );
    assert_eq!(
        opts.get("test.negZero").and_then(Value::as_str),
        Some("-0.0")
    );
    assert_eq!(
        opts.get("test.milli").and_then(Value::as_str),
        Some("0.001")
    );
    assert_eq!(
        opts.get("test.subMilli").and_then(Value::as_str),
        Some("1.0E-4")
    );
    assert_eq!(
        opts.get("test.sciFrac").and_then(Value::as_str),
        Some("1.5E-4")
    );
    assert_eq!(
        opts.get("test.maxPlain").and_then(Value::as_str),
        Some("9999999.0")
    );
    assert_eq!(
        opts.get("test.negTenMil").and_then(Value::as_str),
        Some("-1.0E7")
    );
    assert_eq!(
        opts.get("test.belowMilli").and_then(Value::as_str),
        Some("9.999999999999998E-4")
    );
    assert_eq!(
        opts.get("test.belowTenMil").and_then(Value::as_str),
        Some("9999999.999999998")
    );
    assert_eq!(
        opts.get("test.minVal").and_then(Value::as_str),
        Some("4.9E-324")
    );
    assert_eq!(
        opts.get("test.negMinVal").and_then(Value::as_str),
        Some("-4.9E-324")
    );
    assert_eq!(
        opts.get("test.sub2").and_then(Value::as_str),
        Some("9.9E-324")
    );
    assert_eq!(
        opts.get("test.sub20").and_then(Value::as_str),
        Some("9.9E-323")
    );
    assert_eq!(opts.get("test.nan").and_then(Value::as_str), Some("NaN"));
    assert_eq!(
        opts.get("test.inf").and_then(Value::as_str),
        Some("Infinity")
    );
    assert_eq!(
        opts.get("test.negInf").and_then(Value::as_str),
        Some("-Infinity")
    );
    assert_eq!(
        opts.get("test.doubleList").and_then(Value::as_str),
        Some("[0.0, 2.0, 1.5, 1.0E-4, 1.0E7]")
    );
    assert_eq!(
        opts.get("test.rect").and_then(Value::as_str),
        Some("Rect[x=1.0,y=2.0,w=3.0,h=4.0]")
    );
    assert_eq!(
        opts.get("test.indiv").and_then(Value::as_str),
        Some("org.eclipse.elk.spacing.nodeNode:5.0")
    );
    assert_eq!(
        opts.get("layering.layerChoiceConstraint")
            .and_then(Value::as_str),
        Some("7")
    );

    // short_layout_option_keys(false) preserves full property IDs
    let full_json = ElkGraphJson::for_elk(graph)
        .short_layout_option_keys(false)
        .omit_unknown_layout_options(true)
        .to_json();
    let full_val: Value = serde_json::from_str(&full_json).unwrap();
    let full_opts = full_val["children"][0]["layoutOptions"]
        .as_object()
        .expect("full layoutOptions");
    assert_eq!(
        full_opts
            .get("org.eclipse.elk.aspectRatio")
            .and_then(Value::as_str),
        Some("2.0")
    );
    assert_eq!(
        full_opts
            .get("org.eclipse.elk.nodeSize.minimum")
            .and_then(Value::as_str),
        Some("(10.0,20.0)")
    );
}

#[test]
fn export_box_packing_mode_enum() {
    ensure_initialized();

    let graph = ElkGraphUtil::create_graph();
    set_node_property(
        &graph,
        BoxLayouterOptions::BOX_PACKING_MODE,
        PackingMode::GroupMixed,
    );
    let n_simple = ElkGraphUtil::create_node(Some(graph.clone()));
    set_node_property(
        &n_simple,
        BoxLayouterOptions::BOX_PACKING_MODE,
        PackingMode::Simple,
    );
    let n_dec = ElkGraphUtil::create_node(Some(graph.clone()));
    set_node_property(
        &n_dec,
        BoxLayouterOptions::BOX_PACKING_MODE,
        PackingMode::GroupDec,
    );
    let n_inc = ElkGraphUtil::create_node(Some(graph.clone()));
    set_node_property(
        &n_inc,
        BoxLayouterOptions::BOX_PACKING_MODE,
        PackingMode::GroupInc,
    );

    let short_json = ElkGraphJson::for_elk(graph.clone()).to_json();
    let short_val: Value = serde_json::from_str(&short_json).unwrap();
    assert_eq!(
        short_val["layoutOptions"]["box.packingMode"].as_str(),
        Some("GROUP_MIXED")
    );
    assert_eq!(
        short_val["children"][0]["layoutOptions"]["box.packingMode"].as_str(),
        Some("SIMPLE")
    );
    assert_eq!(
        short_val["children"][1]["layoutOptions"]["box.packingMode"].as_str(),
        Some("GROUP_DEC")
    );
    assert_eq!(
        short_val["children"][2]["layoutOptions"]["box.packingMode"].as_str(),
        Some("GROUP_INC")
    );

    let full_json = ElkGraphJson::for_elk(graph)
        .short_layout_option_keys(false)
        .to_json();
    let full_val: Value = serde_json::from_str(&full_json).unwrap();
    assert_eq!(
        full_val["layoutOptions"]["org.eclipse.elk.box.packingMode"].as_str(),
        Some("GROUP_MIXED")
    );
}
