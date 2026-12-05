use org_eclipse_elk_core::org::eclipse::elk::core::math::ElkPadding;

use crate::org::eclipse::elk::alg::rectpacking::util::{DrawingData, DrawingUtil};

pub trait BestCandidateFilter {
    fn filter_list(
        &self,
        candidates: Vec<DrawingData>,
        aspect_ratio: f64,
        padding: &ElkPadding,
    ) -> Vec<DrawingData>;
}

#[derive(Clone, Copy)]
pub(super) enum FilterMetric {
    Area,
    AspectRatioDeviation,
    ScaleMeasure,
}

impl FilterMetric {
    /// Lower scores win. Negating scale lets the filters use the same
    /// comparison without changing which scales tie or how NaNs are ignored.
    #[inline]
    pub(super) fn score(
        self,
        drawing: &DrawingData,
        aspect_ratio: f64,
        padding: &ElkPadding,
    ) -> f64 {
        let width = drawing.drawing_width() + (padding.left + padding.right);
        let height = drawing.drawing_height() + (padding.top + padding.bottom);
        match self {
            Self::Area => width * height,
            Self::AspectRatioDeviation => (width / height - aspect_ratio).abs(),
            Self::ScaleMeasure => {
                -DrawingUtil::compute_scale_measure(width, height, drawing.desired_aspect_ratio())
            }
        }
    }

    pub(super) fn filter_list(
        self,
        candidates: Vec<DrawingData>,
        aspect_ratio: f64,
        padding: &ElkPadding,
    ) -> Vec<DrawingData> {
        let score = |drawing: &DrawingData| self.score(drawing, aspect_ratio, padding);
        let best = candidates.iter().map(score).fold(f64::INFINITY, f64::min);
        candidates
            .into_iter()
            .filter(|drawing| score(drawing) == best)
            .collect()
    }
}
