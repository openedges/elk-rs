use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::util::java_math::{java_max, java_min};
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;

use crate::org::eclipse::elk::alg::layered::graph::{LGraph, NodeType as LNodeType};
use crate::org::eclipse::elk::alg::layered::options::InternalProperties;
use crate::org::eclipse::elk::alg::layered::options::{
    GraphProperties, InLayerConstraint, LayerConstraint, LayeredOptions,
};

/// Interactive layout processor that assigns reasonable positions to external port dummy nodes.
///
/// For interactive layout (using InteractiveCycleBreaker or InteractiveLayerer), dummy nodes
/// such as external port dummies need positions assigned up front. This processor positions
/// them appropriately - e.g., westward external ports are positioned left of all other nodes.
///
/// Based on Java's InteractiveExternalPortPositioner.
pub struct InteractiveExternalPortPositioner;

impl ILayoutProcessor<LGraph> for InteractiveExternalPortPositioner {
    fn process(&mut self, graph: &mut LGraph, _monitor: &mut dyn IElkProgressMonitor) {
        // If the graph does not contain any external ports, nothing to do
        if !graph
            .get_property(InternalProperties::GRAPH_PROPERTIES)
            .map(|gp| gp.contains(&GraphProperties::ExternalPorts))
            .unwrap_or(false)
        {
            return;
        }

        // Find the minimum and maximum x and y coordinates of normal nodes
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let nodes = graph.layerless_nodes();
        for node_ref in nodes {
            {
                let mut node = node_ref.lock();
                if node.node_type() == LNodeType::Normal {
                    let pos = *node.shape().position();
                    let size = *node.shape().size();
                    let margins = node.get_property(CoreOptions::MARGINS).unwrap_or_default();
                    min_x = java_min(min_x, pos.x - margins.left);
                    max_x = java_max(max_x, pos.x + size.x + margins.right);
                    min_y = java_min(min_y, pos.y - margins.top);
                    max_y = java_max(max_y, pos.y + size.y + margins.bottom);
                }
            }
        }

        // Arbitrary spacing value to separate external port dummies from other nodes
        const ARBITRARY_SPACING: f64 = 10.0;

        // Assign reasonable coordinates to external port dummies
        //
        // Helpers may revisit this node through its edges. Release the node
        // guard before walking connections, then reacquire it to write coordinates.
        let nodes = graph.layerless_nodes().clone();
        for node_ref in &nodes {
            let (node_type, layer_constraint, in_layer_constraint) = {
                let node = node_ref.lock();
                (
                    node.node_type(),
                    node.get_property(LayeredOptions::LAYERING_LAYER_CONSTRAINT),
                    node.get_property(InternalProperties::IN_LAYER_CONSTRAINT),
                )
            };
            match node_type {
                LNodeType::Normal => continue,
                LNodeType::ExternalPort => {}
                other => panic!(
                    "The node type {} is not supported by the class org.eclipse.elk.alg.layered.intermediate.InteractiveExternalPortPositioner",
                    other.name()
                ),
            }

            // Java checks the constraints in this order and stops at the first that applies.
            // The helpers run with no guard held: each of them walks the node's own edges and
            // locks whatever it finds, including, legitimately, the node itself.
            if layer_constraint == Some(LayerConstraint::FirstSeparate) {
                // WEST port: left of all nodes.
                let y = Self::find_y_from_targets(node_ref);
                let mut node = node_ref.lock();
                node.shape().position().x = min_x - ARBITRARY_SPACING;
                if let Some(y) = y {
                    node.shape().position().y = y;
                }
            } else if layer_constraint == Some(LayerConstraint::LastSeparate) {
                // EAST port: right of all nodes.
                let y = Self::find_y_from_sources(node_ref);
                let mut node = node_ref.lock();
                node.shape().position().x = max_x + ARBITRARY_SPACING;
                if let Some(y) = y {
                    node.shape().position().y = y;
                }
            } else if let Some(
                in_layer_constraint @ (InLayerConstraint::Top | InLayerConstraint::Bottom),
            ) = in_layer_constraint
            {
                // NORTH or SOUTH port.
                let x = Self::find_north_south_x(node_ref);
                let mut node = node_ref.lock();
                if let Some(x) = x {
                    node.shape().position().x = x + ARBITRARY_SPACING;
                }
                node.shape().position().y = if in_layer_constraint == InLayerConstraint::Top {
                    min_y - ARBITRARY_SPACING
                } else {
                    max_y + ARBITRARY_SPACING
                };
            }
        }
    }
}

