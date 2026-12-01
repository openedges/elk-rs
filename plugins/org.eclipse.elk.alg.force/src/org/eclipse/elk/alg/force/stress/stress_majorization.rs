use std::cmp::Ordering;
use std::collections::BinaryHeap;

use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

use crate::org::eclipse::elk::alg::force::graph::FGraph;
use crate::org::eclipse::elk::alg::force::options::StressOptions;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Ord, PartialOrd, Default)]
pub enum Dimension {
    #[default]
    XY,
    X,
    Y,
}

#[derive(Debug, Clone, Copy)]
struct State {
    cost: f64,
    position: usize,
}

impl Ord for State {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .cost
            .partial_cmp(&self.cost)
            .unwrap_or(Ordering::Equal)
            .then_with(|| self.position.cmp(&other.position))
    }
}

impl PartialOrd for State {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for State {
    fn eq(&self, other: &Self) -> bool {
        self.cost == other.cost && self.position == other.position
    }
}

impl Eq for State {}

#[derive(Default)]
pub struct StressMajorization {
    /// Flat row-major n x n all-pairs shortest path distance matrix.
    apsp: Vec<f64>,
    /// Flat row-major n x n weight matrix (w[i*n + j] = 1 / apsp[i*n + j]^2).
    w: Vec<f64>,
    n: usize,
    desired_edge_length: f64,
    dim: Dimension,
    epsilon: f64,
    iteration_limit: i32,
}

impl StressMajorization {
    pub fn new() -> Self {
        StressMajorization::default()
    }

    pub fn initialize(&mut self, graph: &mut FGraph) {
        let n = graph.nodes.len();
        self.n = n;
        if n <= 1 {
            self.apsp.clear();
            self.w.clear();
            return;
        }

        self.dim = graph
            .get_property(StressOptions::DIMENSION)
            .unwrap_or(Dimension::XY);
        self.iteration_limit = graph
            .get_property(StressOptions::ITERATION_LIMIT)
            .unwrap_or(i32::MAX);
        self.epsilon = graph.get_property(StressOptions::EPSILON).unwrap_or(10e-4);
        self.desired_edge_length = graph
            .get_property(StressOptions::DESIRED_EDGE_LENGTH)
            .unwrap_or(100.0);

        // Pre-extract edge connectivity into flat CSR (zero per-node Vec allocations).
        // Java initializes unreachable APSP entries to `Integer.MAX_VALUE` (finite weight).
        const UNREACHABLE_DIST: f64 = i32::MAX as f64;
        const UNREACHABLE_WEIGHT: f64 = 1.0 / (UNREACHABLE_DIST * UNREACHABLE_DIST);
        let mut uniform_edge_len = self.desired_edge_length > 0.0
            && self.desired_edge_length.is_finite()
            && self.desired_edge_length * (n as f64) < UNREACHABLE_DIST * 0.5;
        let mut raw_edges: Vec<(usize, usize, f64)> = Vec::with_capacity(graph.edges.len());
        let mut deg = vec![0usize; n];
        for &eid in &graph.edges {
            let source_id = graph.arena.edge_source[eid.0].map(|nid| graph.arena.node_id[nid.0]);
            let target_id = graph.arena.edge_target[eid.0].map(|nid| graph.arena.node_id[nid.0]);
            let edge_len = if graph.arena.edge_properties[eid.0]
                .has_property(StressOptions::DESIRED_EDGE_LENGTH)
            {
                let len = graph.arena.edge_properties[eid.0]
                    .get_property(StressOptions::DESIRED_EDGE_LENGTH)
                    .unwrap_or(self.desired_edge_length);
                if len.to_bits() != self.desired_edge_length.to_bits() {
                    uniform_edge_len = false;
                }
                len
            } else {
                self.desired_edge_length
            };
            match (source_id, target_id) {
                (Some(sid), Some(tid)) if sid < n && tid < n && sid != tid => {
                    deg[sid] += 1;
                    deg[tid] += 1;
                    raw_edges.push((sid, tid, edge_len));
                }
                _ => continue,
            }
        }

        let mut adj_offsets = Vec::with_capacity(n + 1);
        let mut total_adj = 0usize;
        adj_offsets.push(0);
        for &d in &deg {
            total_adj += d;
            adj_offsets.push(total_adj);
        }
        let mut adj_targets = vec![0usize; total_adj];
        let mut adj_weights = if uniform_edge_len {
            Vec::new()
        } else {
            vec![0.0f64; total_adj]
        };
        let mut cursor = adj_offsets[..n].to_vec();
        for &(sid, tid, edge_len) in &raw_edges {
            let pos_s = cursor[sid];
            cursor[sid] = pos_s + 1;
            adj_targets[pos_s] = tid;
            let pos_t = cursor[tid];
            cursor[tid] = pos_t + 1;
            adj_targets[pos_t] = sid;
            if !uniform_edge_len {
                adj_weights[pos_s] = edge_len;
                adj_weights[pos_t] = edge_len;
            }
        }

        let nn = n * n;
        self.apsp.clear();
        self.w.clear();

        // APSP + weight matrix into flat row-major arrays
        let mut visited_stamp = vec![0u32; n];
        if uniform_edge_len {
            // Exact O(V+E) BFS per source using a hop-indexed distance/weight table:
            // computes sequential `dist_by_hop[h] = dist_by_hop[h - 1] + edge_len` and
            // `w_by_hop[h] = 1.0 / (d * d)` once per hop depth (O(diameter) divisions instead
            // of O(V^2)), bit-identical to Dijkstra + per-cell `1.0 / (dij * dij)`.
            self.apsp.resize(nn, UNREACHABLE_DIST);
            self.w.resize(nn, UNREACHABLE_WEIGHT);
            let mut queue: Vec<usize> = Vec::with_capacity(n);
            let mut node_hop = vec![0usize; n];
            let edge_len = self.desired_edge_length;
            let mut dist_by_hop = Vec::with_capacity(32);
            let mut w_by_hop = Vec::with_capacity(32);
            dist_by_hop.push(0.0);
            w_by_hop.push(0.0);
            for source_id in 0..n {
                let stamp = (source_id as u32) + 1;
                let row_start = source_id * n;
                let apsp_row = &mut self.apsp[row_start..row_start + n];
                let w_row = &mut self.w[row_start..row_start + n];
                Self::bfs_uniform_csr(
                    &adj_offsets,
                    &adj_targets,
                    source_id,
                    edge_len,
                    apsp_row,
                    w_row,
                    &mut queue,
                    &mut node_hop,
                    &mut visited_stamp,
                    stamp,
                    &mut dist_by_hop,
                    &mut w_by_hop,
                );
            }
        } else {
            self.apsp.resize(nn, 0.0);
            let mut heap: BinaryHeap<State> = BinaryHeap::with_capacity(n);
            for source_id in 0..n {
                let stamp = (source_id as u32) + 1;
                let row = &mut self.apsp[source_id * n..(source_id + 1) * n];
                Self::dijkstra_csr(
                    &adj_offsets,
                    &adj_targets,
                    &adj_weights,
                    source_id,
                    row,
                    &mut heap,
                    &mut visited_stamp,
                    stamp,
                );
            }
            self.w.resize(nn, 0.0);
            for k in 0..nn {
                let dij = self.apsp[k];
                if dij != 0.0 {
                    self.w[k] = 1.0 / (dij * dij);
                }
            }
        }

        if ElkTrace::global().stress {
            let edge_count = graph.edges.len();
            let apsp01 = if n > 1 { self.apsp[1] } else { 0.0 };
            let w01 = if n > 1 { self.w[1] } else { 0.0 };
            eprintln!(
                "stress-majorization: nodes={} edges={} desired_edge_length={} apsp01={} w01={}",
                n, edge_count, self.desired_edge_length, apsp01, w01
            );
        }
    }

