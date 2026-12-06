//! Regression tests for three ELK Java `0.12.2` parity differences in hierarchical layered
//! layout. All expected coordinates were produced by ELK Java `0.12.2` (identical in
//! `elkjs 0.12.2`) for the same input graphs.
//!
//! 1. `INCLUDE_CHILDREN`: a compound node port that has no connection inside the compound
//!    is placed beside the port of an edge that crosses the compound border.
//! 2. `SEPARATE_CHILDREN`: an edge that leaves its hierarchy level stays unrouted, the
//!    rest of the graph is laid out.
//! 3. `spacing.baseValue` scales the layered spacing options.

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

/// Lays the graph out through the DOM importer and through the public `layout_json` API.
fn layouts(input: &str) -> [(&'static str, Value); 2] {
    [
        ("dom", layout_via_dom(input)),
        ("layout_json", layout_via_api(input)),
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

fn assert_node(parent: &Value, id: &str, expected: (f64, f64, f64, f64), label: &str) {
    let node = find(parent, "children", id);
    let (x, y, width, height) = expected;
    assert_close(node["x"].as_f64().unwrap(), x, &format!("{label} {id} x"));
    assert_close(node["y"].as_f64().unwrap(), y, &format!("{label} {id} y"));
    assert_close(
        node["width"].as_f64().unwrap(),
        width,
        &format!("{label} {id} width"),
    );
    assert_close(
        node["height"].as_f64().unwrap(),
        height,
        &format!("{label} {id} height"),
    );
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
        assert_close(
            point["x"].as_f64().unwrap(),
            *x,
            &format!("{label} {id} point {index} x"),
        );
        assert_close(
            point["y"].as_f64().unwrap(),
            *y,
            &format!("{label} {id} point {index} y"),
        );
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

/// `outer` contains `da`. `outer -> a` ends on the compound itself, `da -> a` crosses its
/// border when `crossing` is set.
fn compound_graph(layout_options: &str, crossing: bool) -> String {
    let crossing_edge = if crossing {
        r#", { "id": "da-a", "sources": ["da"], "targets": ["a"] }"#
    } else {
        ""
    };
    format!(
        r#"{{
            "id": "root",
            "layoutOptions": {{ "elk.algorithm": "elk.layered" {layout_options} }},
            "children": [
                {{ "id": "outer", "children": [{{ "id": "da", "width": 152, "height": 44 }}] }},
                {{ "id": "a", "width": 152, "height": 44 }}
            ],
            "edges": [
                {{ "id": "outer-a", "sources": ["outer"], "targets": ["a"] }}
                {crossing_edge}
            ]
        }}"#
    )
}

// ---------------------------------------------------------------------------------------
// 1. INCLUDE_CHILDREN: port of an edge on the compound beside a border crossing
// ---------------------------------------------------------------------------------------

#[test]
fn compound_port_sits_beside_border_crossing_port() {
    // The graph of the reported case: elkjs 0.12.2 puts `outer` at x 15.33, `outer-a`
    // leaves the bottom border at x 113.33 and `da-a` leaves `da` at x 103.33.
    let graph = compound_graph(
        r#", "elk.hierarchyHandling": "INCLUDE_CHILDREN", "elk.direction": "DOWN",
           "spacing.baseValue": 40"#,
        true,
    );

    for (label, out) in layouts(&graph) {
        assert_size(&out, (203.33333333333334, 181.0), label);
        assert_node(
            &out,
            "outer",
            (15.333333333333343, 12.0, 176.0, 68.0),
            label,
        );
        assert_node(
            find(&out, "children", "outer"),
            "da",
            (12.0, 12.0, 152.0, 44.0),
            label,
        );
        assert_node(&out, "a", (12.0, 125.0, 152.0, 44.0), label);
        assert_route(
            &out,
            "outer-a",
            &[(113.33333333333334, 80.0), (113.33333333333334, 125.0)],
            label,
        );
        assert_route(
            &out,
            "da-a",
            &[
                (103.33333333333334, 68.0),
                (103.33333333333334, 105.0),
                (62.66666666666667, 105.0),
                (62.66666666666667, 125.0),
            ],
            label,
        );
    }
}

/// Expected layout of the compound graph with a border crossing for one layout direction.
struct DirectionCase {
    direction: &'static str,
    /// `(x, y, width, height)` of `outer`.
    outer: (f64, f64, f64, f64),
    /// `(x, y, width, height)` of `a`.
    a: (f64, f64, f64, f64),
    /// Route of `outer -> a`.
    own_route: &'static [(f64, f64)],
    /// Route of `da -> a`.
    crossing_route: &'static [(f64, f64)],
}

#[test]
fn compound_port_sits_beside_border_crossing_port_in_every_direction() {
    let cases = [
        DirectionCase {
            direction: "DOWN",
            outer: (15.333333333333329, 12.0, 176.0, 68.0),
            a: (12.0, 105.0, 152.0, 44.0),
            own_route: &[(113.33333333333333, 80.0), (113.33333333333333, 105.0)],
            crossing_route: &[
                (103.33333333333333, 68.0),
                (103.33333333333333, 95.0),
                (62.666666666666664, 95.0),
                (62.666666666666664, 105.0),
            ],
        },
        DirectionCase {
            direction: "UP",
            outer: (15.333333333333329, 81.0, 176.0, 68.0),
            a: (12.0, 12.0, 152.0, 44.0),
            own_route: &[(113.33333333333333, 81.0), (113.33333333333333, 56.0)],
            crossing_route: &[
                (103.33333333333333, 93.0),
                (103.33333333333333, 66.0),
                (62.666666666666664, 66.0),
                (62.666666666666664, 56.0),
            ],
        },
        DirectionCase {
            direction: "RIGHT",
            outer: (12.0, 12.0, 176.0, 68.0),
            a: (213.0, 31.333333333333332, 152.0, 44.0),
            own_route: &[
                (188.0, 56.0),
                (203.0, 56.0),
                (203.0, 60.66666666666667),
                (213.0, 60.66666666666667),
            ],
            crossing_route: &[(176.0, 46.0), (213.0, 46.0)],
        },
        DirectionCase {
            direction: "LEFT",
            outer: (189.0, 12.0, 176.0, 68.0),
            a: (12.0, 31.333333333333332, 152.0, 44.0),
            own_route: &[
                (189.0, 56.0),
                (174.0, 56.0),
                (174.0, 60.66666666666667),
                (164.0, 60.66666666666667),
            ],
            crossing_route: &[(201.0, 46.0), (164.0, 46.0)],
        },
    ];

    for case in cases {
        let direction = case.direction;
        let graph = compound_graph(
            &format!(
                r#", "elk.hierarchyHandling": "INCLUDE_CHILDREN", "elk.direction": "{direction}""#
            ),
            true,
        );
        for (path, out) in layouts(&graph) {
            let label = format!("{direction} {path}");
            assert_node(&out, "outer", case.outer, &label);
            assert_node(&out, "a", case.a, &label);
            assert_route(&out, "outer-a", case.own_route, &label);
            assert_route(&out, "da-a", case.crossing_route, &label);
        }
    }
}

#[test]
fn compound_port_stays_centered_without_border_crossing() {
    let graph = compound_graph(
        r#", "elk.hierarchyHandling": "INCLUDE_CHILDREN", "elk.direction": "DOWN""#,
        false,
    );

    for (label, out) in layouts(&graph) {
        assert_size(&out, (200.0, 156.0), label);
        assert_node(&out, "outer", (12.0, 12.0, 176.0, 68.0), label);
        assert_node(&out, "a", (24.0, 100.0, 152.0, 44.0), label);
        // The middle of the bottom border of `outer`.
        assert_route(&out, "outer-a", &[(100.0, 80.0), (100.0, 100.0)], label);
    }
}

// ---------------------------------------------------------------------------------------
// 2. SEPARATE_CHILDREN: edges that leave their hierarchy level stay unrouted
// ---------------------------------------------------------------------------------------

#[test]
fn separate_children_leaves_hierarchy_crossing_edge_unrouted() {
    // SEPARATE_CHILDREN is also what a graph without the option resolves to.
    for options in [
        r#", "elk.hierarchyHandling": "SEPARATE_CHILDREN", "elk.direction": "DOWN""#,
        r#", "elk.direction": "DOWN""#,
    ] {
        let graph = compound_graph(options, true);
        for (path, out) in layouts(&graph) {
            let label = format!("{path} [{options}]");
            assert_size(&out, (200.0, 156.0), &label);
            assert_node(&out, "outer", (12.0, 12.0, 176.0, 68.0), &label);
            assert_node(
                find(&out, "children", "outer"),
                "da",
                (12.0, 12.0, 152.0, 44.0),
                &label,
            );
            assert_node(&out, "a", (24.0, 100.0, 152.0, 44.0), &label);
            assert_route(&out, "outer-a", &[(100.0, 80.0), (100.0, 100.0)], &label);
            assert_unrouted(&out, "da-a", "root", &label);
        }
    }
}

#[test]
fn separate_children_leaves_edge_into_nested_node_unrouted() {
    let graph = r#"{
        "id": "root",
        "layoutOptions": {
            "elk.algorithm": "elk.layered",
            "elk.direction": "DOWN",
            "elk.hierarchyHandling": "SEPARATE_CHILDREN"
        },
        "children": [
            { "id": "outer", "children": [{ "id": "da", "width": 152, "height": 44 }] },
            { "id": "a", "width": 152, "height": 44 }
        ],
        "edges": [
            { "id": "outer-a", "sources": ["outer"], "targets": ["a"] },
            { "id": "a-da", "sources": ["a"], "targets": ["da"] }
        ]
    }"#;

    for (label, out) in layouts(graph) {
        assert_size(&out, (200.0, 156.0), label);
        assert_node(&out, "outer", (12.0, 12.0, 176.0, 68.0), label);
        assert_node(&out, "a", (24.0, 100.0, 152.0, 44.0), label);
        assert_route(&out, "outer-a", &[(100.0, 80.0), (100.0, 100.0)], label);
        assert_unrouted(&out, "a-da", "root", label);
    }
}

#[test]
fn separate_children_still_rejects_edge_from_child_to_its_own_parent() {
    // elkjs#8: this edge connects a child with the graph itself, so ELK Java tries to
    // transform it and raises an UnsupportedGraphException instead of skipping it.
    let graph = r#"{
        "id": "root",
        "layoutOptions": {
            "elk.algorithm": "elk.layered",
            "elk.hierarchyHandling": "SEPARATE_CHILDREN"
        },
        "children": [
            {
                "id": "A",
                "children": [{ "id": "a1" }, { "id": "a2" }],
                "edges": [{ "id": "a1:0", "sources": ["a1"], "targets": ["A"] }]
            },
            { "id": "r0" }
        ]
    }"#;

    initialize_plain_java_layout();
    let error = layout_json(graph, "{}").expect_err("expected UnsupportedGraphException");
    assert!(
        error.contains("org.eclipse.elk.core.UnsupportedGraphException"),
        "{error}"
    );
    assert!(error.contains("a1:0"), "{error}");
}

