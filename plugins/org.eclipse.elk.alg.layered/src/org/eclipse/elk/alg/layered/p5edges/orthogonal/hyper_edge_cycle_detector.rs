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
pub(crate) struct SegmentDep {
    pub(crate) source: u32,
    pub(crate) target: u32,
    pub(crate) weight: i32,
    pub(crate) is_critical: bool,
}

const CRIT_BIT: u32 = 1u32 << 31;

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

/// Reusable scratch buffers for `HyperEdgeCycleDetector::detect_cycles_flat_with_scratch`
/// so multi-layer routing avoids ~18 heap allocations per layer.
#[derive(Default)]
pub(crate) struct FlatCycleScratch {
    in_weight: Vec<i32>,
    out_weight: Vec<i32>,
    crit_in_weight: Vec<i32>,
    crit_out_weight: Vec<i32>,
    in_counts: Vec<usize>,
    out_counts: Vec<usize>,
    out_offsets: Vec<usize>,
    in_offsets: Vec<usize>,
    out_edges: Vec<FlatDep>,
    in_edges: Vec<FlatDep>,
    out_cursor: Vec<usize>,
    in_cursor: Vec<usize>,
    mark: Vec<i32>,
    sources: VecDeque<usize>,
    sinks: VecDeque<usize>,
    prev: Vec<usize>,
    next: Vec<usize>,
    in_unprocessed: Vec<bool>,
    max_segments: Vec<usize>,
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

        scratch.in_weight.clear();
        scratch.in_weight.resize(n, 0);
        scratch.out_weight.clear();
        scratch.out_weight.resize(n, 0);
        scratch.crit_in_weight.clear();
        scratch.crit_in_weight.resize(n, 0);
        scratch.crit_out_weight.clear();
        scratch.crit_out_weight.resize(n, 0);
        scratch.in_counts.clear();
        scratch.in_counts.resize(n, 0);
        scratch.out_counts.clear();
        scratch.out_counts.resize(n, 0);

        for dep in deps {
            if dep.weight < 0 {
                continue;
            }
            let src = dep.source as usize;
            let tgt = dep.target as usize;
            let w = dep.weight;
            let is_crit = dep.is_critical;
            if is_crit {
                scratch.crit_out_weight[src] += w;
                scratch.crit_in_weight[tgt] += w;
            }
            if !critical_only || is_crit {
                scratch.out_weight[src] += w;
                scratch.in_weight[tgt] += w;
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
                if dep.weight <= 0 || (critical_only && !dep.is_critical) {
                    continue;
                }
                let src = dep.source as usize;
                let tgt = dep.target as usize;
                let pos_o = scratch.out_cursor[src];
                scratch.out_cursor[src] = pos_o + 1;
                scratch.out_edges[pos_o] = FlatDep::new(tgt, dep.weight, dep.is_critical);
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
                if dep.weight <= 0 || (critical_only && !dep.is_critical) {
                    continue;
                }
                let src = dep.source as usize;
                let tgt = dep.target as usize;
                let pos_o = scratch.out_cursor[src];
                scratch.out_cursor[src] = pos_o + 1;
                scratch.out_edges[pos_o] = FlatDep::new(tgt, dep.weight, dep.is_critical);
                let pos_i = scratch.in_cursor[tgt];
                scratch.in_cursor[tgt] = pos_i + 1;
                scratch.in_edges[pos_i] = FlatDep::new(src, dep.weight, dep.is_critical);
            }
        }

        Self::solve_marks_in_place(n, critical_only, scratch, random);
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

        // Map each segment pointer to its dense index 0..n
        let mut ptr_to_idx: FxHashMap<usize, usize> =
            FxHashMap::with_capacity_and_hasher(n, Default::default());
        for (idx, segment) in segments.iter().enumerate() {
            ptr_to_idx.insert(Rc::as_ptr(segment) as usize, idx);
        }