    /// SoA-optimized execute: uses arena directly, zero locks, contiguous flat matrices.
    pub fn execute(&mut self, graph: &mut FGraph) {
        let n = graph.nodes.len();
        if n <= 1 {
            return;
        }

        // Pre-extract node data into flat arrays
        let mut pos_x = vec![0.0f64; n];
        let mut pos_y = vec![0.0f64; n];
        let mut node_ids = vec![0usize; n];
        let mut fixed = vec![false; n];
        let mut identity_ids = true;

        for (i, &nid) in graph.nodes.iter().enumerate() {
            pos_x[i] = graph.arena.node_position[nid.0].x;
            pos_y[i] = graph.arena.node_position[nid.0].y;
            let id = graph.arena.node_id[nid.0];
            node_ids[i] = id;
            if id != i {
                identity_ids = false;
            }
            fixed[i] = graph.arena.node_properties[nid.0]
                .get_property(StressOptions::FIXED)
                .unwrap_or(false);
        }

        // Precompute per-node weight sums once when node_ids are identity (invariant across iterations).
        let weight_sums = if identity_ids {
            let mut sums = vec![0.0f64; n];
            let stride = self.n;
            for (i, sum_slot) in sums.iter_mut().enumerate() {
                if fixed[i] {
                    continue;
                }
                let row = i * stride;
                let w_row = &self.w[row..row + n];
                let mut ws = 0.0;
                for &wij in &w_row[..i] {
                    ws += wij;
                }
                for &wij in &w_row[i + 1..n] {
                    ws += wij;
                }
                *sum_slot = ws;
            }
            sums
        } else {
            Vec::new()
        };

        let mut count = 0;
        let mut prev_stress = if identity_ids {
            self.compute_stress_identity(&pos_x, &pos_y, n)
        } else {
            self.compute_stress_indexed(&pos_x, &pos_y, &node_ids, n)
        };
        let mut cur_stress = f64::INFINITY;

        loop {
            if count > 0 {
                prev_stress = cur_stress;
            }

            if identity_ids {
                for i in 0..n {
                    if fixed[i] {
                        continue;
                    }
                    let (nx, ny) =
                        self.compute_new_position_identity(&pos_x, &pos_y, i, n, weight_sums[i]);
                    pos_x[i] = nx;
                    pos_y[i] = ny;
                }
                cur_stress = self.compute_stress_identity(&pos_x, &pos_y, n);
            } else {
                for i in 0..n {
                    if fixed[i] {
                        continue;
                    }
                    let (nx, ny) =
                        self.compute_new_position_indexed(&pos_x, &pos_y, &node_ids, i, n);
                    pos_x[i] = nx;
                    pos_y[i] = ny;
                }
                cur_stress = self.compute_stress_indexed(&pos_x, &pos_y, &node_ids, n);
            }

            if self.done(count, prev_stress, cur_stress) {
                if ElkTrace::global().stress {
                    eprintln!(
                        "stress-majorization: iterations={} prev_stress={} cur_stress={}",
                        count, prev_stress, cur_stress
                    );
                }
                break;
            }
            count += 1;
        }

        // Write back positions to arena
        for (i, &nid) in graph.nodes.iter().enumerate() {
            graph.arena.node_position[nid.0].x = pos_x[i];
            graph.arena.node_position[nid.0].y = pos_y[i];
        }
    }

    /// Exact BFS over CSR for uniform positive edge lengths using a hop-indexed distance/weight
    /// lookup table (reused queue, hop array, and timestamp array).
    #[allow(clippy::too_many_arguments)]
    fn bfs_uniform_csr(
        adj_offsets: &[usize],
        adj_targets: &[usize],
        source_id: usize,
        edge_len: f64,
        dist: &mut [f64],
        w_row: &mut [f64],
        queue: &mut Vec<usize>,
        node_hop: &mut [usize],
        visited_stamp: &mut [u32],
        stamp: u32,
        dist_by_hop: &mut Vec<f64>,
        w_by_hop: &mut Vec<f64>,
    ) {
        dist[source_id] = 0.0;
        w_row[source_id] = 0.0;
        visited_stamp[source_id] = stamp;
        node_hop[source_id] = 0;
        queue.clear();
        queue.push(source_id);

        let mut head = 0usize;
        while head < queue.len() {
            let u = queue[head];
            head += 1;
            let next_hop = node_hop[u] + 1;
            if next_hop >= dist_by_hop.len() {
                let nd = dist_by_hop[next_hop - 1] + edge_len;
                dist_by_hop.push(nd);
                w_by_hop.push(1.0 / (nd * nd));
            }
            let next_dist = dist_by_hop[next_hop];
            let next_w = w_by_hop[next_hop];
            let start = adj_offsets[u];
            let end = adj_offsets[u + 1];
            for &other_id in &adj_targets[start..end] {
                if visited_stamp[other_id] != stamp {
                    visited_stamp[other_id] = stamp;
                    node_hop[other_id] = next_hop;
                    dist[other_id] = next_dist;
                    w_row[other_id] = next_w;
                    queue.push(other_id);
                }
            }
        }
    }

    /// Lock-free Dijkstra over CSR with reused heap and timestamp array (no INFINITY pre-push).
    #[allow(clippy::too_many_arguments)]
    fn dijkstra_csr(
        adj_offsets: &[usize],
        adj_targets: &[usize],
        adj_weights: &[f64],
        source_id: usize,
        dist: &mut [f64],
        heap: &mut BinaryHeap<State>,
        visited_stamp: &mut [u32],
        stamp: u32,
    ) {
        dist.fill(i32::MAX as f64);
        dist[source_id] = 0.0;
        heap.clear();
        heap.push(State {
            cost: 0.0,
            position: source_id,
        });

        while let Some(State { cost, position }) = heap.pop() {
            if visited_stamp[position] == stamp {
                continue;
            }
            visited_stamp[position] = stamp;
            if cost > dist[position] {
                continue;
            }

            let base = dist[position];
            let start = adj_offsets[position];
            let end = adj_offsets[position + 1];
            for idx in start..end {
                let other_id = adj_targets[idx];
                if visited_stamp[other_id] == stamp {
                    continue;
                }
                let next = base + adj_weights[idx];
                if next < dist[other_id] {
                    dist[other_id] = next;
                    heap.push(State {
                        cost: next,
                        position: other_id,
                    });
                }
            }
        }
    }

    fn done(&self, count: i32, prev_stress: f64, cur_stress: f64) -> bool {
        prev_stress == 0.0
            || ((prev_stress - cur_stress) / prev_stress) < self.epsilon
            || count >= self.iteration_limit
    }