// ---------------------------------------------------------------------------------------
// 3. spacing.baseValue
// ---------------------------------------------------------------------------------------

/// `n1` in the first layer, `n2` and `n3` in the second one.
fn fan_out_graph(layout_options: &str) -> String {
    format!(
        r#"{{
            "id": "root",
            "layoutOptions": {{
                "elk.algorithm": "elk.layered", "elk.direction": "DOWN" {layout_options}
            }},
            "children": [
                {{ "id": "n1", "width": 152, "height": 44 }},
                {{ "id": "n2", "width": 152, "height": 44 }},
                {{ "id": "n3", "width": 152, "height": 44 }}
            ],
            "edges": [
                {{ "id": "n1-n2", "sources": ["n1"], "targets": ["n2"] }},
                {{ "id": "n1-n3", "sources": ["n1"], "targets": ["n3"] }}
            ]
        }}"#
    )
}

#[test]
fn spacing_base_value_scales_layered_spacings() {
    for option in [
        r#", "spacing.baseValue": 40"#,
        r#", "spacing.baseValue": "40""#,
        r#", "elk.layered.spacing.baseValue": 40"#,
        r#", "org.eclipse.elk.layered.spacing.baseValue": 40"#,
    ] {
        let graph = fan_out_graph(option);
        for (path, out) in layouts(&graph) {
            let label = format!("{path} [{option}]");
            assert_size(&out, (368.0, 152.0), &label);
            assert_node(&out, "n1", (37.33333333333333, 12.0, 152.0, 44.0), &label);
            assert_node(&out, "n2", (12.0, 96.0, 152.0, 44.0), &label);
            assert_node(&out, "n3", (204.0, 96.0, 152.0, 44.0), &label);
            assert_route(&out, "n1-n2", &[(88.0, 56.0), (88.0, 96.0)], &label);
            assert_route(
                &out,
                "n1-n3",
                &[
                    (138.66666666666669, 56.0),
                    (138.66666666666669, 76.0),
                    (280.0, 76.0),
                    (280.0, 96.0),
                ],
                &label,
            );
        }
    }
}

