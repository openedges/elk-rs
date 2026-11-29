use std::collections::VecDeque;
use std::rc::Rc;

use rustc_hash::FxHashMap;

use org_eclipse_elk_core::org::eclipse::elk::core::util::Random;

use crate::org::eclipse::elk::alg::layered::p5edges::orthogonal::hyper_edge_segment::HyperEdgeSegmentRef;
use crate::org::eclipse::elk::alg::layered::p5edges::orthogonal::hyper_edge_segment_dependency::{
    DependencyType, HyperEdgeSegmentDependencyRef,
};

pub struct HyperEdgeCycleDetector;

const NONE: usize = usize::MAX;

#[derive(Clone, Copy)]
struct FlatDep {
    neighbor: usize,
    weight: i32,
    is_critical: bool,
}

impl HyperEdgeCycleDetector {
    pub fn detect_cycles(
        segments: &[HyperEdgeSegmentRef],
        critical_only: bool,
        random: &mut Random,
    ) -> Vec<HyperEdgeSegmentDependencyRef> {
        let n = segments.len();
        if n == 0 {
            return Vec::new();
        }

        // Map each segment pointer to its dense index 0..n
        let mut ptr_to_idx: FxHashMap<usize, usize> =
            FxHashMap::with_capacity_and_hasher(n, Default::default());
        for (idx, segment) in segments.iter().enumerate() {
            ptr_to_idx.insert(Rc::as_ptr(segment) as usize, idx);
        }

        // Flat per-segment state and CSR dependency lists (zero RefCell/Rc churn in main loop)
        let mut mark = vec![0i32; n];
        let mut in_weight = vec![0i32; n];
        let mut out_weight = vec![0i32; n];
        let mut crit_in_weight = vec![0i32; n];
        let mut crit_out_weight = vec![0i32; n];

        let mut out_offsets = Vec::with_capacity(n + 1);
        let mut out_edges: Vec<FlatDep> = Vec::new();
        let mut in_offsets = Vec::with_capacity(n + 1);
        let mut in_edges: Vec<FlatDep> = Vec::new();

        let mut sources: VecDeque<usize> = VecDeque::new();
        let mut sinks: VecDeque<usize> = VecDeque::new();

        out_offsets.push(0);
        in_offsets.push(0);

        for (idx, segment) in segments.iter().enumerate() {
            mark[idx] = -(idx as i32) - 1;
            let seg = segment.borrow();

            let mut c_in = 0i32;
            let mut total_in = 0i32;
            for dep in seg.incoming_segment_dependencies() {
                let d = dep.borrow();
                let is_crit = d.dependency_type() == DependencyType::Critical;
                let w = d.weight();
                if is_crit {
                    c_in += w;
                }
                total_in += w;
                if (!critical_only || is_crit) && w > 0 {
                    if let Some(src) = d.source() {
                        if let Some(&src_idx) = ptr_to_idx.get(&(Rc::as_ptr(&src) as usize)) {
                            in_edges.push(FlatDep {
                                neighbor: src_idx,
                                weight: w,
                                is_critical: is_crit,
                            });
                        }
                    }
                }
            }
            in_offsets.push(in_edges.len());

            let mut c_out = 0i32;
            let mut total_out = 0i32;
            for dep in seg.outgoing_segment_dependencies() {
                let d = dep.borrow();
                let is_crit = d.dependency_type() == DependencyType::Critical;
                let w = d.weight();
                if is_crit {
                    c_out += w;
                }
                total_out += w;
                if (!critical_only || is_crit) && w > 0 {
                    if let Some(tgt) = d.target() {
                        if let Some(&tgt_idx) = ptr_to_idx.get(&(Rc::as_ptr(&tgt) as usize)) {
                            out_edges.push(FlatDep {
                                neighbor: tgt_idx,
                                weight: w,
                                is_critical: is_crit,
                            });
                        }
                    }
                }
            }
            out_offsets.push(out_edges.len());

            let iw = if critical_only { c_in } else { total_in };
            let ow = if critical_only { c_out } else { total_out };
            in_weight[idx] = iw;
            out_weight[idx] = ow;
            crit_in_weight[idx] = c_in;
            crit_out_weight[idx] = c_out;

            if ow == 0 {
                sinks.push_back(idx);
            } else if iw == 0 {
                sources.push_back(idx);
            }
        }

        // Intrusive doubly-linked list of unprocessed indices in ascending `mark` order:
        // mark[i] = -(i + 1), so ascending mark order is (n - 1), (n - 2), ..., 0.
        // Gives O(1) removal and identical traversal order to sorted Vec.
        let mut head: usize = n - 1;
        let mut prev = vec![NONE; n];
        let mut next = vec![NONE; n];
        for i in 0..n {
            if i + 1 < n {
                prev[i] = i + 1;
            }
            if i > 0 {
                next[i] = i - 1;
            }
        }
        let mut in_unprocessed = vec![true; n];
        let mut remaining = n;
        let mut max_segments: Vec<usize> = Vec::new();

        let mark_base = n as i32;
        let mut next_sink_mark = mark_base - 1;
        let mut next_source_mark = mark_base + 1;

        #[inline]
        fn unlink(
            idx: usize,
            head: &mut usize,
            prev: &mut [usize],
            next: &mut [usize],
            in_unprocessed: &mut [bool],
            remaining: &mut usize,
        ) {
            if !in_unprocessed[idx] {
                return;
            }
            in_unprocessed[idx] = false;
            *remaining -= 1;
            let p = prev[idx];
            let nx = next[idx];
            if p != NONE {
                next[p] = nx;
            } else {
                *head = nx;
            }
            if nx != NONE {
                prev[nx] = p;
            }
        }

        #[inline]
        #[allow(clippy::too_many_arguments)]
        fn update_neighbors(
            node_idx: usize,
            mark: &[i32],
            in_weight: &mut [i32],
            out_weight: &mut [i32],
            crit_in_weight: &mut [i32],
            crit_out_weight: &mut [i32],
            out_offsets: &[usize],
            out_edges: &[FlatDep],
            in_offsets: &[usize],
            in_edges: &[FlatDep],
            sources: &mut VecDeque<usize>,
            sinks: &mut VecDeque<usize>,
        ) {
            for dep in &out_edges[out_offsets[node_idx]..out_offsets[node_idx + 1]] {
                let tgt = dep.neighbor;
                if mark[tgt] < 0 {
                    let new_in = in_weight[tgt] - dep.weight;
                    in_weight[tgt] = new_in;
                    if dep.is_critical {
                        crit_in_weight[tgt] -= dep.weight;
                    }
                    if new_in <= 0 && out_weight[tgt] > 0 {
                        sources.push_back(tgt);
                    }
                }
            }
            for dep in &in_edges[in_offsets[node_idx]..in_offsets[node_idx + 1]] {
                let src = dep.neighbor;
                if mark[src] < 0 {
                    let new_out = out_weight[src] - dep.weight;
                    out_weight[src] = new_out;
                    if dep.is_critical {
                        crit_out_weight[src] -= dep.weight;
                    }
                    if new_out <= 0 && in_weight[src] > 0 {
                        sinks.push_back(src);
                    }
                }
            }
        }

        while remaining > 0 {
            while let Some(sink) = sinks.pop_front() {
                unlink(
                    sink,
                    &mut head,
                    &mut prev,
                    &mut next,
                    &mut in_unprocessed,
                    &mut remaining,
                );
                mark[sink] = next_sink_mark;
                next_sink_mark -= 1;
                update_neighbors(
                    sink,
                    &mark,
                    &mut in_weight,
                    &mut out_weight,
                    &mut crit_in_weight,
                    &mut crit_out_weight,
                    &out_offsets,
                    &out_edges,
                    &in_offsets,
                    &in_edges,
                    &mut sources,
                    &mut sinks,
                );
            }

            while let Some(source) = sources.pop_front() {
                unlink(
                    source,
                    &mut head,
                    &mut prev,
                    &mut next,
                    &mut in_unprocessed,
                    &mut remaining,
                );
                mark[source] = next_source_mark;
                next_source_mark += 1;
                update_neighbors(
                    source,
                    &mark,
                    &mut in_weight,
                    &mut out_weight,
                    &mut crit_in_weight,
                    &mut crit_out_weight,
                    &out_offsets,
                    &out_edges,
                    &in_offsets,
                    &in_edges,
                    &mut sources,
                    &mut sinks,
                );
            }

            let mut max_outflow = i32::MIN;
            max_segments.clear();

            let mut cur = head;
            while cur != NONE {
                if !critical_only && crit_out_weight[cur] > 0 && crit_in_weight[cur] <= 0 {
                    max_segments.clear();
                    max_segments.push(cur);
                    break;
                }

                let outflow = out_weight[cur] - in_weight[cur];
                if outflow >= max_outflow {
                    if outflow > max_outflow {
                        max_segments.clear();
                        max_outflow = outflow;
                    }
                    max_segments.push(cur);
                }
                cur = next[cur];
            }

            if !max_segments.is_empty() {
                let pick_index = random.next_int(max_segments.len() as i32) as usize;
                let max_node = max_segments[pick_index];
                unlink(
                    max_node,
                    &mut head,
                    &mut prev,
                    &mut next,
                    &mut in_unprocessed,
                    &mut remaining,
                );
                mark[max_node] = next_source_mark;
                next_source_mark += 1;
                update_neighbors(
                    max_node,
                    &mark,
                    &mut in_weight,
                    &mut out_weight,
                    &mut crit_in_weight,
                    &mut crit_out_weight,
                    &out_offsets,
                    &out_edges,
                    &in_offsets,
                    &in_edges,
                    &mut sources,
                    &mut sinks,
                );
            }
        }

        let shift_base = n as i32 + 1;
        for (idx, segment) in segments.iter().enumerate() {
            if mark[idx] < mark_base {
                mark[idx] += shift_base;
            }
            segment.borrow_mut().mark = mark[idx];
        }

        let mut result = Vec::new();
        for (src_idx, source) in segments.iter().enumerate() {
            let src_mark = mark[src_idx];
            let source_guard = source.borrow();
            for dep in source_guard.outgoing_segment_dependencies() {
                let dep_guard = dep.borrow();
                if !critical_only || dep_guard.dependency_type() == DependencyType::Critical {
                    if let Some(target) = dep_guard.target() {
                        let tgt_mark = ptr_to_idx
                            .get(&(Rc::as_ptr(&target) as usize))
                            .map(|&idx| mark[idx])
                            .unwrap_or_else(|| target.borrow().mark);
                        if src_mark > tgt_mark {
                            result.push(dep.clone());
                        }
                    }
                }
            }
        }

        result
    }
}