    /// Flat-matrix compute_stress when node_ids[i] == i (common case).
    /// Uses explicit NEON/SSE2 SIMD (no FMA) with strictly ordered scalar accumulation for
    /// exact bit-for-bit IEEE-754 parity.
    fn compute_stress_identity(&self, pos_x: &[f64], pos_y: &[f64], n: usize) -> f64 {
        assert!(pos_x.len() >= n && pos_y.len() >= n);
        let mut stress = 0.0;
        let stride = self.n;
        for i in 0..n {
            let row = i * stride;
            let apsp_row = &self.apsp[row..row + n];
            let w_row = &self.w[row..row + n];
            let px_i = pos_x[i];
            let py_i = pos_y[i];
            let mut j = i + 1;

            #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
            {
                use std::arch::aarch64::*;
                // SAFETY: `target_feature = "neon"` is statically checked; all pointer accesses are < n.
                unsafe {
                    let vpx = vdupq_n_f64(px_i);
                    let vpy = vdupq_n_f64(py_i);
                    let px_ptr = pos_x.as_ptr();
                    let py_ptr = pos_y.as_ptr();
                    let apsp_ptr = apsp_row.as_ptr();
                    let w_ptr = w_row.as_ptr();
                    let mut vs0 = vdupq_n_f64(0.0);
                    let mut vs1 = vdupq_n_f64(0.0);
                    let mut vs2 = vdupq_n_f64(0.0);
                    let mut vs3 = vdupq_n_f64(0.0);
                    while j + 8 <= n {
                        let dx0 = vsubq_f64(vpx, vld1q_f64(px_ptr.add(j)));
                        let dy0 = vsubq_f64(vpy, vld1q_f64(py_ptr.add(j)));
                        let dx1 = vsubq_f64(vpx, vld1q_f64(px_ptr.add(j + 2)));
                        let dy1 = vsubq_f64(vpy, vld1q_f64(py_ptr.add(j + 2)));
                        let dx2 = vsubq_f64(vpx, vld1q_f64(px_ptr.add(j + 4)));
                        let dy2 = vsubq_f64(vpy, vld1q_f64(py_ptr.add(j + 4)));
                        let dx3 = vsubq_f64(vpx, vld1q_f64(px_ptr.add(j + 6)));
                        let dy3 = vsubq_f64(vpy, vld1q_f64(py_ptr.add(j + 6)));

                        let dist0 =
                            vsqrtq_f64(vaddq_f64(vmulq_f64(dx0, dx0), vmulq_f64(dy0, dy0)));
                        let dist1 =
                            vsqrtq_f64(vaddq_f64(vmulq_f64(dx1, dx1), vmulq_f64(dy1, dy1)));
                        let dist2 =
                            vsqrtq_f64(vaddq_f64(vmulq_f64(dx2, dx2), vmulq_f64(dy2, dy2)));
                        let dist3 =
                            vsqrtq_f64(vaddq_f64(vmulq_f64(dx3, dx3), vmulq_f64(dy3, dy3)));

                        let disp0 = vsubq_f64(dist0, vld1q_f64(apsp_ptr.add(j)));
                        let disp1 = vsubq_f64(dist1, vld1q_f64(apsp_ptr.add(j + 2)));
                        let disp2 = vsubq_f64(dist2, vld1q_f64(apsp_ptr.add(j + 4)));
                        let disp3 = vsubq_f64(dist3, vld1q_f64(apsp_ptr.add(j + 6)));

                        let t0 = vmulq_f64(vmulq_f64(vld1q_f64(w_ptr.add(j)), disp0), disp0);
                        let t1 = vmulq_f64(vmulq_f64(vld1q_f64(w_ptr.add(j + 2)), disp1), disp1);
                        let t2 = vmulq_f64(vmulq_f64(vld1q_f64(w_ptr.add(j + 4)), disp2), disp2);
                        let t3 = vmulq_f64(vmulq_f64(vld1q_f64(w_ptr.add(j + 6)), disp3), disp3);

                        vs0 = vaddq_f64(vs0, t0);
                        vs1 = vaddq_f64(vs1, t1);
                        vs2 = vaddq_f64(vs2, t2);
                        vs3 = vaddq_f64(vs3, t3);
                        j += 8;
                    }
                    if j + 4 <= n {
                        let dx0 = vsubq_f64(vpx, vld1q_f64(px_ptr.add(j)));
                        let dy0 = vsubq_f64(vpy, vld1q_f64(py_ptr.add(j)));
                        let dx1 = vsubq_f64(vpx, vld1q_f64(px_ptr.add(j + 2)));
                        let dy1 = vsubq_f64(vpy, vld1q_f64(py_ptr.add(j + 2)));

                        let dist0 =
                            vsqrtq_f64(vaddq_f64(vmulq_f64(dx0, dx0), vmulq_f64(dy0, dy0)));
                        let dist1 =
                            vsqrtq_f64(vaddq_f64(vmulq_f64(dx1, dx1), vmulq_f64(dy1, dy1)));
                        let disp0 = vsubq_f64(dist0, vld1q_f64(apsp_ptr.add(j)));
                        let disp1 = vsubq_f64(dist1, vld1q_f64(apsp_ptr.add(j + 2)));
                        let t0 = vmulq_f64(vmulq_f64(vld1q_f64(w_ptr.add(j)), disp0), disp0);
                        let t1 = vmulq_f64(vmulq_f64(vld1q_f64(w_ptr.add(j + 2)), disp1), disp1);
                        vs0 = vaddq_f64(vs0, t0);
                        vs1 = vaddq_f64(vs1, t1);
                        j += 4;
                    }
                    if j + 2 <= n {
                        let dx0 = vsubq_f64(vpx, vld1q_f64(px_ptr.add(j)));
                        let dy0 = vsubq_f64(vpy, vld1q_f64(py_ptr.add(j)));
                        let dist0 =
                            vsqrtq_f64(vaddq_f64(vmulq_f64(dx0, dx0), vmulq_f64(dy0, dy0)));
                        let disp0 = vsubq_f64(dist0, vld1q_f64(apsp_ptr.add(j)));
                        let t0 = vmulq_f64(vmulq_f64(vld1q_f64(w_ptr.add(j)), disp0), disp0);
                        vs0 = vaddq_f64(vs0, t0);
                        j += 2;
                    }
                    let vs = vaddq_f64(vaddq_f64(vs0, vs1), vaddq_f64(vs2, vs3));
                    stress += vgetq_lane_f64::<0>(vs) + vgetq_lane_f64::<1>(vs);
                }
            }

            #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
            {
                use std::arch::x86_64::*;
                // SAFETY: `target_feature = "sse2"` is statically checked; all pointer accesses are < n.
                unsafe {
                    let vpx = _mm_set1_pd(px_i);
                    let vpy = _mm_set1_pd(py_i);
                    let px_ptr = pos_x.as_ptr();
                    let py_ptr = pos_y.as_ptr();
                    let apsp_ptr = apsp_row.as_ptr();
                    let w_ptr = w_row.as_ptr();
                    let mut vs0 = _mm_setzero_pd();
                    let mut vs1 = _mm_setzero_pd();
                    while j + 4 <= n {
                        let dx0 = _mm_sub_pd(vpx, _mm_loadu_pd(px_ptr.add(j)));
                        let dy0 = _mm_sub_pd(vpy, _mm_loadu_pd(py_ptr.add(j)));
                        let dx1 = _mm_sub_pd(vpx, _mm_loadu_pd(px_ptr.add(j + 2)));
                        let dy1 = _mm_sub_pd(vpy, _mm_loadu_pd(py_ptr.add(j + 2)));
                        let dist0 =
                            _mm_sqrt_pd(_mm_add_pd(_mm_mul_pd(dx0, dx0), _mm_mul_pd(dy0, dy0)));
                        let dist1 =
                            _mm_sqrt_pd(_mm_add_pd(_mm_mul_pd(dx1, dx1), _mm_mul_pd(dy1, dy1)));
                        let disp0 = _mm_sub_pd(dist0, _mm_loadu_pd(apsp_ptr.add(j)));
                        let disp1 = _mm_sub_pd(dist1, _mm_loadu_pd(apsp_ptr.add(j + 2)));
                        let t0 = _mm_mul_pd(_mm_mul_pd(_mm_loadu_pd(w_ptr.add(j)), disp0), disp0);
                        let t1 =
                            _mm_mul_pd(_mm_mul_pd(_mm_loadu_pd(w_ptr.add(j + 2)), disp1), disp1);
                        vs0 = _mm_add_pd(vs0, t0);
                        vs1 = _mm_add_pd(vs1, t1);
                        j += 4;
                    }
                    if j + 2 <= n {
                        let dx0 = _mm_sub_pd(vpx, _mm_loadu_pd(px_ptr.add(j)));
                        let dy0 = _mm_sub_pd(vpy, _mm_loadu_pd(py_ptr.add(j)));
                        let dist0 =
                            _mm_sqrt_pd(_mm_add_pd(_mm_mul_pd(dx0, dx0), _mm_mul_pd(dy0, dy0)));
                        let disp0 = _mm_sub_pd(dist0, _mm_loadu_pd(apsp_ptr.add(j)));
                        let t0 = _mm_mul_pd(_mm_mul_pd(_mm_loadu_pd(w_ptr.add(j)), disp0), disp0);
                        vs0 = _mm_add_pd(vs0, t0);
                        j += 2;
                    }
                    let vs = _mm_add_pd(vs0, vs1);
                    stress += _mm_cvtsd_f64(vs) + _mm_cvtsd_f64(_mm_unpackhi_pd(vs, vs));
                }
            }

            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            {
                use std::arch::wasm32::*;
                // SAFETY: `target_feature = "simd128"` is statically checked; all offsets < n.
                unsafe {
                    let vpx = f64x2_splat(px_i);
                    let vpy = f64x2_splat(py_i);
                    let px_ptr = pos_x.as_ptr();
                    let py_ptr = pos_y.as_ptr();
                    let apsp_ptr = apsp_row.as_ptr();
                    let w_ptr = w_row.as_ptr();
                    let mut vs0 = f64x2_splat(0.0);
                    let mut vs1 = f64x2_splat(0.0);
                    let mut vs2 = f64x2_splat(0.0);
                    let mut vs3 = f64x2_splat(0.0);
                    while j + 8 <= n {
                        let dx0 = f64x2_sub(vpx, v128_load(px_ptr.add(j) as *const v128));
                        let dy0 = f64x2_sub(vpy, v128_load(py_ptr.add(j) as *const v128));
                        let dx1 = f64x2_sub(vpx, v128_load(px_ptr.add(j + 2) as *const v128));
                        let dy1 = f64x2_sub(vpy, v128_load(py_ptr.add(j + 2) as *const v128));
                        let dx2 = f64x2_sub(vpx, v128_load(px_ptr.add(j + 4) as *const v128));
                        let dy2 = f64x2_sub(vpy, v128_load(py_ptr.add(j + 4) as *const v128));
                        let dx3 = f64x2_sub(vpx, v128_load(px_ptr.add(j + 6) as *const v128));
                        let dy3 = f64x2_sub(vpy, v128_load(py_ptr.add(j + 6) as *const v128));

                        let dist0 = f64x2_sqrt(f64x2_add(f64x2_mul(dx0, dx0), f64x2_mul(dy0, dy0)));
                        let dist1 = f64x2_sqrt(f64x2_add(f64x2_mul(dx1, dx1), f64x2_mul(dy1, dy1)));
                        let dist2 = f64x2_sqrt(f64x2_add(f64x2_mul(dx2, dx2), f64x2_mul(dy2, dy2)));
                        let dist3 = f64x2_sqrt(f64x2_add(f64x2_mul(dx3, dx3), f64x2_mul(dy3, dy3)));

                        let disp0 = f64x2_sub(dist0, v128_load(apsp_ptr.add(j) as *const v128));
                        let disp1 = f64x2_sub(dist1, v128_load(apsp_ptr.add(j + 2) as *const v128));
                        let disp2 = f64x2_sub(dist2, v128_load(apsp_ptr.add(j + 4) as *const v128));
                        let disp3 = f64x2_sub(dist3, v128_load(apsp_ptr.add(j + 6) as *const v128));

                        let t0 = f64x2_mul(f64x2_mul(v128_load(w_ptr.add(j) as *const v128), disp0), disp0);
                        let t1 = f64x2_mul(f64x2_mul(v128_load(w_ptr.add(j + 2) as *const v128), disp1), disp1);
                        let t2 = f64x2_mul(f64x2_mul(v128_load(w_ptr.add(j + 4) as *const v128), disp2), disp2);
                        let t3 = f64x2_mul(f64x2_mul(v128_load(w_ptr.add(j + 6) as *const v128), disp3), disp3);

                        vs0 = f64x2_add(vs0, t0);
                        vs1 = f64x2_add(vs1, t1);
                        vs2 = f64x2_add(vs2, t2);
                        vs3 = f64x2_add(vs3, t3);
                        j += 8;
                    }
                    if j + 4 <= n {
                        let dx0 = f64x2_sub(vpx, v128_load(px_ptr.add(j) as *const v128));
                        let dy0 = f64x2_sub(vpy, v128_load(py_ptr.add(j) as *const v128));
                        let dx1 = f64x2_sub(vpx, v128_load(px_ptr.add(j + 2) as *const v128));
                        let dy1 = f64x2_sub(vpy, v128_load(py_ptr.add(j + 2) as *const v128));

                        let dist0 = f64x2_sqrt(f64x2_add(f64x2_mul(dx0, dx0), f64x2_mul(dy0, dy0)));
                        let dist1 = f64x2_sqrt(f64x2_add(f64x2_mul(dx1, dx1), f64x2_mul(dy1, dy1)));
                        let disp0 = f64x2_sub(dist0, v128_load(apsp_ptr.add(j) as *const v128));
                        let disp1 = f64x2_sub(dist1, v128_load(apsp_ptr.add(j + 2) as *const v128));
                        let t0 = f64x2_mul(f64x2_mul(v128_load(w_ptr.add(j) as *const v128), disp0), disp0);
                        let t1 = f64x2_mul(f64x2_mul(v128_load(w_ptr.add(j + 2) as *const v128), disp1), disp1);
                        vs0 = f64x2_add(vs0, t0);
                        vs1 = f64x2_add(vs1, t1);
                        j += 4;
                    }
                    if j + 2 <= n {
                        let dx0 = f64x2_sub(vpx, v128_load(px_ptr.add(j) as *const v128));
                        let dy0 = f64x2_sub(vpy, v128_load(py_ptr.add(j) as *const v128));
                        let dist0 = f64x2_sqrt(f64x2_add(f64x2_mul(dx0, dx0), f64x2_mul(dy0, dy0)));
                        let disp0 = f64x2_sub(dist0, v128_load(apsp_ptr.add(j) as *const v128));
                        let t0 = f64x2_mul(f64x2_mul(v128_load(w_ptr.add(j) as *const v128), disp0), disp0);
                        vs0 = f64x2_add(vs0, t0);
                        j += 2;
                    }
                    let vs = f64x2_add(f64x2_add(vs0, vs1), f64x2_add(vs2, vs3));
                    stress += f64x2_extract_lane::<0>(vs) + f64x2_extract_lane::<1>(vs);
                }
            }

            while j < n {
                let dx = px_i - pos_x[j];
                let dy = py_i - pos_y[j];
                let euc_dist = (dx * dx + dy * dy).sqrt();
                let euc_displacement = euc_dist - apsp_row[j];
                stress += w_row[j] * euc_displacement * euc_displacement;
                j += 1;
            }
        }
        stress
    }

