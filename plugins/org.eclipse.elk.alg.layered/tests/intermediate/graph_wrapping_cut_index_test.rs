use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::graph::{
    LGraph, LGraphRef, LNode, Layer, NodeType,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::intermediate::{
    ARDCutIndexHeuristic, CutIndexCalculator, GraphStats, MSDCutIndexHeuristic,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::options::{
    LayeredOptions, WrappingStrategy,
};

fn graph_with_label(layer_count: usize, strategy: WrappingStrategy) -> LGraphRef {
    let graph = LGraph::new();
    let mut layers = Vec::with_capacity(layer_count);
    for _ in 0..layer_count {
        let layer = Layer::new(&graph);
        graph.lock().layers_mut().push(layer.clone());
        let node = LNode::new(&graph);
        {
            let mut ng = node.lock();
            ng.shape().size().x = 10.0;
            ng.shape().size().y = 10.0;
        }
        LNode::set_layer(&node, Some(layer.clone()));
        layers.push(layer);
    }

    let label = LNode::new(&graph);
    {
        let mut lg = label.lock();
        lg.set_node_type(NodeType::Label);
        lg.shape().size().x = 2.0;
        lg.shape().size().y = 2.0;
    }
    LNode::set_layer(&label, Some(layers[2].clone()));

    {
        let mut g = graph.lock();
        g.set_property(LayeredOptions::ASPECT_RATIO, Some(0.1));
        g.set_property(LayeredOptions::WRAPPING_STRATEGY, Some(strategy));
    }
    graph
}

fn assert_heuristic_avoids_edge_label_cut(
    heuristic: &dyn CutIndexCalculator,
    strategy: WrappingStrategy,
    name: &str,
) {
    let graph = graph_with_label(8, strategy);
    let mut g = graph.lock();
    let stats = GraphStats::new(&mut g);
    let cuts = heuristic.get_cut_indexes(&mut g, &stats);

    assert!(!cuts.is_empty());
    for cut in cuts {
        assert!(
            cut >= 0 && stats.is_cut_allowed_for_wrapping(cut as usize),
            "{name} returned forbidden cut {cut} for {strategy:?}"
        );
    }
}

#[test]
fn test_ard_avoids_edge_label_cut() {
    assert_heuristic_avoids_edge_label_cut(
        &ARDCutIndexHeuristic,
        WrappingStrategy::SingleEdge,
        "ARD",
    );
}

#[test]
fn test_ard_avoids_edge_label_cut_for_multi_edge_wrapping() {
    assert_heuristic_avoids_edge_label_cut(
        &ARDCutIndexHeuristic,
        WrappingStrategy::MultiEdge,
        "ARD",
    );
}

#[test]
fn test_msd_avoids_edge_label_cut() {
    assert_heuristic_avoids_edge_label_cut(
        &MSDCutIndexHeuristic,
        WrappingStrategy::SingleEdge,
        "MSD",
    );
}

#[test]
fn test_msd_avoids_edge_label_cut_for_multi_edge_wrapping() {
    assert_heuristic_avoids_edge_label_cut(
        &MSDCutIndexHeuristic,
        WrappingStrategy::MultiEdge,
        "MSD",
    );
}

#[test]
fn test_cuts_adjacent_to_label_are_forbidden() {
    let graph = graph_with_label(5, WrappingStrategy::SingleEdge);
    let stats = GraphStats::new(&mut graph.lock());
    assert!(!stats.is_cut_allowed_for_wrapping(2));
    assert!(!stats.is_cut_allowed_for_wrapping(3));
}

#[test]
fn test_multi_edge_cuts_adjacent_to_label_are_forbidden() {
    let graph = graph_with_label(5, WrappingStrategy::MultiEdge);
    let stats = GraphStats::new(&mut graph.lock());
    assert!(!stats.is_cut_allowed_for_wrapping(2));
    assert!(!stats.is_cut_allowed_for_wrapping(3));
}
