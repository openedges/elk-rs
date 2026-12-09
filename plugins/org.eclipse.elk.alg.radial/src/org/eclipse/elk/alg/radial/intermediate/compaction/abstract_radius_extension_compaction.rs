use std::rc::Rc;

use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef;

/// The error for a layer that never overlaps while it is contracted, for which ELK Java does not
/// finish, when the options are the cause: a compaction step size of 0 or less, or a negative node
/// spacing.
pub const ENDLESS_CONTRACTION_MESSAGE: &str =
    "org.eclipse.elk.core.UnsupportedConfigurationException: \
     The radial compaction does not finish: the nodes of a radius never overlap another node \
     while they are contracted. This happens for a compaction step size of 0 or less, or for a \
     negative node spacing. ELK Java does not finish for the same graph.";

/// The same error when the options allow an overlap: a node of the layer passes the nodes that it
/// is compared with and then swings around the centre of the root (`WEDGE_COMPACTION` compares a
/// node only with its parents and with the contours of the neighbouring wedges). ELK Java does not
/// finish (eclipse-elk/elk#254).
pub const ENDLESS_CONTRACTION_GRAPH_MESSAGE: &str =
    "org.eclipse.elk.core.UnsupportedGraphException: \
     The radial compaction does not finish: the nodes of a radius never overlap another node \
     while they are contracted, because a node passes the nodes it is compared with and swings \
     around the centre of the root. ELK Java does not finish for the same graph.";

/// Contraction steps that are added to the computed limit, so that rounding does not stop a
/// contraction that Java finishes.
const STEP_LIMIT_SLACK: f64 = 16.0;

pub struct AbstractRadiusExtensionCompaction {
    compaction_step: i32,
    spacing: f64,
}

impl Default for AbstractRadiusExtensionCompaction {
    fn default() -> Self {
        Self::new()
    }
}

impl AbstractRadiusExtensionCompaction {
    pub fn new() -> Self {
        AbstractRadiusExtensionCompaction {
            compaction_step: 1,
            spacing: 0.0,
        }
    }

    pub fn contract_layer(
        &self,
        root: &ElkNodeRef,
        layer_nodes: &[ElkNodeRef],
        is_contracting: bool,
    ) {
        // Cache root center — constant across all nodes
        let (parent_x, parent_y) = node_center(root);
        let step = self.compaction_step as f64;

        for node in layer_nodes {
            let mut node_mut = node.borrow_mut();
            let shape = node_mut.connectable().shape();
            let half_w = shape.width() / 2.0;
            let half_h = shape.height() / 2.0;
            let x_pos = shape.x() + half_w;
            let y_pos = shape.y() + half_h;

            let dx = x_pos - parent_x;
            let dy = y_pos - parent_y;
            let length = (dx * dx + dy * dy).sqrt();

            let factor = step / length;
            let ux = dx * factor;
            let uy = dy * factor;

            if is_contracting {
                shape.set_x(x_pos - ux - half_w);
                shape.set_y(y_pos - uy - half_h);
            } else {
                shape.set_x(x_pos + ux - half_w);
                shape.set_y(y_pos + uy - half_h);
            }
        }
    }

    /// SoA overlap check — operates on plain f64 slices, zero borrows.
    pub fn overlap_layer_soa(x: &[f64], y: &[f64], w: &[f64], h: &[f64], spacing: f64) -> bool {
        let mut hint = 0usize;
        Self::overlap_layer_soa_from(x, y, w, h, spacing, &mut hint)
    }

    /// SoA overlap check starting from `start_hint` (wrapping around `0..n`).
    /// On repeated expansion iterations the previously overlapping pair usually still overlaps,
    /// turning repeated O(n) scans into O(1) checks with identical boolean result.
    pub fn overlap_layer_soa_from(
        x: &[f64],
        y: &[f64],
        w: &[f64],
        h: &[f64],
        spacing: f64,
        start_hint: &mut usize,
    ) -> bool {
        let n = x.len();
        if n < 2 {
            return false;
        }
        let half_s = spacing / 2.0;
        let start = *start_hint % n;
        for offset in 0..n {
            let sum = start + offset;
            let i = if sum < n { sum } else { sum - n };
            let j = if i + 1 < n { i + 1 } else { 0 };
            let x1 = x[i] - half_s;
            let y1 = y[i] - half_s;
            let w1 = w[i] + spacing;
            let h1 = h[i] + spacing;
            let x2 = x[j] - half_s;
            let y2 = y[j] - half_s;
            let w2 = w[j] + spacing;
            let h2 = h[j] + spacing;
            if Self::overlap_bounds((x1, y1, w1, h1), (x2, y2, w2, h2)) {
                *start_hint = i;
                return true;
            }
        }
        false
    }

