use std::collections::HashMap;

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;

use crate::org::eclipse::elk::alg::mrtree::graph::{TGraphRef, TNodeRef};
use crate::org::eclipse::elk::alg::mrtree::options::{InternalProperties, MrTreeOptions};

#[derive(Default)]
pub struct LevelProcessor {
    levels: Vec<i32>,
    // Public TGraphs can also contain sparse or negative IDs.
    other_levels: HashMap<i32, i32>,
}

impl ILayoutProcessor<TGraphRef> for LevelProcessor {
    fn process(&mut self, graph: &mut TGraphRef, progress_monitor: &mut dyn IElkProgressMonitor) {
        progress_monitor.begin("Processor compute level", 1.0);

        let nodes = graph.lock().nodes().clone();
        self.levels.clear();
        self.levels.resize(nodes.len(), 0);
        self.other_levels.clear();
        let mut current: Vec<TNodeRef> = nodes
            .iter()
            .filter(|node| {
                node.lock()
                    .get_property(InternalProperties::ROOT)
                    .unwrap_or(false)
            })
            .cloned()
            .collect();
        let mut next = Vec::new();
        let mut level = 0;
        while !current.is_empty() {
            for node in current.drain(..) {
                let guard = node.lock();
                let id = guard.id();
                if let Some(slot) = self.levels.get_mut(id as usize) {
                    *slot = level;
                } else {
                    self.other_levels.insert(id, level);
                }
                next.extend_from_slice(guard.children_ref());
            }
            std::mem::swap(&mut current, &mut next);
            level += 1;
        }

        for node in nodes {
            let mut guard = node.lock();
            let id = guard.id();
            let level = self
                .levels
                .get(id as usize)
                .or_else(|| self.other_levels.get(&id))
                .copied()
                .unwrap_or(0);
            guard.set_property(MrTreeOptions::TREE_LEVEL, Some(level));
        }

        progress_monitor.done();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::org::eclipse::elk::alg::mrtree::graph::{TGraph, TNode};
    use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;

    #[test]
    fn levels_follow_last_breadth_first_visit_for_shared_ids() {
        use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkReflect;
        ElkReflect::register_default_clone::<bool>();
        ElkReflect::register_default_clone::<i32>();
        let mut graph = TGraph::new();
        let root = TNode::new(-1, Some(graph.clone()));
        root.lock()
            .set_property(InternalProperties::ROOT, Some(true));
        let child = TNode::new(0, Some(graph.clone()));
        let duplicate = TNode::new(-1, Some(graph.clone()));
        let far_id = TNode::new(i32::MAX, Some(graph.clone()));
        let unreachable = TNode::new(1, Some(graph.clone()));
        TNode::add_child(&root, &child);
        TNode::add_child(&child, &duplicate);
        TNode::add_child(&duplicate, &far_id);

        let mut processor = LevelProcessor::default();
        processor.process(&mut graph, &mut BasicProgressMonitor::new());
        for (node, level) in [
            (root, 2),
            (child, 1),
            (duplicate, 2),
            (far_id, 3),
            (unreachable, 0),
        ] {
            assert_eq!(
                node.lock().get_property(MrTreeOptions::TREE_LEVEL),
                Some(level)
            );
        }

        let mut next = TGraph::new();
        let previous_id = TNode::new(-1, Some(next.clone()));
        processor.process(&mut next, &mut BasicProgressMonitor::new());
        assert_eq!(
            previous_id.lock().get_property(MrTreeOptions::TREE_LEVEL),
            Some(0)
        );
    }
}
