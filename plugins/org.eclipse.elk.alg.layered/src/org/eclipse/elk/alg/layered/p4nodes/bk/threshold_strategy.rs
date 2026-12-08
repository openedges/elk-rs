use std::collections::VecDeque;

use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;
use org_eclipse_elk_core::org::eclipse::elk::core::util::java_math::guava_fuzzy_equals;

use super::aligned_layout::{BKAlignedLayout, HDirection, VDirection};
use super::neighborhood_information::NeighborhoodInformation;

const THRESHOLD: f64 = f64::MAX;
const EPSILON: f64 = 0.0001;

pub trait ThresholdStrategy {
    fn init(&mut self, node_count: usize);
    fn finish_block(&mut self, root: usize);
    fn calculate_threshold(
        &mut self,
        bal: &mut BKAlignedLayout,
        ni: &NeighborhoodInformation,
        old_thresh: f64,
        block_root: usize,
        current_node: usize,
    ) -> f64;
    fn post_process(&mut self, bal: &mut BKAlignedLayout, ni: &NeighborhoodInformation);
}

pub struct NullThresholdStrategy;

impl NullThresholdStrategy {
    pub fn new() -> Self {
        NullThresholdStrategy
    }
}

impl Default for NullThresholdStrategy {
    fn default() -> Self {
        Self::new()
    }
}

impl ThresholdStrategy for NullThresholdStrategy {
    fn init(&mut self, _node_count: usize) {}

    fn finish_block(&mut self, _root: usize) {}

    fn calculate_threshold(
        &mut self,
        bal: &mut BKAlignedLayout,
        _ni: &NeighborhoodInformation,
        _old_thresh: f64,
        _block_root: usize,
        _current_node: usize,
    ) -> f64 {
        match bal.vdir {
            Some(VDirection::Up) => f64::INFINITY,
            _ => f64::NEG_INFINITY,
        }
    }

    fn post_process(&mut self, _bal: &mut BKAlignedLayout, _ni: &NeighborhoodInformation) {}
}

pub struct SimpleThresholdStrategy {
    block_finished: Vec<bool>,
    post_process_queue: VecDeque<Postprocessable>,
    post_process_stack: Vec<Postprocessable>,
}

impl SimpleThresholdStrategy {
    pub fn new() -> Self {
        SimpleThresholdStrategy {
            block_finished: Vec::new(),
            post_process_queue: VecDeque::new(),
            post_process_stack: Vec::new(),
        }
    }

    fn pick_edge(
        &mut self,
        bal: &BKAlignedLayout,
        ni: &NeighborhoodInformation,
        mut pp: Postprocessable,
    ) -> Postprocessable {
        let edges = if pp.is_root {
            if bal.hdir == Some(HDirection::Right) {
                ni.in_edges(pp.free)
            } else {
                ni.out_edges(pp.free)
            }
        } else if bal.hdir == Some(HDirection::Left) {
            ni.in_edges(pp.free)
        } else {
            ni.out_edges(pp.free)
        };

        let free_root = bal.root[pp.free];
        let only_dummies = bal.od[free_root];
        let free_su = bal.su[free_root];
        let free_u32 = pp.free as u32;

        let mut has_edges = false;
        for &eid in edges {
            let e = ni.edges[eid as usize];
            if !only_dummies && e.is_in_layer {
                continue;
            }
            if free_su {
                continue;
            }

            has_edges = true;

            let other_u32 = if e.src_node == free_u32 {
                e.tgt_node
            } else {
                e.src_node
            };
            let other_node_id = other_u32 as usize;
            if other_node_id < bal.root.len() {
                let other_root = bal.root[other_node_id];
                if self.block_finished[other_root] {
                    pp.has_edges = true;
                    pp.edge = Some(eid);
                    return pp;
                }
            }
        }

        pp.has_edges = has_edges;
        pp.edge = None;
        pp
    }

