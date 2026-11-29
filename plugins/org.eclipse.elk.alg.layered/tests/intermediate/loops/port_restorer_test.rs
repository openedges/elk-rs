use std::sync::Arc;

use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::graph::{
    LEdge, LGraph, LGraphRef, LNode, LNodeRef, LPort, LPortRef, Layer,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::intermediate::{
    SelfLoopPortRestorer, SelfLoopPreProcessor,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::options::{
    InternalProperties, LayeredOptions, SelfLoopOrderingStrategy,
};
use org_eclipse_elk_core::org::eclipse::elk::core::alg::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_constraints::PortConstraints;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;
use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;

fn build_node(port_count: usize, edges: &[(usize, usize)]) -> (LGraphRef, LNodeRef, Vec<LPortRef>) {
    let graph = LGraph::new();
    let node = LNode::new(&graph);
    {
        let mut node_guard = node.lock();
        node_guard.set_property(
            LayeredOptions::PORT_CONSTRAINTS,
            Some(PortConstraints::FixedSide),
        );
        node_guard.set_property(
            LayeredOptions::EDGE_ROUTING_SELF_LOOP_ORDERING,
            Some(SelfLoopOrderingStrategy::Stacked),
        );
    }
    graph.lock().layerless_nodes_mut().push(node.clone());

    let mut ports = Vec::with_capacity(port_count);
    for _ in 0..port_count {
        let port = LPort::new();
        port.lock().set_side(PortSide::North);
        LPort::set_node(&port, Some(node.clone()));
        ports.push(port);
    }

    for &(src, tgt) in edges {
        let edge = LEdge::new();
        LEdge::set_source(&edge, Some(ports[src].clone()));
        LEdge::set_target(&edge, Some(ports[tgt].clone()));
    }

    (graph, node, ports)
}

fn restore(graph: &LGraphRef, node: &LNodeRef) {
    let mut monitor = BasicProgressMonitor::new();
    {
        let mut graph_guard = graph.lock();
        SelfLoopPreProcessor.process(&mut graph_guard, &mut monitor);
    }

    let sl_holder = node
        .lock()
        .get_property(InternalProperties::SELF_LOOP_HOLDER)
        .expect("self loop holder");
    assert!(sl_holder.lock().are_ports_hidden());
    assert!(node.lock().ports().is_empty());

    let layer = Layer::new(graph);
    graph.lock().layers_mut().push(layer.clone());
    LNode::set_layer(node, Some(layer));
    graph
        .lock()
        .layerless_nodes_mut()
        .retain(|candidate| !Arc::ptr_eq(candidate, node));

    {
        let mut monitor2 = BasicProgressMonitor::new();
        let mut graph_guard = graph.lock();
        SelfLoopPortRestorer.process(&mut graph_guard, &mut monitor2);
    }
}

fn assert_port_order(expected: &[LPortRef], actual: &[LPortRef]) {
    assert_eq!(expected.len(), actual.len());
    for (idx, (exp, act)) in expected.iter().zip(actual.iter()).enumerate() {
        assert!(
            Arc::ptr_eq(exp, act),
            "port mismatch at index {idx}"
        );
    }
}

#[test]
fn test_split_at_first_non_negative_net_flow() {
    // a -> b -> c -> d: net flows -1, 0, 0, 1. The only port with a positive net flow is the last
    // one, so the second group starts at b, the first port with a non-negative net flow.
    let (graph, node, p) = build_node(4, &[(0, 1), (1, 2), (2, 3)]);
    restore(&graph, &node);
    let restored = node.lock().ports().clone();
    assert_port_order(
        &[p[0].clone(), p[3].clone(), p[2].clone(), p[1].clone()],
        &restored,
    );
}

#[test]
fn test_split_at_first_positive_net_flow() {
    // a -> b, a -> c, d -> c: net flows -2, 1, 2, -1, sorted a, d, b, c.
    // The second group starts at b.
    let (graph, node, p) = build_node(4, &[(0, 1), (0, 2), (3, 2)]);
    restore(&graph, &node);
    let restored = node.lock().ports().clone();
    assert_port_order(
        &[p[3].clone(), p[0].clone(), p[2].clone(), p[1].clone()],
        &restored,
    );
}
