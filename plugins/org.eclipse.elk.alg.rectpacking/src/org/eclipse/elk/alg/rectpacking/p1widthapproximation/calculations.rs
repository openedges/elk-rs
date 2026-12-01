use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef;

use crate::org::eclipse::elk::alg::rectpacking::util::DrawingData;

const BORDER_BLOCK_LEN: usize = 16;

pub(super) struct PlacedRects {
    borders: Vec<[f64; 2]>,
    block_max: Vec<[f64; 2]>,
}

impl PlacedRects {
    pub(super) fn with_capacity(capacity: usize) -> Self {
        Self {
            borders: Vec::with_capacity(capacity),
            block_max: Vec::with_capacity(capacity.div_ceil(BORDER_BLOCK_LEN)),
        }
    }

    pub(super) fn push(&mut self, right: f64, bottom: f64) {
        if self.borders.len().is_multiple_of(BORDER_BLOCK_LEN) {
            self.block_max.push([right, bottom]);
        } else if let Some(max) = self.block_max.last_mut() {
            max[0] = max[0].max(right);
            max[1] = max[1].max(bottom);
        }
        self.borders.push([right, bottom]);
    }

    pub(super) fn shifted_coordinate<const AXIS: usize>(
        &self,
        coordinate: f64,
        last_cross_coordinate: f64,
        spacing: f64,
    ) -> f64 {
        let cross_axis = 1 - AXIS;
        let mut closest = None;
        let mut closest_distance = f64::NAN;

        // A block's maximum is the most favorable border for each strict comparison.
        // Check actual borders in placement order whenever both comparisons can pass.
        for (borders, max) in self.borders.chunks(BORDER_BLOCK_LEN).zip(&self.block_max) {
            if coordinate < max[AXIS] + spacing
                && (closest.is_none() || last_cross_coordinate - max[cross_axis] < closest_distance)
            {
                for border in borders {
                    if coordinate < border[AXIS] + spacing {
                        let distance = last_cross_coordinate - border[cross_axis];
                        // The first eligible border wins even when its distance is NaN.
                        // Strict distance comparison keeps the first of any tied borders.
                        if closest.is_none() || distance < closest_distance {
                            closest = Some(border[cross_axis]);
                            closest_distance = distance;
                        }
                    }
                }
            }
        }
        closest.map_or(0.0, |border| border + spacing)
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
