use std::cell::RefCell;
use std::rc::Rc;

use serde_json::Value;

use org_eclipse_elk_core::org::eclipse::elk::core::graph_layout_engine::IGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::recursive_graph_layout_engine::RecursiveGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{BasicProgressMonitor, Maybe};
use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::layout_api::{
    ensure_initialized, layout_json, layout_value,
};
use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::ElkGraphJson;

use super::common::parse_lenient_json;

fn layout_via_dom(input: &str) -> Value {
    ensure_initialized();
    let shared = Rc::new(RefCell::new(parse_lenient_json(input)));
    let mut importer = Maybe::default();
    let root = ElkGraphJson::for_graph_shared(shared.clone())
        .remember_importer(&mut importer)
        .to_elk()
        .unwrap();

    let mut engine = RecursiveGraphLayoutEngine::new();
    engine.layout(&root, &mut BasicProgressMonitor::new());

    importer
        .get_mut()
        .expect("importer")
        .transfer_layout(&root)
        .unwrap();

    let computed = shared.borrow().clone();
    computed
}

fn layout_via_stream(input: &str) -> Value {
    let out = layout_json(input, "{}").expect("layout_json");
    serde_json::from_str(&out).expect("valid JSON output")
}

#[test]
fn box_group_mixed_equal_areas_match_java_priority_queue_order() {
    let graph = r#"{
        "id": "g",
        "layoutOptions": {
            "algorithm": "box",
            "box.packingMode": "GROUP_MIXED"
        },
        "children": [
            { "id": "a", "width": 30, "height": 30 },
            { "id": "b", "width": 30, "height": 30 },
            { "id": "c", "width": 20, "height": 120 },
            { "id": "d", "width": 10, "height": 30 }
        ]
    }"#;

    for out in [layout_via_dom(graph), layout_via_stream(graph)] {
        assert_eq!(out["width"].as_f64().unwrap(), 95.0);
        assert_eq!(out["height"].as_f64().unwrap(), 150.0);
        assert_eq!(out["children"][0]["x"].as_f64().unwrap(), 50.0);
        assert_eq!(out["children"][0]["y"].as_f64().unwrap(), 15.0);
        assert_eq!(out["children"][1]["x"].as_f64().unwrap(), 50.0);
        assert_eq!(out["children"][1]["y"].as_f64().unwrap(), 105.0);
        assert_eq!(out["children"][2]["x"].as_f64().unwrap(), 15.0);
        assert_eq!(out["children"][2]["y"].as_f64().unwrap(), 15.0);
        assert_eq!(out["children"][3]["x"].as_f64().unwrap(), 50.0);
        assert_eq!(out["children"][3]["y"].as_f64().unwrap(), 60.0);
    }
}

#[test]
fn double_option_trims_whitespace_in_dom_and_streaming_paths() {
    let graph = r#"{
        "id": "g",
        "layoutOptions": {
            "algorithm": "box",
            "spacing.nodeNode": " 50"
        },
        "children": [
            { "id": "a", "width": 10, "height": 10 },
            { "id": "b", "width": 10, "height": 10 }
        ]
    }"#;

    for out in [layout_via_dom(graph), layout_via_stream(graph)] {
        assert_eq!(out["width"].as_f64().unwrap(), 40.0);
        assert_eq!(out["height"].as_f64().unwrap(), 100.0);
        assert_eq!(out["children"][0]["x"].as_f64().unwrap(), 15.0);
        assert_eq!(out["children"][0]["y"].as_f64().unwrap(), 15.0);
        assert_eq!(out["children"][1]["x"].as_f64().unwrap(), 15.0);
        assert_eq!(out["children"][1]["y"].as_f64().unwrap(), 75.0);
    }
}

