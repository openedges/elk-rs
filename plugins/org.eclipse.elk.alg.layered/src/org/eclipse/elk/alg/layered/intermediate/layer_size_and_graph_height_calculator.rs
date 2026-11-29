use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::math::elk_margin::ElkMargin;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;
use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

use crate::org::eclipse::elk::alg::layered::graph::{LGraph, NodeType};
use crate::org::eclipse::elk::alg::layered::options::LayeredOptions;

pub struct LayerSizeAndGraphHeightCalculator;

impl ILayoutProcessor<LGraph> for LayerSizeAndGraphHeightCalculator {
    fn process(&mut self, layered_graph: &mut LGraph, monitor: &mut dyn IElkProgressMonitor) {
        monitor.begin("Layer size calculation", 1.0);
        let trace_layer_height = ElkTrace::global().layer_height;

        let spacing = spacing_ports_surrounding(layered_graph);

        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut found_nodes = false;

        // Direct single pass over layers: avoids building a full ArenaSync (ports, edges,
        // labels, and PropertyMaps) when only node dimensions/margins and layer sizes are used.
        for layer_ref in layered_graph.layers() {
            let mut layer_guard = layer_ref.lock();
            {
                let size = layer_guard.size();
                size.x = 0.0;
                size.y = 0.0;
            }
            let node_count = layer_guard.nodes().len();
            if node_count == 0 {
                continue;
            }

            found_nodes = true;

            let mut layer_width: f64 = 0.0;
            let mut top = 0.0;
            let mut bottom = 0.0;
            let mut first_trace = None;
            let mut last_trace = None;

            for (idx, node_ref) in layer_guard.nodes().iter().enumerate() {
                let mut node_guard = node_ref.lock();
                let size_x = node_guard.shape().size_ref().x;
                let margin_left = node_guard.margin().left;
                let margin_right = node_guard.margin().right;
                layer_width = layer_width.max(size_x + margin_left + margin_right);

                if idx == 0 {
                    let pos_y = node_guard.shape().position_ref().y;
                    let margin_top = node_guard.margin().top;
                    let nt = node_guard.node_type();
                    let mut t = pos_y - margin_top;
                    if nt == NodeType::ExternalPort {
                        t -= spacing.top;
                    }
                    top = t;
                    if trace_layer_height {
                        let size_y = node_guard.shape().size_ref().y;
                        let margin_bottom = node_guard.margin().bottom;
                        let eid = node_guard.shape().graph_element().id;
                        first_trace = Some((eid, nt, pos_y, size_y, margin_top, margin_bottom));
                    }
                }
                if idx + 1 == node_count {
                    let pos_y = node_guard.shape().position_ref().y;
                    let size_y = node_guard.shape().size_ref().y;
                    let margin_bottom = node_guard.margin().bottom;
                    let nt = node_guard.node_type();
                    let mut b = pos_y + size_y + margin_bottom;
                    if nt == NodeType::ExternalPort {
                        b += spacing.bottom;
                    }
                    bottom = b;
                    if trace_layer_height {
                        let margin_top = node_guard.margin().top;
                        let eid = node_guard.shape().graph_element().id;
                        last_trace = Some((eid, nt, pos_y, size_y, margin_top, margin_bottom));
                    }
                }
            }

            {
                let size = layer_guard.size();
                size.x = layer_width;
                size.y = bottom - top;
            }

            if trace_layer_height {
                eprintln!(
                    "[layer-height] layer nodes={} top={:.1} bottom={:.1} first={:?} last={:?}",
                    node_count,
                    top,
                    bottom,
                    first_trace.unwrap(),
                    last_trace.unwrap()
                );
            }

            min_y = min_y.min(top);
            max_y = max_y.max(bottom);
        }

        if !found_nodes {
            min_y = 0.0;
            max_y = 0.0;
        }

        // Graph-level writes remain on &mut LGraph
        layered_graph.size().y = max_y - min_y;
        layered_graph.offset().y -= min_y;
        if trace_layer_height {
            eprintln!(
                "[layer-height] result min_y={:.1} max_y={:.1} size_y={:.1} offset_y={:.1}",
                min_y,
                max_y,
                layered_graph.size_ref().y,
                layered_graph.offset_ref().y
            );
        }

        monitor.done();
    }
}

fn spacing_ports_surrounding(layered_graph: &mut LGraph) -> ElkMargin {
    if layered_graph
        .graph_element()
        .properties()
        .has_property(LayeredOptions::SPACING_PORTS_SURROUNDING)
    {
        layered_graph
            .get_property(LayeredOptions::SPACING_PORTS_SURROUNDING)
            .unwrap_or_default()
    } else {
        ElkMargin::new()
    }
}
