//! Regression tests for two ELK Java `0.12.2` parity differences of the layered algorithm.
//! All expected coordinates were produced by ELK Java `0.12.2` (identical in
//! `elkjs 0.12.2`) for the same input graphs.
//!
//! 1. An edge that connects a port with the same port. The layout used to block in
//!    `ComponentsProcessor::split`, which every layout without `INCLUDE_CHILDREN` runs.
//! 2. Flat import (`SEPARATE_CHILDREN`, also the default): an edge to a node that is
//!    excluded from layout raises an `UnsupportedGraphException`. Only the hierarchical
//!    import skips such an edge.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use serde_json::Value;

use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout;
use org_eclipse_elk_core::org::eclipse::elk::core::graph_layout_engine::IGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::recursive_graph_layout_engine::RecursiveGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{BasicProgressMonitor, Maybe};
use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::layout_api::layout_json;
use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::ElkGraphJson;

use super::common::parse_lenient_json;

const EPSILON: f64 = 1e-6;

/// A layout of these small graphs takes milliseconds.
const LAYOUT_TIMEOUT: Duration = Duration::from_secs(30);

fn assert_close(actual: f64, expected: f64, label: &str) {
    assert!(
        (actual - expected).abs() <= EPSILON,
        "{label}: expected {expected}, got {actual}"
    );
}

/// Runs `job` on its own thread, so that a layout that blocks fails the test instead of
/// stopping the whole test run.
fn run_with_timeout<T: Send + 'static>(label: &str, job: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(job());
    });
    match receiver.recv_timeout(LAYOUT_TIMEOUT) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout) => {
            panic!("{label}: the layout did not finish within {LAYOUT_TIMEOUT:?}")
        }
        Err(RecvTimeoutError::Disconnected) => panic!("{label}: the layout panicked"),
    }
}

fn layout_via_dom(input: &str) -> Value {
    let input = input.to_owned();
    run_with_timeout("dom", move || {
        initialize_plain_java_layout();
        let shared = Rc::new(RefCell::new(parse_lenient_json(&input)));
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
    })
}

fn try_layout_via_api(input: &str) -> Result<Value, String> {
    let input = input.to_owned();
    run_with_timeout("layout_json", move || {
        initialize_plain_java_layout();
        layout_json(&input, "{}").map(|out| serde_json::from_str(&out).expect("valid output json"))
    })
}

/// Lays the graph out through the DOM importer and through the public `layout_json` API.
fn layouts(input: &str) -> [(&'static str, Value); 2] {
    [
        ("dom", layout_via_dom(input)),
        (
            "layout_json",
            try_layout_via_api(input).expect("layout_json"),
        ),
    ]
}

fn find<'a>(parent: &'a Value, list: &str, id: &str) -> &'a Value {
    parent[list]
        .as_array()
        .unwrap_or_else(|| panic!("missing {list}"))
        .iter()
        .find(|element| element["id"] == id)
        .unwrap_or_else(|| panic!("missing {id} in {list}"))
}

fn assert_position(element: &Value, expected: (f64, f64), label: &str) {
    assert_close(
        element["x"].as_f64().unwrap(),
        expected.0,
        &format!("{label} x"),
    );
    assert_close(
        element["y"].as_f64().unwrap(),
        expected.1,
        &format!("{label} y"),
    );
}

fn assert_node(parent: &Value, id: &str, expected: (f64, f64), label: &str) {
    assert_position(
        find(parent, "children", id),
        expected,
        &format!("{label} {id}"),
    );
}

fn assert_port(parent: &Value, node: &str, id: &str, expected: (f64, f64), label: &str) {
    let port = find(find(parent, "children", node), "ports", id);
    assert_position(port, expected, &format!("{label} {id}"));
}

fn assert_size(graph: &Value, expected: (f64, f64), label: &str) {
    assert_close(
        graph["width"].as_f64().unwrap(),
        expected.0,
        &format!("{label} width"),
    );
    assert_close(
        graph["height"].as_f64().unwrap(),
        expected.1,
        &format!("{label} height"),
    );
}

/// Asserts that the edge has exactly one section with the given start, bend and end points.
fn assert_route(parent: &Value, id: &str, expected: &[(f64, f64)], label: &str) {
    let edge = find(parent, "edges", id);
    let sections = edge["sections"]
        .as_array()
        .unwrap_or_else(|| panic!("{label} {id}: missing sections"));
    assert_eq!(sections.len(), 1, "{label} {id}: section count");
    let section = &sections[0];

    let mut points = vec![&section["startPoint"]];
    if let Some(bend_points) = section["bendPoints"].as_array() {
        points.extend(bend_points.iter());
    }
    points.push(&section["endPoint"]);

    assert_eq!(points.len(), expected.len(), "{label} {id}: point count");
    for (index, (point, (x, y))) in points.iter().zip(expected).enumerate() {
        assert_position(point, (*x, *y), &format!("{label} {id} point {index}"));
    }
}

