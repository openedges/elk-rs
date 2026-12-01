use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef;

use crate::org::eclipse::elk::alg::rectpacking::util::DrawingData;

const BORDER_BLOCK_LEN: usize = 16;

pub(super) struct PlacedRects {
    borders: Vec<[f64; 2]>,
    tree: Vec<[f64; 2]>,
    leaf_cap: usize,
    num_blocks: usize,
    has_non_finite: bool,
}

impl PlacedRects {
    pub(super) fn with_capacity(capacity: usize) -> Self {
        let leaf_cap = capacity.div_ceil(BORDER_BLOCK_LEN).next_power_of_two().max(1);
        Self {
            borders: Vec::with_capacity(capacity),
            tree: vec![[f64::NEG_INFINITY, f64::NEG_INFINITY]; leaf_cap * 2],
            leaf_cap,
            num_blocks: 0,
            has_non_finite: false,
        }
    }

    fn grow_tree(&mut self) {
        let old_cap = self.leaf_cap;
        let new_cap = (old_cap * 2).max(1);
        let mut new_tree = vec![[f64::NEG_INFINITY, f64::NEG_INFINITY]; new_cap * 2];
        new_tree[new_cap..new_cap + self.num_blocks]
            .copy_from_slice(&self.tree[old_cap..old_cap + self.num_blocks]);
        for i in (1..new_cap).rev() {
            let left = new_tree[i << 1];
            let right = new_tree[(i << 1) | 1];
            new_tree[i] = [left[0].max(right[0]), left[1].max(right[1])];
        }
        self.tree = new_tree;
        self.leaf_cap = new_cap;
    }

    pub(super) fn push(&mut self, right: f64, bottom: f64) {
        if !right.is_finite() || !bottom.is_finite() {
            self.has_non_finite = true;
        }
        let idx = self.borders.len();
        self.borders.push([right, bottom]);
        let block_idx = idx / BORDER_BLOCK_LEN;
        if block_idx >= self.leaf_cap {
            self.grow_tree();
        }
        let mut node = self.leaf_cap + block_idx;
        if idx.is_multiple_of(BORDER_BLOCK_LEN) {
            self.num_blocks = block_idx + 1;
            self.tree[node] = [right, bottom];
            node >>= 1;
            while node >= 1 {
                let cur = self.tree[node];
                let new_0 = cur[0].max(right);
                let new_1 = cur[1].max(bottom);
                if new_0 == cur[0] && new_1 == cur[1] {
                    break;
                }
                self.tree[node] = [new_0, new_1];
                node >>= 1;
            }
        } else {
            let cur = self.tree[node];
            let new_0 = cur[0].max(right);
            let new_1 = cur[1].max(bottom);
            if new_0 != cur[0] || new_1 != cur[1] {
                self.tree[node] = [new_0, new_1];
                node >>= 1;
                while node >= 1 {
                    let acur = self.tree[node];
                    let a0 = acur[0].max(new_0);
                    let a1 = acur[1].max(new_1);
                    if a0 == acur[0] && a1 == acur[1] {
                        break;
                    }
                    self.tree[node] = [a0, a1];
                    node >>= 1;
                }
            }
        }
    }

    fn shifted_coordinate_linear_exact<const AXIS: usize>(
        &self,
        coordinate: f64,
        last_cross_coordinate: f64,
        spacing: f64,
    ) -> f64 {
        let cross_axis = 1 - AXIS;
        let mut closest = None;
        let mut closest_distance = f64::NAN;
        for border in &self.borders {
            if coordinate < border[AXIS] + spacing {
                let distance = last_cross_coordinate - border[cross_axis];
                if closest.is_none() || distance < closest_distance {
                    closest = Some(border[cross_axis]);
                    closest_distance = distance;
                }
            }
        }
        closest.map_or(0.0, |border| border + spacing)
    }

