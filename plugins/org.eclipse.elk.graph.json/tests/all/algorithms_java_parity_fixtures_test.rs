//! Java reference cases for differences between the layout algorithms other than layered and
//! ELK Java `0.12.2` that are not covered by the model corpus.
//!
//! Each case is a pair of files in `tests/algorithms_java_parity`: `<name>.input.json` and,
//! where ELK Java lays the graph out, `<name>.expected.json` with the output of unmodified ELK
//! Java `0.12.2`. `references.json` in the same directory records the Java result of every
//! case, which is the exception for the graphs that ELK Java does not lay out.
//!
//! The cases cover:
//!
//! 1. `disco` with one node: the options of `polyomino` are registered, and the bounds of
//!    the grid use Java `int` arithmetic.
//! 2. `topdownpacking`, which is registered, and a node without `topdown.nodeType` in a
//!    top-down layout (the message of `RecursiveGraphLayoutEngine`).
//! 3. Enumeration values of `stress`, given by name like Java `LayoutOptionData`.
//! 4. `sporeOverlap`: the default padding 8, and the order of the edges of the overlap graph,
//!    which is the iteration order of a Java `HashSet`.
//! 5. `force`: an edge with two sources (the Java exception class), a port without a side
//!    (Java fails), and interactive layout with coordinates beyond the `int` range, where Java
//!    starts the bounds with `Integer.MAX_VALUE` and `Integer.MIN_VALUE`.
//! 6. `fixed` with an edge with two sources and `random` with an edge with two sections (Java
//!    fails).
//! 7. `mrtree` with an edge with two sources, which Java imports.
//! 8. `radial` with a cycle that can be reached from the root (Java ends with
//!    `StackOverflowError`, the layout used to abort the process), and the `EDGE_LENGTH`
//!    optimization, which keeps the first of several rotations with the same edge length: the
//!    last bit of Java `Math.cos`/`Math.sin` decides between them (`java_trig`). A ring that
//!    needs more than 10,000 steps to remove its overlaps (Rust stopped there and left the
//!    nodes overlapping), and a ring that holds a node twice because the root has two edges
//!    to it (Java moves the node once for each entry).
//! 9. `rectpacking` in a compound node, which keeps at least its given size.
//! 10. `vertiflex`: a node with two children, and `considerNodeModelOrder` read on the node.
//! 11. `fixed` with orthogonal edge routing: the junction points of an edge at a port with
//!     other edges, in the order of Java `ElkUtil.determineJunctionPoints` (the edges of the
//!     port, incoming before outgoing, and only the first section of each), and an edge
//!     without a section at the port (Java fails). Positions in a string with a separator at
//!     the end or a no-break space (Java's `KVector.parse`).
//! 12. Option values outside the bounds of the option, which Java's layout engine does not
//!     check: a negative aspect ratio (`disco` fails like Java, `box` lays the graph out),
//!     negative spacings, a negative `edgeEndTextureLength`, a negative repulsion, a
//!     temperature of 0, no compaction iterations and no size categories. A radial compactor
//!     with a negative spacing, and with a negative step size for rings that overlap before
//!     the first step (Java lays both out; for rings that can never overlap Java does not finish,
//!     see `compaction_termination_test.rs` of the radial crate).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use serde_json::Value;

use org_eclipse_elk_core::org::eclipse::elk::core::graph_layout_engine::IGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::recursive_graph_layout_engine::RecursiveGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{BasicProgressMonitor, Maybe};
use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::layout_api::{
    ensure_initialized, layout_json,
};
use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::ElkGraphJson;

const EPSILON: f64 = 1e-6;

/// A layout of these small graphs takes milliseconds.
const LAYOUT_TIMEOUT: Duration = Duration::from_secs(30);

/// The cases that ELK Java lays out.
const LAYOUT_CASES: &[&str] = &[
    "box_negative_aspect_ratio",
    "disco_single_node",
    "fixed_junction_point_order",
    "fixed_junction_point_two_sections",
    "fixed_position_no_break_space",
    "fixed_position_trailing_separator",
    "force_interactive_beyond_int_range",
    "force_interactive_beyond_int_range_edge",
    "force_negative_repulsion",
    "force_zero_temperature",
    "mrtree_bfs_multiple_parents",
    "mrtree_compaction_parallel_edges",
    "mrtree_hyperedge",
    "mrtree_incoming_edge_order",
    "mrtree_multi_level_edge_start",
    "mrtree_negative_edge_end_texture_length",
    "mrtree_negative_node_node_spacing",
    "mrtree_parallel_edges_to_child",
    "mrtree_same_level_edge_below_level_127",
    "radial_compaction_negative_step_size",
    "radial_edge_length_rotation_tie",
    "radial_large_ring",
    "radial_nearly_one_ray",
    "radial_nearly_one_ray_repeated_child",
    "radial_negative_node_node_spacing",
    "radial_parallel_edges_from_root",
    "radial_wedge_compaction_negative_spacing",
    "rectpacking_compound_min_size",
    "rectpacking_zero_compaction_iterations",
    "sporeoverlap_overlap_edge_order",
    "sporeoverlap_padding",
    "stress_dimension_x",
    "topdownpacking_three_nodes",
    "topdownpacking_zero_size_categories",
    "vertiflex_fork",
    "vertiflex_model_order_read_on_node",
];