fn assert_unrouted(parent: &Value, id: &str, container: &str, label: &str) {
    let edge = find(parent, "edges", id);
    assert!(
        edge.get("sections").is_none(),
        "{label} {id}: expected no sections, got {}",
        edge["sections"]
    );
    assert_eq!(edge["container"], container, "{label} {id}: container");
}

fn assert_unsupported_graph(input: &str, edge_id: &str) {
    let error = try_layout_via_api(input).expect_err("expected UnsupportedGraphException");
    assert!(
        error.contains("org.eclipse.elk.core.UnsupportedGraphException"),
        "{error}"
    );
    assert!(
        error.contains(&format!("edge ElkEdge \"{edge_id}\" ")),
        "{error}"
    );
}

// ---------------------------------------------------------------------------------------
// 1. An edge that connects a port with the same port
// ---------------------------------------------------------------------------------------

/// Route of a self loop that leaves its port at `start`, turns at `turn` and comes back.
fn loop_route(start: (f64, f64), turn: (f64, f64)) -> [(f64, f64); 4] {
    [start, turn, turn, start]
}

#[test]
fn port_self_loop_beside_an_unconnected_node() {
    // Splitting the graph into its connected components blocked on the lock of `p3`.
    let graph = r#"{
        "id": "root",
        "layoutOptions": { "elk.algorithm": "layered" },
        "children": [
            { "id": "c", "width": 60, "height": 40,
              "ports": [{ "id": "p3", "width": 5, "height": 5 }] },
            { "id": "d", "width": 60, "height": 40 }
        ],
        "edges": [{ "id": "l2", "sources": ["p3"], "targets": ["p3"] }]
    }"#;

    for (label, out) in layouts(graph) {
        assert_size(&out, (84.0, 139.0), label);
        assert_node(&out, "c", (12.0, 87.0), label);
        assert_node(&out, "d", (12.0, 12.0), label);
        assert_port(&out, "c", "p3", (27.5, -5.0), label);
        assert_route(&out, "l2", &loop_route((42.0, 82.0), (42.0, 72.0)), label);
    }
}

#[test]
fn port_self_loop_on_a_single_node() {
    let graph = r#"{
        "id": "root",
        "layoutOptions": { "elk.algorithm": "layered" },
        "children": [
            { "id": "c", "width": 60, "height": 40,
              "ports": [{ "id": "p3", "width": 5, "height": 5 }] }
        ],
        "edges": [{ "id": "l2", "sources": ["p3"], "targets": ["p3"] }]
    }"#;

    for (label, out) in layouts(graph) {
        assert_size(&out, (84.0, 79.0), label);
        assert_node(&out, "c", (12.0, 27.0), label);
        assert_port(&out, "c", "p3", (27.5, -5.0), label);
        assert_route(&out, "l2", &loop_route((42.0, 22.0), (42.0, 12.0)), label);
    }
}

#[test]
fn port_self_loop_on_a_connected_node() {
    for (direction, size, c, d, port, self_loop, edge) in [
        (
            "RIGHT",
            (164.0, 79.0),
            (12.0, 27.0),
            (92.0, 27.0),
            (27.5, -5.0),
            loop_route((42.0, 22.0), (42.0, 12.0)),
            [(72.0, 47.0), (92.0, 47.0)],
        ),
        (
            "DOWN",
            (99.0, 124.0),
            (27.0, 12.0),
            (27.0, 72.0),
            (-5.0, 17.5),
            loop_route((22.0, 32.0), (12.0, 32.0)),
            [(57.0, 52.0), (57.0, 72.0)],
        ),
    ] {
        let graph = format!(
            r#"{{
                "id": "root",
                "layoutOptions": {{ "elk.algorithm": "layered", "elk.direction": "{direction}" }},
                "children": [
                    {{ "id": "c", "width": 60, "height": 40,
                       "ports": [{{ "id": "p3", "width": 5, "height": 5 }}] }},
                    {{ "id": "d", "width": 60, "height": 40 }}
                ],
                "edges": [
                    {{ "id": "l2", "sources": ["p3"], "targets": ["p3"] }},
                    {{ "id": "cd", "sources": ["c"], "targets": ["d"] }}
                ]
            }}"#
        );

        for (path, out) in layouts(&graph) {
            let label = format!("{direction} {path}");
            assert_size(&out, size, &label);
            assert_node(&out, "c", c, &label);
            assert_node(&out, "d", d, &label);
            assert_port(&out, "c", "p3", port, &label);
            assert_route(&out, "l2", &self_loop, &label);
            assert_route(&out, "cd", &edge, &label);
        }
    }
}

