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
                    let one_step = |_| 1.0;
                    Self::jump(
                        jump,
                        velocity.into_iter(),
                        one_step,
                        &mut xs,
                        &mut ys,
                        &ws,
                        &hs,
                    );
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
                    Self::jump(k_jump, slots, |slot| moves[slot], xs, ys, ws, hs);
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
    ///
    /// A coordinate that a step no longer changes is frozen and moves by 0: Java adds the step to
    /// the coordinate one round at a time, so a share of the step below the rounding of the
    /// coordinate is lost in every round, and the share only gets smaller as the node moves
    /// outwards. Without this, the estimate would add up such shares over billions of rounds and
    /// separate two nodes that Java never separates (two nodes of a ring on nearly one ray).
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
        let unit = step / (dx * dx + dy * dy).sqrt();
        let factor = unit * moves;
        // Only a share of a step near the rounding of a coordinate can be lost: the steps are
        // tried for such a coordinate only.
        let near_x = near_rounding(xs[slot], ws[slot], dx * unit);
        let near_y = near_rounding(ys[slot], hs[slot], dy * unit);
        let (frozen_x, frozen_y) = if near_x || near_y {
            let (frozen_x, frozen_y) = Self::frozen_coordinates(
                xs[slot], ys[slot], ws[slot], hs[slot], root_cx, root_cy, step,
            );
            (near_x && frozen_x, near_y && frozen_y)
        } else {
            (false, false)
        };
        let vx = if frozen_x { 0.0 } else { dx * factor };
        let vy = if frozen_y { 0.0 } else { dy * factor };
        (slot, vx, vy)
    }

    /// Whether Java's steps no longer change the x and the y coordinate of a node at `(x, y)`. The
    /// first step can still change a coordinate through the rounding of the centre (`x + w / 2`
    /// and back), so this looks at the `FROZEN_STEPS` steps after it: a coordinate is frozen when
    /// none of them changes it. A share of a step near half the rounding of the coordinate can
    /// leave it unchanged in one step and change it in the next (rounding to even).
    #[allow(clippy::too_many_arguments)]
    fn frozen_coordinates(
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        root_cx: f64,
        root_cy: f64,
        step: f64,
    ) -> (bool, bool) {
        let (mut x, mut y) = (x, y);
        AbstractRadiusExtensionCompaction::contract_node_soa(
            root_cx, root_cy, &mut x, &mut y, w, h, step, false,
        );
        let (mut frozen_x, mut frozen_y) = (true, true);
        for _ in 0..FROZEN_STEPS {
            let (before_x, before_y) = (x, y);
            AbstractRadiusExtensionCompaction::contract_node_soa(
                root_cx, root_cy, &mut x, &mut y, w, h, step, false,
            );
            frozen_x &= x == before_x;
            frozen_y &= y == before_y;
        }
        (frozen_x, frozen_y)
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
        let mut rounds = 0.0_f64;
        for (a, b) in pairs {
            let pair_rounds =
                Self::rounds_to_separate(xs, ys, ws, hs, spacing, velocity[a], velocity[b]);
            if pair_rounds > 0.0 {
                Self::check_relative_motion(velocity[a], velocity[b]);
            }
            rounds = rounds.max(pair_rounds);
        }
        Self::check_separable(rounds);
        // `as` saturates a huge estimate. Where adding a step no longer changes the coordinates,
        // the round after the jump fails.
        (rounds.ceil() as usize).saturating_sub(2)
    }

    /// Fails for two nodes of an overlapping pair that move by the same vector in every round.
    fn check_relative_motion((_, vxa, vya): (usize, f64, f64), (_, vxb, vyb): (usize, f64, f64)) {
        if vxa == vxb && vya == vyb {
            // Both frozen in both coordinates: no step moves them.
            Self::check_moved(vxa == 0.0 && vya == 0.0);
            panic!("{SAME_RAY_MESSAGE}");
        }
    }

    /// Moves each `(slot, vx, vy)` by `rounds` rounds at once, a node whose step is not finite
    /// excepted: the next round moves it like Java does. `steps` gives the steps of a node in a
    /// round. A coordinate stops where it freezes (`rounds_until_frozen`): Java's steps no longer
    /// change it from there.
    fn jump(
        rounds: usize,
        velocities: impl Iterator<Item = (usize, f64, f64)>,
        steps: impl Fn(usize) -> f64,
        xs: &mut [f64],
        ys: &mut [f64],
        ws: &[f64],
        hs: &[f64],
    ) {
        let rounds = rounds as f64;
        for (slot, vx, vy) in velocities {
            if vx.is_finite() && vy.is_finite() {
                let steps = steps(slot);
                let (x, y) = (xs[slot], ys[slot]);
                xs[slot] += jump_rounds(rounds, x, x + ws[slot] / 2.0, vx, steps) * vx;
                ys[slot] += jump_rounds(rounds, y, y + hs[slot] / 2.0, vy, steps) * vy;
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

/// The steps after the first one that must all leave a coordinate unchanged for it to count as
/// frozen (`RadiusExtensionOverlapRemoval::frozen_coordinates`).
const FROZEN_STEPS: usize = 3;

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

/// Whether a step of `share` can leave a coordinate `corner`, of a node of size `size`, unchanged.
/// The rounding unit of the corner and of the centre (`corner + size / 2`) is at most their
/// magnitude times `f64::EPSILON`: a share of more than four of them changes the coordinate in
/// every step, with the rounding of the centre and back.
fn near_rounding(corner: f64, size: f64, share: f64) -> bool {
    share.abs() <= 4.0 * f64::EPSILON * corner.abs().max((corner + size / 2.0).abs())
}

/// The rounds of a jump of `rounds` rounds that a coordinate moves (`rounds_until_frozen`). The
/// magnitude where it freezes is more than its share of a step times `2^53`: a coordinate that
/// stays below half of that in the jump moves all the rounds.
fn jump_rounds(rounds: f64, corner: f64, centre: f64, v: f64, steps: f64) -> f64 {
    let farthest = corner.abs().max(centre.abs()) + rounds * v.abs();
    if farthest < (v / steps).abs() * TWO_POW_52 {
        return rounds;
    }
    rounds.min(rounds_until_frozen(corner, centre, v, steps))
}

/// `2^52`.
const TWO_POW_52: f64 = 4_503_599_627_370_496.0;

/// Rounds until a coordinate that moves by `v` per round, in `steps` equal steps, freezes: a step
/// leaves a corner coordinate `corner` (`x`) and the centre `centre` (`x + w / 2`) unchanged once
/// half the rounding unit of one of them exceeds the step, which holds from the magnitude
/// `2^(p + 54)` on, for `2^p <= |step| < 2^(p + 1)`. A value moving towards 0 gets there on the
/// other side of 0. A value that moves away from 0 and is there already does not count:
/// `velocity` found that the coordinate still moves (just below the magnitude, Java's steps move
/// it by a whole rounding unit, up to twice the step). Infinity when no value gets there.
fn rounds_until_frozen(corner: f64, centre: f64, v: f64, steps: f64) -> f64 {
    let step = (v / steps).abs();
    if step == 0.0 || !step.is_finite() {
        return f64::INFINITY;
    }
    let frozen_at = (step.log2().floor() + 54.0).exp2();
    [corner, centre]
        .into_iter()
        .map(|c| {
            if c * v < 0.0 {
                (c.abs() + frozen_at) / v.abs()
            } else if c.abs() < frozen_at {
                (frozen_at - c.abs()) / v.abs()
            } else {
                f64::INFINITY
            }
        })
        .fold(f64::INFINITY, f64::min)
}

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

#[cfg(test)]
mod tests {
    use super::{jump_rounds, near_rounding, rounds_until_frozen, RadiusExtensionOverlapRemoval};
    use crate::org::eclipse::elk::alg::radial::intermediate::compaction::AbstractRadiusExtensionCompaction;

    /// A coordinate that `near_rounding` leaves out changes in every step; the shares that it
    /// keeps include those that Java's steps lose.
    #[test]
    fn only_a_share_near_the_rounding_can_be_lost() {
        let step_changes = |x: f64, w: f64, share: f64| {
            let (mut moved, mut y) = (x, 0.0);
            // A node on the x axis to the right of the root: the whole step goes to x, scaled
            // to `share` by the step size.
            AbstractRadiusExtensionCompaction::contract_node_soa(
                x + w / 2.0 - 1.0,
                0.0,
                &mut moved,
                &mut y,
                w,
                0.0,
                share,
                false,
            );
            moved != x
        };
        for &(x, w) in &[(100.0, 20.0), (1e6, 3.0), (-5e9, 40.0), (16383.0, 2.0)] {
            let unit = f64::EPSILON * f64::max(f64::abs(x), f64::abs(x + w / 2.0));
            for factor in [0.1, 0.5, 1.0, 2.0, 4.0, 4.5, 8.0, 1e3] {
                let share = factor * unit;
                if !near_rounding(x, w, share) {
                    assert!(step_changes(x, w, share), "x {x} w {w} share {share}");
                }
            }
            assert!(near_rounding(x, w, 0.25 * unit));
            assert!(!step_changes(x, w, 0.25 * unit), "x {x} w {w}");
        }
    }

    /// A share of 1e-12 of a step is lost from 2^14 on and kept below: the centre, 10 to the right
    /// of the corner, gets there first.
    #[test]
    fn a_coordinate_freezes_where_its_share_of_a_step_is_lost() {
        let share = 1e-12;
        assert_eq!(16384.0 + share, 16384.0);
        assert_ne!(16383.0 + share, 16383.0);
        let rounds = rounds_until_frozen(100.0, 110.0, share, 1.0);
        assert_eq!(rounds, (16384.0 - 110.0) / share);
        // Two steps of the share in a round reach it in half the rounds.
        assert_eq!(
            rounds_until_frozen(100.0, 110.0, 2.0 * share, 2.0),
            rounds / 2.0
        );
        // Moving towards 0 first: through 0 to -2^14.
        assert_eq!(
            rounds_until_frozen(100.0, 110.0, -share, 1.0),
            (16384.0 + 100.0) / share
        );
        // At the magnitude already and moving away from 0: `velocity` decides.
        assert_eq!(
            rounds_until_frozen(16384.0, 16394.0, share, 1.0),
            f64::INFINITY
        );
        // Beyond the magnitude and moving towards 0: through 0 to -2^14.
        assert_eq!(
            rounds_until_frozen(20000.0, 20010.0, -share, 1.0),
            (20000.0 + 16384.0) / share
        );
        assert_eq!(rounds_until_frozen(100.0, 110.0, 0.0, 1.0), f64::INFINITY);
    }

    /// Leaving out `rounds_until_frozen` for a coordinate that stays far below the magnitude where
    /// it freezes does not change the rounds.
    #[test]
    fn a_jump_far_below_the_freezing_magnitude_moves_all_rounds() {
        for &(corner, v, steps) in &[
            (100.0, 0.7, 1.0),
            (-3e4, -0.2, 2.0),
            (5.0, -1e-9, 1.0),
            (1e12, 3e-4, 1.0),
            (100.0, 1e-12, 1.0),
        ] {
            for rounds in [1.0, 1e3, 1e9, 1e15, 1e18] {
                let centre = corner + 10.0;
                assert_eq!(
                    jump_rounds(rounds, corner, centre, v, steps),
                    rounds.min(rounds_until_frozen(corner, centre, v, steps)),
                    "corner {corner} v {v} steps {steps} rounds {rounds}"
                );
            }
        }
    }

    /// A jump stops a coordinate where it freezes and moves the other one on.
    #[test]
    fn a_jump_stops_a_coordinate_where_it_freezes() {
        let (mut xs, mut ys) = (vec![100.0], vec![0.0]);
        RadiusExtensionOverlapRemoval::jump(
            usize::MAX,
            [(0, 1e-12, 1e-3)].into_iter(),
            |_| 1.0,
            &mut xs,
            &mut ys,
            &[20.0],
            &[20.0],
        );
        assert_eq!(xs[0], 100.0 + (16384.0 - 110.0) / 1e-12 * 1e-12);
        let frozen_y = rounds_until_frozen(0.0, 10.0, 1e-3, 1.0);
        assert_eq!(ys[0], frozen_y * 1e-3);
    }
}
