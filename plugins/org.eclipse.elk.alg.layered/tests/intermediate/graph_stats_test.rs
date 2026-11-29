use crate::common::issue_support::{
    create_edge, create_edge_label, create_graph, create_node, init_layered_options, node_bounds,
    run_recursive_layout, set_node_property,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::graph::{
    LEdge, LGraph, LGraphRef, LNode, LNodeRef, LPort, Layer, LayerRef, NodeType,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::intermediate::{
    ARDCutIndexHeuristic, CutIndexCalculator, GraphStats, MSDCutIndexHeuristic,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::options::{
    CuttingStrategy, LayeredOptions, ValidifyStrategy, WrappingStrategy,
};
use org_eclipse_elk_graph::org::eclipse::elk::graph::{ElkConnectableShapeRef, ElkNodeRef};

fn add_layer(graph: &LGraphRef) -> LayerRef {
    let layer = Layer::new(graph);
    graph.lock().layers_mut().push(layer.clone());
    layer
}

fn add_node(graph: &LGraphRef, layer: &LayerRef) -> LNodeRef {
    let node = LNode::new(graph);
    LNode::set_layer(&node, Some(layer.clone()));
    node
}

fn add_edge(source: &LNodeRef, target: &LNodeRef) {
    let sp = LPort::new();
    LPort::set_node(&sp, Some(source.clone()));
    let tp = LPort::new();
    LPort::set_node(&tp, Some(target.clone()));
    let edge = LEdge::new();
    LEdge::set_source(&edge, Some(sp));
    LEdge::set_target(&edge, Some(tp));
}

fn path_graph() -> LGraphRef {
    let graph = LGraph::new();
    let l0 = add_layer(&graph);
    let mut prev = add_node(&graph, &l0);
    for _ in 1..5 {
        let l = add_layer(&graph);
        let next = add_node(&graph, &l);
        add_edge(&prev, &next);
        prev = next;
    }
    graph
}

fn diamond_graph() -> LGraphRef {
    let graph = LGraph::new();
    let l0 = add_layer(&graph);
    let a = add_node(&graph, &l0);
    let l1 = add_layer(&graph);
    let b = add_node(&graph, &l1);
    let c = add_node(&graph, &l1);
    let l2 = add_layer(&graph);
    let d = add_node(&graph, &l2);
    let l3 = add_layer(&graph);
    let e = add_node(&graph, &l3);
    let l4 = add_layer(&graph);
    let f = add_node(&graph, &l4);
    add_edge(&a, &b);
    add_edge(&a, &c);
    add_edge(&b, &d);
    add_edge(&c, &d);
    add_edge(&d, &e);
    add_edge(&e, &f);
    graph
}

fn sized_branching_graph(strategy: WrappingStrategy) -> LGraphRef {
    let graph = LGraph::new();
    let l0 = add_layer(&graph);
    let a = add_node(&graph, &l0);
    let l1 = add_layer(&graph);
    let b = add_node(&graph, &l1);
    let c = add_node(&graph, &l1);
    let l2 = add_layer(&graph);
    let d = add_node(&graph, &l2);
    let l3 = add_layer(&graph);
    let e = add_node(&graph, &l3);
    let f = add_node(&graph, &l3);
    let l4 = add_layer(&graph);
    let g = add_node(&graph, &l4);
    add_edge(&a, &b);
    add_edge(&a, &c);
    add_edge(&b, &d);
    add_edge(&c, &d);
    add_edge(&d, &e);
    add_edge(&d, &f);
    add_edge(&e, &g);
    add_edge(&f, &g);

    {
        let mut graph_guard = graph.lock();
        graph_guard.set_property(LayeredOptions::WRAPPING_STRATEGY, Some(strategy));
        graph_guard.set_property(LayeredOptions::ASPECT_RATIO, Some(1.0));
        let layers = graph_guard.layers().clone();
        drop(graph_guard);
        for (i, layer) in layers.iter().enumerate() {
            let nodes = layer.lock().nodes().clone();
            for node in nodes {
                let mut ng = node.lock();
                ng.shape().size().x = if i < 2 || i == 4 { 10.0 } else { 30.0 };
                ng.shape().size().y = 10.0;
            }
        }
    }
    graph
}

fn layout_wrapped_path(forbidden: Option<Vec<i32>>) -> ElkNodeRef {
    init_layered_options();
    let graph = create_graph();
    set_node_property(
        &graph,
        LayeredOptions::WRAPPING_STRATEGY,
        WrappingStrategy::SingleEdge,
    );
    set_node_property(
        &graph,
        LayeredOptions::WRAPPING_CUTTING_STRATEGY,
        CuttingStrategy::Manual,
    );
    set_node_property(&graph, LayeredOptions::WRAPPING_CUTTING_CUTS, vec![3]);
    if let Some(forbidden) = forbidden {
        set_node_property(
            &graph,
            LayeredOptions::WRAPPING_VALIDIFY_FORBIDDEN_INDICES,
            forbidden,
        );
    }

    let mut previous: Option<ElkNodeRef> = None;
    for _ in 0..6 {
        let node = create_node(&graph, 30.0, 30.0);
        if let Some(prev) = previous {
            create_edge(
                ElkConnectableShapeRef::Node(prev),
                ElkConnectableShapeRef::Node(node.clone()),
            );
        }
        previous = Some(node);
    }

    run_recursive_layout(&graph);
    graph
}

fn layout_labeled_path(
    wrapping_strategy: WrappingStrategy,
    cutting_strategy: CuttingStrategy,
    improve_cuts: bool,
) -> ElkNodeRef {
    init_layered_options();
    let graph = create_graph();
    set_node_property(&graph, LayeredOptions::WRAPPING_STRATEGY, wrapping_strategy);
    set_node_property(
        &graph,
        LayeredOptions::WRAPPING_CUTTING_STRATEGY,
        cutting_strategy,
    );
    set_node_property(
        &graph,
        LayeredOptions::WRAPPING_VALIDIFY_STRATEGY,
        ValidifyStrategy::No,
    );
    set_node_property(
        &graph,
        LayeredOptions::WRAPPING_MULTI_EDGE_IMPROVE_CUTS,
        improve_cuts,
    );
    set_node_property(&graph, LayeredOptions::WRAPPING_CUTTING_CUTS, vec![3, 5]);

    let mut previous: Option<ElkNodeRef> = None;
    for i in 0..8 {
        let node = create_node(&graph, 30.0, 30.0);
        if let Some(prev) = previous {
            let edge = create_edge(
                ElkConnectableShapeRef::Node(prev),
                ElkConnectableShapeRef::Node(node.clone()),
            );
            if i == 3 {
                create_edge_label(&edge, "edge label", 24.0, 12.0);
            }
        }
        previous = Some(node);
    }

    run_recursive_layout(&graph);
    graph
}

fn is_wrapped_before_fourth_node(graph: &ElkNodeRef) -> bool {
    let (third, fourth) = {
        let mut g = graph.borrow_mut();
        (g.children().get(2).unwrap(), g.children().get(3).unwrap())
    };
    let (tx, ty, _, _) = node_bounds(&third);
    let (fx, fy, _, _) = node_bounds(&fourth);
    fx < tx && fy > ty
}

#[test]
fn test_cuts_allowed_without_forbidden_indices() {
    let p = path_graph();
    let p_stats = GraphStats::new(&mut p.lock());
    assert_eq!(&[false, true, true, true, true], p_stats.get_cuts_allowed());

    let d = diamond_graph();
    let d_stats = GraphStats::new(&mut d.lock());
    assert_eq!(&[false, false, false, true, true], d_stats.get_cuts_allowed());
}

#[test]
fn test_forbidden_indices_forbid_only_the_listed_cuts() {
    let graph = path_graph();
    graph.lock().set_property(
        LayeredOptions::WRAPPING_VALIDIFY_FORBIDDEN_INDICES,
        Some(vec![2, 4]),
    );
    let stats = GraphStats::new(&mut graph.lock());
    assert_eq!(&[false, true, false, true, false], stats.get_cuts_allowed());
}

#[test]
fn test_forbidden_indices_keep_cuts_forbidden_by_the_graph() {
    let graph = diamond_graph();
    graph.lock().set_property(
        LayeredOptions::WRAPPING_VALIDIFY_FORBIDDEN_INDICES,
        Some(vec![3]),
    );
    let stats = GraphStats::new(&mut graph.lock());
    assert_eq!(&[false, false, false, false, true], stats.get_cuts_allowed());
}

#[test]
fn test_forbidden_indices_outside_the_layering_are_ignored() {
    let graph = path_graph();
    graph.lock().set_property(
        LayeredOptions::WRAPPING_VALIDIFY_FORBIDDEN_INDICES,
        Some(vec![-1, 0, 5]),
    );
    let stats = GraphStats::new(&mut graph.lock());
    assert_eq!(&[false, true, true, true, true], stats.get_cuts_allowed());
}

#[test]
fn test_multi_edge_cuts_avoid_label_dummy_layers() {
    let graph = path_graph();
    let layer2 = graph.lock().layers()[2].clone();
    let label_dummy = add_node(&graph, &layer2);
    label_dummy.lock().set_node_type(NodeType::Label);
    let stats = GraphStats::new(&mut graph.lock());

    assert!(stats.is_cut_allowed_for_multi_edge(1));
    assert!(!stats.is_cut_allowed_for_multi_edge(2));
    assert!(!stats.is_cut_allowed_for_multi_edge(3));
    assert!(stats.is_cut_allowed_for_multi_edge(4));
}

fn assert_branched_cut_by_strategy(heuristic: &dyn CutIndexCalculator) {
    let multi_edge = sized_branching_graph(WrappingStrategy::MultiEdge);
    let mut mg = multi_edge.lock();
    let multi_stats = GraphStats::new(&mut mg);
    let multi_cuts = heuristic.get_cut_indexes(&mut mg, &multi_stats);
    assert!(
        multi_cuts.contains(&3),
        "Heuristic should retain valid multi-edge cut after branch: {:?}",
        multi_cuts
    );
    drop(mg);

    let single_edge = sized_branching_graph(WrappingStrategy::SingleEdge);
    let mut sg = single_edge.lock();
    let single_stats = GraphStats::new(&mut sg);
    let single_cuts = heuristic.get_cut_indexes(&mut sg, &single_stats);
    assert!(!single_cuts.contains(&2));
    assert!(!single_cuts.contains(&3));
}

#[test]
fn test_ard_allows_branched_cut_only_for_multi_edge_wrapping() {
    assert_branched_cut_by_strategy(&ARDCutIndexHeuristic);
}

#[test]
fn test_msd_allows_branched_cut_only_for_multi_edge_wrapping() {
    assert_branched_cut_by_strategy(&MSDCutIndexHeuristic);
}

#[test]
fn test_single_edge_wrapping_with_actual_edge_label_and_validation_disabled() {
    let _ = layout_labeled_path(WrappingStrategy::SingleEdge, CuttingStrategy::Ard, false);
}

#[test]
fn test_multi_edge_wrapping_with_actual_edge_label_and_cut_improvement() {
    let _ = layout_labeled_path(WrappingStrategy::MultiEdge, CuttingStrategy::Manual, true);
}

#[test]
fn test_manual_cut_without_forbidden_indices() {
    assert!(is_wrapped_before_fourth_node(&layout_wrapped_path(None)));
}

#[test]
fn test_manual_cut_allowed_next_to_forbidden_index() {
    assert!(is_wrapped_before_fourth_node(&layout_wrapped_path(Some(vec![1]))));
}

#[test]
fn test_manual_cut_at_forbidden_index_is_moved() {
    let graph = layout_wrapped_path(Some(vec![3]));
    assert!(!is_wrapped_before_fourth_node(&graph));
    let (fourth, fifth) = {
        let mut g = graph.borrow_mut();
        (g.children().get(3).unwrap(), g.children().get(4).unwrap())
    };
    let (fx, fy, _, _) = node_bounds(&fourth);
    let (fix, fiy, _, _) = node_bounds(&fifth);
    assert!(fix < fx && fiy > fy);
}