#[test]
fn two_self_loops_on_one_port() {
    let graph = r#"{
        "id": "root",
        "layoutOptions": { "elk.algorithm": "layered" },
        "children": [
            { "id": "c", "width": 60, "height": 40,
              "ports": [{ "id": "p3", "width": 5, "height": 5 }] },
            { "id": "d", "width": 60, "height": 40 }
        ],
        "edges": [
            { "id": "l2", "sources": ["p3"], "targets": ["p3"] },
            { "id": "l3", "sources": ["p3"], "targets": ["p3"] }
        ]
    }"#;

    for (label, out) in layouts(graph) {
        assert_size(&out, (84.0, 139.0), label);
        assert_node(&out, "c", (12.0, 87.0), label);
        assert_node(&out, "d", (12.0, 12.0), label);
        assert_route(&out, "l2", &loop_route((42.0, 82.0), (42.0, 72.0)), label);
        assert_route(&out, "l3", &loop_route((42.0, 82.0), (42.0, 72.0)), label);
    }
}

#[test]
fn port_self_loop_shares_its_port_with_a_regular_edge() {
    let graph = r#"{
        "id": "root",
        "layoutOptions": { "elk.algorithm": "layered" },
        "children": [
            { "id": "c", "width": 60, "height": 40,
              "ports": [{ "id": "p3", "width": 5, "height": 5 }] },
            { "id": "d", "width": 60, "height": 40 }
        ],
        "edges": [
            { "id": "l2", "sources": ["p3"], "targets": ["p3"] },
            { "id": "pd", "sources": ["p3"], "targets": ["d"] }
        ]
    }"#;

    for (label, out) in layouts(graph) {
        assert_size(&out, (179.0, 64.0), label);
        assert_node(&out, "c", (12.0, 12.0), label);
        assert_node(&out, "d", (107.0, 12.0), label);
        assert_port(&out, "c", "p3", (60.0, 17.5), label);
        assert_route(&out, "l2", &loop_route((77.0, 32.0), (87.0, 32.0)), label);
        assert_route(&out, "pd", &[(77.0, 32.0), (107.0, 32.0)], label);
    }
}

#[test]
fn port_self_loops_in_several_components() {
    let graph = r#"{
        "id": "root",
        "layoutOptions": { "elk.algorithm": "layered" },
        "children": [
            { "id": "c", "width": 60, "height": 40,
              "ports": [{ "id": "p3", "width": 5, "height": 5 }] },
            { "id": "d", "width": 60, "height": 40 },
            { "id": "e", "width": 60, "height": 40,
              "ports": [{ "id": "q", "width": 5, "height": 5 }] },
            { "id": "f", "width": 60, "height": 40 }
        ],
        "edges": [
            { "id": "l2", "sources": ["p3"], "targets": ["p3"] },
            { "id": "lq", "sources": ["q"], "targets": ["q"] },
            { "id": "df", "sources": ["d"], "targets": ["f"] }
        ]
    }"#;

    for (label, out) in layouts(graph) {
        assert_size(&out, (164.0, 139.0), label);
        assert_node(&out, "c", (12.0, 27.0), label);
        assert_node(&out, "d", (12.0, 87.0), label);
        assert_node(&out, "e", (92.0, 27.0), label);
        assert_node(&out, "f", (92.0, 87.0), label);
        assert_port(&out, "c", "p3", (27.5, -5.0), label);
        assert_port(&out, "e", "q", (27.5, -5.0), label);
        assert_route(&out, "l2", &loop_route((42.0, 22.0), (42.0, 12.0)), label);
        assert_route(&out, "lq", &loop_route((122.0, 22.0), (122.0, 12.0)), label);
        assert_route(&out, "df", &[(72.0, 107.0), (92.0, 107.0)], label);
    }
}

