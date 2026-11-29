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
    /// Processes 4-lane chunks with strictly ordered scalar accumulation so LLVM can vectorize
    /// `fsqrt` + `fmul` with exact bit-for-bit IEEE-754 parity.
    fn compute_stress_identity(&self, pos_x: &[f64], pos_y: &[f64], n: usize) -> f64 {
        let mut stress = 0.0;
        let stride = self.n;
        for i in 0..n {
            let row = i * stride;
            let apsp_row = &self.apsp[row..row + n];
            let w_row = &self.w[row..row + n];
            let px_i = pos_x[i];
            let py_i = pos_y[i];
            let mut j = i + 1;
            let end4 = i + 1 + ((n - (i + 1)) / 4) * 4;
            while j < end4 {
                let mut terms = [0.0f64; 4];
                for (lane, term) in terms.iter_mut().enumerate() {
                    let k = j + lane;
                    let dx = px_i - pos_x[k];
                    let dy = py_i - pos_y[k];
                    let euc_dist = (dx * dx + dy * dy).sqrt();
                    let euc_displacement = euc_dist - apsp_row[k];
                    *term = w_row[k] * euc_displacement * euc_displacement;
                }
                stress = (((stress + terms[0]) + terms[1]) + terms[2]) + terms[3];
                j += 4;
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
                    let end4 = (len / 4) * 4;
                    let mut j = 0;
                    while j < end4 {
                        let mut wb = [0.0f64; 4];
                        let mut xb = [0.0f64; 4];
                        let mut yb = [0.0f64; 4];
                        for lane in 0..4 {
                            let k = j + lane;
                            let wij = w[k];
                            wb[lane] = wij;
                            let vx = px[k];
                            let vy = py[k];
                            let dx = ux - vx;
                            let dy = uy - vy;
                            let euc_dist = (dx * dx + dy * dy).sqrt();
                            let d = apsp[k];
                            if euc_dist > 0.0 {
                                xb[lane] = wij * (vx + d * dx / euc_dist);
                                yb[lane] = wij * (vy + d * dy / euc_dist);
                            }
                        }
                        ws = (((ws + wb[0]) + wb[1]) + wb[2]) + wb[3];
                        xd = (((xd + xb[0]) + xb[1]) + xb[2]) + xb[3];
                        yd = (((yd + yb[0]) + yb[1]) + yb[2]) + yb[3];
                        j += 4;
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