    pub(super) fn shifted_coordinate<const AXIS: usize>(
        &self,
        coordinate: f64,
        last_cross_coordinate: f64,
        spacing: f64,
    ) -> f64 {
        if self.borders.is_empty() {
            return 0.0;
        }
        if self.has_non_finite
            || !coordinate.is_finite()
            || !last_cross_coordinate.is_finite()
            || !spacing.is_finite()
        {
            return self.shifted_coordinate_linear_exact::<AXIS>(
                coordinate,
                last_cross_coordinate,
                spacing,
            );
        }

        let cross_axis = 1 - AXIS;
        if self.num_blocks <= 4 {
            let mut closest = None;
            let mut closest_distance = f64::NAN;
            let leaves = &self.tree[self.leaf_cap..self.leaf_cap + self.num_blocks];
            for (borders, max) in self.borders.chunks(BORDER_BLOCK_LEN).zip(leaves) {
                if coordinate < max[AXIS] + spacing
                    && (closest.is_none()
                        || last_cross_coordinate - max[cross_axis] < closest_distance)
                {
                    for border in borders {
                        if coordinate < border[AXIS] + spacing {
                            let distance = last_cross_coordinate - border[cross_axis];
                            if closest.is_none() || distance < closest_distance {
                                closest = Some(border[cross_axis]);
                                closest_distance = distance;
                            }
                        }
                    }
                }
            }
            return closest.map_or(0.0, |border| border + spacing);
        }

        // Bottom-up binary segment max-tree search.
        // Always explores the highest-max[cross_axis] child first (tie -> left child),
        // while keeping exact left-to-right tie semantics (idx < closest_idx) even under
        // floating-point subtraction rounding ties.
        let mut stack = [(0usize, 0usize, 0usize); 64];
        let mut sp = 0usize;
        if coordinate < self.tree[1][AXIS] + spacing {
            stack[0] = (1, 0, self.leaf_cap);
            sp = 1;
        }

        let mut closest_idx = usize::MAX;
        let mut closest_border = 0.0;
        let mut closest_distance = f64::NAN;

        while sp > 0 {
            sp -= 1;
            let (node, start_block, span_blocks) = stack[sp];
            let max = self.tree[node];
            if closest_idx != usize::MAX {
                let best_dist = last_cross_coordinate - max[cross_axis];
                if best_dist > closest_distance
                    || (best_dist == closest_distance
                        && start_block * BORDER_BLOCK_LEN >= closest_idx)
                {
                    continue;
                }
            }

            if span_blocks == 1 {
                let base = start_block * BORDER_BLOCK_LEN;
                let end = (base + BORDER_BLOCK_LEN).min(self.borders.len());
                for (offset, border) in self.borders[base..end].iter().enumerate() {
                    if coordinate < border[AXIS] + spacing {
                        let idx = base + offset;
                        let distance = last_cross_coordinate - border[cross_axis];
                        if closest_idx == usize::MAX
                            || distance < closest_distance
                            || (distance == closest_distance && idx < closest_idx)
                        {
                            closest_idx = idx;
                            closest_border = border[cross_axis];
                            closest_distance = distance;
                        }
                    }
                }
                continue;
            }

            let half = span_blocks >> 1;
            let left = node << 1;
            let right = left | 1;
            let left_max = self.tree[left];
            let right_max = self.tree[right];
            let right_start = start_block + half;

            let left_ok = coordinate < left_max[AXIS] + spacing
                && (closest_idx == usize::MAX || {
                    let d = last_cross_coordinate - left_max[cross_axis];
                    d < closest_distance
                        || (d == closest_distance && start_block * BORDER_BLOCK_LEN < closest_idx)
                });
            let right_ok = right_start < self.num_blocks
                && coordinate < right_max[AXIS] + spacing
                && (closest_idx == usize::MAX || {
                    let d = last_cross_coordinate - right_max[cross_axis];
                    d < closest_distance
                        || (d == closest_distance && right_start * BORDER_BLOCK_LEN < closest_idx)
                });

            match (left_ok, right_ok) {
                (true, true) => {
                    // Push worse child first so better child is popped first.
                    if right_max[cross_axis] > left_max[cross_axis] {
                        stack[sp] = (left, start_block, half);
                        stack[sp + 1] = (right, right_start, half);
                    } else {
                        stack[sp] = (right, right_start, half);
                        stack[sp + 1] = (left, start_block, half);
                    }
                    sp += 2;
                }
                (true, false) => {
                    stack[sp] = (left, start_block, half);
                    sp += 1;
                }
                (false, true) => {
                    stack[sp] = (right, right_start, half);
                    sp += 1;
                }
                (false, false) => {}
            }
        }

        if closest_idx == usize::MAX {
            0.0
        } else {
            closest_border + spacing
        }
    }
}

pub struct Calculations;

impl Calculations {
    pub fn width_lpr_or_lpb(drawing_width: f64, x: f64, width: f64) -> f64 {
        drawing_width.max(x + width)
    }

