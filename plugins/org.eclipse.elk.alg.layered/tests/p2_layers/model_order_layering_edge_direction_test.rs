use std::panic::{catch_unwind, AssertUnwindSafe};

use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::options::{
    CycleBreakingStrategy, LayeredOptions, LayeringStrategy,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::recursive_graph_layout_engine::RecursiveGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;
use org_eclipse_elk_core::org::eclipse::elk::core::IGraphLayoutEngine;
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{ElkConnectableShapeRef, ElkNodeRef};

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

fn graph(layering: LayeringStrategy, cycles: CycleBreakingStrategy) -> ElkNodeRef {
    let parent = ElkGraphUtil::create_graph();
    set_prop(
        &parent,
        CoreOptions::ALGORITHM,
        LayeredOptions::ALGORITHM_ID.to_string(),
    );
    set_prop(&parent, LayeredOptions::LAYERING_STRATEGY, layering);
    set_prop(&parent, LayeredOptions::CYCLE_BREAKING_STRATEGY, cycles);
    parent
}

fn node(parent: &ElkNodeRef) -> ElkNodeRef {
    let n = ElkGraphUtil::create_node(Some(parent.clone()));
    n.borrow_mut()
        .connectable()
        .shape()
        .set_dimensions(30.0, 30.0);
    n
}

fn backward_edge_graph(layering: LayeringStrategy, cycles: CycleBreakingStrategy) -> ElkNodeRef {
    let parent = graph(layering, cycles);
    let n0 = node(&parent);
    let n1 = node(&parent);
    ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(n1),
        ElkConnectableShapeRef::Node(n0),
    );
    parent
}

fn joining_edge_graph(layering: LayeringStrategy) -> ElkNodeRef {
    let parent = graph(layering, CycleBreakingStrategy::Greedy);
    let n0 = node(&parent);
    let n1 = node(&parent);
    let n2 = node(&parent);
    ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(n0),
        ElkConnectableShapeRef::Node(n1.clone()),
    );
    ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(n2),
        ElkConnectableShapeRef::Node(n1),
    );
    parent
}

fn layout(root: &ElkNodeRef) {
    initialize_plain_java_layout();
    let mut engine = RecursiveGraphLayoutEngine::new();
    let mut monitor = BasicProgressMonitor::new();
    engine.layout(root, &mut monitor);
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

fn assert_refused(root: &ElkNodeRef, layerer: &str) {
    let err = catch_unwind(AssertUnwindSafe(|| layout(root)))
        .expect_err("expected UnsupportedGraphException");
    let message = panic_message(err);
    assert!(
        message.contains("org.eclipse.elk.core.UnsupportedGraphException"),
        "expected UnsupportedGraphException, got: {message}"
    );
    assert!(
        message.contains(&format!("The {layerer} model order layer assigner")),
        "unexpected message: {message}"
    );
    assert!(
        message.contains(&LayeredOptions::java_id(
            LayeredOptions::CYCLE_BREAKING_STRATEGY.id()
        )),
        "expected cycleBreaking.strategy in message: {message}"
    );
}

#[test]
fn test_breadth_first_refuses_backward_edge() {
    let root = backward_edge_graph(LayeringStrategy::BfModelOrder, CycleBreakingStrategy::Greedy);
    assert_refused(&root, "BF");
}

#[test]
fn test_depth_first_refuses_backward_edge() {
    let root = backward_edge_graph(LayeringStrategy::DfModelOrder, CycleBreakingStrategy::Greedy);
    assert_refused(&root, "DF");
}

#[test]
fn test_breadth_first_refuses_joining_edge() {
    let root = joining_edge_graph(LayeringStrategy::BfModelOrder);
    assert_refused(&root, "BF");
}

#[test]
fn test_depth_first_keeps_valid_layering_of_joining_edge() {
    let root = joining_edge_graph(LayeringStrategy::DfModelOrder);
    layout(&root);
    let children: Vec<ElkNodeRef> = root.borrow_mut().children().iter().cloned().collect();
    let n1_x = children[1].borrow_mut().connectable().shape().x();
    let n2_x = children[2].borrow_mut().connectable().shape().x();
    assert!(n2_x < n1_x, "expected n2.x ({n2_x}) < n1.x ({n1_x})");
}

#[test]
fn test_model_order_cycle_breaking_reverses_backward_edge() {
    for layering in [
        LayeringStrategy::BfModelOrder,
        LayeringStrategy::DfModelOrder,
    ] {
        let root = backward_edge_graph(layering, CycleBreakingStrategy::ModelOrder);
        layout(&root);
        let children: Vec<ElkNodeRef> = root.borrow_mut().children().iter().cloned().collect();
        let n0_x = children[0].borrow_mut().connectable().shape().x();
        let n1_x = children[1].borrow_mut().connectable().shape().x();
        assert!(
            n0_x < n1_x,
            "{layering:?}: expected n0.x ({n0_x}) < n1.x ({n1_x})"
        );
    }
}