    /// SoA contract/expand — modifies x/y arrays directly, zero borrows.
    #[allow(clippy::too_many_arguments)]
    pub fn contract_layer_soa(
        parent_x: f64,
        parent_y: f64,
        x: &mut [f64],
        y: &mut [f64],
        w: &[f64],
        h: &[f64],
        step: f64,
        is_contracting: bool,
    ) {
        for i in 0..x.len() {
            Self::contract_node_soa(
                parent_x,
                parent_y,
                &mut x[i],
                &mut y[i],
                w[i],
                h[i],
                step,
                is_contracting,
            );
        }
    }

    /// One node of Java `contractLayer`: moves the node by `step` along the line from the
    /// centre of the root to its centre.
    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    pub fn contract_node_soa(
        parent_x: f64,
        parent_y: f64,
        x: &mut f64,
        y: &mut f64,
        w: f64,
        h: f64,
        step: f64,
        is_contracting: bool,
    ) {
        let half_w = w / 2.0;
        let half_h = h / 2.0;
        let cx = *x + half_w;
        let cy = *y + half_h;
        let dx = cx - parent_x;
        let dy = cy - parent_y;
        let length = (dx * dx + dy * dy).sqrt();
        let factor = step / length;
        let ux = dx * factor;
        let uy = dy * factor;
        if is_contracting {
            *x = cx - ux - half_w;
            *y = cy - uy - half_h;
        } else {
            *x = cx + ux - half_w;
            *y = cy + uy - half_h;
        }
    }

    /// Move node using pre-computed root center — avoids re-borrowing root.
    pub fn move_node_with_center(
        &self,
        root_cx: f64,
        root_cy: f64,
        node: &ElkNodeRef,
        distance: f64,
    ) {
        let (node_x, node_y) = node_center(node);
        let dx = node_x - root_cx;
        let dy = node_y - root_cy;
        let length = (dx * dx + dy * dy).sqrt();
        let ux = dx / length;
        let uy = dy / length;
        let mut node_mut = node.borrow_mut();
        let shape = node_mut.connectable().shape();
        shape.set_x(shape.x() + ux * distance);
        shape.set_y(shape.y() + uy * distance);
    }

    pub fn move_node(&self, root: &ElkNodeRef, node: &ElkNodeRef, distance: f64) {
        let (root_x, root_y) = node_center(root);
        let (node_x, node_y) = node_center(node);
        let difference_x = node_x - root_x;
        let difference_y = node_y - root_y;
        let length = (difference_x * difference_x + difference_y * difference_y).sqrt();
        let unit_x = difference_x / length;
        let unit_y = difference_y / length;

        let mut node_mut = node.borrow_mut();
        let shape = node_mut.connectable().shape();
        shape.set_x(shape.x() + unit_x * distance);
        shape.set_y(shape.y() + unit_y * distance);
    }

    pub fn overlap(&self, node1: &ElkNodeRef, node2: &ElkNodeRef) -> bool {
        Self::overlap_bounds(
            node_bounds(node1, self.spacing),
            node_bounds(node2, self.spacing),
        )
    }

    #[inline]
    pub(crate) fn overlap_bounds(
        (x1, y1, width1, height1): (f64, f64, f64, f64),
        (x2, y2, width2, height2): (f64, f64, f64, f64),
    ) -> bool {
        // Java tests the four possible corner overlaps. A shared left or
        // top coordinate satisfies none of the strict corner comparisons.
        let x_overlap = (x2 < x1 && x1 < x2 + width2) || (x1 < x2 && x2 < x1 + width1);
        let y_overlap = (y2 < y1 && y1 < y2 + height2) || (y1 < y2 && y2 < y1 + height1);
        x_overlap && y_overlap
    }