    pub fn height_lpr_or_lpb(drawing_height: f64, y: f64, height: f64) -> f64 {
        drawing_height.max(y + height)
    }

    pub fn calculate_y_for_lpr(
        x: f64,
        placed_rects: &[ElkNodeRef],
        last_placed: &ElkNodeRef,
        node_node_spacing: f64,
    ) -> f64 {
        let mut closest_upper_neighbor: Option<ElkNodeRef> = None;
        let mut closest_neighbor_bottom_border = 0.0;
        let last_placed_y = last_placed.borrow_mut().connectable().shape().y();
        for placed_rect in placed_rects {
            // Single borrow: extract y, height, x, width together
            let (pr_y, pr_h, pr_x, pr_w) = {
                let mut rect_mut = placed_rect.borrow_mut();
                let s = rect_mut.connectable().shape();
                (s.y(), s.height(), s.x(), s.width())
            };
            let placed_rect_bottom_border = pr_y + pr_h;
            let passes_constraint = x < pr_x + pr_w + node_node_spacing;
            if passes_constraint
                && (closest_upper_neighbor.is_none()
                    || last_placed_y - placed_rect_bottom_border
                        < last_placed_y - closest_neighbor_bottom_border)
            {
                closest_upper_neighbor = Some(placed_rect.clone());
                closest_neighbor_bottom_border = placed_rect_bottom_border;
            }
        }

        if closest_upper_neighbor.is_none() {
            0.0
        } else {
            closest_neighbor_bottom_border + node_node_spacing
        }
    }

    pub fn calculate_x_for_lpb(
        y: f64,
        placed_rects: &[ElkNodeRef],
        last_placed: &ElkNodeRef,
        node_node_spacing: f64,
    ) -> f64 {
        let mut closest_left_neighbor: Option<ElkNodeRef> = None;
        let mut closest_neighbor_right_border = 0.0;
        let last_placed_x = last_placed.borrow_mut().connectable().shape().x();
        for placed_rect in placed_rects {
            // Single borrow: extract x, width, y, height together
            let (pr_x, pr_w, pr_y, pr_h) = {
                let mut rect_mut = placed_rect.borrow_mut();
                let s = rect_mut.connectable().shape();
                (s.x(), s.width(), s.y(), s.height())
            };
            let placed_rect_right_border = pr_x + pr_w;
            let passes_constraint = y < pr_y + pr_h + node_node_spacing;
            if passes_constraint
                && (closest_left_neighbor.is_none()
                    || last_placed_x - placed_rect_right_border
                        < last_placed_x - closest_neighbor_right_border)
            {
                closest_left_neighbor = Some(placed_rect.clone());
                closest_neighbor_right_border = placed_rect_right_border;
            }
        }

        if closest_left_neighbor.is_none() {
            0.0
        } else {
            closest_neighbor_right_border + node_node_spacing
        }
    }

    pub fn calculate_area_lpr(
        last_placed: &ElkNodeRef,
        to_place: &ElkNodeRef,
        lpr_opt: &DrawingData,
    ) -> f64 {
        let last_placed_bottom_border = {
            let mut rect_mut = last_placed.borrow_mut();
            rect_mut.connectable().shape().y() + rect_mut.connectable().shape().height()
        };
        let to_place_bottom_border =
            lpr_opt.next_y_coordinate() + to_place.borrow_mut().connectable().shape().height();
        let max_y_lpr = last_placed_bottom_border.max(to_place_bottom_border);
        let last_placed_y = last_placed.borrow_mut().connectable().shape().y();
        let height_lpr = max_y_lpr - last_placed_y.min(lpr_opt.next_y_coordinate());
        let width_lpr = lpr_opt.next_x_coordinate()
            + to_place.borrow_mut().connectable().shape().width()
            - last_placed.borrow_mut().connectable().shape().x();
        width_lpr * height_lpr
    }

    pub fn calculate_area_lpb(
        last_placed: &ElkNodeRef,
        to_place: &ElkNodeRef,
        lpb_opt: &DrawingData,
    ) -> f64 {
        let last_placed_right_border = {
            let mut rect_mut = last_placed.borrow_mut();
            rect_mut.connectable().shape().x() + rect_mut.connectable().shape().width()
        };
        let to_place_right_border =
            lpb_opt.next_x_coordinate() + to_place.borrow_mut().connectable().shape().width();
        let max_x_lpb = last_placed_right_border.max(to_place_right_border);
        let last_placed_x = last_placed.borrow_mut().connectable().shape().x();
        let width_lpb = max_x_lpb - last_placed_x.min(lpb_opt.next_x_coordinate());
        let height_lpb = lpb_opt.next_y_coordinate()
            + to_place.borrow_mut().connectable().shape().height()
            - last_placed.borrow_mut().connectable().shape().y();
        width_lpb * height_lpb
    }
}

