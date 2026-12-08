//! Layouts of deep graphs on a thread with a small stack.
//!
//! The layout algorithms walk the hierarchy and the edges recursively. A walk that is deeper than
//! the stack allows must not overflow it: in native Rust an overflow aborts the whole process.
//! Each layout here runs on a thread with a 256 KiB stack, which a depth of a thousand exceeds
//! without the stack segments of `ensure_sufficient_stack`, and the dropping of the graph is part
//! of it.

use std::sync::mpsc;
use std::time::Duration;

use org_eclipse_elk_core::org::eclipse::elk::core::graph_layout_engine::IGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::options::HierarchyHandling;
use org_eclipse_elk_core::org::eclipse::elk::core::recursive_graph_layout_engine::RecursiveGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkConnectableShapeRef;
use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::layout_api::{
    ensure_initialized, layout_json,
};

const SMALL_STACK: usize = 256 * 1024;
const DEPTH: usize = 1000;
const TIMEOUT: Duration = Duration::from_secs(120);

/// Runs `f` on a thread with a small stack and returns its result, or its panic message.
fn on_small_stack<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> Result<R, String> {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(SMALL_STACK)
        .spawn(move || {
            ensure_initialized();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|e| {
                e.downcast_ref::<String>()
                    .cloned()
                    .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default()
            });
            let _ = sender.send(result);
        })
        .expect("spawn the layout thread");
    receiver
        .recv_timeout(TIMEOUT)
        .unwrap_or_else(|_| panic!("the layout did not end within {TIMEOUT:?}"))
}

/// Lays out a hierarchy of `DEPTH` levels: each compound node holds the next one and a sibling,
/// with an edge between the two.
fn lay_out_deep_hierarchy(algorithm: &'static str, include_children: bool) {
    let result = on_small_stack(move || {
        let root = ElkGraphUtil::create_graph();
        let mut parent = root.clone();
        let mut nodes = vec![root.clone()];
        for _ in 0..DEPTH {
            let child = ElkGraphUtil::create_node(Some(parent.clone()));
            let sibling = ElkGraphUtil::create_node(Some(parent.clone()));
            for node in [&child, &sibling] {
                node.borrow_mut()
                    .connectable()
                    .shape()
                    .set_dimensions(10.0, 10.0);
            }
            ElkGraphUtil::create_simple_edge(
                ElkConnectableShapeRef::Node(child.clone()),
                ElkConnectableShapeRef::Node(sibling.clone()),
            );
            nodes.push(child.clone());
            parent = child;
        }
        for node in &nodes {
            let mut node = node.borrow_mut();
            let properties = node.connectable().shape().graph_element().properties_mut();
            properties.set_property(CoreOptions::ALGORITHM, Some(algorithm.to_string()));
            if include_children {
                properties.set_property(
                    CoreOptions::HIERARCHY_HANDLING,
                    Some(HierarchyHandling::IncludeChildren),
                );
            }
        }
        drop(nodes);
        RecursiveGraphLayoutEngine::new().layout(&root, &mut BasicProgressMonitor::new());
    });
    if let Err(message) = result {
        panic!("{algorithm} failed on a deep hierarchy: {message}");
    }
}

