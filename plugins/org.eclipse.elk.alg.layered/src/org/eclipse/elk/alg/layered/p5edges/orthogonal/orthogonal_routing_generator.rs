use std::collections::VecDeque;

use rustc_hash::FxHashMap;

use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{IElkProgressMonitor, Random};
use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

use crate::org::eclipse::elk::alg::layered::graph::{ArenaSync, LGraph, LNodeRef};
use crate::org::eclipse::elk::alg::layered::options::{InternalProperties, PortType};
use crate::org::eclipse::elk::alg::layered::p5edges::orthogonal::direction::base_routing_direction_strategy::RoutingDirectionStrategy;
use crate::org::eclipse::elk::alg::layered::p5edges::orthogonal::direction::routing_direction::RoutingDirection;
use crate::org::eclipse::elk::alg::layered::p5edges::orthogonal::hyper_edge_cycle_detector::{
    HyperEdgeCycleDetector, SegmentDep,
};
use crate::org::eclipse::elk::alg::layered::p5edges::orthogonal::hyper_edge_segment::{HyperEdgeSegment, HyperEdgeSegmentRef};
use crate::org::eclipse::elk::alg::layered::p5edges::orthogonal::hyper_edge_segment_dependency::{
    DependencyType, HyperEdgeSegmentDependency, CRITICAL_DEPENDENCY_WEIGHT,
};
use crate::org::eclipse::elk::alg::layered::p5edges::orthogonal::hyper_edge_segment_splitter::HyperEdgeSegmentSplitter;

pub struct OrthogonalRoutingGenerator {
    routing_direction: RoutingDirection,
    routing_strategy: RoutingDirectionStrategy,
    edge_spacing: f64,
    conflict_threshold: f64,
    critical_conflict_threshold: f64,
    debug_prefix: Option<String>,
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
        let mut port_to_segment_map: FxHashMap<usize, HyperEdgeSegmentRef> = FxHashMap::default();
        let mut edge_segments: Vec<HyperEdgeSegmentRef> = Vec::new();

        self.create_hyper_edge_segments(
            source_layer_nodes,
            self.routing_strategy.get_source_port_side(),
            &mut edge_segments,
            &mut port_to_segment_map,
            sync,
        );
        self.create_hyper_edge_segments(
            target_layer_nodes,
            self.routing_strategy.get_target_port_side(),
            &mut edge_segments,
            &mut port_to_segment_map,
            sync,
        );
        self.trace_segments("initial", &edge_segments);

        // Pre-extract flat segment extents and connection coordinates once for both
        // minimum-distance computation and dependency detection (eliminating RefCell churn).
        let num_segs = edge_segments.len();
        let mut seg_start = Vec::with_capacity(num_segs);
        let mut seg_end = Vec::with_capacity(num_segs);
        let mut seg_active = Vec::with_capacity(num_segs);
        let mut has_incoming_coords = Vec::with_capacity(num_segs);
        let mut out_offsets = Vec::with_capacity(num_segs + 1);
        let mut out_coords: Vec<f64> = Vec::new();
        let mut in_offsets = Vec::with_capacity(num_segs + 1);
        let mut in_coords: Vec<f64> = Vec::new();
        let mut active_indices: Vec<usize> = Vec::with_capacity(num_segs);
        let mut all_active_ordered = true;
        out_offsets.push(0);
        in_offsets.push(0);
        for (idx, segment) in edge_segments.iter().enumerate() {
            let g = segment.borrow();
            let s = g.start_coordinate();
            let e = g.end_coordinate();
            let is_active = (s - e).abs() >= Self::TOLERANCE;
            seg_start.push(s);
            seg_end.push(e);
            seg_active.push(is_active);
            if is_active {
                if !s.is_finite() || !e.is_finite() || s > e {
                    all_active_ordered = false;
                }
                active_indices.push(idx);
            }
            let out_slice = g.outgoing_connection_coordinates();
            out_coords.extend_from_slice(out_slice);
            out_offsets.push(out_coords.len());
            let in_slice = g.incoming_connection_coordinates();
            has_incoming_coords.push(!in_slice.is_empty());
            in_coords.extend_from_slice(in_slice);
            in_offsets.push(in_coords.len());
        }

