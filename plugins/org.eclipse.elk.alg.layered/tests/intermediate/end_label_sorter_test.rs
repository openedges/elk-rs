#![allow(clippy::mutable_key_type)]

use std::sync::Arc;

use org_eclipse_elk_alg_common::org::eclipse::elk::alg::common::nodespacing::LabelCell;
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::graph::transform::l_graph_adapters::LLabelAdapter;
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::graph::transform::LGraphAdapters;
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::graph::{
    LEdge, LGraph, LGraphRef, LLabel, LLabelRef, LNode, LNodeRef, LPort, LPortRef, Layer, NodeType,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::intermediate::EndLabelSorter;
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::options::internal_properties::{
    EndLabelMap, PortRefKey,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::options::{
    InternalProperties, LayeredOptions,
};
use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::options::edge_label_placement::EdgeLabelPlacement;
use org_eclipse_elk_core::org::eclipse::elk::core::util::adapters::LabelAdapter;
use org_eclipse_elk_core::org::eclipse::elk::core::util::NullElkProgressMonitor;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::elk_mutex::Mutex;

fn add_normal_node(graph: &LGraphRef, layer: &Arc<Mutex<Layer>>) -> LNodeRef {
    let node = LNode::new(graph);
    node.lock().set_node_type(NodeType::Normal);
    LNode::set_layer(&node, Some(layer.clone()));
    node
}

fn add_port(node: &LNodeRef) -> LPortRef {
    let port = LPort::new();
    LPort::set_node(&port, Some(node.clone()));
    port
}

fn add_edge_with_head_label(
    src_port: &LPortRef,
    tgt_port: &LPortRef,
    text: &str,
) -> (Arc<Mutex<LEdge>>, LLabelRef) {
    let edge = LEdge::new();
    LEdge::set_source(&edge, Some(src_port.clone()));
    LEdge::set_target(&edge, Some(tgt_port.clone()));

    let label = Arc::new(Mutex::new(LLabel::with_text(text)));
    {
        let mut label_guard = label.lock();
        label_guard.set_property(
            LayeredOptions::EDGE_LABELS_PLACEMENT,
            Some(EdgeLabelPlacement::Head),
        );
        label_guard.set_property(
            InternalProperties::END_LABEL_EDGE,
            Some(Arc::downgrade(&edge)),
        );
    }
    edge.lock().labels_mut().push(label.clone());
    (edge, label)
}

#[test]
fn test_end_label_sorter_orders_by_source_port_order() {
    let graph = LGraph::new();
    let layer0 = Layer::new(&graph);
    let layer1 = Layer::new(&graph);
    {
        let mut g = graph.lock();
        g.layers_mut().push(layer0.clone());
        g.layers_mut().push(layer1.clone());
    }

    let n1 = add_normal_node(&graph, &layer0);
    let n2 = add_normal_node(&graph, &layer0);
    let n3 = add_normal_node(&graph, &layer0);
    let target = add_normal_node(&graph, &layer1);

    let p1 = add_port(&n1);
    let p2 = add_port(&n2);
    let p3 = add_port(&n3);
    let target_port = add_port(&target);

    // Insert labels in reverse source order: "c" (n3), "a" (n1), "b" (n2)
    let (_e3, label_c) = add_edge_with_head_label(&p3, &target_port, "c");
    let (_e1, label_a) = add_edge_with_head_label(&p1, &target_port, "a");
    let (_e2, label_b) = add_edge_with_head_label(&p2, &target_port, "b");

    let mut cell: LabelCell<LLabelAdapter, LLabelRef> = LabelCell::new(1.0);
    cell.add_label(LGraphAdapters::adapt_label(label_c));
    cell.add_label(LGraphAdapters::adapt_label(label_a));
    cell.add_label(LGraphAdapters::adapt_label(label_b));
    let cell_arc = Arc::new(Mutex::new(cell));

    let mut end_labels: EndLabelMap = std::collections::HashMap::new();
    end_labels.insert(PortRefKey(target_port.clone()), cell_arc.clone());
    target
        .lock()
        .set_property(InternalProperties::END_LABELS, Some(end_labels));

    let mut sorter = EndLabelSorter;
    let mut monitor = NullElkProgressMonitor;
    sorter.process(&mut graph.lock(), &mut monitor);

    let ordered: Vec<String> = cell_arc
        .lock()
        .labels()
        .iter()
        .map(|label| label.get_text())
        .collect();

    assert_eq!(ordered, vec!["a", "b", "c"]);
}

#[test]
fn test_end_label_sorter_preserves_insertion_order_for_parallel_edges() {
    // ELK #1217: labels on parallel edges with identical source/target ports keep deterministic
    // insertion order (LinkedHashMap behavior).
    let graph = LGraph::new();
    let layer0 = Layer::new(&graph);
    let layer1 = Layer::new(&graph);
    {
        let mut g = graph.lock();
        g.layers_mut().push(layer0.clone());
        g.layers_mut().push(layer1.clone());
    }

    let src = add_normal_node(&graph, &layer0);
    let tgt = add_normal_node(&graph, &layer1);
    let src_port = add_port(&src);
    let tgt_port = add_port(&tgt);

    let (_e1, l1) = add_edge_with_head_label(&src_port, &tgt_port, "first");
    let (_e2, l2) = add_edge_with_head_label(&src_port, &tgt_port, "second");
    let (_e3, l3) = add_edge_with_head_label(&src_port, &tgt_port, "third");

    let mut cell: LabelCell<LLabelAdapter, LLabelRef> = LabelCell::new(1.0);
    cell.add_label(LGraphAdapters::adapt_label(l1));
    cell.add_label(LGraphAdapters::adapt_label(l2));
    cell.add_label(LGraphAdapters::adapt_label(l3));
    let cell_arc = Arc::new(Mutex::new(cell));

    let mut end_labels: EndLabelMap = std::collections::HashMap::new();
    end_labels.insert(PortRefKey(tgt_port), cell_arc.clone());
    tgt.lock()
        .set_property(InternalProperties::END_LABELS, Some(end_labels));

    let mut sorter = EndLabelSorter;
    let mut monitor = NullElkProgressMonitor;
    sorter.process(&mut graph.lock(), &mut monitor);

    let ordered: Vec<String> = cell_arc
        .lock()
        .labels()
        .iter()
        .map(|label| label.get_text())
        .collect();

    assert_eq!(ordered, vec!["first", "second", "third"]);
}
