use std::cell::RefCell;
use std::rc::Rc;

use serde_json::Value;

use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout;
use org_eclipse_elk_core::org::eclipse::elk::core::graph_layout_engine::IGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::recursive_graph_layout_engine::RecursiveGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{BasicProgressMonitor, Maybe};
use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::layout_api::layout_json;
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

fn layout_via_api(input: &str) -> Value {
    initialize_plain_java_layout();
    let out = layout_json(input, "{}").expect("layout_json");
    serde_json::from_str(&out).expect("valid output json")
}

#[test]
fn self_loop_with_only_yo_retains_bend_points_and_margin() {
    let with_yo = r#"{
        "id": "g",
        "layoutOptions": { "algorithm": "layered" },
        "children": [{ "id": "a", "width": 140, "height": 32 }],
        "edges": [{
            "id": "e",
            "sources": ["a"],
            "targets": ["a"],
            "layoutOptions": { "insideSelfLoops.yo": "true" }
        }]
    }"#;
    let without_yo = r#"{
        "id": "g",
        "layoutOptions": { "algorithm": "layered" },
        "children": [{ "id": "a", "width": 140, "height": 32 }],
        "edges": [{
            "id": "e",
            "sources": ["a"],
            "targets": ["a"]
        }]
    }"#;

    let baseline = layout_via_dom(without_yo);

    for (label, out) in [
        ("dom", layout_via_dom(with_yo)),
        ("layout_json", layout_via_api(with_yo)),
    ] {
        assert_close(
            out["width"].as_f64().unwrap(),
            164.0,
            &format!("{label} graph width"),
        );
        assert_close(
            out["height"].as_f64().unwrap(),
            66.0,
            &format!("{label} graph height"),
        );
        assert_close(
            out["children"][0]["x"].as_f64().unwrap(),
            12.0,
            &format!("{label} node a x"),
        );
        assert_close(
            out["children"][0]["y"].as_f64().unwrap(),
            22.0,
            &format!("{label} node a y"),
        );

        let sec = &out["edges"][0]["sections"][0];
        let base_sec = &baseline["edges"][0]["sections"][0];
        assert_close(
            sec["startPoint"]["x"].as_f64().unwrap(),
            base_sec["startPoint"]["x"].as_f64().unwrap(),
            &format!("{label} start x"),
        );
        assert_close(
            sec["startPoint"]["y"].as_f64().unwrap(),
            22.0,
            &format!("{label} start y"),
        );
        assert_close(
            sec["endPoint"]["x"].as_f64().unwrap(),
            base_sec["endPoint"]["x"].as_f64().unwrap(),
            &format!("{label} end x"),
        );
        assert_close(
            sec["endPoint"]["y"].as_f64().unwrap(),
            22.0,
            &format!("{label} end y"),
        );

        let bends = sec["bendPoints"]
            .as_array()
            .expect("self loop must keep orthogonal bendPoints");
        assert_eq!(bends.len(), 2, "{label} bendPoints len");
        assert_close(
            bends[0]["x"].as_f64().unwrap(),
            12.0 + 140.0 / 3.0,
            &format!("{label} bend 0 x"),
        );
        assert_close(
            bends[0]["y"].as_f64().unwrap(),
            12.0,
            &format!("{label} bend 0 y"),
        );
        assert_close(
            bends[1]["x"].as_f64().unwrap(),
            12.0 + 280.0 / 3.0,
            &format!("{label} bend 1 x"),
        );
        assert_close(
            bends[1]["y"].as_f64().unwrap(),
            12.0,
            &format!("{label} bend 1 y"),
        );
    }
}