#[test]
fn port_self_loop_in_a_nested_graph() {
    let graph = r#"{
        "id": "root",
        "layoutOptions": {
            "elk.algorithm": "layered",
            "elk.hierarchyHandling": "INCLUDE_CHILDREN"
        },
        "children": [
            {
                "id": "outer",
                "children": [
                    { "id": "c", "width": 60, "height": 40,
                      "ports": [{ "id": "p3", "width": 5, "height": 5 }] },
                    { "id": "d", "width": 60, "height": 40 }
                ],
                "edges": [{ "id": "l2", "sources": ["p3"], "targets": ["p3"] }]
            },
            { "id": "e", "width": 60, "height": 40 }
        ],
        "edges": [{ "id": "oe", "sources": ["outer"], "targets": ["e"] }]
    }"#;

    for (label, out) in layouts(graph) {
        let outer = find(&out, "children", "outer");
        assert_size(&out, (188.0, 163.0), label);
        assert_node(&out, "outer", (12.0, 12.0), label);
        assert_size(outer, (84.0, 139.0), &format!("{label} outer"));
        assert_node(outer, "c", (12.0, 27.0), label);
        assert_node(outer, "d", (12.0, 87.0), label);
        assert_node(&out, "e", (116.0, 61.5), label);
        assert_route(outer, "l2", &loop_route((42.0, 22.0), (42.0, 12.0)), label);
        assert_route(&out, "oe", &[(96.0, 81.5), (116.0, 81.5)], label);
    }
}

#[test]
fn inside_self_loop_from_a_port_to_itself_is_rejected() {
    // ELK Java fails for this graph with a ConcurrentModificationException in
    // LayerConstraintPreprocessor, elkjs with a TypeError. The layout must end with an
    // error as well, it used to block.
    for hierarchy_handling in ["SEPARATE_CHILDREN", "INCLUDE_CHILDREN"] {
        let graph = format!(
            r#"{{
                "id": "root",
                "layoutOptions": {{
                    "elk.algorithm": "layered",
                    "elk.hierarchyHandling": "{hierarchy_handling}"
                }},
                "children": [
                    {{
                        "id": "outer",
                        "layoutOptions": {{ "elk.insideSelfLoops.activate": true }},
                        "ports": [{{ "id": "op", "width": 5, "height": 5 }}],
                        "children": [{{ "id": "x", "width": 60, "height": 40 }}]
                    }},
                    {{ "id": "e", "width": 60, "height": 40 }}
                ],
                "edges": [{{
                    "id": "lo", "sources": ["op"], "targets": ["op"],
                    "layoutOptions": {{ "elk.insideSelfLoops.yo": true }}
                }}]
            }}"#
        );

        let error = try_layout_via_api(&graph).expect_err("expected an error");
        assert!(
            error.contains("org.eclipse.elk.core.UnsupportedGraphException"),
            "{hierarchy_handling}: {error}"
        );
        assert!(
            error.contains("inside self loop"),
            "{hierarchy_handling}: {error}"
        );
    }
}

// ---------------------------------------------------------------------------------------
// 2. Edges to a node that is excluded from layout
// ---------------------------------------------------------------------------------------

/// `a -> b` and one more edge between `a` and `c`, where `c` is excluded from layout.
fn no_layout_graph(layout_options: &str, c_extra: &str, edge: &str) -> String {
    format!(
        r#"{{
            "id": "root",
            "layoutOptions": {{ "elk.algorithm": "layered" {layout_options} }},
            "children": [
                {{ "id": "a", "width": 60, "height": 40 }},
                {{ "id": "b", "width": 60, "height": 40 }},
                {{ "id": "c", "width": 60, "height": 40,
                   "layoutOptions": {{ "elk.noLayout": true }} {c_extra} }}
            ],
            "edges": [
                {{ "id": "ab", "sources": ["a"], "targets": ["b"] }},
                {edge}
            ]
        }}"#
    )
}

#[test]
fn flat_import_rejects_an_edge_to_a_node_without_layout() {
    // (ports of `c`, edge id, source, target)
    let cases = [
        ("", "ac", "a", "c"),
        ("", "ca", "c", "a"),
        ("", "cc", "c", "c"),
        (
            r#", "ports": [{ "id": "p", "width": 5, "height": 5 }]"#,
            "ap",
            "a",
            "p",
        ),
    ];

    for (c_extra, edge_id, source, target) in cases {
        let edge =
            format!(r#"{{ "id": "{edge_id}", "sources": ["{source}"], "targets": ["{target}"] }}"#);
        // SEPARATE_CHILDREN is also what a graph without the option resolves to.
        for options in ["", r#", "elk.hierarchyHandling": "SEPARATE_CHILDREN""#] {
            assert_unsupported_graph(&no_layout_graph(options, c_extra, &edge), edge_id);
        }
    }
}

#[test]
fn flat_import_of_a_nested_graph_rejects_an_edge_to_a_node_without_layout() {
    let graph = r#"{
        "id": "root",
        "layoutOptions": { "elk.algorithm": "layered" },
        "children": [
            {
                "id": "outer",
                "layoutOptions": { "elk.algorithm": "layered" },
                "children": [
                    { "id": "x", "width": 60, "height": 40 },
                    { "id": "y", "width": 60, "height": 40,
                      "layoutOptions": { "elk.noLayout": true } }
                ],
                "edges": [{ "id": "xy", "sources": ["x"], "targets": ["y"] }]
            },
            { "id": "e", "width": 60, "height": 40 }
        ],
        "edges": [{ "id": "oe", "sources": ["outer"], "targets": ["e"] }]
    }"#;

    assert_unsupported_graph(graph, "xy");
}

