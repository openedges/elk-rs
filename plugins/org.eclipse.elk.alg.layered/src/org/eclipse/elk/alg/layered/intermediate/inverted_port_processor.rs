use std::sync::Arc;
use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::math::kvector_chain::KVectorChain;
use org_eclipse_elk_core::org::eclipse::elk::core::options::edge_label_placement::EdgeLabelPlacement;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_constraints::PortConstraints;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;

use crate::org::eclipse::elk::alg::layered::graph::{
    LEdge, LEdgeRef, LGraph, LNode, LNodeRef, LPort, LPortRef, LayerRef, NodeType,
};
use crate::org::eclipse::elk::alg::layered::options::{
    InternalProperties, LayeredOptions, Origin, PortType,
};

pub struct InvertedPortProcessor;

impl ILayoutProcessor<LGraph> for InvertedPortProcessor {
    fn process(&mut self, layered_graph: &mut LGraph, monitor: &mut dyn IElkProgressMonitor) {
        monitor.begin("Inverted port preprocessing", 1.0);

        let layers = layered_graph.layers().clone();
        for layer in layers {
            let nodes = layer
                .lock().nodes().clone();

            for node in nodes {
                let skip = {
                    let mut node_guard = node.lock();
                    node_guard.node_type() != NodeType::Normal
                        || !node_guard
                            .shape()
                            .graph_element()
                            .properties()
                            .has_property(LayeredOptions::PORT_CONSTRAINTS)
                        || !node_guard
                            .get_property(LayeredOptions::PORT_CONSTRAINTS)
                            .unwrap_or(PortConstraints::Undefined)
                            .is_side_fixed()
                };
                if skip {
                    continue;
                }

                let east_input_ports = node
                    .lock()
                    .ports_by_type_and_side(PortType::Input, PortSide::East);
                for east_port in east_input_ports {
                    let incoming = east_port
                        .lock().incoming_edges().clone();
                    for edge in incoming {
                        create_east_port_side_dummy(&layer, &east_port, &edge);
                    }
                }

                let west_output_ports = node
                    .lock()
                    .ports_by_type_and_side(PortType::Output, PortSide::West);
                for west_port in west_output_ports {
                    let outgoing = west_port
                        .lock().outgoing_edges().clone();
                    for edge in outgoing {
                        create_west_port_side_dummy(&layer, &west_port, &edge);
                    }
                }
            }
        }

        monitor.done();
    }
}

fn create_east_port_side_dummy(layer: &LayerRef, east_port: &LPortRef, edge: &LEdgeRef) {
    let source_node = edge
        .lock().source()
        .and_then(|source| source.lock().node());
    let target_node = east_port
        .lock().node();
    if source_node
        .as_ref()
        .zip(target_node.as_ref())
        .map(|(source, target)| std::sync::Arc::ptr_eq(source, target))
        .unwrap_or(false)
    {
        return;
    }

    let dummy = create_dummy_node(layer, edge);
    let dummy_input = create_dummy_port(&dummy, PortSide::West);
    let dummy_output = create_dummy_port(&dummy, PortSide::East);

    LEdge::set_target(edge, Some(dummy_input.clone()));

    let dummy_edge = LEdge::new();
    {
        let mut dummy_edge_guard = dummy_edge.lock();
        let mut old_edge_guard = edge.lock();
        dummy_edge_guard
            .graph_element()
            .properties_mut()
            .copy_properties(old_edge_guard.graph_element().properties());
        dummy_edge_guard.set_property(LayeredOptions::JUNCTION_POINTS, None::<KVectorChain>);
    }
    LEdge::set_source(&dummy_edge, Some(dummy_output.clone()));
    LEdge::set_target(&dummy_edge, Some(east_port.clone()));

    // Set LONG_EDGE_SOURCE and LONG_EDGE_TARGET properties on the LONG_EDGE dummy
    set_long_edge_source_and_target(&dummy, &dummy_input, &dummy_output);

    // Move head labels from the old edge over to the new one. A label remembers which edge
    // it originally belonged to, unless it already knows.
    move_head_labels(edge, &dummy_edge, false);
}

fn create_west_port_side_dummy(layer: &LayerRef, west_port: &LPortRef, edge: &LEdgeRef) {
    let source_node = west_port
        .lock().node();
    let target_node = edge
        .lock().target()
        .and_then(|target| target.lock().node());
    if source_node
        .as_ref()
        .zip(target_node.as_ref())
        .map(|(source, target)| std::sync::Arc::ptr_eq(source, target))
        .unwrap_or(false)
    {
        return;
    }

    let dummy = create_dummy_node(layer, edge);
    let dummy_input = create_dummy_port(&dummy, PortSide::West);
    let dummy_output = create_dummy_port(&dummy, PortSide::East);

    let original_target = edge.lock().target();
    LEdge::set_target(edge, Some(dummy_input.clone()));

    let dummy_edge = LEdge::new();
    {
        let mut dummy_edge_guard = dummy_edge.lock();
        let mut old_edge_guard = edge.lock();
        dummy_edge_guard
            .graph_element()
            .properties_mut()
            .copy_properties(old_edge_guard.graph_element().properties());
        dummy_edge_guard.set_property(LayeredOptions::JUNCTION_POINTS, None::<KVectorChain>);
    }
    LEdge::set_source(&dummy_edge, Some(dummy_output.clone()));
    LEdge::set_target(&dummy_edge, original_target);

    // Move any head labels over to the new dummy edge. A label remembers which edge it
    // belonged to originally (Java sets the property without looking at an old value).
    move_head_labels(edge, &dummy_edge, true);

    // Set LONG_EDGE_SOURCE and LONG_EDGE_TARGET properties on the LONG_EDGE dummy
    set_long_edge_source_and_target(&dummy, &dummy_input, &dummy_output);
}