#[test]
fn fixed_orthogonal_junction_points_use_java_signum_for_zero() {
    let graph = r#"{
        "id": "g",
        "layoutOptions": {
            "algorithm": "fixed",
            "edgeRouting": "ORTHOGONAL"
        },
        "children": [{
            "id": "a", "x": 10, "y": 10, "width": 15, "height": 10,
            "layoutOptions": { "position": "(10,10)" },
            "ports": [
                { "id": "p", "x": 10, "y": 10, "width": 15, "height": 10, "layoutOptions": { "position": "(10,10)" } },
                { "id": "q", "x": 10, "y": 10, "width": 10, "height": 10, "layoutOptions": { "position": "(10,10)" } }
            ]
        }],
        "edges": [
            {
                "id": "e0", "sources": ["q"], "targets": ["p"],
                "sections": [{
                    "id": "s0",
                    "startPoint": { "x": 10, "y": -15 },
                    "bendPoints": [{ "x": 10, "y": 10 }, { "x": -15, "y": 10 }],
                    "endPoint": { "x": 10, "y": -15 }
                }]
            },
            {
                "id": "e1", "sources": ["p"], "targets": ["a"],
                "sections": [{
                    "id": "s1",
                    "startPoint": { "x": -15, "y": 10 },
                    "bendPoints": [{ "x": -15, "y": 10 }],
                    "endPoint": { "x": 10, "y": -15 }
                }]
            }
        ]
    }"#;

    for out in [layout_via_dom(graph), layout_via_stream(graph)] {
        assert_eq!(out["width"].as_f64().unwrap(), 65.0);
        assert_eq!(out["height"].as_f64().unwrap(), 60.0);
        let e0_jps = out["edges"][0]["junctionPoints"]
            .as_array()
            .expect("e0 must have junctionPoints");
        assert_eq!(e0_jps.len(), 1);
        assert_eq!(e0_jps[0]["x"].as_f64().unwrap(), -15.0);
        assert_eq!(e0_jps[0]["y"].as_f64().unwrap(), 10.0);
        assert!(
            out["edges"][1].get("junctionPoints").is_none(),
            "e1 must not have junctionPoints"
        );
    }
}

#[test]
fn box_spacing_rounds_to_f32_like_java_float_value() {
    let graph = r#"{
        "id": "g",
        "layoutOptions": {
            "algorithm": "box",
            "spacing.nodeNode": "33.3"
        },
        "children": [
            { "id": "a", "width": 20, "height": 10 },
            { "id": "b", "width": 15, "height": 10 }
        ]
    }"#;

    for out in [layout_via_dom(graph), layout_via_stream(graph)] {
        assert_eq!(out["width"].as_f64().unwrap(), 50.0);
        assert_eq!(out["height"].as_f64().unwrap(), 83.29999923706055);
        assert_eq!(out["children"][0]["x"].as_f64().unwrap(), 15.0);
        assert_eq!(out["children"][0]["y"].as_f64().unwrap(), 58.29999923706055);
        assert_eq!(out["children"][1]["x"].as_f64().unwrap(), 15.0);
        assert_eq!(out["children"][1]["y"].as_f64().unwrap(), 15.0);
    }
}

#[test]
fn sum_order_exact_ulp_parity_for_random_box_and_layered_compaction() {
    let graph_a = r#"{
        "id": "A",
        "layoutOptions": {
            "algorithm": "random",
            "aspectRatio": "1",
            "spacing.nodeNode": "1",
            "randomSeed": "2"
        },
        "children": [{ "id": "a", "width": 1.5, "height": 3 }]
    }"#;
    for out in [layout_via_dom(graph_a), layout_via_stream(graph_a)] {
        assert_eq!(out["width"].as_f64().unwrap(), 62.54950975679639);
        assert_eq!(out["height"].as_f64().unwrap(), 63.0);
        assert_eq!(out["children"][0]["x"].as_f64().unwrap(), 15.767345843004678);
        assert_eq!(out["children"][0]["y"].as_f64().unwrap(), 15.0);
    }

    let graph_b = r#"{
        "id": "B",
        "layoutOptions": { "algorithm": "box" },
        "children": [{
            "id": "a", "width": 1, "height": 1,
            "layoutOptions": { "nodeSize.constraints": "[PORTS]" },
            "ports": [
                { "id": "p", "width": 1, "height": 1, "layoutOptions": { "port.side": "NORTH" } },
                { "id": "q", "width": 0.006344486078641381, "height": 1, "layoutOptions": { "port.side": "NORTH" } }
            ]
        }]
    }"#;
    for out in [layout_via_dom(graph_b), layout_via_stream(graph_b)] {
        assert_eq!(out["width"].as_f64().unwrap(), 37.00634448607864);
        assert_eq!(out["height"].as_f64().unwrap(), 32.0);
        assert_eq!(out["children"][0]["width"].as_f64().unwrap(), 7.006344486078641);
    }

    let graph_c = r#"{
        "id": "C",
        "layoutOptions": {
            "algorithm": "layered",
            "compaction.connectedComponents": "true"
        },
        "children": [
            { "id": "a", "width": 32.6, "height": 25.7, "ports": [{ "id": "p", "width": 56.9, "height": 54.3 }] },
            { "id": "b", "width": 57.0, "height": 29.6 }
        ]
    }"#;
    let dom_out = layout_via_dom(graph_c);
    let val_out = layout_value(serde_json::from_str(graph_c).unwrap(), "{}").unwrap();
    for (mode, out) in [("dom", &dom_out), ("layout_value", &val_out)] {
        assert_eq!(out["width"].as_f64().unwrap(), 113.5, "{mode}: {out}");
        assert_eq!(
            out["height"].as_f64().unwrap(),
            127.89999999999999,
            "{mode}: {out}"
        );
    }
    // Check raw layout_json output directly (serde_json::from_str without float_roundtrip
    // rounds "127.89999999999999" by 1 ULP on re-parse).
    let stream_raw = layout_json(graph_c, "{}").expect("layout_json");
    assert!(
        stream_raw.contains("\"height\":127.89999999999999"),
        "layout_json must emit exact 127.89999999999999, got: {stream_raw}"
    );
    assert_eq!(
        stream_raw,
        serde_json::to_string(&val_out).unwrap(),
        "streaming layout_json must match layout_value byte-for-byte"
    );
}

