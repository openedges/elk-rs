use std::sync::Arc;

use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::graph::{
    LEdge, LEdgeRef, LGraph, LGraphRef, LLabel, LLabelRef, LNode, LNodeRef, LPort, LPortRef, Layer,
    LayerRef, NodeType,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::intermediate::InvertedPortProcessor;
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::options::{
    InternalProperties, LayeredOptions,
};
use org_eclipse_elk_core::org::eclipse::elk::core::options::edge_label_placement::EdgeLabelPlacement;
use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_constraints::PortConstraints;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;
use org_eclipse_elk_core::org::eclipse::elk::core::util::NullElkProgressMonitor;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::elk_mutex::Mutex;

fn graph_with_layers(count: usize) -> (LGraphRef, Vec<LayerRef>) {
    let graph = LGraph::new();
    let mut layers = Vec::with_capacity(count);
    {
        let mut graph_guard = graph.lock();        for _ in 0..count {
            let layer = Layer::new(&graph);
            graph_guard.layers_mut().push(layer.clone());
            layers.push(layer);
        }
    }
    (graph, layers)
}

fn add_node(graph: &LGraphRef, layer: &LayerRef, constraints: PortConstraints) -> LNodeRef {
    let node = LNode::new(graph);
    {
        let mut node_guard = node.lock();        node_guard.set_property(LayeredOptions::PORT_CONSTRAINTS, Some(constraints));
    }
    LNode::set_layer(&node, Some(layer.clone()));
    node
}

fn add_port(node: &LNodeRef, side: PortSide) -> LPortRef {
    let port = LPort::new();
    {
        let mut guard = port.lock();
        guard.set_side(side);
    }
    LPort::set_node(&port, Some(node.clone()));
    port
}

fn connect(source: &LPortRef, target: &LPortRef) -> LEdgeRef {
    let edge = LEdge::new();
    LEdge::set_source(&edge, Some(source.clone()));
    LEdge::set_target(&edge, Some(target.clone()));
    edge
}

fn run_processor(graph: &LGraphRef) {
    let mut processor = InvertedPortProcessor;
    let mut monitor = NullElkProgressMonitor;
    let mut graph_guard = graph.lock();    processor.process(&mut graph_guard, &mut monitor);
}

#[test]
fn inverted_port_processor_inserts_dummy_for_inverted_ports() {
    let (graph, layers) = graph_with_layers(2);
    let left_layer = layers[0].clone();
    let right_layer = layers[1].clone();

    let west_source_node = add_node(&graph, &left_layer, PortConstraints::FixedSide);
    let west_source = add_port(&west_source_node, PortSide::West);
    let west_target_node = add_node(&graph, &right_layer, PortConstraints::FixedSide);
    let west_target = add_port(&west_target_node, PortSide::West);
    connect(&west_source, &west_target);

    let east_source_node = add_node(&graph, &left_layer, PortConstraints::FixedSide);
    let east_source = add_port(&east_source_node, PortSide::East);
    let east_target_node = add_node(&graph, &right_layer, PortConstraints::FixedSide);
    let east_target = add_port(&east_target_node, PortSide::East);
    connect(&east_source, &east_target);

    run_processor(&graph);

    let west_first_edge = west_source
        .lock()
        
        .outgoing_edges()
        .first()
        .cloned()
        .expect("west source edge");
    let west_dummy = west_first_edge
        .lock()
        
        .target()
        .and_then(|port| port.lock().node())
        .expect("west dummy node");
    let west_dummy_type = west_dummy.lock().node_type();
    let west_dummy_layer = west_dummy
        .lock()
        
        .layer()
        .expect("west dummy layer");
    assert_eq!(west_dummy_type, NodeType::LongEdge);
    assert!(Arc::ptr_eq(&west_dummy_layer, &left_layer));

    let east_first_edge = east_target
        .lock()
        
        .incoming_edges()
        .first()
        .cloned()
        .expect("east target edge");
    let east_dummy = east_first_edge
        .lock()
        
        .source()
        .and_then(|port| port.lock().node())
        .expect("east dummy node");
    let east_dummy_type = east_dummy.lock().node_type();
    let east_dummy_layer = east_dummy
        .lock()
        
        .layer()
        .expect("east dummy layer");
    assert_eq!(east_dummy_type, NodeType::LongEdge);
    assert!(Arc::ptr_eq(&east_dummy_layer, &right_layer));
}

#[test]
fn inverted_port_processor_ignores_self_loop() {
    let (graph, layers) = graph_with_layers(1);
    let layer = layers[0].clone();
    let node = add_node(&graph, &layer, PortConstraints::FixedSide);
    let west = add_port(&node, PortSide::West);
    let east = add_port(&node, PortSide::East);
    connect(&west, &east);

    run_processor(&graph);

    let nodes = layer.lock().nodes().clone();
    assert_eq!(nodes.len(), 1);
    assert_eq!(
        nodes[0].lock().node_type(),
        NodeType::Normal
    );
}

fn dummy_of(edge: &LEdgeRef, at_target: bool) -> LNodeRef {
    let port = if at_target {
        edge.lock().target()
    } else {
        edge.lock().source()
    };
    port.and_then(|port| port.lock().node()).expect("dummy node")
}

fn assert_long_edge_ends(dummy: &LNodeRef, source: &LPortRef, target: &LPortRef) {
    let (long_edge_source, long_edge_target) = {
        let dummy_guard = dummy.lock();
        (
            dummy_guard.get_property(InternalProperties::LONG_EDGE_SOURCE),
            dummy_guard.get_property(InternalProperties::LONG_EDGE_TARGET),
        )
    };
    assert!(Arc::ptr_eq(
        &long_edge_source.expect("LONG_EDGE_SOURCE"),
        source
    ));
    assert!(Arc::ptr_eq(
        &long_edge_target.expect("LONG_EDGE_TARGET"),
        target
    ));
}

#[test]
fn inverted_port_processor_sets_long_edge_source_and_target() {
    // Java setLongEdgeSourceAndTarget: the HyperedgeDummyMerger needs both properties.
    let (graph, layers) = graph_with_layers(2);
    let left_layer = layers[0].clone();
    let right_layer = layers[1].clone();

    let west_source_node = add_node(&graph, &left_layer, PortConstraints::FixedSide);
    let west_source = add_port(&west_source_node, PortSide::West);
    let west_target_node = add_node(&graph, &right_layer, PortConstraints::FixedSide);
    let west_target = add_port(&west_target_node, PortSide::West);
    let west_edge = connect(&west_source, &west_target);

    let east_source_node = add_node(&graph, &left_layer, PortConstraints::FixedSide);
    let east_source = add_port(&east_source_node, PortSide::East);
    let east_target_node = add_node(&graph, &right_layer, PortConstraints::FixedSide);
    let east_target = add_port(&east_target_node, PortSide::East);
    let east_edge = connect(&east_source, &east_target);

    run_processor(&graph);

    // Both edges now end at the input port of their dummy.
    assert_long_edge_ends(&dummy_of(&west_edge, true), &west_source, &west_target);
    assert_long_edge_ends(&dummy_of(&east_edge, true), &east_source, &east_target);
}

#[test]
fn inverted_port_processor_moves_head_labels_and_remembers_their_edge() {
    let (graph, layers) = graph_with_layers(2);
    let source_node = add_node(&graph, &layers[0], PortConstraints::FixedSide);
    let source = add_port(&source_node, PortSide::East);
    let target_node = add_node(&graph, &layers[1], PortConstraints::FixedSide);
    let target = add_port(&target_node, PortSide::East);
    let edge = connect(&source, &target);

    let head_label: LLabelRef = Arc::new(Mutex::new(LLabel::with_text("head")));
    head_label.lock().set_property(
        LayeredOptions::EDGE_LABELS_PLACEMENT,
        Some(EdgeLabelPlacement::Head),
    );
    let center_label: LLabelRef = Arc::new(Mutex::new(LLabel::with_text("center")));
    {
        let mut edge_guard = edge.lock();
        edge_guard.labels_mut().push(head_label.clone());
        edge_guard.labels_mut().push(center_label.clone());
    }

    run_processor(&graph);

    // The centre label stays, the head label goes to the edge that ends at the port.
    let edge_labels = edge.lock().labels().clone();
    assert_eq!(edge_labels.len(), 1);
    assert!(Arc::ptr_eq(&edge_labels[0], &center_label));

    let dummy_edge = target
        .lock()
        .incoming_edges()
        .first()
        .cloned()
        .expect("dummy edge");
    assert!(!Arc::ptr_eq(&dummy_edge, &edge));
    let dummy_edge_labels = dummy_edge.lock().labels().clone();
    assert_eq!(dummy_edge_labels.len(), 1);
    assert!(Arc::ptr_eq(&dummy_edge_labels[0], &head_label));

    let end_label_edge = head_label
        .lock()
        .get_property(InternalProperties::END_LABEL_EDGE)
        .and_then(|edge| edge.upgrade())
        .expect("END_LABEL_EDGE");
    assert!(Arc::ptr_eq(&end_label_edge, &edge));
}
