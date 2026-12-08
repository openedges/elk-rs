use org_eclipse_elk_core::org::eclipse::elk::core::math::kvector::KVector;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;

use crate::org::eclipse::elk::alg::force::graph::{FGraph, FParticleId};
use crate::org::eclipse::elk::alg::force::model::abstract_force_model::{
    AbstractForceModel, ForceModel,
};
use crate::org::eclipse::elk::alg::force::options::ForceOptions;

const SPACING_FACTOR: f64 = 0.01;
const ZERO_FACTOR: f64 = 100.0;

#[derive(Debug, Default)]
pub struct FruchtermanReingoldModel {
    base: AbstractForceModel,
    temperature: f64,
    threshold: f64,
    k: f64,
}

impl FruchtermanReingoldModel {
    pub fn new() -> Self {
        FruchtermanReingoldModel::default()
    }

    #[inline(always)]
    fn repulsive(d: f64, k: f64) -> f64 {
        if d > 0.0 {
            k * k / d
        } else {
            k * k * ZERO_FACTOR
        }
    }

    #[inline(always)]
    pub fn attractive(d: f64, k: f64) -> f64 {
        d * d / k
    }
}

/// The error for a negative number of iterations, for which ELK Java does not finish.
const NEGATIVE_ITERATIONS_MESSAGE: &str =
    "org.eclipse.elk.core.UnsupportedConfigurationException: The Fruchterman-Reingold model \
     does not finish with a negative number of iterations: the temperature rises in every \
     iteration. ELK Java does not finish for the same graph.";

impl ForceModel for FruchtermanReingoldModel {
    fn base(&mut self) -> &mut AbstractForceModel {
        &mut self.base
    }

    fn initialize_model(&mut self, graph: &mut FGraph) {
        self.temperature = graph
            .get_property(ForceOptions::TEMPERATURE)
            .unwrap_or(0.001);
        let iterations = graph.get_property(ForceOptions::ITERATIONS).unwrap_or(300);
        // Java divides by the `int` without a check: 0 gives an infinite threshold and ends the
        // layout after one iteration, a negative number raises the temperature in every
        // iteration, so that Java does not finish.
        if iterations < 0 && self.temperature > 0.0 {
            panic!("{NEGATIVE_ITERATIONS_MESSAGE}");
        }
        self.threshold = self.temperature / f64::from(iterations);

        let n = graph.nodes.len() as f64;
        let mut total_width = 0.0;
        let mut total_height = 0.0;
        for &nid in &graph.nodes {
            total_width += graph.arena.node_size[nid.0].x;
            total_height += graph.arena.node_size[nid.0].y;
        }
        let area = total_width * total_height;
        let spacing = graph
            .get_property(ForceOptions::SPACING_NODE_NODE)
            .unwrap_or(80.0);
        let c = spacing * SPACING_FACTOR;
        if n > 0.0 {
            self.k = (area / (2.0 * n)).sqrt() * c;
        } else {
            self.k = 0.0;
        }
    }

    fn more_iterations(&mut self, _count: i32) -> bool {
        self.temperature > 0.0
    }

    fn calc_displacement(
        &mut self,
        graph: &FGraph,
        forcer: FParticleId,
        forcee: FParticleId,
    ) -> Option<KVector> {
        // Note: avoid_same_position needs &mut graph, handled in layout() below
        let forcee_pos = *graph.arena.particle_position(forcee);
        let forcer_pos = *graph.arena.particle_position(forcer);
        let mut displacement = KVector::from_vector(&forcee_pos);
        displacement.sub(&forcer_pos);
        let length = displacement.length();
        if length == 0.0 {
            return None;
        }
        let forcer_radius = graph.arena.particle_radius(forcer);
        let forcee_radius = graph.arena.particle_radius(forcee);
        let d = (length - forcer_radius - forcee_radius).max(0.0);

        let priority = graph
            .arena
            .particle_properties(forcer)
            .get_property(ForceOptions::PRIORITY)
            .unwrap_or(1);
        let mut force = Self::repulsive(d, self.k) * (priority as f64);

        let connection = graph.get_connection(forcer, forcee);
        if connection > 0 {
            force -= Self::attractive(d, self.k) * (connection as f64);
        }

        displacement.scale(force * self.temperature / length);
        Some(displacement)
    }

    fn iteration_done(&mut self) {
        self.temperature -= self.threshold;
    }

