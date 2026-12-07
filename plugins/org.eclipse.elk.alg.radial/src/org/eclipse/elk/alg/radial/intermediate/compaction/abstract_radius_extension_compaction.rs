use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef;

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

fn node_bounds(node: &ElkNodeRef, spacing: f64) -> (f64, f64, f64, f64) {
    let mut node_mut = node.borrow_mut();
    let shape = node_mut.connectable().shape();
    let x = shape.x() - spacing / 2.0;
    let y = shape.y() - spacing / 2.0;
    let width = shape.width() + spacing;
    let height = shape.height() + spacing;
    (x, y, width, height)
}
