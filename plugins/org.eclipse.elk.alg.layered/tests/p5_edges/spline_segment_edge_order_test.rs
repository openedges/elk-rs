use std::collections::HashSet;
use std::sync::Arc;

use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::graph::{LEdgeRef, LGraph};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::options::{
    InternalProperties, LayeredOptions,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::p5edges::splines::{
    SplineEdgeRouter, SplineSegmentRef,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout;
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::LayeredLayoutProvider;
use org_eclipse_elk_core::org::eclipse::elk::core::options::edge_routing::EdgeRouting;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{ElkConnectableShapeRef, ElkNodeRef};

const EDGE_COUNT: usize = 10;

fn produce_graph() -> ElkNodeRef {
    let graph = ElkGraphUtil::create_graph();
    graph
        .borrow_mut()
        .connectable()
        .shape()
        .graph_element()
        .properties_mut()
        .set_property(LayeredOptions::EDGE_ROUTING, Some(EdgeRouting::Splines));

    let source = ElkGraphUtil::create_node(Some(graph.clone()));
    source
        .borrow_mut()
        .connectable()
        .shape()
        .set_dimensions(30.0, 30.0);
    let source_port = ElkGraphUtil::create_port(Some(source));

    for _ in 0..EDGE_COUNT {
        let target = ElkGraphUtil::create_node(Some(graph.clone()));
        target
            .borrow_mut()
            .connectable()
            .shape()
            .set_dimensions(30.0, 30.0);
        let target_port = ElkGraphUtil::create_port(Some(target));
        ElkGraphUtil::create_simple_edge(
            ElkConnectableShapeRef::Port(source_port.clone()),
            ElkConnectableShapeRef::Port(target_port),
        );
    }

    graph
}

fn hyperedge_segments(l_graph: &LGraph) -> Vec<SplineSegmentRef> {
    let mut seen: HashSet<usize> = HashSet::new();
    let mut segments: Vec<SplineSegmentRef> = Vec::new();
    for layer in l_graph.layers() {
        let nodes = layer.lock().nodes().clone();
        for node in nodes {
            let outgoing = node.lock().outgoing_edges();
            for edge in outgoing {
                let spline = edge
                    .lock()
                    .get_property(InternalProperties::SPLINE_ROUTE_START)
                    .expect("SPLINE_ROUTE_START must be set after SplineEdgeRouter");
                for segment in spline {
                    let is_hyper = segment.lock().edges.len() > 1;
                    let key = Arc::as_ptr(&segment) as usize;
                    if is_hyper && seen.insert(key) {
                        segments.push(segment);
                    }
                }
            }
        }
    }
    segments
}

#[test]
fn test_hyperedge_segment_edge_order() {
    initialize_plain_java_layout();
    let graph = produce_graph();

    let mut provider = LayeredLayoutProvider::new();
    let mut state = provider.start_layout_test(&graph);
    provider
        .layout_algorithm()
        .run_layout_test_until::<SplineEdgeRouter>(true, &mut state);

    assert_eq!(1, state.graphs().len());
    let l_graph = state.graphs()[0].lock();

    let mut hyperedge_count = 0usize;
    for segment in hyperedge_segments(&l_graph) {
        let segment_edges: Vec<LEdgeRef> = segment.lock().edges.clone();
        let port = segment_edges[0]
            .lock()
            .source()
            .expect("segment edge source port");

        let connected: Vec<LEdgeRef> = port.lock().connected_edges();
        let expected_edges: Vec<LEdgeRef> = connected
            .into_iter()
            .filter(|edge| segment_edges.iter().any(|se| Arc::ptr_eq(se, edge)))
            .collect();

        assert_eq!(segment_edges.len(), expected_edges.len());
        assert!(Arc::ptr_eq(&expected_edges[0], &segment_edges[0]));
        for (exp, act) in expected_edges.iter().zip(segment_edges.iter()) {
            assert!(Arc::ptr_eq(exp, act));
        }
        hyperedge_count += 1;
    }

    // The upward and the downward edges each form a hyperedge.
    assert_eq!(2, hyperedge_count);
}
