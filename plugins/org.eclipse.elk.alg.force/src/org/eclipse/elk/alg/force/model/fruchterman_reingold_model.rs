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

impl ForceModel for FruchtermanReingoldModel {
    fn base(&mut self) -> &mut AbstractForceModel {
        &mut self.base
    }

    fn initialize_model(&mut self, graph: &mut FGraph) {
        self.temperature = graph
            .get_property(ForceOptions::TEMPERATURE)
            .unwrap_or(0.001);
        let iterations = graph.get_property(ForceOptions::ITERATIONS).unwrap_or(300);
        if iterations > 0 {
            self.threshold = self.temperature / (iterations as f64);
        } else {
            self.threshold = self.temperature;
        }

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
        self.base.initialize(graph);
        self.initialize_model(graph);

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
        let mut sort_order: Vec<usize> = (0..n).collect();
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

            // Check in O(n log n) whether all particle positions are strictly distinct and finite.
            // When distinct, `avoid_same_position` cannot trigger for any pair in this iteration,
            // enabling the exact symmetric upper-triangle 4-lane SIMD repulsion pass.
            let all_distinct = if n <= 1 {
                true
            } else {
                let all_finite = pos_x.iter().all(|x| x.is_finite())
                    && pos_y.iter().all(|y| y.is_finite());
                if !all_finite {
                    false
                } else {
                    sort_order.sort_unstable_by(|&a, &b| {
                        let xa = if pos_x[a] == 0.0 { 0.0 } else { pos_x[a] };
                        let xb = if pos_x[b] == 0.0 { 0.0 } else { pos_x[b] };
                        xa.total_cmp(&xb).then_with(|| {
                            let ya = if pos_y[a] == 0.0 { 0.0 } else { pos_y[a] };
                            let yb = if pos_y[b] == 0.0 { 0.0 } else { pos_y[b] };
                            ya.total_cmp(&yb)
                        })
                    });
                    sort_order
                        .windows(2)
                        .all(|w| pos_x[w[0]] != pos_x[w[1]] || pos_y[w[0]] != pos_y[w[1]])
                }
            };

            if all_distinct {
                disp_x_arr.fill(0.0);
                disp_y_arr.fill(0.0);

                if uniform_particles {
                    // Exact symmetric upper-triangle pass: computes each pair (vi, ui) once,
                    // vectorizes 4-lane chunks with zero loop-carried FP dependencies, and
                    // preserves exact ascending 0..n IEEE-754 summation order for every particle.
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
                            if run_start < edge_ui {
                                process_repulsion_run_uniform(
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
                                );
                            }
                            let dx = vx - pos_x[edge_ui];
                            let dy = vy - pos_y[edge_ui];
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
                        if run_start < n {
                            process_repulsion_run_uniform(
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
                            );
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
                            if run_start < edge_ui {
                                process_repulsion_run_general(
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
                                );
                            }
                            let dx = vx - pos_x[edge_ui];
                            let dy = vy - pos_y[edge_ui];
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
                        if run_start < n {
                            process_repulsion_run_general(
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
                            );
                        }
                        disp_x_arr[vi] = acc_x;
                        disp_y_arr[vi] = acc_y;
                    }
                }
            } else {
                // Rare fallback when coincident positions exist: exact original order with wiggle.
                let random = self.base.random_mut();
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

                            if ux == vx && uy == vy {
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

/// 4-lane chunked repulsion run for uniform radii & unit priority.
/// Keeping the 4-lane math independent of `acc_x`/`acc_y` allows LLVM to emit packed SIMD
/// `fsqrt` + `fdiv` while preserving exact strictly-ordered IEEE-754 accumulation.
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
) {
    let mut ax = *acc_x;
    let mut ay = *acc_y;
    let len = px.len();
    let chunks = len / 4;
    let mut i = 0;
    for _ in 0..chunks {
        let mut fx_buf = [0.0f64; 4];
        let mut fy_buf = [0.0f64; 4];
        for j in 0..4 {
            let idx = i + j;
            let dx = vx - px[idx];
            let dy = vy - py[idx];
            let length = (dx * dx + dy * dy).sqrt();
            let d = (length - r0) - r0;
            let rep = if d > 0.0 { k_sq / d } else { k_sq_zero };
            let scale = if length > 0.0 { rep * temp / length } else { 0.0 };
            let fx = dx * scale;
            let fy = dy * scale;
            fx_buf[j] = fx;
            fy_buf[j] = fy;
            dx_out[idx] -= fx;
            dy_out[idx] -= fy;
        }
        ax = (((ax + fx_buf[0]) + fx_buf[1]) + fx_buf[2]) + fx_buf[3];
        ay = (((ay + fy_buf[0]) + fy_buf[1]) + fy_buf[2]) + fy_buf[3];
        i += 4;
    }
    while i < len {
        let dx = vx - px[i];
        let dy = vy - py[i];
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
}

/// 4-lane chunked symmetric repulsion run for heterogeneous radii or priorities.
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
) {
    let mut ax = *acc_x;
    let mut ay = *acc_y;
    let len = px.len();
    let chunks = len / 4;
    let mut i = 0;
    for _ in 0..chunks {
        let mut fx_buf = [0.0f64; 4];
        let mut fy_buf = [0.0f64; 4];
        for j in 0..4 {
            let idx = i + j;
            let dx = vx - px[idx];
            let dy = vy - py[idx];
            let length = (dx * dx + dy * dy).sqrt();
            let ru = radii[idx];
            let d_vu = (length - ru) - rv;
            let rep_vu = if d_vu > 0.0 { k_sq / d_vu } else { k_sq_zero };
            let scale_vu = if length > 0.0 {
                (rep_vu * priorities[idx]) * temp / length
            } else {
                0.0
            };
            let d_uv = (length - rv) - ru;
            let rep_uv = if d_uv > 0.0 { k_sq / d_uv } else { k_sq_zero };
            let scale_uv = if length > 0.0 {
                (rep_uv * pv) * temp / length
            } else {
                0.0
            };
            fx_buf[j] = dx * scale_vu;
            fy_buf[j] = dy * scale_vu;
            dx_out[idx] -= dx * scale_uv;
            dy_out[idx] -= dy * scale_uv;
        }
        ax = (((ax + fx_buf[0]) + fx_buf[1]) + fx_buf[2]) + fx_buf[3];
        ay = (((ay + fy_buf[0]) + fy_buf[1]) + fy_buf[2]) + fy_buf[3];
        i += 4;
    }
    while i < len {
        let dx = vx - px[i];
        let dy = vy - py[i];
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
}