    pub fn overlap_layer(&self, nodes: &[ElkNodeRef]) -> bool {
        if nodes.len() < 2 {
            return false;
        }
        // Pre-extract bounds to avoid repeated borrows
        let bounds: Vec<(f64, f64, f64, f64)> =
            nodes.iter().map(|n| node_bounds(n, self.spacing)).collect();
        let mut overlapping = false;
        for i in 0..bounds.len() {
            let j = if i < bounds.len() - 1 { i + 1 } else { 0 };
            let (x1, y1, w1, h1) = bounds[i];
            let (x2, y2, w2, h2) = bounds[j];
            if Self::overlap_bounds((x1, y1, w1, h1), (x2, y2, w2, h2)) {
                overlapping = true;
            }
        }
        overlapping
    }

    /// The number of contraction steps after which the nodes of `layer` can no longer start to
    /// overlap. Java contracts a layer until it overlaps (`while (!isOverlapping)`) and does not
    /// finish when it never does; the caller stops with [`ENDLESS_CONTRACTION_MESSAGE`] after this
    /// many steps. `fixed` holds the nodes that the layer is compared with, and `radius_limit` the
    /// largest distance between the upper left corners of the root and a node that
    /// `RadialCompaction` counts as an overlap.
    ///
    /// The positions after any number of steps are known in advance:
    /// - With a positive step, a node moves toward the centre of the root until it is at most one
    ///   step away. Then it jumps between two positions on both sides of the centre (or becomes
    ///   NaN on the centre), so the layer repeats its positions every two steps.
    /// - With a step of 0, the nodes stay where they are.
    /// - With a negative step, every node moves away from the root on a straight line at a constant
    ///   speed. Two boxes overlap only while their offset is in a bounded range, and the distance
    ///   of a node to the root is below a limit only in a bounded interval.
    pub fn contraction_step_limit(
        &self,
        root: &ElkNodeRef,
        layer: &[ElkNodeRef],
        fixed: &[ElkNodeRef],
        radius_limit: Option<f64>,
    ) -> f64 {
        let step = f64::from(self.compaction_step);
        if step == 0.0 {
            return STEP_LIMIT_SLACK;
        }
        let (root_cx, root_cy) = node_center(root);
        if step > 0.0 {
            let mut max_length = 0.0_f64;
            for node in layer {
                let (cx, cy) = node_center(node);
                let (dx, dy) = (cx - root_cx, cy - root_cy);
                let length = (dx * dx + dy * dy).sqrt();
                if length.is_finite() {
                    max_length = max_length.max(length);
                }
            }
            return (max_length / step).ceil() * (1.0 + 1e-9) + STEP_LIMIT_SLACK;
        }

        // A node on the centre of the root becomes NaN in the first step and overlaps nothing.
        let speed = -step;
        let moving: Vec<([f64; 4], [f64; 2])> = layer
            .iter()
            .filter_map(|node| {
                let (cx, cy) = node_center(node);
                let (dx, dy) = (cx - root_cx, cy - root_cy);
                let length = (dx * dx + dy * dy).sqrt();
                (length.is_finite() && length > 0.0).then(|| {
                    (
                        node_geometry(node),
                        [dx * speed / length, dy * speed / length],
                    )
                })
            })
            .collect();
        let fixed: Vec<[f64; 4]> = fixed
            .iter()
            .filter(|node| !layer.iter().any(|moving| Rc::ptr_eq(moving, node)))
            .map(node_geometry)
            .collect();
        let root_geometry = node_geometry(root);

        let mut limit = 0.0_f64;
        for (i, (geometry, velocity)) in moving.iter().enumerate() {
            for (other, other_velocity) in &moving[i + 1..] {
                let relative = [
                    velocity[0] - other_velocity[0],
                    velocity[1] - other_velocity[1],
                ];
                limit = limit.max(self.overlap_end(geometry, other, relative));
            }
            for other in &fixed {
                limit = limit.max(self.overlap_end(geometry, other, *velocity));
            }
            if let Some(radius_limit) = radius_limit {
                limit = limit.max(radius_end(
                    geometry,
                    &root_geometry,
                    *velocity,
                    radius_limit,
                ));
            }
        }
        limit * (1.0 + 1e-9) + STEP_LIMIT_SLACK
    }

