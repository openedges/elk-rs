use org_eclipse_elk_alg_rectpacking::org::eclipse::elk::alg::rectpacking::options::{
    RectPackingMetaDataProvider, RectPackingOptions,
};
use org_eclipse_elk_alg_rectpacking::org::eclipse::elk::alg::rectpacking::RectPackingLayoutProvider;
use org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutMetaDataService;
use org_eclipse_elk_core::org::eclipse::elk::core::graph_layout_engine::IGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef;

const THROWING_POSITIONS: [i32; 32] = [
    1, 0, 0, 0, 1, 0, 2, 0, 0, 1, 2, 2, 0, 0, 1, 1, 0, 1, 1, 1, 1, 0, 2, 0, 1, 0, 1, 1, 1, 0, 2, 1,
];

const SPLIT_TIES_POSITIONS: [i32; 32] = [
    2, 2, 0, 2, 2, 0, 2, 2, 2, 2, 0, 2, 2, 2, 2, 0, 0, 2, 2, 0, 0, 2, 2, 0, 2, 2, 2, 0, 0, 0, 2, 2,
];

fn create_parent() -> ElkNodeRef {
    let service = LayoutMetaDataService::get_instance();
    service.register_layout_meta_data_provider(&RectPackingMetaDataProvider);
    let parent = ElkGraphUtil::create_graph();
    {
        let mut p = parent.borrow_mut();
        let props = p.connectable().shape().graph_element().properties_mut();
        props.set_property(
            CoreOptions::ALGORITHM,
            Some(RectPackingOptions::ALGORITHM_ID.to_string()),
        );
        props.set_property(RectPackingOptions::INTERACTIVE, Some(true));
    }
    parent
}

fn create_node(parent: &ElkNodeRef, desired_position: Option<i32>) -> ElkNodeRef {
    let node = ElkGraphUtil::create_node(Some(parent.clone()));
    {
        let mut n = node.borrow_mut();
        let shape = n.connectable().shape();
        shape.set_dimensions(20.0, 20.0);
        if let Some(pos) = desired_position {
            shape
                .graph_element()
                .properties_mut()
                .set_property(RectPackingOptions::DESIRED_POSITION, Some(pos));
        }
    }
    node
}

fn desired_pos(node: &ElkNodeRef) -> Option<i32> {
    node.borrow_mut()
        .connectable()
        .shape()
        .graph_element()
        .properties()
        .get_property(RectPackingOptions::DESIRED_POSITION)
}

fn current_pos(node: &ElkNodeRef) -> i32 {
    node.borrow_mut()
        .connectable()
        .shape()
        .graph_element()
        .properties()
        .get_property(RectPackingOptions::CURRENT_POSITION)
        .unwrap()
}

fn layout(parent: &ElkNodeRef) {
    let mut provider = RectPackingLayoutProvider::new();
    let mut monitor = BasicProgressMonitor::new();
    provider.layout(parent, &mut monitor);
}

fn assert_ties_keep_model_order(nodes: &[ElkNodeRef]) {
    for i in 0..nodes.len() {
        for j in (i + 1)..nodes.len() {
            if desired_pos(&nodes[i]) == desired_pos(&nodes[j]) {
                let earlier = current_pos(&nodes[i]);
                let later = current_pos(&nodes[j]);
                assert!(
                    earlier < later,
                    "Node {i} (current position {earlier}) should precede node {j} (current position {later})"
                );
            }
        }
    }
}

#[test]
fn test_ties_in_short_list_keep_model_order() {
    let parent = create_parent();
    let x = create_node(&parent, None);
    let a = create_node(&parent, Some(1));
    let y = create_node(&parent, None);
    let b = create_node(&parent, Some(1));
    let z = create_node(&parent, None);
    let c = create_node(&parent, Some(1));

    layout(&parent);

    assert_eq!(0, current_pos(&x));
    assert_eq!(1, current_pos(&a));
    assert_eq!(2, current_pos(&b));
    assert_eq!(3, current_pos(&c));
    assert_eq!(4, current_pos(&y));
    assert_eq!(5, current_pos(&z));
}

#[test]
fn test_many_ties_do_not_break_the_sort() {
    let parent = create_parent();
    let nodes: Vec<_> = THROWING_POSITIONS
        .into_iter()
        .map(|pos| create_node(&parent, Some(pos)))
        .collect();

    layout(&parent);

    assert_ties_keep_model_order(&nodes);
}

#[test]
fn test_ties_in_long_list_keep_model_order() {
    let parent = create_parent();
    let nodes: Vec<_> = SPLIT_TIES_POSITIONS
        .into_iter()
        .map(|pos| create_node(&parent, Some(pos)))
        .collect();

    layout(&parent);

    assert_ties_keep_model_order(&nodes);
}
