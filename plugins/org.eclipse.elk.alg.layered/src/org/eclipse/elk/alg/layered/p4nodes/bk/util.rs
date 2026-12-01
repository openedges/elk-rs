use std::collections::BTreeMap;

use crate::org::eclipse::elk::alg::layered::graph::LNodeRef;

use super::aligned_layout::BKAlignedLayout;
use super::neighborhood_information::NeighborhoodInformation;

pub(crate) fn node_to_string(node: &LNodeRef) -> String {
    node.lock().to_string()
}

pub(crate) fn get_blocks(
    bal: &BKAlignedLayout,
    ni: &NeighborhoodInformation,
) -> BTreeMap<usize, Vec<LNodeRef>> {
    let mut blocks: BTreeMap<usize, Vec<LNodeRef>> = BTreeMap::new();

    for (id, node) in ni.nodes_by_id.iter().enumerate() {
        let root_id = bal.root[id];
        blocks.entry(root_id).or_default().push(node.clone());
    }

    blocks
}
