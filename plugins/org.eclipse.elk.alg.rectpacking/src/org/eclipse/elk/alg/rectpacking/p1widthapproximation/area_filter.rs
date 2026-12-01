use org_eclipse_elk_core::org::eclipse::elk::core::math::ElkPadding;

use crate::org::eclipse::elk::alg::rectpacking::p1widthapproximation::best_candidate_filter::{
    BestCandidateFilter, FilterMetric,
};
use crate::org::eclipse::elk::alg::rectpacking::util::DrawingData;

pub struct AreaFilter;

impl BestCandidateFilter for AreaFilter {
    fn filter_list(
        &self,
        candidates: Vec<DrawingData>,
        aspect_ratio: f64,
        padding: &ElkPadding,
    ) -> Vec<DrawingData> {
        FilterMetric::Area.filter_list(candidates, aspect_ratio, padding)
    }
}