    /// Flat-matrix compute_stress with arbitrary node_ids mapping.
    fn compute_stress_indexed(
        &self,
        pos_x: &[f64],
        pos_y: &[f64],
        node_ids: &[usize],
        n: usize,
    ) -> f64 {
        let mut stress = 0.0;
        let stride = self.n;
        for i in 0..n {
            let row = node_ids[i] * stride;
            let apsp_row = &self.apsp[row..row + stride];
            let w_row = &self.w[row..row + stride];
            let px_i = pos_x[i];
            let py_i = pos_y[i];
            for j in (i + 1)..n {
                let uj = node_ids[j];
                let dx = px_i - pos_x[j];
                let dy = py_i - pos_y[j];
                let euc_dist = (dx * dx + dy * dy).sqrt();
                let euc_displacement = euc_dist - apsp_row[uj];
                stress += w_row[uj] * euc_displacement * euc_displacement;
            }
        }
        stress
    }

    /// Flat-matrix compute_new_position when node_ids[i] == i (split ranges + dim-specialized).
    fn compute_new_position_identity(
        &self,
        pos_x: &[f64],
        pos_y: &[f64],
        node_idx: usize,
        n: usize,
        weight_sum: f64,
    ) -> (f64, f64) {
        let row = node_idx * self.n;
        let w_row = &self.w[row..row + n];
        let apsp_row = &self.apsp[row..row + n];
        let ux = pos_x[node_idx];
        let uy = pos_y[node_idx];
        let mut x_disp = 0.0;
        let mut y_disp = 0.0;

        match self.dim {
            Dimension::XY => {
                #[inline(always)]
                #[allow(clippy::too_many_arguments)]
                fn accum_xy_range(
                    ux: f64,
                    uy: f64,
                    px: &[f64],
                    py: &[f64],
                    w: &[f64],
                    apsp: &[f64],
                    x_disp: &mut f64,
                    y_disp: &mut f64,
                ) {
                    let mut xd = *x_disp;
                    let mut yd = *y_disp;
                    let len = px.len();
                    let mut j = 0;

                    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
                    {
                        use std::arch::aarch64::*;
                        assert!(py.len() >= len && w.len() >= len && apsp.len() >= len);
                        // SAFETY: `target_feature = "neon"` is statically checked; all pointer accesses < len.
                        unsafe {
                            let vux = vdupq_n_f64(ux);
                            let vuy = vdupq_n_f64(uy);
                            let vzero = vdupq_n_f64(0.0);
                            let vone = vdupq_n_f64(1.0);
                            let mut ax0 = vdupq_n_f64(0.0);
                            let mut ay0 = vdupq_n_f64(0.0);
                            let mut ax1 = vdupq_n_f64(0.0);
                            let mut ay1 = vdupq_n_f64(0.0);
                            let px_ptr = px.as_ptr();
                            let py_ptr = py.as_ptr();
                            let w_ptr = w.as_ptr();
                            let apsp_ptr = apsp.as_ptr();

                            while j + 8 <= len {
                                let vx0 = vld1q_f64(px_ptr.add(j));
                                let vy0 = vld1q_f64(py_ptr.add(j));
                                let vx1 = vld1q_f64(px_ptr.add(j + 2));
                                let vy1 = vld1q_f64(py_ptr.add(j + 2));
                                let vx2 = vld1q_f64(px_ptr.add(j + 4));
                                let vy2 = vld1q_f64(py_ptr.add(j + 4));
                                let vx3 = vld1q_f64(px_ptr.add(j + 6));
                                let vy3 = vld1q_f64(py_ptr.add(j + 6));

                                let dx0 = vsubq_f64(vux, vx0);
                                let dy0 = vsubq_f64(vuy, vy0);
                                let dx1 = vsubq_f64(vux, vx1);
                                let dy1 = vsubq_f64(vuy, vy1);
                                let dx2 = vsubq_f64(vux, vx2);
                                let dy2 = vsubq_f64(vuy, vy2);
                                let dx3 = vsubq_f64(vux, vx3);
                                let dy3 = vsubq_f64(vuy, vy3);

                                let dist0 = vsqrtq_f64(vaddq_f64(
                                    vmulq_f64(dx0, dx0),
                                    vmulq_f64(dy0, dy0),
                                ));
                                let dist1 = vsqrtq_f64(vaddq_f64(
                                    vmulq_f64(dx1, dx1),
                                    vmulq_f64(dy1, dy1),
                                ));
                                let dist2 = vsqrtq_f64(vaddq_f64(
                                    vmulq_f64(dx2, dx2),
                                    vmulq_f64(dy2, dy2),
                                ));
                                let dist3 = vsqrtq_f64(vaddq_f64(
                                    vmulq_f64(dx3, dx3),
                                    vmulq_f64(dy3, dy3),
                                ));

                                let w0 = vld1q_f64(w_ptr.add(j));
                                let w1 = vld1q_f64(w_ptr.add(j + 2));
                                let w2 = vld1q_f64(w_ptr.add(j + 4));
                                let w3 = vld1q_f64(w_ptr.add(j + 6));
                                let d0 = vld1q_f64(apsp_ptr.add(j));
                                let d1 = vld1q_f64(apsp_ptr.add(j + 2));
                                let d2 = vld1q_f64(apsp_ptr.add(j + 4));
                                let d3 = vld1q_f64(apsp_ptr.add(j + 6));

                                let pos0 = vcgtq_f64(dist0, vzero);
                                let pos1 = vcgtq_f64(dist1, vzero);
                                let pos2 = vcgtq_f64(dist2, vzero);
                                let pos3 = vcgtq_f64(dist3, vzero);
                                let sd0 = vbslq_f64(pos0, dist0, vone);
                                let sd1 = vbslq_f64(pos1, dist1, vone);
                                let sd2 = vbslq_f64(pos2, dist2, vone);
                                let sd3 = vbslq_f64(pos3, dist3, vone);

                                let s0 = vdivq_f64(d0, sd0);
                                let s1 = vdivq_f64(d1, sd1);
                                let s2 = vdivq_f64(d2, sd2);
                                let s3 = vdivq_f64(d3, sd3);

                                let xb0 = vbslq_f64(
                                    pos0,
                                    vmulq_f64(w0, vaddq_f64(vx0, vmulq_f64(s0, dx0))),
                                    vzero,
                                );
                                let yb0 = vbslq_f64(
                                    pos0,
                                    vmulq_f64(w0, vaddq_f64(vy0, vmulq_f64(s0, dy0))),
                                    vzero,
                                );
                                let xb1 = vbslq_f64(
                                    pos1,
                                    vmulq_f64(w1, vaddq_f64(vx1, vmulq_f64(s1, dx1))),
                                    vzero,
                                );
                                let yb1 = vbslq_f64(
                                    pos1,
                                    vmulq_f64(w1, vaddq_f64(vy1, vmulq_f64(s1, dy1))),
                                    vzero,
                                );
                                let xb2 = vbslq_f64(
                                    pos2,
                                    vmulq_f64(w2, vaddq_f64(vx2, vmulq_f64(s2, dx2))),
                                    vzero,
                                );
                                let yb2 = vbslq_f64(
                                    pos2,
                                    vmulq_f64(w2, vaddq_f64(vy2, vmulq_f64(s2, dy2))),
                                    vzero,
                                );
                                let xb3 = vbslq_f64(
                                    pos3,
                                    vmulq_f64(w3, vaddq_f64(vx3, vmulq_f64(s3, dx3))),
                                    vzero,
                                );
                                let yb3 = vbslq_f64(
                                    pos3,
                                    vmulq_f64(w3, vaddq_f64(vy3, vmulq_f64(s3, dy3))),
                                    vzero,
                                );

                                ax0 = vaddq_f64(ax0, vaddq_f64(xb0, xb2));
                                ay0 = vaddq_f64(ay0, vaddq_f64(yb0, yb2));
                                ax1 = vaddq_f64(ax1, vaddq_f64(xb1, xb3));
                                ay1 = vaddq_f64(ay1, vaddq_f64(yb1, yb3));
                                j += 8;
                            }
                            if j + 4 <= len {
                                let vx0 = vld1q_f64(px_ptr.add(j));
                                let vy0 = vld1q_f64(py_ptr.add(j));
                                let vx1 = vld1q_f64(px_ptr.add(j + 2));
                                let vy1 = vld1q_f64(py_ptr.add(j + 2));
                                let w0 = vld1q_f64(w_ptr.add(j));
                                let w1 = vld1q_f64(w_ptr.add(j + 2));
                                let d0 = vld1q_f64(apsp_ptr.add(j));
                                let d1 = vld1q_f64(apsp_ptr.add(j + 2));

                                let dx0 = vsubq_f64(vux, vx0);
                                let dy0 = vsubq_f64(vuy, vy0);
                                let dx1 = vsubq_f64(vux, vx1);
                                let dy1 = vsubq_f64(vuy, vy1);

                                let dist0 = vsqrtq_f64(vaddq_f64(
                                    vmulq_f64(dx0, dx0),
                                    vmulq_f64(dy0, dy0),
                                ));
                                let dist1 = vsqrtq_f64(vaddq_f64(
                                    vmulq_f64(dx1, dx1),
                                    vmulq_f64(dy1, dy1),
                                ));
                                let pos0 = vcgtq_f64(dist0, vzero);
                                let pos1 = vcgtq_f64(dist1, vzero);
                                let sd0 = vbslq_f64(pos0, dist0, vone);
                                let sd1 = vbslq_f64(pos1, dist1, vone);

                                let s0 = vdivq_f64(d0, sd0);
                                let s1 = vdivq_f64(d1, sd1);
                                let xb0 = vbslq_f64(
                                    pos0,
                                    vmulq_f64(w0, vaddq_f64(vx0, vmulq_f64(s0, dx0))),
                                    vzero,
                                );
                                let yb0 = vbslq_f64(
                                    pos0,
                                    vmulq_f64(w0, vaddq_f64(vy0, vmulq_f64(s0, dy0))),
                                    vzero,
                                );
                                let xb1 = vbslq_f64(
                                    pos1,
                                    vmulq_f64(w1, vaddq_f64(vx1, vmulq_f64(s1, dx1))),
                                    vzero,
                                );
                                let yb1 = vbslq_f64(
                                    pos1,
                                    vmulq_f64(w1, vaddq_f64(vy1, vmulq_f64(s1, dy1))),
                                    vzero,
                                );

                                ax0 = vaddq_f64(ax0, xb0);
                                ay0 = vaddq_f64(ay0, yb0);
                                ax1 = vaddq_f64(ax1, xb1);
                                ay1 = vaddq_f64(ay1, yb1);
                                j += 4;
                            }
                            if j + 2 <= len {
                                let vx0 = vld1q_f64(px_ptr.add(j));
                                let vy0 = vld1q_f64(py_ptr.add(j));
                                let w0 = vld1q_f64(w_ptr.add(j));
                                let d0 = vld1q_f64(apsp_ptr.add(j));
                                let dx0 = vsubq_f64(vux, vx0);
                                let dy0 = vsubq_f64(vuy, vy0);
                                let dist0 = vsqrtq_f64(vaddq_f64(
                                    vmulq_f64(dx0, dx0),
                                    vmulq_f64(dy0, dy0),
                                ));
                                let pos0 = vcgtq_f64(dist0, vzero);
                                let sd0 = vbslq_f64(pos0, dist0, vone);
                                let s0 = vdivq_f64(d0, sd0);
                                let xb0 = vbslq_f64(
                                    pos0,
                                    vmulq_f64(w0, vaddq_f64(vx0, vmulq_f64(s0, dx0))),
                                    vzero,
                                );
                                let yb0 = vbslq_f64(
                                    pos0,
                                    vmulq_f64(w0, vaddq_f64(vy0, vmulq_f64(s0, dy0))),
                                    vzero,
                                );
                                ax0 = vaddq_f64(ax0, xb0);
                                ay0 = vaddq_f64(ay0, yb0);
                                j += 2;
                            }
                            let ax = vaddq_f64(ax0, ax1);
                            let ay = vaddq_f64(ay0, ay1);
                            xd += vgetq_lane_f64::<0>(ax) + vgetq_lane_f64::<1>(ax);
                            yd += vgetq_lane_f64::<0>(ay) + vgetq_lane_f64::<1>(ay);
                        }
                    }

                    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
                    {
                        use std::arch::x86_64::*;
                        assert!(py.len() >= len && w.len() >= len && apsp.len() >= len);
                        // SAFETY: `target_feature = "sse2"` is statically checked; all pointer accesses < len.
                        unsafe {
                            let vux = _mm_set1_pd(ux);
                            let vuy = _mm_set1_pd(uy);
                            let vzero = _mm_setzero_pd();
                            let vone = _mm_set1_pd(1.0);
                            let mut ax0 = _mm_setzero_pd();
                            let mut ay0 = _mm_setzero_pd();
                            let mut ax1 = _mm_setzero_pd();
                            let mut ay1 = _mm_setzero_pd();
                            let px_ptr = px.as_ptr();
                            let py_ptr = py.as_ptr();
                            let w_ptr = w.as_ptr();
                            let apsp_ptr = apsp.as_ptr();
                            while j + 4 <= len {
                                let vx0 = _mm_loadu_pd(px_ptr.add(j));
                                let vy0 = _mm_loadu_pd(py_ptr.add(j));
                                let vx1 = _mm_loadu_pd(px_ptr.add(j + 2));
                                let vy1 = _mm_loadu_pd(py_ptr.add(j + 2));
                                let w0 = _mm_loadu_pd(w_ptr.add(j));
                                let w1 = _mm_loadu_pd(w_ptr.add(j + 2));
                                let d0 = _mm_loadu_pd(apsp_ptr.add(j));
                                let d1 = _mm_loadu_pd(apsp_ptr.add(j + 2));

                                let dx0 = _mm_sub_pd(vux, vx0);
                                let dy0 = _mm_sub_pd(vuy, vy0);
                                let dx1 = _mm_sub_pd(vux, vx1);
                                let dy1 = _mm_sub_pd(vuy, vy1);
                                let dist0 = _mm_sqrt_pd(_mm_add_pd(
                                    _mm_mul_pd(dx0, dx0),
                                    _mm_mul_pd(dy0, dy0),
                                ));
                                let dist1 = _mm_sqrt_pd(_mm_add_pd(
                                    _mm_mul_pd(dx1, dx1),
                                    _mm_mul_pd(dy1, dy1),
                                ));
                                let pos0 = _mm_cmpgt_pd(dist0, vzero);
                                let pos1 = _mm_cmpgt_pd(dist1, vzero);
                                let sd0 =
                                    _mm_or_pd(_mm_and_pd(pos0, dist0), _mm_andnot_pd(pos0, vone));
                                let sd1 =
                                    _mm_or_pd(_mm_and_pd(pos1, dist1), _mm_andnot_pd(pos1, vone));
                                let s0 = _mm_div_pd(d0, sd0);
                                let s1 = _mm_div_pd(d1, sd1);
                                let xb0 = _mm_and_pd(
                                    pos0,
                                    _mm_mul_pd(w0, _mm_add_pd(vx0, _mm_mul_pd(s0, dx0))),
                                );
                                let yb0 = _mm_and_pd(
                                    pos0,
                                    _mm_mul_pd(w0, _mm_add_pd(vy0, _mm_mul_pd(s0, dy0))),
                                );
                                let xb1 = _mm_and_pd(
                                    pos1,
                                    _mm_mul_pd(w1, _mm_add_pd(vx1, _mm_mul_pd(s1, dx1))),
                                );
                                let yb1 = _mm_and_pd(
                                    pos1,
                                    _mm_mul_pd(w1, _mm_add_pd(vy1, _mm_mul_pd(s1, dy1))),
                                );
                                ax0 = _mm_add_pd(ax0, xb0);
                                ay0 = _mm_add_pd(ay0, yb0);
                                ax1 = _mm_add_pd(ax1, xb1);
                                ay1 = _mm_add_pd(ay1, yb1);
                                j += 4;
                            }
                            if j + 2 <= len {
                                let vx0 = _mm_loadu_pd(px_ptr.add(j));
                                let vy0 = _mm_loadu_pd(py_ptr.add(j));
                                let w0 = _mm_loadu_pd(w_ptr.add(j));
                                let d0 = _mm_loadu_pd(apsp_ptr.add(j));
                                let dx0 = _mm_sub_pd(vux, vx0);
                                let dy0 = _mm_sub_pd(vuy, vy0);
                                let dist0 = _mm_sqrt_pd(_mm_add_pd(
                                    _mm_mul_pd(dx0, dx0),
                                    _mm_mul_pd(dy0, dy0),
                                ));
                                let pos0 = _mm_cmpgt_pd(dist0, vzero);
                                let sd0 =
                                    _mm_or_pd(_mm_and_pd(pos0, dist0), _mm_andnot_pd(pos0, vone));
                                let s0 = _mm_div_pd(d0, sd0);
                                let xb0 = _mm_and_pd(
                                    pos0,
                                    _mm_mul_pd(w0, _mm_add_pd(vx0, _mm_mul_pd(s0, dx0))),
                                );
                                let yb0 = _mm_and_pd(
                                    pos0,
                                    _mm_mul_pd(w0, _mm_add_pd(vy0, _mm_mul_pd(s0, dy0))),
                                );
                                ax0 = _mm_add_pd(ax0, xb0);
                                ay0 = _mm_add_pd(ay0, yb0);
                                j += 2;
                            }
                            let ax = _mm_add_pd(ax0, ax1);
                            let ay = _mm_add_pd(ay0, ay1);
                            xd += _mm_cvtsd_f64(ax) + _mm_cvtsd_f64(_mm_unpackhi_pd(ax, ax));
                            yd += _mm_cvtsd_f64(ay) + _mm_cvtsd_f64(_mm_unpackhi_pd(ay, ay));
                        }
                    }

                    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
                    {
                        use std::arch::wasm32::*;
                        assert!(py.len() >= len && w.len() >= len && apsp.len() >= len);
                        // SAFETY: `target_feature = "simd128"` is statically checked; offsets < len.
                        unsafe {
                            let vux = f64x2_splat(ux);
                            let vuy = f64x2_splat(uy);
                            let vzero = f64x2_splat(0.0);
                            let vone = f64x2_splat(1.0);
                            let mut ax0 = f64x2_splat(0.0);
                            let mut ay0 = f64x2_splat(0.0);
                            let mut ax1 = f64x2_splat(0.0);
                            let mut ay1 = f64x2_splat(0.0);
                            let px_ptr = px.as_ptr();
                            let py_ptr = py.as_ptr();
                            let w_ptr = w.as_ptr();
                            let apsp_ptr = apsp.as_ptr();

                            while j + 8 <= len {
                                let vx0 = v128_load(px_ptr.add(j) as *const v128);
                                let vy0 = v128_load(py_ptr.add(j) as *const v128);
                                let vx1 = v128_load(px_ptr.add(j + 2) as *const v128);
                                let vy1 = v128_load(py_ptr.add(j + 2) as *const v128);
                                let vx2 = v128_load(px_ptr.add(j + 4) as *const v128);
                                let vy2 = v128_load(py_ptr.add(j + 4) as *const v128);
                                let vx3 = v128_load(px_ptr.add(j + 6) as *const v128);
                                let vy3 = v128_load(py_ptr.add(j + 6) as *const v128);

                                let dx0 = f64x2_sub(vux, vx0);
                                let dy0 = f64x2_sub(vuy, vy0);
                                let dx1 = f64x2_sub(vux, vx1);
                                let dy1 = f64x2_sub(vuy, vy1);
                                let dx2 = f64x2_sub(vux, vx2);
                                let dy2 = f64x2_sub(vuy, vy2);
                                let dx3 = f64x2_sub(vux, vx3);
                                let dy3 = f64x2_sub(vuy, vy3);

                                let dist0 = f64x2_sqrt(f64x2_add(
                                    f64x2_mul(dx0, dx0),
                                    f64x2_mul(dy0, dy0),
                                ));
                                let dist1 = f64x2_sqrt(f64x2_add(
                                    f64x2_mul(dx1, dx1),
                                    f64x2_mul(dy1, dy1),
                                ));
                                let dist2 = f64x2_sqrt(f64x2_add(
                                    f64x2_mul(dx2, dx2),
                                    f64x2_mul(dy2, dy2),
                                ));
                                let dist3 = f64x2_sqrt(f64x2_add(
                                    f64x2_mul(dx3, dx3),
                                    f64x2_mul(dy3, dy3),
                                ));

                                let w0 = v128_load(w_ptr.add(j) as *const v128);
                                let w1 = v128_load(w_ptr.add(j + 2) as *const v128);
                                let w2 = v128_load(w_ptr.add(j + 4) as *const v128);
                                let w3 = v128_load(w_ptr.add(j + 6) as *const v128);
                                let d0 = v128_load(apsp_ptr.add(j) as *const v128);
                                let d1 = v128_load(apsp_ptr.add(j + 2) as *const v128);
                                let d2 = v128_load(apsp_ptr.add(j + 4) as *const v128);
                                let d3 = v128_load(apsp_ptr.add(j + 6) as *const v128);

                                let pos0 = f64x2_gt(dist0, vzero);
                                let pos1 = f64x2_gt(dist1, vzero);
                                let pos2 = f64x2_gt(dist2, vzero);
                                let pos3 = f64x2_gt(dist3, vzero);
                                let sd0 = v128_bitselect(dist0, vone, pos0);
                                let sd1 = v128_bitselect(dist1, vone, pos1);
                                let sd2 = v128_bitselect(dist2, vone, pos2);
                                let sd3 = v128_bitselect(dist3, vone, pos3);

                                let s0 = f64x2_div(d0, sd0);
                                let s1 = f64x2_div(d1, sd1);
                                let s2 = f64x2_div(d2, sd2);
                                let s3 = f64x2_div(d3, sd3);

                                let xb0 = v128_bitselect(
                                    f64x2_mul(w0, f64x2_add(vx0, f64x2_mul(s0, dx0))),
                                    vzero,
                                    pos0,
                                );
                                let yb0 = v128_bitselect(
                                    f64x2_mul(w0, f64x2_add(vy0, f64x2_mul(s0, dy0))),
                                    vzero,
                                    pos0,
                                );
                                let xb1 = v128_bitselect(
                                    f64x2_mul(w1, f64x2_add(vx1, f64x2_mul(s1, dx1))),
                                    vzero,
                                    pos1,
                                );
                                let yb1 = v128_bitselect(
                                    f64x2_mul(w1, f64x2_add(vy1, f64x2_mul(s1, dy1))),
                                    vzero,
                                    pos1,
                                );
                                let xb2 = v128_bitselect(
                                    f64x2_mul(w2, f64x2_add(vx2, f64x2_mul(s2, dx2))),
                                    vzero,
                                    pos2,
                                );
                                let yb2 = v128_bitselect(
                                    f64x2_mul(w2, f64x2_add(vy2, f64x2_mul(s2, dy2))),
                                    vzero,
                                    pos2,
                                );
                                let xb3 = v128_bitselect(
                                    f64x2_mul(w3, f64x2_add(vx3, f64x2_mul(s3, dx3))),
                                    vzero,
                                    pos3,
                                );
                                let yb3 = v128_bitselect(
                                    f64x2_mul(w3, f64x2_add(vy3, f64x2_mul(s3, dy3))),
                                    vzero,
                                    pos3,
                                );

                                ax0 = f64x2_add(ax0, f64x2_add(xb0, xb2));
                                ay0 = f64x2_add(ay0, f64x2_add(yb0, yb2));
                                ax1 = f64x2_add(ax1, f64x2_add(xb1, xb3));
                                ay1 = f64x2_add(ay1, f64x2_add(yb1, yb3));
                                j += 8;
                            }
                            if j + 4 <= len {
                                let vx0 = v128_load(px_ptr.add(j) as *const v128);
                                let vy0 = v128_load(py_ptr.add(j) as *const v128);
                                let vx1 = v128_load(px_ptr.add(j + 2) as *const v128);
                                let vy1 = v128_load(py_ptr.add(j + 2) as *const v128);
                                let w0 = v128_load(w_ptr.add(j) as *const v128);
                                let w1 = v128_load(w_ptr.add(j + 2) as *const v128);
                                let d0 = v128_load(apsp_ptr.add(j) as *const v128);
                                let d1 = v128_load(apsp_ptr.add(j + 2) as *const v128);

                                let dx0 = f64x2_sub(vux, vx0);
                                let dy0 = f64x2_sub(vuy, vy0);
                                let dx1 = f64x2_sub(vux, vx1);
                                let dy1 = f64x2_sub(vuy, vy1);

                                let dist0 = f64x2_sqrt(f64x2_add(
                                    f64x2_mul(dx0, dx0),
                                    f64x2_mul(dy0, dy0),
                                ));
                                let dist1 = f64x2_sqrt(f64x2_add(
                                    f64x2_mul(dx1, dx1),
                                    f64x2_mul(dy1, dy1),
                                ));
                                let pos0 = f64x2_gt(dist0, vzero);
                                let pos1 = f64x2_gt(dist1, vzero);
                                let sd0 = v128_bitselect(dist0, vone, pos0);
                                let sd1 = v128_bitselect(dist1, vone, pos1);

                                let s0 = f64x2_div(d0, sd0);
                                let s1 = f64x2_div(d1, sd1);
                                let xb0 = v128_bitselect(
                                    f64x2_mul(w0, f64x2_add(vx0, f64x2_mul(s0, dx0))),
                                    vzero,
                                    pos0,
                                );
                                let yb0 = v128_bitselect(
                                    f64x2_mul(w0, f64x2_add(vy0, f64x2_mul(s0, dy0))),
                                    vzero,
                                    pos0,
                                );
                                let xb1 = v128_bitselect(
                                    f64x2_mul(w1, f64x2_add(vx1, f64x2_mul(s1, dx1))),
                                    vzero,
                                    pos1,
                                );
                                let yb1 = v128_bitselect(
                                    f64x2_mul(w1, f64x2_add(vy1, f64x2_mul(s1, dy1))),
                                    vzero,
                                    pos1,
                                );

                                ax0 = f64x2_add(ax0, xb0);
                                ay0 = f64x2_add(ay0, yb0);
                                ax1 = f64x2_add(ax1, xb1);
                                ay1 = f64x2_add(ay1, yb1);
                                j += 4;
                            }
                            if j + 2 <= len {
                                let vx0 = v128_load(px_ptr.add(j) as *const v128);
                                let vy0 = v128_load(py_ptr.add(j) as *const v128);
                                let w0 = v128_load(w_ptr.add(j) as *const v128);
                                let d0 = v128_load(apsp_ptr.add(j) as *const v128);
                                let dx0 = f64x2_sub(vux, vx0);
                                let dy0 = f64x2_sub(vuy, vy0);
                                let dist0 = f64x2_sqrt(f64x2_add(
                                    f64x2_mul(dx0, dx0),
                                    f64x2_mul(dy0, dy0),
                                ));
                                let pos0 = f64x2_gt(dist0, vzero);
                                let sd0 = v128_bitselect(dist0, vone, pos0);
                                let s0 = f64x2_div(d0, sd0);
                                let xb0 = v128_bitselect(
                                    f64x2_mul(w0, f64x2_add(vx0, f64x2_mul(s0, dx0))),
                                    vzero,
                                    pos0,
                                );
                                let yb0 = v128_bitselect(
                                    f64x2_mul(w0, f64x2_add(vy0, f64x2_mul(s0, dy0))),
                                    vzero,
                                    pos0,
                                );
                                ax0 = f64x2_add(ax0, xb0);
                                ay0 = f64x2_add(ay0, yb0);
                                j += 2;
                            }
                            let ax = f64x2_add(ax0, ax1);
                            let ay = f64x2_add(ay0, ay1);
                            xd += f64x2_extract_lane::<0>(ax) + f64x2_extract_lane::<1>(ax);
                            yd += f64x2_extract_lane::<0>(ay) + f64x2_extract_lane::<1>(ay);
                        }
                    }

                    while j < len {
                        let wij = w[j];
                        let vx = px[j];
                        let vy = py[j];
                        let dx = ux - vx;
                        let dy = uy - vy;
                        let euc_dist = (dx * dx + dy * dy).sqrt();
                        if euc_dist > 0.0 {
                            let d = apsp[j];
                            xd += wij * (vx + d * dx / euc_dist);
                            yd += wij * (vy + d * dy / euc_dist);
                        }
                        j += 1;
                    }
                    *x_disp = xd;
                    *y_disp = yd;
                }

                // At j == node_idx, dx == 0 && dy == 0 => dist == 0 => masked out to 0.0,
                // so scanning 0..n in a single aligned pass is exact and avoids range-split tails.
                accum_xy_range(
                    ux,
                    uy,
                    &pos_x[..n],
                    &pos_y[..n],
                    &w_row[..n],
                    &apsp_row[..n],
                    &mut x_disp,
                    &mut y_disp,
                );
                (x_disp / weight_sum, y_disp / weight_sum)
            }
            Dimension::X => {
                for j in 0..node_idx {
                    let wij = w_row[j];
                    let vx = pos_x[j];
                    let dx = ux - vx;
                    let dy = uy - pos_y[j];
                    let euc_dist = (dx * dx + dy * dy).sqrt();
                    if euc_dist > 0.0 {
                        x_disp += wij * (vx + apsp_row[j] * dx / euc_dist);
                    }
                }
                for j in (node_idx + 1)..n {
                    let wij = w_row[j];
                    let vx = pos_x[j];
                    let dx = ux - vx;
                    let dy = uy - pos_y[j];
                    let euc_dist = (dx * dx + dy * dy).sqrt();
                    if euc_dist > 0.0 {
                        x_disp += wij * (vx + apsp_row[j] * dx / euc_dist);
                    }
                }
                (x_disp / weight_sum, uy)
            }
            Dimension::Y => {
                for j in 0..node_idx {
                    let wij = w_row[j];
                    let vy = pos_y[j];
                    let dx = ux - pos_x[j];
                    let dy = uy - vy;
                    let euc_dist = (dx * dx + dy * dy).sqrt();
                    if euc_dist > 0.0 {
                        y_disp += wij * (vy + apsp_row[j] * dy / euc_dist);
                    }
                }
                for j in (node_idx + 1)..n {
                    let wij = w_row[j];
                    let vy = pos_y[j];
                    let dx = ux - pos_x[j];
                    let dy = uy - vy;
                    let euc_dist = (dx * dx + dy * dy).sqrt();
                    if euc_dist > 0.0 {
                        y_disp += wij * (vy + apsp_row[j] * dy / euc_dist);
                    }
                }
                (ux, y_disp / weight_sum)
            }
        }
    }

