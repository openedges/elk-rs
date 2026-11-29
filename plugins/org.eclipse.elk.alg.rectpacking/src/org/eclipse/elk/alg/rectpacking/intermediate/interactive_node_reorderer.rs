use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef;

use crate::org::eclipse::elk::alg::rectpacking::options::RectPackingOptions;

pub struct InteractiveNodeReorderer;

impl ILayoutProcessor<ElkNodeRef> for InteractiveNodeReorderer {
    fn process(&mut self, graph: &mut ElkNodeRef, progress_monitor: &mut dyn IElkProgressMonitor) {
        progress_monitor.begin("Interactive Node Reorderer", 1.0);
        let mut rectangles = collect_children(graph);
        let mut fixed_nodes: Vec<(usize, ElkNodeRef)> = Vec::new();

        for rect in &rectangles {
            let has_property = {
                let mut rect_mut = rect.borrow_mut();
                rect_mut
                    .connectable()
                    .shape()
                    .graph_element()
                    .properties_mut()
                    .has_property(RectPackingOptions::DESIRED_POSITION)
            };
            if has_property {
                let order = fixed_nodes.len();
                fixed_nodes.push((order, rect.clone()));
            }
        }

        rectangles.retain(|node| !fixed_nodes.iter().any(|(_, f)| std::rc::Rc::ptr_eq(f, node)));

        // Nodes with the same desired position are sorted later node first, since inserting them at the same index
        // below reverses them again, so that they keep their model order. Comparing their model order instead of
        // returning a constant keeps the comparator consistent, which the sort requires.
        fixed_nodes.sort_by(|(order_a, a), (order_b, b)| {
            let position_a = get_desired_position(a);
            let position_b = get_desired_position(b);
            if position_a == position_b {
                order_b.cmp(order_a)
            } else {
                position_a.cmp(&position_b)
            }
        });

        for (_, node) in fixed_nodes {
            let position = get_desired_position(&node);
            let insert_pos = position.min(rectangles.len() as i32).max(0) as usize;
            rectangles.insert(insert_pos, node);
        }

        for (index, node) in rectangles.iter().enumerate() {
            let mut node_mut = node.borrow_mut();
            node_mut
                .connectable()
                .shape()
                .graph_element()
                .properties_mut()
                .set_property(RectPackingOptions::CURRENT_POSITION, Some(index as i32));
        }

        reorder_children(graph, rectangles);
        progress_monitor.done();
    }
}

fn collect_children(graph: &ElkNodeRef) -> Vec<ElkNodeRef> {
    let mut graph_mut = graph.borrow_mut();
    graph_mut.children().iter().cloned().collect()
}

fn reorder_children(graph: &ElkNodeRef, new_order: Vec<ElkNodeRef>) {
    let mut graph_mut = graph.borrow_mut();
    let children = graph_mut.children();
    while !children.is_empty() {
        children.remove_at(0);
    }
    for child in new_order {
        children.add(child);
    }
}

fn get_desired_position(node: &ElkNodeRef) -> i32 {
    let mut node_mut = node.borrow_mut();
    node_mut
        .connectable()
        .shape()
        .graph_element()
        .properties_mut()
        .get_property(RectPackingOptions::DESIRED_POSITION)
        .unwrap_or(-1)
}