    /// SoA-optimized layout using arena directly -- zero locks, row-major cache-friendly inner loop.
    fn layout(&mut self, graph: &mut FGraph, monitor: &mut dyn IElkProgressMonitor) {
        monitor.begin("Component Layout", 1.0);
        let identity_node_ids = graph
            .nodes
            .iter()
            .enumerate()
            .all(|(i, &nid)| graph.arena.node_id[nid.0] == i);
        self.base.initialize_without_adjacency(graph);
        self.initialize_model(graph);

        let fast_csr = identity_node_ids && graph.bendpoints.is_empty();
        let mut adjacency_ready = !fast_csr;
        if !fast_csr {
            graph.calc_adjacency();
        }

        // Pre-extract particle data into flat SoA arrays
        let particles = graph.particle_ids();
        let n = particles.len();
        let mut pos_x: Vec<f64> = Vec::with_capacity(n);
        let mut pos_y: Vec<f64> = Vec::with_capacity(n);
        let mut radii: Vec<f64> = Vec::with_capacity(n);
        let mut priorities_f64: Vec<f64> = Vec::with_capacity(n);
        let mut is_bend: Vec<bool> = Vec::with_capacity(n);

        for &p in &particles {
            let pos = *graph.arena.particle_position(p);
            pos_x.push(pos.x);
            pos_y.push(pos.y);
            radii.push(graph.arena.particle_radius(p));
            priorities_f64.push(
                graph
                    .arena
                    .particle_properties(p)
                    .get_property(ForceOptions::PRIORITY)
                    .unwrap_or(1) as f64,
            );
            is_bend.push(matches!(p, FParticleId::Bend(_)));
        }

        // Sparse upper-triangle adjacency (ui > vi with connection > 0).
        // `get_connection(u, v)` is symmetric, so storing only ui > vi replaces the O(n^2) dense
        // matrix with a tiny CSR and enables branch-free SIMD repulsion runs between edges.
        let mut adj_offsets: Vec<usize> = Vec::with_capacity(n + 1);
        let mut adj_targets: Vec<usize> = Vec::new();
        let mut adj_weights: Vec<f64> = Vec::new();
        if fast_csr {
            let num_nodes = graph.nodes.len();
            let mut raw_edges: Vec<(usize, usize, i32)> = Vec::with_capacity(graph.edges.len());
            for &eid in &graph.edges {
                let source_id =
                    graph.arena.edge_source[eid.0].map(|nid| graph.arena.node_id[nid.0]);
                let target_id =
                    graph.arena.edge_target[eid.0].map(|nid| graph.arena.node_id[nid.0]);
                if let (Some(sid), Some(tid)) = (source_id, target_id) {
                    if sid < num_nodes && tid < num_nodes && sid != tid {
                        let priority = graph.arena.edge_properties[eid.0]
                            .get_property(ForceOptions::PRIORITY)
                            .unwrap_or(1);
                        let (u, v) = if sid < tid { (sid, tid) } else { (tid, sid) };
                        raw_edges.push((u, v, priority));
                    }
                }
            }
            raw_edges.sort_unstable_by_key(|&(u, v, _)| (u, v));
            adj_offsets.push(0);
            let mut cur_vi = 0usize;
            let mut idx = 0usize;
            while idx < raw_edges.len() {
                let (u, v, mut total_p) = raw_edges[idx];
                idx += 1;
                while idx < raw_edges.len() && raw_edges[idx].0 == u && raw_edges[idx].1 == v {
                    total_p += raw_edges[idx].2;
                    idx += 1;
                }
                if total_p > 0 {
                    while cur_vi < u {
                        adj_offsets.push(adj_targets.len());
                        cur_vi += 1;
                    }
                    adj_targets.push(v);
                    adj_weights.push(total_p as f64);
                }
            }
            while cur_vi < n {
                adj_offsets.push(adj_targets.len());
                cur_vi += 1;
            }
        } else {
            adj_offsets.push(0);
            for vi in 0..n {
                let pv = particles[vi];
                for (ui, &pu) in particles.iter().enumerate().skip(vi + 1) {
                    let c = graph.get_connection(pu, pv);
                    if c > 0 {
                        adj_targets.push(ui);
                        adj_weights.push(c as f64);
                    }
                }
                adj_offsets.push(adj_targets.len());
            }
        }

        let r0 = radii.first().copied().unwrap_or(0.0);
        let all_equal_radii = radii.iter().all(|&r| r.to_bits() == r0.to_bits());
        let all_unit_priority = priorities_f64.iter().all(|&p| p == 1.0);
        let uniform_particles = all_equal_radii && all_unit_priority;

        // Only sync positions with arena per iteration when labels or bendpoints exist.
        let needs_iteration_sync = !graph.bendpoints.is_empty()
            || graph
                .edges
                .iter()
                .any(|&eid| !graph.arena.edge_labels[eid.0].is_empty());

        let disp_bound = self.base.disp_bound();
        let mut disp_x_arr = vec![0.0f64; n];
        let mut disp_y_arr = vec![0.0f64; n];
        let k = self.k;
        let k_sq = k * k;
        let k_sq_zero = k_sq * ZERO_FACTOR;
        let mut iterations = 0;

        while self.more_iterations(iterations) && !monitor.is_canceled() {
            if needs_iteration_sync {
                for (i, &p) in particles.iter().enumerate() {
                    let pos = graph.arena.particle_position_mut(p);
                    pos.x = pos_x[i];
                    pos.y = pos_y[i];
                }
                self.base.iteration_done(graph);
                for (i, &p) in particles.iter().enumerate() {
                    let pos = *graph.arena.particle_position(p);
                    pos_x[i] = pos.x;
                    pos_y[i] = pos.y;
                }
            }
            self.iteration_done();

            let temp = self.temperature;

            // Optimistically run the exact symmetric upper-triangle SIMD pass whenever all
            // coordinates are finite. Any coincident pair (dx == 0 && dy == 0) is detected inline
            // via vector masks without an O(n log n) pre-sort; if detected (extremely rare after
            // iteration 0), abort and run the exact fallback path which overwrites disp_x/y_arr.
            let all_finite =
                pos_x.iter().all(|x| x.is_finite()) && pos_y.iter().all(|y| y.is_finite());

            let mut fast_ok = false;
            if all_finite {
                disp_x_arr.fill(0.0);
                disp_y_arr.fill(0.0);
                let mut any_coincident = false;

                if uniform_particles {
                    // Exact symmetric upper-triangle pass: computes each pair (vi, ui) once using
                    // explicit NEON/SSE2/WASM simd128 (no FMA) with packed [ax, ay] vector
                    // accumulation and exact ascending 0..n IEEE-754 summation order.
                    for vi in 0..n {
                        let vx = pos_x[vi];
                        let vy = pos_y[vi];
                        let mut acc_x = disp_x_arr[vi];
                        let mut acc_y = disp_y_arr[vi];
                        let mut run_start = vi + 1;
                        let e_start = adj_offsets[vi];
                        let e_end = adj_offsets[vi + 1];

                        for e_idx in e_start..e_end {
                            let edge_ui = adj_targets[e_idx];
                            if run_start < edge_ui
                                && process_repulsion_run_uniform(
                                    vx,
                                    vy,
                                    r0,
                                    k_sq,
                                    k_sq_zero,
                                    temp,
                                    &pos_x[run_start..edge_ui],
                                    &pos_y[run_start..edge_ui],
                                    &mut disp_x_arr[run_start..edge_ui],
                                    &mut disp_y_arr[run_start..edge_ui],
                                    &mut acc_x,
                                    &mut acc_y,
                                )
                            {
                                any_coincident = true;
                                break;
                            }
                            let dx = vx - pos_x[edge_ui];
                            let dy = vy - pos_y[edge_ui];
                            if dx == 0.0 && dy == 0.0 {
                                any_coincident = true;
                                break;
                            }
                            let length = (dx * dx + dy * dy).sqrt();
                            if length > 0.0 {
                                let d = ((length - r0) - r0).max(0.0);
                                let rep = if d > 0.0 { k_sq / d } else { k_sq_zero };
                                let force = rep - (d * d / k) * adj_weights[e_idx];
                                let scale = force * temp / length;
                                let fx = dx * scale;
                                let fy = dy * scale;
                                acc_x += fx;
                                acc_y += fy;
                                disp_x_arr[edge_ui] -= fx;
                                disp_y_arr[edge_ui] -= fy;
                            }
                            run_start = edge_ui + 1;
                        }
                        if any_coincident {
                            break;
                        }
                        if run_start < n
                            && process_repulsion_run_uniform(
                                vx,
                                vy,
                                r0,
                                k_sq,
                                k_sq_zero,
                                temp,
                                &pos_x[run_start..n],
                                &pos_y[run_start..n],
                                &mut disp_x_arr[run_start..n],
                                &mut disp_y_arr[run_start..n],
                                &mut acc_x,
                                &mut acc_y,
                            )
                        {
                            any_coincident = true;
                            break;
                        }
                        disp_x_arr[vi] = acc_x;
                        disp_y_arr[vi] = acc_y;
                    }
                } else {
                    for vi in 0..n {
                        let vx = pos_x[vi];
                        let vy = pos_y[vi];
                        let rv = radii[vi];
                        let pv = priorities_f64[vi];
                        let mut acc_x = disp_x_arr[vi];
                        let mut acc_y = disp_y_arr[vi];
                        let mut run_start = vi + 1;
                        let e_start = adj_offsets[vi];
                        let e_end = adj_offsets[vi + 1];

                        for e_idx in e_start..e_end {
                            let edge_ui = adj_targets[e_idx];
                            if run_start < edge_ui
                                && process_repulsion_run_general(
                                    vx,
                                    vy,
                                    rv,
                                    pv,
                                    k_sq,
                                    k_sq_zero,
                                    temp,
                                    &pos_x[run_start..edge_ui],
                                    &pos_y[run_start..edge_ui],
                                    &radii[run_start..edge_ui],
                                    &priorities_f64[run_start..edge_ui],
                                    &mut disp_x_arr[run_start..edge_ui],
                                    &mut disp_y_arr[run_start..edge_ui],
                                    &mut acc_x,
                                    &mut acc_y,
                                )
                            {
                                any_coincident = true;
                                break;
                            }
                            let dx = vx - pos_x[edge_ui];
                            let dy = vy - pos_y[edge_ui];
                            if dx == 0.0 && dy == 0.0 {
                                any_coincident = true;
                                break;
                            }
                            let length = (dx * dx + dy * dy).sqrt();
                            if length > 0.0 {
                                let ru = radii[edge_ui];
                                let w = adj_weights[e_idx];
                                let d_vu = ((length - ru) - rv).max(0.0);
                                let rep_vu = if d_vu > 0.0 { k_sq / d_vu } else { k_sq_zero };
                                let force_vu = rep_vu * priorities_f64[edge_ui] - (d_vu * d_vu / k) * w;
                                let scale_vu = force_vu * temp / length;
                                acc_x += dx * scale_vu;
                                acc_y += dy * scale_vu;

                                let d_uv = ((length - rv) - ru).max(0.0);
                                let rep_uv = if d_uv > 0.0 { k_sq / d_uv } else { k_sq_zero };
                                let force_uv = rep_uv * pv - (d_uv * d_uv / k) * w;
                                let scale_uv = force_uv * temp / length;
                                disp_x_arr[edge_ui] -= dx * scale_uv;
                                disp_y_arr[edge_ui] -= dy * scale_uv;
                            }
                            run_start = edge_ui + 1;
                        }
                        if any_coincident {
                            break;
                        }
                        if run_start < n
                            && process_repulsion_run_general(
                                vx,
                                vy,
                                rv,
                                pv,
                                k_sq,
                                k_sq_zero,
                                temp,
                                &pos_x[run_start..n],
                                &pos_y[run_start..n],
                                &radii[run_start..n],
                                &priorities_f64[run_start..n],
                                &mut disp_x_arr[run_start..n],
                                &mut disp_y_arr[run_start..n],
                                &mut acc_x,
                                &mut acc_y,
                            )
                        {
                            any_coincident = true;
                            break;
                        }
                        disp_x_arr[vi] = acc_x;
                        disp_y_arr[vi] = acc_y;
                    }
                }
                fast_ok = !any_coincident;
            }

            if !fast_ok {
                // Rare fallback when coincident positions exist: exact original order with wiggle.
                if !adjacency_ready {
                    graph.calc_adjacency();
                    adjacency_ready = true;
                }
                let random = self.base.random_mut();
                let has_bendpoints = !graph.bendpoints.is_empty();
                for vi in 0..n {
                    let mut vx = pos_x[vi];
                    let mut vy = pos_y[vi];
                    let rv = radii[vi];
                    let pv_id = particles[vi];
                    let mut acc_x = 0.0f64;
                    let mut acc_y = 0.0f64;

                    for range in [0..vi, (vi + 1)..n] {
                        for ui in range {
                            let mut ux = pos_x[ui];
                            let mut uy = pos_y[ui];

                            if (ux - vx) == 0.0 && (uy - vy) == 0.0 {
                                if is_bend[ui] || is_bend[vi] {
                                    *graph.arena.particle_position_mut(particles[ui]) =
                                        KVector::with_values(ux, uy);
                                    *graph.arena.particle_position_mut(pv_id) =
                                        KVector::with_values(vx, vy);
                                    AbstractForceModel::avoid_same_position(
                                        random,
                                        graph,
                                        particles[ui],
                                        pv_id,
                                    );
                                    let pu = *graph.arena.particle_position(particles[ui]);
                                    let pv = *graph.arena.particle_position(pv_id);
                                    ux = pu.x;
                                    uy = pu.y;
                                    vx = pv.x;
                                    vy = pv.y;
                                    pos_x[ui] = ux;
                                    pos_y[ui] = uy;
                                    pos_x[vi] = vx;
                                    pos_y[vi] = vy;
                                } else {
                                    let mut pu = KVector::with_values(ux, uy);
                                    let mut pv = KVector::with_values(vx, vy);
                                    loop {
                                        pu.wiggle(random, 1.0);
                                        pv.wiggle(random, 1.0);
                                        if pu.x != pv.x || pu.y != pv.y {
                                            break;
                                        }
                                    }
                                    ux = pu.x;
                                    uy = pu.y;
                                    vx = pv.x;
                                    vy = pv.y;
                                    pos_x[ui] = ux;
                                    pos_y[ui] = uy;
                                    pos_x[vi] = vx;
                                    pos_y[vi] = vy;
                                    if has_bendpoints {
                                        *graph.arena.particle_position_mut(particles[ui]) = pu;
                                        *graph.arena.particle_position_mut(pv_id) = pv;
                                    }
                                }
                            }

                            let dx = vx - ux;
                            let dy = vy - uy;
                            let length = (dx * dx + dy * dy).sqrt();
                            if length == 0.0 {
                                continue;
                            }

                            let d = (length - radii[ui] - rv).max(0.0);
                            let rep = if d > 0.0 { k_sq / d } else { k_sq_zero };
                            let mut force = rep * priorities_f64[ui];

                            let connection = graph.get_connection(particles[ui], pv_id);
                            if connection > 0 {
                                force -= (d * d / k) * (connection as f64);
                            }

                            let scale = force * temp / length;
                            acc_x += dx * scale;
                            acc_y += dy * scale;
                        }
                    }

                    disp_x_arr[vi] = acc_x;
                    disp_y_arr[vi] = acc_y;
                }
            }

            // Apply displacements with bounds
            let neg_bound = -disp_bound;
            for vi in 0..n {
                let mut dx = disp_x_arr[vi];
                let mut dy = disp_y_arr[vi];
                if dx < neg_bound {
                    dx = neg_bound;
                } else if dx > disp_bound {
                    dx = disp_bound;
                }
                if dy < neg_bound {
                    dy = neg_bound;
                } else if dy > disp_bound {
                    dy = disp_bound;
                }
                pos_x[vi] += dx;
                pos_y[vi] += dy;
            }

            iterations += 1;
        }

        // Final write-back of positions
        for (i, &p) in particles.iter().enumerate() {
            let pos = graph.arena.particle_position_mut(p);
            pos.x = pos_x[i];
            pos.y = pos_y[i];
            graph.arena.particle_displacement_mut(p).reset();
        }

        monitor.done();
    }
}

