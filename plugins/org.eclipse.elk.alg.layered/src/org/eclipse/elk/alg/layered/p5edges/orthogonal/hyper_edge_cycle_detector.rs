use std::collections::VecDeque;
use std::rc::Rc;

use rustc_hash::FxHashMap;

use org_eclipse_elk_core::org::eclipse::elk::core::util::Random;

use crate::org::eclipse::elk::alg::layered::p5edges::orthogonal::hyper_edge_segment::HyperEdgeSegmentRef;
use crate::org::eclipse::elk::alg::layered::p5edges::orthogonal::hyper_edge_segment_dependency::{
    DependencyType, HyperEdgeSegmentDependencyRef,
};

pub struct HyperEdgeCycleDetector;

const NONE_U32: u32 = u32::MAX;
const CRIT_BIT: u32 = 1u32 << 31;

/// Compact 12-byte segment dependency (packs `is_critical` into bit 31 of `target_and_crit`).
#[derive(Clone, Copy)]
pub(crate) struct SegmentDep {
    pub(crate) source: u32,
    target_and_crit: u32,
    pub(crate) weight: i32,
}

impl SegmentDep {
    #[inline(always)]
    pub(crate) fn new(source: u32, target: u32, weight: i32, is_critical: bool) -> Self {
        debug_assert!(target < CRIT_BIT);
        SegmentDep {
            source,
            target_and_crit: target | if is_critical { CRIT_BIT } else { 0 },
            weight,
        }
    }

    #[inline(always)]
    pub(crate) fn target(self) -> u32 {
        self.target_and_crit & !CRIT_BIT
    }

    #[inline(always)]
    pub(crate) fn is_critical(self) -> bool {
        (self.target_and_crit & CRIT_BIT) != 0
    }

    #[inline(always)]
    pub(crate) fn reverse_endpoints(&mut self) {
        let crit = self.target_and_crit & CRIT_BIT;
        let tgt = self.target_and_crit & !CRIT_BIT;
        let src = self.source;
        debug_assert!(src < CRIT_BIT);
        self.source = tgt;
        self.target_and_crit = src | crit;
    }
}

/// Compact 8-byte CSR adjacency edge (packs `is_critical` into bit 31 of `neighbor_and_crit`).
#[derive(Clone, Copy)]
struct FlatDep {
    neighbor_and_crit: u32,
    weight: i32,
}

impl FlatDep {
    #[inline(always)]
    fn new(neighbor: usize, weight: i32, is_critical: bool) -> Self {
        debug_assert!(neighbor < CRIT_BIT as usize);
        let raw = (neighbor as u32) | if is_critical { CRIT_BIT } else { 0 };
        FlatDep {
            neighbor_and_crit: raw,
            weight,
        }
    }

    #[inline(always)]
    fn neighbor(self) -> usize {
        (self.neighbor_and_crit & !CRIT_BIT) as usize
    }

    #[inline(always)]
    fn is_critical(self) -> bool {
        (self.neighbor_and_crit & CRIT_BIT) != 0
    }
}

/// Cache-packed 32-byte per-segment state for `HyperEdgeCycleDetector` (2 nodes per 64B cache line).
/// Consolidates 8 previously separate arrays into a single L1-resident struct per node.
#[derive(Clone, Copy, Default)]
#[repr(C)]
struct CycleNode {
    mark: i32,
    in_weight: i32,
    out_weight: i32,
    crit_in_weight: i32,
    crit_out_weight: i32,
    prev: u32,
    next: u32,
    active: u32,
}

/// Reusable scratch buffers for `HyperEdgeCycleDetector::detect_cycles_flat_with_scratch`
/// so multi-layer routing avoids per-layer heap allocations.
#[derive(Default)]
pub(crate) struct FlatCycleScratch {
    nodes: Vec<CycleNode>,
    in_counts: Vec<usize>,
    out_counts: Vec<usize>,
    out_offsets: Vec<usize>,
    in_offsets: Vec<usize>,
    out_edges: Vec<FlatDep>,
    in_edges: Vec<FlatDep>,
    out_cursor: Vec<usize>,
    in_cursor: Vec<usize>,
    mark: Vec<i32>,
    sources: VecDeque<u32>,
    sinks: VecDeque<u32>,
    max_segments: Vec<u32>,
}

