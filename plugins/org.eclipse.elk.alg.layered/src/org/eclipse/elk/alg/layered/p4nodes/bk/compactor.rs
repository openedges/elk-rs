use std::collections::VecDeque;
use std::sync::LazyLock;

use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

use crate::org::eclipse::elk::alg::layered::graph::LGraph;
use crate::org::eclipse::elk::alg::layered::options::{
    EdgeStraighteningStrategy, InternalProperties, LayeredOptions, Spacings,
};

use super::aligned_layout::{BKAlignedLayout, HDirection, VDirection};
use super::i_compactor::ICompactor;
use super::neighborhood_information::NeighborhoodInformation;
use super::threshold_strategy::{
    NullThresholdStrategy, SimpleThresholdStrategy, ThresholdStrategy,
};
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;

static BK_REVERSE_SINK_QUEUE: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os("ELK_BK_REVERSE_SINK_QUEUE").is_some());

pub struct BKCompactor {
    spacings: Spacings,
    spacing_node_node: f64,
    threshold_strategy: Box<dyn ThresholdStrategy>,
    /// Maps `sink_id` -> slot index in `class_nodes` (`usize::MAX` if not yet created).
    sink_slot: Vec<usize>,
    class_nodes: Vec<ClassNode>,
    sink_order: Vec<usize>,
}

impl BKCompactor {
    pub fn new(graph: &mut LGraph) -> Self {
        let spacings = graph
            .get_property(InternalProperties::SPACINGS)
            .unwrap_or_else(|| panic!("Missing spacings configuration for BK compactor"));
        let spacing_node_node = graph
            .get_property(LayeredOptions::SPACING_NODE_NODE)
            .unwrap_or(0.0);
        let edge_straightening = graph
            .get_property(LayeredOptions::NODE_PLACEMENT_BK_EDGE_STRAIGHTENING)
            .unwrap_or(EdgeStraighteningStrategy::ImproveStraightness);

        let threshold_strategy: Box<dyn ThresholdStrategy> = match edge_straightening {
            EdgeStraighteningStrategy::ImproveStraightness => {
                Box::new(SimpleThresholdStrategy::new())
            }
            EdgeStraighteningStrategy::None => Box::new(NullThresholdStrategy::new()),
        };

        BKCompactor {
            spacings,
            spacing_node_node,
            threshold_strategy,
            sink_slot: Vec::new(),
            class_nodes: Vec::new(),
            sink_order: Vec::new(),
        }
    }