        let min_incoming = Self::minimum_difference(&in_coords);
        let min_outgoing = Self::minimum_difference(&out_coords);
        self.critical_conflict_threshold =
            Self::CRITICAL_CONFLICT_THRESHOLD_FACTOR * min_incoming.min(min_outgoing);

        let max_thresh = self.conflict_threshold.max(self.critical_conflict_threshold);
        let can_interval_skip = max_thresh.is_finite() && max_thresh >= 0.0;
        let use_sweep_line = can_interval_skip && all_active_ordered;

        let mut deps: Vec<SegmentDep> = Vec::new();
        let mut crit_deps: Vec<SegmentDep> = Vec::new();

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
            #[derive(Clone, Copy)]
            struct ActiveSeg {
                idx: u32,
                is_simple: bool,
                start: f64,
                end: f64,
                out0: f64,
                in0: f64,
            }

            let mut active_segs: Vec<ActiveSeg> = active_indices
                .iter()
                .map(|&idx| {
                    let os = out_offsets[idx];
                    let oe = out_offsets[idx + 1];
                    let is = in_offsets[idx];
                    let ie = in_offsets[idx + 1];
                    let is_simple = oe - os == 1 && ie - is == 1;
                    ActiveSeg {
                        idx: idx as u32,
                        is_simple,
                        start: seg_start[idx],
                        end: seg_end[idx],
                        out0: if is_simple { out_coords[os] } else { 0.0 },
                        in0: if is_simple { in_coords[is] } else { 0.0 },
                    }
                })
                .collect();
            active_segs.sort_unstable_by(|a, b| {
                a.start.total_cmp(&b.start).then_with(|| a.idx.cmp(&b.idx))
            });

