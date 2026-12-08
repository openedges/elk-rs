use std::f64::consts::PI;
use std::rc::Rc;

use rustc_hash::FxHashMap;

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_phase::ILayoutPhase;
use org_eclipse_elk_core::org::eclipse::elk::core::alg::layout_processor_configuration::LayoutProcessorConfiguration;
use org_eclipse_elk_core::org::eclipse::elk::core::util::java_trig::java_sin_cos;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef;

use crate::org::eclipse::elk::alg::radial::intermediate::optimization::IEvaluation;
use crate::org::eclipse::elk::alg::radial::options::{AnnulusWedgeCriteria, RadialOptions};
use crate::org::eclipse::elk::alg::radial::radial_layout_phases::RadialLayoutPhases;
use crate::org::eclipse::elk::alg::radial::radial_util::RadialUtil;
use crate::org::eclipse::elk::alg::radial::sorting::IRadialSorter;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;

const CIRCLE_DEGREES: i32 = 360;
const DEGREE_TO_RAD: f64 = PI / 180.0;

pub struct EadesRadial;

/// SoA for radial layout — pre-extracts node sizes to avoid repeated borrows in position_nodes.
struct RadialSoA {
    nodes: Vec<ElkNodeRef>,
    /// node_key → index mapping
    key_to_idx: FxHashMap<usize, usize>,
    /// Half-width per node (width / 2.0)
    half_w: Vec<f64>,
    /// Half-height per node (height / 2.0)
    half_h: Vec<f64>,
    /// Wedge space required per node
    wedge_space: Vec<f64>,
}

impl RadialSoA {
    /// Build SoA from tree caches — one borrow per node to extract sizes.
    fn build(
        root: &ElkNodeRef,
        successor_cache: &FxHashMap<usize, Vec<ElkNodeRef>>,
        wedge_cache: &FxHashMap<usize, f64>,
    ) -> Self {
        // BFS to discover all nodes
        let mut nodes: Vec<ElkNodeRef> = Vec::new();
        let mut key_to_idx: FxHashMap<usize, usize> = FxHashMap::default();
        let mut queue: std::collections::VecDeque<ElkNodeRef> = std::collections::VecDeque::new();

        let root_key = Rc::as_ptr(root) as usize;
        key_to_idx.insert(root_key, 0);
        nodes.push(root.clone());
        queue.push_back(root.clone());

        while let Some(node) = queue.pop_front() {
            let nk = Rc::as_ptr(&node) as usize;
            if let Some(succs) = successor_cache.get(&nk) {
                for child in succs {
                    let ck = Rc::as_ptr(child) as usize;
                    if let std::collections::hash_map::Entry::Vacant(e) = key_to_idx.entry(ck) {
                        e.insert(nodes.len());
                        nodes.push(child.clone());
                        queue.push_back(child.clone());
                    }
                }
            }
        }

        let n = nodes.len();
        let mut half_w = vec![0.0; n];
        let mut half_h = vec![0.0; n];
        let mut wedge_space = vec![1.0; n];

        for (i, node) in nodes.iter().enumerate() {
            // Single borrow to extract sizes
            let mut node_mut = node.borrow_mut();
            let shape = node_mut.connectable().shape();
            half_w[i] = shape.width() / 2.0;
            half_h[i] = shape.height() / 2.0;
            drop(node_mut);

            let nk = Rc::as_ptr(node) as usize;
            if let Some(&space) = wedge_cache.get(&nk) {
                wedge_space[i] = space;
            }
        }

        RadialSoA {
            nodes,
            key_to_idx,
            half_w,
            half_h,
            wedge_space,
        }
    }

    /// Set position for a node using pre-extracted sizes (single borrow for set_location).
    #[inline]
    fn center_node(&self, idx: usize, x_pos: f64, y_pos: f64) {
        let mut node_mut = self.nodes[idx].borrow_mut();
        let shape = node_mut.connectable().shape();
        shape.set_location(x_pos - self.half_w[idx], y_pos - self.half_h[idx]);
    }
}

impl EadesRadial {
    pub fn new() -> Self {
        EadesRadial
    }

    fn translate(
        root: &ElkNodeRef,
        radius: f64,
        sorter: &mut Option<Box<dyn IRadialSorter>>,
        wedge_criteria: AnnulusWedgeCriteria,
        optimizer: Option<&dyn IEvaluation>,
    ) {
        // Pre-compute successors and wedge space in one traversal of the tree.
        let (successor_cache, wedge_cache) = RadialUtil::build_tree_caches_fx(root, wedge_criteria);

        // Build SoA for size data
        let soa = RadialSoA::build(root, &successor_cache, &wedge_cache);

        let mut optimal_offset = 0.0;
        let mut optimal_value = f64::MAX;

        if let Some(optimizer) = optimizer {
            for i in 0..CIRCLE_DEGREES {
                let offset = f64::from(i) * DEGREE_TO_RAD;
                Self::position_nodes_soa(
                    &soa,
                    0,
                    root,
                    radius,
                    sorter,
                    &successor_cache,
                    0.0,
                    0.0,
                    2.0 * PI,
                    offset,
                );
                let translated_value = optimizer.evaluate(root);
                if translated_value < optimal_value {
                    optimal_offset = offset;
                    optimal_value = translated_value;
                }
            }
        }
        Self::position_nodes_soa(
            &soa,
            0,
            root,
            radius,
            sorter,
            &successor_cache,
            0.0,
            0.0,
            2.0 * PI,
            optimal_offset,
        );
        RadialUtil::store_cached_successors(root, successor_cache);
    }