#[test]
fn self_loop_with_yo_overwrites_preset_sections() {
    let yo_only_preset = r#"{
        "id": "g",
        "layoutOptions": { "algorithm": "layered" },
        "children": [{ "id": "a", "width": 140, "height": 32 }],
        "edges": [{
            "id": "e",
            "sources": ["a"],
            "targets": ["a"],
            "layoutOptions": { "insideSelfLoops.yo": "true" },
            "sections": [{
                "id": "e_s0",
                "startPoint": { "x": 1, "y": 2 },
                "endPoint": { "x": 3, "y": 4 }
            }]
        }]
    }"#;
    let out = layout_via_dom(yo_only_preset);
    let sec = &out["edges"][0]["sections"][0];
    assert_close(sec["startPoint"]["y"].as_f64().unwrap(), 22.0, "yo-only start y");
    assert_close(sec["endPoint"]["y"].as_f64().unwrap(), 22.0, "yo-only end y");
    assert_eq!(
        sec["bendPoints"].as_array().map(|a| a.len()),
        Some(2),
        "yo-only preset section must be replaced with routed bend points"
    );

    let active_preset = r#"{
        "id": "g",
        "layoutOptions": { "algorithm": "layered" },
        "children": [{
            "id": "a",
            "width": 100,
            "height": 100,
            "layoutOptions": { "insideSelfLoops.activate": "true" },
            "ports": [
                { "id": "p1", "width": 5, "height": 5 },
                { "id": "p2", "width": 5, "height": 5 }
            ]
        }],
        "edges": [{
            "id": "e",
            "sources": ["p1"],
            "targets": ["p2"],
            "layoutOptions": { "insideSelfLoops.yo": "true" },
            "sections": [{
                "id": "e_s0",
                "startPoint": { "x": 1, "y": 2 },
                "endPoint": { "x": 3, "y": 4 }
            }]
        }]
    }"#;
    let active_out = layout_via_dom(active_preset);
    let active_sec = &active_out["edges"][0]["sections"][0];
    assert_close(active_sec["startPoint"]["x"].as_f64().unwrap(), 17.0, "active start x");
    assert_close(active_sec["startPoint"]["y"].as_f64().unwrap(), 26.5, "active start y");
    assert_close(active_sec["endPoint"]["x"].as_f64().unwrap(), 21.0, "active end x");
    assert_close(active_sec["endPoint"]["y"].as_f64().unwrap(), 26.5, "active end y");
}

#[test]
fn self_loop_with_only_yo_does_not_mark_target_port_as_inside_connection() {
    let graph = r#"{
        "id": "g",
        "layoutOptions": { "algorithm": "layered" },
        "children": [{
            "id": "a",
            "width": 140,
            "height": 40,
            "layoutOptions": {
                "portConstraints": "FIXED_SIDE",
                "portLabels.placement": "INSIDE NEXT_TO_PORT_IF_POSSIBLE",
                "nodeSize.constraints": "PORTS PORT_LABELS MINIMUM_SIZE"
            },
            "children": [{ "id": "b", "width": 30, "height": 20 }],
            "ports": [
                {
                    "id": "p1",
                    "width": 5,
                    "height": 5,
                    "layoutOptions": { "port.side": "WEST" },
                    "labels": [{ "text": "L1", "width": 20, "height": 10 }]
                },
                {
                    "id": "p2",
                    "width": 5,
                    "height": 5,
                    "layoutOptions": { "port.side": "EAST" },
                    "labels": [{ "text": "L2", "width": 20, "height": 10 }]
                }
            ]
        }],
        "edges": [{
            "id": "e",
            "sources": ["p1"],
            "targets": ["p2"],
            "layoutOptions": { "insideSelfLoops.yo": "true" }
        }]
    }"#;

    let out = layout_via_dom(graph);
    assert_close(out["width"].as_f64().unwrap(), 190.0, "graph width");
    assert_close(out["height"].as_f64().unwrap(), 78.0, "graph height");
    assert_close(out["children"][0]["x"].as_f64().unwrap(), 27.0, "node a x");
    assert_close(out["children"][0]["y"].as_f64().unwrap(), 12.0, "node a y");

    // ELK 0.12.2: p1 (outgoing self-loop with yo) places L1 below at y=6,
    // while p2 (incoming only) keeps L2 next to port at y=-2.5.
    let ports = out["children"][0]["ports"].as_array().expect("ports");
    assert_close(ports[0]["labels"][0]["y"].as_f64().unwrap(), 6.0, "L1 y");
    assert_close(ports[1]["labels"][0]["y"].as_f64().unwrap(), -2.5, "L2 y");

    let bends = out["edges"][0]["sections"][0]["bendPoints"]
        .as_array()
        .expect("bendPoints");
    assert_eq!(bends.len(), 4, "west-to-east external self-loop bendPoints");
}

