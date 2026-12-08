use crate::org::eclipse::elk::alg::radial::p1position::wedge::IAnnulusWedgeCriteria;
use crate::org::eclipse::elk::alg::radial::radial_util::RadialUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef;

#[derive(Default)]
pub struct AnnulusWedgeByNodeSpace;

impl AnnulusWedgeByNodeSpace {
    pub(crate) fn combine_wedge_space(node: &ElkNodeRef, child_space: f64) -> f64 {
        let (width, height) = {
            let mut node_mut = node.borrow_mut();
            let shape = node_mut.connectable().shape();
            (shape.width(), shape.height())
        };
        let node_size = (width * width + height * height).sqrt();
        if child_space.is_nan() || node_size.is_nan() {
            f64::NAN
        } else {
            child_space.max(node_size)
        }
    }
}

impl IAnnulusWedgeCriteria for AnnulusWedgeByNodeSpace {
    fn calculate_wedge_space(&self, node: &ElkNodeRef) -> f64 {
        let child_space = RadialUtil::get_successors(node)
            .iter()
            .map(|child| ensure_sufficient_stack(|| self.calculate_wedge_space(child)))
            .sum();
        Self::combine_wedge_space(node, child_space)
    }
}