#[test]
fn edge_without_layout_to_a_node_without_layout_is_skipped() {
    let graph = no_layout_graph(
        "",
        "",
        r#"{ "id": "ac", "sources": ["a"], "targets": ["c"],
             "layoutOptions": { "elk.noLayout": true } }"#,
    );

    for (label, out) in layouts(&graph) {
        assert_size(&out, (164.0, 64.0), label);
        assert_node(&out, "a", (12.0, 12.0), label);
        assert_node(&out, "b", (92.0, 12.0), label);
        // The node without layout keeps its position.
        assert_node(&out, "c", (0.0, 0.0), label);
        assert_route(&out, "ab", &[(72.0, 32.0), (92.0, 32.0)], label);
        assert_unrouted(&out, "ac", "root", label);
    }
}

#[test]
fn flat_import_skips_an_edge_from_a_node_without_layout_to_another_hierarchy_level() {
    // The edge leaves the hierarchy level, so the flat import does not look at it at all.
    let graph = r#"{
        "id": "root",
        "layoutOptions": { "elk.algorithm": "layered" },
        "children": [
            { "id": "outer", "children": [{ "id": "x", "width": 60, "height": 40 }] },
            { "id": "c", "width": 60, "height": 40,
              "layoutOptions": { "elk.noLayout": true } }
        ],
        "edges": [{ "id": "cx", "sources": ["c"], "targets": ["x"] }]
    }"#;

    for (label, out) in layouts(graph) {
        assert_size(&out, (108.0, 88.0), label);
        assert_node(&out, "outer", (12.0, 12.0), label);
        assert_size(find(&out, "children", "outer"), (84.0, 64.0), label);
        assert_node(&out, "c", (0.0, 0.0), label);
        assert_unrouted(&out, "cx", "root", label);
    }
}

#[test]
fn hierarchical_import_skips_an_edge_to_a_node_without_layout() {
    let graph = no_layout_graph(
        r#", "elk.hierarchyHandling": "INCLUDE_CHILDREN""#,
        "",
        r#"{ "id": "ac", "sources": ["a"], "targets": ["c"] }"#,
    );

    for (label, out) in layouts(&graph) {
        assert_size(&out, (164.0, 64.0), label);
        assert_node(&out, "a", (12.0, 12.0), label);
        assert_node(&out, "b", (92.0, 12.0), label);
        assert_node(&out, "c", (0.0, 0.0), label);
        assert_route(&out, "ab", &[(72.0, 32.0), (92.0, 32.0)], label);
        assert_unrouted(&out, "ac", "root", label);
    }

    let nested = r#"{
        "id": "root",
        "layoutOptions": {
            "elk.algorithm": "layered",
            "elk.hierarchyHandling": "INCLUDE_CHILDREN"
        },
        "children": [
            {
                "id": "outer",
                "children": [
                    { "id": "x", "width": 60, "height": 40 },
                    { "id": "y", "width": 60, "height": 40,
                      "layoutOptions": { "elk.noLayout": true } }
                ],
                "edges": [{ "id": "xy", "sources": ["x"], "targets": ["y"] }]
            },
            { "id": "e", "width": 60, "height": 40 }
        ],
        "edges": [{ "id": "oe", "sources": ["outer"], "targets": ["e"] }]
    }"#;

    for (label, out) in layouts(nested) {
        let outer = find(&out, "children", "outer");
        assert_size(&out, (188.0, 88.0), label);
        assert_node(&out, "outer", (12.0, 12.0), label);
        assert_size(outer, (84.0, 64.0), &format!("{label} outer"));
        assert_node(outer, "x", (12.0, 12.0), label);
        assert_node(outer, "y", (0.0, 0.0), label);
        assert_node(&out, "e", (116.0, 24.0), label);
        assert_route(&out, "oe", &[(96.0, 44.0), (116.0, 44.0)], label);
        assert_unrouted(outer, "xy", "outer", label);
    }
}