impl InteractiveExternalPortPositioner {
    /// Y coordinate for a WEST port (Java `findYCoordinate(node, e -> e.getTarget().getNode())`).
    fn find_y_from_targets(
        node_ref: &crate::org::eclipse::elk::alg::layered::graph::LNodeRef,
    ) -> Option<f64> {
        Self::find_y_coordinate(node_ref, |edge| {
            edge.lock().target().and_then(|port| port.lock().node())
        })
    }

    /// Y coordinate for an EAST port (Java `findYCoordinate(node, e -> e.getSource().getNode())`).
    fn find_y_from_sources(
        node_ref: &crate::org::eclipse::elk::alg::layered::graph::LNodeRef,
    ) -> Option<f64> {
        Self::find_y_coordinate(node_ref, |edge| {
            edge.lock().source().and_then(|port| port.lock().node())
        })
    }

    /// Java `findYCoordinate`: the vertical centre of the node at the given end of the first
    /// edge of the dummy. Java visits the incoming edges of a port before its outgoing ones, so
    /// for an edge that ends at the dummy the node is the dummy itself.
    fn find_y_coordinate(
        node_ref: &crate::org::eclipse::elk::alg::layered::graph::LNodeRef,
        other_node: impl Fn(
            &crate::org::eclipse::elk::alg::layered::graph::LEdgeRef,
        ) -> Option<crate::org::eclipse::elk::alg::layered::graph::LNodeRef>,
    ) -> Option<f64> {
        let edges = node_ref.lock().connected_edges();
        let other = other_node(edges.first()?)?;
        let mut other = other.lock();
        let pos = *other.shape().position();
        let size = *other.shape().size();
        Some(pos.y + size.y / 2.0)
    }

