use std::sync::Arc;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::elk_mutex::Mutex;

use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::graph::{
    LEdge, LGraph, LLabel, LNode, LPort,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::intermediate::loops::routing::{
    LabelPlacer, RoutingDirector,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::intermediate::loops::{
    Alignment, SelfHyperLoopRef, SelfLoopHolder, SelfLoopType,
};
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;

fn place_label(sides: &[PortSide], connected_ports: &[usize]) -> SelfHyperLoopRef {
    let graph = LGraph::new();
    let node = LNode::new(&graph);
    graph.lock().layerless_nodes_mut().push(node.clone());

    let mut ports = Vec::with_capacity(sides.len());
    for &side in sides {
        let port = LPort::new();
        port.lock().set_side(side);
        LPort::set_node(&port, Some(node.clone()));
        ports.push(port);
    }

    for i in 1..connected_ports.len() {
        let edge = LEdge::new();
        LEdge::set_source(&edge, Some(ports[connected_ports[i - 1]].clone()));
        LEdge::set_target(&edge, Some(ports[connected_ports[i]].clone()));
    }

    let labelled_edge = ports[connected_ports[0]].lock().outgoing_edges()[0].clone();
    labelled_edge
        .lock()
        .labels_mut()
        .push(Arc::new(Mutex::new(LLabel::with_text("label"))));

    let sl_holder = SelfLoopHolder::install(&node);
    let sl_loop = sl_holder.lock().sl_hyper_loops()[0].clone();
    {
        let mut loop_guard = sl_loop.lock();
        loop_guard.compute_ports_per_side();
        assert_eq!(Some(SelfLoopType::FourSides), loop_guard.self_loop_type());
    }

    RoutingDirector.determine_loop_routes(&sl_holder);
    LabelPlacer.place_labels(&sl_holder, 0.0, None);
    sl_loop
}

fn assert_loop(
    sl_loop: &SelfHyperLoopRef,
    leftmost_side: PortSide,
    rightmost_side: PortSide,
    label_side: PortSide,
) {
    let loop_guard = sl_loop.lock();
    let actual_left = loop_guard
        .leftmost_port()
        .expect("leftmost port")
        .lock()
        .l_port()
        .lock()
        .side();
    let actual_right = loop_guard
        .rightmost_port()
        .expect("rightmost port")
        .lock()
        .l_port()
        .lock()
        .side();
    assert_eq!(leftmost_side, actual_left);
    assert_eq!(rightmost_side, actual_right);

    let sl_labels = loop_guard.sl_labels().expect("sl_labels");
    assert_eq!(label_side, sl_labels.side());
    assert_eq!(Alignment::Center, sl_labels.alignment());
}

#[test]
fn test_four_sides_loop_ending_on_northern_side() {
    let sl_loop = place_label(
        &[
            PortSide::North,
            PortSide::North,
            PortSide::East,
            PortSide::South,
            PortSide::West,
        ],
        &[0, 2, 3, 4],
    );
    assert_loop(&sl_loop, PortSide::East, PortSide::North, PortSide::South);
}

#[test]
fn test_four_sides_loop_starting_on_northern_side() {
    let sl_loop = place_label(
        &[
            PortSide::North,
            PortSide::East,
            PortSide::South,
            PortSide::West,
            PortSide::West,
        ],
        &[0, 1, 2, 3],
    );
    assert_loop(&sl_loop, PortSide::North, PortSide::West, PortSide::South);
}

#[test]
fn test_four_sides_loop_covering_northern_side() {
    let sl_loop = place_label(
        &[
            PortSide::North,
            PortSide::East,
            PortSide::East,
            PortSide::South,
            PortSide::West,
        ],
        &[0, 1, 3, 4],
    );
    assert_loop(&sl_loop, PortSide::South, PortSide::East, PortSide::North);
}