/// The cases that ELK Java does not lay out, with the error that the layout must report.
/// Where Java throws an `IllegalArgumentException` or one of its own exceptions, the error
/// has the Java message.
const ERROR_CASES: &[(&str, &str)] = &[
    (
        "disco_negative_aspect_ratio",
        "org.eclipse.elk.core.UnsupportedGraphException: The grid of a component has a negative \
         height. This happens for a negative aspect ratio; ELK Java fails for the same graph \
         with a NegativeArraySizeException.",
    ),
    (
        "fixed_hyperedge",
        "org.eclipse.elk.core.UnsupportedConfigurationException: Passed edge is not 'simple'.",
    ),
    (
        "fixed_junction_point_no_section",
        "org.eclipse.elk.core.UnsupportedGraphException: The junction points of an edge cannot \
         be determined when another edge at the same port has no edge section. ELK Java fails \
         for the same graph with an IndexOutOfBoundsException.",
    ),
    (
        "force_hyperedge",
        "org.eclipse.elk.core.UnsupportedGraphException: Graph must not contain hyperedges.",
    ),
    (
        "force_port_without_side",
        "org.eclipse.elk.core.UnsupportedConfigurationException: Label and node size calculator \
         can only be used with ports that have port sides assigned.",
    ),
    (
        "mrtree_fan_identifier_lengths",
        "org.eclipse.elk.core.UnsupportedGraphException: Nodes with more than one parent give \
         the nodes of a level identifiers of different lengths, so the fan of the tree cannot be \
         computed.",
    ),
    (
        "mrtree_sibling_cycle",
        "org.eclipse.elk.core.UnsupportedGraphException: Nodes with more than one parent make \
         the siblings of a level form a cycle, so the node placement does not end.",
    ),
    (
        "radial_cycle",
        "org.eclipse.elk.core.UnsupportedGraphException: The edges that can be reached from the \
         root node form a cycle, the radial layout algorithm can only lay out a tree.",
    ),
    (
        "random_two_sections",
        "org.eclipse.elk.core.UnsupportedGraphException: The random layout cannot route an edge \
         that has more than one edge section.",
    ),
    (
        "topdown_missing_node_type",
        "org.eclipse.elk.core.UnsupportedConfigurationException: root has not been assigned a \
         top-down node type.",
    ),
];

fn fixture_directory() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/algorithms_java_parity")
}

fn read_fixture(file_name: &str) -> String {
    let path = fixture_directory().join(file_name);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn java_results() -> Value {
    serde_json::from_str(&read_fixture("references.json")).unwrap()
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
        ensure_initialized();
        let shared = Rc::new(RefCell::new(
            serde_json::from_str::<Value>(&input).expect("valid input json"),
        ));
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
        layout_json(&input, "{}").map(|out| serde_json::from_str(&out).expect("valid output json"))
    })
}

/// The position and size of every node, port and label and the route of every edge, keyed
/// by the path of identifiers from the root to the element.
type Geometry = BTreeMap<String, Vec<f64>>;

fn point(value: &Value, target: &mut Vec<f64>) {
    target.push(value["x"].as_f64().expect("x of a point"));
    target.push(value["y"].as_f64().expect("y of a point"));
}

fn collect_geometry(element: &Value, path: &str, geometry: &mut Geometry) {
    for key in ["x", "y", "width", "height"] {
        if let Some(number) = element.get(key).and_then(Value::as_f64) {
            geometry.insert(format!("{path}/{key}"), vec![number]);
        }
    }

    if element.get("sources").is_some() {
        if let Some(sections) = element.get("sections").and_then(Value::as_array) {
            geometry.insert(format!("{path}/sections"), vec![sections.len() as f64]);
            for (index, section) in sections.iter().enumerate() {
                let mut points = Vec::new();
                point(&section["startPoint"], &mut points);
                if let Some(bend_points) = section.get("bendPoints").and_then(Value::as_array) {
                    bend_points
                        .iter()
                        .for_each(|bend_point| point(bend_point, &mut points));
                }
                point(&section["endPoint"], &mut points);
                geometry.insert(format!("{path}/section:{index}"), points);
            }
        }
        let junction_points = element
            .get("junctionPoints")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        if !junction_points.is_empty() {
            let mut points = Vec::new();
            junction_points
                .iter()
                .for_each(|junction_point| point(junction_point, &mut points));
            geometry.insert(format!("{path}/junctionPoints"), points);
        }
    }

    for list in ["children", "ports", "labels", "edges"] {
        let Some(elements) = element.get(list).and_then(Value::as_array) else {
            continue;
        };
        for (index, child) in elements.iter().enumerate() {
            let id = child
                .get("id")
                .and_then(Value::as_str)
                .map_or_else(|| index.to_string(), str::to_owned);
            collect_geometry(child, &format!("{path}/{list}:{id}"), geometry);
        }
    }
}