#[test]
fn edge_coords_root_and_parent_apply_to_yo_self_loops() {
    // 1. yo-only self-loop with edgeCoords=ROOT
    let yo_only_root = r#"{
        "id": "g",
        "layoutOptions": { "algorithm": "layered", "elk.json.edgeCoords": "ROOT" },
        "children": [{
            "id": "c",
            "layoutOptions": { "algorithm": "layered" },
            "children": [{ "id": "a", "width": 140, "height": 32 }],
            "edges": [{
                "id": "e",
                "sources": ["a"],
                "targets": ["a"],
                "layoutOptions": { "insideSelfLoops.yo": "true" }
            }]
        }]
    }"#;
    let out = layout_via_dom(yo_only_root);
    let sec = &out["children"][0]["edges"][0]["sections"][0];
    assert_close(sec["startPoint"]["x"].as_f64().unwrap(), 24.0 + 140.0 / 3.0, "yo-only root start x");
    assert_close(sec["startPoint"]["y"].as_f64().unwrap(), 34.0, "yo-only root start y");
    assert_close(sec["endPoint"]["x"].as_f64().unwrap(), 24.0 + 280.0 / 3.0, "yo-only root end x");
    assert_close(sec["endPoint"]["y"].as_f64().unwrap(), 34.0, "yo-only root end y");
    let bends = sec["bendPoints"].as_array().expect("yo-only root bendPoints");
    assert_eq!(bends.len(), 2);
    assert_close(bends[0]["y"].as_f64().unwrap(), 24.0, "yo-only root bend 0 y");
    assert_close(bends[1]["y"].as_f64().unwrap(), 24.0, "yo-only root bend 1 y");

    // 2. Active inside self-loop (SEPARATE_CHILDREN) with edgeCoords=ROOT
    let active_sep_root = r#"{
        "id": "g",
        "layoutOptions": { "algorithm": "layered", "elk.json.edgeCoords": "ROOT" },
        "children": [{
            "id": "c",
            "layoutOptions": { "algorithm": "layered" },
            "children": [{
                "id": "a",
                "width": 100,
                "height": 100,
                "layoutOptions": { "insideSelfLoops.activate": "true" },
                "ports": [
                    { "id": "p1", "width": 5, "height": 5 },
                    { "id": "p2", "width": 5, "height": 5 }
                ]
            }],
            "edges": [{
                "id": "e",
                "sources": ["p1"],
                "targets": ["p2"],
                "layoutOptions": { "insideSelfLoops.yo": "true" }
            }]
        }]
    }"#;
    let out = layout_via_dom(active_sep_root);
    let sec = &out["children"][0]["edges"][0]["sections"][0];
    assert_close(sec["startPoint"]["x"].as_f64().unwrap(), 29.0, "active sep root start x");
    assert_close(sec["startPoint"]["y"].as_f64().unwrap(), 38.5, "active sep root start y");
    assert_close(sec["endPoint"]["x"].as_f64().unwrap(), 33.0, "active sep root end x");
    assert_close(sec["endPoint"]["y"].as_f64().unwrap(), 38.5, "active sep root end y");

    // 3. Active inside self-loop (SEPARATE_CHILDREN) with edgeCoords=PARENT
    let active_sep_parent = r#"{
        "id": "g",
        "layoutOptions": { "algorithm": "layered", "elk.json.edgeCoords": "PARENT" },
        "children": [{
            "id": "c",
            "layoutOptions": { "algorithm": "layered" },
            "children": [{
                "id": "a",
                "width": 100,
                "height": 100,
                "layoutOptions": { "insideSelfLoops.activate": "true" },
                "ports": [
                    { "id": "p1", "width": 5, "height": 5 },
                    { "id": "p2", "width": 5, "height": 5 }
                ],
                "edges": [{
                    "id": "e",
                    "sources": ["p1"],
                    "targets": ["p2"],
                    "layoutOptions": { "insideSelfLoops.yo": "true" }
                }]
            }]
        }]
    }"#;
    let out = layout_via_dom(active_sep_parent);
    let sec = &out["children"][0]["children"][0]["edges"][0]["sections"][0];
    assert_close(sec["startPoint"]["x"].as_f64().unwrap(), 0.0, "active sep parent start x");
    assert_close(sec["startPoint"]["y"].as_f64().unwrap(), 14.5, "active sep parent start y");
    assert_close(sec["endPoint"]["x"].as_f64().unwrap(), 4.0, "active sep parent end x");
    assert_close(sec["endPoint"]["y"].as_f64().unwrap(), 14.5, "active sep parent end y");

    // 4. Active inside self-loop (INCLUDE_CHILDREN) with edgeCoords=ROOT and PARENT
    let active_inc_root = r#"{
        "id": "g",
        "layoutOptions": {
            "algorithm": "layered",
            "hierarchyHandling": "INCLUDE_CHILDREN",
            "elk.json.edgeCoords": "ROOT"
        },
        "children": [{
            "id": "c",
            "children": [{
                "id": "a",
                "width": 100,
                "height": 100,
                "layoutOptions": { "insideSelfLoops.activate": "true" },
                "ports": [
                    { "id": "p1", "width": 5, "height": 5 },
                    { "id": "p2", "width": 5, "height": 5 }
                ]
            }],
            "edges": [{
                "id": "e",
                "sources": ["p1"],
                "targets": ["p2"],
                "layoutOptions": { "insideSelfLoops.yo": "true" }
            }]
        }]
    }"#;
    let out = layout_via_dom(active_inc_root);
    let sec = &out["children"][0]["edges"][0]["sections"][0];
    assert_close(sec["startPoint"]["x"].as_f64().unwrap(), 24.0, "active inc root start x");
    assert_close(sec["startPoint"]["y"].as_f64().unwrap(), 38.5, "active inc root start y");
    assert_close(sec["endPoint"]["x"].as_f64().unwrap(), 58.0, "active inc root end x");
    assert_close(sec["endPoint"]["y"].as_f64().unwrap(), 38.5, "active inc root end y");

    let active_inc_parent = r#"{
        "id": "g",
        "layoutOptions": {
            "algorithm": "layered",
            "hierarchyHandling": "INCLUDE_CHILDREN",
            "elk.json.edgeCoords": "PARENT"
        },
        "children": [{
            "id": "c",
            "children": [{
                "id": "a",
                "width": 100,
                "height": 100,
                "layoutOptions": { "insideSelfLoops.activate": "true" },
                "ports": [
                    { "id": "p1", "width": 5, "height": 5 },
                    { "id": "p2", "width": 5, "height": 5 }
                ],
                "edges": [{
                    "id": "e",
                    "sources": ["p1"],
                    "targets": ["p2"],
                    "layoutOptions": { "insideSelfLoops.yo": "true" }
                }]
            }]
        }]
    }"#;
    let out = layout_via_dom(active_inc_parent);
    let sec = &out["children"][0]["children"][0]["edges"][0]["sections"][0];
    assert_close(sec["startPoint"]["x"].as_f64().unwrap(), -5.0, "active inc parent start x");
    assert_close(sec["startPoint"]["y"].as_f64().unwrap(), 14.5, "active inc parent start y");
    assert_close(sec["endPoint"]["x"].as_f64().unwrap(), 29.0, "active inc parent end x");
    assert_close(sec["endPoint"]["y"].as_f64().unwrap(), 14.5, "active inc parent end y");
}