#[test]
fn spacing_base_value_equal_to_the_default_changes_nothing() {
    for option in ["", r#", "spacing.baseValue": 20"#] {
        let graph = fan_out_graph(option);
        for (path, out) in layouts(&graph) {
            let label = format!("{path} [{option}]");
            assert_size(&out, (348.0, 132.0), &label);
            assert_node(&out, "n1", (37.333333333333336, 12.0, 152.0, 44.0), &label);
            assert_node(&out, "n2", (12.0, 76.0, 152.0, 44.0), &label);
            assert_node(&out, "n3", (184.0, 76.0, 152.0, 44.0), &label);
        }
    }
}

#[test]
fn spacing_base_value_keeps_explicitly_set_spacings() {
    let graph = fan_out_graph(r#", "spacing.baseValue": 40, "elk.spacing.nodeNode": 30"#);

    for (label, out) in layouts(&graph) {
        assert_size(&out, (358.0, 152.0), label);
        assert_node(&out, "n1", (37.33333333333333, 12.0, 152.0, 44.0), label);
        // The layer distance follows the base value ...
        assert_node(&out, "n2", (12.0, 96.0, 152.0, 44.0), label);
        // ... the explicit node spacing inside the layer is kept.
        assert_node(&out, "n3", (194.0, 96.0, 152.0, 44.0), label);
        assert_route(
            &out,
            "n1-n3",
            &[
                (138.66666666666669, 56.0),
                (138.66666666666669, 76.0),
                (270.0, 76.0),
                (270.0, 96.0),
            ],
            label,
        );
    }
}

/// `outer` contains `n1 -> n2`; `outer -> a` is on the root level.
fn nested_chain_graph(root_options: &str, outer_options: &str) -> String {
    format!(
        r#"{{
            "id": "root",
            "layoutOptions": {{
                "elk.algorithm": "elk.layered", "elk.direction": "DOWN" {root_options}
            }},
            "children": [
                {{
                    "id": "outer",
                    "layoutOptions": {{ {outer_options} }},
                    "children": [
                        {{ "id": "n1", "width": 152, "height": 44 }},
                        {{ "id": "n2", "width": 152, "height": 44 }}
                    ],
                    "edges": [{{ "id": "n1-n2", "sources": ["n1"], "targets": ["n2"] }}]
                }},
                {{ "id": "a", "width": 152, "height": 44 }}
            ],
            "edges": [{{ "id": "outer-a", "sources": ["outer"], "targets": ["a"] }}]
        }}"#
    )
}