    fn place_block(
        &mut self,
        root_id: usize,
        bal: &mut BKAlignedLayout,
        ni: &NeighborhoodInformation,
    ) {
        let trace_place_block = ElkTrace::global().bk_place_block;
        if bal.y[root_id].is_some() {
            return;
        }

        let vdir = bal
            .vdir
            .expect("BK compactor requires a vertical direction");

        let mut is_initial_assignment = true;
        bal.y[root_id] = Some(0.0);
        if trace_place_block {
            eprintln!("bk-place-block: start root={root_id} vdir={:?}", vdir);
        }

        let mut current = root_id;
        let mut thresh = match vdir {
            VDirection::Down => f64::NEG_INFINITY,
            VDirection::Up => f64::INFINITY,
        };

        let max_steps = bal.align.len().max(1);
        let mut steps = 0usize;
        loop {
            let neighbor_opt = match vdir {
                VDirection::Up => ni.lower_neighbor(current),
                VDirection::Down => ni.upper_neighbor(current),
            };

            if let Some(neighbor_id) = neighbor_opt {
                let neighbor_root = bal.root[neighbor_id];

                ensure_sufficient_stack(|| self.place_block(neighbor_root, bal, ni));

                thresh = self
                    .threshold_strategy
                    .calculate_threshold(bal, ni, thresh, root_id, current);

                if bal.sink[root_id] == root_id {
                    bal.sink[root_id] = bal.sink[neighbor_root];
                    if trace_place_block {
                        eprintln!(
                            "bk-place-block: root={root_id} adopt-sink from neighbor_root={neighbor_root} sink={}",
                            bal.sink[root_id]
                        );
                    }
                }

                if bal.sink[root_id] == bal.sink[neighbor_root] {
                    if trace_place_block {
                        eprintln!(
                            "bk-place-block: root={root_id} same-class neighbor_root={neighbor_root} sink={}",
                            bal.sink[root_id]
                        );
                    }
                    let spacing = self.spacings.get_vertical_spacing_fast(
                        ni.node_type[current],
                        ni.node_has_individual_spacing[current],
                        &ni.nodes_by_id[current],
                        ni.node_type[neighbor_id],
                        ni.node_has_individual_spacing[neighbor_id],
                        &ni.nodes_by_id[neighbor_id],
                    );

                    if vdir == VDirection::Up {
                        let new_position = bal.y[neighbor_root].unwrap_or(0.0)
                            + bal.inner_shift[neighbor_id]
                            - ni.node_margin_top[neighbor_id]
                            - spacing
                            - ni.node_margin_bottom[current]
                            - ni.node_size_y[current]
                            - bal.inner_shift[current];

                        let current_position = bal.y[root_id].unwrap_or(0.0);
                        let updated = if is_initial_assignment {
                            is_initial_assignment = false;
                            new_position.min(thresh)
                        } else {
                            current_position.min(new_position.min(thresh))
                        };
                        bal.y[root_id] = Some(updated);
                        if trace_place_block {
                            eprintln!(
                                "bk-place-block: root={root_id} current={current} neighbor_root={neighbor_root} new={new_position:.3} thresh={thresh:.3} updated={updated:.3} spacing={spacing:.3} up"
                            );
                        }
                    } else {
                        let new_position = bal.y[neighbor_root].unwrap_or(0.0)
                            + bal.inner_shift[neighbor_id]
                            + ni.node_size_y[neighbor_id]
                            + ni.node_margin_bottom[neighbor_id]
                            + spacing
                            + ni.node_margin_top[current]
                            - bal.inner_shift[current];

                        let current_position = bal.y[root_id].unwrap_or(0.0);
                        let updated = if is_initial_assignment {
                            is_initial_assignment = false;
                            new_position.max(thresh)
                        } else {
                            current_position.max(new_position.max(thresh))
                        };
                        bal.y[root_id] = Some(updated);
                        if trace_place_block {
                            let neighbor_inner = bal.inner_shift[neighbor_id];
                            let current_inner = bal.inner_shift[current];
                            let neighbor_size = ni.node_size_y[neighbor_id];
                            let neighbor_margin_bottom = ni.node_margin_bottom[neighbor_id];
                            let current_margin_top = ni.node_margin_top[current];
                            let neighbor_root_y = bal.y[neighbor_root].unwrap_or(0.0);
                            let current_name =
                                ni.nodes_by_id[current].lock().designation().to_string();
                            let neighbor_name =
                                ni.nodes_by_id[neighbor_id].lock().designation().to_string();
                            eprintln!(
                                "bk-place-block: root={root_id} current={current}({current_name}) neighbor_id={neighbor_id}({neighbor_name}) neighbor_root={neighbor_root} new={new_position:.3} thresh={thresh:.3} updated={updated:.3} spacing={spacing:.3} down comp=(y_nr={neighbor_root_y:.3},inner_n={neighbor_inner:.3},size_n={neighbor_size:.3},mb_n={neighbor_margin_bottom:.3},mt_c={current_margin_top:.3},inner_c={current_inner:.3})"
                            );
                        }
                    }
                } else {
                    let sink_id = bal.sink[root_id];
                    let neighbor_sink_id = bal.sink[neighbor_root];
                    if trace_place_block {
                        eprintln!(
                            "bk-place-block: root={root_id} different-class sink={sink_id} neighbor_root={neighbor_root} neighbor_sink={neighbor_sink_id}"
                        );
                    }

                    if vdir == VDirection::Up {
                        let required_space = bal.y[root_id].unwrap_or(0.0)
                            + bal.inner_shift[current]
                            + ni.node_size_y[current]
                            + ni.node_margin_bottom[current]
                            + self.spacing_node_node
                            - (bal.y[neighbor_root].unwrap_or(0.0)
                                + bal.inner_shift[neighbor_id]
                                - ni.node_margin_top[neighbor_id]);
                        self.add_class_edge(sink_id, neighbor_sink_id, required_space);
                        if trace_place_block {
                            eprintln!(
                                "bk-place-block: class-edge root={root_id} sink={sink_id} neighbor_root={neighbor_root} neighbor_sink={neighbor_sink_id} required={required_space:.3} up"
                            );
                        }
                    } else {
                        let required_space = bal.y[root_id].unwrap_or(0.0)
                            + bal.inner_shift[current]
                            - ni.node_margin_top[current]
                            - bal.y[neighbor_root].unwrap_or(0.0)
                            - bal.inner_shift[neighbor_id]
                            - ni.node_size_y[neighbor_id]
                            - ni.node_margin_bottom[neighbor_id]
                            - self.spacing_node_node;
                        self.add_class_edge(sink_id, neighbor_sink_id, required_space);
                        if trace_place_block {
                            eprintln!(
                                "bk-place-block: class-edge root={root_id} sink={sink_id} neighbor_root={neighbor_root} neighbor_sink={neighbor_sink_id} required={required_space:.3} down"
                            );
                        }
                    }
                }
            } else {
                thresh = self
                    .threshold_strategy
                    .calculate_threshold(bal, ni, thresh, root_id, current);
            }

            current = bal.align[current];
            if current == root_id || steps >= max_steps {
                if steps >= max_steps && ElkTrace::global().bk_guard {
                    eprintln!(
                        "bk-guard: place_block loop hit max_steps root_id={} current={} max_steps={}",
                        root_id, current, max_steps
                    );
                }
                break;
            }
            steps += 1;
        }

        if trace_place_block {
            let final_y = bal.y[root_id].unwrap_or(0.0);
            eprintln!("bk-place-block: done root={root_id} final_y={final_y:.3}");
        }
        self.threshold_strategy.finish_block(root_id);
    }

