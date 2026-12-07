use org_eclipse_elk_alg_common::org::eclipse::elk::alg::common::nodespacing::NodeLabelAndSizeCalculator;
use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::options::{CoreOptions, Direction};
use org_eclipse_elk_core::org::eclipse::elk::core::util::adapters::ElkGraphAdapters;
use org_eclipse_elk_core::org::eclipse::elk::core::util::java_math::java_max;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{ElkUtil, IElkProgressMonitor};
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef;

use crate::org::eclipse::elk::alg::rectpacking::options::InternalProperties;

pub struct MinSizePreProcessor;

impl ILayoutProcessor<ElkNodeRef> for MinSizePreProcessor {
    fn process(&mut self, graph: &mut ElkNodeRef, progress_monitor: &mut dyn IElkProgressMonitor) {
        progress_monitor.begin("Min Size Preprocessing", 1.0);
        // Get minimum size based on children.
        let mut min_size = ElkUtil::effective_min_size_constraint_for(graph);

        // Get minimum size based on labels.
        let parent = graph.borrow().parent();
        if let Some(parent) = parent {
            // only possible if a parent exists.
            // Java: NodeLabelAndSizeCalculator.process(graphAdapter, nodeAdapter, false, true).
            // The graph adapter is only asked for the layout direction of the parent.
            let layout_direction = {
                let mut parent_mut = parent.borrow_mut();
                parent_mut
                    .connectable()
                    .shape()
                    .graph_element()
                    .properties()
                    .get_property(CoreOptions::DIRECTION)
                    .unwrap_or(Direction::Undefined)
            };
            let node_adapter = ElkGraphAdapters::adapt_single_node(graph.clone());
            let min_size2 = NodeLabelAndSizeCalculator::process_with_options(
                &node_adapter,
                layout_direction,
                false,
                true,
            );
            min_size.x = java_max(min_size.x, min_size2.x);
            min_size.y = java_max(min_size.y, min_size2.y);
        }

        let mut graph_mut = graph.borrow_mut();
        graph_mut
            .connectable()
            .shape()
            .graph_element()
            .properties_mut()
            .set_property(InternalProperties::MIN_WIDTH, Some(min_size.x));
        graph_mut
            .connectable()
            .shape()
            .graph_element()
            .properties_mut()
            .set_property(InternalProperties::MIN_HEIGHT, Some(min_size.y));
        progress_monitor.done();
    }
}
