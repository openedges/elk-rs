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

        // Row-major by forcee `vi`: connections[vi * n + ui] = get_connection(forcer=ui, forcee=vi)
        // Gives contiguous sequential access in the inner `for ui` loop.
        let mut connections = vec![0i32; n * n];
        for vi in 0..n {
            let row = vi * n;
            let pv = particles[vi];
            for ui in 0..n {
                if ui == vi {
                    continue;
                }
                connections[row + ui] = graph.get_connection(particles[ui], pv);
            }
        }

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
            let random = self.base.random_mut();

            // O(n^2) force computation -- contiguous row-major inner loop, register accumulators
            for vi in 0..n {
                let mut vx = pos_x[vi];
                let mut vy = pos_y[vi];
                let rv = radii[vi];
                let conn_row = &connections[vi * n..(vi + 1) * n];
                let mut acc_x = 0.0f64;
                let mut acc_y = 0.0f64;

                // Split 0..vi and (vi+1)..n to remove the `ui == vi` branch while preserving exact order
                for range in [0..vi, (vi + 1)..n] {
                    for ui in range {
                        let mut ux = pos_x[ui];
                        let mut uy = pos_y[ui];

                        // Cold path: avoid identical positions
                        if ux == vx && uy == vy {
                            if is_bend[ui] || is_bend[vi] {
                                *graph.arena.particle_position_mut(particles[ui]) =
                                    KVector::with_values(ux, uy);
                                *graph.arena.particle_position_mut(particles[vi]) =
                                    KVector::with_values(vx, vy);
                                AbstractForceModel::avoid_same_position(
                                    random,
                                    graph,
                                    particles[ui],
                                    particles[vi],
                                );
                                let pu = *graph.arena.particle_position(particles[ui]);
                                let pv = *graph.arena.particle_position(particles[vi]);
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

                        let connection = conn_row[ui];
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
