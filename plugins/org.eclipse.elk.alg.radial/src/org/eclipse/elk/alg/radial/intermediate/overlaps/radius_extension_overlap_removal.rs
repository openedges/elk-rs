use std::rc::Rc;

use rustc_hash::{FxHashMap, FxHashSet};

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef;

use crate::org::eclipse::elk::alg::radial::intermediate::compaction::AbstractRadiusExtensionCompaction;
use crate::org::eclipse::elk::alg::radial::intermediate::overlaps::IOverlapRemoval;
use crate::org::eclipse::elk::alg::radial::options::RadialOptions;
use crate::org::eclipse::elk::alg::radial::radial_util::RadialUtil;
use crate::org::eclipse::elk::alg::radial::sorting::IRadialSorter;

#[derive(Default)]
pub struct RadiusExtensionOverlapRemoval {
    base: AbstractRadiusExtensionCompaction,
    sorter: Option<Box<dyn IRadialSorter>>,
}

impl RadiusExtensionOverlapRemoval {
    /// `repeated_entries`: for a ring that holds a node more than once, the index of the
    /// first entry with the same node for every entry (`entry_slots`).
    #[allow(clippy::too_many_arguments)]
    fn extend(
        &mut self,
        graph: &ElkNodeRef,
        nodes: Vec<ElkNodeRef>,
        progress_monitor: &mut dyn IElkProgressMonitor,
        successor_cache: &FxHashMap<usize, Vec<ElkNodeRef>>,
        root_cx: f64,
        root_cy: f64,
        repeated_entries: Option<Vec<usize>>,
    ) {
        if nodes.is_empty() {
            return;
        }

        let n = nodes.len();
        // Extract SoA arrays — single borrow per node
        let mut xs = Vec::with_capacity(n);
        let mut ys = Vec::with_capacity(n);
        let mut ws = Vec::with_capacity(n);
        let mut hs = Vec::with_capacity(n);
        for node in &nodes {
            let mut node_mut = node.borrow_mut();
            let shape = node_mut.connectable().shape();
            xs.push(shape.x());
            ys.push(shape.y());
            ws.push(shape.width());
            hs.push(shape.height());
        }

        let old_x0 = xs[0];
        let old_y0 = ys[0];

        if progress_monitor.is_logging_enabled() {
            progress_monitor.log_graph(graph, "Before removing overlaps");
        }

        // SoA overlap removal loop — zero borrows
        let spacing = self.base.get_spacing();
        let step = self.base.get_compaction_step() as f64;
        let mut overlap_hint = 0usize;

        // Java's list holds a node once per edge from the root to it (`getSuccessors`), and
        // `contractLayer` moves such a node once for each entry.
        let repeated = repeated_entries.is_some();
        if let Some(entry_slot) = &repeated_entries {
            Self::separate_ring_with_repeated_nodes(
                entry_slot, &mut xs, &mut ys, &ws, &hs, spacing, step, root_cx, root_cy,
            );
        }

        // Analytical O(n) jump: each node moves strictly along its fixed unit ray from root
        // by `step` per iteration. Compute the exact minimum number of steps required to
        // separate all currently overlapping adjacent pairs, jump to `k_max - 2`, and finish
        // with the exact iterative check so we never overshoot. Java moves one step at a time
        // and computes the direction again from the rounded position, so the positions after
        // a jump can differ from Java's in the last bits (`TESTING.md` § 4.5).
        if !repeated
            && n >= 2
            && step > 0.0
            && AbstractRadiusExtensionCompaction::overlap_layer_soa_from(
                &xs,
                &ys,
                &ws,
                &hs,
                spacing,
                &mut overlap_hint,
            )
        {
            let mut ux = Vec::with_capacity(n);
            let mut uy = Vec::with_capacity(n);
            let mut all_finite = true;
            for i in 0..n {
                let cx = xs[i] + ws[i] / 2.0;
                let cy = ys[i] + hs[i] / 2.0;
                let dx = cx - root_cx;
                let dy = cy - root_cy;
                let len = (dx * dx + dy * dy).sqrt();
                let factor = step / len;
                let vx = dx * factor;
                let vy = dy * factor;
                if !vx.is_finite() || !vy.is_finite() {
                    all_finite = false;
                    break;
                }
                ux.push(vx);
                uy.push(vy);
            }
            if all_finite {
                #[inline]
                fn steps_to_separate_1d(a: f64, b: f64, lo: f64, hi: f64) -> usize {
                    if !(a > lo && a < hi) {
                        return 0;
                    }
                    let mut needed = if b > 0.0 {
                        (hi - a) / b
                    } else if b < 0.0 {
                        (lo - a) / b
                    } else {
                        return 10_000;
                    };
                    // The corner test also separates a pair when its left or
                    // top coordinates coincide. Do not jump past that crossing.
                    let crossing = -a / b;
                    if crossing > 0.0 {
                        needed = needed.min(crossing);
                    }
                    if needed.is_nan() || needed <= 0.0 {
                        0
                    } else if !needed.is_finite() || needed >= 10_000.0 {
                        10_000
                    } else {
                        needed.ceil() as usize
                    }
                }

                let half_s = spacing / 2.0;
                let mut k_max = 0usize;
                for i in 0..n {
                    let j = if i + 1 < n { i + 1 } else { 0 };
                    // Gate on the exact overlap_layer_soa_from predicate so non-overlapping
                    // pairs never contribute to k_max (even under 1-ULP boundary rounding).
                    let x1 = xs[i] - half_s;
                    let y1 = ys[i] - half_s;
                    let w1 = ws[i] + spacing;
                    let h1 = hs[i] + spacing;
                    let x2 = xs[j] - half_s;
                    let y2 = ys[j] - half_s;
                    let w2 = ws[j] + spacing;
                    let h2 = hs[j] + spacing;
                    if !AbstractRadiusExtensionCompaction::overlap_bounds(
                        (x1, y1, w1, h1),
                        (x2, y2, w2, h2),
                    ) {
                        continue;
                    }
                    // x1 < x2 + w2  <=>  xs[i] - xs[j] < +(ws[j] + spacing)
                    // x2 < x1 + w1  <=>  xs[i] - xs[j] > -(ws[i] + spacing)
                    let kx = steps_to_separate_1d(
                        xs[i] - xs[j],
                        ux[i] - ux[j],
                        -(ws[i] + spacing),
                        ws[j] + spacing,
                    );
                    if kx == 0 {
                        continue;
                    }
                    let ky = steps_to_separate_1d(
                        ys[i] - ys[j],
                        uy[i] - uy[j],
                        -(hs[i] + spacing),
                        hs[j] + spacing,
                    );
                    if ky == 0 {
                        continue;
                    }
                    let k_pair = kx.min(ky);
                    if k_pair > k_max {
                        k_max = k_pair;
                    }
                }

                let k_jump = k_max.min(10_000).saturating_sub(2);
                if k_jump >= 4 {
                    let kf = k_jump as f64;
                    for i in 0..n {
                        xs[i] += kf * ux[i];
                        ys[i] += kf * uy[i];
                    }
                }
            }
        }

        while !repeated
            && AbstractRadiusExtensionCompaction::overlap_layer_soa_from(
                &xs,
                &ys,
                &ws,
                &hs,
                spacing,
                &mut overlap_hint,
            )
        {
            // Java `while (overlapLayer(nodes)) contractLayer(nodes, false)` has no limit: a
            // large ring needs more than 10,000 steps, and a limit left its nodes overlapping.
            AbstractRadiusExtensionCompaction::contract_layer_soa(
                root_cx, root_cy, &mut xs, &mut ys, &ws, &hs, step, false,
            );
        }

        // Write back positions — single borrow per node
        for (i, node) in nodes.iter().enumerate() {
            let mut node_mut = node.borrow_mut();
            let shape = node_mut.connectable().shape();
            shape.set_x(xs[i]);
            shape.set_y(ys[i]);
        }

        if progress_monitor.is_logging_enabled() {
            progress_monitor.log_graph(graph, "After removing overlaps");
        }

        // Compute moved distance from SoA arrays directly
        let moved_x = xs[0] - old_x0;
        let moved_y = ys[0] - old_y0;
        let moved_distance = (moved_x * moved_x + moved_y * moved_y).sqrt();

        // Use cached successor lookup instead of full edge traversal
        let next_level_nodes = get_next_level_cached(&nodes, successor_cache);
        if !next_level_nodes.is_empty() {
            // Batch move: extract child positions, compute new positions, write back
            let cn = next_level_nodes.len();
            let mut cxs = Vec::with_capacity(cn);
            let mut cys = Vec::with_capacity(cn);
            let mut cws = Vec::with_capacity(cn);
            let mut chs = Vec::with_capacity(cn);
            for node in &next_level_nodes {
                let mut node_mut = node.borrow_mut();
                let shape = node_mut.connectable().shape();
                cxs.push(shape.x());
                cys.push(shape.y());
                cws.push(shape.width());
                chs.push(shape.height());
            }
            for i in 0..cn {
                let cx = cxs[i] + cws[i] / 2.0;
                let cy = cys[i] + chs[i] / 2.0;
                let dx = cx - root_cx;
                let dy = cy - root_cy;
                let length = (dx * dx + dy * dy).sqrt();
                let ux = dx / length;
                let uy = dy / length;
                cxs[i] += ux * moved_distance;
                cys[i] += uy * moved_distance;
            }
            for (i, node) in next_level_nodes.iter().enumerate() {
                let mut node_mut = node.borrow_mut();
                let shape = node_mut.connectable().shape();
                shape.set_x(cxs[i]);
                shape.set_y(cys[i]);
            }
            if progress_monitor.is_logging_enabled() {
                progress_monitor.log_graph(graph, "Child movement 1");
            }
        }

        // Java `sorter.sort(new ArrayList<>(nextLevelNodes))` sorts a copy and drops it (only
        // its side effects remain, the ids that the first sort gives); the next ring keeps the
        // order of the set.
        if let Some(sorter) = self.sorter.as_mut() {
            let mut sorted = next_level_nodes.clone();
            sorter.sort(&mut sorted);
        }
        // The next ring is a set in Java as here, so it holds every node once.
        self.extend(
            graph,
            next_level_nodes,
            progress_monitor,
            successor_cache,
            root_cx,
            root_cy,
            None,
        );
    }
}