fn geometry_of(graph: &Value) -> Geometry {
    let mut geometry = Geometry::new();
    collect_geometry(graph, "", &mut geometry);
    geometry
}

fn assert_same_geometry(expected: &Value, actual: &Value, label: &str) {
    let expected = geometry_of(expected);
    let actual = geometry_of(actual);

    let expected_keys: Vec<_> = expected.keys().collect();
    let actual_keys: Vec<_> = actual.keys().collect();
    assert_eq!(expected_keys, actual_keys, "{label}: different elements");

    for (key, expected_values) in &expected {
        let actual_values = &actual[key];
        assert_eq!(
            expected_values.len(),
            actual_values.len(),
            "{label} {key}: expected {expected_values:?}, got {actual_values:?}"
        );
        for (expected_value, actual_value) in expected_values.iter().zip(actual_values) {
            assert!(
                (expected_value - actual_value).abs() <= EPSILON,
                "{label} {key}: expected {expected_values:?}, got {actual_values:?}"
            );
        }
    }
}

#[test]
fn graphs_that_java_lays_out_have_the_java_layout() {
    let results = java_results();
    for name in LAYOUT_CASES {
        assert_eq!(results["results"][name], "layout", "{name}");
        let input = read_fixture(&format!("{name}.input.json"));
        let expected: Value =
            serde_json::from_str(&read_fixture(&format!("{name}.expected.json"))).unwrap();

        assert_same_geometry(&expected, &layout_via_dom(&input), &format!("{name} (dom)"));
        let api = try_layout_via_api(&input).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_same_geometry(&expected, &api, &format!("{name} (layout_json)"));
    }
}

#[test]
fn graphs_that_java_does_not_lay_out_are_rejected() {
    let results = java_results();
    for (name, expected_error) in ERROR_CASES {
        let java = results["results"][name]
            .as_str()
            .unwrap_or_else(|| panic!("{name}: missing in references.json"));
        assert!(
            java.starts_with("java.lang.")
                || java.starts_with("org.eclipse.elk.core.")
                || java.starts_with("org.eclipse.emf.common.util."),
            "{name}: {java}"
        );

        let error = try_layout_via_api(&read_fixture(&format!("{name}.input.json")))
            .expect_err("expected an error, ELK Java fails for this graph");
        assert_eq!(&error, expected_error, "{name}");

        // An exception of ELK, or an `IllegalArgumentException`, keeps its message.
        if let Some(message) = java.strip_prefix("java.lang.IllegalArgumentException: ") {
            assert!(error.ends_with(&format!(": {message}")), "{name}: {error}");
        } else if java.starts_with("org.eclipse.elk.core.") {
            assert_eq!(&error, java, "{name}");
        }
    }
}

#[test]
fn force_with_a_negative_number_of_iterations_fails() {
    // ELK Java does not end for this graph, so it is not a fixture with a Java result: the
    // Fruchterman-Reingold model lowers the temperature by `temperature / iterations` after
    // each iteration and stops when it is not positive, so a negative number raises it.
    let graph = |options: &str| {
        format!(
            r#"{{
                "id": "root",
                "layoutOptions": {{ "elk.algorithm": "force", {options} }},
                "children": [
                    {{ "id": "a", "width": 20, "height": 20 }},
                    {{ "id": "b", "width": 20, "height": 20 }}
                ],
                "edges": [{{ "id": "e", "sources": ["a"], "targets": ["b"] }}]
            }}"#
        )
    };
    let error = try_layout_via_api(&graph(r#""elk.force.iterations": -4"#))
        .expect_err("expected an error, ELK Java does not end");
    assert_eq!(
        error,
        "org.eclipse.elk.core.UnsupportedConfigurationException: The Fruchterman-Reingold \
         model does not finish with a negative number of iterations: the temperature rises in \
         every iteration. ELK Java does not finish for the same graph."
    );

    // Java ends without an iteration when the temperature is not positive, and the Eades
    // model stops after `iterations` iterations.
    try_layout_via_api(&graph(
        r#""elk.force.iterations": -4, "elk.force.temperature": 0"#,
    ))
    .expect("a layout");
    try_layout_via_api(&graph(
        r#""elk.force.iterations": -4, "elk.force.model": "EADES""#,
    ))
    .expect("a layout");
}

#[test]
fn every_fixture_is_a_test_case() {
    let results = java_results();
    assert_eq!(results["java"], "unmodified ELK v0.12.2");

    let mut fixtures: Vec<String> = std::fs::read_dir(fixture_directory())
        .unwrap()
        .filter_map(|entry| {
            let file_name = entry.unwrap().file_name().into_string().unwrap();
            file_name.strip_suffix(".input.json").map(str::to_owned)
        })
        .collect();
    fixtures.sort();

    let mut cases: Vec<String> = LAYOUT_CASES
        .iter()
        .copied()
        .chain(ERROR_CASES.iter().map(|(name, _)| *name))
        .map(str::to_owned)
        .collect();
    cases.sort();
    assert_eq!(fixtures, cases);
    assert_eq!(
        results["results"].as_object().unwrap().len(),
        cases.len(),
        "references.json lists other cases"
    );
}
