use std::fmt;

use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

use crate::org::eclipse::elk::alg::layered::options::Spacings;

use super::neighborhood_information::NeighborhoodInformation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VDirection {
    Down,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HDirection {
    Right,
    Left,
}

pub struct BKAlignedLayout {
    pub(crate) root: Vec<usize>,
    pub(crate) block_size: Vec<f64>,
    pub(crate) align: Vec<usize>,
    pub(crate) inner_shift: Vec<f64>,
    pub(crate) sink: Vec<usize>,
    pub(crate) shift: Vec<f64>,
    pub(crate) y: Vec<Option<f64>>,
    pub(crate) vdir: Option<VDirection>,
    pub(crate) hdir: Option<HDirection>,
    pub(crate) su: Vec<bool>,
    pub(crate) od: Vec<bool>,
    pub(crate) spacings: Spacings,
}

impl BKAlignedLayout {
    pub fn new(
        node_count: usize,
        spacings: Spacings,
        vdir: Option<VDirection>,
        hdir: Option<HDirection>,
    ) -> Self {
        let mut root = Vec::with_capacity(node_count);
        let mut align = Vec::with_capacity(node_count);
        let mut sink = Vec::with_capacity(node_count);
        for i in 0..node_count {
            root.push(i);
            align.push(i);
            sink.push(i);
        }

        BKAlignedLayout {
            root,
            block_size: vec![0.0; node_count],
            align,
            inner_shift: vec![0.0; node_count],
            sink,
            shift: vec![0.0; node_count],
            y: vec![None; node_count],
            vdir,
            hdir,
            su: vec![false; node_count],
            od: vec![true; node_count],
            spacings,
        }
    }

    pub fn cleanup(&mut self) {
        self.root.clear();
        self.block_size.clear();
        self.align.clear();
        self.inner_shift.clear();
        self.sink.clear();
        self.shift.clear();
        self.y.clear();
        self.su.clear();
        self.od.clear();
    }

    pub fn layout_size(&self) -> f64 {
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;

        for node_id in 0..self.y.len() {
            let y_min = self.y[node_id].unwrap_or(0.0);
            let root_id = self.root[node_id];
            let y_max = y_min + self.block_size[root_id];
            min = min.min(y_min);
            max = max.max(y_max);
        }

        max - min
    }

    #[inline]
    pub fn calculate_delta_flat(
        &self,
        src_node_id: usize,
        src_port: (f64, f64),
        tgt_node_id: usize,
        tgt_port: (f64, f64),
    ) -> f64 {
        // Java `calculateDelta`: `y + innerShift + port.getPosition().y + port.getAnchor().y`,
        // evaluated from left to right. The ports are `(position.y, anchor.y)`.
        let src_pos = self.y[src_node_id].unwrap_or(0.0)
            + self.inner_shift[src_node_id]
            + src_port.0
            + src_port.1;
        let tgt_pos = self.y[tgt_node_id].unwrap_or(0.0)
            + self.inner_shift[tgt_node_id]
            + tgt_port.0
            + tgt_port.1;
        tgt_pos - src_pos
    }

    pub fn shift_block(&mut self, block_node: usize, delta: f64) {
        let root = block_node;
        let mut current = root;
        let max_steps = self.align.len().max(1);
        let mut steps = 0usize;
        loop {
            let new_pos = self.y[current].unwrap_or(0.0) + delta;
            self.y[current] = Some(new_pos);
            current = self.align[current];
            if current == root || steps >= max_steps {
                if steps >= max_steps && ElkTrace::global().bk_guard {
                    eprintln!(
                        "bk-guard: shift_block loop hit max_steps root={} current={} max_steps={}",
                        root, current, max_steps
                    );
                }
                break;
            }
            steps += 1;
        }
    }

    pub fn check_space_above(
        &self,
        block_node: usize,
        delta: f64,
        ni: &NeighborhoodInformation,
    ) -> f64 {
        let mut available_space = delta;
        let root = block_node;
        let mut current = root;
        let max_steps = self.align.len().max(1);
        let mut steps = 0usize;

        loop {
            current = self.align[current];
            let min_y_current = self.min_y(current, ni);
            if let Some(neighbor_id) = ni.upper_neighbor(current) {
                let max_y_neighbor = self.max_y(neighbor_id, ni);
                let spacing = self.spacings.get_vertical_spacing_fast(
                    ni.node_type[current],
                    ni.node_has_individual_spacing[current],
                    &ni.nodes_by_id[current],
                    ni.node_type[neighbor_id],
                    ni.node_has_individual_spacing[neighbor_id],
                    &ni.nodes_by_id[neighbor_id],
                );
                available_space = available_space.min(min_y_current - (max_y_neighbor + spacing));
            }
            if current == root {
                break;
            }
            steps += 1;
            if steps >= max_steps {
                if ElkTrace::global().bk_guard {
                    eprintln!(
                        "bk-guard: check_space_above loop hit max_steps root={} current={} max_steps={}",
                        root, current, max_steps
                    );
                }
                break;
            }
        }

        available_space
    }

    pub fn check_space_below(
        &self,
        block_node: usize,
        delta: f64,
        ni: &NeighborhoodInformation,
    ) -> f64 {
        let mut available_space = delta;
        let root = block_node;
        let mut current = root;
        let max_steps = self.align.len().max(1);
        let mut steps = 0usize;

        loop {
            current = self.align[current];
            let max_y_current = self.max_y(current, ni);
            if let Some(neighbor_id) = ni.lower_neighbor(current) {
                let min_y_neighbor = self.min_y(neighbor_id, ni);
                let spacing = self.spacings.get_vertical_spacing_fast(
                    ni.node_type[current],
                    ni.node_has_individual_spacing[current],
                    &ni.nodes_by_id[current],
                    ni.node_type[neighbor_id],
                    ni.node_has_individual_spacing[neighbor_id],
                    &ni.nodes_by_id[neighbor_id],
                );
                available_space = available_space.min(min_y_neighbor - (max_y_current + spacing));
            }
            if current == root {
                break;
            }
            steps += 1;
            if steps >= max_steps {
                if ElkTrace::global().bk_guard {
                    eprintln!(
                        "bk-guard: check_space_below loop hit max_steps root={} current={} max_steps={}",
                        root, current, max_steps
                    );
                }
                break;
            }
        }

        available_space
    }

    #[inline]
    pub fn min_y(&self, node_id: usize, ni: &NeighborhoodInformation) -> f64 {
        let root_id = self.root[node_id];
        self.y[root_id].unwrap_or(0.0) + self.inner_shift[node_id] - ni.node_margin_top[node_id]
    }

    #[inline]
    pub fn max_y(&self, node_id: usize, ni: &NeighborhoodInformation) -> f64 {
        let root_id = self.root[node_id];
        self.y[root_id].unwrap_or(0.0)
            + self.inner_shift[node_id]
            + ni.node_size_y[node_id]
            + ni.node_margin_bottom[node_id]
    }
}

impl fmt::Display for BKAlignedLayout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut result = String::new();
        if let Some(hdir) = self.hdir {
            match hdir {
                HDirection::Right => result.push_str("RIGHT"),
                HDirection::Left => result.push_str("LEFT"),
            }
        }
        if let Some(vdir) = self.vdir {
            match vdir {
                VDirection::Down => result.push_str("DOWN"),
                VDirection::Up => result.push_str("UP"),
            }
        } else {
            result.push_str("BALANCED");
        }
        write!(f, "{result}")
    }
}