impl HyperEdgeCycleDetector {
    /// Flat-arena cycle detector: writes final segment marks into `scratch.mark[..n]` directly
    /// from a contiguous `SegmentDep` slice with zero `Rc`/`RefCell`/`FxHashMap` overhead.
    /// When `sort_neighbors` is true, each node's CSR adjacency slice is sorted by ascending
    /// neighbor index to guarantee bit-identical `sources`/`sinks` queue order to O(S^2) `(i, j)`
    /// dependency insertion order.
    pub(crate) fn detect_cycles_flat_with_scratch<'a>(
        n: usize,
        deps: &[SegmentDep],
        critical_only: bool,
        sort_neighbors: bool,
        random: &mut Random,
        scratch: &'a mut FlatCycleScratch,
    ) -> &'a [i32] {
        if n == 0 {
            scratch.mark.clear();
            return &scratch.mark;
        }
        assert!(n < CRIT_BIT as usize, "too many hyperedge segments for packed indices");

        scratch.nodes.clear();
        scratch.nodes.reserve(n);
        for i in 0..n {
            scratch.nodes.push(CycleNode {
                mark: -(i as i32) - 1,
                in_weight: 0,
                out_weight: 0,
                crit_in_weight: 0,
                crit_out_weight: 0,
                prev: if i + 1 < n { (i + 1) as u32 } else { NONE_U32 },
                next: if i > 0 { (i - 1) as u32 } else { NONE_U32 },
                active: 1,
            });
        }
        scratch.in_counts.clear();
        scratch.in_counts.resize(n, 0);
        scratch.out_counts.clear();
        scratch.out_counts.resize(n, 0);

        let mut has_critical = false;
        for dep in deps {
            if dep.weight < 0 {
                continue;
            }
            let src = dep.source as usize;
            let tgt = dep.target() as usize;
            let w = dep.weight;
            let is_crit = dep.is_critical();
            if is_crit {
                has_critical = true;
                scratch.nodes[src].crit_out_weight += w;
                scratch.nodes[tgt].crit_in_weight += w;
            }
            if !critical_only || is_crit {
                scratch.nodes[src].out_weight += w;
                scratch.nodes[tgt].in_weight += w;
                if w > 0 {
                    scratch.out_counts[src] += 1;
                    scratch.in_counts[tgt] += 1;
                }
            }
        }

        // Prefix sums for CSR arrays (2-pass counting layout, zero reallocations)
        scratch.out_offsets.clear();
        scratch.in_offsets.clear();
        scratch.out_offsets.reserve(n + 1);
        scratch.in_offsets.reserve(n + 1);
        let mut out_sum = 0usize;
        let mut in_sum = 0usize;
        scratch.out_offsets.push(0);
        scratch.in_offsets.push(0);
        for i in 0..n {
            out_sum += scratch.out_counts[i];
            in_sum += scratch.in_counts[i];
            scratch.out_offsets.push(out_sum);
            scratch.in_offsets.push(in_sum);
        }

        let dummy = FlatDep::new(0, 0, false);
        scratch.out_edges.resize(out_sum, dummy);
        scratch.in_edges.resize(in_sum, dummy);
        scratch.out_cursor.clear();
        scratch.out_cursor.extend_from_slice(&scratch.out_offsets[..n]);
        scratch.in_cursor.clear();
        scratch.in_cursor.extend_from_slice(&scratch.in_offsets[..n]);

        if sort_neighbors {
            // O(n + E) 2-pass counting transpose: produces both `in_edges` and `out_edges`
            // sorted by ascending neighbor index with zero comparison sorting.
            for dep in deps {
                let is_crit = dep.is_critical();
                if dep.weight <= 0 || (critical_only && !is_crit) {
                    continue;
                }
                let src = dep.source as usize;
                let tgt = dep.target() as usize;
                let pos_o = scratch.out_cursor[src];
                scratch.out_cursor[src] = pos_o + 1;
                scratch.out_edges[pos_o] = FlatDep::new(tgt, dep.weight, is_crit);
            }
            for u in 0..n {
                let os = scratch.out_offsets[u];
                let oe = scratch.out_offsets[u + 1];
                for dep in &scratch.out_edges[os..oe] {
                    let tgt = dep.neighbor();
                    let pos_i = scratch.in_cursor[tgt];
                    scratch.in_cursor[tgt] = pos_i + 1;
                    scratch.in_edges[pos_i] = FlatDep::new(u, dep.weight, dep.is_critical());
                }
            }
            scratch.out_cursor.clear();
            scratch.out_cursor.extend_from_slice(&scratch.out_offsets[..n]);
            for v in 0..n {
                let is = scratch.in_offsets[v];
                let ie = scratch.in_offsets[v + 1];
                for dep in &scratch.in_edges[is..ie] {
                    let src = dep.neighbor();
                    let pos_o = scratch.out_cursor[src];
                    scratch.out_cursor[src] = pos_o + 1;
                    scratch.out_edges[pos_o] = FlatDep::new(v, dep.weight, dep.is_critical());
                }
            }
        } else {
            for dep in deps {
                let is_crit = dep.is_critical();
                if dep.weight <= 0 || (critical_only && !is_crit) {
                    continue;
                }
                let src = dep.source as usize;
                let tgt = dep.target() as usize;
                let pos_o = scratch.out_cursor[src];
                scratch.out_cursor[src] = pos_o + 1;
                scratch.out_edges[pos_o] = FlatDep::new(tgt, dep.weight, is_crit);
                let pos_i = scratch.in_cursor[tgt];
                scratch.in_cursor[tgt] = pos_i + 1;
                scratch.in_edges[pos_i] = FlatDep::new(src, dep.weight, is_crit);
            }
        }

        if has_critical {
            Self::solve_marks_in_place::<true>(n, critical_only, scratch, random);
        } else {
            Self::solve_marks_in_place::<false>(n, critical_only, scratch, random);
        }
        &scratch.mark[..n]
    }

    pub fn detect_cycles(
        segments: &[HyperEdgeSegmentRef],
        critical_only: bool,
        random: &mut Random,
    ) -> Vec<HyperEdgeSegmentDependencyRef> {
        let n = segments.len();
        if n == 0 {
            return Vec::new();
        }
        assert!(n < CRIT_BIT as usize, "too many hyperedge segments for packed indices");

        // Map each segment pointer to its dense index 0..n
        let mut ptr_to_idx: FxHashMap<usize, usize> =
            FxHashMap::with_capacity_and_hasher(n, Default::default());
        for (idx, segment) in segments.iter().enumerate() {
            ptr_to_idx.insert(Rc::as_ptr(segment) as usize, idx);
        }

        let mut scratch = FlatCycleScratch::default();
        scratch.nodes.reserve(n);
        scratch.out_offsets.reserve(n + 1);
        scratch.in_offsets.reserve(n + 1);
        scratch.out_offsets.push(0);
        scratch.in_offsets.push(0);

        let mut has_critical = false;
        for (idx, segment) in segments.iter().enumerate() {
            let seg = segment.borrow();

            let mut c_in = 0i32;
            let mut total_in = 0i32;
            for dep in seg.incoming_segment_dependencies() {
                let d = dep.borrow();
                let is_crit = d.dependency_type() == DependencyType::Critical;
                let w = d.weight();
                if is_crit {
                    has_critical = true;
                    c_in += w;
                }
                total_in += w;
                if (!critical_only || is_crit) && w > 0 {
                    if let Some(src) = d.source() {
                        if let Some(&src_idx) = ptr_to_idx.get(&(Rc::as_ptr(&src) as usize)) {
                            scratch.in_edges.push(FlatDep::new(src_idx, w, is_crit));
                        }
                    }
                }
            }
            scratch.in_offsets.push(scratch.in_edges.len());

            let mut c_out = 0i32;
            let mut total_out = 0i32;
            for dep in seg.outgoing_segment_dependencies() {
                let d = dep.borrow();
                let is_crit = d.dependency_type() == DependencyType::Critical;
                let w = d.weight();
                if is_crit {
                    has_critical = true;
                    c_out += w;
                }
                total_out += w;
                if (!critical_only || is_crit) && w > 0 {
                    if let Some(tgt) = d.target() {
                        if let Some(&tgt_idx) = ptr_to_idx.get(&(Rc::as_ptr(&tgt) as usize)) {
                            scratch.out_edges.push(FlatDep::new(tgt_idx, w, is_crit));
                        }
                    }
                }
            }
            scratch.out_offsets.push(scratch.out_edges.len());

            scratch.nodes.push(CycleNode {
                mark: -(idx as i32) - 1,
                in_weight: if critical_only { c_in } else { total_in },
                out_weight: if critical_only { c_out } else { total_out },
                crit_in_weight: c_in,
                crit_out_weight: c_out,
                prev: if idx + 1 < n { (idx + 1) as u32 } else { NONE_U32 },
                next: if idx > 0 { (idx - 1) as u32 } else { NONE_U32 },
                active: 1,
            });
        }

        if has_critical {
            Self::solve_marks_in_place::<true>(n, critical_only, &mut scratch, random);
        } else {
            Self::solve_marks_in_place::<false>(n, critical_only, &mut scratch, random);
        }
        let mark = &scratch.mark[..n];

        for (idx, segment) in segments.iter().enumerate() {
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

    fn solve_marks_in_place<const TRACK_CRIT: bool>(
        n: usize,
        critical_only: bool,
        scratch: &mut FlatCycleScratch,
        random: &mut Random,
    ) {
        let nodes = &mut scratch.nodes[..n];
        let out_offsets = &scratch.out_offsets[..=n];
        let out_edges = &scratch.out_edges;
        let in_offsets = &scratch.in_offsets[..=n];
        let in_edges = &scratch.in_edges;

        scratch.sources.clear();
        scratch.sinks.clear();
        for (idx, cn) in nodes.iter().enumerate() {
            if cn.out_weight == 0 {
                scratch.sinks.push_back(idx as u32);
            } else if cn.in_weight == 0 {
                scratch.sources.push_back(idx as u32);
            }
        }

        // Intrusive doubly-linked list of unprocessed indices in ascending `mark` order:
        // mark[i] = -(i + 1), so ascending mark order is (n - 1), (n - 2), ..., 0.
        let mut head: u32 = (n - 1) as u32;
        let mut remaining = n;

        let sources = &mut scratch.sources;
        let sinks = &mut scratch.sinks;
        let max_segments = &mut scratch.max_segments;

        let mark_base = n as i32;
        let mut next_sink_mark = mark_base - 1;
        let mut next_source_mark = mark_base + 1;

        #[inline(always)]
        fn unlink(idx: usize, head: &mut u32, nodes: &mut [CycleNode], remaining: &mut usize) {
            let cn = &mut nodes[idx];
            if cn.active == 0 {
                return;
            }
            cn.active = 0;
            let p = cn.prev;
            let nx = cn.next;
            *remaining -= 1;
            if p != NONE_U32 {
                nodes[p as usize].next = nx;
            } else {
                *head = nx;
            }
            if nx != NONE_U32 {
                nodes[nx as usize].prev = p;
            }
        }

        #[inline(always)]
        #[allow(clippy::too_many_arguments)]
        fn update_neighbors<const TRACK_CRIT: bool>(
            node_idx: usize,
            nodes: &mut [CycleNode],
            out_offsets: &[usize],
            out_edges: &[FlatDep],
            in_offsets: &[usize],
            in_edges: &[FlatDep],
            sources: &mut VecDeque<u32>,
            sinks: &mut VecDeque<u32>,
        ) {
            for dep in &out_edges[out_offsets[node_idx]..out_offsets[node_idx + 1]] {
                let tgt = dep.neighbor();
                let cn = &mut nodes[tgt];
                if cn.mark < 0 {
                    let new_in = cn.in_weight - dep.weight;
                    cn.in_weight = new_in;
                    if TRACK_CRIT && dep.is_critical() {
                        cn.crit_in_weight -= dep.weight;
                    }
                    if new_in <= 0 && cn.out_weight > 0 {
                        sources.push_back(tgt as u32);
                    }
                }
            }
            for dep in &in_edges[in_offsets[node_idx]..in_offsets[node_idx + 1]] {
                let src = dep.neighbor();
                let cn = &mut nodes[src];
                if cn.mark < 0 {
                    let new_out = cn.out_weight - dep.weight;
                    cn.out_weight = new_out;
                    if TRACK_CRIT && dep.is_critical() {
                        cn.crit_out_weight -= dep.weight;
                    }
                    if new_out <= 0 && cn.in_weight > 0 {
                        sinks.push_back(src as u32);
                    }
                }
            }
        }

        while remaining > 0 {
            while let Some(sink) = sinks.pop_front() {
                let s = sink as usize;
                unlink(s, &mut head, nodes, &mut remaining);
                nodes[s].mark = next_sink_mark;
                next_sink_mark -= 1;
                update_neighbors::<TRACK_CRIT>(
                    s,
                    nodes,
                    out_offsets,
                    out_edges,
                    in_offsets,
                    in_edges,
                    sources,
                    sinks,
                );
            }

            while let Some(source) = sources.pop_front() {
                let s = source as usize;
                unlink(s, &mut head, nodes, &mut remaining);
                nodes[s].mark = next_source_mark;
                next_source_mark += 1;
                update_neighbors::<TRACK_CRIT>(
                    s,
                    nodes,
                    out_offsets,
                    out_edges,
                    in_offsets,
                    in_edges,
                    sources,
                    sinks,
                );
            }

            let mut max_outflow = i32::MIN;
            max_segments.clear();

            let mut cur = head;
            if TRACK_CRIT && !critical_only {
                while cur != NONE_U32 {
                    let cn = nodes[cur as usize];
                    if cn.crit_out_weight > 0 && cn.crit_in_weight <= 0 {
                        max_segments.clear();
                        max_segments.push(cur);
                        break;
                    }
                    let outflow = cn.out_weight - cn.in_weight;
                    if outflow >= max_outflow {
                        if outflow > max_outflow {
                            max_segments.clear();
                            max_outflow = outflow;
                        }
                        max_segments.push(cur);
                    }
                    cur = cn.next;
                }
            } else {
                while cur != NONE_U32 {
                    let cn = nodes[cur as usize];
                    let outflow = cn.out_weight - cn.in_weight;
                    if outflow >= max_outflow {
                        if outflow > max_outflow {
                            max_segments.clear();
                            max_outflow = outflow;
                        }
                        max_segments.push(cur);
                    }
                    cur = cn.next;
                }
            }

            if !max_segments.is_empty() {
                let pick_index = random.next_int(max_segments.len() as i32) as usize;
                let max_node = max_segments[pick_index] as usize;
                unlink(max_node, &mut head, nodes, &mut remaining);
                nodes[max_node].mark = next_source_mark;
                next_source_mark += 1;
                update_neighbors::<TRACK_CRIT>(
                    max_node,
                    nodes,
                    out_offsets,
                    out_edges,
                    in_offsets,
                    in_edges,
                    sources,
                    sinks,
                );
            }
        }

        let shift_base = n as i32 + 1;
        scratch.mark.clear();
        scratch.mark.reserve(n);
        for cn in nodes.iter() {
            let m = cn.mark;
            scratch.mark.push(if m < mark_base { m + shift_base } else { m });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counting_transpose_matches_sorted_dependency_order() {
        let deps = vec![
            SegmentDep::new(2, 0, 16, false),
            SegmentDep::new(0, 3, 16, false),
            SegmentDep::new(3, 1, 32, true),
            SegmentDep::new(1, 0, 16, false),
            SegmentDep::new(2, 1, 1, false),
            SegmentDep::new(3, 0, 16, false),
        ];
        let mut sorted_deps = deps.clone();
        sorted_deps.sort_by_key(|d| (d.source, d.target()));

        let mut s1 = FlatCycleScratch::default();
        let mut s2 = FlatCycleScratch::default();
        let mut r1 = Random::new(42);
        let mut r2 = Random::new(42);
        let m1 = HyperEdgeCycleDetector::detect_cycles_flat_with_scratch(
            4,
            &deps,
            false,
            true,
            &mut r1,
            &mut s1,
        )
        .to_vec();
        let m2 = HyperEdgeCycleDetector::detect_cycles_flat_with_scratch(
            4,
            &sorted_deps,
            false,
            false,
            &mut r2,
            &mut s2,
        )
        .to_vec();
        assert_eq!(m1, m2);
        // Verify adjacency lists are strictly sorted by ascending neighbor
        for u in 0..4 {
            let out_slice = &s1.out_edges[s1.out_offsets[u]..s1.out_offsets[u + 1]];
            assert!(out_slice.windows(2).all(|w| w[0].neighbor() <= w[1].neighbor()));
            let in_slice = &s1.in_edges[s1.in_offsets[u]..s1.in_offsets[u + 1]];
            assert!(in_slice.windows(2).all(|w| w[0].neighbor() <= w[1].neighbor()));
        }
    }
}