    #[inline]
    fn get_or_insert_class_slot(&mut self, sink_id: usize) -> usize {
        let slot = self.sink_slot[sink_id];
        if slot != usize::MAX {
            return slot;
        }
        let new_slot = self.class_nodes.len();
        self.sink_slot[sink_id] = new_slot;
        self.class_nodes.push(ClassNode::new());
        self.sink_order.push(sink_id);
        new_slot
    }

    fn add_class_edge(&mut self, source_id: usize, target_id: usize, separation: f64) {
        let src_slot = self.get_or_insert_class_slot(source_id);
        let tgt_slot = self.get_or_insert_class_slot(target_id);
        self.class_nodes[tgt_slot].indegree += 1;
        self.class_nodes[src_slot].outgoing.push(ClassEdge {
            target_slot: tgt_slot,
            separation,
        });
    }

    fn place_classes(&mut self, bal: &mut BKAlignedLayout, vdir: VDirection) {
        if self.sink_order.is_empty() {
            return;
        }
        let reverse = *BK_REVERSE_SINK_QUEUE;
        if ElkTrace::global().bk_classes {
            let iter: Box<dyn Iterator<Item = &usize>> = if reverse {
                Box::new(self.sink_order.iter().rev())
            } else {
                Box::new(self.sink_order.iter())
            };
            for &id in iter {
                let slot = self.sink_slot[id];
                let node = &self.class_nodes[slot];
                eprintln!(
                    "bk-classes: sink={} indegree={} outgoing={}",
                    id,
                    node.indegree,
                    node.outgoing.len()
                );
            }
        }
        let mut sinks: VecDeque<usize> = VecDeque::new();
        if reverse {
            for &id in self.sink_order.iter().rev() {
                let slot = self.sink_slot[id];
                if self.class_nodes[slot].indegree == 0 {
                    sinks.push_back(slot);
                }
            }
        } else {
            for &id in &self.sink_order {
                let slot = self.sink_slot[id];
                if self.class_nodes[slot].indegree == 0 {
                    sinks.push_back(slot);
                }
            }
        }

        while let Some(slot) = sinks.pop_front() {
            let class_shift = {
                let node = &mut self.class_nodes[slot];
                if node.class_shift.is_none() {
                    node.class_shift = Some(0.0);
                }
                node.class_shift.unwrap_or(0.0)
            };

            let num_out = self.class_nodes[slot].outgoing.len();
            for i in 0..num_out {
                let edge = self.class_nodes[slot].outgoing[i];
                let target = &mut self.class_nodes[edge.target_slot];
                let candidate = class_shift + edge.separation;
                if target.class_shift.is_none() {
                    target.class_shift = Some(candidate);
                } else if vdir == VDirection::Down {
                    target.class_shift = Some(target.class_shift.unwrap().min(candidate));
                } else {
                    target.class_shift = Some(target.class_shift.unwrap().max(candidate));
                }

                if target.indegree > 0 {
                    target.indegree -= 1;
                }
                if target.indegree == 0 {
                    sinks.push_back(edge.target_slot);
                }
            }
        }

        for &id in &self.sink_order {
            let slot = self.sink_slot[id];
            if let Some(shift) = self.class_nodes[slot].class_shift {
                bal.shift[id] = shift;
            }
        }
    }