/// Symmetric repulsion run for uniform radii & unit priority.
/// Uses explicit ARM64 NEON (`float64x2_t` x 4 unrolled) / x86_64 SSE2 (`__m128d` x 2) /
/// WASM `simd128` (`f64x2` x 4) with separate multiply+add (no FMA) and packed `[ax, ay]`
/// vector accumulation in strictly ascending `0..len` order for bit-for-bit IEEE-754 parity.
/// Returns `true` if any coincident pair (`dx == 0 && dy == 0`) was encountered.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn process_repulsion_run_uniform(
    vx: f64,
    vy: f64,
    r0: f64,
    k_sq: f64,
    k_sq_zero: f64,
    temp: f64,
    px: &[f64],
    py: &[f64],
    dx_out: &mut [f64],
    dy_out: &mut [f64],
    acc_x: &mut f64,
    acc_y: &mut f64,
) -> bool {
    let len = px.len();
    debug_assert_eq!(py.len(), len);
    debug_assert_eq!(dx_out.len(), len);
    debug_assert_eq!(dy_out.len(), len);

    let mut ax = *acc_x;
    let mut ay = *acc_y;
    let mut i = 0usize;
    let mut coincident = false;

    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    {
        use std::arch::aarch64::*;
        assert!(py.len() >= len && dx_out.len() >= len && dy_out.len() >= len);
        // SAFETY: `target_feature = "neon"` is statically checked; all pointer offsets are
        // strictly bounded by `i + 8 <= len` / `i + 4 <= len` / `i + 2 <= len`.
        unsafe {
            let vvx = vdupq_n_f64(vx);
            let vvy = vdupq_n_f64(vy);
            let vr0 = vdupq_n_f64(r0);
            let vk_sq = vdupq_n_f64(k_sq);
            let vk_sq_zero = vdupq_n_f64(k_sq_zero);
            let vtemp = vdupq_n_f64(temp);
            let vzero = vdupq_n_f64(0.0);
            let vone = vdupq_n_f64(1.0);
            let mut coinc_mask = vdupq_n_u64(0);
            let mut acc = vsetq_lane_f64::<1>(ay, vdupq_n_f64(ax));

            let px_ptr = px.as_ptr();
            let py_ptr = py.as_ptr();
            let dx_ptr = dx_out.as_mut_ptr();
            let dy_ptr = dy_out.as_mut_ptr();

            let end8 = len & !7;
            while i < end8 {
                let dx0 = vsubq_f64(vvx, vld1q_f64(px_ptr.add(i)));
                let dy0 = vsubq_f64(vvy, vld1q_f64(py_ptr.add(i)));
                let dx1 = vsubq_f64(vvx, vld1q_f64(px_ptr.add(i + 2)));
                let dy1 = vsubq_f64(vvy, vld1q_f64(py_ptr.add(i + 2)));
                let dx2 = vsubq_f64(vvx, vld1q_f64(px_ptr.add(i + 4)));
                let dy2 = vsubq_f64(vvy, vld1q_f64(py_ptr.add(i + 4)));
                let dx3 = vsubq_f64(vvx, vld1q_f64(px_ptr.add(i + 6)));
                let dy3 = vsubq_f64(vvy, vld1q_f64(py_ptr.add(i + 6)));

                let z0 = vandq_u64(vceqq_f64(dx0, vzero), vceqq_f64(dy0, vzero));
                let z1 = vandq_u64(vceqq_f64(dx1, vzero), vceqq_f64(dy1, vzero));
                let z2 = vandq_u64(vceqq_f64(dx2, vzero), vceqq_f64(dy2, vzero));
                let z3 = vandq_u64(vceqq_f64(dx3, vzero), vceqq_f64(dy3, vzero));
                coinc_mask =
                    vorrq_u64(coinc_mask, vorrq_u64(vorrq_u64(z0, z1), vorrq_u64(z2, z3)));

                // Separate mul + add (NO FMA) for bit-identical IEEE-754 rounding.
                let len0 = vsqrtq_f64(vaddq_f64(vmulq_f64(dx0, dx0), vmulq_f64(dy0, dy0)));
                let len1 = vsqrtq_f64(vaddq_f64(vmulq_f64(dx1, dx1), vmulq_f64(dy1, dy1)));
                let len2 = vsqrtq_f64(vaddq_f64(vmulq_f64(dx2, dx2), vmulq_f64(dy2, dy2)));
                let len3 = vsqrtq_f64(vaddq_f64(vmulq_f64(dx3, dx3), vmulq_f64(dy3, dy3)));

                let d0 = vsubq_f64(vsubq_f64(len0, vr0), vr0);
                let d1 = vsubq_f64(vsubq_f64(len1, vr0), vr0);
                let d2 = vsubq_f64(vsubq_f64(len2, vr0), vr0);
                let d3 = vsubq_f64(vsubq_f64(len3, vr0), vr0);

                let dp0 = vcgtq_f64(d0, vzero);
                let dp1 = vcgtq_f64(d1, vzero);
                let dp2 = vcgtq_f64(d2, vzero);
                let dp3 = vcgtq_f64(d3, vzero);

                let rep0 = vbslq_f64(dp0, vdivq_f64(vk_sq, vbslq_f64(dp0, d0, vone)), vk_sq_zero);
                let rep1 = vbslq_f64(dp1, vdivq_f64(vk_sq, vbslq_f64(dp1, d1, vone)), vk_sq_zero);
                let rep2 = vbslq_f64(dp2, vdivq_f64(vk_sq, vbslq_f64(dp2, d2, vone)), vk_sq_zero);
                let rep3 = vbslq_f64(dp3, vdivq_f64(vk_sq, vbslq_f64(dp3, d3, vone)), vk_sq_zero);

                let lp0 = vcgtq_f64(len0, vzero);
                let lp1 = vcgtq_f64(len1, vzero);
                let lp2 = vcgtq_f64(len2, vzero);
                let lp3 = vcgtq_f64(len3, vzero);

                let sc0 = vbslq_f64(
                    lp0,
                    vdivq_f64(vmulq_f64(rep0, vtemp), vbslq_f64(lp0, len0, vone)),
                    vzero,
                );
                let sc1 = vbslq_f64(
                    lp1,
                    vdivq_f64(vmulq_f64(rep1, vtemp), vbslq_f64(lp1, len1, vone)),
                    vzero,
                );
                let sc2 = vbslq_f64(
                    lp2,
                    vdivq_f64(vmulq_f64(rep2, vtemp), vbslq_f64(lp2, len2, vone)),
                    vzero,
                );
                let sc3 = vbslq_f64(
                    lp3,
                    vdivq_f64(vmulq_f64(rep3, vtemp), vbslq_f64(lp3, len3, vone)),
                    vzero,
                );

                let fx0 = vmulq_f64(dx0, sc0);
                let fy0 = vmulq_f64(dy0, sc0);
                let fx1 = vmulq_f64(dx1, sc1);
                let fy1 = vmulq_f64(dy1, sc1);
                let fx2 = vmulq_f64(dx2, sc2);
                let fy2 = vmulq_f64(dy2, sc2);
                let fx3 = vmulq_f64(dx3, sc3);
                let fy3 = vmulq_f64(dy3, sc3);

                vst1q_f64(dx_ptr.add(i), vsubq_f64(vld1q_f64(dx_ptr.add(i)), fx0));
                vst1q_f64(dy_ptr.add(i), vsubq_f64(vld1q_f64(dy_ptr.add(i)), fy0));
                vst1q_f64(dx_ptr.add(i + 2), vsubq_f64(vld1q_f64(dx_ptr.add(i + 2)), fx1));
                vst1q_f64(dy_ptr.add(i + 2), vsubq_f64(vld1q_f64(dy_ptr.add(i + 2)), fy1));
                vst1q_f64(dx_ptr.add(i + 4), vsubq_f64(vld1q_f64(dx_ptr.add(i + 4)), fx2));
                vst1q_f64(dy_ptr.add(i + 4), vsubq_f64(vld1q_f64(dy_ptr.add(i + 4)), fy2));
                vst1q_f64(dx_ptr.add(i + 6), vsubq_f64(vld1q_f64(dx_ptr.add(i + 6)), fx3));
                vst1q_f64(dy_ptr.add(i + 6), vsubq_f64(vld1q_f64(dy_ptr.add(i + 6)), fy3));

                acc = vaddq_f64(vaddq_f64(acc, vzip1q_f64(fx0, fy0)), vzip2q_f64(fx0, fy0));
                acc = vaddq_f64(vaddq_f64(acc, vzip1q_f64(fx1, fy1)), vzip2q_f64(fx1, fy1));
                acc = vaddq_f64(vaddq_f64(acc, vzip1q_f64(fx2, fy2)), vzip2q_f64(fx2, fy2));
                acc = vaddq_f64(vaddq_f64(acc, vzip1q_f64(fx3, fy3)), vzip2q_f64(fx3, fy3));
                i += 8;
            }
            if i + 4 <= len {
                let dx0 = vsubq_f64(vvx, vld1q_f64(px_ptr.add(i)));
                let dy0 = vsubq_f64(vvy, vld1q_f64(py_ptr.add(i)));
                let dx1 = vsubq_f64(vvx, vld1q_f64(px_ptr.add(i + 2)));
                let dy1 = vsubq_f64(vvy, vld1q_f64(py_ptr.add(i + 2)));

                let z0 = vandq_u64(vceqq_f64(dx0, vzero), vceqq_f64(dy0, vzero));
                let z1 = vandq_u64(vceqq_f64(dx1, vzero), vceqq_f64(dy1, vzero));
                coinc_mask = vorrq_u64(coinc_mask, vorrq_u64(z0, z1));

                let len0 = vsqrtq_f64(vaddq_f64(vmulq_f64(dx0, dx0), vmulq_f64(dy0, dy0)));
                let len1 = vsqrtq_f64(vaddq_f64(vmulq_f64(dx1, dx1), vmulq_f64(dy1, dy1)));

                let d0 = vsubq_f64(vsubq_f64(len0, vr0), vr0);
                let d1 = vsubq_f64(vsubq_f64(len1, vr0), vr0);
                let dp0 = vcgtq_f64(d0, vzero);
                let dp1 = vcgtq_f64(d1, vzero);
                let rep0 = vbslq_f64(dp0, vdivq_f64(vk_sq, vbslq_f64(dp0, d0, vone)), vk_sq_zero);
                let rep1 = vbslq_f64(dp1, vdivq_f64(vk_sq, vbslq_f64(dp1, d1, vone)), vk_sq_zero);

                let lp0 = vcgtq_f64(len0, vzero);
                let lp1 = vcgtq_f64(len1, vzero);
                let sc0 = vbslq_f64(
                    lp0,
                    vdivq_f64(vmulq_f64(rep0, vtemp), vbslq_f64(lp0, len0, vone)),
                    vzero,
                );
                let sc1 = vbslq_f64(
                    lp1,
                    vdivq_f64(vmulq_f64(rep1, vtemp), vbslq_f64(lp1, len1, vone)),
                    vzero,
                );

                let fx0 = vmulq_f64(dx0, sc0);
                let fy0 = vmulq_f64(dy0, sc0);
                let fx1 = vmulq_f64(dx1, sc1);
                let fy1 = vmulq_f64(dy1, sc1);

                vst1q_f64(dx_ptr.add(i), vsubq_f64(vld1q_f64(dx_ptr.add(i)), fx0));
                vst1q_f64(dy_ptr.add(i), vsubq_f64(vld1q_f64(dy_ptr.add(i)), fy0));
                vst1q_f64(dx_ptr.add(i + 2), vsubq_f64(vld1q_f64(dx_ptr.add(i + 2)), fx1));
                vst1q_f64(dy_ptr.add(i + 2), vsubq_f64(vld1q_f64(dy_ptr.add(i + 2)), fy1));

                acc = vaddq_f64(vaddq_f64(acc, vzip1q_f64(fx0, fy0)), vzip2q_f64(fx0, fy0));
                acc = vaddq_f64(vaddq_f64(acc, vzip1q_f64(fx1, fy1)), vzip2q_f64(fx1, fy1));
                i += 4;
            }
            if i + 2 <= len {
                let dx0 = vsubq_f64(vvx, vld1q_f64(px_ptr.add(i)));
                let dy0 = vsubq_f64(vvy, vld1q_f64(py_ptr.add(i)));
                coinc_mask = vorrq_u64(
                    coinc_mask,
                    vandq_u64(vceqq_f64(dx0, vzero), vceqq_f64(dy0, vzero)),
                );
                let len0 = vsqrtq_f64(vaddq_f64(vmulq_f64(dx0, dx0), vmulq_f64(dy0, dy0)));
                let d0 = vsubq_f64(vsubq_f64(len0, vr0), vr0);
                let dp0 = vcgtq_f64(d0, vzero);
                let rep0 = vbslq_f64(dp0, vdivq_f64(vk_sq, vbslq_f64(dp0, d0, vone)), vk_sq_zero);
                let lp0 = vcgtq_f64(len0, vzero);
                let sc0 = vbslq_f64(
                    lp0,
                    vdivq_f64(vmulq_f64(rep0, vtemp), vbslq_f64(lp0, len0, vone)),
                    vzero,
                );
                let fx0 = vmulq_f64(dx0, sc0);
                let fy0 = vmulq_f64(dy0, sc0);
                vst1q_f64(dx_ptr.add(i), vsubq_f64(vld1q_f64(dx_ptr.add(i)), fx0));
                vst1q_f64(dy_ptr.add(i), vsubq_f64(vld1q_f64(dy_ptr.add(i)), fy0));
                acc = vaddq_f64(vaddq_f64(acc, vzip1q_f64(fx0, fy0)), vzip2q_f64(fx0, fy0));
                i += 2;
            }
            ax = vgetq_lane_f64::<0>(acc);
            ay = vgetq_lane_f64::<1>(acc);
            if (vgetq_lane_u64::<0>(coinc_mask) | vgetq_lane_u64::<1>(coinc_mask)) != 0 {
                coincident = true;
            }
        }
    }

    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    {
        use std::arch::x86_64::*;
        assert!(py.len() >= len && dx_out.len() >= len && dy_out.len() >= len);
        // SAFETY: `target_feature = "sse2"` is statically checked; pointer offsets < `len`.
        unsafe {
            let vvx = _mm_set1_pd(vx);
            let vvy = _mm_set1_pd(vy);
            let vr0 = _mm_set1_pd(r0);
            let vk_sq = _mm_set1_pd(k_sq);
            let vk_sq_zero = _mm_set1_pd(k_sq_zero);
            let vtemp = _mm_set1_pd(temp);
            let vzero = _mm_setzero_pd();
            let vone = _mm_set1_pd(1.0);
            let mut coinc_mask = vzero;
            let mut acc = _mm_set_pd(ay, ax);

            let px_ptr = px.as_ptr();
            let py_ptr = py.as_ptr();
            let dx_ptr = dx_out.as_mut_ptr();
            let dy_ptr = dy_out.as_mut_ptr();

            let end4 = len & !3;
            while i < end4 {
                let dx0 = _mm_sub_pd(vvx, _mm_loadu_pd(px_ptr.add(i)));
                let dy0 = _mm_sub_pd(vvy, _mm_loadu_pd(py_ptr.add(i)));
                let dx1 = _mm_sub_pd(vvx, _mm_loadu_pd(px_ptr.add(i + 2)));
                let dy1 = _mm_sub_pd(vvy, _mm_loadu_pd(py_ptr.add(i + 2)));
                let z0 = _mm_and_pd(_mm_cmpeq_pd(dx0, vzero), _mm_cmpeq_pd(dy0, vzero));
                let z1 = _mm_and_pd(_mm_cmpeq_pd(dx1, vzero), _mm_cmpeq_pd(dy1, vzero));
                coinc_mask = _mm_or_pd(coinc_mask, _mm_or_pd(z0, z1));

                let len0 = _mm_sqrt_pd(_mm_add_pd(_mm_mul_pd(dx0, dx0), _mm_mul_pd(dy0, dy0)));
                let len1 = _mm_sqrt_pd(_mm_add_pd(_mm_mul_pd(dx1, dx1), _mm_mul_pd(dy1, dy1)));
                let d0 = _mm_sub_pd(_mm_sub_pd(len0, vr0), vr0);
                let d1 = _mm_sub_pd(_mm_sub_pd(len1, vr0), vr0);
                let dp0 = _mm_cmpgt_pd(d0, vzero);
                let dp1 = _mm_cmpgt_pd(d1, vzero);
                let sd0 = _mm_or_pd(_mm_and_pd(dp0, d0), _mm_andnot_pd(dp0, vone));
                let sd1 = _mm_or_pd(_mm_and_pd(dp1, d1), _mm_andnot_pd(dp1, vone));
                let rep0 = _mm_or_pd(
                    _mm_and_pd(dp0, _mm_div_pd(vk_sq, sd0)),
                    _mm_andnot_pd(dp0, vk_sq_zero),
                );
                let rep1 = _mm_or_pd(
                    _mm_and_pd(dp1, _mm_div_pd(vk_sq, sd1)),
                    _mm_andnot_pd(dp1, vk_sq_zero),
                );
                let lp0 = _mm_cmpgt_pd(len0, vzero);
                let lp1 = _mm_cmpgt_pd(len1, vzero);
                let sl0 = _mm_or_pd(_mm_and_pd(lp0, len0), _mm_andnot_pd(lp0, vone));
                let sl1 = _mm_or_pd(_mm_and_pd(lp1, len1), _mm_andnot_pd(lp1, vone));
                let sc0 = _mm_and_pd(lp0, _mm_div_pd(_mm_mul_pd(rep0, vtemp), sl0));
                let sc1 = _mm_and_pd(lp1, _mm_div_pd(_mm_mul_pd(rep1, vtemp), sl1));
                let fx0 = _mm_mul_pd(dx0, sc0);
                let fy0 = _mm_mul_pd(dy0, sc0);
                let fx1 = _mm_mul_pd(dx1, sc1);
                let fy1 = _mm_mul_pd(dy1, sc1);

                _mm_storeu_pd(dx_ptr.add(i), _mm_sub_pd(_mm_loadu_pd(dx_ptr.add(i)), fx0));
                _mm_storeu_pd(dy_ptr.add(i), _mm_sub_pd(_mm_loadu_pd(dy_ptr.add(i)), fy0));
                _mm_storeu_pd(
                    dx_ptr.add(i + 2),
                    _mm_sub_pd(_mm_loadu_pd(dx_ptr.add(i + 2)), fx1),
                );
                _mm_storeu_pd(
                    dy_ptr.add(i + 2),
                    _mm_sub_pd(_mm_loadu_pd(dy_ptr.add(i + 2)), fy1),
                );
                acc = _mm_add_pd(
                    _mm_add_pd(acc, _mm_unpacklo_pd(fx0, fy0)),
                    _mm_unpackhi_pd(fx0, fy0),
                );
                acc = _mm_add_pd(
                    _mm_add_pd(acc, _mm_unpacklo_pd(fx1, fy1)),
                    _mm_unpackhi_pd(fx1, fy1),
                );
                i += 4;
            }
            if i + 2 <= len {
                let dx0 = _mm_sub_pd(vvx, _mm_loadu_pd(px_ptr.add(i)));
                let dy0 = _mm_sub_pd(vvy, _mm_loadu_pd(py_ptr.add(i)));
                let z0 = _mm_and_pd(_mm_cmpeq_pd(dx0, vzero), _mm_cmpeq_pd(dy0, vzero));
                coinc_mask = _mm_or_pd(coinc_mask, z0);

                let len0 = _mm_sqrt_pd(_mm_add_pd(_mm_mul_pd(dx0, dx0), _mm_mul_pd(dy0, dy0)));
                let d0 = _mm_sub_pd(_mm_sub_pd(len0, vr0), vr0);
                let dp0 = _mm_cmpgt_pd(d0, vzero);
                let sd0 = _mm_or_pd(_mm_and_pd(dp0, d0), _mm_andnot_pd(dp0, vone));
                let rep0 = _mm_or_pd(
                    _mm_and_pd(dp0, _mm_div_pd(vk_sq, sd0)),
                    _mm_andnot_pd(dp0, vk_sq_zero),
                );
                let lp0 = _mm_cmpgt_pd(len0, vzero);
                let sl0 = _mm_or_pd(_mm_and_pd(lp0, len0), _mm_andnot_pd(lp0, vone));
                let sc0 = _mm_and_pd(lp0, _mm_div_pd(_mm_mul_pd(rep0, vtemp), sl0));
                let fx0 = _mm_mul_pd(dx0, sc0);
                let fy0 = _mm_mul_pd(dy0, sc0);

                _mm_storeu_pd(dx_ptr.add(i), _mm_sub_pd(_mm_loadu_pd(dx_ptr.add(i)), fx0));
                _mm_storeu_pd(dy_ptr.add(i), _mm_sub_pd(_mm_loadu_pd(dy_ptr.add(i)), fy0));
                acc = _mm_add_pd(
                    _mm_add_pd(acc, _mm_unpacklo_pd(fx0, fy0)),
                    _mm_unpackhi_pd(fx0, fy0),
                );
                i += 2;
            }
            ax = _mm_cvtsd_f64(acc);
            ay = _mm_cvtsd_f64(_mm_unpackhi_pd(acc, acc));
            if _mm_movemask_pd(coinc_mask) != 0 {
                coincident = true;
            }
        }
    }

    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        use std::arch::wasm32::*;
        assert!(py.len() >= len && dx_out.len() >= len && dy_out.len() >= len);
        // SAFETY: `target_feature = "simd128"` is statically checked; offsets < `len`.
        unsafe {
            let vvx = f64x2_splat(vx);
            let vvy = f64x2_splat(vy);
            let vr0 = f64x2_splat(r0);
            let vk_sq = f64x2_splat(k_sq);
            let vk_sq_zero = f64x2_splat(k_sq_zero);
            let vtemp = f64x2_splat(temp);
            let vzero = f64x2_splat(0.0);
            let vone = f64x2_splat(1.0);
            let mut coinc_mask = i64x2_splat(0);
            let mut acc = f64x2(ax, ay);

            let px_ptr = px.as_ptr();
            let py_ptr = py.as_ptr();
            let dx_ptr = dx_out.as_mut_ptr();
            let dy_ptr = dy_out.as_mut_ptr();

            let end8 = len & !7;
            while i < end8 {
                let dx0 = f64x2_sub(vvx, v128_load(px_ptr.add(i) as *const v128));
                let dy0 = f64x2_sub(vvy, v128_load(py_ptr.add(i) as *const v128));
                let dx1 = f64x2_sub(vvx, v128_load(px_ptr.add(i + 2) as *const v128));
                let dy1 = f64x2_sub(vvy, v128_load(py_ptr.add(i + 2) as *const v128));
                let dx2 = f64x2_sub(vvx, v128_load(px_ptr.add(i + 4) as *const v128));
                let dy2 = f64x2_sub(vvy, v128_load(py_ptr.add(i + 4) as *const v128));
                let dx3 = f64x2_sub(vvx, v128_load(px_ptr.add(i + 6) as *const v128));
                let dy3 = f64x2_sub(vvy, v128_load(py_ptr.add(i + 6) as *const v128));

                let z0 = v128_and(f64x2_eq(dx0, vzero), f64x2_eq(dy0, vzero));
                let z1 = v128_and(f64x2_eq(dx1, vzero), f64x2_eq(dy1, vzero));
                let z2 = v128_and(f64x2_eq(dx2, vzero), f64x2_eq(dy2, vzero));
                let z3 = v128_and(f64x2_eq(dx3, vzero), f64x2_eq(dy3, vzero));
                coinc_mask =
                    v128_or(coinc_mask, v128_or(v128_or(z0, z1), v128_or(z2, z3)));

                let len0 = f64x2_sqrt(f64x2_add(f64x2_mul(dx0, dx0), f64x2_mul(dy0, dy0)));
                let len1 = f64x2_sqrt(f64x2_add(f64x2_mul(dx1, dx1), f64x2_mul(dy1, dy1)));
                let len2 = f64x2_sqrt(f64x2_add(f64x2_mul(dx2, dx2), f64x2_mul(dy2, dy2)));
                let len3 = f64x2_sqrt(f64x2_add(f64x2_mul(dx3, dx3), f64x2_mul(dy3, dy3)));

                let d0 = f64x2_sub(f64x2_sub(len0, vr0), vr0);
                let d1 = f64x2_sub(f64x2_sub(len1, vr0), vr0);
                let d2 = f64x2_sub(f64x2_sub(len2, vr0), vr0);
                let d3 = f64x2_sub(f64x2_sub(len3, vr0), vr0);

                let dp0 = f64x2_gt(d0, vzero);
                let dp1 = f64x2_gt(d1, vzero);
                let dp2 = f64x2_gt(d2, vzero);
                let dp3 = f64x2_gt(d3, vzero);

                let rep0 = v128_bitselect(
                    f64x2_div(vk_sq, v128_bitselect(d0, vone, dp0)),
                    vk_sq_zero,
                    dp0,
                );
                let rep1 = v128_bitselect(
                    f64x2_div(vk_sq, v128_bitselect(d1, vone, dp1)),
                    vk_sq_zero,
                    dp1,
                );
                let rep2 = v128_bitselect(
                    f64x2_div(vk_sq, v128_bitselect(d2, vone, dp2)),
                    vk_sq_zero,
                    dp2,
                );
                let rep3 = v128_bitselect(
                    f64x2_div(vk_sq, v128_bitselect(d3, vone, dp3)),
                    vk_sq_zero,
                    dp3,
                );

                let lp0 = f64x2_gt(len0, vzero);
                let lp1 = f64x2_gt(len1, vzero);
                let lp2 = f64x2_gt(len2, vzero);
                let lp3 = f64x2_gt(len3, vzero);

                let sc0 = v128_bitselect(
                    f64x2_div(f64x2_mul(rep0, vtemp), v128_bitselect(len0, vone, lp0)),
                    vzero,
                    lp0,
                );
                let sc1 = v128_bitselect(
                    f64x2_div(f64x2_mul(rep1, vtemp), v128_bitselect(len1, vone, lp1)),
                    vzero,
                    lp1,
                );
                let sc2 = v128_bitselect(
                    f64x2_div(f64x2_mul(rep2, vtemp), v128_bitselect(len2, vone, lp2)),
                    vzero,
                    lp2,
                );
                let sc3 = v128_bitselect(
                    f64x2_div(f64x2_mul(rep3, vtemp), v128_bitselect(len3, vone, lp3)),
                    vzero,
                    lp3,
                );

                let fx0 = f64x2_mul(dx0, sc0);
                let fy0 = f64x2_mul(dy0, sc0);
                let fx1 = f64x2_mul(dx1, sc1);
                let fy1 = f64x2_mul(dy1, sc1);
                let fx2 = f64x2_mul(dx2, sc2);
                let fy2 = f64x2_mul(dy2, sc2);
                let fx3 = f64x2_mul(dx3, sc3);
                let fy3 = f64x2_mul(dy3, sc3);

                v128_store(
                    dx_ptr.add(i) as *mut v128,
                    f64x2_sub(v128_load(dx_ptr.add(i) as *const v128), fx0),
                );
                v128_store(
                    dy_ptr.add(i) as *mut v128,
                    f64x2_sub(v128_load(dy_ptr.add(i) as *const v128), fy0),
                );
                v128_store(
                    dx_ptr.add(i + 2) as *mut v128,
                    f64x2_sub(v128_load(dx_ptr.add(i + 2) as *const v128), fx1),
                );
                v128_store(
                    dy_ptr.add(i + 2) as *mut v128,
                    f64x2_sub(v128_load(dy_ptr.add(i + 2) as *const v128), fy1),
                );
                v128_store(
                    dx_ptr.add(i + 4) as *mut v128,
                    f64x2_sub(v128_load(dx_ptr.add(i + 4) as *const v128), fx2),
                );
                v128_store(
                    dy_ptr.add(i + 4) as *mut v128,
                    f64x2_sub(v128_load(dy_ptr.add(i + 4) as *const v128), fy2),
                );
                v128_store(
                    dx_ptr.add(i + 6) as *mut v128,
                    f64x2_sub(v128_load(dx_ptr.add(i + 6) as *const v128), fx3),
                );
                v128_store(
                    dy_ptr.add(i + 6) as *mut v128,
                    f64x2_sub(v128_load(dy_ptr.add(i + 6) as *const v128), fy3),
                );

                acc = f64x2_add(
                    f64x2_add(acc, i64x2_shuffle::<0, 2>(fx0, fy0)),
                    i64x2_shuffle::<1, 3>(fx0, fy0),
                );
                acc = f64x2_add(
                    f64x2_add(acc, i64x2_shuffle::<0, 2>(fx1, fy1)),
                    i64x2_shuffle::<1, 3>(fx1, fy1),
                );
                acc = f64x2_add(
                    f64x2_add(acc, i64x2_shuffle::<0, 2>(fx2, fy2)),
                    i64x2_shuffle::<1, 3>(fx2, fy2),
                );
                acc = f64x2_add(
                    f64x2_add(acc, i64x2_shuffle::<0, 2>(fx3, fy3)),
                    i64x2_shuffle::<1, 3>(fx3, fy3),
                );
                i += 8;
            }
            if i + 4 <= len {
                let dx0 = f64x2_sub(vvx, v128_load(px_ptr.add(i) as *const v128));
                let dy0 = f64x2_sub(vvy, v128_load(py_ptr.add(i) as *const v128));
                let dx1 = f64x2_sub(vvx, v128_load(px_ptr.add(i + 2) as *const v128));
                let dy1 = f64x2_sub(vvy, v128_load(py_ptr.add(i + 2) as *const v128));
                let z0 = v128_and(f64x2_eq(dx0, vzero), f64x2_eq(dy0, vzero));
                let z1 = v128_and(f64x2_eq(dx1, vzero), f64x2_eq(dy1, vzero));
                coinc_mask = v128_or(coinc_mask, v128_or(z0, z1));

                let len0 = f64x2_sqrt(f64x2_add(f64x2_mul(dx0, dx0), f64x2_mul(dy0, dy0)));
                let len1 = f64x2_sqrt(f64x2_add(f64x2_mul(dx1, dx1), f64x2_mul(dy1, dy1)));
                let d0 = f64x2_sub(f64x2_sub(len0, vr0), vr0);
                let d1 = f64x2_sub(f64x2_sub(len1, vr0), vr0);
                let dp0 = f64x2_gt(d0, vzero);
                let dp1 = f64x2_gt(d1, vzero);
                let rep0 = v128_bitselect(
                    f64x2_div(vk_sq, v128_bitselect(d0, vone, dp0)),
                    vk_sq_zero,
                    dp0,
                );
                let rep1 = v128_bitselect(
                    f64x2_div(vk_sq, v128_bitselect(d1, vone, dp1)),
                    vk_sq_zero,
                    dp1,
                );
                let lp0 = f64x2_gt(len0, vzero);
                let lp1 = f64x2_gt(len1, vzero);
                let sc0 = v128_bitselect(
                    f64x2_div(f64x2_mul(rep0, vtemp), v128_bitselect(len0, vone, lp0)),
                    vzero,
                    lp0,
                );
                let sc1 = v128_bitselect(
                    f64x2_div(f64x2_mul(rep1, vtemp), v128_bitselect(len1, vone, lp1)),
                    vzero,
                    lp1,
                );
                let fx0 = f64x2_mul(dx0, sc0);
                let fy0 = f64x2_mul(dy0, sc0);
                let fx1 = f64x2_mul(dx1, sc1);
                let fy1 = f64x2_mul(dy1, sc1);
                v128_store(
                    dx_ptr.add(i) as *mut v128,
                    f64x2_sub(v128_load(dx_ptr.add(i) as *const v128), fx0),
                );
                v128_store(
                    dy_ptr.add(i) as *mut v128,
                    f64x2_sub(v128_load(dy_ptr.add(i) as *const v128), fy0),
                );
                v128_store(
                    dx_ptr.add(i + 2) as *mut v128,
                    f64x2_sub(v128_load(dx_ptr.add(i + 2) as *const v128), fx1),
                );
                v128_store(
                    dy_ptr.add(i + 2) as *mut v128,
                    f64x2_sub(v128_load(dy_ptr.add(i + 2) as *const v128), fy1),
                );
                acc = f64x2_add(
                    f64x2_add(acc, i64x2_shuffle::<0, 2>(fx0, fy0)),
                    i64x2_shuffle::<1, 3>(fx0, fy0),
                );
                acc = f64x2_add(
                    f64x2_add(acc, i64x2_shuffle::<0, 2>(fx1, fy1)),
                    i64x2_shuffle::<1, 3>(fx1, fy1),
                );
                i += 4;
            }
            if i + 2 <= len {
                let dx0 = f64x2_sub(vvx, v128_load(px_ptr.add(i) as *const v128));
                let dy0 = f64x2_sub(vvy, v128_load(py_ptr.add(i) as *const v128));
                coinc_mask = v128_or(
                    coinc_mask,
                    v128_and(f64x2_eq(dx0, vzero), f64x2_eq(dy0, vzero)),
                );
                let len0 = f64x2_sqrt(f64x2_add(f64x2_mul(dx0, dx0), f64x2_mul(dy0, dy0)));
                let d0 = f64x2_sub(f64x2_sub(len0, vr0), vr0);
                let dp0 = f64x2_gt(d0, vzero);
                let rep0 = v128_bitselect(
                    f64x2_div(vk_sq, v128_bitselect(d0, vone, dp0)),
                    vk_sq_zero,
                    dp0,
                );
                let lp0 = f64x2_gt(len0, vzero);
                let sc0 = v128_bitselect(
                    f64x2_div(f64x2_mul(rep0, vtemp), v128_bitselect(len0, vone, lp0)),
                    vzero,
                    lp0,
                );
                let fx0 = f64x2_mul(dx0, sc0);
                let fy0 = f64x2_mul(dy0, sc0);
                v128_store(
                    dx_ptr.add(i) as *mut v128,
                    f64x2_sub(v128_load(dx_ptr.add(i) as *const v128), fx0),
                );
                v128_store(
                    dy_ptr.add(i) as *mut v128,
                    f64x2_sub(v128_load(dy_ptr.add(i) as *const v128), fy0),
                );
                acc = f64x2_add(
                    f64x2_add(acc, i64x2_shuffle::<0, 2>(fx0, fy0)),
                    i64x2_shuffle::<1, 3>(fx0, fy0),
                );
                i += 2;
            }
            ax = f64x2_extract_lane::<0>(acc);
            ay = f64x2_extract_lane::<1>(acc);
            if v128_any_true(coinc_mask) {
                coincident = true;
            }
        }
    }

    while i < len {
        let dx = vx - px[i];
        let dy = vy - py[i];
        if dx == 0.0 && dy == 0.0 {
            coincident = true;
        }
        let length = (dx * dx + dy * dy).sqrt();
        if length > 0.0 {
            let d = (length - r0) - r0;
            let rep = if d > 0.0 { k_sq / d } else { k_sq_zero };
            let scale = rep * temp / length;
            let fx = dx * scale;
            let fy = dy * scale;
            ax += fx;
            ay += fy;
            dx_out[i] -= fx;
            dy_out[i] -= fy;
        }
        i += 1;
    }
    *acc_x = ax;
    *acc_y = ay;
    coincident
}

