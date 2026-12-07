use std::panic::{catch_unwind, AssertUnwindSafe};

use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::options::{
    CycleBreakingStrategy, GroupOrderStrategy, LayeredOptions, OrderingStrategy,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::options::hierarchy_handling::HierarchyHandling;
use org_eclipse_elk_core::org::eclipse::elk::core::recursive_graph_layout_engine::RecursiveGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;
use org_eclipse_elk_core::org::eclipse::elk::core::IGraphLayoutEngine;
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{ElkConnectableShapeRef, ElkNodeRef};

const NESTED_ID: &str = "p";

fn set_prop<T: Clone + Send + Sync + 'static>(
    node: &ElkNodeRef,
    property: &Property<T>,
    value: T,
) {
    node.borrow_mut()
        .connectable()
        .shape()
        .graph_element()
        .properties_mut()
        .set_property(property, Some(value));
}

fn root(hierarchy_handling: HierarchyHandling) -> ElkNodeRef {
    let root = ElkGraphUtil::create_graph();
    set_prop(
        &root,
        CoreOptions::ALGORITHM,
        LayeredOptions::ALGORITHM_ID.to_string(),
    );
    set_prop(&root, CoreOptions::HIERARCHY_HANDLING, hierarchy_handling);
    root
}

fn node(parent: &ElkNodeRef, id: &str) -> ElkNodeRef {
    let n = ElkGraphUtil::create_node(Some(parent.clone()));
    {
        let mut n_mut = n.borrow_mut();
        n_mut
            .connectable()
            .shape()
            .graph_element()
            .set_identifier(Some(id.to_string()));
        n_mut.connectable().shape().set_dimensions(30.0, 30.0);
    }
    n
}

fn nested(graph: &ElkNodeRef, nodes: usize) -> ElkNodeRef {
    let nested = node(graph, NESTED_ID);
    for i in 0..nodes {
        node(&nested, &format!("n{i}"));
    }
    nested
}

fn connect(parent: &ElkNodeRef, cycle: bool) {
    let children: Vec<ElkNodeRef> = parent.borrow_mut().children().iter().cloned().collect();
    ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(children[0].clone()),
        ElkConnectableShapeRef::Node(children[1].clone()),
    );
    if cycle {
        ElkGraphUtil::create_simple_edge(
            ElkConnectableShapeRef::Node(children[1].clone()),
            ElkConnectableShapeRef::Node(children[0].clone()),
        );
    }
}

fn layout(graph: &ElkNodeRef) {
    initialize_plain_java_layout();
    let mut engine = RecursiveGraphLayoutEngine::new();
    let mut monitor = BasicProgressMonitor::new();
    engine.layout(graph, &mut monitor);
}

fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else {
        String::new()
    }
}

fn assert_refused(graph: &ElkNodeRef, option_id: &str, value_str: &str) {
    let err = catch_unwind(AssertUnwindSafe(|| layout(graph)))
        .expect_err("expected UnsupportedConfigurationException");
    let message = panic_message(err);
    // Java names the option with its own id (`option.getId()`).
    let option_id = LayeredOptions::java_id(option_id);
    assert!(
        message.contains(&format!("Node '{NESTED_ID}' sets {option_id} {value_str}")),
        "unexpected message: {message}"
    );
    assert!(
        message.contains("INCLUDE_CHILDREN"),
        "expected INCLUDE_CHILDREN in message: {message}"
    );
    assert!(
        message.contains("SEPARATE_CHILDREN"),
        "expected SEPARATE_CHILDREN in message: {message}"
    );
}

#[test]
fn test_model_order_cycle_breaking_refused() {
    let r = root(HierarchyHandling::IncludeChildren);
    let n = nested(&r, 1);
    set_prop(
        &n,
        LayeredOptions::CYCLE_BREAKING_STRATEGY,
        CycleBreakingStrategy::ModelOrder,
    );
    assert_refused(
        &r,
        LayeredOptions::CYCLE_BREAKING_STRATEGY.id(),
        "MODEL_ORDER",
    );
}

#[test]
fn test_other_model_order_cycle_breakers_refused() {
    for (strategy, name) in [
        (CycleBreakingStrategy::GreedyModelOrder, "GREEDY_MODEL_ORDER"),
        (CycleBreakingStrategy::SccConnectivity, "SCC_CONNECTIVITY"),
        (CycleBreakingStrategy::SccNodeType, "SCC_NODE_TYPE"),
    ] {
        let r = root(HierarchyHandling::IncludeChildren);
        let n = nested(&r, 2);
        connect(&n, true);
        set_prop(&n, LayeredOptions::CYCLE_BREAKING_STRATEGY, strategy);
        assert_refused(&r, LayeredOptions::CYCLE_BREAKING_STRATEGY.id(), name);
    }
}