        // Flat per-segment state and CSR dependency lists (zero RefCell/Rc churn in main loop)
        let mut in_weight = vec![0i32; n];
        let mut out_weight = vec![0i32; n];
        let mut crit_in_weight = vec![0i32; n];
        let mut crit_out_weight = vec![0i32; n];

        let mut out_offsets = Vec::with_capacity(n + 1);
        let mut out_edges: Vec<FlatDep> = Vec::new();
        let mut in_offsets = Vec::with_capacity(n + 1);
        let mut in_edges: Vec<FlatDep> = Vec::new();

        out_offsets.push(0);
        in_offsets.push(0);

        for (idx, segment) in segments.iter().enumerate() {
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
                            in_edges.push(FlatDep::new(src_idx, w, is_crit));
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
                            out_edges.push(FlatDep::new(tgt_idx, w, is_crit));
                        }
                    }
                }
            }
            out_offsets.push(out_edges.len());

            in_weight[idx] = if critical_only { c_in } else { total_in };
            out_weight[idx] = if critical_only { c_out } else { total_out };
            crit_in_weight[idx] = c_in;
            crit_out_weight[idx] = c_out;
        }

        let mark = Self::solve_marks(
            n,
            critical_only,
            in_weight,
            out_weight,
            crit_in_weight,
            crit_out_weight,
            &out_offsets,
            &out_edges,
            &in_offsets,
            &in_edges,
            random,
        );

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

    fn solve_marks_in_place(
        n: usize,
        critical_only: bool,
        scratch: &mut FlatCycleScratch,
        random: &mut Random,
    ) {
        let in_weight = &mut scratch.in_weight[..n];
        let out_weight = &mut scratch.out_weight[..n];
        let crit_in_weight = &mut scratch.crit_in_weight[..n];
        let crit_out_weight = &mut scratch.crit_out_weight[..n];
        let out_offsets = &scratch.out_offsets[..=n];
        let out_edges = &scratch.out_edges;
        let in_offsets = &scratch.in_offsets[..=n];
        let in_edges = &scratch.in_edges;

        scratch.mark.clear();
        scratch.mark.reserve(n);
        scratch.sources.clear();
        scratch.sinks.clear();
        for idx in 0..n {
            scratch.mark.push(-(idx as i32) - 1);
            if out_weight[idx] == 0 {
                scratch.sinks.push_back(idx);
            } else if in_weight[idx] == 0 {
                scratch.sources.push_back(idx);
            }
        }

        let mut head: usize = n - 1;
        scratch.prev.clear();
        scratch.prev.resize(n, NONE);
        scratch.next.clear();
        scratch.next.resize(n, NONE);
        for i in 0..n {
            if i + 1 < n {
                scratch.prev[i] = i + 1;
            }
            if i > 0 {
                scratch.next[i] = i - 1;
            }
        }
        scratch.in_unprocessed.clear();
        scratch.in_unprocessed.resize(n, true);
        let mut remaining = n;

        let mark = &mut scratch.mark[..n];
        let prev = &mut scratch.prev[..n];
        let next = &mut scratch.next[..n];
        let in_unprocessed = &mut scratch.in_unprocessed[..n];
        let sources = &mut scratch.sources;
        let sinks = &mut scratch.sinks;
        let max_segments = &mut scratch.max_segments;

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
                let tgt = dep.neighbor();
                if mark[tgt] < 0 {
                    let new_in = in_weight[tgt] - dep.weight;
                    in_weight[tgt] = new_in;
                    if dep.is_critical() {
                        crit_in_weight[tgt] -= dep.weight;
                    }
                    if new_in <= 0 && out_weight[tgt] > 0 {
                        sources.push_back(tgt);
                    }
                }
            }
            for dep in &in_edges[in_offsets[node_idx]..in_offsets[node_idx + 1]] {
                let src = dep.neighbor();
                if mark[src] < 0 {
                    let new_out = out_weight[src] - dep.weight;
                    out_weight[src] = new_out;
                    if dep.is_critical() {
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
                unlink(sink, &mut head, prev, next, in_unprocessed, &mut remaining);
                mark[sink] = next_sink_mark;
                next_sink_mark -= 1;
                update_neighbors(
                    sink,
                    mark,
                    in_weight,
                    out_weight,
                    crit_in_weight,
                    crit_out_weight,
                    out_offsets,
                    out_edges,
                    in_offsets,
                    in_edges,
                    sources,
                    sinks,
                );
            }

            while let Some(source) = sources.pop_front() {
                unlink(source, &mut head, prev, next, in_unprocessed, &mut remaining);
                mark[source] = next_source_mark;
                next_source_mark += 1;
                update_neighbors(
                    source,
                    mark,
                    in_weight,
                    out_weight,
                    crit_in_weight,
                    crit_out_weight,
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
                unlink(max_node, &mut head, prev, next, in_unprocessed, &mut remaining);
                mark[max_node] = next_source_mark;
                next_source_mark += 1;
                update_neighbors(
                    max_node,
                    mark,
                    in_weight,
                    out_weight,
                    crit_in_weight,
                    crit_out_weight,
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
        for m in mark.iter_mut() {
            if *m < mark_base {
                *m += shift_base;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn solve_marks(
        n: usize,
        critical_only: bool,
        mut in_weight: Vec<i32>,
        mut out_weight: Vec<i32>,
        mut crit_in_weight: Vec<i32>,
        mut crit_out_weight: Vec<i32>,
        out_offsets: &[usize],
        out_edges: &[FlatDep],
        in_offsets: &[usize],
        in_edges: &[FlatDep],
        random: &mut Random,
    ) -> Vec<i32> {
        let mut mark = Vec::with_capacity(n);
        let mut sources: VecDeque<usize> = VecDeque::new();
        let mut sinks: VecDeque<usize> = VecDeque::new();
        for idx in 0..n {
            mark.push(-(idx as i32) - 1);
            if out_weight[idx] == 0 {
                sinks.push_back(idx);
            } else if in_weight[idx] == 0 {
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
                let tgt = dep.neighbor();
                if mark[tgt] < 0 {
                    let new_in = in_weight[tgt] - dep.weight;
                    in_weight[tgt] = new_in;
                    if dep.is_critical() {
                        crit_in_weight[tgt] -= dep.weight;
                    }
                    if new_in <= 0 && out_weight[tgt] > 0 {
                        sources.push_back(tgt);
                    }
                }
            }
            for dep in &in_edges[in_offsets[node_idx]..in_offsets[node_idx + 1]] {
                let src = dep.neighbor();
                if mark[src] < 0 {
                    let new_out = out_weight[src] - dep.weight;
                    out_weight[src] = new_out;
                    if dep.is_critical() {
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
                    out_offsets,
                    out_edges,
                    in_offsets,
                    in_edges,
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
                    out_offsets,
                    out_edges,
                    in_offsets,
                    in_edges,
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
                    out_offsets,
                    out_edges,
                    in_offsets,
                    in_edges,
                    &mut sources,
                    &mut sinks,
                );
            }
        }

        let shift_base = n as i32 + 1;
        for m in &mut mark {
            if *m < mark_base {
                *m += shift_base;
            }
        }
        mark
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counting_transpose_matches_sorted_dependency_order() {
        let deps = vec![
            SegmentDep { source: 2, target: 0, weight: 16, is_critical: false },
            SegmentDep { source: 0, target: 3, weight: 16, is_critical: false },
            SegmentDep { source: 3, target: 1, weight: 32, is_critical: true },
            SegmentDep { source: 1, target: 0, weight: 16, is_critical: false },
            SegmentDep { source: 2, target: 1, weight: 1, is_critical: false },
            SegmentDep { source: 3, target: 0, weight: 16, is_critical: false },
        ];
        let mut sorted_deps = deps.clone();
        sorted_deps.sort_by_key(|d| (d.source, d.target));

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
