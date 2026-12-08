use std::rc::Rc;

use rustc_hash::{FxHashMap, FxHashSet};

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;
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

        // Analytical O(n) jump: each node moves along its ray from the root by `step` per round.
        // Estimate the rounds until every overlapping adjacent pair separates, jump to two rounds
        // before (at most `FIRST_JUMP_ROUNDS`), and finish with the exact iterative check so we
        // never overshoot. Java moves one step at a time and computes the direction again from
        // the rounded position, so the positions after a jump can differ from Java's in the last
        // bits (`TESTING.md` § 4.5). Where the rounds left would move more than
        // `ROUND_BY_ROUND_MOVES` nodes, the next estimate jumps over all of them.
        let round_by_round = Self::round_by_round_rounds(n);
        let mut until_estimate = 0;
        let mut first_estimate = true;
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
            if until_estimate == 0 && step > 0.0 {
                let velocity: Vec<(usize, f64, f64)> = (0..n)
                    .map(|i| Self::velocity(&xs, &ys, &ws, &hs, (root_cx, root_cy), step, i, 1.0))
                    .collect();
                let pairs = (0..n).map(|i| (i, if i + 1 < n { i + 1 } else { 0 }));
                let k_jump = Self::rounds_to_jump(&xs, &ys, &ws, &hs, spacing, &velocity, pairs);
                let jump = if k_jump > round_by_round {
                    k_jump
                } else if first_estimate && k_jump >= 4 {
                    k_jump.min(FIRST_JUMP_ROUNDS)
                } else {
                    0
                };
                first_estimate = false;
                if jump > 0 {
                    Self::jump(jump, velocity.into_iter(), &mut xs, &mut ys);
                    until_estimate = ROUNDS_AFTER_JUMP;
                    continue;
                }
                until_estimate = round_by_round;
            }
            // Java `while (overlapLayer(nodes)) contractLayer(nodes, false)` has no limit: a
            // large ring needs more than 10,000 steps, and a limit left its nodes overlapping.
            let i = overlap_hint;
            let j = if i + 1 < n { i + 1 } else { 0 };
            let before = [xs[i], ys[i], xs[j], ys[j]];
            AbstractRadiusExtensionCompaction::contract_layer_soa(
                root_cx, root_cy, &mut xs, &mut ys, &ws, &hs, step, false,
            );
            Self::check_moved(before == [xs[i], ys[i], xs[j], ys[j]]);
            until_estimate = until_estimate.saturating_sub(1);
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
        ensure_sufficient_stack(|| {
            self.extend(
                graph,
                next_level_nodes,
                progress_monitor,
                successor_cache,
                root_cx,
                root_cy,
                None,
            )
        });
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
        let consecutive = |i: usize| (entry_slot[i], entry_slot[if i + 1 < n { i + 1 } else { 0 }]);
        let overlapping_pair = |xs: &[f64], ys: &[f64]| {
            if n < 2 {
                return None;
            }
            (0..n).map(consecutive).find(|&(a, b)| {
                AbstractRadiusExtensionCompaction::overlap_bounds(
                    bounds(xs, ys, a),
                    bounds(xs, ys, b),
                )
            })
        };

        // A node moves once per entry in a round.
        let mut moves = vec![0.0_f64; n];
        for &slot in entry_slot {
            moves[slot] += 1.0;
        }
        // The nodes move one round at a time like in Java, so that the positions keep every bit
        // of Java's, unless the rounds left would move more than `ROUND_BY_ROUND_MOVES` nodes.
        let round_by_round = Self::round_by_round_rounds(n);
        let mut until_estimate = 0;
        while let Some((a, b)) = overlapping_pair(xs, ys) {
            if until_estimate == 0 && step > 0.0 {
                let velocity: Vec<(usize, f64, f64)> = (0..n)
                    .map(|slot| {
                        let root = (root_cx, root_cy);
                        Self::velocity(xs, ys, ws, hs, root, step, slot, moves[slot])
                    })
                    .collect();
                let pairs = (0..n).map(consecutive);
                let k_jump = Self::rounds_to_jump(xs, ys, ws, hs, spacing, &velocity, pairs);
                if k_jump > round_by_round {
                    let slots = velocity
                        .into_iter()
                        .filter(|&(slot, _, _)| moves[slot] > 0.0);
                    Self::jump(k_jump, slots, xs, ys);
                    until_estimate = ROUNDS_AFTER_JUMP;
                    continue;
                }
                until_estimate = round_by_round;
            }
            let before = [xs[a], ys[a], xs[b], ys[b]];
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
            Self::check_moved(before == [xs[a], ys[a], xs[b], ys[b]]);
            until_estimate = until_estimate.saturating_sub(1);
        }
        for (i, &slot) in entry_slot.iter().enumerate() {
            xs[i] = xs[slot];
            ys[i] = ys[slot];
        }
    }

    /// Rounds of `contractLayer` until the overlapping nodes in slots `a` and `b` separate when
    /// each moves by its `(vx, vy)` per round: 0 when they do not overlap, infinity when they
    /// never separate. Rounding aside, a node moves along the same ray in every round.
    fn rounds_to_separate(
        xs: &[f64],
        ys: &[f64],
        ws: &[f64],
        hs: &[f64],
        spacing: f64,
        (a, vxa, vya): (usize, f64, f64),
        (b, vxb, vyb): (usize, f64, f64),
    ) -> f64 {
        let half_s = spacing / 2.0;
        // Gate on the exact overlap test, so that a pair that does not overlap never counts,
        // even under 1-ULP rounding at the boundary. A node at the centre of the root moves to
        // NaN and stops overlapping.
        if !AbstractRadiusExtensionCompaction::overlap_bounds(
            (
                xs[a] - half_s,
                ys[a] - half_s,
                ws[a] + spacing,
                hs[a] + spacing,
            ),
            (
                xs[b] - half_s,
                ys[b] - half_s,
                ws[b] + spacing,
                hs[b] + spacing,
            ),
        ) || ![vxa, vya, vxb, vyb].iter().all(|v| v.is_finite())
        {
            return 0.0;
        }
        // x1 < x2 + w2  <=>  xs[a] - xs[b] < +(ws[b] + spacing)
        // x2 < x1 + w1  <=>  xs[a] - xs[b] > -(ws[a] + spacing)
        let kx = rounds_to_separate_1d(
            xs[a] - xs[b],
            vxa - vxb,
            -(ws[a] + spacing),
            ws[b] + spacing,
        );
        let ky = rounds_to_separate_1d(
            ys[a] - ys[b],
            vya - vyb,
            -(hs[a] + spacing),
            hs[b] + spacing,
        );
        if kx == 0.0 || ky == 0.0 {
            0.0
        } else {
            kx.min(ky)
        }
    }

    /// Rounds of a ring of `entries` entries that move `ROUND_BY_ROUND_MOVES` nodes.
    fn round_by_round_rounds(entries: usize) -> usize {
        (ROUND_BY_ROUND_MOVES / entries.max(1)).max(ROUNDS_AFTER_JUMP)
    }

    /// `(slot, vx, vy)`: how far a round moves the node in `slot`, `moves` steps along the ray
    /// from the centre of the root through its centre.
    #[allow(clippy::too_many_arguments)]
    fn velocity(
        xs: &[f64],
        ys: &[f64],
        ws: &[f64],
        hs: &[f64],
        (root_cx, root_cy): (f64, f64),
        step: f64,
        slot: usize,
        moves: f64,
    ) -> (usize, f64, f64) {
        let dx = xs[slot] + ws[slot] / 2.0 - root_cx;
        let dy = ys[slot] + hs[slot] / 2.0 - root_cy;
        let factor = step / (dx * dx + dy * dy).sqrt() * moves;
        (slot, dx * factor, dy * factor)
    }

    /// Rounds to move at once: two fewer than the estimate of the rounds until every overlapping
    /// pair of `pairs` separates, a pair with a node whose step is not finite left out. Fails for
    /// a pair that never separates.
    fn rounds_to_jump(
        xs: &[f64],
        ys: &[f64],
        ws: &[f64],
        hs: &[f64],
        spacing: f64,
        velocity: &[(usize, f64, f64)],
        pairs: impl Iterator<Item = (usize, usize)>,
    ) -> usize {
        let rounds = pairs
            .map(|(a, b)| {
                Self::rounds_to_separate(xs, ys, ws, hs, spacing, velocity[a], velocity[b])
            })
            .fold(0.0_f64, f64::max);
        Self::check_separable(rounds);
        // `as` saturates a huge estimate. Where adding a step no longer changes the coordinates,
        // the round after the jump fails.
        (rounds.ceil() as usize).saturating_sub(2)
    }

    /// Moves each `(slot, vx, vy)` by `rounds` rounds at once, a node whose step is not finite
    /// excepted: the next round moves it like Java does.
    fn jump(
        rounds: usize,
        velocities: impl Iterator<Item = (usize, f64, f64)>,
        xs: &mut [f64],
        ys: &mut [f64],
    ) {
        let rounds = rounds as f64;
        for (slot, vx, vy) in velocities {
            if vx.is_finite() && vy.is_finite() {
                xs[slot] += rounds * vx;
                ys[slot] += rounds * vy;
            }
        }
    }

    /// Fails when overlapping nodes never separate: Java
    /// `while (overlapLayer(nodes)) contractLayer(nodes, false)` does not end for them.
    fn check_separable(rounds: f64) {
        if rounds == f64::INFINITY {
            panic!("{SAME_RAY_MESSAGE}");
        }
    }

    /// Fails when a round left the overlapping pair where it was: every later round leaves it
    /// there too, and Java does not end.
    fn check_moved(unmoved: bool) {
        if unmoved {
            panic!("{UNMOVED_MESSAGE}");
        }
    }
}