#[cfg(test)]
mod tests {
    use super::PlacedRects;

    fn assert_matches_linear<const AXIS: usize>(
        rects: &PlacedRects,
        coordinate: f64,
        last_cross_coordinate: f64,
        spacing: f64,
    ) {
        let got = rects.shifted_coordinate::<AXIS>(coordinate, last_cross_coordinate, spacing);
        let expected =
            rects.shifted_coordinate_linear_exact::<AXIS>(coordinate, last_cross_coordinate, spacing);
        if expected.is_nan() {
            assert!(got.is_nan(), "expected NaN, got {got}");
        } else {
            assert_eq!(
                got.to_bits(),
                expected.to_bits(),
                "axis={AXIS} coord={coordinate} last_cross={last_cross_coordinate} spacing={spacing}: got={got}, expected={expected}"
            );
        }
    }

    #[test]
    fn placed_rects_tree_matches_linear_random_and_growth() {
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next_u64 = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            seed
        };
        let mut next_f64 = |scale: f64| -> f64 {
            let bits = (next_u64() >> 11) as f64 / ((1u64 << 53) as f64);
            (bits * 2.0 - 0.5) * scale
        };

        // Force multiple grow_tree() calls by starting with capacity 0.
        let mut rects = PlacedRects::with_capacity(0);
        assert_matches_linear::<0>(&rects, 10.0, 5.0, 2.0);
        assert_matches_linear::<1>(&rects, 10.0, 5.0, 2.0);

        for n in 1..=300 {
            let r = next_f64(200.0);
            let b = next_f64(200.0);
            rects.push(r, b);
            if matches!(n, 1 | 15 | 16 | 17 | 63 | 64 | 65 | 100 | 200 | 300) {
                for _ in 0..32 {
                    let coord = next_f64(220.0);
                    let last_cross = next_f64(220.0);
                    let spacing = next_f64(20.0);
                    assert_matches_linear::<0>(&rects, coord, last_cross, spacing);
                    assert_matches_linear::<1>(&rects, coord, last_cross, spacing);
                }
            }
        }
    }

    #[test]
    fn placed_rects_tree_matches_linear_fp_rounding_ties() {
        // Construct a large enough set (> 64) to exercise the segment tree, where a later
        // right-subtree element has a slightly larger border[cross_axis], yet
        // `last_cross_coordinate - border[cross_axis]` rounds to the exact same f64 as an
        // earlier left-subtree element; the earlier element must win.
        let mut rects = PlacedRects::with_capacity(128);
        for i in 0..100 {
            let right = 100.0;
            let bottom = if i == 5 {
                0.0
            } else if i == 90 {
                0.25
            } else {
                -1000.0
            };
            rects.push(right, bottom);
        }
        assert_matches_linear::<0>(&rects, 50.0, 1e18, 5.0);
        // Exact equal-border tie across distant blocks
        let mut tied = PlacedRects::with_capacity(128);
        for i in 0..100 {
            let b = if i == 10 || i == 80 { 42.0 } else { 10.0 };
            tied.push(100.0, b);
        }
        assert_matches_linear::<0>(&tied, 50.0, 60.0, 5.0);
    }

    #[test]
    fn placed_rects_tree_matches_linear_non_finite() {
        let mut rects = PlacedRects::with_capacity(80);
        for i in 0..80 {
            if i == 20 {
                rects.push(f64::NAN, 10.0);
            } else if i == 50 {
                rects.push(f64::INFINITY, 25.0);
            } else {
                rects.push(i as f64, (i % 7) as f64);
            }
        }
        for coord in [10.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            for last_cross in [5.0, f64::NAN, f64::INFINITY] {
                for spacing in [1.0, -5.0, f64::NAN] {
                    assert_matches_linear::<0>(&rects, coord, last_cross, spacing);
                    assert_matches_linear::<1>(&rects, coord, last_cross, spacing);
                }
            }
        }
    }
}
