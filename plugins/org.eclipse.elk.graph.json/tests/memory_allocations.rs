//! Measure live allocations, not RSS (which includes allocator-retained free pages).
use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::layout_api;
use serde_json::json;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};

struct CountingAllocator;
static LIVE_BYTES: AtomicIsize = AtomicIsize::new(0);
static LIVE_ALLOCS: AtomicIsize = AtomicIsize::new(0);
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = System.alloc(layout);
        if !p.is_null() {
            LIVE_BYTES.fetch_add(layout.size() as isize, Ordering::Relaxed);
            LIVE_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        LIVE_BYTES.fetch_sub(layout.size() as isize, Ordering::Relaxed);
        LIVE_ALLOCS.fetch_sub(1, Ordering::Relaxed);
        System.dealloc(p, layout);
    }
    unsafe fn realloc(&self, p: *mut u8, old: Layout, new_size: usize) -> *mut u8 {
        let next = System.realloc(p, old, new_size);
        if !next.is_null() {
            LIVE_BYTES.fetch_add(new_size as isize - old.size() as isize, Ordering::Relaxed);
        }
        next
    }
}
#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn check_repeated_layout(graph: &str) {
    check_layout_allocations(graph, 100);
}

fn check_reused_layered_engine(graph: &str) {
    use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::{
        elk_layered::ElkLayered,
        graph::transform::{ElkGraphTransformer, IGraphTransformer},
    };
    use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::ElkGraphJson;

    let before = (
        LIVE_BYTES.load(Ordering::Relaxed),
        LIVE_ALLOCS.load(Ordering::Relaxed),
    );
    let mut engine = ElkLayered::new();
    let mut run = || {
        let root = ElkGraphJson::for_graph(graph).to_elk().unwrap();
        let mut transformer = ElkGraphTransformer::new();
        let internal = transformer.import_graph(&root);
        engine.do_layout(&internal, None);
    };
    for _ in 0..10 {
        run();
    }
    // A reusable engine may cache its last graph's nodes, but cannot grow with
    // the number of completed requests. Dropping it must release those caches.
    for _ in 0..3 {
        let bytes = LIVE_BYTES.load(Ordering::Relaxed);
        let allocations = LIVE_ALLOCS.load(Ordering::Relaxed);
        for _ in 0..100 {
            run();
        }
        assert_eq!(
            (
                LIVE_BYTES.load(Ordering::Relaxed) - bytes,
                LIVE_ALLOCS.load(Ordering::Relaxed) - allocations
            ),
            (0, 0),
            "reused engine: {graph}"
        );
    }
    drop(engine);
    assert_eq!(
        (
            LIVE_BYTES.load(Ordering::Relaxed),
            LIVE_ALLOCS.load(Ordering::Relaxed)
        ),
        before,
        "engine caches after drop: {graph}"
    );
}

fn check_layout_allocations(graph: &str, iterations: usize) {
    check_layout_allocations_expect(graph, iterations, true, graph);
}

fn check_layout_allocations_expect(graph: &str, iterations: usize, expect_ok: bool, model: &str) {
    let run = || {
        let layout = || layout_api::layout_json(graph, "{}");
        let result = if expect_ok {
            layout()
        } else {
            // libtest's captured panic output would grow its buffer during the
            // allocation measurement. Restore the hook before checking the outcome.
            let saved = std::panic::take_hook();
            std::panic::set_hook(Box::new(|_| {}));
            let outcome = std::panic::catch_unwind(layout);
            std::panic::set_hook(saved);
            outcome.unwrap_or_else(|_| panic!("{model}: unexpected panic outside the layout API"))
        };
        match (expect_ok, result) {
            (true, Err(error)) => panic!("{model}: expected layout success, got {error}"),
            (false, Ok(_)) => panic!("{model}: expected a layout error, got success"),
            _ => {}
        }
    };
    for _ in 0..10 {
        run();
    }
    for _ in 0..3 {
        let bytes = LIVE_BYTES.load(Ordering::Relaxed);
        let allocations = LIVE_ALLOCS.load(Ordering::Relaxed);
        for _ in 0..iterations {
            run();
        }
        let remaining_bytes = LIVE_BYTES.load(Ordering::Relaxed) - bytes;
        let remaining_allocations = LIVE_ALLOCS.load(Ordering::Relaxed) - allocations;
        assert_eq!((remaining_bytes, remaining_allocations), (0, 0), "{model}");
    }
}