    fn get_bound(
        &mut self,
        bal: &mut BKAlignedLayout,
        ni: &NeighborhoodInformation,
        block_node: usize,
        is_root: bool,
    ) -> f64 {
        let trace = ElkTrace::global().bk_thresh;
        let invalid = match bal.vdir {
            Some(VDirection::Up) => f64::INFINITY,
            _ => f64::NEG_INFINITY,
        };

        let pick = self.pick_edge(bal, ni, Postprocessable::new(block_node, is_root));

        if pick.edge.is_none() && pick.has_edges {
            if trace {
                eprintln!(
                    "bk-thresh: queue free={} is_root={} has_edges=true reason=no_finished_neighbor",
                    block_node, is_root
                );
            }
            self.post_process_queue.push_back(pick);
            return invalid;
        }

        let Some(eid) = pick.edge else {
            return invalid;
        };

        let e = ni.edges[eid as usize];
        let left_node_id = e.src_node as usize;
        let right_node_id = e.tgt_node as usize;
        if left_node_id >= bal.root.len() || right_node_id >= bal.root.len() {
            return invalid;
        }

        // Java adds `port.getPosition().y` and `port.getAnchor().y` one after the other, so the
        // ports are `(position.y, anchor.y)` and the sums below keep the Java order.
        let src_port = (e.src_port_pos_y, e.src_port_anchor_y);
        let tgt_port = (e.tgt_port_pos_y, e.tgt_port_anchor_y);
        let threshold = if is_root {
            let (root_node_id, root_port, other_node_id, other_port) =
                if bal.hdir == Some(HDirection::Right) {
                    (right_node_id, tgt_port, left_node_id, src_port)
                } else {
                    (left_node_id, src_port, right_node_id, tgt_port)
                };
            let other_root = bal.root[other_node_id];
            bal.y[other_root].unwrap_or(0.0)
                + bal.inner_shift[other_node_id]
                + other_port.0
                + other_port.1
                - bal.inner_shift[root_node_id]
                - root_port.0
                - root_port.1
        } else {
            let (root_node_id, root_port, other_node_id, other_port) =
                if bal.hdir == Some(HDirection::Left) {
                    (right_node_id, tgt_port, left_node_id, src_port)
                } else {
                    (left_node_id, src_port, right_node_id, tgt_port)
                };
            let other_root = bal.root[other_node_id];
            bal.y[other_root].unwrap_or(0.0)
                + bal.inner_shift[other_node_id]
                + other_port.0
                + other_port.1
                - bal.inner_shift[root_node_id]
                - root_port.0
                - root_port.1
        };

        let left_root = bal.root[left_node_id];
        let right_root = bal.root[right_node_id];
        bal.su[left_root] = true;
        bal.su[right_root] = true;
        if trace {
            eprintln!(
                "bk-thresh: bound free={} is_root={} threshold={threshold:.3} left_root={} right_root={}",
                block_node, is_root, left_root, right_root
            );
        }

        threshold
    }