#[test]
fn spacing_base_value_applies_to_the_nested_graph_that_sets_it() {
    for (name, graph) in [
        (
            "include children",
            nested_chain_graph(
                r#", "elk.hierarchyHandling": "INCLUDE_CHILDREN""#,
                r#""spacing.baseValue": 60"#,
            ),
        ),
        (
            "separate children",
            nested_chain_graph(
                "",
                r#""elk.algorithm": "elk.layered", "elk.direction": "DOWN",
                   "spacing.baseValue": 60"#,
            ),
        ),
    ] {
        for (path, out) in layouts(&graph) {
            let label = format!("{name} {path}");
            let outer = find(&out, "children", "outer");
            assert_size(&out, (200.0, 260.0), &label);
            assert_node(&out, "outer", (12.0, 12.0, 176.0, 172.0), &label);
            assert_node(outer, "n1", (12.0, 12.0, 152.0, 44.0), &label);
            assert_node(outer, "n2", (12.0, 116.0, 152.0, 44.0), &label);
            assert_route(outer, "n1-n2", &[(88.0, 56.0), (88.0, 116.0)], &label);
            // The root graph keeps the default spacing.
            assert_node(&out, "a", (24.0, 204.0, 152.0, 44.0), &label);
            assert_route(&out, "outer-a", &[(100.0, 184.0), (100.0, 204.0)], &label);
        }
    }
}

#[test]
fn spacing_base_value_of_the_root_does_not_reach_nested_graphs() {
    let graph = nested_chain_graph(
        r#", "elk.hierarchyHandling": "INCLUDE_CHILDREN", "spacing.baseValue": 60"#,
        "",
    );

    for (label, out) in layouts(&graph) {
        let outer = find(&out, "children", "outer");
        assert_size(&out, (200.0, 260.0), label);
        assert_node(&out, "outer", (12.0, 12.0, 176.0, 132.0), label);
        assert_node(outer, "n2", (12.0, 76.0, 152.0, 44.0), label);
        assert_route(outer, "n1-n2", &[(88.0, 56.0), (88.0, 76.0)], label);
        assert_node(&out, "a", (24.0, 204.0, 152.0, 44.0), label);
        assert_route(&out, "outer-a", &[(100.0, 144.0), (100.0, 204.0)], label);
    }
}