/// Pre-warm `parking_lot_core`'s one-time process-wide contention hashtable (1056 B / 2 allocs
/// on 128B-cache-line targets) so the first multi-worker contention during `independent_hierarchy`
/// layouts cannot land inside a measured allocation window and trigger a false positive.
fn warm_parking_lot_hashtable() {
    use org_eclipse_elk_graph::org::eclipse::elk::graph::util::elk_mutex::Mutex;
    use std::sync::{Arc, Barrier};

    let lock = Arc::new(Mutex::new(()));
    let barrier = Arc::new(Barrier::new(2));
    let guard = lock.lock();
    let lock_bg = Arc::clone(&lock);
    let barrier_bg = Arc::clone(&barrier);
    let handle = std::thread::spawn(move || {
        barrier_bg.wait();
        let _g = lock_bg.lock();
    });
    barrier.wait();
    // Give the helper thread a brief moment to park on `lock`, forcing hashtable init.
    std::thread::sleep(std::time::Duration::from_millis(5));
    drop(guard);
    handle.join().unwrap();
}

#[test]
fn repeated_layouts_release_all_request_allocations() {
    layout_api::ensure_initialized();
    warm_parking_lot_hashtable();
    check_structured_graphs();
    // Optional full-corpus regression using Java-exported model inputs.
    // Kept in the same test so measurements never overlap another test.
    if let Ok(path) = std::env::var("ELK_MEMORY_MANIFEST") {
        // The parity scripts write paths relative to the workspace, whereas
        // Cargo runs this test with the package directory as its working directory.
        let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let manifest = std::fs::read_to_string(workspace.join(path)).unwrap();
        let mut rows = manifest.lines();
        let header: Vec<_> = rows.next().expect("manifest header").split('\t').collect();
        let index = |name| header.iter().position(|&field| field == name);
        let status_col = index("java_status").or_else(|| index("status"));
        let layout_col = index("java_layout_json");
        let known_errors: std::collections::BTreeMap<String, serde_json::Value> =
            serde_json::from_slice(
                &std::fs::read(workspace.join("tests/phase_trace_expected_errors.json")).unwrap(),
            )
            .unwrap();
        for row in rows {
            let cols: Vec<_> = row.split('\t').collect();
            let model = cols[0];
            let input = cols
                .get(1)
                .unwrap_or_else(|| panic!("{model}: missing input_json"));
            let status = status_col.map(|i| {
                *cols
                    .get(i)
                    .unwrap_or_else(|| panic!("{model}: missing status"))
            });
            let expect_ok = match status {
                Some("error") => false,
                // In the legacy export, "ok" with an empty layout means Java
                // provided the input but did not record a layout outcome.
                Some("ok") if layout_col.is_none_or(|i| !cols[i].is_empty()) => true,
                Some("ok") | None => !known_errors.contains_key(model),
                Some(other) => panic!("{model}: unsupported manifest status {other:?}"),
            };
            let graph = std::fs::read_to_string(workspace.join(input))
                .unwrap_or_else(|error| panic!("{model}: cannot read {input}: {error}"));
            check_layout_allocations_expect(&graph, 2, expect_ok, model);
        }
    }
    for algorithm in [
        "layered",
        "force",
        "stress",
        "mrtree",
        "radial",
        "rectpacking",
        "sporeOverlap",
        "sporeCompaction",
        "vertiflex",
    ] {
        for (routing, target) in [("ORTHOGONAL", "b"), ("SPLINES", "b"), ("ORTHOGONAL", "a")] {
            if algorithm != "layered" && (routing == "SPLINES" || target == "a") {
                continue;
            }
            let graph = format!(
                r#"{{"id":"root","layoutOptions":{{"elk.algorithm":"{algorithm}","elk.edgeRouting":"{routing}"}},"children":[{{"id":"a","width":30,"height":30}},{{"id":"b","width":30,"height":30}}],"edges":[{{"id":"e","sources":["a"],"targets":["{target}"]}}]}}"#
            );
            check_repeated_layout(&graph);
            if algorithm == "layered" {
                check_reused_layered_engine(&graph);
            }
        }
    }
}

