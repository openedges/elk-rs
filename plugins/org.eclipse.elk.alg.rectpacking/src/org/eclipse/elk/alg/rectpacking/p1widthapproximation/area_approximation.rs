use std::rc::Rc;

use rustc_hash::FxHashSet;

use org_eclipse_elk_core::org::eclipse::elk::core::math::ElkPadding;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef;

use crate::org::eclipse::elk::alg::rectpacking::options::OptimizationGoal;
use crate::org::eclipse::elk::alg::rectpacking::p1widthapproximation::best_candidate_filter::FilterMetric;
use crate::org::eclipse::elk::alg::rectpacking::p1widthapproximation::calculations::{
    Calculations, PlacedRects,
};
use crate::org::eclipse::elk::alg::rectpacking::util::{DrawingData, DrawingDataDescriptor};

pub struct AreaApproximation {
    aspect_ratio: f64,
    goal: OptimizationGoal,
    lp_shift: bool,
}

impl AreaApproximation {
    pub fn new(aspect_ratio: f64, goal: OptimizationGoal, lp_shift: bool) -> Self {
        AreaApproximation {
            aspect_ratio,
            goal,
            lp_shift,
        }
    }

    pub fn approx_bounding_box(
        &self,
        rectangles: &[ElkNodeRef],
        node_node_spacing: f64,
        padding: &ElkPadding,
    ) -> DrawingData {
        let first_rect = rectangles.first().expect("at least one rectangle needed");
        let (initial_width, initial_height) = {
            let mut first_mut = first_rect.borrow_mut();
            let shape = first_mut.connectable().shape();
            shape.set_location(0.0, 0.0);
            (shape.width(), shape.height())
        };
        let mut placed_rects = self.lp_shift.then(|| {
            let mut borders = PlacedRects::with_capacity(rectangles.len());
            borders.push(0.0 + initial_width, 0.0 + initial_height);
            let mut nodes =
                FxHashSet::with_capacity_and_hasher(rectangles.len(), Default::default());
            nodes.insert(Rc::as_ptr(first_rect));
            (borders, nodes)
        });
        let mut last_placed = first_rect;
        let (mut last_x, mut last_y) = (0.0, 0.0);
        let (mut last_width, mut last_height) = (initial_width, initial_height);
        let mut current_values = DrawingData::unscored(
            self.aspect_ratio,
            initial_width,
            initial_height,
            DrawingDataDescriptor::WholeDrawing,
            0.0,
            0.0,
        );

        for (index, to_place) in rectangles.iter().enumerate().skip(1) {
            let (rect_width, rect_height) = {
                let mut node = to_place.borrow_mut();
                let shape = node.connectable().shape();
                (shape.width(), shape.height())
            };
            let drawing_width = current_values.drawing_width();
            let drawing_height = current_values.drawing_height();
            let lpr_x = last_x + last_width + node_node_spacing;
            let lpb_y = last_y + last_height + node_node_spacing;
            let (lpr_y, lpb_x) = if !self.lp_shift {
                (last_y, last_x)
            } else if let Some((borders, _)) = &placed_rects {
                (
                    borders.shifted_coordinate::<0>(lpr_x, last_y, node_node_spacing),
                    borders.shifted_coordinate::<1>(lpb_y, last_x, node_node_spacing),
                )
            } else {
                let placed = &rectangles[..index];
                (
                    Calculations::calculate_y_for_lpr(
                        lpr_x,
                        placed,
                        last_placed,
                        node_node_spacing,
                    ),
                    Calculations::calculate_x_for_lpb(
                        lpb_y,
                        placed,
                        last_placed,
                        node_node_spacing,
                    ),
                )
            };
            let opt1 = DrawingData::unscored(
                self.aspect_ratio,
                Calculations::width_lpr_or_lpb(drawing_width, lpr_x, rect_width),
                Calculations::height_lpr_or_lpb(drawing_height, lpr_y, rect_height),
                DrawingDataDescriptor::CandidatePositionLastPlacedRight,
                lpr_x,
                lpr_y,
            );
            let opt2 = DrawingData::unscored(
                self.aspect_ratio,
                Calculations::width_lpr_or_lpb(drawing_width, lpb_x, rect_width),
                Calculations::height_lpr_or_lpb(drawing_height, lpb_y, rect_height),
                DrawingDataDescriptor::CandidatePositionLastPlacedBelow,
                lpb_x,
                lpb_y,
            );
            let wdr_x = drawing_width + node_node_spacing;
            let opt3 = DrawingData::unscored(
                self.aspect_ratio,
                wdr_x + rect_width,
                drawing_height.max(rect_height),
                DrawingDataDescriptor::CandidatePositionWholeDrawingRight,
                wdr_x,
                0.0,
            );
            let wdb_y = drawing_height + node_node_spacing;
            let opt4 = DrawingData::unscored(
                self.aspect_ratio,
                drawing_width.max(rect_width),
                wdb_y + rect_height,
                DrawingDataDescriptor::CandidatePositionWholeDrawingBelow,
                0.0,
                wdb_y,
            );

            let mut best_opt =
                self.find_best_candidate([opt1, opt2, opt3, opt4], to_place, last_placed, padding);

            last_x = best_opt.next_x_coordinate();
            last_y = best_opt.next_y_coordinate();
            last_width = rect_width;
            last_height = rect_height;
            {
                let mut to_place_mut = to_place.borrow_mut();
                to_place_mut
                    .connectable()
                    .shape()
                    .set_location(last_x, last_y);
            }
            if let Some((borders, nodes)) = &mut placed_rects {
                if nodes.insert(Rc::as_ptr(to_place)) {
                    borders.push(last_x + last_width, last_y + last_height);
                } else {
                    // Earlier occurrences of this node now have the new position too.
                    placed_rects = None;
                }
            }
            best_opt.set_placement_option(DrawingDataDescriptor::WholeDrawing);
            current_values = best_opt;
            last_placed = to_place;
        }

        current_values.with_metrics()
    }

