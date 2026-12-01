use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, LazyLock};

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_phase::ILayoutPhase;
use org_eclipse_elk_core::org::eclipse::elk::core::alg::layout_processor_configuration::LayoutProcessorConfiguration;
use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;

use crate::org::eclipse::elk::alg::layered::graph::{LGraph, LNodeRef, NodeType};
use crate::org::eclipse::elk::alg::layered::intermediate::IntermediateProcessorStrategy;
use crate::org::eclipse::elk::alg::layered::options::{
    FixedAlignment, GraphProperties, InternalProperties, LayeredOptions,
};
use crate::org::eclipse::elk::alg::layered::LayeredPhases;

use super::aligned_layout::{BKAlignedLayout, HDirection, VDirection};
use super::aligner::BKAligner;
use super::compactor::BKCompactor;
use super::i_compactor::ICompactor;
use super::neighborhood_information::NeighborhoodInformation;
use super::util::{get_blocks, node_to_string};

static HIERARCHY_PROCESSING_ADDITIONS: LazyLock<
    LayoutProcessorConfiguration<LayeredPhases, LGraph>,
> = LazyLock::new(|| {
    let mut config = LayoutProcessorConfiguration::create();
    config.add_before(
        LayeredPhases::P5EdgeRouting,
        Arc::new(IntermediateProcessorStrategy::HierarchicalPortPositionProcessor),
    );
    config
});

pub struct BKNodePlacer {
    marked_edges: Vec<bool>,
}

impl BKNodePlacer {
    pub fn new() -> Self {
        BKNodePlacer {
            marked_edges: Vec::new(),
        }
    }
}

impl Default for BKNodePlacer {
    fn default() -> Self {
        Self::new()
    }
}

