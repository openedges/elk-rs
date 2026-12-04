use std::cell::RefCell;
use std::rc::Rc;

use serde_json::Value;

use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout;
use org_eclipse_elk_core::org::eclipse::elk::core::graph_layout_engine::IGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::recursive_graph_layout_engine::RecursiveGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{BasicProgressMonitor, Maybe};
use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::ElkGraphJson;

use super::common::parse_lenient_json;

const EPSILON: f64 = 1e-6;

fn assert_close(actual: f64, expected: f64, label: &str) {
    assert!(
        (actual - expected).abs() <= EPSILON,
        "{label}: expected {expected}, got {actual}"
    );
}

fn layout_via_dom(input: &str) -> Value {
    initialize_plain_java_layout();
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

#[test]
fn long_edge_joiner_reads_live_edge_lists_under_alternating_unzipping() {
    let graph = r#"{
        "id": "g",
        "layoutOptions": { "layered.layerUnzipping.strategy": "ALTERNATING" },
        "children": [
            { "id": "a" },
            {
                "id": "b",
                "width": 90,
                "layoutOptions": { "portConstraints": "FIXED_POS" },
                "ports": [{ "id": "p0" }, { "id": "p3", "x": -20 }]
            }
        ],
        "edges": [
            { "id": "e0", "sources": ["p3"], "targets": ["a"] },
            { "id": "e1", "sources": ["p3"], "targets": ["a"] }
        ]
    }"#;

    let out = layout_via_dom(graph);
    assert_close(out["width"].as_f64().unwrap(), 184.0, "graph width");
    assert_close(out["height"].as_f64().unwrap(), 45.0, "graph height");
    assert_close(out["children"][0]["x"].as_f64().unwrap(), 172.0, "node a x");
    assert_close(out["children"][0]["y"].as_f64().unwrap(), 12.0, "node a y");

    for (idx, name) in [(0, "e0"), (1, "e1")] {
        let sec = &out["edges"][idx]["sections"][0];
        assert_close(
            sec["startPoint"]["x"].as_f64().unwrap(),
            22.0,
            &format!("{name} start x"),
        );
        assert_close(
            sec["startPoint"]["y"].as_f64().unwrap(),
            22.0,
            &format!("{name} start y"),
        );
        assert_close(
            sec["endPoint"]["x"].as_f64().unwrap(),
            172.0,
            &format!("{name} end x must reach node a"),
        );
        assert_close(
            sec["endPoint"]["y"].as_f64().unwrap(),
            12.0,
            &format!("{name} end y"),
        );
    }
}

#[test]
fn network_simplex_flexible_node_uses_node_ports_surrounding_margin() {
    let default_margin_graph = r#"{
        "id": "g",
        "layoutOptions": {
            "algorithm": "layered",
            "layered.nodePlacement.strategy": "NETWORK_SIMPLEX"
        },
        "children": [{
            "id": "a",
            "width": 30,
            "height": 30,
            "layoutOptions": {
                "layered.nodePlacement.networkSimplex.nodeFlexibility": "PORT_POSITION"
            },
            "ports": [
                { "id": "p", "width": 20, "height": 20 },
                { "id": "q", "width": 20, "height": 30 },
                { "id": "r", "width": 20, "height": 20 }
            ]
        }]
    }"#;

    let out = layout_via_dom(default_margin_graph);
    let ports = out["children"][0]["ports"].as_array().expect("ports");
    assert_close(ports[0]["y"].as_f64().unwrap(), 70.0, "default p.y");
    assert_close(ports[1]["y"].as_f64().unwrap(), 30.0, "default q.y");
    assert_close(ports[2]["y"].as_f64().unwrap(), 0.0, "default r.y");

    let graph_surrounding_graph = r#"{
        "id": "g",
        "layoutOptions": {
            "algorithm": "layered",
            "layered.nodePlacement.strategy": "NETWORK_SIMPLEX",
            "spacing.portsSurrounding": "[top=8,left=8,bottom=8,right=8]"
        },
        "children": [{
            "id": "a",
            "width": 30,
            "height": 30,
            "layoutOptions": {
                "layered.nodePlacement.networkSimplex.nodeFlexibility": "PORT_POSITION"
            },
            "ports": [
                { "id": "p", "width": 20, "height": 20 },
                { "id": "q", "width": 20, "height": 30 },
                { "id": "r", "width": 20, "height": 20 }
            ]
        }]
    }"#;

    let out = layout_via_dom(graph_surrounding_graph);
    let ports = out["children"][0]["ports"].as_array().expect("ports");
    assert_close(ports[0]["y"].as_f64().unwrap(), 78.0, "graph surrounding p.y");
    assert_close(ports[1]["y"].as_f64().unwrap(), 38.0, "graph surrounding q.y");
    assert_close(ports[2]["y"].as_f64().unwrap(), 8.0, "graph surrounding r.y");
}

#[test]
fn interactive_crossing_min_with_self_loops_and_network_simplex_matches_java() {
    let node_size_graph = r#"{
        "id": "g",
        "layoutOptions": {
            "algorithm": "layered",
            "layered.crossingMinimization.strategy": "INTERACTIVE",
            "layered.nodePlacement.strategy": "NETWORK_SIMPLEX",
            "layered.nodePlacement.networkSimplex.nodeFlexibility.default": "NODE_SIZE"
        },
        "children": [
            { "id": "a", "x": 90, "y": 90, "width": 40, "height": 10 },
            { "id": "b", "x": 40, "y": 90, "width": 10, "height": 90 }
        ],
        "edges": [
            { "id": "e0", "sources": ["b"], "targets": ["a"] },
            { "id": "e1", "sources": ["a"], "targets": ["a"] }
        ]
    }"#;

    let out = layout_via_dom(node_size_graph);
    assert_close(out["width"].as_f64().unwrap(), 94.0, "node_size graph width");
    assert_close(out["height"].as_f64().unwrap(), 114.0, "node_size graph height");
    assert_close(out["children"][0]["x"].as_f64().unwrap(), 42.0, "node a x");
    assert_close(out["children"][0]["y"].as_f64().unwrap(), 47.0, "node a y");

    let port_position_graph = r#"{
        "id": "g",
        "layoutOptions": {
            "algorithm": "layered",
            "crossingMinimization.strategy": "INTERACTIVE",
            "considerModelOrder.strategy": "NODES_AND_EDGES",
            "nodePlacement.strategy": "NETWORK_SIMPLEX"
        },
        "children": [{
            "id": "a",
            "x": 30,
            "y": 30,
            "width": 30,
            "height": 60,
            "layoutOptions": {
                "layered.nodePlacement.networkSimplex.nodeFlexibility": "PORT_POSITION"
            },
            "ports": [
                { "id": "p", "width": 30, "height": 30 },
                { "id": "q", "width": 30, "height": 30 }
            ]
        }],
        "edges": [{ "id": "e", "sources": ["a"], "targets": ["a"] }]
    }"#;

    let out = layout_via_dom(port_position_graph);
    assert_close(out["width"].as_f64().unwrap(), 84.0, "port_pos graph width");
    assert_close(out["height"].as_f64().unwrap(), 94.0, "port_pos graph height");
    let ports = out["children"][0]["ports"].as_array().expect("ports");
    assert_close(ports[0]["y"].as_f64().unwrap(), 0.0, "port_pos p.y");
    assert_close(ports[1]["y"].as_f64().unwrap(), 40.0, "port_pos q.y");
}