    fn process(
        &self,
        bal: &mut BKAlignedLayout,
        ni: &NeighborhoodInformation,
        pp: &Postprocessable,
    ) -> bool {
        let trace = ElkTrace::global().bk_thresh;
        let eid = pp.edge.expect("processable edge missing");
        let e = ni.edges[eid as usize];

        let free_id = pp.free;
        let source_node_id = e.src_node as usize;
        let target_node_id = e.tgt_node as usize;
        let src_port = (e.src_port_pos_y, e.src_port_anchor_y);
        let tgt_port = (e.tgt_port_pos_y, e.tgt_port_anchor_y);
        let (fix_node_id, fix_port, block_node_id, block_port) = if source_node_id == free_id {
            (target_node_id, tgt_port, source_node_id, src_port)
        } else {
            (source_node_id, src_port, target_node_id, tgt_port)
        };

        let delta = bal.calculate_delta_flat(fix_node_id, fix_port, block_node_id, block_port);
        if trace {
            eprintln!(
                "bk-thresh: process free={} is_root={} block_node={} delta={delta:.3}",
                free_id, pp.is_root, block_node_id
            );
        }

        if delta > 0.0 && delta < THRESHOLD {
            let available_space = bal.check_space_above(block_node_id, delta, ni);
            debug_assert!(
                guava_fuzzy_equals(available_space, 0.0, EPSILON) || available_space >= 0.0
            );
            bal.shift_block(block_node_id, -available_space);
            if trace {
                eprintln!(
                    "bk-thresh: process-up block_node={} delta={delta:.3} available={available_space:.3}",
                    block_node_id
                );
            }
            return available_space > 0.0;
        } else if delta < 0.0 && -delta < THRESHOLD {
            let available_space = bal.check_space_below(block_node_id, -delta, ni);
            debug_assert!(
                guava_fuzzy_equals(available_space, 0.0, EPSILON) || available_space >= 0.0
            );
            bal.shift_block(block_node_id, available_space);
            if trace {
                eprintln!(
                    "bk-thresh: process-down block_node={} delta={delta:.3} available={available_space:.3}",
                    block_node_id
                );
            }
            return available_space > 0.0;
        }

        false
    }
}

impl Default for SimpleThresholdStrategy {
    fn default() -> Self {
        Self::new()
    }
}

impl ThresholdStrategy for SimpleThresholdStrategy {
    fn init(&mut self, node_count: usize) {
        self.block_finished.clear();
        self.block_finished.resize(node_count, false);
        self.post_process_queue.clear();
        self.post_process_stack.clear();
    }

    fn finish_block(&mut self, root: usize) {
        if root < self.block_finished.len() {
            self.block_finished[root] = true;
        }
    }

    fn calculate_threshold(
        &mut self,
        bal: &mut BKAlignedLayout,
        ni: &NeighborhoodInformation,
        old_thresh: f64,
        block_root: usize,
        current_node: usize,
    ) -> f64 {
        let is_root = block_root == current_node;
        let is_last = bal.align[current_node] == block_root;

        if !(is_root || is_last) {
            return old_thresh;
        }

        let mut t = old_thresh;
        if is_root {
            t = self.get_bound(bal, ni, block_root, true);
        }
        if t.is_infinite() && is_last {
            t = self.get_bound(bal, ni, current_node, false);
        }

        t
    }

    fn post_process(&mut self, bal: &mut BKAlignedLayout, ni: &NeighborhoodInformation) {
        let trace = ElkTrace::global().bk_thresh;
        while let Some(pp) = self.post_process_queue.pop_front() {
            let pick = self.pick_edge(bal, ni, pp);
            let Some(eid) = pick.edge else {
                if trace {
                    eprintln!(
                        "bk-thresh: dequeue free={} is_root={} no-edge",
                        pick.free, pick.is_root
                    );
                }
                continue;
            };

            let only_dummies = bal.od[bal.root[pick.free]];
            if !only_dummies && ni.edges[eid as usize].is_in_layer {
                continue;
            }

            let moved = self.process(bal, ni, &pick);
            if trace {
                eprintln!(
                    "bk-thresh: dequeue free={} is_root={} moved={moved}",
                    pick.free, pick.is_root
                );
            }
            if !moved {
                self.post_process_stack.push(pick);
            }
        }

        while let Some(pp) = self.post_process_stack.pop() {
            if trace {
                eprintln!(
                    "bk-thresh: stack-pop free={} is_root={}",
                    pp.free, pp.is_root
                );
            }
            let _ = self.process(bal, ni, &pp);
        }
    }
}

#[derive(Clone, Copy)]
struct Postprocessable {
    free: usize,
    is_root: bool,
    has_edges: bool,
    edge: Option<u32>,
}

impl Postprocessable {
    fn new(free: usize, is_root: bool) -> Self {
        Postprocessable {
            free,
            is_root,
            has_edges: false,
            edge: None,
        }
    }
}