impl RadiusExtensionOverlapRemoval {
    /// For every entry of the ring, the index of the first entry with the same node.
    fn entry_slots(nodes: &[ElkNodeRef]) -> Vec<usize> {
        let mut first_entry: FxHashMap<usize, usize> = FxHashMap::default();
        nodes
            .iter()
            .enumerate()
            .map(|(i, node)| *first_entry.entry(Rc::as_ptr(node) as usize).or_insert(i))
            .collect()
    }

    /// Java `while (overlapLayer(nodes)) contractLayer(nodes, false)` for a ring that holds a
    /// node more than once. The entries of a node share its position: each entry moves the node
    /// by one step from where the entry before left it. Leaves the final position in every entry.
    #[allow(clippy::too_many_arguments)]
    fn separate_ring_with_repeated_nodes(
        entry_slot: &[usize],
        xs: &mut [f64],
        ys: &mut [f64],
        ws: &[f64],
        hs: &[f64],
        spacing: f64,
        step: f64,
        root_cx: f64,
        root_cy: f64,
    ) {
        let n = entry_slot.len();
        let half_s = spacing / 2.0;
        let bounds = |xs: &[f64], ys: &[f64], slot: usize| {
            (
                xs[slot] - half_s,
                ys[slot] - half_s,
                ws[slot] + spacing,
                hs[slot] + spacing,
            )
        };
        let overlapping = |xs: &[f64], ys: &[f64]| {
            n >= 2
                && (0..n).any(|i| {
                    let next = entry_slot[if i + 1 < n { i + 1 } else { 0 }];
                    AbstractRadiusExtensionCompaction::overlap_bounds(
                        bounds(xs, ys, entry_slot[i]),
                        bounds(xs, ys, next),
                    )
                })
        };
        while overlapping(xs, ys) {
            for &slot in entry_slot {
                AbstractRadiusExtensionCompaction::contract_node_soa(
                    root_cx,
                    root_cy,
                    &mut xs[slot],
                    &mut ys[slot],
                    ws[slot],
                    hs[slot],
                    step,
                    false,
                );
            }
        }
        for (i, &slot) in entry_slot.iter().enumerate() {
            xs[i] = xs[slot];
            ys[i] = ys[slot];
        }
    }
}