/// Sets the `LONG_EDGE_SOURCE` and `LONG_EDGE_TARGET` properties of the given long edge dummy.
/// The `HyperedgeDummyMerger` needs them to work correctly.
fn set_long_edge_source_and_target(
    long_edge_dummy: &LNodeRef,
    dummy_input_port: &LPortRef,
    dummy_output_port: &LPortRef,
) {
    // There's exactly one edge connected to the input and output port
    let source_port = dummy_input_port
        .lock()
        .incoming_edges()
        .first()
        .and_then(|edge| edge.lock().source());
    let source_node = source_port.as_ref().and_then(|port| port.lock().node());
    let target_port = dummy_output_port
        .lock()
        .outgoing_edges()
        .first()
        .and_then(|edge| edge.lock().target());
    let target_node = target_port.as_ref().and_then(|port| port.lock().node());

    // If the source is a LONG_EDGE node, use its LONG_EDGE_SOURCE. Otherwise the source is
    // the original node: use the port.
    let long_edge_source = match source_node {
        Some(node) if node.lock().node_type() == NodeType::LongEdge => {
            node.lock().get_property(InternalProperties::LONG_EDGE_SOURCE)
        }
        _ => source_port,
    };
    // If the target is a LONG_EDGE node, use its LONG_EDGE_TARGET. Otherwise the target is
    // the original node: use the port.
    let long_edge_target = match target_node {
        Some(node) if node.lock().node_type() == NodeType::LongEdge => {
            node.lock().get_property(InternalProperties::LONG_EDGE_TARGET)
        }
        _ => target_port,
    };

    let mut dummy_guard = long_edge_dummy.lock();
    dummy_guard.set_property(InternalProperties::LONG_EDGE_SOURCE, long_edge_source);
    dummy_guard.set_property(InternalProperties::LONG_EDGE_TARGET, long_edge_target);
}

fn create_dummy_node(layer: &LayerRef, origin_edge: &LEdgeRef) -> LNodeRef {
    let graph = layer
        .lock().graph()
        .unwrap_or_default();
    let dummy = LNode::new(&graph);
    {
        let mut dummy_guard = dummy.lock();
        dummy_guard.set_node_type(NodeType::LongEdge);
        dummy_guard.set_property(
            InternalProperties::ORIGIN,
            Some(Origin::LEdge(origin_edge.clone())),
        );
        dummy_guard.set_property(
            LayeredOptions::PORT_CONSTRAINTS,
            Some(PortConstraints::FixedPos),
        );
    }
    LNode::set_layer(&dummy, Some(layer.clone()));
    dummy
}

fn create_dummy_port(dummy: &LNodeRef, side: PortSide) -> LPortRef {
    let port = LPort::new();
    {
        let mut port_guard = port.lock();
        port_guard.set_side(side);
    }
    LPort::set_node(&port, Some(dummy.clone()));
    port
}

/// Moves the head labels of `old_edge` to `new_edge` and sets `END_LABEL_EDGE` of each moved
/// label to `old_edge`. With `overwrite_end_label_edge` unset, a label that already has the
/// property keeps it.
fn move_head_labels(old_edge: &LEdgeRef, new_edge: &LEdgeRef, overwrite_end_label_edge: bool) {
    let labels = old_edge
        .lock().labels().clone();
    for label in labels {
        let placement = {
            let mut label_guard = label.lock();
            if label_guard
                .shape()
                .graph_element()
                .properties()
                .has_property(LayeredOptions::EDGE_LABELS_PLACEMENT)
            {
                label_guard.get_property(LayeredOptions::EDGE_LABELS_PLACEMENT)
            } else {
                None
            }
        }
        .unwrap_or(EdgeLabelPlacement::Center);
        if placement != EdgeLabelPlacement::Head {
            continue;
        }

        {
            let mut old_edge_guard = old_edge.lock();
            old_edge_guard
                .labels_mut()
                .retain(|candidate| !std::sync::Arc::ptr_eq(candidate, &label));
        }
        {
            let mut label_guard = label.lock();
            if overwrite_end_label_edge
                || !label_guard
                    .shape()
                    .graph_element()
                    .properties()
                    .has_property(InternalProperties::END_LABEL_EDGE)
            {
                label_guard.set_property(
                    InternalProperties::END_LABEL_EDGE,
                    Some(Arc::downgrade(old_edge)),
                );
            }
        }
        {
            let mut new_edge_guard = new_edge.lock();
            new_edge_guard.labels_mut().push(label);
        }
    }
}