    fn apply_final_coordinates(
        &self,
        bal: &mut BKAlignedLayout,
        vdir: VDirection,
        range: std::ops::Range<usize>,
    ) {
        for node_idx in range {
            let root_id = bal.root[node_idx];
            let root_y = bal.y[root_id].unwrap_or(0.0);
            bal.y[node_idx] = Some(root_y);

            if node_idx == root_id {
                let sink_shift = bal.shift[bal.sink[node_idx]];
                let apply_shift = (vdir == VDirection::Up && sink_shift > f64::NEG_INFINITY)
                    || (vdir == VDirection::Down && sink_shift < f64::INFINITY);
                if apply_shift {
                    bal.y[node_idx] = Some(root_y + sink_shift);
                }
            }
        }
    }
}

impl ICompactor for BKCompactor {
    fn horizontal_compaction(&mut self, bal: &mut BKAlignedLayout, ni: &NeighborhoodInformation) {
        let vdir = bal
            .vdir
            .expect("BK compactor requires a vertical direction");
        let hdir = bal
            .hdir
            .expect("BK compactor requires a horizontal direction");

        let node_count = ni.node_count;
        let shift_init = if vdir == VDirection::Up {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
        for id in 0..node_count {
            bal.sink[id] = id;
            bal.shift[id] = shift_init;
        }
        for &id in &self.sink_order {
            self.sink_slot[id] = usize::MAX;
        }
        if self.sink_slot.len() < node_count {
            self.sink_slot.resize(node_count, usize::MAX);
        }
        self.class_nodes.clear();
        self.sink_order.clear();

        self.threshold_strategy.init(node_count);
        for y in &mut bal.y {
            *y = None;
        }

        let layer_count = ni.layer_count;
        for l_step in 0..layer_count {
            let layer_idx = if hdir == HDirection::Left {
                layer_count - 1 - l_step
            } else {
                l_step
            };
            let range = ni.layer_range(layer_idx);
            let len = range.end - range.start;
            for n_step in 0..len {
                let id = if vdir == VDirection::Up {
                    range.end - 1 - n_step
                } else {
                    range.start + n_step
                };
                if bal.root[id] == id {
                    self.place_block(id, bal, ni);
                }
            }
        }

        self.place_classes(bal, vdir);

        for l_step in 0..layer_count {
            let layer_idx = if hdir == HDirection::Left {
                layer_count - 1 - l_step
            } else {
                l_step
            };
            self.apply_final_coordinates(bal, vdir, ni.layer_range(layer_idx));
        }

        self.threshold_strategy.post_process(bal, ni);
    }
}

struct ClassNode {
    class_shift: Option<f64>,
    outgoing: Vec<ClassEdge>,
    indegree: usize,
}

impl ClassNode {
    fn new() -> Self {
        ClassNode {
            class_shift: None,
            outgoing: Vec::new(),
            indegree: 0,
        }
    }
}

#[derive(Clone, Copy)]
struct ClassEdge {
    target_slot: usize,
    separation: f64,
}