#[test]
fn include_children_inside_self_loop_with_label_is_not_duplicated() {
    let graph = r#"{
        "id": "g",
        "layoutOptions": {
            "algorithm": "layered",
            "hierarchyHandling": "INCLUDE_CHILDREN"
        },
        "children": [{
            "id": "c",
            "children": [{
                "id": "a",
                "width": 100,
                "height": 100,
                "layoutOptions": { "insideSelfLoops.activate": "true" },
                "ports": [
                    { "id": "p1", "width": 5, "height": 5 },
                    { "id": "p2", "width": 5, "height": 5 }
                ]
            }],
            "edges": [{
                "id": "e",
                "sources": ["p1"],
                "targets": ["p2"],
                "layoutOptions": { "insideSelfLoops.yo": "true" },
                "labels": [{ "text": "lbl", "width": 30, "height": 12 }]
            }]
        }]
    }"#;

    let out = layout_via_dom(graph);
    let a = &out["children"][0]["children"][0];
    assert_close(a["width"].as_f64().unwrap(), 54.0, "node a width");
    assert_close(a["height"].as_f64().unwrap(), 42.5, "node a height");

    let edge = &out["children"][0]["edges"][0];
    assert!(
        edge.get("junctionPoints").is_none(),
        "single inside self-loop must not be duplicated into a hyperedge with junctionPoints"
    );
    let sec = &edge["sections"][0];
    assert!(
        sec.get("bendPoints").is_none(),
        "straight inside self-loop must not gain spurious bendPoints"
    );
    assert_close(sec["startPoint"]["x"].as_f64().unwrap(), 12.0, "edge start x");
    assert_close(sec["startPoint"]["y"].as_f64().unwrap(), 26.5, "edge start y");
    assert_close(sec["endPoint"]["x"].as_f64().unwrap(), 76.0, "edge end x");
    assert_close(sec["endPoint"]["y"].as_f64().unwrap(), 26.5, "edge end y");
    assert_close(edge["labels"][0]["x"].as_f64().unwrap(), 29.0, "label x");
    assert_close(edge["labels"][0]["y"].as_f64().unwrap(), 29.5, "label y");
}

