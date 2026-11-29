use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::elk_mutex::Mutex;

use org_eclipse_elk_alg_common::org::eclipse::elk::alg::common::spore::node::Node;
use org_eclipse_elk_alg_common::org::eclipse::elk::alg::common::spore::scanline_overlap_check::ScanlineOverlapCheck;
use org_eclipse_elk_alg_common::org::eclipse::elk::alg::common::t_edge::TEdge;
use org_eclipse_elk_alg_common::org::eclipse::elk::alg::common::utils::SVGImage;
use org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutMetaDataService;
use org_eclipse_elk_core::org::eclipse::elk::core::graph_layout_engine::IGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::math::{ElkRectangle, KVector};
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef;

use org_eclipse_elk_alg_spore::org::eclipse::elk::alg::spore::elk_graph_importer::ElkGraphImporter;
use org_eclipse_elk_alg_spore::org::eclipse::elk::alg::spore::i_graph_importer::IGraphImporter;
use org_eclipse_elk_alg_spore::org::eclipse::elk::alg::spore::options::{
    SporeMetaDataProvider, SporeOverlapRemovalOptions,
};
use org_eclipse_elk_alg_spore::org::eclipse::elk::alg::spore::overlap_removal_layout_provider::OverlapRemovalLayoutProvider;

#[test]
fn scanline_overlap_removal_test() {
    LayoutMetaDataService::get_instance();
    LayoutMetaDataService::get_instance()
        .register_layout_meta_data_provider(&SporeMetaDataProvider);
    let graph_with_scanline = build_graph(true);

    let mut importer = ElkGraphImporter::new();
    let spore_graph = importer.import_graph(&graph_with_scanline);
    let overlap_edges: Arc<Mutex<HashSet<TEdge>>> = Arc::new(Mutex::new(HashSet::new()));
    let handler_edges = overlap_edges.clone();
    let handler = move |n1: &org_eclipse_elk_alg_common::org::eclipse::elk::alg::common::spore::node::Node,
                        n2: &org_eclipse_elk_alg_common::org::eclipse::elk::alg::common::spore::node::Node| {
        {
            let mut guard = handler_edges.lock();
            guard.insert(TEdge::new(n1.original_vertex, n2.original_vertex));
        }
    };
    let mut scanline = ScanlineOverlapCheck::new(handler, SVGImage::new(None));
    scanline.sweep(&spore_graph.vertices);
    assert!(!overlap_edges.lock().is_empty());

    let mut provider = OverlapRemovalLayoutProvider::new();
    let mut monitor = BasicProgressMonitor::new();
    provider.layout(&graph_with_scanline, &mut monitor);

    assert!(!has_overlaps(&graph_with_scanline));
}

#[test]
fn scanline_three_overlapping_nodes_test() {
    LayoutMetaDataService::get_instance();
    LayoutMetaDataService::get_instance()
        .register_layout_meta_data_provider(&SporeMetaDataProvider);

    let graph = ElkGraphUtil::create_graph();
    let n0 = ElkGraphUtil::create_node(Some(graph.clone()));
    let n1 = ElkGraphUtil::create_node(Some(graph.clone()));
    let n2 = ElkGraphUtil::create_node(Some(graph.clone()));
    set_node_dimensions(&n0, 40.0, 30.0);
    set_node_dimensions(&n1, 10.0, 20.0);
    set_node_dimensions(&n2, 10.0, 30.0);
    set_node_location(&n0, 10.0, 10.0);
    set_node_location(&n1, 10.0, 0.0);
    set_node_location(&n2, 20.0, 5.0);
    graph
        .borrow_mut()
        .connectable()
        .shape()
        .graph_element()
        .properties_mut()
        .set_property(
            CoreOptions::ALGORITHM,
            Some(SporeOverlapRemovalOptions::ALGORITHM_ID.to_string()),
        );
    assert!(has_overlaps(&graph));

    let mut provider = OverlapRemovalLayoutProvider::new();
    let mut monitor = BasicProgressMonitor::new();
    provider.layout(&graph, &mut monitor);

    assert!(!has_overlaps(&graph));
}

#[test]
fn scanline_overlap_behind_narrow_node_test() {
    let nodes = vec![
        ("a", make_node(0.0, 0.0, 100.0, 10.0)),
        ("b", make_node(10.0, 0.0, 5.0, 10.0)),
        ("c", make_node(55.0, 0.0, 10.0, 10.0)),
        ("p", make_node(50.0, 5.0, 10.0, 10.0)),
    ];
    let expected: BTreeSet<String> = ["a-b", "a-c", "a-p", "c-p"]
        .into_iter()
        .map(String::from)
        .collect();
    assert_eq!(expected, find_overlaps(nodes));
}

