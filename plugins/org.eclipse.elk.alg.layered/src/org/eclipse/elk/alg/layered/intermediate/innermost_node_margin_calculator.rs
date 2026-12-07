use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::math::elk_rectangle::ElkRectangle;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;

use crate::org::eclipse::elk::alg::layered::graph::LGraph;

pub struct InnermostNodeMarginCalculator;

impl ILayoutProcessor<LGraph> for InnermostNodeMarginCalculator {
    fn process(&mut self, layered_graph: &mut LGraph, monitor: &mut dyn IElkProgressMonitor) {
        monitor.begin("Node margin calculation", 1.0);

        // Equivalent to LGraphAdapters::adapt(layered_graph, false, false, |_| true) +
        // NodeMarginCalculator::exclude_edge_head_tail_labels().process(), computing the
        // exact same bounding-box union directly on LGraph layers without allocating
        // intermediate graph/node/port/label adapters.
        let mut element_box = ElkRectangle::new();
        for layer in layered_graph.layers() {
            let layer_guard = layer.lock();
            for node in layer_guard.nodes() {
                let mut node_guard = node.lock();
                let node_pos = *node_guard.shape().position_ref();
                let node_size = *node_guard.shape().size_ref();
                let mut bounding_box =
                    ElkRectangle::with_values(node_pos.x, node_pos.y, node_size.x, node_size.y);

                for label in node_guard.labels() {
                    let mut label_guard = label.lock();
                    let label_pos = *label_guard.shape().position_ref();
                    let label_size = *label_guard.shape().size_ref();
                    element_box.x = label_pos.x + node_pos.x;
                    element_box.y = label_pos.y + node_pos.y;
                    element_box.width = label_size.x;
                    element_box.height = label_size.y;
                    bounding_box.union(&element_box);
                }

                for port in node_guard.ports() {
                    let mut port_guard = port.lock();
                    let port_pos = *port_guard.shape().position_ref();
                    let port_size = *port_guard.shape().size_ref();
                    let port_x = port_pos.x + node_pos.x;
                    let port_y = port_pos.y + node_pos.y;

                    element_box.x = port_x;
                    element_box.y = port_y;
                    element_box.width = port_size.x;
                    element_box.height = port_size.y;
                    bounding_box.union(&element_box);

                    for label in port_guard.labels() {
                        let mut label_guard = label.lock();
                        let label_pos = *label_guard.shape().position_ref();
                        let label_size = *label_guard.shape().size_ref();
                        element_box.x = label_pos.x + port_x;
                        element_box.y = label_pos.y + port_y;
                        element_box.width = label_size.x;
                        element_box.height = label_size.y;
                        bounding_box.union(&element_box);
                    }
                }

                let margin = node_guard.margin();
                margin.top = (node_pos.y - bounding_box.y).max(0.0);
                margin.bottom =
                    (bounding_box.y + bounding_box.height - (node_pos.y + node_size.y)).max(0.0);
                margin.left = (node_pos.x - bounding_box.x).max(0.0);
                margin.right =
                    (bounding_box.x + bounding_box.width - (node_pos.x + node_size.x)).max(0.0);
            }
        }

        monitor.done();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use org_eclipse_elk_alg_common::org::eclipse::elk::alg::common::nodespacing::node_dimension_calculation::NodeDimensionCalculation;
    use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;
    use org_eclipse_elk_graph::org::eclipse::elk::graph::util::elk_mutex::Mutex;

    use crate::org::eclipse::elk::alg::layered::graph::transform::LGraphAdapters;
    use crate::org::eclipse::elk::alg::layered::graph::{LLabel, LNode, LPort, Layer};

    #[test]
    fn direct_margin_matches_adapter_node_margin_calculator() {
        // The adapter path clones spacing properties: their types must be registered. Without
        // this the test passes only if another test of the binary ran first.
        crate::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout();

        let make_graph = || {
            let graph_ref = LGraph::new();
            let layer = Layer::new(&graph_ref);
            graph_ref.lock().layers_mut().push(layer.clone());

            let node = LNode::new(&graph_ref);
            {
                let mut n = node.lock();
                n.shape().position().x = 10.0;
                n.shape().position().y = 20.0;
                n.shape().size().x = 50.0;
                n.shape().size().y = 40.0;
                let mut nlabel = LLabel::new();
                nlabel.shape().position().x = -5.0;
                nlabel.shape().position().y = -12.0;
                nlabel.shape().size().x = 30.0;
                nlabel.shape().size().y = 10.0;
                n.labels_mut().push(Arc::new(Mutex::new(nlabel)));
            }
            let port = LPort::new();
            {
                let mut p = port.lock();
                p.shape().position().x = 50.0;
                p.shape().position().y = 35.0;
                p.shape().size().x = 8.0;
                p.shape().size().y = 8.0;
                let mut plabel = LLabel::new();
                plabel.shape().position().x = 10.0;
                plabel.shape().position().y = 4.0;
                plabel.shape().size().x = 20.0;
                plabel.shape().size().y = 12.0;
                p.labels_mut().push(Arc::new(Mutex::new(plabel)));
            }
            LPort::set_node(&port, Some(node.clone()));
            LNode::set_layer(&node, Some(layer));
            (graph_ref, node)
        };

        let (g_direct, n_direct) = make_graph();
        let (g_adapter, n_adapter) = make_graph();

        let mut monitor = BasicProgressMonitor::new();
        {
            let mut g = g_direct.lock();
            InnermostNodeMarginCalculator.process(&mut g, &mut monitor);
        }
        {
            let mut g = g_adapter.lock();
            let adapter = LGraphAdapters::adapt(&mut g, false, false, |_| true);
            NodeDimensionCalculation::get_node_margin_calculator(&adapter)
                .exclude_edge_head_tail_labels()
                .process();
        }

        let m_direct = n_direct.lock().margin().clone();
        let m_adapter = n_adapter.lock().margin().clone();
        assert_eq!(m_direct.top.to_bits(), m_adapter.top.to_bits());
        assert_eq!(m_direct.bottom.to_bits(), m_adapter.bottom.to_bits());
        assert_eq!(m_direct.left.to_bits(), m_adapter.left.to_bits());
        assert_eq!(m_direct.right.to_bits(), m_adapter.right.to_bits());
    }
}
