use org_eclipse_elk_alg_spore::org::eclipse::elk::alg::spore::options::{
    SporeCompactionOptions, SporeMetaDataProvider, SporeOverlapRemovalOptions,
};
use org_eclipse_elk_alg_spore::org::eclipse::elk::alg::spore::overlap_removal_layout_provider::OverlapRemovalLayoutProvider;
use org_eclipse_elk_alg_spore::org::eclipse::elk::alg::spore::shrink_tree_layout_provider::ShrinkTreeLayoutProvider;
use org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutMetaDataService;
use org_eclipse_elk_core::org::eclipse::elk::core::graph_layout_engine::IGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::math::KVector;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;

const RUNS: usize = 5;
const COINCIDENT_NODES: usize = 3;
const NODE_SIZE: f64 = 30.0;

fn register_spore() {
    LayoutMetaDataService::get_instance();
    LayoutMetaDataService::get_instance()
        .register_layout_meta_data_provider(&SporeMetaDataProvider);
}

fn layout_coincident_nodes(algorithm_id: &str, seed: Option<i32>) -> Vec<KVector> {
    register_spore();
    let graph = ElkGraphUtil::create_graph();
    {
        let mut graph_mut = graph.borrow_mut();
        let props = graph_mut
            .connectable()
            .shape()
            .graph_element()
            .properties_mut();
        props.set_property(CoreOptions::ALGORITHM, Some(algorithm_id.to_string()));
        if let Some(seed) = seed {
            props.set_property(CoreOptions::RANDOM_SEED, Some(seed));
        }
    }

    for _ in 0..COINCIDENT_NODES {
        let node = ElkGraphUtil::create_node(Some(graph.clone()));
        node.borrow_mut()
            .connectable()
            .shape()
            .set_dimensions(NODE_SIZE, NODE_SIZE);
    }

    let mut monitor = BasicProgressMonitor::new();
    if algorithm_id == SporeOverlapRemovalOptions::ALGORITHM_ID {
        let mut provider = OverlapRemovalLayoutProvider::new();
        provider.layout(&graph, &mut monitor);
    } else if algorithm_id == SporeCompactionOptions::ALGORITHM_ID {
        let mut provider = ShrinkTreeLayoutProvider::new();
        provider.layout(&graph, &mut monitor);
    } else {
        panic!("unsupported SPOrE algorithm id: {algorithm_id}");
    }

    let children: Vec<_> = graph.borrow_mut().children().iter().cloned().collect();
    children
        .into_iter()
        .map(|node| {
            let mut node_mut = node.borrow_mut();
            let shape = node_mut.connectable().shape();
            KVector::with_values(shape.x(), shape.y())
        })
        .collect()
}

fn assert_reproducible(algorithm_id: &str, seed: Option<i32>) {
    let first = layout_coincident_nodes(algorithm_id, seed);
    for run in 1..RUNS {
        assert_eq!(
            first,
            layout_coincident_nodes(algorithm_id, seed),
            "run {run}"
        );
    }
}

#[test]
fn overlap_removal_is_reproducible_with_default_seed() {
    assert_reproducible(SporeOverlapRemovalOptions::ALGORITHM_ID, None);
}

#[test]
fn overlap_removal_is_reproducible_with_explicit_seed() {
    assert_reproducible(SporeOverlapRemovalOptions::ALGORITHM_ID, Some(42));
}

#[test]
fn compaction_is_reproducible_with_default_seed() {
    assert_reproducible(SporeCompactionOptions::ALGORITHM_ID, None);
}

#[test]
fn compaction_is_reproducible_with_explicit_seed() {
    assert_reproducible(SporeCompactionOptions::ALGORITHM_ID, Some(42));
}

#[test]
fn default_seed_is_one() {
    assert_eq!(
        layout_coincident_nodes(SporeOverlapRemovalOptions::ALGORITHM_ID, Some(1)),
        layout_coincident_nodes(SporeOverlapRemovalOptions::ALGORITHM_ID, None)
    );
}

#[test]
fn seed_selects_the_shift() {
    assert_ne!(
        layout_coincident_nodes(SporeOverlapRemovalOptions::ALGORITHM_ID, Some(1)),
        layout_coincident_nodes(SporeOverlapRemovalOptions::ALGORITHM_ID, Some(2))
    );
}