impl ILayoutPhase<LayeredPhases, LGraph> for BKNodePlacer {
    fn process(&mut self, graph: &mut LGraph, monitor: &mut dyn IElkProgressMonitor) {
        monitor.begin("Brandes & Koepf node placement", 1.0);
        let trace = ElkTrace::global().bk;
        if trace {
            eprintln!("bk: start");
        }

        let mut ni = NeighborhoodInformation::build_for(graph);
        self.marked_edges.clear();
        self.marked_edges.resize(ni.edges.len(), false);

        let align = graph
            .get_property(LayeredOptions::NODE_PLACEMENT_BK_FIXED_ALIGNMENT)
            .unwrap_or(FixedAlignment::None);
        let favor_straight = graph
            .get_property(LayeredOptions::NODE_PLACEMENT_FAVOR_STRAIGHT_EDGES)
            .unwrap_or(false);
        let produce_balanced_layout =
            (align == FixedAlignment::None && !favor_straight) || align == FixedAlignment::Balanced;

        self.mark_conflicts(&ni);
        if trace {
            eprintln!("bk: conflicts marked");
        }

        let spacings = graph
            .get_property(InternalProperties::SPACINGS)
            .unwrap_or_else(|| panic!("Missing spacings configuration for BK node placement"));

        let node_count = ni.node_count;
        let mut layouts: Vec<BKAlignedLayout> = Vec::with_capacity(4);
        match align {
            FixedAlignment::LeftDown => layouts.push(BKAlignedLayout::new(
                node_count,
                spacings.clone(),
                Some(VDirection::Down),
                Some(HDirection::Left),
            )),
            FixedAlignment::LeftUp => layouts.push(BKAlignedLayout::new(
                node_count,
                spacings.clone(),
                Some(VDirection::Up),
                Some(HDirection::Left),
            )),
            FixedAlignment::RightDown => layouts.push(BKAlignedLayout::new(
                node_count,
                spacings.clone(),
                Some(VDirection::Down),
                Some(HDirection::Right),
            )),
            FixedAlignment::RightUp => layouts.push(BKAlignedLayout::new(
                node_count,
                spacings.clone(),
                Some(VDirection::Up),
                Some(HDirection::Right),
            )),
            _ => {
                // Order must match Java: RightDown, RightUp, LeftDown, LeftUp
                layouts.push(BKAlignedLayout::new(
                    node_count,
                    spacings.clone(),
                    Some(VDirection::Down),
                    Some(HDirection::Right),
                ));
                layouts.push(BKAlignedLayout::new(
                    node_count,
                    spacings.clone(),
                    Some(VDirection::Up),
                    Some(HDirection::Right),
                ));
                layouts.push(BKAlignedLayout::new(
                    node_count,
                    spacings.clone(),
                    Some(VDirection::Down),
                    Some(HDirection::Left),
                ));
                layouts.push(BKAlignedLayout::new(
                    node_count,
                    spacings.clone(),
                    Some(VDirection::Up),
                    Some(HDirection::Left),
                ));
            }
        }

        let aligner = BKAligner::new();
        for bal in layouts.iter_mut() {
            aligner.vertical_alignment(bal, &ni, &self.marked_edges);
            aligner.inside_block_shift(bal, &ni);
        }
        if trace {
            eprintln!("bk: alignment done");
        }

        let mut compactor = BKCompactor::new(graph);
        for bal in layouts.iter_mut() {
            compactor.horizontal_compaction(bal, &ni);
        }
        if trace {
            eprintln!("bk: compaction done");
        }
        if ElkTrace::global().bk_layouts {
            for bal in &layouts {
                eprintln!("bk-layout: {}", bal);
                for id in 0..ni.node_count {
                    eprintln!(
                        "bk-layout-node: layout={} id={} y={:.3} inner={:.3} final={:.3}",
                        bal,
                        id,
                        bal.y[id].unwrap_or(0.0),
                        bal.inner_shift[id],
                        bal.y[id].unwrap_or(0.0) + bal.inner_shift[id]
                    );
                }
            }
        }

        if monitor.is_logging_enabled() {
            for bal in layouts.iter() {
                monitor.log(&format!("{} size is {}", bal, bal.layout_size()));
            }
        }

        let mut chosen_layout: Option<&BKAlignedLayout> = None;
        let mut balanced_layout: Option<BKAlignedLayout> = None;

        if produce_balanced_layout {
            let balanced = create_balanced_layout(&layouts, &ni);
            let balanced_ok = check_order_constraint(&balanced, &ni, monitor);
            if trace {
                eprintln!(
                    "bk: balanced candidate={} size={} order_ok={}",
                    balanced,
                    balanced.layout_size(),
                    balanced_ok
                );
            }
            if balanced_ok {
                balanced_layout = Some(balanced);
            }
        }
        if trace {
            eprintln!("bk: balanced layout checked");
        }

        if let Some(balanced) = balanced_layout.as_ref() {
            chosen_layout = Some(balanced);
        }

        if chosen_layout.is_none() {
            for bal in layouts.iter() {
                let order_ok = check_order_constraint(bal, &ni, monitor);
                if trace {
                    eprintln!(
                        "bk: candidate={} size={} order_ok={}",
                        bal,
                        bal.layout_size(),
                        order_ok
                    );
                }
                if order_ok
                    && chosen_layout
                        .map(|chosen| chosen.layout_size() > bal.layout_size())
                        .unwrap_or(true)
                {
                    chosen_layout = Some(bal);
                }
            }
        }
        if trace {
            if let Some(layout) = chosen_layout {
                eprintln!("bk: layout chosen={layout} size={}", layout.layout_size());
            } else {
                eprintln!("bk: layout chosen=<none>");
            }
        }

        let chosen_layout = chosen_layout
            .unwrap_or_else(|| layouts.first().expect("At least one BK layout must exist"));

        if ElkTrace::global().bk_node_state {
            let filter = ElkTrace::global().bk_node_filter.as_deref();
            for (node_id, node) in ni.nodes_by_id.iter().enumerate() {
                let (name, label_opt) = {
                    let node_guard = node.lock();
                    let name = node_guard.designation().to_string();
                    let label_opt = node_guard
                        .labels()
                        .first()
                        .map(|label| label.lock().text().to_string());
                    (name, label_opt)
                };

                if let Some(filter) = &filter {
                    if !name.contains(filter)
                        && !label_opt
                            .as_deref()
                            .is_some_and(|label| label.contains(filter))
                    {
                        continue;
                    }
                }

                let root_id = chosen_layout.root[node_id];
                let align_id = chosen_layout.align[node_id];
                let sink_id = chosen_layout.sink[node_id];
                let y_root = chosen_layout.y[root_id].unwrap_or(0.0);
                let y_node = chosen_layout.y[node_id].unwrap_or(0.0);
                let inner = chosen_layout.inner_shift[node_id];
                let block_size = chosen_layout.block_size[root_id];
                eprintln!(
                    "bk-node-state: node={} label={:?} id={} root={} align={} sink={} y_root={:.3} y_node={:.3} inner={:.3} block_size={:.3}",
                    name, label_opt, node_id, root_id, align_id, sink_id, y_root, y_node, inner, block_size
                );
            }
        }

        for (node_id, node) in ni.nodes_by_id.iter().enumerate() {
            let mut node_guard = node.lock();
            node_guard.shape().position().y =
                chosen_layout.y[node_id].unwrap_or(0.0) + chosen_layout.inner_shift[node_id];
        }
        if trace {
            eprintln!("bk: positions applied");
        }

        if monitor.is_logging_enabled() {
            monitor.log(&format!("Chosen node placement: {}", chosen_layout));
            let blocks = get_blocks(chosen_layout, &ni);
            monitor.log(&format!("Blocks: {}", format_blocks(&blocks)));
            let classes = get_classes(chosen_layout, &ni, monitor);
            monitor.log(&format!("Classes: {}", format_blocks(&classes)));
            let marked_count = self.marked_edges.iter().filter(|&&m| m).count();
            monitor.log(&format!("Marked edges: {}", marked_count));
        }

        for bal in layouts.iter_mut() {
            bal.cleanup();
        }
        ni.cleanup();
        self.marked_edges.clear();

        monitor.done();
    }