/// Symmetric repulsion run for heterogeneous radii or priorities.
/// Returns `true` if any coincident pair (`dx == 0 && dy == 0`) was encountered.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn process_repulsion_run_general(
    vx: f64,
    vy: f64,
    rv: f64,
    pv: f64,
    k_sq: f64,
    k_sq_zero: f64,
    temp: f64,
    px: &[f64],
    py: &[f64],
    radii: &[f64],
    priorities: &[f64],
    dx_out: &mut [f64],
    dy_out: &mut [f64],
    acc_x: &mut f64,
    acc_y: &mut f64,
) -> bool {
    let len = px.len();
    let mut ax = *acc_x;
    let mut ay = *acc_y;
    let mut i = 0usize;
    let mut coincident = false;

    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    {
        use std::arch::aarch64::*;
        assert!(
            py.len() >= len
                && radii.len() >= len
                && priorities.len() >= len
                && dx_out.len() >= len
                && dy_out.len() >= len
        );
        // SAFETY: `target_feature = "neon"` is statically checked; pointer offsets strictly bounded by `len`.
        unsafe {
            let vvx = vdupq_n_f64(vx);
            let vvy = vdupq_n_f64(vy);
            let vrv = vdupq_n_f64(rv);
            let vpv = vdupq_n_f64(pv);
            let vk_sq = vdupq_n_f64(k_sq);
            let vk_sq_zero = vdupq_n_f64(k_sq_zero);
            let vtemp = vdupq_n_f64(temp);
            let vzero = vdupq_n_f64(0.0);
            let vone = vdupq_n_f64(1.0);
            let mut coinc_mask = vdupq_n_u64(0);

            let px_ptr = px.as_ptr();
            let py_ptr = py.as_ptr();
            let r_ptr = radii.as_ptr();
            let p_ptr = priorities.as_ptr();
            let dx_ptr = dx_out.as_mut_ptr();
            let dy_ptr = dy_out.as_mut_ptr();

            let end2 = len & !1;
            while i < end2 {
                let dx0 = vsubq_f64(vvx, vld1q_f64(px_ptr.add(i)));
                let dy0 = vsubq_f64(vvy, vld1q_f64(py_ptr.add(i)));
                coinc_mask = vorrq_u64(
                    coinc_mask,
                    vandq_u64(vceqq_f64(dx0, vzero), vceqq_f64(dy0, vzero)),
                );
                let len0 = vsqrtq_f64(vaddq_f64(vmulq_f64(dx0, dx0), vmulq_f64(dy0, dy0)));
                let lp0 = vcgtq_f64(len0, vzero);
                let safe_l0 = vbslq_f64(lp0, len0, vone);
                let ru = vld1q_f64(r_ptr.add(i));
                let pu = vld1q_f64(p_ptr.add(i));

                let d_vu = vsubq_f64(vsubq_f64(len0, ru), vrv);
                let dp_vu = vcgtq_f64(d_vu, vzero);
                let rep_vu =
                    vbslq_f64(dp_vu, vdivq_f64(vk_sq, vbslq_f64(dp_vu, d_vu, vone)), vk_sq_zero);
                let sc_vu = vbslq_f64(
                    lp0,
                    vdivq_f64(vmulq_f64(vmulq_f64(rep_vu, pu), vtemp), safe_l0),
                    vzero,
                );

                let d_uv = vsubq_f64(vsubq_f64(len0, vrv), ru);
                let dp_uv = vcgtq_f64(d_uv, vzero);
                let rep_uv =
                    vbslq_f64(dp_uv, vdivq_f64(vk_sq, vbslq_f64(dp_uv, d_uv, vone)), vk_sq_zero);
                let sc_uv = vbslq_f64(
                    lp0,
                    vdivq_f64(vmulq_f64(vmulq_f64(rep_uv, vpv), vtemp), safe_l0),
                    vzero,
                );

                let fx_vu = vmulq_f64(dx0, sc_vu);
                let fy_vu = vmulq_f64(dy0, sc_vu);
                let fx_uv = vmulq_f64(dx0, sc_uv);
                let fy_uv = vmulq_f64(dy0, sc_uv);

                vst1q_f64(dx_ptr.add(i), vsubq_f64(vld1q_f64(dx_ptr.add(i)), fx_uv));
                vst1q_f64(dy_ptr.add(i), vsubq_f64(vld1q_f64(dy_ptr.add(i)), fy_uv));
                ax = (ax + vgetq_lane_f64::<0>(fx_vu)) + vgetq_lane_f64::<1>(fx_vu);
                ay = (ay + vgetq_lane_f64::<0>(fy_vu)) + vgetq_lane_f64::<1>(fy_vu);
                i += 2;
            }
            if (vgetq_lane_u64::<0>(coinc_mask) | vgetq_lane_u64::<1>(coinc_mask)) != 0 {
                coincident = true;
            }
        }
    }

    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        use std::arch::wasm32::*;
        assert!(
            py.len() >= len
                && radii.len() >= len
                && priorities.len() >= len
                && dx_out.len() >= len
                && dy_out.len() >= len
        );
        // SAFETY: `target_feature = "simd128"` is statically checked; pointer offsets < `len`.
        unsafe {
            let vvx = f64x2_splat(vx);
            let vvy = f64x2_splat(vy);
            let vrv = f64x2_splat(rv);
            let vpv = f64x2_splat(pv);
            let vk_sq = f64x2_splat(k_sq);
            let vk_sq_zero = f64x2_splat(k_sq_zero);
            let vtemp = f64x2_splat(temp);
            let vzero = f64x2_splat(0.0);
            let vone = f64x2_splat(1.0);
            let mut coinc_mask = i64x2_splat(0);

            let px_ptr = px.as_ptr();
            let py_ptr = py.as_ptr();
            let r_ptr = radii.as_ptr();
            let p_ptr = priorities.as_ptr();
            let dx_ptr = dx_out.as_mut_ptr();
            let dy_ptr = dy_out.as_mut_ptr();

            let end2 = len & !1;
            while i < end2 {
                let dx0 = f64x2_sub(vvx, v128_load(px_ptr.add(i) as *const v128));
                let dy0 = f64x2_sub(vvy, v128_load(py_ptr.add(i) as *const v128));
                coinc_mask =
                    v128_or(coinc_mask, v128_and(f64x2_eq(dx0, vzero), f64x2_eq(dy0, vzero)));
                let len0 = f64x2_sqrt(f64x2_add(f64x2_mul(dx0, dx0), f64x2_mul(dy0, dy0)));
                let lp0 = f64x2_gt(len0, vzero);
                let safe_l0 = v128_bitselect(len0, vone, lp0);
                let ru = v128_load(r_ptr.add(i) as *const v128);
                let pu = v128_load(p_ptr.add(i) as *const v128);

                let d_vu = f64x2_sub(f64x2_sub(len0, ru), vrv);
                let dp_vu = f64x2_gt(d_vu, vzero);
                let rep_vu =
                    v128_bitselect(f64x2_div(vk_sq, v128_bitselect(d_vu, vone, dp_vu)), vk_sq_zero, dp_vu);
                let sc_vu = v128_bitselect(
                    f64x2_div(f64x2_mul(f64x2_mul(rep_vu, pu), vtemp), safe_l0),
                    vzero,
                    lp0,
                );

                let d_uv = f64x2_sub(f64x2_sub(len0, vrv), ru);
                let dp_uv = f64x2_gt(d_uv, vzero);
                let rep_uv =
                    v128_bitselect(f64x2_div(vk_sq, v128_bitselect(d_uv, vone, dp_uv)), vk_sq_zero, dp_uv);
                let sc_uv = v128_bitselect(
                    f64x2_div(f64x2_mul(f64x2_mul(rep_uv, vpv), vtemp), safe_l0),
                    vzero,
                    lp0,
                );

                let fx_vu = f64x2_mul(dx0, sc_vu);
                let fy_vu = f64x2_mul(dy0, sc_vu);
                let fx_uv = f64x2_mul(dx0, sc_uv);
                let fy_uv = f64x2_mul(dy0, sc_uv);

                v128_store(dx_ptr.add(i) as *mut v128, f64x2_sub(v128_load(dx_ptr.add(i) as *const v128), fx_uv));
                v128_store(dy_ptr.add(i) as *mut v128, f64x2_sub(v128_load(dy_ptr.add(i) as *const v128), fy_uv));
                ax = (ax + f64x2_extract_lane::<0>(fx_vu)) + f64x2_extract_lane::<1>(fx_vu);
                ay = (ay + f64x2_extract_lane::<0>(fy_vu)) + f64x2_extract_lane::<1>(fy_vu);
                i += 2;
            }
            if v128_any_true(coinc_mask) {
                coincident = true;
            }
        }
    }

    while i < len {
        let dx = vx - px[i];
        let dy = vy - py[i];
        if dx == 0.0 && dy == 0.0 {
            coincident = true;
        }
        let length = (dx * dx + dy * dy).sqrt();
        if length > 0.0 {
            let ru = radii[i];
            let d_vu = (length - ru) - rv;
            let rep_vu = if d_vu > 0.0 { k_sq / d_vu } else { k_sq_zero };
            let scale_vu = (rep_vu * priorities[i]) * temp / length;
            ax += dx * scale_vu;
            ay += dy * scale_vu;

            let d_uv = (length - rv) - ru;
            let rep_uv = if d_uv > 0.0 { k_sq / d_uv } else { k_sq_zero };
            let scale_uv = (rep_uv * pv) * temp / length;
            dx_out[i] -= dx * scale_uv;
            dy_out[i] -= dy * scale_uv;
        }
        i += 1;
    }
    *acc_x = ax;
    *acc_y = ay;
    coincident
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_repulsion_simd_matches_scalar_bits() {
        for len in [0usize, 1, 2, 3, 4, 5, 7, 8, 9, 13, 32, 33] {
            let vx = 12.5;
            let vy = -7.5;
            let r0 = 15.0;
            let k_sq = 1234.5;
            let k_sq_zero = k_sq * ZERO_FACTOR;
            let temp = 0.00087;

            let mut px = Vec::with_capacity(len);
            let mut py = Vec::with_capacity(len);
            for i in 0..len {
                px.push((i as f64) * 11.3 - 55.7);
                py.push(((i * 7) as f64) * 5.9 - 33.1);
            }

            let mut dx_ref = vec![0.25; len];
            let mut dy_ref = vec![-0.75; len];
            let mut ax_ref = 0.1;
            let mut ay_ref = -0.5;
            for i in 0..len {
                let dx = vx - px[i];
                let dy = vy - py[i];
                let length = (dx * dx + dy * dy).sqrt();
                if length > 0.0 {
                    let d = (length - r0) - r0;
                    let rep = if d > 0.0 { k_sq / d } else { k_sq_zero };
                    let scale = rep * temp / length;
                    let fx = dx * scale;
                    let fy = dy * scale;
                    ax_ref += fx;
                    ay_ref += fy;
                    dx_ref[i] -= fx;
                    dy_ref[i] -= fy;
                }
            }

            let mut dx_opt = vec![0.25; len];
            let mut dy_opt = vec![-0.75; len];
            let mut ax_opt = 0.1;
            let mut ay_opt = -0.5;
            let coinc = process_repulsion_run_uniform(
                vx,
                vy,
                r0,
                k_sq,
                k_sq_zero,
                temp,
                &px,
                &py,
                &mut dx_opt,
                &mut dy_opt,
                &mut ax_opt,
                &mut ay_opt,
            );
            assert!(!coinc);
            assert_eq!(ax_opt.to_bits(), ax_ref.to_bits(), "len={len} ax");
            assert_eq!(ay_opt.to_bits(), ay_ref.to_bits(), "len={len} ay");
            for i in 0..len {
                assert_eq!(dx_opt[i].to_bits(), dx_ref[i].to_bits(), "len={len} i={i} dx");
                assert_eq!(dy_opt[i].to_bits(), dy_ref[i].to_bits(), "len={len} i={i} dy");
            }
        }
    }
}