    /// The last step at which the box `first`, which moves by `velocity` against the box `second`
    /// in every step, can overlap it ([`Self::overlap_bounds`] with the spacing), or 0 if it cannot
    /// overlap it in a later step or never stops overlapping it.
    fn overlap_end(&self, first: &[f64; 4], second: &[f64; 4], velocity: [f64; 2]) -> f64 {
        // The boxes overlap only while the offset of the upper left corners is between the
        // negative width (height) of the first box and the width (height) of the second.
        let range = |first_size: f64, second_size: f64| {
            (
                -(first_size + self.spacing).max(0.0),
                (second_size + self.spacing).max(0.0),
            )
        };
        let Some((x_start, x_end)) = steps_in_range(
            first[0] - second[0],
            velocity[0],
            range(first[2], second[2]),
        ) else {
            return 0.0;
        };
        let Some((y_start, y_end)) = steps_in_range(
            first[1] - second[1],
            velocity[1],
            range(first[3], second[3]),
        ) else {
            return 0.0;
        };
        let (start, end) = (x_start.max(y_start), x_end.min(y_end));
        if start < end && end.is_finite() && end > 0.0 {
            end
        } else {
            0.0
        }
    }

    /// The error for a layer that never overlaps while it is contracted: the options are the cause
    /// for a step size of 0 or less or a negative spacing, the graph otherwise.
    pub fn endless_contraction_message(&self) -> &'static str {
        if self.compaction_step <= 0 || self.spacing < 0.0 {
            ENDLESS_CONTRACTION_MESSAGE
        } else {
            ENDLESS_CONTRACTION_GRAPH_MESSAGE
        }
    }

    pub fn get_compaction_step(&self) -> i32 {
        self.compaction_step
    }

    pub fn set_compaction_step(&mut self, compaction_step: i32) {
        self.compaction_step = compaction_step;
    }

    pub fn get_spacing(&self) -> f64 {
        self.spacing
    }

    pub fn set_spacing(&mut self, spacing: f64) {
        self.spacing = spacing;
    }
}

fn node_center(node: &ElkNodeRef) -> (f64, f64) {
    let mut node_mut = node.borrow_mut();
    let shape = node_mut.connectable().shape();
    (
        shape.x() + shape.width() / 2.0,
        shape.y() + shape.height() / 2.0,
    )
}

fn node_geometry(node: &ElkNodeRef) -> [f64; 4] {
    let mut node_mut = node.borrow_mut();
    let shape = node_mut.connectable().shape();
    [shape.x(), shape.y(), shape.width(), shape.height()]
}

/// The steps `k` for which `offset + k * velocity` is in the open `range`, widened a little
/// against rounding, or `None` if there are none.
fn steps_in_range(offset: f64, velocity: f64, (low, high): (f64, f64)) -> Option<(f64, f64)> {
    if low.is_nan() || high.is_nan() || low >= high {
        return None;
    }
    let tolerance = 1e-9 * (low.abs() + high.abs() + offset.abs() + 1.0);
    let (low, high) = (low - tolerance, high + tolerance);
    if velocity == 0.0 {
        return (low < offset && offset < high).then_some((f64::NEG_INFINITY, f64::INFINITY));
    }
    let (first, second) = ((low - offset) / velocity, (high - offset) / velocity);
    Some((first.min(second), first.max(second)))
}

/// The last step at which the distance between the upper left corners of the root and of a node
/// that moves by `velocity` in every step can be at most `limit`, or 0.
fn radius_end(node: &[f64; 4], root: &[f64; 4], velocity: [f64; 2], limit: f64) -> f64 {
    let limit = limit + 1e-9 * (limit.abs() + 1.0);
    if limit.is_nan() || limit < 0.0 {
        return 0.0;
    }
    let (qx, qy) = (node[0] - root[0], node[1] - root[1]);
    let a = velocity[0] * velocity[0] + velocity[1] * velocity[1];
    let b = 2.0 * (qx * velocity[0] + qy * velocity[1]);
    let c = qx * qx + qy * qy - limit * limit;
    let discriminant = b * b - 4.0 * a * c;
    if discriminant.is_nan() || discriminant < 0.0 || a == 0.0 {
        return 0.0;
    }
    let end = (-b + discriminant.sqrt()) / (2.0 * a);
    if end.is_finite() && end > 0.0 {
        end
    } else {
        0.0
    }
}

fn node_bounds(node: &ElkNodeRef, spacing: f64) -> (f64, f64, f64, f64) {
    let mut node_mut = node.borrow_mut();
    let shape = node_mut.connectable().shape();
    let x = shape.x() - spacing / 2.0;
    let y = shape.y() - spacing / 2.0;
    let width = shape.width() + spacing;
    let height = shape.height() + spacing;
    (x, y, width, height)
}