    fn get_layout_processor_configuration(
        &self,
        graph: &LGraph,
    ) -> Option<LayoutProcessorConfiguration<LayeredPhases, LGraph>> {
        if graph
            .get_property(InternalProperties::GRAPH_PROPERTIES)
            .is_some_and(|props| props.contains(&GraphProperties::ExternalPorts))
        {
            Some(LayoutProcessorConfiguration::create_from(
                &HIERARCHY_PROCESSING_ADDITIONS,
            ))
        } else {
            None
        }
    }
}

impl BKNodePlacer {
    fn mark_conflicts(&mut self, ni: &NeighborhoodInformation) {
        const MIN_LAYERS_FOR_CONFLICTS: usize = 3;
        let trace_conflicts = ElkTrace::global().bk_conflicts;
        if ni.layer_count < MIN_LAYERS_FOR_CONFLICTS {
            return;
        }

        for i in 1..ni.layer_count - 1 {
            let next_layer_range = ni.layer_range(i + 1);
            let next_layer_len = next_layer_range.end - next_layer_range.start;
            let cur_layer_len = ni.layer_size(i);

            let mut k_0 = 0usize;
            let mut l = 0usize;

            for l_1 in 0..next_layer_len {
                let v_l_i = next_layer_range.start + l_1;
                let is_inner = self.incident_to_inner_segment(v_l_i, i + 1, i, ni);
                if l_1 == next_layer_len - 1 || is_inner {
                    let mut k_1 = cur_layer_len.saturating_sub(1);
                    if is_inner {
                        if let Some(&(neighbor_id, _)) = ni.left_neighbors(v_l_i).first() {
                            k_1 = ni.node_index[neighbor_id as usize];
                        }
                    }

                    while l <= l_1 {
                        let v_l = next_layer_range.start + l;
                        if !self.incident_to_inner_segment(v_l, i + 1, i, ni) {
                            for &(neighbor_id, edge_id) in ni.left_neighbors(v_l) {
                                let k = ni.node_index[neighbor_id as usize];
                                if k < k_0 || k > k_1 {
                                    self.marked_edges[edge_id as usize] = true;
                                    if trace_conflicts {
                                        let e = ni.edges[edge_id as usize];
                                        let src_id = e.src_node as usize;
                                        let tgt_id = e.tgt_node as usize;
                                        let src_name = ni
                                            .nodes_by_id
                                            .get(src_id)
                                            .map(|n| n.lock().designation().to_string())
                                            .unwrap_or_else(|| "<none>".to_string());
                                        let tgt_name = ni
                                            .nodes_by_id
                                            .get(tgt_id)
                                            .map(|n| n.lock().designation().to_string())
                                            .unwrap_or_else(|| "<none>".to_string());
                                        eprintln!(
                                            "bk-conflict: mark edge {}({src_name})->{}({tgt_name}) k={} k0={} k1={}",
                                            src_id, tgt_id, k, k_0, k_1
                                        );
                                    }
                                }
                            }
                        }
                        l += 1;
                    }

                    k_0 = k_1;
                }
            }
        }
    }

    #[inline]
    fn incident_to_inner_segment(
        &self,
        uid: usize,
        layer1: usize,
        layer2: usize,
        ni: &NeighborhoodInformation,
    ) -> bool {
        if ni.node_type[uid] != NodeType::LongEdge || ni.node_layer[uid] != layer1 {
            return false;
        }
        for &eid in ni.in_edges(uid) {
            let src = ni.edges[eid as usize].src_node as usize;
            if src < ni.node_count
                && ni.node_type[src] == NodeType::LongEdge
                && ni.node_layer[src] == layer2
            {
                return true;
            }
        }
        false
    }
}

