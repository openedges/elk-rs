use std::collections::HashSet;
use std::sync::Arc;

use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::graph::{
    LEdge, LEdgeRef, LGraph, LNode, LNodeRef, LPort, LPortRef,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::intermediate::loops::routing::RoutingDirector;
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::intermediate::loops::{
    SelfLoopHolder, SelfLoopType,
};
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;

fn add_port(node: &LNodeRef, side: PortSide) -> LPortRef {
    let port = LPort::new();
    port.lock().set_side(side);
    LPort::set_node(&port, Some(node.clone()));
    port
}

fn add_edge(source: &LPortRef, target: &LPortRef) -> LEdgeRef {
    let edge = LEdge::new();
    LEdge::set_source(&edge, Some(source.clone()));
    LEdge::set_target(&edge, Some(target.clone()));
    edge
}

#[test]
fn test_opposing_two_side_loop_uses_deterministic_side_order() {
    // Run several times with both edge directions (east->west and west->east) so hash iteration
    // order cannot accidentally mask non-determinism.
    for reverse_edge in [false, true] {
        for _ in 0..8 {
            let graph = LGraph::new();
            let node = LNode::new(&graph);
            graph.lock().layerless_nodes_mut().push(node.clone());

            // One port on each side in default clockwise order -> equal penalties for both
            // opposing east-west loop routes.
            let _north = add_port(&node, PortSide::North);
            let east_port = add_port(&node, PortSide::East);
            let _south = add_port(&node, PortSide::South);
            let west_port = add_port(&node, PortSide::West);

            if reverse_edge {
                let _ = add_edge(&west_port, &east_port);
            } else {
                let _ = add_edge(&east_port, &west_port);
            }

            let sl_holder = SelfLoopHolder::install(&node);
            let sl_loop = sl_holder.lock().sl_hyper_loops()[0].clone();
            sl_loop.lock().compute_ports_per_side();

            RoutingDirector.determine_loop_routes(&sl_holder);

            let loop_guard = sl_loop.lock();
            let leftmost = loop_guard
                .leftmost_port()
                .expect("leftmost port")
                .lock()
                .l_port()
                .clone();
            let rightmost = loop_guard
                .rightmost_port()
                .expect("rightmost port")
                .lock()
                .l_port()
                .clone();
            assert!(Arc::ptr_eq(&east_port, &leftmost));
            assert!(Arc::ptr_eq(&west_port, &rightmost));

            let expected_sides: HashSet<PortSide> =
                [PortSide::East, PortSide::South, PortSide::West]
                    .into_iter()
                    .collect();
            assert_eq!(loop_guard.occupied_port_sides(), &expected_sides);
        }
    }
}

#[test]
fn test_self_loop_type_of_port_sides() {
    let sides = |sides: &[PortSide]| sides.iter().copied().collect::<HashSet<_>>();
    assert_eq!(
        SelfLoopType::from_port_sides(&sides(&[PortSide::North])),
        Some(SelfLoopType::OneSide)
    );
    assert_eq!(
        SelfLoopType::from_port_sides(&sides(&[PortSide::North, PortSide::South])),
        Some(SelfLoopType::TwoSidesOpposing)
    );
    assert_eq!(
        SelfLoopType::from_port_sides(&sides(&[PortSide::North, PortSide::East])),
        Some(SelfLoopType::TwoSidesCorner)
    );
}

#[test]
#[should_panic(expected = "Port sides must not contain UNDEFINED")]
fn test_self_loop_between_ports_without_side_fails_like_java() {
    // Java SelfHyperLoop.computePortsPerSide keeps a port without a side, and
    // SelfLoopType.fromPortSides throws an IllegalArgumentException.
    let graph = LGraph::new();
    let node = LNode::new(&graph);
    graph.lock().layerless_nodes_mut().push(node.clone());
    let first = add_port(&node, PortSide::Undefined);
    let second = add_port(&node, PortSide::Undefined);
    let _ = add_edge(&first, &second);

    let sl_holder = SelfLoopHolder::install(&node);
    let sl_loop = sl_holder.lock().sl_hyper_loops()[0].clone();
    sl_loop.lock().compute_ports_per_side();
}
