use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

use crate::org::eclipse::elk::alg::layered::graph::NodeType;

use super::aligned_layout::{BKAlignedLayout, HDirection, VDirection};
use super::neighborhood_information::NeighborhoodInformation;

pub struct BKAligner;

impl BKAligner {
    pub fn new() -> Self {
        BKAligner
    }

    pub fn vertical_alignment(
        &self,
        bal: &mut BKAlignedLayout,
        ni: &NeighborhoodInformation,
        marked_edges: &[bool],
    ) {
        let trace_align = ElkTrace::global().bk_align;
        let node_count = ni.node_count;
        for id in 0..node_count {
            bal.root[id] = id;
            bal.align[id] = id;
            bal.inner_shift[id] = 0.0;
        }

        let hdir = bal
            .hdir
            .expect("BK aligner requires a horizontal direction");
        let vdir = bal.vdir.expect("BK aligner requires a vertical direction");

        let layer_count = ni.layer_count;
        for l_step in 0..layer_count {
            let layer_idx = if hdir == HDirection::Left {
                layer_count - 1 - l_step
            } else {
                l_step
            };
            let range = ni.layer_range(layer_idx);
            let len = range.end - range.start;

            let mut r: isize = if vdir == VDirection::Up {
                isize::MAX
            } else {
                -1
            };

            for n_step in 0..len {
                let node_id_val = if vdir == VDirection::Up {
                    range.end - 1 - n_step
                } else {
                    range.start + n_step
                };
                if node_id_val >= bal.align.len() {
                    continue;
                }
                let neighbors = if hdir == HDirection::Left {
                    ni.right_neighbors(node_id_val)
                } else {
                    ni.left_neighbors(node_id_val)
                };

                if neighbors.is_empty() {
                    continue;
                }

                let d = neighbors.len();
                let low = (d - 1) / 2;
                let high = d / 2;
                if trace_align {
                    let node_name = ni.nodes_by_id[node_id_val].lock().designation().to_string();
                    eprintln!(
                        "bk-align: node={}({node_name}) neighbors={} low={} high={} vdir={vdir:?} hdir={hdir:?}",
                        node_id_val, d, low, high
                    );
                }

                if vdir == VDirection::Up {
                    for &(neighbor_u32, edge_id) in neighbors[low..=high].iter().rev() {
                        if bal.align[node_id_val] == node_id_val {
                            let neighbor_id = neighbor_u32 as usize;
                            if neighbor_id >= bal.align.len() {
                                continue;
                            }
                            let neighbor_index = ni.node_index[neighbor_id] as isize;
                            let edge_marked = marked_edges[edge_id as usize];
                            if trace_align {
                                let neighbor_name =
                                    ni.nodes_by_id[neighbor_id].lock().designation().to_string();
                                eprintln!(
                                    "bk-align: try node={} neighbor={}({neighbor_name}) idx={} r={} marked={edge_marked}",
                                    node_id_val, neighbor_id, neighbor_index, r
                                );
                            }
                            if !edge_marked && r > neighbor_index {
                                bal.align[neighbor_id] = node_id_val;
                                let root = bal.root[neighbor_id];
                                bal.root[node_id_val] = root;
                                bal.align[node_id_val] = root;
                                bal.od[root] =
                                    bal.od[root] && ni.node_type[node_id_val] == NodeType::LongEdge;
                                r = neighbor_index;
                                if trace_align {
                                    eprintln!(
                                        "bk-align: align-set node={} neighbor={} root={} new_r={}",
                                        node_id_val, neighbor_id, root, r
                                    );
                                }
                            }
                        }
                    }
                } else {
                    for &(neighbor_u32, edge_id) in &neighbors[low..=high] {
                        if bal.align[node_id_val] == node_id_val {
                            let neighbor_id = neighbor_u32 as usize;
                            if neighbor_id >= bal.align.len() {
                                continue;
                            }
                            let neighbor_index = ni.node_index[neighbor_id] as isize;
                            let edge_marked = marked_edges[edge_id as usize];
                            if trace_align {
                                let neighbor_name =
                                    ni.nodes_by_id[neighbor_id].lock().designation().to_string();
                                eprintln!(
                                    "bk-align: try node={} neighbor={}({neighbor_name}) idx={} r={} marked={edge_marked}",
                                    node_id_val, neighbor_id, neighbor_index, r
                                );
                            }
                            if !edge_marked && r < neighbor_index {
                                bal.align[neighbor_id] = node_id_val;
                                let root = bal.root[neighbor_id];
                                bal.root[node_id_val] = root;
                                bal.align[node_id_val] = root;
                                bal.od[root] =
                                    bal.od[root] && ni.node_type[node_id_val] == NodeType::LongEdge;
                                r = neighbor_index;
                                if trace_align {
                                    eprintln!(
                                        "bk-align: align-set node={} neighbor={} root={} new_r={}",
                                        node_id_val, neighbor_id, root, r
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn inside_block_shift(&self, bal: &mut BKAlignedLayout, ni: &NeighborhoodInformation) {
        let hdir = bal
            .hdir
            .expect("BK aligner requires a horizontal direction");
        let trace_inner = ElkTrace::global().bk_inner;
        let node_count = ni.node_count;

        for root_id in 0..node_count {
            if bal.root[root_id] != root_id {
                continue;
            }
            if trace_inner {
                let root_name = ni.nodes_by_id[root_id].lock().designation().to_string();
                eprintln!("bk-inner: root={root_id}({root_name}) start hdir={hdir:?}");
            }

            let mut space_above = ni.node_margin_top[root_id];
            let mut space_below = ni.node_size_y[root_id] + ni.node_margin_bottom[root_id];
            bal.inner_shift[root_id] = 0.0;

            let mut current = root_id;
            let max_steps = bal.align.len().max(1);
            let mut steps = 0usize;
            loop {
                let next = bal.align[current];
                if next == root_id || steps >= max_steps {
                    if steps >= max_steps && ElkTrace::global().bk_guard {
                        eprintln!(
                            "bk-guard: inside_block_shift loop1 hit max_steps root_id={} current={} next={} max_steps={}",
                            root_id, current, next, max_steps
                        );
                    }
                    break;
                }

                let eid = ni
                    .edge_between(current, next)
                    .expect("edge between block nodes is missing");
                if trace_inner {
                    let cur_u32 = current as u32;
                    let nxt_u32 = next as u32;
                    let candidate_count = ni
                        .conn_edges(current)
                        .iter()
                        .filter(|&&cid| {
                            let e = ni.edges[cid as usize];
                            (e.src_node == cur_u32 && e.tgt_node == nxt_u32)
                                || (e.src_node == nxt_u32 && e.tgt_node == cur_u32)
                        })
                        .count();
                    if candidate_count > 1 {
                        eprintln!(
                            "bk-inner: root={root_id} multi-edge current={current} next={next} candidates={candidate_count}"
                        );
                    }
                }
                let e = ni.edges[eid as usize];

                // Java: `target.getPosition().y + target.getAnchor().y - source.getPosition().y
                // - source.getAnchor().y`, evaluated from left to right.
                let port_pos_diff = if hdir == HDirection::Left {
                    e.tgt_port_pos_y + e.tgt_port_anchor_y - e.src_port_pos_y - e.src_port_anchor_y
                } else {
                    e.src_port_pos_y + e.src_port_anchor_y - e.tgt_port_pos_y - e.tgt_port_anchor_y
                };

                let next_inner_shift = bal.inner_shift[current] + port_pos_diff;
                bal.inner_shift[next] = next_inner_shift;
                if trace_inner {
                    let current_name = ni.nodes_by_id[current].lock().designation().to_string();
                    let next_name = ni.nodes_by_id[next].lock().designation().to_string();
                    eprintln!(
                        "bk-inner: root={root_id} step current={current}({current_name}) next={next}({next_name}) port_diff={port_pos_diff:.3} next_inner={next_inner_shift:.3}"
                    );
                }

                space_above = space_above.max(ni.node_margin_top[next] - next_inner_shift);
                space_below = space_below.max(
                    next_inner_shift + ni.node_size_y[next] + ni.node_margin_bottom[next],
                );

                current = next;
                steps += 1;
            }

            let mut current = root_id;
            let max_steps = bal.align.len().max(1);
            let mut steps = 0usize;
            loop {
                bal.inner_shift[current] += space_above;
                if trace_inner {
                    let current_name = ni.nodes_by_id[current].lock().designation().to_string();
                    eprintln!(
                        "bk-inner: root={root_id} apply current={current}({current_name}) inner={:.3}",
                        bal.inner_shift[current]
                    );
                }
                current = bal.align[current];
                if current == root_id || steps >= max_steps {
                    if steps >= max_steps && ElkTrace::global().bk_guard {
                        eprintln!(
                            "bk-guard: inside_block_shift loop2 hit max_steps root_id={} current={} max_steps={}",
                            root_id, current, max_steps
                        );
                    }
                    break;
                }
                steps += 1;
            }

            bal.block_size[root_id] = space_above + space_below;
            if trace_inner {
                eprintln!(
                    "bk-inner: root={root_id} done space_above={space_above:.3} space_below={space_below:.3} block_size={:.3}",
                    bal.block_size[root_id]
                );
            }
        }
    }
}

impl Default for BKAligner {
    fn default() -> Self {
        Self::new()
    }
}