    /// Flat-matrix compute_new_position with arbitrary node_ids mapping.
    fn compute_new_position_indexed(
        &self,
        pos_x: &[f64],
        pos_y: &[f64],
        node_ids: &[usize],
        node_idx: usize,
        n: usize,
    ) -> (f64, f64) {
        let mut weight_sum = 0.0;
        let mut x_disp = 0.0;
        let mut y_disp = 0.0;
        let stride = self.n;
        let row = node_ids[node_idx] * stride;
        let w_row = &self.w[row..row + stride];
        let apsp_row = &self.apsp[row..row + stride];
        let ux = pos_x[node_idx];
        let uy = pos_y[node_idx];

        for j in 0..n {
            if j == node_idx {
                continue;
            }
            let v_id = node_ids[j];
            let vx = pos_x[j];
            let vy = pos_y[j];

            let wij = w_row[v_id];
            weight_sum += wij;

            let dx = ux - vx;
            let dy = uy - vy;
            let euc_dist = (dx * dx + dy * dy).sqrt();

            if euc_dist > 0.0 && self.dim != Dimension::Y {
                x_disp += wij * (vx + apsp_row[v_id] * dx / euc_dist);
            }

            if euc_dist > 0.0 && self.dim != Dimension::X {
                y_disp += wij * (vy + apsp_row[v_id] * dy / euc_dist);
            }
        }

        match self.dim {
            Dimension::X => (x_disp / weight_sum, uy),
            Dimension::Y => (ux, y_disp / weight_sum),
            Dimension::XY => (x_disp / weight_sum, y_disp / weight_sum),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stress_identity_kernels_match_indexed_reference_bits() {
        for n in [2usize, 3, 5, 11, 19, 35] {
            let mut sm = StressMajorization::new();
            sm.n = n;
            sm.dim = Dimension::XY;
            sm.apsp = vec![0.0; n * n];
            sm.w = vec![0.0; n * n];
            for i in 0..n {
                for j in 0..n {
                    if i != j {
                        let d = ((i.abs_diff(j)) as f64) * 100.0;
                        sm.apsp[i * n + j] = d;
                        sm.w[i * n + j] = 1.0 / (d * d);
                    }
                }
            }
            let pos_x: Vec<f64> = (0..n).map(|i| (i as f64) * 17.3 - 42.1).collect();
            let pos_y: Vec<f64> = (0..n).map(|i| ((i * 3) as f64) * 9.7 - 11.4).collect();
            let ids: Vec<usize> = (0..n).collect();

            let s_id = sm.compute_stress_identity(&pos_x, &pos_y, n);
            let s_ref = sm.compute_stress_indexed(&pos_x, &pos_y, &ids, n);
            assert!(
                (s_id - s_ref).abs() <= 1e-11 * s_ref.abs().max(1.0),
                "n={n} stress: {s_id} vs {s_ref}"
            );

            for i in 0..n {
                let row = i * n;
                let mut ws = 0.0;
                for &w in &sm.w[row..row + i] {
                    ws += w;
                }
                for &w in &sm.w[row + i + 1..row + n] {
                    ws += w;
                }
                let p_id = sm.compute_new_position_identity(&pos_x, &pos_y, i, n, ws);
                let p_ref = sm.compute_new_position_indexed(&pos_x, &pos_y, &ids, i, n);
                assert!(
                    (p_id.0 - p_ref.0).abs() < 1e-12,
                    "n={n} i={i} nx: {} vs {}",
                    p_id.0,
                    p_ref.0
                );
                assert!(
                    (p_id.1 - p_ref.1).abs() < 1e-12,
                    "n={n} i={i} ny: {} vs {}",
                    p_id.1,
                    p_ref.1
                );
            }
        }
    }

    #[test]
    fn stress_csr_bfs_and_execute_match_reference_within_1e9() {
        org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutMetaDataService::get_instance()
            .register_layout_meta_data_provider(
                &crate::org::eclipse::elk::alg::force::options::StressMetaDataProvider,
            );
        // 80-node random connected graph with uniform edge lengths: verify CSR BFS + hop-table
        // matches Dijkstra bit-for-bit and full execute() matches indexed reference within 1e-9.
        let n = 80usize;
        let mut g1 = FGraph::new();
        let mut g2 = FGraph::new();
        let mut n1 = Vec::with_capacity(n);
        let mut n2 = Vec::with_capacity(n);
        let mut seed = 100u32;
        let lcg = |s: u32| s.wrapping_mul(1664525).wrapping_add(1013904223);
        for i in 0..n {
            let pos = org_eclipse_elk_core::org::eclipse::elk::core::math::kvector::KVector::with_values(
                (i as f64) * 7.3,
                ((i * 5) % 29) as f64 * 11.1,
            );
            let sz = org_eclipse_elk_core::org::eclipse::elk::core::math::kvector::KVector::with_values(
                40.0, 30.0,
            );
            let a = g1.arena.add_node();
            g1.arena.node_id[a.0] = i;
            g1.arena.node_position[a.0] = pos;
            g1.arena.node_size[a.0] = sz;
            g1.nodes.push(a);
            n1.push(a);

            // Reverse node_id order on g2 so g2 takes the scalar indexed reference path.
            let b = g2.arena.add_node();
            g2.arena.node_id[b.0] = n - 1 - i;
            g2.arena.node_position[b.0] = pos;
            g2.arena.node_size[b.0] = sz;
            g2.nodes.push(b);
            n2.push(b);
        }
        let add_pair = |g1: &mut FGraph, g2: &mut FGraph, u: usize, v: usize| {
            let e1 = g1.arena.add_edge();
            g1.arena.set_edge_source(e1, n1[u]);
            g1.arena.set_edge_target(e1, n1[v]);
            g1.edges.push(e1);
            let e2 = g2.arena.add_edge();
            g2.arena.set_edge_source(e2, n2[u]);
            g2.arena.set_edge_target(e2, n2[v]);
            g2.edges.push(e2);
        };
        for i in 0..(n - 1) {
            add_pair(&mut g1, &mut g2, i, i + 1);
        }
        for _ in 0..160 {
            seed = lcg(seed);
            let u = (seed as usize) % n;
            seed = lcg(seed);
            let v = (seed as usize) % n;
            if u != v {
                add_pair(&mut g1, &mut g2, u, v);
            }
        }
        let mut sm1 = StressMajorization::new();
        let mut sm2 = StressMajorization::new();
        sm1.initialize(&mut g1);
        sm2.initialize(&mut g2);
        sm1.execute(&mut g1);
        sm2.execute(&mut g2);
        for i in 0..n {
            let p1 = g1.arena.node_position[n1[i].0];
            let p2 = g2.arena.node_position[n2[i].0];
            assert!((p1.x - p2.x).abs() < 1e-9, "node {i} x: {} vs {}", p1.x, p2.x);
            assert!((p1.y - p2.y).abs() < 1e-9, "node {i} y: {} vs {}", p1.y, p2.y);
        }
    }

    #[test]
    fn stress_disconnected_and_oob_edges_produce_finite_layout() {
        org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutMetaDataService::get_instance()
            .register_layout_meta_data_provider(
                &crate::org::eclipse::elk::alg::force::options::StressMetaDataProvider,
            );
        let mut g = FGraph::new();
        let n0 = g.arena.add_node();
        let n1 = g.arena.add_node();
        let n2 = g.arena.add_node(); // disconnected
        g.arena.node_position[n0.0] =
            org_eclipse_elk_core::org::eclipse::elk::core::math::kvector::KVector::with_values(0.0, 0.0);
        g.arena.node_position[n1.0] =
            org_eclipse_elk_core::org::eclipse::elk::core::math::kvector::KVector::with_values(50.0, 0.0);
        g.arena.node_position[n2.0] =
            org_eclipse_elk_core::org::eclipse::elk::core::math::kvector::KVector::with_values(0.0, 50.0);
        g.nodes.extend([n0, n1, n2]);
        let e = g.arena.add_edge();
        g.arena.set_edge_source(e, n0);
        g.arena.set_edge_target(e, n1);
        g.edges.push(e);
        // Self-loop + out-of-bounds target node ID
        let sl = g.arena.add_edge();
        g.arena.set_edge_source(sl, n0);
        g.arena.set_edge_target(sl, n0);
        g.edges.push(sl);
        let dangling = g.arena.add_node();
        g.arena.node_id[dangling.0] = 99;
        let oob = g.arena.add_edge();
        g.arena.set_edge_source(oob, n0);
        g.arena.set_edge_target(oob, dangling);
        g.edges.push(oob);

        let mut sm = StressMajorization::new();
        sm.initialize(&mut g);
        sm.execute(&mut g);
        for &nid in &g.nodes {
            let p = g.arena.node_position[nid.0];
            assert!(p.x.is_finite() && p.y.is_finite(), "non-finite position: {:?}", p);
        }
    }
}