impl IOverlapRemoval for RadiusExtensionOverlapRemoval {
    fn remove_overlaps(
        &mut self,
        graph: &ElkNodeRef,
        progress_monitor: &mut dyn IElkProgressMonitor,
    ) {
        let root = RadialUtil::root_from_graph(graph);
        let Some(root) = root else {
            return;
        };
        // Batch graph property reads in a single borrow
        let (sorter_opt, spacing) = {
            let mut graph_mut = graph.borrow_mut();
            let props = graph_mut
                .connectable()
                .shape()
                .graph_element()
                .properties_mut();
            (
                props.get_property(RadialOptions::SORTER),
                props.get_property(CoreOptions::SPACING_NODE_NODE).unwrap_or(0.0),
            )
        };
        self.sorter = sorter_opt.unwrap_or_default().create();
        self.base.set_spacing(spacing);

        // Reuse successor cache built during P1 placement when available.
        let successor_cache = RadialUtil::take_cached_successors(&root)
            .unwrap_or_else(|| RadialUtil::build_successor_cache_fx(&root));

        // Pre-compute root center once
        let (root_cx, root_cy) = {
            let mut root_mut = root.borrow_mut();
            let shape = root_mut.connectable().shape();
            (
                shape.x() + shape.width() / 2.0,
                shape.y() + shape.height() / 2.0,
            )
        };

        // Use cached successors for initial level
        let successors = successor_cache
            .get(&(Rc::as_ptr(&root) as usize))
            .cloned()
            .unwrap_or_default();
        // Only the first ring is a list (`RadialUtil.getSuccessors` of the root): it holds a
        // child once for every edge from the root to it.
        let entry_slots = Self::entry_slots(&successors);
        let repeated_entries = entry_slots
            .iter()
            .enumerate()
            .any(|(i, &slot)| slot != i)
            .then_some(entry_slots);
        self.extend(
            graph,
            successors,
            progress_monitor,
            &successor_cache,
            root_cx,
            root_cy,
            repeated_entries,
        );
    }
}

impl ILayoutProcessor<ElkNodeRef> for RadiusExtensionOverlapRemoval {
    fn process(&mut self, graph: &mut ElkNodeRef, progress_monitor: &mut dyn IElkProgressMonitor) {
        progress_monitor.begin("Remove overlaps", 1.0);
        if progress_monitor.is_logging_enabled() {
            progress_monitor.log_graph(graph, "Before");
        }
        self.remove_overlaps(graph, progress_monitor);
        if progress_monitor.is_logging_enabled() {
            progress_monitor.log_graph(graph, "After");
        }
    }
}

/// Cached next-level lookup using pre-built successor cache.
fn get_next_level_cached(
    nodes: &[ElkNodeRef],
    cache: &FxHashMap<usize, Vec<ElkNodeRef>>,
) -> Vec<ElkNodeRef> {
    let mut successors = Vec::new();
    let mut seen = FxHashSet::default();
    for node in nodes {
        let key = Rc::as_ptr(node) as usize;
        if let Some(children) = cache.get(&key) {
            for child in children {
                let child_key = Rc::as_ptr(child) as usize;
                if seen.insert(child_key) {
                    successors.push(child.clone());
                }
            }
        }
    }
    successors
}
