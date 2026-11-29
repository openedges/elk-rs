use crate::common::issue_support::{
    create_edge, create_graph, create_node, create_port, init_layered_options, port_bounds,
    run_recursive_layout, set_edge_property, set_node_property, set_port_property,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::options::LayeredOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::options::hierarchy_handling::HierarchyHandling;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_constraints::PortConstraints;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{
    ElkConnectableShapeRef, ElkNodeRef, ElkPortRef,
};

fn add_port(node: &ElkNodeRef, side: PortSide, index: i32) -> ElkPortRef {
    let port = create_port(node, 4.0, 4.0);
    set_port_property(&port, LayeredOptions::PORT_SIDE, side);
    set_port_property(&port, LayeredOptions::PORT_INDEX, index);
    port
}

fn set_port_location(port: &ElkPortRef, x: f64, y: f64) {
    port.borrow_mut().connectable().shape().set_location(x, y);
}

fn clear_port_index(port: &ElkPortRef) {
    port.borrow_mut()
        .connectable()
        .shape()
        .graph_element()
        .properties_mut()
        .set_property::<i32>(LayeredOptions::PORT_INDEX, None);
}

fn port_side(port: &ElkPortRef) -> Option<PortSide> {
    port.borrow_mut()
        .connectable()
        .shape()
        .graph_element()
        .properties()
        .get_property(LayeredOptions::PORT_SIDE)
}

fn run_case(hierarchy_handling: HierarchyHandling, inside_loop: bool, explicit_indices: bool) {
    init_layered_options();
    let graph = create_graph();
    set_node_property(&graph, LayeredOptions::HIERARCHY_HANDLING, hierarchy_handling);

    let closure = create_node(&graph, 100.0, 100.0);
    set_node_property(
        &closure,
        CoreOptions::ALGORITHM,
        LayeredOptions::ALGORITHM_ID.to_string(),
    );
    set_node_property(
        &closure,
        LayeredOptions::PORT_CONSTRAINTS,
        PortConstraints::FixedOrder,
    );
    set_node_property(&closure, CoreOptions::INSIDE_SELF_LOOPS_ACTIVATE, true);

    // Indices run clockwise: WEST ports appear in reverse index order from top to bottom.
    let w3 = add_port(&closure, PortSide::West, 0);
    let w2 = add_port(&closure, PortSide::West, 1);
    let w1 = add_port(&closure, PortSide::West, 2);
    let e1 = add_port(&closure, PortSide::East, 3);
    let e2 = add_port(&closure, PortSide::East, 4);
    let e3 = add_port(&closure, PortSide::East, 5);

    if !explicit_indices {
        set_port_location(&w1, -4.0, 20.0);
        set_port_location(&w2, -4.0, 40.0);
        set_port_location(&w3, -4.0, 60.0);
        set_port_location(&e1, 100.0, 20.0);
        set_port_location(&e2, 100.0, 40.0);
        set_port_location(&e3, 100.0, 60.0);
        for p in [&w3, &w2, &w1, &e1, &e2, &e3] {
            clear_port_index(p);
        }
    }

    if inside_loop {
        let edge = create_edge(
            ElkConnectableShapeRef::Port(w1.clone()),
            ElkConnectableShapeRef::Port(e3.clone()),
        );
        set_edge_property(&edge, CoreOptions::INSIDE_SELF_LOOPS_YO, true);
    }

    run_recursive_layout(&graph);

    let (_, w1_y, _, _) = port_bounds(&w1);
    let (_, w2_y, _, _) = port_bounds(&w2);
    let (_, w3_y, _, _) = port_bounds(&w3);
    let (_, e1_y, _, _) = port_bounds(&e1);
    let (_, e2_y, _, _) = port_bounds(&e2);
    let (_, e3_y, _, _) = port_bounds(&e3);

    assert!(
        w1_y < w2_y && w2_y < w3_y,
        "WEST ports must retain their order ({hierarchy_handling:?}, inside={inside_loop}, indices={explicit_indices}): w1={w1_y}, w2={w2_y}, w3={w3_y}"
    );
    assert!(
        e1_y < e2_y && e2_y < e3_y,
        "EAST ports must retain their order ({hierarchy_handling:?}, inside={inside_loop}, indices={explicit_indices}): e1={e1_y}, e2={e2_y}, e3={e3_y}"
    );
    for p in [&w1, &w2, &w3] {
        assert_eq!(port_side(p), Some(PortSide::West));
    }
    for p in [&e1, &e2, &e3] {
        assert_eq!(port_side(p), Some(PortSide::East));
    }
}

#[test]
fn issue_1230_fixed_port_order_with_indices() {
    for hierarchy in [
        HierarchyHandling::IncludeChildren,
        HierarchyHandling::SeparateChildren,
    ] {
        for inside_loop in [true, false] {
            run_case(hierarchy, inside_loop, true);
        }
    }
}

#[test]
fn issue_1230_fixed_port_order_without_indices() {
    for hierarchy in [
        HierarchyHandling::IncludeChildren,
        HierarchyHandling::SeparateChildren,
    ] {
        for inside_loop in [true, false] {
            run_case(hierarchy, inside_loop, false);
        }
    }
}