#[test]
fn yo_only_self_loop_with_parent_edge_coords_and_label() {
    let graph = r#"{
        "id": "g",
        "layoutOptions": {
            "algorithm": "layered",
            "elk.json.edgeCoords": "PARENT"
        },
        "children": [{
            "id": "c",
            "layoutOptions": { "algorithm": "layered" },
            "children": [{
                "id": "a",
                "width": 140,
                "height": 32,
                "edges": [{
                    "id": "e",
                    "sources": ["a"],
                    "targets": ["a"],
                    "layoutOptions": { "elk.insideSelfLoops.yo": "true" },
                    "labels": [{ "text": "lbl", "width": 20, "height": 10 }]
                }]
            }]
        }]
    }"#;

    for (mode, out) in [
        ("dom", layout_via_dom(graph)),
        ("layout_json", layout_via_api(graph)),
    ] {
        let edge = &out["children"][0]["children"][0]["edges"][0];
        let sec = &edge["sections"][0];
        assert_close(
            sec["startPoint"]["x"].as_f64().unwrap(),
            140.0 / 3.0,
            &format!("{mode} start x"),
        );
        assert_close(
            sec["startPoint"]["y"].as_f64().unwrap(),
            0.0,
            &format!("{mode} start y"),
        );
        assert_close(
            sec["endPoint"]["x"].as_f64().unwrap(),
            280.0 / 3.0,
            &format!("{mode} end x"),
        );
        assert_close(
            sec["endPoint"]["y"].as_f64().unwrap(),
            0.0,
            &format!("{mode} end y"),
        );
        let bends = sec["bendPoints"].as_array().expect("bendPoints");
        assert_eq!(bends.len(), 2, "{mode} bendPoints len");
        assert_close(
            bends[0]["y"].as_f64().unwrap(),
            -10.0,
            &format!("{mode} bend 0 y"),
        );
        assert_close(
            bends[1]["y"].as_f64().unwrap(),
            -10.0,
            &format!("{mode} bend 1 y"),
        );
        assert_close(
            edge["labels"][0]["x"].as_f64().unwrap(),
            60.0,
            &format!("{mode} label x"),
        );
        assert_close(
            edge["labels"][0]["y"].as_f64().unwrap(),
            -22.0,
            &format!("{mode} label y"),
        );
    }
}