#[test]
fn random_layout_rounds_options_and_rand_fact_to_f32_like_java() {
    let graph = r#"{
        "id": "r6",
        "layoutOptions": {
            "algorithm": "random",
            "aspectRatio": "1.3",
            "spacing.nodeNode": "33.3",
            "randomSeed": "7"
        },
        "children": [
            { "id": "a", "width": 20, "height": 10 },
            { "id": "b", "width": 15, "height": 12 }
        ],
        "edges": [
            { "id": "e0", "sources": ["a"], "targets": ["b"] }
        ]
    }"#;

    let dom_out = layout_via_dom(graph);
    let val_out = layout_value(serde_json::from_str(graph).unwrap(), "{}").unwrap();
    for (mode, out) in [("dom", &dom_out), ("layout_value", &val_out)] {
        assert_eq!(out["width"].as_f64().unwrap(), 185.03755822189092, "{mode}");
        assert_eq!(out["height"].as_f64().unwrap(), 133.98672626898937, "{mode}");
        assert_eq!(
            out["children"][0]["x"].as_f64().unwrap(),
            91.7508431730616,
            "{mode}"
        );
        assert_eq!(
            out["children"][0]["y"].as_f64().unwrap(),
            62.93691032475918,
            "{mode}"
        );
        assert_eq!(
            out["children"][1]["x"].as_f64().unwrap(),
            53.32714922655148,
            "{mode}"
        );
        assert_eq!(
            out["children"][1]["y"].as_f64().unwrap(),
            70.61927263457574,
            "{mode}"
        );
        let bends = out["edges"][0]["sections"][0]["bendPoints"]
            .as_array()
            .expect("bendPoints");
        assert_eq!(bends.len(), 1, "{mode}");
        assert_eq!(bends[0]["x"].as_f64().unwrap(), 106.90546641150215, "{mode}");
        assert_eq!(bends[0]["y"].as_f64().unwrap(), 70.10578166443644, "{mode}");
    }
    // Check raw layout_json output directly (serde_json::from_str without float_roundtrip
    // rounds "106.90546641150215" by 1 ULP on re-parse).
    let stream_raw = layout_json(graph, "{}").expect("layout_json");
    assert!(
        stream_raw.contains("\"x\":106.90546641150215"),
        "layout_json must emit exact 106.90546641150215, got: {stream_raw}"
    );
    assert_eq!(
        stream_raw,
        serde_json::to_string(&val_out).unwrap(),
        "streaming layout_json must match layout_value byte-for-byte"
    );
}

#[test]
fn rectpacking_padding_sum_order_matches_java_exact_ulp() {
    let graph = r#"{
        "id": "r7",
        "layoutOptions": {
            "algorithm": "rectpacking",
            "org.eclipse.elk.padding": "[top=0.2,left=0.2,bottom=0.3,right=0.3]"
        },
        "children": [
            { "id": "a", "width": 0.1, "height": 0.1 }
        ]
    }"#;

    for out in [layout_via_dom(graph), layout_via_stream(graph)] {
        assert_eq!(out["width"].as_f64().unwrap(), 0.6);
        assert_eq!(out["height"].as_f64().unwrap(), 0.6);
        assert_eq!(out["children"][0]["x"].as_f64().unwrap(), 0.2);
        assert_eq!(out["children"][0]["y"].as_f64().unwrap(), 0.2);
    }
}