    #[allow(clippy::too_many_arguments)]
    fn position_nodes_soa(
        soa: &RadialSoA,
        idx: usize,
        root: &ElkNodeRef,
        radius: f64,
        sorter: &mut Option<Box<dyn IRadialSorter>>,
        successor_cache: &FxHashMap<usize, Vec<ElkNodeRef>>,
        current_radius: f64,
        min_alpha: f64,
        max_alpha: f64,
        optimal_offset: f64,
    ) {
        let alpha_point = (min_alpha + max_alpha) / 2.0 + optimal_offset;

        // Java `Math.cos`/`Math.sin`: the optimizer keeps the first of several rotations with
        // the same value, so the last bit of the positions decides the layout.
        let (sin, cos) = java_sin_cos(alpha_point);
        let x_pos = current_radius * cos;
        let y_pos = current_radius * sin;

        soa.center_node(idx, x_pos, y_pos);

        let wedge_space = soa.wedge_space[idx];

        // Keep Java's evaluation order. For a positive radius, acos returns NaN
        // and each successor keeps its share of the assigned wedge.
        #[allow(clippy::eq_op)]
        let tau = 2.0 * (current_radius / current_radius + radius).acos();
        let (s, mut alpha) = if tau < max_alpha - min_alpha {
            (tau / wedge_space, (min_alpha + max_alpha - tau) / 2.0)
        } else {
            ((max_alpha - min_alpha) / wedge_space, min_alpha)
        };

        // Get successor ElkNodeRefs for sorting (sorter needs actual refs)
        let node = &soa.nodes[idx];
        let node_key = Rc::as_ptr(node) as usize;
        let mut successors = successor_cache
            .get(&node_key)
            .cloned()
            .unwrap_or_else(|| RadialUtil::get_successors(node));

        if let Some(sorter) = sorter.as_mut() {
            sorter.sort_for_parent(&mut successors, node, root, current_radius == 0.0);
        }

        for child in &successors {
            let child_key = Rc::as_ptr(child) as usize;
            let child_idx = match soa.key_to_idx.get(&child_key) {
                Some(&ci) => ci,
                None => continue,
            };
            let child_wedge = s * soa.wedge_space[child_idx];

            ensure_sufficient_stack(|| {
                Self::position_nodes_soa(
                    soa,
                    child_idx,
                    root,
                    radius,
                    sorter,
                    successor_cache,
                    current_radius + radius,
                    alpha,
                    alpha + child_wedge,
                    optimal_offset,
                )
            });
            alpha += child_wedge;
        }
    }
}

impl Default for EadesRadial {
    fn default() -> Self {
        Self::new()
    }
}

impl ILayoutPhase<RadialLayoutPhases, ElkNodeRef> for EadesRadial {
    fn process(&mut self, graph: &mut ElkNodeRef, progress_monitor: &mut dyn IElkProgressMonitor) {
        progress_monitor.begin("Eades radial", 1.0);
        if progress_monitor.is_logging_enabled() {
            progress_monitor.log_graph(graph, "After");
        }

        let root = RadialUtil::root_from_graph(graph);
        let Some(root) = root else {
            return;
        };

        // Batch all graph property reads in a single borrow
        let (radius, sorter_opt, wedge_opt, optim_opt) = {
            let mut graph_mut = graph.borrow_mut();
            let props = graph_mut
                .connectable()
                .shape()
                .graph_element()
                .properties_mut();
            (
                props.get_property(RadialOptions::RADIUS).unwrap_or(0.0),
                props.get_property(RadialOptions::SORTER),
                props.get_property(RadialOptions::WEDGE_CRITERIA),
                props.get_property(RadialOptions::OPTIMIZATION_CRITERIA),
            )
        };
        let mut sorter = sorter_opt.unwrap_or_default().create();
        let wedge_criteria = wedge_opt.unwrap_or_default();
        let optimizer = optim_opt.unwrap_or_default().create();

        Self::translate(
            &root,
            radius,
            &mut sorter,
            wedge_criteria,
            optimizer.as_deref(),
        );

        if progress_monitor.is_logging_enabled() {
            progress_monitor.log_graph(graph, "After");
        }
        progress_monitor.done();
    }

    fn get_layout_processor_configuration(
        &self,
        _graph: &ElkNodeRef,
    ) -> Option<LayoutProcessorConfiguration<RadialLayoutPhases, ElkNodeRef>> {
        None
    }
}