    fn find_best_candidate(
        &self,
        candidates: [DrawingData; 4],
        to_place: &ElkNodeRef,
        last_placed: &ElkNodeRef,
        padding: &ElkPadding,
    ) -> DrawingData {
        use FilterMetric::{Area, AspectRatioDeviation, ScaleMeasure};
        let filters = match self.goal {
            OptimizationGoal::MaxScaleDriven => [ScaleMeasure, Area, AspectRatioDeviation],
            OptimizationGoal::AspectRatioDriven => [AspectRatioDeviation, Area, ScaleMeasure],
            OptimizationGoal::AreaDriven => [Area, ScaleMeasure, AspectRatioDeviation],
        };

        let mut remaining = [0, 1, 2, 3];
        let mut count = remaining.len();
        for filter in filters {
            if count <= 1 {
                break;
            }
            let mut best = f64::INFINITY;
            let mut kept = 0;
            // Retain equal scores in their original order. NaN matches
            // neither comparison, including when every candidate is NaN.
            for index in 0..count {
                let candidate = remaining[index];
                let score = filter.score(&candidates[candidate], self.aspect_ratio, padding);
                if score < best {
                    best = score;
                    kept = 0;
                }
                if score == best {
                    remaining[kept] = candidate;
                    kept += 1;
                }
            }
            count = kept;
        }

        match &remaining[..count] {
            [] => panic!("candidate exists"),
            [index] => candidates[*index].clone(),
            // The original tie-breaker only compares the first two survivors.
            [first, second, ..] => self.check_special_cases(
                &candidates[*first],
                &candidates[*second],
                last_placed,
                to_place,
            ),
        }
    }

    fn check_special_cases(
        &self,
        drawing1: &DrawingData,
        drawing2: &DrawingData,
        last_placed: &ElkNodeRef,
        to_place: &ElkNodeRef,
    ) -> DrawingData {
        let first_opt = drawing1.placement_option();
        let second_opt = drawing2.placement_option();

        let first_opt_lpb_or_wdb = matches!(
            first_opt,
            DrawingDataDescriptor::CandidatePositionLastPlacedBelow
                | DrawingDataDescriptor::CandidatePositionWholeDrawingBelow
        );
        let second_opt_lpb_or_wdb = matches!(
            second_opt,
            DrawingDataDescriptor::CandidatePositionLastPlacedBelow
                | DrawingDataDescriptor::CandidatePositionWholeDrawingBelow
        );
        let first_opt_lpr_or_wdr = matches!(
            first_opt,
            DrawingDataDescriptor::CandidatePositionLastPlacedRight
                | DrawingDataDescriptor::CandidatePositionWholeDrawingRight
        );
        let second_opt_lpr_or_wdr = matches!(
            second_opt,
            DrawingDataDescriptor::CandidatePositionLastPlacedRight
                | DrawingDataDescriptor::CandidatePositionWholeDrawingRight
        );
        let first_opt_lpr_or_lpb = matches!(
            first_opt,
            DrawingDataDescriptor::CandidatePositionLastPlacedRight
                | DrawingDataDescriptor::CandidatePositionLastPlacedBelow
        );
        let second_opt_lpr_or_lpb = matches!(
            second_opt,
            DrawingDataDescriptor::CandidatePositionLastPlacedRight
                | DrawingDataDescriptor::CandidatePositionLastPlacedBelow
        );

        if first_opt_lpb_or_wdb && second_opt_lpb_or_wdb {
            return if drawing1.placement_option()
                == DrawingDataDescriptor::CandidatePositionWholeDrawingBelow
            {
                drawing1.clone()
            } else {
                drawing2.clone()
            };
        } else if first_opt_lpr_or_wdr && second_opt_lpr_or_wdr {
            return if drawing1.placement_option()
                == DrawingDataDescriptor::CandidatePositionWholeDrawingRight
            {
                drawing1.clone()
            } else {
                drawing2.clone()
            };
        } else if first_opt_lpr_or_lpb && second_opt_lpr_or_lpb {
            let (lpr_opt, lpb_opt) =
                if first_opt == DrawingDataDescriptor::CandidatePositionLastPlacedRight {
                    (drawing1, drawing2)
                } else {
                    (drawing2, drawing1)
                };
            let area_lpr = Calculations::calculate_area_lpr(last_placed, to_place, lpr_opt);
            let area_lpb = Calculations::calculate_area_lpb(last_placed, to_place, lpb_opt);
            if area_lpr <= area_lpb {
                return if drawing1.placement_option()
                    == DrawingDataDescriptor::CandidatePositionLastPlacedRight
                {
                    drawing1.clone()
                } else {
                    drawing2.clone()
                };
            } else {
                return if drawing1.placement_option()
                    == DrawingDataDescriptor::CandidatePositionLastPlacedBelow
                {
                    drawing1.clone()
                } else {
                    drawing2.clone()
                };
            }
        }

        drawing1.clone()
    }
}
