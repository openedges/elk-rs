use crate::common::issue_support::{
    create_edge, create_edge_label, create_graph, create_node, create_port, init_layered_options,
    node_bounds, run_recursive_layout, set_edge_property, set_node_property,
};
use org_eclipse_elk_core::org::eclipse::elk::core::math::ElkPadding;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{
    ElkConnectableShapeRef, ElkEdgeRef, ElkNodeRef,
};

const EPSILON: f64 = 1e-6;

fn layout_with_padding(root_padding: f64) -> (ElkNodeRef, ElkEdgeRef) {
    init_layered_options();
    let root = create_graph();
    set_node_property(&root, CoreOptions::PADDING, ElkPadding::with_any(root_padding));

    let node = create_node(&root, 0.0, 0.0);
    set_node_property(&node, CoreOptions::INSIDE_SELF_LOOPS_ACTIVATE, true);

    let p1 = create_port(&node, 0.0, 0.0);
    let p2 = create_port(&node, 0.0, 0.0);
    let edge = create_edge(
        ElkConnectableShapeRef::Port(p1),
        ElkConnectableShapeRef::Port(p2),
    );
    set_edge_property(&edge, CoreOptions::INSIDE_SELF_LOOPS_YO, true);
    create_edge_label(&edge, "1", 7.0, 12.0);

    run_recursive_layout(&root);
    (node, edge)
}

fn local_route(edge: &ElkEdgeRef, node: &ElkNodeRef) -> Vec<f64> {
    let (nx, ny, _, _) = node_bounds(node);
    let sections: Vec<_> = edge.borrow_mut().sections().iter().cloned().collect();
    assert_eq!(1, sections.len(), "The self loop must have one routed section");
    let section = &sections[0];
    let mut s = section.borrow_mut();
    let mut points = vec![s.start_x() - nx, s.start_y() - ny];
    for bp in s.bend_points().iter() {
        let bp_ref = bp.borrow();
        points.push(bp_ref.x() - nx);
        points.push(bp_ref.y() - ny);
    }
    points.push(s.end_x() - nx);
    points.push(s.end_y() - ny);
    points
}

#[test]
fn issue_1232_label_moves_with_node_when_root_padding_changes() {
    let (baseline, baseline_edge) = layout_with_padding(12.0);
    let (moved, moved_edge) = layout_with_padding(60.0);

    let (bx, by, bw, bh) = node_bounds(&baseline);
    let (mx, my, mw, mh) = node_bounds(&moved);

    assert!(
        mx > bx && my > by,
        "Root padding must move the containing node"
    );
    assert!((bw - mw).abs() <= EPSILON);
    assert!((bh - mh).abs() <= EPSILON);

    let base_route = local_route(&baseline_edge, &baseline);
    let moved_route = local_route(&moved_edge, &moved);
    assert_eq!(base_route.len(), moved_route.len());
    for (a, b) in base_route.iter().zip(moved_route.iter()) {
        assert!((a - b).abs() <= EPSILON, "route mismatch: {a} vs {b}");
    }

    let base_label = baseline_edge.borrow_mut().element().labels().get(0).unwrap();
    let moved_label = moved_edge.borrow_mut().element().labels().get(0).unwrap();
    let (blx, bly) = {
        let mut l = base_label.borrow_mut();
        let s = l.shape();
        (s.x(), s.y())
    };
    let (mlx, mly) = {
        let mut l = moved_label.borrow_mut();
        let s = l.shape();
        (s.x(), s.y())
    };

    assert!(
        ((blx - bx) - (mlx - mx)).abs() <= EPSILON,
        "Moving the node must preserve local label x: {} vs {}",
        blx - bx,
        mlx - mx
    );
    assert!(
        ((bly - by) - (mly - my)).abs() <= EPSILON,
        "Moving the node must preserve local label y: {} vs {}",
        bly - by,
        mly - my
    );
}