fn create_balanced_layout(
    layouts: &[BKAlignedLayout],
    ni: &NeighborhoodInformation,
) -> BKAlignedLayout {
    let spacings = layouts
        .first()
        .map(|layout| layout.spacings.clone())
        .expect("At least one BK layout required for balanced layout");
    let node_count = ni.node_count;
    let mut balanced = BKAlignedLayout::new(node_count, spacings, None, None);

    let no_of_layouts = layouts.len();
    let mut width = [0.0; 4];
    let mut min = [f64::INFINITY; 4];
    let mut max = [f64::NEG_INFINITY; 4];
    let mut min_width_layout = 0usize;

    for (i, layout) in layouts.iter().enumerate() {
        width[i] = layout.layout_size();
        if width[i] < width[min_width_layout] {
            min_width_layout = i;
        }

        for node_id in 0..node_count {
            let node_pos = layout.y[node_id].unwrap_or(0.0) + layout.inner_shift[node_id];
            min[i] = min[i].min(node_pos);
            max[i] = max[i].max(node_pos + ni.node_size_y[node_id]);
        }
    }

    let mut shift = [0.0; 4];
    for i in 0..no_of_layouts {
        if layouts[i].vdir == Some(VDirection::Down) {
            shift[i] = min[min_width_layout] - min[i];
        } else {
            shift[i] = max[min_width_layout] - max[i];
        }
    }

    let mut calculated = [0.0; 4];
    for node_id in 0..node_count {
        for i in 0..no_of_layouts {
            calculated[i] =
                layouts[i].y[node_id].unwrap_or(0.0) + layouts[i].inner_shift[node_id] + shift[i];
        }
        let slice = &mut calculated[..no_of_layouts];
        slice.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        if no_of_layouts >= 3 {
            balanced.y[node_id] = Some((slice[1] + slice[2]) / 2.0);
        } else if no_of_layouts > 0 {
            balanced.y[node_id] = Some(slice[no_of_layouts / 2]);
        }
        balanced.inner_shift[node_id] = 0.0;
    }

    balanced
}

fn check_order_constraint(
    bal: &BKAlignedLayout,
    ni: &NeighborhoodInformation,
    monitor: &mut dyn IElkProgressMonitor,
) -> bool {
    let mut feasible = true;

    for layer_idx in 0..ni.layer_count {
        let mut pos = f64::NEG_INFINITY;
        let mut previous: Option<usize> = None;

        for node_id in ni.layer_range(layer_idx) {
            let y_plus_inner = bal.y[node_id].unwrap_or(0.0) + bal.inner_shift[node_id];
            let top = y_plus_inner - ni.node_margin_top[node_id];
            let bottom = y_plus_inner + ni.node_size_y[node_id] + ni.node_margin_bottom[node_id];

            if top > pos && bottom > pos {
                pos = bottom;
                previous = Some(node_id);
            } else {
                feasible = false;
                if monitor.is_logging_enabled() {
                    let prev_str = previous
                        .map(|pid| node_to_string(&ni.nodes_by_id[pid]))
                        .unwrap_or_else(|| "<none>".to_string());
                    monitor.log(&format!(
                        "bk node placement breaks on {} which should have been after {}",
                        node_to_string(&ni.nodes_by_id[node_id]),
                        prev_str
                    ));
                }
                break;
            }
        }

        if !feasible {
            break;
        }
    }

    if monitor.is_logging_enabled() {
        monitor.log(&format!("{} is feasible: {}", bal, feasible));
    }

    feasible
}

fn get_classes(
    bal: &BKAlignedLayout,
    ni: &NeighborhoodInformation,
    monitor: &mut dyn IElkProgressMonitor,
) -> BTreeMap<usize, Vec<LNodeRef>> {
    let mut classes: BTreeMap<usize, Vec<LNodeRef>> = BTreeMap::new();

    if bal.vdir.is_none() {
        if monitor.is_logging_enabled() {
            monitor.log("There are no classes in a balanced layout.");
        }
        return classes;
    }

    let mut roots: HashSet<usize> = bal.root.iter().copied().collect();
    for root_id in roots.drain() {
        let sink_id = bal.sink[root_id];
        classes
            .entry(sink_id)
            .or_default()
            .push(ni.nodes_by_id[root_id].clone());
    }

    classes
}

fn format_blocks(blocks: &BTreeMap<usize, Vec<LNodeRef>>) -> String {
    let mut entries = Vec::new();
    for (root, nodes) in blocks {
        let names = nodes
            .iter()
            .map(node_to_string)
            .collect::<Vec<_>>()
            .join(", ");
        entries.push(format!("{root}:[{names}]"));
    }
    format!("{{{}}}", entries.join(", "))
}
