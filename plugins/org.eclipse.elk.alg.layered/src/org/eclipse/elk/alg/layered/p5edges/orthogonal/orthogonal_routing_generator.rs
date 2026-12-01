use std::collections::VecDeque;

use rustc_hash::FxHashSet;

use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{IElkProgressMonitor, Random};
use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

use crate::org::eclipse::elk::alg::layered::graph::{ArenaSync, LGraph, LNodeRef, LPortRef};
use crate::org::eclipse::elk::alg::layered::options::{InternalProperties, PortType};
use crate::org::eclipse::elk::alg::layered::p5edges::orthogonal::direction::base_routing_direction_strategy::RoutingDirectionStrategy;
use crate::org::eclipse::elk::alg::layered::p5edges::orthogonal::direction::routing_direction::RoutingDirection;
use crate::org::eclipse::elk::alg::layered::p5edges::orthogonal::hyper_edge_cycle_detector::{
    FlatCycleScratch, HyperEdgeCycleDetector, SegmentDep,
};
use crate::org::eclipse::elk::alg::layered::p5edges::orthogonal::hyper_edge_segment::{HyperEdgeSegment, HyperEdgeSegmentRef};
use crate::org::eclipse::elk::alg::layered::p5edges::orthogonal::hyper_edge_segment_dependency::{
    DependencyType, HyperEdgeSegmentDependency, CRITICAL_DEPENDENCY_WEIGHT,
};
use crate::org::eclipse::elk::alg::layered::p5edges::orthogonal::hyper_edge_segment_splitter::HyperEdgeSegmentSplitter;

#[derive(Clone, Copy)]
struct ActiveSeg {
    idx: u32,
    is_simple: bool,
    start: f64,
    end: f64,
    out0: f64,
    in0: f64,
    in_lo: f64,
    in_hi: f64,
}

#[derive(Default)]
struct RoutingScratch {
    segments: Vec<HyperEdgeSegment>,
    visited_ports: FxHashSet<usize>,
    pending_ports: Vec<LPortRef>,
    seg_start: Vec<f64>,
    seg_end: Vec<f64>,
    seg_active: Vec<bool>,
    has_incoming_coords: Vec<bool>,
    out_offsets: Vec<usize>,
    out_coords: Vec<f64>,
    in_offsets: Vec<usize>,
    in_coords: Vec<f64>,
    active_indices: Vec<usize>,
    active_segs: Vec<ActiveSeg>,
    deps: Vec<SegmentDep>,
    crit_deps: Vec<SegmentDep>,
    cycle_scratch: FlatCycleScratch,
    // Topological numbering reusable buffers
    topo_in_deg: Vec<i32>,
    topo_out_deg: Vec<i32>,
    topo_out_offsets: Vec<usize>,
    topo_in_offsets: Vec<usize>,
    topo_out_targets: Vec<usize>,
    topo_in_sources: Vec<usize>,
    topo_out_cursor: Vec<usize>,
    topo_in_cursor: Vec<usize>,
    topo_slots: Vec<i32>,
    topo_sources: VecDeque<usize>,
    topo_rightward: VecDeque<usize>,
}

pub struct OrthogonalRoutingGenerator {
    routing_direction: RoutingDirection,
    routing_strategy: RoutingDirectionStrategy,
    edge_spacing: f64,
    conflict_threshold: f64,
    critical_conflict_threshold: f64,
    debug_prefix: Option<String>,
    scratch: RoutingScratch,
}

impl OrthogonalRoutingGenerator {
    pub const TOLERANCE: f64 = 1e-3;

    const CRITICAL_CONFLICTS_DETECTED: i32 = -1;
    const CONFLICT_THRESHOLD_FACTOR: f64 = 0.5;
    const CRITICAL_CONFLICT_THRESHOLD_FACTOR: f64 = 0.2;

    const CONFLICT_PENALTY: i32 = 1;
    const CROSSING_PENALTY: i32 = 16;