            let crit_t = self.critical_conflict_threshold;
            let conf_t = self.conflict_threshold;
            let active_len = active_segs.len();
            for pos_a in 0..active_len {
                let a = active_segs[pos_a];
                let a_end = a.end;
                for &b in &active_segs[(pos_a + 1)..active_len] {
                    if a_end < b.start - max_thresh {
                        break;
                    }
                    if a.is_simple && b.is_simple {
                        // Inline 1-in/1-out scalar fast path: zero scattered memory gathers,
                        // zero loop overhead, bit-identical to `evaluate_pair`.
                        let (s1, e1, o1, i1, pi, s2, e2, o2, i2, pj) = if a.idx < b.idx {
                            (a.start, a.end, a.out0, a.in0, a.idx, b.start, b.end, b.out0, b.in0, b.idx)
                        } else {
                            (b.start, b.end, b.out0, b.in0, b.idx, a.start, a.end, a.out0, a.in0, a.idx)
                        };
                        let c1 = if o1 > i2 - crit_t && o1 < i2 + crit_t {
                            Self::CRITICAL_CONFLICTS_DETECTED
                        } else if o1 > i2 - conf_t && o1 < i2 + conf_t {
                            1
                        } else {
                            0
                        };
                        let c2 = if o2 > i1 - crit_t && o2 < i1 + crit_t {
                            Self::CRITICAL_CONFLICTS_DETECTED
                        } else if o2 > i1 - conf_t && o2 < i1 + conf_t {
                            1
                        } else {
                            0
                        };
                        if c1 == Self::CRITICAL_CONFLICTS_DETECTED
                            || c2 == Self::CRITICAL_CONFLICTS_DETECTED
                        {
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
                            let cr1 = i32::from(o1 >= s2 && o1 <= e2)
                                + i32::from(i2 >= s1 && i2 <= e1);
                            let cr2 = i32::from(o2 >= s1 && o2 <= e1)
                                + i32::from(i1 >= s2 && i1 <= e2);
                            let d1 = Self::CONFLICT_PENALTY * c1 + Self::CROSSING_PENALTY * cr1;
                            let d2 = Self::CONFLICT_PENALTY * c2 + Self::CROSSING_PENALTY * cr2;
                            if d1 < d2 {
                                deps.push(SegmentDep {
                                    source: pi,
                                    target: pj,
                                    weight: d2 - d1,
                                    is_critical: false,
                                });
                            } else if d1 > d2 {
                                deps.push(SegmentDep {
                                    source: pj,
                                    target: pi,
                                    weight: d1 - d2,
                                    is_critical: false,
                                });
                            } else if d1 > 0 && d2 > 0 {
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
                        let (i, j) = if a.idx < b.idx {
                            (a.idx as usize, b.idx as usize)
                        } else {
                            (b.idx as usize, a.idx as usize)
                        };
                        evaluate_pair(
                            self,
                            i,
                            j,
                            &seg_start,
                            &seg_end,
                            &out_offsets,
                            &out_coords,
                            &in_offsets,
                            &in_coords,
                            &mut deps,
                            &mut crit_deps,
                        );
                    }
                }
            }
        } else {
            for i in 0..num_segs {
                if !seg_active[i] {
                    continue;
                }
                let he1_start = seg_start[i];
                let he1_end = seg_end[i];
                for j in (i + 1)..num_segs {
                    if !seg_active[j] {
                        continue;
                    }
                    if can_interval_skip
                        && (he1_end < seg_start[j] - max_thresh
                            || seg_end[j] < he1_start - max_thresh)
                    {
                        continue;
                    }
                    evaluate_pair(
                        self,
                        i,
                        j,
                        &seg_start,
                        &seg_end,
                        &out_offsets,
                        &out_coords,
                        &in_offsets,
                        &in_coords,
                        &mut deps,
                        &mut crit_deps,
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
        let critical_cycle_mark = if crit_deps.len() >= 2 {
            let crit_mark = HyperEdgeCycleDetector::detect_cycles_flat(
                num_segs,
                &crit_deps,
                true,
                use_sweep_line,
                &mut random,
            );
            if crit_deps
                .iter()
                .any(|d| crit_mark[d.source as usize] > crit_mark[d.target as usize])
            {
                Some(crit_mark)
            } else {
                None
            }
        } else {
            None
        };

        if critical_cycle_mark.is_none() {
            // Fast flat-arena path: zero Rc<RefCell<HyperEdgeSegmentDependency>> allocations
            // and zero O(deg) Vec remove/reverse scans.
            self.trace_segments("after_critical", &edge_segments);
            let mark = HyperEdgeCycleDetector::detect_cycles_flat(
                num_segs,
                &deps,
                false,
                use_sweep_line,
                &mut random,
            );
            for dep in &mut deps {
                if mark[dep.source as usize] > mark[dep.target as usize] {
                    if dep.weight == 0 {
                        dep.weight = -1;
                    } else {
                        std::mem::swap(&mut dep.source, &mut dep.target);
                    }
                }
            }
            self.trace_segments("after_noncritical", &edge_segments);

            let slots = Self::topological_numbering_flat(num_segs, &deps, &has_incoming_coords);
            let mut rank_count = -1;
            for (idx, segment) in edge_segments.iter().enumerate() {
                if !seg_active[idx] {
                    continue;
                }
                let slot = slots[idx];
                segment.borrow_mut().set_routing_slot(slot);
                let segment_guard = segment.borrow();
                rank_count = rank_count.max(slot);
                self.routing_strategy.calculate_bend_points(
                    &segment_guard,
                    start_pos,
                    self.edge_spacing,
                    sync,
                );
            }

            self.routing_strategy.clear_created_junction_points();
            return rank_count + 1;
        }

        // Genuine critical cycle splitting path: stably restore exact (i, j) pair order,
        // materialize Rc dependencies for HyperEdgeSegmentSplitter, reuse `crit_mark`
        // (preserving exact RNG state), then finish normally.
        let crit_mark = critical_cycle_mark.unwrap();
        if use_sweep_line {
            deps.sort_by_key(|d| (d.source.min(d.target), d.source.max(d.target)));
        }
        for dep in &deps {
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
        self.trace_segments("after_critical", &edge_segments);

        Self::break_non_critical_cycles(&edge_segments, &mut random);
        self.trace_segments("after_noncritical", &edge_segments);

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
        rank_count + 1
    }

    fn trace_segments(&self, label: &str, edge_segments: &[HyperEdgeSegmentRef]) {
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

        for (idx, segment) in edge_segments.iter().enumerate() {
            let seg = segment.borrow();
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
        hyper_edges: &mut Vec<HyperEdgeSegmentRef>,
        port_map: &mut FxHashMap<usize, HyperEdgeSegmentRef>,
        sync: &ArenaSync,
    ) {
        if let Some(nodes) = nodes {
            for node in nodes {
                let ports = node
                    .lock()
                    .ports_by_type_and_side(PortType::Output, port_side);
                for port in ports {
                    let key = port_key(&port);
                    let entry = port_map.get(&key).cloned();
                    let segment = if let Some(existing) = entry {
                        existing
                    } else {
                        let segment = HyperEdgeSegment::new(self.routing_direction);
                        hyper_edges.push(segment.clone());
                        segment
                    };
                    if !port_map.contains_key(&key) {
                        HyperEdgeSegment::add_port_positions(&segment, &port, port_map, sync);
                    }
                }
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

    fn topological_numbering_flat(
        n: usize,
        deps: &[SegmentDep],
        has_incoming_coords: &[bool],
    ) -> Vec<i32> {
        let mut in_deg = vec![0i32; n];
        let mut out_deg = vec![0i32; n];
        for dep in deps {
            if dep.weight < 0 {
                continue;
            }
            out_deg[dep.source as usize] += 1;
            in_deg[dep.target as usize] += 1;
        }

        let mut out_offsets = Vec::with_capacity(n + 1);
        let mut in_offsets = Vec::with_capacity(n + 1);
        let mut out_sum = 0usize;
        let mut in_sum = 0usize;
        out_offsets.push(0);
        in_offsets.push(0);
        for i in 0..n {
            out_sum += out_deg[i] as usize;
            in_sum += in_deg[i] as usize;
            out_offsets.push(out_sum);
            in_offsets.push(in_sum);
        }

        let mut out_targets = vec![0usize; out_sum];
        let mut in_sources = vec![0usize; in_sum];
        let mut out_cursor = out_offsets[..n].to_vec();
        let mut in_cursor = in_offsets[..n].to_vec();
        for dep in deps {
            if dep.weight < 0 {
                continue;
            }
            let src = dep.source as usize;
            let tgt = dep.target as usize;
            let po = out_cursor[src];
            out_cursor[src] = po + 1;
            out_targets[po] = tgt;
            let pi = in_cursor[tgt];
            in_cursor[tgt] = pi + 1;
            in_sources[pi] = src;
        }

        let mut slots = vec![0i32; n];
        let mut sources: VecDeque<usize> = VecDeque::new();
        let mut rightward_targets: VecDeque<usize> = VecDeque::new();
        for i in 0..n {
            if in_deg[i] == 0 {
                sources.push_back(i);
            }
            if out_deg[i] == 0 && !has_incoming_coords[i] {
                rightward_targets.push_back(i);
            }
        }

        let mut max_rank = -1;
        while let Some(node) = sources.pop_front() {
            let new_slot = slots[node] + 1;
            for &tgt in &out_targets[out_offsets[node]..out_offsets[node + 1]] {
                if slots[tgt] < new_slot {
                    slots[tgt] = new_slot;
                }
                if slots[tgt] > max_rank {
                    max_rank = slots[tgt];
                }
                in_deg[tgt] -= 1;
                if in_deg[tgt] == 0 {
                    sources.push_back(tgt);
                }
            }
        }

        if max_rank > -1 {
            for &node in &rightward_targets {
                slots[node] = max_rank;
            }
            while let Some(node) = rightward_targets.pop_front() {
                let new_slot = slots[node] - 1;
                for &src in &in_sources[in_offsets[node]..in_offsets[node + 1]] {
                    if has_incoming_coords[src] {
                        continue;
                    }
                    if slots[src] > new_slot {
                        slots[src] = new_slot;
                    }
                    out_deg[src] -= 1;
                    if out_deg[src] == 0 {
                        rightward_targets.push_back(src);
                    }
                }
            }
        }

        slots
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
    fn minimum_difference_handles_nan_like_java() {
        let values = vec![1.0, f64::NAN, 3.0, f64::NAN];
        let result = OrthogonalRoutingGenerator::minimum_difference(&values);
        assert!(
            result.is_nan(),
            "expected NaN minimum difference when NaN is present"
        );
    }
}