// Keep all allocation checks in the single test above: the global allocator
// must not observe another test running concurrently.
fn check_structured_graphs() {
    check_repeated_layout(&json!({"id":"root", "children":[{"id":"node", "ports":[{"id":"p"},{"id":"q"}],
        "layoutOptions":{"elk.insideSelfLoops.activate":true}}], "edges":[{"id":"loop","sources":["p"],"targets":["q"],
        "layoutOptions":{"elk.insideSelfLoops.yo":true}}]}).to_string());

    let graph = json!({"id":"root", "layoutOptions":{"elk.algorithm":"layered"},
        "children":[{"id":"a", "width":30, "height":30}, {"id":"b", "width":30, "height":30}],
        "edges":[{"id":"e", "sources":["a"], "targets":["b"]}]});
    for placement in ["HEAD", "TAIL", "CENTER"] {
        let mut labeled = graph.clone();
        labeled["edges"][0]["labels"] = json!([{"id":"label", "text":"edge label", "width":40, "height":12,
            "layoutOptions":{"elk.edgeLabels.placement":placement}}]);
        check_repeated_layout(&labeled.to_string());
    }
    for side in ["NORTH", "SOUTH"] {
        for routing in ["ORTHOGONAL", "POLYLINE", "SPLINES"] {
            let mut ports = graph.clone();
            ports["layoutOptions"]["elk.edgeRouting"] = json!(routing);
            ports["children"][0]["ports"] =
                json!([{"id":"p", "width":5,"height":5, "layoutOptions":{"elk.port.side":side}}]);
            ports["children"][0]["layoutOptions"] = json!({"elk.portConstraints":"FIXED_SIDE"});
            ports["edges"][0]["sources"] = json!(["p"]);
            check_repeated_layout(&ports.to_string());
        }
    }
    let hierarchy = json!({"id":"root", "layoutOptions":{"elk.algorithm":"layered","elk.hierarchyHandling":"INCLUDE_CHILDREN"},
        "children":[{"id":"parent","children":[{"id":"a","width":30,"height":30}]},{"id":"b","width":30,"height":30}],
        "edges":[{"id":"e","sources":["a"],"targets":["b"]}]});
    check_repeated_layout(&hierarchy.to_string());
    for placement in ["HEAD", "TAIL", "CENTER"] {
        let mut labeled = hierarchy.clone();
        labeled["edges"][0]["labels"] = json!([{"id":"label", "text":"hierarchical edge", "width":40, "height":12,
            "layoutOptions":{"elk.edgeLabels.placement":placement}}]);
        check_repeated_layout(&labeled.to_string());
    }
    for algorithm in ["layered", "mrtree", "radial", "rectpacking"] {
        let children: Vec<_> = (0..8)
            .map(|i| json!({"id":format!("n{i}"),"width":30,"height":30}))
            .collect();
        let edges: Vec<_> = (1..8)
            .map(|i| json!({"id":format!("e{i}"),"sources":["n0"],"targets":[format!("n{i}")]}))
            .collect();
        check_repeated_layout(&json!({"id":"root", "layoutOptions":{"elk.algorithm":algorithm}, "children":children, "edges":edges}).to_string());
    }
    // Graph wrapping: the breaking point nodes of a cut hold its info, which refers back to them
    // and to the infos of the other cuts of the same edge.
    for strategy in ["SINGLE_EDGE", "MULTI_EDGE"] {
        let children: Vec<_> = (0..30)
            .map(|i| json!({"id":format!("n{i}"),"width":30,"height":30}))
            .collect();
        let edges: Vec<_> = (1..30)
            .map(|i| json!({"id":format!("e{i}"),"sources":[format!("n{}", i - 1)],"targets":[format!("n{i}")]}))
            .collect();
        check_repeated_layout(
            &json!({"id":"root", "layoutOptions":{"elk.algorithm":"layered",
            "elk.layered.wrapping.strategy":strategy, "elk.aspectRatio":0.3},
            "children":children, "edges":edges})
            .to_string(),
        );
    }
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for case in [
        "wrapping_multi_edge_three_cuts",
        "wrapping_multi_edge_three_cuts_down",
    ] {
        let input = workspace.join(format!("tests/layered_java_parity/{case}.input.json"));
        check_repeated_layout(&std::fs::read_to_string(input).unwrap());
    }
    // Verify the panic-unwind error path (UnsupportedConfigurationException) releases all allocations.
    let invalid_nested = json!({
        "id": "root",
        "layoutOptions": {
            "elk.algorithm": "layered",
            "elk.hierarchyHandling": "INCLUDE_CHILDREN"
        },
        "children": [{
            "id": "p",
            "width": 30,
            "height": 30,
            "layoutOptions": { "elk.layered.cycleBreaking.strategy": "MODEL_ORDER" },
            "children": [{ "id": "n0", "width": 30, "height": 30 }]
        }]
    })
    .to_string();
    check_layout_allocations_expect(&invalid_nested, 20, false, "invalid nested graph");
}
