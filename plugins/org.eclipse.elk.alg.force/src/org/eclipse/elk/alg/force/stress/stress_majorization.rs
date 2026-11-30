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

        // Pre-extract edge connectivity into flat adjacency list
        let mut adj: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
        let mut uniform_edge_len =
            self.desired_edge_length > 0.0 && self.desired_edge_length.is_finite();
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
                (Some(sid), Some(tid)) => {
                    if sid < n {
                        adj[sid].push((tid, edge_len));
                    }
                    if tid < n {
                        adj[tid].push((sid, edge_len));
                    }
                }
                _ => continue,
            }
        }

        let nn = n * n;
        self.apsp.clear();
        self.apsp.resize(nn, 0.0);

        // APSP into flat row-major matrix
        let mut visited_stamp = vec![0u32; n];
        if uniform_edge_len {
            // Exact O(V+E) BFS per source: computes sequential `dist[u] + edge_len`
            // so distances are bit-identical to Dijkstra for any finite positive uniform edge_len.
            let mut queue: Vec<usize> = Vec::with_capacity(n);
            let edge_len = self.desired_edge_length;
            for source_id in 0..n {
                let stamp = (source_id as u32) + 1;
                let row = &mut self.apsp[source_id * n..(source_id + 1) * n];
                Self::bfs_uniform_flat(
                    &adj,
                    source_id,
                    edge_len,
                    row,
                    &mut queue,
                    &mut visited_stamp,
                    stamp,
                );
            }
        } else {
            let mut heap: BinaryHeap<State> = BinaryHeap::with_capacity(n);
            for source_id in 0..n {
                let stamp = (source_id as u32) + 1;
                let row = &mut self.apsp[source_id * n..(source_id + 1) * n];
                Self::dijkstra_flat(
                    &adj,
                    source_id,
                    row,
                    &mut heap,
                    &mut visited_stamp,
                    stamp,
                );
            }
        }

        self.w.clear();
        self.w.resize(nn, 0.0);
        for k in 0..nn {
            let dij = self.apsp[k];
            if dij != 0.0 {
                self.w[k] = 1.0 / (dij * dij);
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
                    let (nx, ny) = self.compute_new_position_identity(&pos_x, &pos_y, i, n);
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

    /// Exact BFS for uniform positive edge lengths (reused queue and timestamp array).
    fn bfs_uniform_flat(
        adj: &[Vec<(usize, f64)>],
        source_id: usize,
        edge_len: f64,
        dist: &mut [f64],
        queue: &mut Vec<usize>,
        visited_stamp: &mut [u32],
        stamp: u32,
    ) {
        dist.fill(f64::INFINITY);
        dist[source_id] = 0.0;
        visited_stamp[source_id] = stamp;
        queue.clear();
        queue.push(source_id);

        let mut head = 0usize;
        while head < queue.len() {
            let u = queue[head];
            head += 1;
            let next_dist = dist[u] + edge_len;
            for &(other_id, _) in &adj[u] {
                if visited_stamp[other_id] != stamp {
                    visited_stamp[other_id] = stamp;
                    dist[other_id] = next_dist;
                    queue.push(other_id);
                }
            }
        }
    }

    /// Lock-free Dijkstra with reused heap and timestamp array (no INFINITY pre-push).
    fn dijkstra_flat(
        adj: &[Vec<(usize, f64)>],
        source_id: usize,
        dist: &mut [f64],
        heap: &mut BinaryHeap<State>,
        visited_stamp: &mut [u32],
        stamp: u32,
    ) {
        dist.fill(f64::INFINITY);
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
            for &(other_id, edge_len) in &adj[position] {
                if visited_stamp[other_id] == stamp {
                    continue;
                }
                let next = base + edge_len;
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
                    while j + 4 <= n {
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
                        stress = (((stress + vgetq_lane_f64::<0>(t0)) + vgetq_lane_f64::<1>(t0))
                            + vgetq_lane_f64::<0>(t1))
                            + vgetq_lane_f64::<1>(t1);
                        j += 4;
                    }
                    if j + 2 <= n {
                        let dx0 = vsubq_f64(vpx, vld1q_f64(px_ptr.add(j)));
                        let dy0 = vsubq_f64(vpy, vld1q_f64(py_ptr.add(j)));
                        let dist0 =
                            vsqrtq_f64(vaddq_f64(vmulq_f64(dx0, dx0), vmulq_f64(dy0, dy0)));
                        let disp0 = vsubq_f64(dist0, vld1q_f64(apsp_ptr.add(j)));
                        let t0 = vmulq_f64(vmulq_f64(vld1q_f64(w_ptr.add(j)), disp0), disp0);
                        stress = (stress + vgetq_lane_f64::<0>(t0)) + vgetq_lane_f64::<1>(t0);
                        j += 2;
                    }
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
                    while j + 2 <= n {
                        let dx0 = _mm_sub_pd(vpx, _mm_loadu_pd(px_ptr.add(j)));
                        let dy0 = _mm_sub_pd(vpy, _mm_loadu_pd(py_ptr.add(j)));
                        let dist0 =
                            _mm_sqrt_pd(_mm_add_pd(_mm_mul_pd(dx0, dx0), _mm_mul_pd(dy0, dy0)));
                        let disp0 = _mm_sub_pd(dist0, _mm_loadu_pd(apsp_ptr.add(j)));
                        let t0 = _mm_mul_pd(_mm_mul_pd(_mm_loadu_pd(w_ptr.add(j)), disp0), disp0);
                        let mut ta = [0.0f64; 2];
                        _mm_storeu_pd(ta.as_mut_ptr(), t0);
                        stress = (stress + ta[0]) + ta[1];
                        j += 2;
                    }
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
                    while j + 4 <= n {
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
                        stress = (((stress + f64x2_extract_lane::<0>(t0)) + f64x2_extract_lane::<1>(t0))
                            + f64x2_extract_lane::<0>(t1))
                            + f64x2_extract_lane::<1>(t1);
                        j += 4;
                    }
                    if j + 2 <= n {
                        let dx0 = f64x2_sub(vpx, v128_load(px_ptr.add(j) as *const v128));
                        let dy0 = f64x2_sub(vpy, v128_load(py_ptr.add(j) as *const v128));
                        let dist0 = f64x2_sqrt(f64x2_add(f64x2_mul(dx0, dx0), f64x2_mul(dy0, dy0)));
                        let disp0 = f64x2_sub(dist0, v128_load(apsp_ptr.add(j) as *const v128));
                        let t0 = f64x2_mul(f64x2_mul(v128_load(w_ptr.add(j) as *const v128), disp0), disp0);
                        stress = (stress + f64x2_extract_lane::<0>(t0)) + f64x2_extract_lane::<1>(t0);
                        j += 2;
                    }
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
    ) -> (f64, f64) {
        let row = node_idx * self.n;
        let w_row = &self.w[row..row + n];
        let apsp_row = &self.apsp[row..row + n];
        let ux = pos_x[node_idx];
        let uy = pos_y[node_idx];
        let mut weight_sum = 0.0;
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
                    weight_sum: &mut f64,
                    x_disp: &mut f64,
                    y_disp: &mut f64,
                ) {
                    let mut ws = *weight_sum;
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
                            let px_ptr = px.as_ptr();
                            let py_ptr = py.as_ptr();
                            let w_ptr = w.as_ptr();
                            let apsp_ptr = apsp.as_ptr();

                            while j + 4 <= len {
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

                                let xb0 = vbslq_f64(
                                    pos0,
                                    vmulq_f64(
                                        w0,
                                        vaddq_f64(vx0, vdivq_f64(vmulq_f64(d0, dx0), sd0)),
                                    ),
                                    vzero,
                                );
                                let yb0 = vbslq_f64(
                                    pos0,
                                    vmulq_f64(
                                        w0,
                                        vaddq_f64(vy0, vdivq_f64(vmulq_f64(d0, dy0), sd0)),
                                    ),
                                    vzero,
                                );
                                let xb1 = vbslq_f64(
                                    pos1,
                                    vmulq_f64(
                                        w1,
                                        vaddq_f64(vx1, vdivq_f64(vmulq_f64(d1, dx1), sd1)),
                                    ),
                                    vzero,
                                );
                                let yb1 = vbslq_f64(
                                    pos1,
                                    vmulq_f64(
                                        w1,
                                        vaddq_f64(vy1, vdivq_f64(vmulq_f64(d1, dy1), sd1)),
                                    ),
                                    vzero,
                                );

                                ws = (((ws + vgetq_lane_f64::<0>(w0)) + vgetq_lane_f64::<1>(w0))
                                    + vgetq_lane_f64::<0>(w1))
                                    + vgetq_lane_f64::<1>(w1);
                                xd = (((xd + vgetq_lane_f64::<0>(xb0))
                                    + vgetq_lane_f64::<1>(xb0))
                                    + vgetq_lane_f64::<0>(xb1))
                                    + vgetq_lane_f64::<1>(xb1);
                                yd = (((yd + vgetq_lane_f64::<0>(yb0))
                                    + vgetq_lane_f64::<1>(yb0))
                                    + vgetq_lane_f64::<0>(yb1))
                                    + vgetq_lane_f64::<1>(yb1);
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
                                let xb0 = vbslq_f64(
                                    pos0,
                                    vmulq_f64(
                                        w0,
                                        vaddq_f64(vx0, vdivq_f64(vmulq_f64(d0, dx0), sd0)),
                                    ),
                                    vzero,
                                );
                                let yb0 = vbslq_f64(
                                    pos0,
                                    vmulq_f64(
                                        w0,
                                        vaddq_f64(vy0, vdivq_f64(vmulq_f64(d0, dy0), sd0)),
                                    ),
                                    vzero,
                                );
                                ws = (ws + vgetq_lane_f64::<0>(w0)) + vgetq_lane_f64::<1>(w0);
                                xd = (xd + vgetq_lane_f64::<0>(xb0)) + vgetq_lane_f64::<1>(xb0);
                                yd = (yd + vgetq_lane_f64::<0>(yb0)) + vgetq_lane_f64::<1>(yb0);
                                j += 2;
                            }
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
                            let px_ptr = px.as_ptr();
                            let py_ptr = py.as_ptr();
                            let w_ptr = w.as_ptr();
                            let apsp_ptr = apsp.as_ptr();
                            while j + 2 <= len {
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
                                let xb0 = _mm_and_pd(
                                    pos0,
                                    _mm_mul_pd(
                                        w0,
                                        _mm_add_pd(vx0, _mm_div_pd(_mm_mul_pd(d0, dx0), sd0)),
                                    ),
                                );
                                let yb0 = _mm_and_pd(
                                    pos0,
                                    _mm_mul_pd(
                                        w0,
                                        _mm_add_pd(vy0, _mm_div_pd(_mm_mul_pd(d0, dy0), sd0)),
                                    ),
                                );
                                let mut wa = [0.0f64; 2];
                                let mut xa = [0.0f64; 2];
                                let mut ya = [0.0f64; 2];
                                _mm_storeu_pd(wa.as_mut_ptr(), w0);
                                _mm_storeu_pd(xa.as_mut_ptr(), xb0);
                                _mm_storeu_pd(ya.as_mut_ptr(), yb0);
                                ws = (ws + wa[0]) + wa[1];
                                xd = (xd + xa[0]) + xa[1];
                                yd = (yd + ya[0]) + ya[1];
                                j += 2;
                            }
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
                            let px_ptr = px.as_ptr();
                            let py_ptr = py.as_ptr();
                            let w_ptr = w.as_ptr();
                            let apsp_ptr = apsp.as_ptr();

                            while j + 4 <= len {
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

                                let xb0 = v128_bitselect(
                                    f64x2_mul(
                                        w0,
                                        f64x2_add(vx0, f64x2_div(f64x2_mul(d0, dx0), sd0)),
                                    ),
                                    vzero,
                                    pos0,
                                );
                                let yb0 = v128_bitselect(
                                    f64x2_mul(
                                        w0,
                                        f64x2_add(vy0, f64x2_div(f64x2_mul(d0, dy0), sd0)),
                                    ),
                                    vzero,
                                    pos0,
                                );
                                let xb1 = v128_bitselect(
                                    f64x2_mul(
                                        w1,
                                        f64x2_add(vx1, f64x2_div(f64x2_mul(d1, dx1), sd1)),
                                    ),
                                    vzero,
                                    pos1,
                                );
                                let yb1 = v128_bitselect(
                                    f64x2_mul(
                                        w1,
                                        f64x2_add(vy1, f64x2_div(f64x2_mul(d1, dy1), sd1)),
                                    ),
                                    vzero,
                                    pos1,
                                );

                                ws = (((ws + f64x2_extract_lane::<0>(w0))
                                    + f64x2_extract_lane::<1>(w0))
                                    + f64x2_extract_lane::<0>(w1))
                                    + f64x2_extract_lane::<1>(w1);
                                xd = (((xd + f64x2_extract_lane::<0>(xb0))
                                    + f64x2_extract_lane::<1>(xb0))
                                    + f64x2_extract_lane::<0>(xb1))
                                    + f64x2_extract_lane::<1>(xb1);
                                yd = (((yd + f64x2_extract_lane::<0>(yb0))
                                    + f64x2_extract_lane::<1>(yb0))
                                    + f64x2_extract_lane::<0>(yb1))
                                    + f64x2_extract_lane::<1>(yb1);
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
                                let xb0 = v128_bitselect(
                                    f64x2_mul(
                                        w0,
                                        f64x2_add(vx0, f64x2_div(f64x2_mul(d0, dx0), sd0)),
                                    ),
                                    vzero,
                                    pos0,
                                );
                                let yb0 = v128_bitselect(
                                    f64x2_mul(
                                        w0,
                                        f64x2_add(vy0, f64x2_div(f64x2_mul(d0, dy0), sd0)),
                                    ),
                                    vzero,
                                    pos0,
                                );
                                ws = (ws + f64x2_extract_lane::<0>(w0))
                                    + f64x2_extract_lane::<1>(w0);
                                xd = (xd + f64x2_extract_lane::<0>(xb0))
                                    + f64x2_extract_lane::<1>(xb0);
                                yd = (yd + f64x2_extract_lane::<0>(yb0))
                                    + f64x2_extract_lane::<1>(yb0);
                                j += 2;
                            }
                        }
                    }

                    while j < len {
                        let wij = w[j];
                        ws += wij;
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
                    *weight_sum = ws;
                    *x_disp = xd;
                    *y_disp = yd;
                }

                if node_idx > 0 {
                    accum_xy_range(
                        ux,
                        uy,
                        &pos_x[..node_idx],
                        &pos_y[..node_idx],
                        &w_row[..node_idx],
                        &apsp_row[..node_idx],
                        &mut weight_sum,
                        &mut x_disp,
                        &mut y_disp,
                    );
                }
                if node_idx + 1 < n {
                    accum_xy_range(
                        ux,
                        uy,
                        &pos_x[node_idx + 1..n],
                        &pos_y[node_idx + 1..n],
                        &w_row[node_idx + 1..n],
                        &apsp_row[node_idx + 1..n],
                        &mut weight_sum,
                        &mut x_disp,
                        &mut y_disp,
                    );
                }
                (x_disp / weight_sum, y_disp / weight_sum)
            }
            Dimension::X => {
                for j in 0..node_idx {
                    let wij = w_row[j];
                    weight_sum += wij;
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
                    weight_sum += wij;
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
                    weight_sum += wij;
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
                    weight_sum += wij;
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
