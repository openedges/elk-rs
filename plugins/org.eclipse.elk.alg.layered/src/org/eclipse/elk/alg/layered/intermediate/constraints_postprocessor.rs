use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;

use crate::org::eclipse::elk::alg::layered::graph::{LGraph, NodeType};
use crate::org::eclipse::elk::alg::layered::options::LayeredOptions;

pub struct ConstraintsPostprocessor;

impl ILayoutProcessor<LGraph> for ConstraintsPostprocessor {
    fn process(&mut self, graph: &mut LGraph, progress_monitor: &mut dyn IElkProgressMonitor) {
        progress_monitor.begin("Constraints Postprocessor", 1.0);

        // Single direct pass over layers: avoids building an ArenaSync and cloning every
        // node/port/edge PropertyMap just to annotate Normal nodes.
        let mut layer_index: i32 = 0;
        for layer_ref in graph.layers() {
            let layer_guard = layer_ref.lock();
            let mut position_index: i32 = 0;
            let mut has_normal_node = false;

            for node_ref in layer_guard.nodes() {
                let mut node_guard = node_ref.lock();
                if node_guard.node_type() != NodeType::Normal {
                    continue;
                }
                has_normal_node = true;
                node_guard.set_property(LayeredOptions::LAYERING_LAYER_ID, Some(layer_index));
                node_guard.set_property(
                    LayeredOptions::CROSSING_MINIMIZATION_POSITION_ID,
                    Some(position_index),
                );
                position_index += 1;
            }

            // Mirror Java: layers without normal nodes do not increase layer id.
            if has_normal_node {
                layer_index += 1;
            }
        }

        progress_monitor.done();
    }
}