#[test]
fn active_node_with_mixed_inside_and_outside_self_loops() {
    for (hierarchy, expected_w, expected_a_w, expected_in_start_x, expected_in_end_x, expected_out_start_x) in [
        ("SEPARATE_CHILDREN", 58.0, 4.0, 27.0, 31.0, 36.0),
        ("INCLUDE_CHILDREN", 78.0, 24.0, 22.0, 56.0, 56.0),
    ] {
        let graph = format!(
            r#"{{
                "id": "g",
                "layoutOptions": {{
                    "algorithm": "layered",
                    "hierarchyHandling": "{hierarchy}"
                }},
                "children": [{{
                    "id": "a",
                    "width": 100,
                    "height": 100,
                    "layoutOptions": {{
                        "insideSelfLoops.activate": "true",
                        "portConstraints": "FIXED_SIDE"
                    }},
                    "ports": [
                        {{ "id": "p1", "width": 5, "height": 5, "layoutOptions": {{ "port.side": "WEST" }} }},
                        {{ "id": "p2", "width": 5, "height": 5, "layoutOptions": {{ "port.side": "EAST" }} }}
                    ]
                }}],
                "edges": [
                    {{ "id": "e_in", "sources": ["p1"], "targets": ["p2"], "layoutOptions": {{ "insideSelfLoops.yo": "true" }} }},
                    {{ "id": "e_out", "sources": ["p2"], "targets": ["p1"] }}
                ]
            }}"#
        );

        let out = layout_via_dom(&graph);
        assert_close(
            out["width"].as_f64().unwrap(),
            expected_w,
            &format!("{hierarchy} graph width"),
        );
        assert_close(
            out["height"].as_f64().unwrap(),
            63.0,
            &format!("{hierarchy} graph height"),
        );
        assert_close(
            out["children"][0]["width"].as_f64().unwrap(),
            expected_a_w,
            &format!("{hierarchy} node a width"),
        );

        let e_in = &out["edges"][0]["sections"][0];
        assert!(
            e_in.get("bendPoints").is_none(),
            "{hierarchy} inside self-loop should stay straight"
        );
        assert_close(
            e_in["startPoint"]["x"].as_f64().unwrap(),
            expected_in_start_x,
            &format!("{hierarchy} e_in start x"),
        );
        assert_close(
            e_in["endPoint"]["x"].as_f64().unwrap(),
            expected_in_end_x,
            &format!("{hierarchy} e_in end x"),
        );

        let e_out = &out["edges"][1]["sections"][0];
        let bends = e_out["bendPoints"]
            .as_array()
            .expect("outside self-loop must have bendPoints");
        assert_eq!(bends.len(), 4, "{hierarchy} e_out bendPoints len");
        assert_close(
            e_out["startPoint"]["x"].as_f64().unwrap(),
            expected_out_start_x,
            &format!("{hierarchy} e_out start x"),
        );
        assert_close(
            e_out["endPoint"]["x"].as_f64().unwrap(),
            22.0,
            &format!("{hierarchy} e_out end x"),
        );
    }
}