    pub fn new(
        direction: RoutingDirection,
        edge_spacing: f64,
        debug_prefix: impl Into<Option<String>>,
    ) -> Self {
        let debug_prefix = debug_prefix.into();
        OrthogonalRoutingGenerator {
            routing_direction: direction,
            routing_strategy: RoutingDirectionStrategy::for_routing_direction(direction),
            edge_spacing,
            conflict_threshold: Self::CONFLICT_THRESHOLD_FACTOR * edge_spacing,
            critical_conflict_threshold: 0.0,
            debug_prefix,
            scratch: RoutingScratch::default(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn route_edges(
        &mut self,
        _monitor: &mut dyn IElkProgressMonitor,
        layered_graph: &mut LGraph,
        source_layer_nodes: Option<&[LNodeRef]>,
        _source_layer_index: i32,
        target_layer_nodes: Option<&[LNodeRef]>,
        start_pos: f64,
        sync: &ArenaSync,
    ) -> i32 {
        let mut scratch = std::mem::take(&mut self.scratch);
        let mut edge_segments = std::mem::take(&mut scratch.segments);
        scratch.visited_ports.clear();

        self.create_hyper_edge_segments(
            source_layer_nodes,
            self.routing_strategy.get_source_port_side(),
            &mut edge_segments,
            &mut scratch.visited_ports,
            &mut scratch.pending_ports,
            sync,
        );
        self.create_hyper_edge_segments(
            target_layer_nodes,
            self.routing_strategy.get_target_port_side(),
            &mut edge_segments,
            &mut scratch.visited_ports,
            &mut scratch.pending_ports,
            sync,
        );
        self.trace_segments("initial", edge_segments.iter());

        // Pre-extract flat segment extents and connection coordinates once for both
        // minimum-distance computation and dependency detection (eliminating RefCell churn).
        let num_segs = edge_segments.len();
        scratch.seg_start.clear();
        scratch.seg_end.clear();
        scratch.seg_active.clear();
        scratch.has_incoming_coords.clear();
        scratch.out_offsets.clear();
        scratch.out_coords.clear();
        scratch.in_offsets.clear();
        scratch.in_coords.clear();
        scratch.active_indices.clear();
        scratch.seg_start.reserve(num_segs);
        scratch.seg_end.reserve(num_segs);
        scratch.seg_active.reserve(num_segs);
        scratch.has_incoming_coords.reserve(num_segs);
        scratch.out_offsets.reserve(num_segs + 1);
        scratch.in_offsets.reserve(num_segs + 1);
        scratch.active_indices.reserve(num_segs);
        let mut all_active_ordered = true;
        scratch.out_offsets.push(0);
        scratch.in_offsets.push(0);
        for (idx, g) in edge_segments.iter().enumerate() {
            let s = g.start_coordinate();
            let e = g.end_coordinate();
            let diff = (s - e).abs();
            let is_active = diff >= Self::TOLERANCE || diff.is_nan();
            scratch.seg_start.push(s);
            scratch.seg_end.push(e);
            scratch.seg_active.push(is_active);
            if is_active {
                if !s.is_finite() || !e.is_finite() || s > e {
                    all_active_ordered = false;
                }
                scratch.active_indices.push(idx);
            }
            let out_slice = g.outgoing_connection_coordinates();
            scratch.out_coords.extend_from_slice(out_slice);
            scratch.out_offsets.push(scratch.out_coords.len());
            let in_slice = g.incoming_connection_coordinates();
            scratch.has_incoming_coords.push(!in_slice.is_empty());
            scratch.in_coords.extend_from_slice(in_slice);
            scratch.in_offsets.push(scratch.in_coords.len());
        }

        let min_incoming = Self::minimum_difference(&scratch.in_coords);
        let min_outgoing = Self::minimum_difference(&scratch.out_coords);
        self.critical_conflict_threshold =
            Self::CRITICAL_CONFLICT_THRESHOLD_FACTOR * min_incoming.min(min_outgoing);

        let max_thresh = self.conflict_threshold.max(self.critical_conflict_threshold);
        let can_interval_skip = self.conflict_threshold.is_finite()
            && self.critical_conflict_threshold.is_finite()
            && max_thresh >= 0.0;
        let use_sweep_line = can_interval_skip && all_active_ordered;

        scratch.deps.clear();
        scratch.crit_deps.clear();

        #[inline]
        #[allow(clippy::too_many_arguments)]
        fn evaluate_pair(
            routing_gen: &OrthogonalRoutingGenerator,
            i: usize,
            j: usize,
            seg_start: &[f64],
            seg_end: &[f64],
            out_offsets: &[usize],
            out_coords: &[f64],
            in_offsets: &[usize],
            in_coords: &[f64],
            deps: &mut Vec<SegmentDep>,
            crit_deps: &mut Vec<SegmentDep>,
        ) {
            let he1_start = seg_start[i];
            let he1_end = seg_end[i];
            let he2_start = seg_start[j];
            let he2_end = seg_end[j];
            let he1_out = &out_coords[out_offsets[i]..out_offsets[i + 1]];
            let he1_in = &in_coords[in_offsets[i]..in_offsets[i + 1]];
            let he2_out = &out_coords[out_offsets[j]..out_offsets[j + 1]];
            let he2_in = &in_coords[in_offsets[j]..in_offsets[j + 1]];

            let conflicts1 = routing_gen.count_conflicts(he1_out, he2_in);
            let conflicts2 = routing_gen.count_conflicts(he2_out, he1_in);
            let critical_conflicts_detected = conflicts1
                == OrthogonalRoutingGenerator::CRITICAL_CONFLICTS_DETECTED
                || conflicts2 == OrthogonalRoutingGenerator::CRITICAL_CONFLICTS_DETECTED;

            let pi = i as u32;
            let pj = j as u32;
            if critical_conflicts_detected {
                if conflicts1 == OrthogonalRoutingGenerator::CRITICAL_CONFLICTS_DETECTED {
                    let dep = SegmentDep {
                        source: pj,
                        target: pi,
                        weight: CRITICAL_DEPENDENCY_WEIGHT,
                        is_critical: true,
                    };
                    deps.push(dep);
                    crit_deps.push(dep);
                }
                if conflicts2 == OrthogonalRoutingGenerator::CRITICAL_CONFLICTS_DETECTED {
                    let dep = SegmentDep {
                        source: pi,
                        target: pj,
                        weight: CRITICAL_DEPENDENCY_WEIGHT,
                        is_critical: true,
                    };
                    deps.push(dep);
                    crit_deps.push(dep);
                }
            } else {
                let crossings1 = OrthogonalRoutingGenerator::count_crossings(
                    he1_out, he2_start, he2_end,
                ) + OrthogonalRoutingGenerator::count_crossings(
                    he2_in, he1_start, he1_end,
                );
                let crossings2 = OrthogonalRoutingGenerator::count_crossings(
                    he2_out, he1_start, he1_end,
                ) + OrthogonalRoutingGenerator::count_crossings(
                    he1_in, he2_start, he2_end,
                );
                let dep_value1 = OrthogonalRoutingGenerator::CONFLICT_PENALTY * conflicts1
                    + OrthogonalRoutingGenerator::CROSSING_PENALTY * crossings1;
                let dep_value2 = OrthogonalRoutingGenerator::CONFLICT_PENALTY * conflicts2
                    + OrthogonalRoutingGenerator::CROSSING_PENALTY * crossings2;
                if dep_value1 < dep_value2 {
                    deps.push(SegmentDep {
                        source: pi,
                        target: pj,
                        weight: dep_value2 - dep_value1,
                        is_critical: false,
                    });
                } else if dep_value1 > dep_value2 {
                    deps.push(SegmentDep {
                        source: pj,
                        target: pi,
                        weight: dep_value1 - dep_value2,
                        is_critical: false,
                    });
                } else if dep_value1 > 0 && dep_value2 > 0 {
                    deps.push(SegmentDep {
                        source: pi,
                        target: pj,
                        weight: 0,
                        is_critical: false,
                    });
                    deps.push(SegmentDep {
                        source: pj,
                        target: pi,
                        weight: 0,
                        is_critical: false,
                    });
                }
            }
        }

        if use_sweep_line {
            let crit_t = self.critical_conflict_threshold;
            let conf_t = self.conflict_threshold;
            let crit_le_conf = crit_t <= conf_t;
            let mut all_simple = true;
            scratch.active_segs.clear();
            scratch.active_segs.reserve(scratch.active_indices.len());
            for &idx in &scratch.active_indices {
                let os = scratch.out_offsets[idx];
                let oe = scratch.out_offsets[idx + 1];
                let is = scratch.in_offsets[idx];
                let ie = scratch.in_offsets[idx + 1];
                let is_simple = oe - os == 1 && ie - is == 1;
                if !is_simple {
                    all_simple = false;
                }
                let in0 = if is_simple { scratch.in_coords[is] } else { 0.0 };
                scratch.active_segs.push(ActiveSeg {
                    idx: idx as u32,
                    is_simple,
                    start: scratch.seg_start[idx],
                    end: scratch.seg_end[idx],
                    out0: if is_simple { scratch.out_coords[os] } else { 0.0 },
                    in0,
                    in_lo: in0 - conf_t,
                    in_hi: in0 + conf_t,
                });
            }
            scratch.active_segs.sort_unstable_by(|a, b| {
                a.start.total_cmp(&b.start).then_with(|| a.idx.cmp(&b.idx))
            });

            let active_segs = &scratch.active_segs;
            let active_len = active_segs.len();
            let deps = &mut scratch.deps;
            let crit_deps = &mut scratch.crit_deps;

            if all_simple && crit_le_conf {
                // Hoisted branch-minimized sweep-line for 1-in/1-out segments with crit_t <= conf_t.
                // Precomputed `in_lo`/`in_hi` (`in0 +/- conf_t`) are bit-identical to inline arithmetic.
                for pos_a in 0..active_len {
                    let a = active_segs[pos_a];
                    let sa = a.start;
                    let ea = a.end;
                    let oa = a.out0;
                    let ia = a.in0;
                    let ia_lo = a.in_lo;
                    let ia_hi = a.in_hi;
                    let pa = a.idx;
                    for &b in &active_segs[(pos_a + 1)..active_len] {
                        if ea < b.start - max_thresh {
                            break;
                        }
                        let sb = b.start;
                        let eb = b.end;
                        let ob = b.out0;
                        let ib = b.in0;
                        let pb = b.idx;

                        let ab_conf = oa > b.in_lo && oa < b.in_hi;
                        let ba_conf = ob > ia_lo && ob < ia_hi;
                        if !(ab_conf || ba_conf) {
                            let cr_ab = i32::from(oa >= sb && oa <= eb)
                                + i32::from(ib >= sa && ib <= ea);
                            let cr_ba = i32::from(ob >= sa && ob <= ea)
                                + i32::from(ia >= sb && ia <= eb);
                            if cr_ab < cr_ba {
                                deps.push(SegmentDep {
                                    source: pa,
                                    target: pb,
                                    weight: Self::CROSSING_PENALTY * (cr_ba - cr_ab),
                                    is_critical: false,
                                });
                            } else if cr_ab > cr_ba {
                                deps.push(SegmentDep {
                                    source: pb,
                                    target: pa,
                                    weight: Self::CROSSING_PENALTY * (cr_ab - cr_ba),
                                    is_critical: false,
                                });
                            } else if cr_ab > 0 {
                                let (pi, pj) = if pa < pb { (pa, pb) } else { (pb, pa) };
                                deps.push(SegmentDep {
                                    source: pi,
                                    target: pj,
                                    weight: 0,
                                    is_critical: false,
                                });
                                deps.push(SegmentDep {
                                    source: pj,
                                    target: pi,
                                    weight: 0,
                                    is_critical: false,
                                });
                            }
                            continue;
                        }

                        let c_ab = if ab_conf {
                            if oa > ib - crit_t && oa < ib + crit_t {
                                Self::CRITICAL_CONFLICTS_DETECTED
                            } else {
                                1
                            }
                        } else {
                            0
                        };
                        let c_ba = if ba_conf {
                            if ob > ia - crit_t && ob < ia + crit_t {
                                Self::CRITICAL_CONFLICTS_DETECTED
                            } else {
                                1
                            }
                        } else {
                            0
                        };

                        if c_ab == Self::CRITICAL_CONFLICTS_DETECTED
                            || c_ba == Self::CRITICAL_CONFLICTS_DETECTED
                        {
                            let (c1, c2, pi, pj) = if pa < pb {
                                (c_ab, c_ba, pa, pb)
                            } else {
                                (c_ba, c_ab, pb, pa)
                            };
                            if c1 == Self::CRITICAL_CONFLICTS_DETECTED {
                                let dep = SegmentDep {
                                    source: pj,
                                    target: pi,
                                    weight: CRITICAL_DEPENDENCY_WEIGHT,
                                    is_critical: true,
                                };
                                deps.push(dep);
                                crit_deps.push(dep);
                            }
                            if c2 == Self::CRITICAL_CONFLICTS_DETECTED {
                                let dep = SegmentDep {
                                    source: pi,
                                    target: pj,
                                    weight: CRITICAL_DEPENDENCY_WEIGHT,
                                    is_critical: true,
                                };
                                deps.push(dep);
                                crit_deps.push(dep);
                            }
                        } else {
                            let cr_ab = i32::from(oa >= sb && oa <= eb)
                                + i32::from(ib >= sa && ib <= ea);
                            let cr_ba = i32::from(ob >= sa && ob <= ea)
                                + i32::from(ia >= sb && ia <= eb);
                            let d_ab =
                                Self::CONFLICT_PENALTY * c_ab + Self::CROSSING_PENALTY * cr_ab;
                            let d_ba =
                                Self::CONFLICT_PENALTY * c_ba + Self::CROSSING_PENALTY * cr_ba;
                            if d_ab < d_ba {
                                deps.push(SegmentDep {
                                    source: pa,
                                    target: pb,
                                    weight: d_ba - d_ab,
                                    is_critical: false,
                                });
                            } else if d_ab > d_ba {
                                deps.push(SegmentDep {
                                    source: pb,
                                    target: pa,
                                    weight: d_ab - d_ba,
                                    is_critical: false,
                                });
                            } else if d_ab > 0 {
                                let (pi, pj) = if pa < pb { (pa, pb) } else { (pb, pa) };
                                deps.push(SegmentDep {
                                    source: pi,
                                    target: pj,
                                    weight: 0,
                                    is_critical: false,
                                });
                                deps.push(SegmentDep {
                                    source: pj,
                                    target: pi,
                                    weight: 0,
                                    is_critical: false,
                                });
                            }
                        }
                    }
                }
            } else {
                for pos_a in 0..active_len {
                    let a = active_segs[pos_a];
                    let sa = a.start;
                    let ea = a.end;
                    let oa = a.out0;
                    let ia = a.in0;
                    let ia_lo = a.in_lo;
                    let ia_hi = a.in_hi;
                    let pa = a.idx;
                    for &b in &active_segs[(pos_a + 1)..active_len] {
                        if ea < b.start - max_thresh {
                            break;
                        }
                        if a.is_simple && b.is_simple {
                            let sb = b.start;
                            let eb = b.end;
                            let ob = b.out0;
                            let ib = b.in0;
                            let pb = b.idx;

                            let c_ab = if crit_le_conf {
                                if oa > b.in_lo && oa < b.in_hi {
                                    if oa > ib - crit_t && oa < ib + crit_t {
                                        Self::CRITICAL_CONFLICTS_DETECTED
                                    } else {
                                        1
                                    }
                                } else {
                                    0
                                }
                            } else if oa > ib - crit_t && oa < ib + crit_t {
                                Self::CRITICAL_CONFLICTS_DETECTED
                            } else if oa > b.in_lo && oa < b.in_hi {
                                1
                            } else {
                                0
                            };

                            let c_ba = if crit_le_conf {
                                if ob > ia_lo && ob < ia_hi {
                                    if ob > ia - crit_t && ob < ia + crit_t {
                                        Self::CRITICAL_CONFLICTS_DETECTED
                                    } else {
                                        1
                                    }
                                } else {
                                    0
                                }
                            } else if ob > ia - crit_t && ob < ia + crit_t {
                                Self::CRITICAL_CONFLICTS_DETECTED
                            } else if ob > ia_lo && ob < ia_hi {
                                1
                            } else {
                                0
                            };

                            if c_ab == Self::CRITICAL_CONFLICTS_DETECTED
                                || c_ba == Self::CRITICAL_CONFLICTS_DETECTED
                            {
                                let (c1, c2, pi, pj) = if pa < pb {
                                    (c_ab, c_ba, pa, pb)
                                } else {
                                    (c_ba, c_ab, pb, pa)
                                };
                                if c1 == Self::CRITICAL_CONFLICTS_DETECTED {
                                    let dep = SegmentDep {
                                        source: pj,
                                        target: pi,
                                        weight: CRITICAL_DEPENDENCY_WEIGHT,
                                        is_critical: true,
                                    };
                                    deps.push(dep);
                                    crit_deps.push(dep);
                                }
                                if c2 == Self::CRITICAL_CONFLICTS_DETECTED {
                                    let dep = SegmentDep {
                                        source: pi,
                                        target: pj,
                                        weight: CRITICAL_DEPENDENCY_WEIGHT,
                                        is_critical: true,
                                    };
                                    deps.push(dep);
                                    crit_deps.push(dep);
                                }
                            } else {
                                let cr_ab = i32::from(oa >= sb && oa <= eb)
                                    + i32::from(ib >= sa && ib <= ea);
                                let cr_ba = i32::from(ob >= sa && ob <= ea)
                                    + i32::from(ia >= sb && ia <= eb);
                                let d_ab = Self::CONFLICT_PENALTY * c_ab
                                    + Self::CROSSING_PENALTY * cr_ab;
                                let d_ba = Self::CONFLICT_PENALTY * c_ba
                                    + Self::CROSSING_PENALTY * cr_ba;
                                if d_ab < d_ba {
                                    deps.push(SegmentDep {
                                        source: pa,
                                        target: pb,
                                        weight: d_ba - d_ab,
                                        is_critical: false,
                                    });
                                } else if d_ab > d_ba {
                                    deps.push(SegmentDep {
                                        source: pb,
                                        target: pa,
                                        weight: d_ab - d_ba,
                                        is_critical: false,
                                    });
                                } else if d_ab > 0 {
                                    let (pi, pj) = if pa < pb { (pa, pb) } else { (pb, pa) };
                                    deps.push(SegmentDep {
                                        source: pi,
                                        target: pj,
                                        weight: 0,
                                        is_critical: false,
                                    });
                                    deps.push(SegmentDep {
                                        source: pj,
                                        target: pi,
                                        weight: 0,
                                        is_critical: false,
                                    });
                                }
                            }
                        } else {
                            let (i, j) = if pa < b.idx {
                                (pa as usize, b.idx as usize)
                            } else {
                                (b.idx as usize, pa as usize)
                            };
                            evaluate_pair(
                                self,
                                i,
                                j,
                                &scratch.seg_start,
                                &scratch.seg_end,
                                &scratch.out_offsets,
                                &scratch.out_coords,
                                &scratch.in_offsets,
                                &scratch.in_coords,
                                deps,
                                crit_deps,
                            );
                        }
                    }
                }
            }
        } else {
            for i in 0..num_segs {
                if !scratch.seg_active[i] {
                    continue;
                }
                let he1_start = scratch.seg_start[i];
                let he1_end = scratch.seg_end[i];
                for j in (i + 1)..num_segs {
                    if !scratch.seg_active[j] {
                        continue;
                    }
                    if can_interval_skip
                        && (he1_end < scratch.seg_start[j] - max_thresh
                            || scratch.seg_end[j] < he1_start - max_thresh)
                    {
                        continue;
                    }
                    evaluate_pair(
                        self,
                        i,
                        j,
                        &scratch.seg_start,
                        &scratch.seg_end,
                        &scratch.out_offsets,
                        &scratch.out_coords,
                        &scratch.in_offsets,
                        &scratch.in_coords,
                        &mut scratch.deps,
                        &mut scratch.crit_deps,
                    );
                }
            }
        }

        let _ = &self.debug_prefix;
        let random = layered_graph
            .get_property(InternalProperties::RANDOM)
            .unwrap_or_default();
        let mut random = random;

        // Check for critical cycles directly on the tiny flat critical-dependency slice first.
        // Only materialize Rc<RefCell<HyperEdgeSegmentDependency>> if a genuine critical cycle
        // requires HyperEdgeSegmentSplitter; otherwise stay 100% on the zero-Rc flat arena path!
        let critical_cycle_mark = if scratch.crit_deps.len() >= 2 {
            let crit_mark = HyperEdgeCycleDetector::detect_cycles_flat_with_scratch(
                num_segs,
                &scratch.crit_deps,
                true,
                use_sweep_line,
                &mut random,
                &mut scratch.cycle_scratch,
            );
            if scratch
                .crit_deps
                .iter()
                .any(|d| crit_mark[d.source as usize] > crit_mark[d.target as usize])
            {
                Some(crit_mark.to_vec())
            } else {
                None
            }
        } else {
            None
        };

        if critical_cycle_mark.is_none() {
            // Fast flat-arena path: zero Rc<RefCell<HyperEdgeSegmentDependency>> allocations
            // and zero O(deg) Vec remove/reverse scans.
            self.trace_segments("after_critical", edge_segments.iter());
            let mark = HyperEdgeCycleDetector::detect_cycles_flat_with_scratch(
                num_segs,
                &scratch.deps,
                false,
                use_sweep_line,
                &mut random,
                &mut scratch.cycle_scratch,
            );
            for dep in &mut scratch.deps {
                if mark[dep.source as usize] > mark[dep.target as usize] {
                    if dep.weight == 0 {
                        dep.weight = -1;
                    } else {
                        std::mem::swap(&mut dep.source, &mut dep.target);
                    }
                }
            }
            self.trace_segments("after_noncritical", edge_segments.iter());

            Self::topological_numbering_flat_into(num_segs, &mut scratch);
            let mut rank_count = -1;
            for (idx, segment) in edge_segments.iter_mut().enumerate() {
                if !scratch.seg_active[idx] {
                    continue;
                }
                let slot = scratch.topo_slots[idx];
                segment.set_routing_slot(slot);
                rank_count = rank_count.max(slot);
                self.routing_strategy.calculate_bend_points(
                    segment,
                    start_pos,
                    self.edge_spacing,
                    sync,
                );
            }

            self.routing_strategy.clear_created_junction_points();
            edge_segments.clear();
            scratch.segments = edge_segments;
            self.scratch = scratch;
            return rank_count + 1;
        }

        // Genuine critical cycle splitting path: stably restore exact (i, j) pair order,
        // materialize Rc dependencies for HyperEdgeSegmentSplitter, reuse `crit_mark`
        // (preserving exact RNG state), then finish normally.
        // The splitter uses weak links between segments. Materialize shared
        // handles here, moving each segment out of the indexed arena.
        let shared_segments: Vec<HyperEdgeSegmentRef> = edge_segments
            .drain(..)
            .map(|segment| std::rc::Rc::new(std::cell::RefCell::new(segment)))
            .collect();
        scratch.segments = edge_segments;
        let mut edge_segments = shared_segments;
        let crit_mark = critical_cycle_mark.unwrap();
        if use_sweep_line {
            scratch
                .deps
                .sort_by_key(|d| (d.source.min(d.target), d.source.max(d.target)));
        }
        for dep in &scratch.deps {
            let src = &edge_segments[dep.source as usize];
            let tgt = &edge_segments[dep.target as usize];
            if dep.is_critical {
                HyperEdgeSegmentDependency::create_and_add_critical(src, tgt);
            } else {
                HyperEdgeSegmentDependency::create_and_add_regular(src, tgt, dep.weight);
            }
        }
        for (idx, segment) in edge_segments.iter().enumerate() {
            segment.borrow_mut().mark = crit_mark[idx];
        }
        let mut cycle_dependencies = Vec::new();
        for (src_idx, segment) in edge_segments.iter().enumerate() {
            let src_mark = crit_mark[src_idx];
            let seg_guard = segment.borrow();
            for dep in seg_guard.outgoing_segment_dependencies() {
                let dep_guard = dep.borrow();
                if dep_guard.dependency_type() == DependencyType::Critical {
                    if let Some(target) = dep_guard.target() {
                        let tgt_mark = target.borrow().mark;
                        if src_mark > tgt_mark {
                            cycle_dependencies.push(dep.clone());
                        }
                    }
                }
            }
        }
        HyperEdgeSegmentSplitter::split_segments(
            self,
            &cycle_dependencies,
            &mut edge_segments,
            self.critical_conflict_threshold,
        );
        self.trace_segments("after_critical", edge_segments.iter().map(|s| s.borrow()));

        Self::break_non_critical_cycles(&edge_segments, &mut random);
        self.trace_segments("after_noncritical", edge_segments.iter().map(|s| s.borrow()));

        Self::topological_numbering(&edge_segments);

        let mut rank_count = -1;
        for segment in &edge_segments {
            let segment_guard = segment.borrow();
            if (segment_guard.start_coordinate() - segment_guard.end_coordinate()).abs()
                < Self::TOLERANCE
            {
                continue;
            }
            rank_count = rank_count.max(segment_guard.routing_slot());
            self.routing_strategy.calculate_bend_points(
                &segment_guard,
                start_pos,
                self.edge_spacing,
                sync,
            );
        }

        self.routing_strategy.clear_created_junction_points();
        self.scratch = scratch;
        rank_count + 1
    }

    fn trace_segments<S: std::ops::Deref<Target = HyperEdgeSegment>>(
        &self,
        label: &str,
        edge_segments: impl ExactSizeIterator<Item = S>,
    ) {
        if !ElkTrace::global().ortho {
            return;
        }

        let prefix = self.debug_prefix.as_deref().unwrap_or("?");
        eprintln!(
            "[orthogonal:{}] {} segments={}",
            prefix,
            label,
            edge_segments.len()
        );

        for (idx, seg) in edge_segments.enumerate() {
            let ports = seg
                .ports()
                .iter()
                .map(|port| {
                    {
                        let port_guard = port.lock();
                        let node_name = port_guard
                            .node()
                            .map(|node| node.lock().designation())
                            .unwrap_or_else(|| "?".to_string());
                        let anchor = port_guard.absolute_anchor().map(|a| a.y).unwrap_or(0.0);
                        format!("{}:{:?}@{:.1}", node_name, port_guard.side(), anchor)
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");

            eprintln!(
                "  seg#{idx} slot={} start={:.1} end={:.1} incoming={:?} outgoing={:?} split_by={} split_partner={} ports=[{}]",
                seg.routing_slot(),
                seg.start_coordinate(),
                seg.end_coordinate(),
                seg.incoming_connection_coordinates(),
                seg.outgoing_connection_coordinates(),
                seg.split_by().is_some(),
                seg.split_partner().is_some(),
                ports
            );
        }
    }

    fn create_hyper_edge_segments(
        &self,
        nodes: Option<&[LNodeRef]>,
        port_side: PortSide,
        segments: &mut Vec<HyperEdgeSegment>,
        visited: &mut FxHashSet<usize>,
        pending: &mut Vec<LPortRef>,
        sync: &ArenaSync,
    ) {
        for node in nodes.into_iter().flatten() {
            let ports = node.lock().ports_by_type_and_side(PortType::Output, port_side);
            for port in ports {
                if visited.contains(&port_key(&port)) {
                    continue;
                }
                let mut segment = HyperEdgeSegment::new_owned(self.routing_direction);
                pending.push(port);
                while let Some(port) = pending.pop() {
                    if !visited.insert(port_key(&port)) {
                        continue;
                    }
                    segment.add_port_position(&port, sync);
                    // Reverse push preserves predecessor-then-successor DFS order.
                    let port = port.lock();
                    pending.extend(port.outgoing_edges().iter().rev().filter_map(|e| e.lock().target()));
                    pending.extend(port.incoming_edges().iter().rev().filter_map(|e| e.lock().source()));
                }
                segments.push(segment);
            }
        }
    }

    pub fn create_dependency_if_necessary(
        &self,
        he1: &HyperEdgeSegmentRef,
        he2: &HyperEdgeSegmentRef,
    ) -> i32 {
        // Borrow both segments simultaneously (different Rc's → different RefCells).
        // Compute all scalar results while borrows are alive to avoid 4x Vec<f64> clone.
        let (conflicts1, conflicts2, dep_value1, dep_value2) = {
            let he1_guard = he1.borrow();
            let he2_guard = he2.borrow();

            let he1_start = he1_guard.start_coordinate();
            let he1_end = he1_guard.end_coordinate();
            let he2_start = he2_guard.start_coordinate();
            let he2_end = he2_guard.end_coordinate();

            if (he1_start - he1_end).abs() < Self::TOLERANCE
                || (he2_start - he2_end).abs() < Self::TOLERANCE
            {
                return 0;
            }

            let he1_outgoing = he1_guard.outgoing_connection_coordinates();
            let he1_incoming = he1_guard.incoming_connection_coordinates();
            let he2_outgoing = he2_guard.outgoing_connection_coordinates();
            let he2_incoming = he2_guard.incoming_connection_coordinates();

            let conflicts1 = self.count_conflicts(he1_outgoing, he2_incoming);
            let conflicts2 = self.count_conflicts(he2_outgoing, he1_incoming);

            let critical_conflicts_detected = conflicts1 == Self::CRITICAL_CONFLICTS_DETECTED
                || conflicts2 == Self::CRITICAL_CONFLICTS_DETECTED;

            let (dep_value1, dep_value2) = if critical_conflicts_detected {
                (0, 0)
            } else {
                let crossings1 = Self::count_crossings(he1_outgoing, he2_start, he2_end)
                    + Self::count_crossings(he2_incoming, he1_start, he1_end);
                let crossings2 = Self::count_crossings(he2_outgoing, he1_start, he1_end)
                    + Self::count_crossings(he1_incoming, he2_start, he2_end);
                (
                    Self::CONFLICT_PENALTY * conflicts1 + Self::CROSSING_PENALTY * crossings1,
                    Self::CONFLICT_PENALTY * conflicts2 + Self::CROSSING_PENALTY * crossings2,
                )
            };

            (conflicts1, conflicts2, dep_value1, dep_value2)
        };

        let critical_conflicts_detected = conflicts1 == Self::CRITICAL_CONFLICTS_DETECTED
            || conflicts2 == Self::CRITICAL_CONFLICTS_DETECTED;
        let mut critical_dependency_count = 0;

        if critical_conflicts_detected {
            if conflicts1 == Self::CRITICAL_CONFLICTS_DETECTED {
                HyperEdgeSegmentDependency::create_and_add_critical(he2, he1);
                critical_dependency_count += 1;
            }
            if conflicts2 == Self::CRITICAL_CONFLICTS_DETECTED {
                HyperEdgeSegmentDependency::create_and_add_critical(he1, he2);
                critical_dependency_count += 1;
            }
        } else if dep_value1 < dep_value2 {
            HyperEdgeSegmentDependency::create_and_add_regular(
                he1,
                he2,
                dep_value2 - dep_value1,
            );
        } else if dep_value1 > dep_value2 {
            HyperEdgeSegmentDependency::create_and_add_regular(
                he2,
                he1,
                dep_value1 - dep_value2,
            );
        } else if dep_value1 > 0 && dep_value2 > 0 {
            HyperEdgeSegmentDependency::create_and_add_regular(he1, he2, 0);
            HyperEdgeSegmentDependency::create_and_add_regular(he2, he1, 0);
        }

        critical_dependency_count
    }

    fn count_conflicts(&self, posis1: &[f64], posis2: &[f64]) -> i32 {
        let mut conflicts = 0;
        if !posis1.is_empty() && !posis2.is_empty() {
            // Keep Java parity: when one iterator is exhausted on equal values, the other
            // iterator may still advance. This affects critical conflict detection.
            let mut i = 0usize;
            let mut j = 0usize;
            let mut pos1 = posis1[i];
            let mut pos2 = posis2[j];
            let mut has_more = true;
            while has_more {
                if pos1 > pos2 - self.critical_conflict_threshold
                    && pos1 < pos2 + self.critical_conflict_threshold
                {
                    return Self::CRITICAL_CONFLICTS_DETECTED;
                } else if pos1 > pos2 - self.conflict_threshold
                    && pos1 < pos2 + self.conflict_threshold
                {
                    conflicts += 1;
                }

                if pos1 <= pos2 && i + 1 < posis1.len() {
                    i += 1;
                    pos1 = posis1[i];
                } else if pos2 <= pos1 && j + 1 < posis2.len() {
                    j += 1;
                    pos2 = posis2[j];
                } else {
                    has_more = false;
                }
            }
        }

        conflicts
    }

    pub fn count_crossings(posis: &[f64], start: f64, end: f64) -> i32 {
        let mut crossings = 0;
        for pos in posis {
            if *pos > end {
                break;
            } else if *pos >= start {
                crossings += 1;
            }
        }
        crossings
    }

    fn minimum_difference(numbers: &[f64]) -> f64 {
        if numbers.len() < 2 {
            return f64::MAX;
        }
        let mut sorted = numbers.to_vec();
        // Java Stream.sorted() uses Double.compare which defines a total order (incl. NaN/-0.0).
        sorted.sort_by(|a, b| a.total_cmp(b));
        // Match Double#equals semantics (NaN == NaN, -0.0 != 0.0).
        sorted.dedup_by(|a, b| a.to_bits() == b.to_bits());

        if sorted.len() < 2 {
            return f64::MAX;
        }

        let mut min_difference = f64::MAX;
        for window in sorted.windows(2) {
            let diff = window[1] - window[0];
            if diff.is_nan() {
                return f64::NAN;
            }
            if diff < min_difference {
                min_difference = diff;
            }
        }
        min_difference
    }

    pub fn break_non_critical_cycles(edge_segments: &[HyperEdgeSegmentRef], random: &mut Random) {
        let cycle_dependencies =
            HyperEdgeCycleDetector::detect_cycles(edge_segments, false, random);
        for dep in cycle_dependencies {
            if dep.borrow().weight() == 0 {
                HyperEdgeSegmentDependency::remove(&dep);
            } else {
                HyperEdgeSegmentDependency::reverse(&dep);
            }
        }
    }

    fn topological_numbering_flat_into(n: usize, scratch: &mut RoutingScratch) {
        let deps = &scratch.deps;
        let has_incoming_coords = &scratch.has_incoming_coords;
        scratch.topo_in_deg.clear();
        scratch.topo_in_deg.resize(n, 0);
        scratch.topo_out_deg.clear();
        scratch.topo_out_deg.resize(n, 0);
        for dep in deps {
            if dep.weight < 0 {
                continue;
            }
            scratch.topo_out_deg[dep.source as usize] += 1;
            scratch.topo_in_deg[dep.target as usize] += 1;
        }

        scratch.topo_out_offsets.clear();
        scratch.topo_in_offsets.clear();
        scratch.topo_out_offsets.reserve(n + 1);
        scratch.topo_in_offsets.reserve(n + 1);
        let mut out_sum = 0usize;
        let mut in_sum = 0usize;
        scratch.topo_out_offsets.push(0);
        scratch.topo_in_offsets.push(0);
        for i in 0..n {
            out_sum += scratch.topo_out_deg[i] as usize;
            in_sum += scratch.topo_in_deg[i] as usize;
            scratch.topo_out_offsets.push(out_sum);
            scratch.topo_in_offsets.push(in_sum);
        }

        scratch.topo_out_targets.resize(out_sum, 0);
        scratch.topo_in_sources.resize(in_sum, 0);
        scratch.topo_out_cursor.clear();
        scratch
            .topo_out_cursor
            .extend_from_slice(&scratch.topo_out_offsets[..n]);
        scratch.topo_in_cursor.clear();
        scratch
            .topo_in_cursor
            .extend_from_slice(&scratch.topo_in_offsets[..n]);
        for dep in deps {
            if dep.weight < 0 {
                continue;
            }
            let src = dep.source as usize;
            let tgt = dep.target as usize;
            let po = scratch.topo_out_cursor[src];
            scratch.topo_out_cursor[src] = po + 1;
            scratch.topo_out_targets[po] = tgt;
            let pi = scratch.topo_in_cursor[tgt];
            scratch.topo_in_cursor[tgt] = pi + 1;
            scratch.topo_in_sources[pi] = src;
        }

        scratch.topo_slots.clear();
        scratch.topo_slots.resize(n, 0);
        scratch.topo_sources.clear();
        scratch.topo_rightward.clear();
        for (i, &has_in) in has_incoming_coords.iter().enumerate().take(n) {
            if scratch.topo_in_deg[i] == 0 {
                scratch.topo_sources.push_back(i);
            }
            if scratch.topo_out_deg[i] == 0 && !has_in {
                scratch.topo_rightward.push_back(i);
            }
        }

        let mut max_rank = -1;
        while let Some(node) = scratch.topo_sources.pop_front() {
            let new_slot = scratch.topo_slots[node] + 1;
            for &tgt in
                &scratch.topo_out_targets[scratch.topo_out_offsets[node]..scratch.topo_out_offsets[node + 1]]
            {
                if scratch.topo_slots[tgt] < new_slot {
                    scratch.topo_slots[tgt] = new_slot;
                }
                if scratch.topo_slots[tgt] > max_rank {
                    max_rank = scratch.topo_slots[tgt];
                }
                scratch.topo_in_deg[tgt] -= 1;
                if scratch.topo_in_deg[tgt] == 0 {
                    scratch.topo_sources.push_back(tgt);
                }
            }
        }

        if max_rank > -1 {
            for &node in &scratch.topo_rightward {
                scratch.topo_slots[node] = max_rank;
            }
            while let Some(node) = scratch.topo_rightward.pop_front() {
                let new_slot = scratch.topo_slots[node] - 1;
                for &src in
                    &scratch.topo_in_sources[scratch.topo_in_offsets[node]..scratch.topo_in_offsets[node + 1]]
                {
                    if has_incoming_coords[src] {
                        continue;
                    }
                    if scratch.topo_slots[src] > new_slot {
                        scratch.topo_slots[src] = new_slot;
                    }
                    scratch.topo_out_deg[src] -= 1;
                    if scratch.topo_out_deg[src] == 0 {
                        scratch.topo_rightward.push_back(src);
                    }
                }
            }
        }
    }

    fn topological_numbering(segments: &[HyperEdgeSegmentRef]) {
        let mut sources: VecDeque<HyperEdgeSegmentRef> = VecDeque::new();
        let mut rightward_targets: VecDeque<HyperEdgeSegmentRef> = VecDeque::new();
        for segment in segments {
            // Single borrow_mut to read lengths and set weights
            let mut segment_guard = segment.borrow_mut();
            let in_weight = segment_guard.incoming_segment_dependencies().len() as i32;
            let out_weight = segment_guard.outgoing_segment_dependencies().len() as i32;
            segment_guard.set_in_weight(in_weight);
            segment_guard.set_out_weight(out_weight);
            let no_incoming_coords = segment_guard.incoming_connection_coordinates().is_empty();
            drop(segment_guard);
            if in_weight == 0 {
                sources.push_back(segment.clone());
            }
            if out_weight == 0 && no_incoming_coords {
                rightward_targets.push_back(segment.clone());
            }
        }

        let mut max_rank = -1;
        while let Some(node) = sources.pop_front() {
            // Keep node borrow alive to avoid Vec clone of outgoing deps
            let node_guard = node.borrow();
            let node_slot = node_guard.routing_slot();
            for dep in node_guard.outgoing_segment_dependencies() {
                if let Some(target) = dep.borrow().target() {
                    let new_slot = node_slot + 1;
                    let mut tgt = target.borrow_mut();
                    if tgt.routing_slot() < new_slot {
                        tgt.set_routing_slot(new_slot);
                    }
                    max_rank = max_rank.max(tgt.routing_slot());
                    let in_weight = tgt.in_weight() - 1;
                    tgt.set_in_weight(in_weight);
                    drop(tgt);
                    if in_weight == 0 {
                        sources.push_back(target.clone());
                    }
                }
            }
        }

        if max_rank > -1 {
            for node in &rightward_targets {
                node.borrow_mut().set_routing_slot(max_rank);
            }

            while let Some(node) = rightward_targets.pop_front() {
                // Keep node borrow alive to avoid Vec clone of incoming deps
                let node_guard = node.borrow();
                let node_slot = node_guard.routing_slot();
                for dep in node_guard.incoming_segment_dependencies() {
                    if let Some(source) = dep.borrow().source() {
                        if !source.borrow().incoming_connection_coordinates().is_empty() {
                            continue;
                        }
                        let new_slot = node_slot - 1;
                        let mut src = source.borrow_mut();
                        if src.routing_slot() > new_slot {
                            src.set_routing_slot(new_slot);
                        }
                        let out_weight = src.out_weight() - 1;
                        src.set_out_weight(out_weight);
                        drop(src);
                        if out_weight == 0 {
                            rightward_targets.push_back(source.clone());
                        }
                    }
                }
            }
        }
    }
}

fn port_key(port: &crate::org::eclipse::elk::alg::layered::graph::LPortRef) -> usize {
    std::sync::Arc::as_ptr(port) as usize
}

#[cfg(test)]
mod tests {
    use super::OrthogonalRoutingGenerator;

    #[test]
    fn crossing_aligned_ends_force_a_critical_segment_split() {
        use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;
        use org_eclipse_elk_core::org::eclipse::elk::core::util::{BasicProgressMonitor, Random};
        use crate::org::eclipse::elk::alg::layered::graph::{ArenaSync, LEdge, LGraph, LNode, LPort, Layer};
        use crate::org::eclipse::elk::alg::layered::options::InternalProperties;
        use super::RoutingDirection;

        let graph = LGraph::new();
        graph.lock().set_property(InternalProperties::RANDOM, Some(Random::new(1)));
        let left = Layer::new(&graph);
        let right = Layer::new(&graph);
        graph.lock().layers_mut().extend([left.clone(), right.clone()]);
        let make_port = |layer, side, y| {
            let node = LNode::new(&graph);
            LNode::set_layer(&node, Some(layer));
            node.lock().shape().position().y = y;
            let port = LPort::new();
            LPort::set_node(&port, Some(node));
            port.lock().set_side(side);
            port
        };
        let connect = |source_y, target_y| {
            let source = make_port(left.clone(), PortSide::East, source_y);
            let target = make_port(right.clone(), PortSide::West, target_y);
            let edge = LEdge::new();
            LEdge::set_source(&edge, Some(source));
            LEdge::set_target(&edge, Some(target));
            edge
        };
        let down = connect(0.0, 100.0);
        let up = connect(100.0, 0.0);
        let source_nodes = left.lock().nodes().clone();
        let target_nodes = right.lock().nodes().clone();
        let sync = ArenaSync::from_graph(&graph);
        let mut router = OrthogonalRoutingGenerator::new(RoutingDirection::WestToEast, 10.0, None);
        let slots = router.route_edges(
            &mut BasicProgressMonitor::new(), &mut graph.lock(),
            Some(&source_nodes), 0, Some(&target_nodes), 10.0, &sync,
        );

        assert_eq!(slots, 3);
        let bends = |edge: &crate::org::eclipse::elk::alg::layered::graph::LEdgeRef| {
            edge.lock().bend_points_ref().iter().map(|p| (p.x, p.y)).collect::<Vec<_>>()
        };
        let down = bends(&down);
        let up = bends(&up);
        assert_eq!(down.len() + up.len(), 6);
        assert_eq!(down.first().unwrap().1, 0.0);
        assert_eq!(down.last().unwrap().1, 100.0);
        assert_eq!(up.first().unwrap().1, 100.0);
        assert_eq!(up.last().unwrap().1, 0.0);
        let (split, straight) = if down.len() == 4 { (down, up) } else { (up, down) };
        assert_eq!(straight.len(), 2);
        assert_eq!(straight[0].0, straight[1].0);
        assert_eq!(split[0].0, split[1].0);
        assert_eq!(split[1].1, split[2].1);
        assert_eq!(split[2].0, split[3].0);
        assert!(split[0].0 < straight[0].0 && straight[0].0 < split[2].0);
    }

    #[test]
    fn minimum_difference_handles_nan_like_java() {
        let values = vec![1.0, f64::NAN, 3.0, f64::NAN];
        let result = OrthogonalRoutingGenerator::minimum_difference(&values);
        assert!(
            result.is_nan(),
            "expected NaN minimum difference when NaN is present"
        );
    }
}