#[test]
fn test_depth_first_node_order_with_enforced_group_order_refused() {
    let r = root(HierarchyHandling::IncludeChildren);
    let n = nested(&r, 2);
    connect(&n, false);
    set_prop(
        &n,
        LayeredOptions::CYCLE_BREAKING_STRATEGY,
        CycleBreakingStrategy::DfsNodeOrder,
    );
    set_prop(
        &n,
        LayeredOptions::GROUP_MODEL_ORDER_CB_GROUP_ORDER_STRATEGY,
        GroupOrderStrategy::Enforced,
    );
    assert_refused(
        &r,
        LayeredOptions::CYCLE_BREAKING_STRATEGY.id(),
        "DFS_NODE_ORDER",
    );
}

#[test]
fn test_breadth_first_node_order_with_enforced_group_order_refused() {
    let r = root(HierarchyHandling::IncludeChildren);
    let n = nested(&r, 2);
    connect(&n, true);
    set_prop(
        &n,
        LayeredOptions::CYCLE_BREAKING_STRATEGY,
        CycleBreakingStrategy::BfsNodeOrder,
    );
    set_prop(
        &n,
        LayeredOptions::GROUP_MODEL_ORDER_CB_GROUP_ORDER_STRATEGY,
        GroupOrderStrategy::Enforced,
    );
    assert_refused(
        &r,
        LayeredOptions::CYCLE_BREAKING_STRATEGY.id(),
        "BFS_NODE_ORDER",
    );
}

#[test]
fn test_consider_model_order_refused() {
    for (strategy, name) in [
        (OrderingStrategy::NodesAndEdges, "NODES_AND_EDGES"),
        (OrderingStrategy::PreferEdges, "PREFER_EDGES"),
        (OrderingStrategy::PreferNodes, "PREFER_NODES"),
    ] {
        let r = root(HierarchyHandling::IncludeChildren);
        let n = nested(&r, 2);
        set_prop(&n, LayeredOptions::CONSIDER_MODEL_ORDER_STRATEGY, strategy);
        assert_refused(
            &r,
            LayeredOptions::CONSIDER_MODEL_ORDER_STRATEGY.id(),
            name,
        );
    }
}

#[test]
fn test_consider_model_order_with_single_node_refused() {
    let r = root(HierarchyHandling::IncludeChildren);
    let n = nested(&r, 1);
    set_prop(
        &n,
        LayeredOptions::CONSIDER_MODEL_ORDER_STRATEGY,
        OrderingStrategy::PreferNodes,
    );
    assert_refused(
        &r,
        LayeredOptions::CONSIDER_MODEL_ORDER_STRATEGY.id(),
        "PREFER_NODES",
    );
}

#[test]
fn test_force_node_model_order_refused() {
    let r = root(HierarchyHandling::IncludeChildren);
    let n = nested(&r, 2);
    set_prop(
        &n,
        LayeredOptions::CROSSING_MINIMIZATION_FORCE_NODE_MODEL_ORDER,
        true,
    );
    assert_refused(
        &r,
        LayeredOptions::CROSSING_MINIMIZATION_FORCE_NODE_MODEL_ORDER.id(),
        "true",
    );
}

#[test]
fn test_model_order_cycle_breaking_on_root_lays_out() {
    let r = root(HierarchyHandling::IncludeChildren);
    set_prop(
        &r,
        LayeredOptions::CYCLE_BREAKING_STRATEGY,
        CycleBreakingStrategy::ModelOrder,
    );
    nested(&r, 2);
    let a = node(&r, "a");
    let b = node(&r, "b");
    ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(a.clone()),
        ElkConnectableShapeRef::Node(b.clone()),
    );
    ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(b.clone()),
        ElkConnectableShapeRef::Node(a.clone()),
    );

    layout(&r);

    let a_x = a.borrow_mut().connectable().shape().x();
    let b_x = b.borrow_mut().connectable().shape().x();
    assert!(a_x < b_x, "expected a.x ({a_x}) < b.x ({b_x})");
}

#[test]
fn test_model_order_cycle_breaking_with_separate_children_lays_out() {
    let r = root(HierarchyHandling::SeparateChildren);
    let n = nested(&r, 2);
    connect(&n, true);
    set_prop(
        &n,
        LayeredOptions::CYCLE_BREAKING_STRATEGY,
        CycleBreakingStrategy::ModelOrder,
    );

    layout(&r);

    let children: Vec<ElkNodeRef> = n.borrow_mut().children().iter().cloned().collect();
    let n0_x = children[0].borrow_mut().connectable().shape().x();
    let n1_x = children[1].borrow_mut().connectable().shape().x();
    assert!(n0_x < n1_x, "expected n0.x ({n0_x}) < n1.x ({n1_x})");
}

#[test]
fn test_depth_first_node_order_without_enforced_group_order_lays_out() {
    let r = root(HierarchyHandling::IncludeChildren);
    let n = nested(&r, 2);
    connect(&n, false);
    set_prop(
        &n,
        LayeredOptions::CYCLE_BREAKING_STRATEGY,
        CycleBreakingStrategy::DfsNodeOrder,
    );

    layout(&r);

    let children: Vec<ElkNodeRef> = n.borrow_mut().children().iter().cloned().collect();
    let n0_x = children[0].borrow_mut().connectable().shape().x();
    let n1_x = children[1].borrow_mut().connectable().shape().x();
    assert!(n0_x < n1_x, "expected n0.x ({n0_x}) < n1.x ({n1_x})");
}
