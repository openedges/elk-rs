use org_eclipse_elk_alg_rectpacking::org::eclipse::elk::alg::rectpacking::options::{
    RectPackingMetaDataProvider, RectPackingOptions,
};
use org_eclipse_elk_alg_rectpacking::org::eclipse::elk::alg::rectpacking::RectPackingLayoutProvider;
use org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutMetaDataService;
use org_eclipse_elk_core::org::eclipse::elk::core::graph_layout_engine::IGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::math::ElkPadding;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef;

fn init() {
    let service = LayoutMetaDataService::get_instance();
    service.register_layout_meta_data_provider(&RectPackingMetaDataProvider);
}

fn create_parent() -> ElkNodeRef {
    init();
    let parent = ElkGraphUtil::create_graph();
    {
        let mut p = parent.borrow_mut();
        let props = p.connectable().shape().graph_element().properties_mut();
        props.set_property(
            CoreOptions::ALGORITHM,
            Some(RectPackingOptions::ALGORITHM_ID.to_string()),
        );
        props.set_property(CoreOptions::SPACING_NODE_NODE, Some(0.0));
        props.set_property(CoreOptions::PADDING, Some(ElkPadding::with_any(10.0)));
    }
    parent
}

fn add_node(parent: &ElkNodeRef, w: f64, h: f64) -> ElkNodeRef {
    let node = ElkGraphUtil::create_node(Some(parent.clone()));
    node.borrow_mut().connectable().shape().set_dimensions(w, h);
    node
}

fn layout(parent: &ElkNodeRef) {
    let mut provider = RectPackingLayoutProvider::new();
    let mut monitor = BasicProgressMonitor::new();
    provider.layout(parent, &mut monitor);
}

#[test]
fn test_two_nodes_without_size() {
    let parent = create_parent();
    add_node(&parent, 0.0, 0.0);
    add_node(&parent, 0.0, 0.0);

    layout(&parent);

    let mut p = parent.borrow_mut();
    let s = p.connectable().shape();
    assert_eq!(20.0, s.width());
    assert_eq!(20.0, s.height());
}

#[test]
fn test_three_nodes_without_size() {
    let parent = create_parent();
    add_node(&parent, 0.0, 0.0);
    add_node(&parent, 0.0, 0.0);
    add_node(&parent, 0.0, 0.0);

    layout(&parent);

    let mut p = parent.borrow_mut();
    let s = p.connectable().shape();
    assert_eq!(20.0, s.width());
    assert_eq!(20.0, s.height());
}

#[test]
fn test_node_without_size_after_node_with_size() {
    let parent = create_parent();
    let regular = add_node(&parent, 10.0, 10.0);
    add_node(&parent, 0.0, 0.0);

    layout(&parent);

    {
        let mut r = regular.borrow_mut();
        let rs = r.connectable().shape();
        assert_eq!(10.0, rs.x());
        assert_eq!(10.0, rs.y());
    }
    assert_eq!(30.0, parent.borrow_mut().connectable().shape().width());
}

#[test]
fn test_node_without_size_before_node_with_size() {
    let parent = create_parent();
    add_node(&parent, 0.0, 0.0);
    add_node(&parent, 10.0, 10.0);

    layout(&parent);

    assert_eq!(30.0, parent.borrow_mut().connectable().shape().width());
}
