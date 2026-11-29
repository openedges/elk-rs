use std::cmp::Ordering;
use std::sync::Arc;

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::options::edge_label_placement::EdgeLabelPlacement;
use org_eclipse_elk_core::org::eclipse::elk::core::util::adapters::GraphElementAdapter;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;

use crate::org::eclipse::elk::alg::layered::graph::transform::l_graph_adapters::LLabelAdapter;
use crate::org::eclipse::elk::alg::layered::graph::{LEdgeRef, LGraph, LNodeRef, LPortRef, NodeType};
use crate::org::eclipse::elk::alg::layered::options::internal_properties::{
    EndLabelCell, PortRefKey,
};
use crate::org::eclipse::elk::alg::layered::options::{InternalProperties, LayeredOptions};

pub struct EndLabelSorter;

impl ILayoutProcessor<LGraph> for EndLabelSorter {
    fn process(&mut self, layered_graph: &mut LGraph, monitor: &mut dyn IElkProgressMonitor) {
        monitor.begin("Sort end labels", 1.0);

        let mut initialized = false;
        let layers = layered_graph.layers().clone();
        for layer in layers {
            let nodes = layer.lock().nodes().clone();
            for node in nodes {
                if node.lock().node_type() != NodeType::Normal {
                    continue;
                }
                process_node(&node, layered_graph, &mut initialized);
            }
        }

        monitor.done();
    }
}

fn process_node(node: &LNodeRef, layered_graph: &LGraph, initialized: &mut bool) {
    let (end_labels, ports) = {
        let mut node_guard = node.lock();
        if !node_guard
            .shape()
            .graph_element()
            .properties()
            .has_property(InternalProperties::END_LABELS)
        {
            return;
        }
        let map = node_guard.get_property(InternalProperties::END_LABELS);
        let ports = node_guard.ports().clone();
        (map, ports)
    };

    let Some(label_cell_map) = end_labels else {
        return;
    };

    for port in ports {
        if needs_sorting(&port) {
            if !*initialized {
                initialize(layered_graph);
                *initialized = true;
            }
            if let Some(port_label_cell) = label_cell_map.get(&PortRefKey(port.clone())) {
                sort_label_cell(port_label_cell);
            }
        }
    }
}

/// A port requires its end labels to be sorted if there are end labels of at least two edges there.
fn needs_sorting(port: &LPortRef) -> bool {
    let (incoming_edges, outgoing_edges) = {
        let port_guard = port.lock();
        (
            port_guard.incoming_edges().clone(),
            port_guard.outgoing_edges().clone(),
        )
    };

    let mut edges_with_end_labels = 0usize;

    for in_edge in incoming_edges {
        let labels = in_edge.lock().labels().clone();
        let has_head = labels.iter().any(|label| {
            label
                .lock()
                .get_property(LayeredOptions::EDGE_LABELS_PLACEMENT)
                == Some(EdgeLabelPlacement::Head)
        });
        if has_head {
            edges_with_end_labels += 1;
        }
    }

    for out_edge in outgoing_edges {
        let labels = out_edge.lock().labels().clone();
        let has_tail = labels.iter().any(|label| {
            label
                .lock()
                .get_property(LayeredOptions::EDGE_LABELS_PLACEMENT)
                == Some(EdgeLabelPlacement::Tail)
        });
        if has_tail {
            edges_with_end_labels += 1;
        }
    }

    edges_with_end_labels >= 2
}

/// Assigns ascending IDs to all nodes and ports in layer order.
fn initialize(layered_graph: &LGraph) {
    let mut next_element_id = 0i32;
    for layer in layered_graph.layers() {
        let nodes = layer.lock().nodes().clone();
        for node in nodes {
            let ports = {
                let mut node_guard = node.lock();
                node_guard.shape().graph_element().id = next_element_id;
                next_element_id += 1;
                node_guard.ports().clone()
            };
            for port in ports {
                let mut port_guard = port.lock();
                port_guard.shape().graph_element().id = next_element_id;
                next_element_id += 1;
            }
        }
    }
}

struct LabelGroup {
    edge: Option<LEdgeRef>,
    sort_key: (i32, i32, i32),
    labels: Vec<LLabelAdapter>,
}

fn edge_sort_key(edge: Option<&LEdgeRef>) -> (i32, i32, i32) {
    let Some(edge) = edge else {
        return (i32::MAX, i32::MAX, i32::MIN);
    };
    let (source_port, target_port) = {
        let edge_guard = edge.lock();
        (edge_guard.source(), edge_guard.target())
    };
    let source_port_id = source_port
        .map(|port| port.lock().shape().graph_element().id)
        .unwrap_or(i32::MAX);
    let (target_node_id, target_port_id) = match target_port {
        Some(port) => {
            let (port_id, node) = {
                let mut port_guard = port.lock();
                (port_guard.shape().graph_element().id, port_guard.node())
            };
            let node_id = node
                .map(|n| n.lock().shape().graph_element().id)
                .unwrap_or(i32::MAX);
            (node_id, port_id)
        }
        None => (i32::MAX, i32::MIN),
    };
    (source_port_id, target_node_id, target_port_id)
}

fn compare_label_groups(group1: &LabelGroup, group2: &LabelGroup) -> Ordering {
    let (src1, tgt_node1, tgt_port1) = group1.sort_key;
    let (src2, tgt_node2, tgt_port2) = group2.sort_key;

    let source_port_diff = src1.cmp(&src2);
    if source_port_diff != Ordering::Equal {
        return source_port_diff;
    }

    let target_node_diff = tgt_node1.cmp(&tgt_node2);
    if target_node_diff != Ordering::Equal {
        return target_node_diff;
    }

    // Compare target ports backwards (matching Java EndLabelSorter.LABEL_GROUP_COMPARATOR).
    tgt_port2.cmp(&tgt_port1)
}

fn sort_label_cell(port_label_cell: &EndLabelCell) {
    let labels = {
        let cell_guard = port_label_cell.lock();
        cell_guard.labels().clone()
    };

    // Group labels by their END_LABEL_EDGE preserving deterministic insertion order
    // (matching Java LinkedHashMap in ELK #1217).
    let mut label_groups: Vec<LabelGroup> = Vec::new();
    for label in labels {
        let edge = label
            .get_property(InternalProperties::END_LABEL_EDGE)
            .and_then(|weak| weak.upgrade());
        if let Some(group) = label_groups.iter_mut().find(|group| match (&group.edge, &edge) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }) {
            group.labels.push(label);
        } else {
            let sort_key = edge_sort_key(edge.as_ref());
            label_groups.push(LabelGroup {
                edge,
                sort_key,
                labels: vec![label],
            });
        }
    }

    label_groups.sort_by(compare_label_groups);

    // Re-add the label cell's labels in the proper order without recomputing cell size.
    let mut cell_guard = port_label_cell.lock();
    let cell_labels = cell_guard.labels_mut();
    cell_labels.clear();
    for group in label_groups {
        cell_labels.extend(group.labels);
    }
}