    /// Java `findNorthSouthPortXCoordinate`: the left border of the targets of the dummy's port,
    /// or else the right border of its sources.
    fn find_north_south_x(
        node_ref: &crate::org::eclipse::elk::alg::layered::graph::LNodeRef,
    ) -> Option<f64> {
        let port_ref = node_ref.lock().ports().first().cloned()?;
        let (outgoing, incoming) = {
            let port = port_ref.lock();
            (port.outgoing_edges().clone(), port.incoming_edges().clone())
        };
        if !outgoing.is_empty() && !incoming.is_empty() {
            panic!(
                "Interactive layout does not support NORTH/SOUTH ports with incoming _and_ outgoing edges."
            );
        }

        if !outgoing.is_empty() {
            let mut min = f64::INFINITY;
            for edge_ref in outgoing {
                let target_node = edge_ref
                    .lock()
                    .target()
                    .and_then(|port| port.lock().node())
                    .expect("edge target node");
                let mut node = target_node.lock();
                let x = node.shape().position().x;
                let margins = node.get_property(CoreOptions::MARGINS).unwrap_or_default();
                min = java_min(min, x - margins.left);
            }
            return Some(min);
        }

        if !incoming.is_empty() {
            let mut max = f64::NEG_INFINITY;
            for edge_ref in incoming {
                let source_node = edge_ref
                    .lock()
                    .source()
                    .and_then(|port| port.lock().node())
                    .expect("edge source node");
                let mut node = source_node.lock();
                let x = node.shape().position().x;
                let width = node.shape().size().x;
                let margins = node.get_property(CoreOptions::MARGINS).unwrap_or_default();
                max = java_max(max, x + width + margins.right);
            }
            return Some(max);
        }
        None
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use crate::org::eclipse::elk::alg::layered::graph::{LEdge, LGraphRef, LNode, LNodeRef, LPort};
    use org_eclipse_elk_core::org::eclipse::elk::core::util::{EnumSet, NullElkProgressMonitor};
    use std::sync::mpsc;
    use std::time::Duration;

    fn bounded(run: impl FnOnce() + Send + 'static) {
        let (send, receive) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            run();
            send.send(()).unwrap();
        });
        receive
            .recv_timeout(Duration::from_secs(5))
            .expect("external port positioning must not deadlock");
        worker.join().unwrap();
    }

    fn node(graph: &LGraphRef, external: bool) -> LNodeRef {
        let node = LNode::new(graph);
        {
            let mut n = node.lock();
            n.set_node_type(if external {
                LNodeType::ExternalPort
            } else {
                LNodeType::Normal
            });
            n.shape().position().x = 100.0;
            n.shape().position().y = 200.0;
            n.shape().size().x = 40.0;
            n.shape().size().y = 20.0;
        }
        graph.lock().layerless_nodes_mut().push(node.clone());
        node
    }

    fn graph() -> LGraphRef {
        crate::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout();
        let graph = LGraph::new();
        graph.lock().set_property(
            InternalProperties::GRAPH_PROPERTIES,
            Some(EnumSet::of(&[GraphProperties::ExternalPorts])),
        );
        graph
    }

    fn connect(source: &LNodeRef, target: &LNodeRef) {
        let sp = LPort::new();
        let tp = LPort::new();
        LPort::set_node(&sp, Some(source.clone()));
        LPort::set_node(&tp, Some(target.clone()));
        let edge = LEdge::new();
        LEdge::set_source(&edge, Some(sp));
        LEdge::set_target(&edge, Some(tp));
    }

    #[test]
    fn interactive_external_ports_preserve_all_four_side_coordinates() {
        bounded(|| {
            for side in 0..4 {
                let graph = graph();
                let normal = node(&graph, false);
                let external = node(&graph, true);
                let expected = match side {
                    0 => {
                        external.lock().set_property(
                            LayeredOptions::LAYERING_LAYER_CONSTRAINT,
                            Some(LayerConstraint::FirstSeparate),
                        );
                        connect(&external, &normal);
                        (90.0, 210.0)
                    }
                    1 => {
                        external.lock().set_property(
                            LayeredOptions::LAYERING_LAYER_CONSTRAINT,
                            Some(LayerConstraint::LastSeparate),
                        );
                        connect(&normal, &external);
                        (150.0, 210.0)
                    }
                    2 => {
                        external.lock().set_property(
                            InternalProperties::IN_LAYER_CONSTRAINT,
                            Some(InLayerConstraint::Top),
                        );
                        connect(&external, &normal);
                        (110.0, 190.0)
                    }
                    _ => {
                        external.lock().set_property(
                            InternalProperties::IN_LAYER_CONSTRAINT,
                            Some(InLayerConstraint::Bottom),
                        );
                        connect(&normal, &external);
                        (150.0, 230.0)
                    }
                };
                InteractiveExternalPortPositioner
                    .process(&mut graph.lock(), &mut NullElkProgressMonitor);
                let mut external = external.lock();
                let pos = external.shape().position();
                assert_eq!((pos.x, pos.y), expected, "side={side}");
            }
        });
    }

    #[test]
    fn external_port_helpers_allow_edges_back_to_the_same_node() {
        bounded(|| {
            let graph = graph();
            let external = node(&graph, true);
            connect(&external, &external);
            assert_eq!(
                InteractiveExternalPortPositioner::find_y_from_targets(&external),
                Some(210.0)
            );
            assert_eq!(
                InteractiveExternalPortPositioner::find_y_from_sources(&external),
                Some(210.0)
            );
            assert_eq!(
                InteractiveExternalPortPositioner::find_north_south_x(&external),
                Some(100.0)
            );
            let disconnected = node(&graph, true);
            assert_eq!(
                InteractiveExternalPortPositioner::find_y_from_targets(&disconnected),
                None
            );
            assert_eq!(
                InteractiveExternalPortPositioner::find_y_from_sources(&disconnected),
                None
            );
            assert_eq!(
                InteractiveExternalPortPositioner::find_north_south_x(&disconnected),
                None
            );
        });
    }
}