/// The most rounds that the first estimate of a ring without repeated nodes jumps over, unless the
/// rounds left move more than `ROUND_BY_ROUND_MOVES` nodes. Within it, the positions differ from
/// Java's in no more than the last bits.
const FIRST_JUMP_ROUNDS: usize = 9_998;

/// Node moves that the overlap removal makes one round at a time like Java between two estimates
/// of the rounds left (a fraction of a second). Where the rounds left move more nodes, it jumps
/// over them: there, Java takes seconds or does not end. Java's own rounding builds up over such
/// rounds, so the positions differ from Java's by more than the last bits, but as much as after
/// the first jump followed by one round at a time (up to `3e-8` of the coordinate for a ring of
/// three nodes next to a sibling of size `3e8` to `1e10`). A pair can overlap again after the
/// estimated round (its left or top coordinates cross there), so the rounds left are estimated
/// again `ROUNDS_AFTER_JUMP` rounds after a jump.
const ROUND_BY_ROUND_MOVES: usize = 100_000_000;

/// Rounds after a jump until the next estimate.
const ROUNDS_AFTER_JUMP: usize = 4;

const SAME_RAY_MESSAGE: &str = "org.eclipse.elk.core.UnsupportedGraphException: The radial overlap removal cannot separate overlapping nodes of a ring because they move outwards together.";

const UNMOVED_MESSAGE: &str = "org.eclipse.elk.core.UnsupportedGraphException: The radial overlap removal cannot separate overlapping nodes of a ring because a step outwards no longer changes their coordinates.";

/// Rounds until the 1-D offset `a`, which changes by `b` per round, leaves the open interval
/// `(lo, hi)`: 0 when it is not inside, infinity when it does not change.
#[inline]
fn rounds_to_separate_1d(a: f64, b: f64, lo: f64, hi: f64) -> f64 {
    if !(a > lo && a < hi) {
        return 0.0;
    }
    let mut needed = if b > 0.0 {
        (hi - a) / b
    } else if b < 0.0 {
        (lo - a) / b
    } else {
        return f64::INFINITY;
    };
    // The corner test also separates a pair when its left or top coordinates coincide. Do not
    // jump past that crossing.
    let crossing = -a / b;
    if crossing > 0.0 {
        needed = needed.min(crossing);
    }
    if needed.is_nan() || needed <= 0.0 {
        0.0
    } else {
        needed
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