#[test]
fn scanline_overlap_right_of_inserted_node_test() {
    let nodes = vec![
        ("a", make_node(0.0, 0.0, 100.0, 10.0)),
        ("c", make_node(55.0, 0.0, 10.0, 10.0)),
        ("p", make_node(50.0, 5.0, 10.0, 10.0)),
    ];
    let expected: BTreeSet<String> = ["a-c", "a-p", "c-p"]
        .into_iter()
        .map(String::from)
        .collect();
    assert_eq!(expected, find_overlaps(nodes));
}

fn find_overlaps(entries: Vec<(&'static str, Node)>) -> BTreeSet<String> {
    let mut names: HashMap<KVector, &'static str> = HashMap::new();
    let mut nodes: Vec<Node> = Vec::with_capacity(entries.len());
    for (name, node) in entries {
        names.insert(node.original_vertex, name);
        nodes.push(node);
    }
    let overlaps: Arc<Mutex<BTreeSet<String>>> = Arc::new(Mutex::new(BTreeSet::new()));
    let overlaps_clone = overlaps.clone();
    let handler = move |n1: &Node, n2: &Node| {
        let name1 = names[&n1.original_vertex];
        let name2 = names[&n2.original_vertex];
        let pair = if name1 < name2 {
            format!("{name1}-{name2}")
        } else {
            format!("{name2}-{name1}")
        };
        overlaps_clone.lock().insert(pair);
    };
    let mut scanline = ScanlineOverlapCheck::new(handler, SVGImage::new(None));
    scanline.sweep(&nodes);
    let result = overlaps.lock().clone();
    result
}

fn make_node(x: f64, y: f64, width: f64, height: f64) -> Node {
    Node::new(
        KVector::with_values(x + width / 2.0, y + height / 2.0),
        ElkRectangle::with_values(x, y, width, height),
    )
}

fn build_graph(run_scanline: bool) -> ElkNodeRef {
    let graph = ElkGraphUtil::create_graph();
    let n0 = ElkGraphUtil::create_node(Some(graph.clone()));
    let n1 = ElkGraphUtil::create_node(Some(graph.clone()));
    let n2 = ElkGraphUtil::create_node(Some(graph.clone()));
    let n3 = ElkGraphUtil::create_node(Some(graph.clone()));

    set_node_dimensions(&n0, 160.0, 20.0);
    set_node_dimensions(&n1, 160.0, 20.0);
    set_node_dimensions(&n2, 20.0, 20.0);
    set_node_dimensions(&n3, 20.0, 20.0);

    set_node_location(&n0, 0.0, 30.0);
    set_node_location(&n1, 150.0, 40.0);
    set_node_location(&n2, 150.0, 0.0);
    set_node_location(&n3, 150.0, 70.0);

    graph
        .borrow_mut()
        .connectable()
        .shape()
        .graph_element()
        .properties_mut()
        .set_property(
            SporeOverlapRemovalOptions::OVERLAP_REMOVAL_RUN_SCANLINE,
            Some(run_scanline),
        );

    graph
}

fn set_node_dimensions(node: &ElkNodeRef, width: f64, height: f64) {
    let mut node_mut = node.borrow_mut();
    node_mut.connectable().shape().set_dimensions(width, height);
}

fn set_node_location(node: &ElkNodeRef, x: f64, y: f64) {
    let mut node_mut = node.borrow_mut();
    node_mut.connectable().shape().set_location(x, y);
}

fn has_overlaps(graph: &ElkNodeRef) -> bool {
    let nodes = {
        let mut graph_mut = graph.borrow_mut();
        graph_mut.children().iter().cloned().collect::<Vec<_>>()
    };

    for i in 0..nodes.len() {
        for j in (i + 1)..nodes.len() {
            let r1 = node_rect(&nodes[i]);
            let r2 = node_rect(&nodes[j]);
            if ElkRectangle::from_other(&r1).intersects(&r2) {
                let dist =
                    org_eclipse_elk_core::org::eclipse::elk::core::math::ElkMath::shortest_distance(
                        &r1, &r2,
                    );
                if dist < 0.0 {
                    return true;
                }
            }
        }
    }

    false
}

fn node_rect(node: &ElkNodeRef) -> ElkRectangle {
    let mut node_mut = node.borrow_mut();
    let shape = node_mut.connectable().shape();
    ElkRectangle::with_values(shape.x(), shape.y(), shape.width(), shape.height())
}