/// A chain of `count` nodes, `n0 -> n1 -> ...`, as JSON.
fn chain_json(algorithm: &str, options: &str, count: usize) -> String {
    let children: Vec<String> = (0..count)
        .map(|i| format!(r#"{{"id":"n{i}","width":10,"height":10}}"#))
        .collect();
    let edges: Vec<String> = (1..count)
        .map(|i| {
            format!(
                r#"{{"id":"e{i}","sources":["n{}"],"targets":["n{i}"]}}"#,
                i - 1
            )
        })
        .collect();
    format!(
        r#"{{"id":"g","layoutOptions":{{"elk.algorithm":"{algorithm}"{options}}},"children":[{}],"edges":[{}]}}"#,
        children.join(","),
        edges.join(",")
    )
}

fn lay_out_json(graph: String) -> Result<String, String> {
    on_small_stack(move || layout_json(&graph, "{}"))
        .unwrap_or_else(|message| panic!("the layout panicked: {message}"))
}

macro_rules! deep_hierarchy_tests {
    ($($name:ident: $algorithm:literal, $include_children:literal;)*) => {
        $(
            #[test]
            fn $name() {
                lay_out_deep_hierarchy($algorithm, $include_children);
            }
        )*
    };
}

deep_hierarchy_tests! {
    deep_hierarchy_layered: "org.eclipse.elk.layered", false;
    deep_hierarchy_layered_include_children: "org.eclipse.elk.layered", true;
    deep_hierarchy_mrtree: "org.eclipse.elk.mrtree", false;
    deep_hierarchy_rectpacking: "org.eclipse.elk.rectpacking", false;
    deep_hierarchy_box: "org.eclipse.elk.box", false;
    deep_hierarchy_fixed: "org.eclipse.elk.fixed", false;
    deep_hierarchy_force: "org.eclipse.elk.force", false;
    deep_hierarchy_radial: "org.eclipse.elk.radial", false;
    deep_hierarchy_disco: "org.eclipse.elk.disco", false;
    deep_hierarchy_topdownpacking: "org.eclipse.elk.topdownpacking", false;
}

/// A hierarchy of `depth` levels as JSON: each node holds a sibling of the next one and the next
/// one, with an edge between the two.
fn hierarchy_json(depth: usize) -> String {
    let mut json = String::new();
    for level in 0..depth {
        json.push_str(&format!(
            r#"{{"id":"n{level}","width":10,"height":10,"children":[{{"id":"s{level}","width":10,"height":10}},"#
        ));
    }
    json.push_str(&format!(r#"{{"id":"n{depth}","width":10,"height":10}}"#));
    for level in (0..depth).rev() {
        json.push_str(&format!(
            r#"],"edges":[{{"id":"e{level}","sources":["s{level}"],"targets":["n{}"]}}]}}"#,
            level + 1
        ));
    }
    json
}

/// The deepest nesting of JSON objects and arrays in `json`, without reading it recursively.
fn json_nesting(json: &str) -> usize {
    let (mut depth, mut deepest, mut in_string, mut escaped) = (0usize, 0usize, false, false);
    for byte in json.bytes() {
        if in_string {
            match byte {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b'}' | b']' => depth -= 1,
            _ => {}
        }
    }
    deepest
}

#[test]
fn deep_json_hierarchies_lay_out_with_and_without_global_options() {
    // `serde_json` reads 128 levels of nesting by default, about 63 levels of hierarchy. The
    // streaming path (no global options) reads any depth; with global options, the DOM path reads
    // the graph again without that limit, on a stack segment sized for its depth.
    for options in [
        "{}",
        r#"{"elk.algorithm":"layered"}"#,
        r#"{"elk.hierarchyHandling":"INCLUDE_CHILDREN"}"#,
        r#"{"elk.algorithm":"mrtree"}"#,
    ] {
        let graph = hierarchy_json(DEPTH);
        let result = on_small_stack(move || layout_json(&graph, options))
            .unwrap_or_else(|message| panic!("{options}: the layout panicked: {message}"))
            .unwrap_or_else(|error| panic!("{options}: {error}"));
        // The innermost node is laid out, inside all levels (an object and `children` each).
        assert!(result.contains(&format!(r#""id":"n{DEPTH}""#)), "{options}");
        assert!(json_nesting(&result) > 2 * DEPTH, "{options}");
    }
}

#[test]
fn long_chains_lay_out_on_a_small_stack() {
    for (algorithm, options) in [
        ("layered", ""),
        // Post-compaction drops the constraints between the nodes of the chain.
        (
            "layered",
            r#","elk.layered.compaction.postCompaction.strategy":"EDGE_LENGTH""#,
        ),
        ("mrtree", ""),
        ("mrtree", r#","elk.mrtree.searchOrder":"BFS""#),
        // The fan processor counts the prefixes of identifiers as long as the chain.
        ("mrtree", r#","elk.mrtree.weighting":"FAN""#),
        (
            "mrtree",
            r#","elk.mrtree.weighting":"CONSTRAINT","elk.mrtree.compaction":true"#,
        ),
        ("radial", ""),
        ("vertiflex", ""),
    ] {
        let result = lay_out_json(chain_json(algorithm, options, 3 * DEPTH));
        assert!(result.is_ok(), "{algorithm}{options}: {result:?}");
    }
}

/// A ladder with two nodes on each level and edges from both nodes of a level to both of the
/// next: the breadth-first treeifier keeps every edge, so the number of paths from the root
/// doubles with each level. ELK Java walks every path and does not finish; the layout fails.
#[test]
fn mrtree_fails_on_a_dag_with_exponentially_many_paths() {
    let depth = 40;
    let mut children = vec![r#"{"id":"a0","width":20,"height":20}"#.to_string()];
    let mut edges = Vec::new();
    for i in 1..depth {
        children.push(format!(r#"{{"id":"a{i}","width":20,"height":20}}"#));
        children.push(format!(r#"{{"id":"b{i}","width":20,"height":20}}"#));
        let sources: &[&str] = if i == 1 { &["a"] } else { &["a", "b"] };
        for source in sources {
            for target in ["a", "b"] {
                edges.push(format!(
                    r#"{{"id":"e{}","sources":["{source}{}"],"targets":["{target}{i}"]}}"#,
                    edges.len(),
                    i - 1
                ));
            }
        }
    }
    for weighting in ["MODEL_ORDER", "FAN"] {
        let graph = format!(
            r#"{{"id":"g","layoutOptions":{{"elk.algorithm":"mrtree","elk.mrtree.searchOrder":"BFS","elk.mrtree.weighting":"{weighting}"}},"children":[{}],"edges":[{}]}}"#,
            children.join(","),
            edges.join(",")
        );
        let error = lay_out_json(graph).expect_err("the layout must fail");
        assert!(
            error.contains("UnsupportedGraphException")
                && error.contains("too many paths from its root"),
            "{weighting}: {error}"
        );
    }
}
