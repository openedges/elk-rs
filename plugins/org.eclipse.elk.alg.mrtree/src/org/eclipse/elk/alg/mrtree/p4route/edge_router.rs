use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_phase::ILayoutPhase;
use org_eclipse_elk_core::org::eclipse::elk::core::alg::layout_processor_configuration::LayoutProcessorConfiguration;
use org_eclipse_elk_core::org::eclipse::elk::core::math::kvector::KVector;
use org_eclipse_elk_core::org::eclipse::elk::core::options::direction::Direction;
use org_eclipse_elk_core::org::eclipse::elk::core::util::java_math::java_double_compare;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{IElkProgressMonitor, Pair};

use crate::org::eclipse::elk::alg::mrtree::graph::{TEdgeRef, TGraphRef, TNodeRef};
use crate::org::eclipse::elk::alg::mrtree::intermediate::IntermediateProcessorStrategy;
use crate::org::eclipse::elk::alg::mrtree::options::{
    EdgeRoutingMode, InternalProperties, MrTreeOptions,
};
use crate::org::eclipse::elk::alg::mrtree::p4route::MultiLevelEdgeNodeNodeGap;
use crate::org::eclipse::elk::alg::mrtree::tree_layout_phases::TreeLayoutPhases;
use crate::org::eclipse::elk::alg::mrtree::tree_util::TreeUtil;

/// Pre-extracted node data for SoA access — single lock per node.
struct NodeData {
    index: usize,
    name_is_index: bool,
    level: i32,
    pos: KVector,
    size: KVector,
    level_min: f64,
    level_max: f64,
    is_super_root: bool,
}

/// Pre-computed aggregate graph statistics from node data.
struct GraphStats {
    avg_center_h: f64,
    avg_center_v: f64,
    max_extent_h: f64,
    max_extent_v: f64,
    min_extent_h: f64,
    min_extent_v: f64,
}

impl GraphStats {
    fn average_center(&self, horizontal: bool) -> f64 {
        if horizontal {
            self.avg_center_h
        } else {
            self.avg_center_v
        }
    }

    fn max_node_extent(&self, horizontal: bool, padding: f64) -> f64 {
        if horizontal {
            self.max_extent_h + padding
        } else {
            self.max_extent_v + padding
        }
    }

    fn min_node_extent(&self, horizontal: bool, padding: f64) -> f64 {
        if horizontal {
            self.min_extent_h - padding
        } else {
            self.min_extent_v - padding
        }
    }
}

#[derive(Default)]
pub struct EdgeRouter;

impl EdgeRouter {
    const ONE_HALF: f64 = 0.5;
    const STEEP_END_EDGE_THRESHOLD_DISTANCE: f64 = 50.0;
    const STEEP_END_EDGE_RATIO: f64 = 5.3;
    const STEEP_END_EDGE_SAMPLE_HEIGHT: f64 = 40.0;
}

impl ILayoutPhase<TreeLayoutPhases, TGraphRef> for EdgeRouter {
    fn process(&mut self, graph: &mut TGraphRef, progress_monitor: &mut dyn IElkProgressMonitor) {
        progress_monitor.begin("Edge routing", 1.0);

        let mode = {
            let graph_guard = graph.lock();
            graph_guard
                .get_property(MrTreeOptions::EDGE_ROUTING_MODE)
                .unwrap_or(EdgeRoutingMode::AvoidOverlap)
        };

        match mode {
            EdgeRoutingMode::None => {}
            EdgeRoutingMode::MiddleToMiddle => self.middle_to_middle(graph),
            EdgeRoutingMode::AvoidOverlap => {
                self.avoid_overlap(graph);
                // The edge list holds every edge twice (as in Java); routing an edge locks
                // only the edge and its nodes, so the list is read under the graph lock.
                let graph_guard = graph.lock();
                for edge in graph_guard.edges() {
                    if edge.lock().bend_points_ref().len() < 2 {
                        self.middle_to_middle_edge_route(edge);
                    }
                }
            }
        }

        progress_monitor.done();
    }

    fn get_layout_processor_configuration(
        &self,
        _graph: &TGraphRef,
    ) -> Option<LayoutProcessorConfiguration<TreeLayoutPhases, TGraphRef>> {
        let mut config = LayoutProcessorConfiguration::create();
        config
            .before(TreeLayoutPhases::P4EdgeRouting)
            .add(Arc::new(IntermediateProcessorStrategy::LevelCoords))
            .add(Arc::new(IntermediateProcessorStrategy::CompactionProc))
            .add(Arc::new(IntermediateProcessorStrategy::GraphBoundsProc));
        Some(config)
    }
}

/// Build SoA node data map and aggregate graph stats from all nodes — single lock per node.
fn build_node_data(
    nodes: &[TNodeRef],
) -> (FxHashMap<usize, NodeData>, GraphStats) {
    let mut data = FxHashMap::with_capacity_and_hasher(nodes.len(), Default::default());
    let mut sum_h = 0.0_f64;
    let mut sum_v = 0.0_f64;
    let mut max_h = f64::MIN;
    let mut max_v = f64::MIN;
    let mut min_h = f64::MAX;
    let mut min_v = f64::MAX;
    let mut count = 0usize;

    for (index, node) in nodes.iter().enumerate() {
        let key = Arc::as_ptr(node) as usize;
        {
            let guard = node.lock();
            let level = guard
                .get_property(MrTreeOptions::TREE_LEVEL)
                .unwrap_or(0);
            let pos = *guard.position_ref();
            let size = *guard.size_ref();
            let level_min = guard
                .get_property(InternalProperties::LEVELMIN)
                .unwrap_or(0.0);
            let level_max = guard
                .get_property(InternalProperties::LEVELMAX)
                .unwrap_or(0.0);
            let is_super_root = guard
                .label()
                .map(|label| label == "SUPER_ROOT")
                .unwrap_or(false);

            sum_h += pos.y + size.y / 2.0;
            sum_v += pos.x + size.x / 2.0;
            let ext_h = pos.y + size.y;
            let ext_v = pos.x + size.x;
            if ext_h > max_h {
                max_h = ext_h;
            }
            if ext_v > max_v {
                max_v = ext_v;
            }
            if pos.y < min_h {
                min_h = pos.y;
            }
            if pos.x < min_v {
                min_v = pos.x;
            }
            count += 1;

            data.insert(
                key,
                NodeData {
                    index,
                    name_is_index: guard.id() as usize == index && guard.label().unwrap_or_default().is_empty(),
                    level,
                    pos,
                    size,
                    level_min,
                    level_max,
                    is_super_root,
                },
            );
        }
    }

    let stats = if count > 0 {
        GraphStats {
            avg_center_h: sum_h / count as f64,
            avg_center_v: sum_v / count as f64,
            max_extent_h: max_h,
            max_extent_v: max_v,
            min_extent_h: min_h,
            min_extent_v: min_v,
        }
    } else {
        GraphStats {
            avg_center_h: 0.0,
            avg_center_v: 0.0,
            max_extent_h: 0.0,
            max_extent_v: 0.0,
            min_extent_h: 0.0,
            min_extent_v: 0.0,
        }
    };

    (data, stats)
}

#[inline]
fn nd_level(nd: &FxHashMap<usize, NodeData>, node: &TNodeRef) -> i32 {
    nd.get(&(Arc::as_ptr(node) as usize))
        .map(|d| d.level)
        .unwrap_or(0)
}

#[inline]
fn nd_pos(nd: &FxHashMap<usize, NodeData>, node: &TNodeRef) -> KVector {
    nd.get(&(Arc::as_ptr(node) as usize))
        .map(|d| d.pos)
        .unwrap_or_default()
}

#[inline]
fn nd_size(nd: &FxHashMap<usize, NodeData>, node: &TNodeRef) -> KVector {
    nd.get(&(Arc::as_ptr(node) as usize))
        .map(|d| d.size)
        .unwrap_or_default()
}

#[inline]
fn nd_level_min(nd: &FxHashMap<usize, NodeData>, node: &TNodeRef) -> f64 {
    nd.get(&(Arc::as_ptr(node) as usize))
        .map(|d| d.level_min)
        .unwrap_or(0.0)
}

#[inline]
fn nd_level_max(nd: &FxHashMap<usize, NodeData>, node: &TNodeRef) -> f64 {
    nd.get(&(Arc::as_ptr(node) as usize))
        .map(|d| d.level_max)
        .unwrap_or(0.0)
}

#[derive(Clone, Copy)]
struct IncidentEdge<'a> {
    edge: &'a TEdgeRef,
    cycle_inducing: bool,
    /// The x coordinate of the source, by which Java `getAllIncomingEdges` sorts.
    source_x: f64,
}

struct SpecialEdge<'a> {
    edge: &'a TEdgeRef,
    source: TNodeRef,
    target: TNodeRef,
}

#[derive(Default)]
struct IncidentEdges<'a> {
    /// `(edge, primary_sort_coord, secondary_x_tie_breaker)`
    outgoing: Vec<(IncidentEdge<'a>, f64, f64)>,
    incoming: SmallVec<[IncidentEdge<'a>; 1]>,
}

struct RoutingEdges<'a> {
    incident: Vec<IncidentEdges<'a>>,
    special: Vec<SpecialEdge<'a>>,
}

fn classify_edges<'a>(
    edges: &'a [TEdgeRef],
    nd: &FxHashMap<usize, NodeData>,
    node_count: usize,
    direction: Direction,
) -> RoutingEdges<'a> {
    let dir_vec = TreeUtil::get_direction_vector(direction);
    let mut incident: Vec<IncidentEdges<'a>> = (0..node_count)
        .map(|_| IncidentEdges::default())
        .collect();
    let mut special = Vec::new();
    let mut check_names = false;
    let mut seen = FxHashSet::with_capacity_and_hasher(edges.len(), Default::default());

    for edge in edges {
        if !seen.insert(Arc::as_ptr(edge)) {
            continue;
        }
        let (source, target) = {
            let guard = edge.lock();
            match (guard.source(), guard.target()) {
                (Some(s), Some(t)) => (s, t),
                _ => continue,
            }
        };
        let source_data = nd.get(&(Arc::as_ptr(&source) as usize));
        let target_data = nd.get(&(Arc::as_ptr(&target) as usize));
        let source_level = source_data.map(|d| d.level).unwrap_or(0);
        let target_level = target_data.map(|d| d.level).unwrap_or(0);

        // Java compares the `Integer` levels of the two nodes with `!=`, by identity: the
        // levels from -128 to 127 are cached objects, and two nodes have different objects for
        // a larger level, so an edge within such a level counts as one between two levels.
        let different_levels = source_level != target_level
            || (!(-128..=127).contains(&source_level) && !Arc::ptr_eq(&source, &target));
        if different_levels {
            // With index-named nodes and at most one incoming edge per target,
            // every source/target display-name pair is already unique.
            check_names |= !source_data.is_some_and(|d| d.name_is_index)
                || !target_data.is_some_and(|d| d.name_is_index && incident[d.index].incoming.is_empty());
            let source_pos = source_data.map(|d| d.pos).unwrap_or_default();
            let target_pos = target_data.map(|d| d.pos).unwrap_or_default();
            let edge_vec =
                KVector::with_values(target_pos.x - source_pos.x, target_pos.y - source_pos.y);
            let entry = IncidentEdge {
                edge,
                cycle_inducing: dir_vec.dot_product(&edge_vec) <= 0.0,
                source_x: source_pos.x,
            };
            if let Some(data) = source_data.filter(|data| !data.is_super_root) {
                let target_coord = if direction.is_horizontal() {
                    target_pos.y
                } else {
                    target_pos.x
                };
                incident[data.index]
                    .outgoing
                    .push((entry, target_coord, target_pos.x));
            }
            if let Some(data) = target_data.filter(|data| !data.is_super_root) {
                incident[data.index].incoming.push(entry);
            }
        }

        // The special pass only handles edges spanning multiple levels,
        // edges within one level, and backwards edges.
        if target_level - source_level != 1 {
            special.push(SpecialEdge { edge, source, target });
        }
    }
    if check_names {
        let mut names = FxHashSet::default();
        for node in &mut incident {
            if node.outgoing.len() > 1 {
                names.clear();
                node.outgoing
                    .retain(|(entry, _, _)| names.insert(entry.edge.lock().to_string()));
            }
            if node.incoming.len() > 1 {
                names.clear();
                node.incoming.retain(|entry| names.insert(entry.edge.lock().to_string()));
            }
        }
    }
    RoutingEdges { incident, special }
}

/// Build level → nodes map, pre-sorted by position. O(N).
/// Replaces O(N) filtering per level in avoid_overlap_special_edges.
fn build_level_nodes(
    nodes: &[TNodeRef],
    nd: &FxHashMap<usize, NodeData>,
    direction: Direction,
) -> Vec<Vec<TNodeRef>> {
    let max_level = nodes.iter().map(|n| nd_level(nd, n)).max().unwrap_or(0);
    let len = (max_level + 1).max(0) as usize;
    let mut levels: Vec<Vec<TNodeRef>> = vec![Vec::new(); len];
    for node in nodes {
        let level = nd_level(nd, node);
        if level >= 0 && (level as usize) < len {
            levels[level as usize].push(node.clone());
        }
    }
    // Pre-sort each level by position (Java `Double.compare`, a stable sort)
    for level_vec in &mut levels {
        if direction.is_horizontal() {
            level_vec.sort_by(|a, b| java_double_compare(nd_pos(nd, a).y, nd_pos(nd, b).y));
        } else {
            level_vec.sort_by(|a, b| java_double_compare(nd_pos(nd, a).x, nd_pos(nd, b).x));
        }
    }
    levels
}

impl EdgeRouter {
    fn middle_to_middle(&self, graph: &TGraphRef) {
        let graph_guard = graph.lock();
        for edge in graph_guard.edges() {
            self.middle_to_middle_edge_route(edge);
        }
    }

    fn middle_to_middle_edge_route(&self, edge: &TEdgeRef) {
        let (source, target) = {
            let edge_guard = edge.lock();
            (edge_guard.source(), edge_guard.target())
        };
        let (Some(source), Some(target)) = (source, target) else {
            return;
        };

        let (source_point, target_point, source_size, target_size) = {
            let source_guard = source.lock();
            let target_guard = target.lock();
            let source_pos = source_guard.position_ref();
            let source_size = *source_guard.size_ref();
            let target_pos = target_guard.position_ref();
            let target_size = *target_guard.size_ref();
            (
                KVector::with_values(
                    source_pos.x + source_size.x / 2.0,
                    source_pos.y + source_size.y / 2.0,
                ),
                KVector::with_values(
                    target_pos.x + target_size.x / 2.0,
                    target_pos.y + target_size.y / 2.0,
                ),
                source_size,
                target_size,
            )
        };

        {
            let mut edge_guard = edge.lock();
            let bend_points = edge_guard.bend_points();
            bend_points.insert(0, source_point);
            bend_points.add_vector(target_point);

            if bend_points.len() >= 2 {
                let mut source_border = bend_points.get(0);
                let next = bend_points.get(1);
                TreeUtil::to_node_border(&mut source_border, &next, &source_size);
                bend_points.set(0, source_border);

                let last_index = bend_points.len() - 1;
                let mut target_border = bend_points.get(last_index);
                let prev = bend_points.get(last_index - 1);
                TreeUtil::to_node_border(&mut target_border, &prev, &target_size);
                bend_points.set(last_index, target_border);
            }
        }
    }

    fn avoid_overlap(&self, graph: &TGraphRef) {
        // Single graph lock: extract all properties + nodes + edges
        let (nodes, edges, node_bendpoint_padding, edge_end_texture_padding, direction, graph_bounds) = {
            let g = graph.lock();
            (
                g.nodes().clone(),
                g.edges().clone(),
                g.get_property(MrTreeOptions::SPACING_EDGE_NODE)
                    .unwrap_or(0.0),
                g.get_property(MrTreeOptions::EDGE_END_TEXTURE_LENGTH)
                    .unwrap_or(0.0),
                g.get_property(MrTreeOptions::DIRECTION)
                    .unwrap_or(Direction::Down),
                (
                    g.get_property(InternalProperties::GRAPH_XMIN).unwrap_or(0.0),
                    g.get_property(InternalProperties::GRAPH_XMAX).unwrap_or(0.0),
                    g.get_property(InternalProperties::GRAPH_YMIN).unwrap_or(0.0),
                    g.get_property(InternalProperties::GRAPH_YMAX).unwrap_or(0.0),
                ),
            )
        };

        // SoA: pre-extract all node data + graph stats in single pass
        let (nd, stats) = build_node_data(&nodes);
        let mut routing = classify_edges(&edges, &nd, nodes.len(), direction);
        self.avoid_overlap_set_start_points(
            direction, node_bendpoint_padding, &nd, &mut routing.incident, &nodes,
        );
        if !routing.special.is_empty() {
            let level_nodes = build_level_nodes(&nodes, &nd, direction);
            self.avoid_overlap_special_edges(
                direction, node_bendpoint_padding, edge_end_texture_padding, &nd,
                &stats, graph_bounds, &level_nodes, &routing.special,
            );
        }
        self.avoid_overlap_set_end_points(
            direction, node_bendpoint_padding, edge_end_texture_padding, &nd, &routing.incident, &nodes,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn avoid_overlap_special_edges(
        &self,
        direction: Direction,
        node_bendpoint_padding: f64,
        edge_end_texture_padding: f64,
        nd: &FxHashMap<usize, NodeData>,
        stats: &GraphStats,
        graph_bounds: (f64, f64, f64, f64),
        level_nodes: &[Vec<TNodeRef>],
        edges: &[SpecialEdge<'_>],
    ) {
        let mut side_one_edges = 0;
        let mut side_two_edges = 0;
        let mut node_gaps: FxHashMap<u64, MultiLevelEdgeNodeNodeGap> = FxHashMap::default();

        let max_level = level_nodes.len() as i32;
        let mut outs_per_level = vec![0_i32; max_level.max(0) as usize];
        let mut ins_per_level = vec![0_i32; max_level.max(0) as usize];

        for special in edges {
            let edge = special.edge;
            let source = &special.source;
            let target = &special.target;
            let source_level = nd_level(nd, source);
            let target_level = nd_level(nd, target);
            let level_diff = target_level - source_level;
            if level_diff > 1 {
                let source_pos = nd_pos(nd, source);
                let target_pos = nd_pos(nd, target);
                for cur_level in (source_level + 1)..target_level {
                    // Use pre-built level→nodes map (already sorted by position)
                    let empty_vec = Vec::new();
                    let next_level_nodes = if cur_level >= 0 && (cur_level as usize) < level_nodes.len() {
                        &level_nodes[cur_level as usize]
                    } else {
                        &empty_vec
                    };

                    let interpolation =
                        (cur_level - source_level) as f64 / (target_level - source_level) as f64;
                    let mut index = 0usize;
                    while index < next_level_nodes.len() {
                        let pos = nd_pos(nd, &next_level_nodes[index]);
                        let projection = if direction.is_horizontal() {
                            source_pos.y * (1.0 - interpolation) + target_pos.y * interpolation
                        } else {
                            source_pos.x * (1.0 - interpolation) + target_pos.x * interpolation
                        };
                        if (if direction.is_horizontal() {
                            pos.y
                        } else {
                            pos.x
                        }) > projection
                        {
                            break;
                        }
                        index += 1;
                    }

                    if !next_level_nodes.is_empty() {
                        // Java: the last bend point, which the start points or an earlier level
                        // of this edge placed, or else the position of the source.
                        let start = {
                            let guard = edge.lock();
                            let bends = guard.bend_points_ref();
                            if bends.is_empty() {
                                source_pos
                            } else {
                                bends.get_last()
                            }
                        };

                        let last_node = next_level_nodes.last().unwrap();
                        let first_node = next_level_nodes.first().unwrap();
                        let last_pos = nd_pos(nd, last_node);
                        let last_size = nd_size(nd, last_node);
                        let last = KVector::with_values(
                            last_pos.x + last_size.x,
                            last_pos.y + last_size.y,
                        );
                        let first_pos = nd_pos(nd, first_node);
                        let first_size = nd_size(nd, first_node);
                        let first = KVector::with_values(
                            first_pos.x + first_size.x,
                            first_pos.y + first_size.y,
                        );

                        if direction.is_horizontal() {
                            if index >= next_level_nodes.len().saturating_sub(1)
                                && start.y > last.y
                                && target_pos.y > last.y
                            {
                                continue;
                            }
                            if index == 0 && start.y < first.x && target_pos.y < first.y {
                                continue;
                            }
                        } else {
                            if index >= next_level_nodes.len().saturating_sub(1)
                                && start.x > last.x
                                && target_pos.x > last.x
                            {
                                continue;
                            }
                            if index == 0 && start.x < first.x && target_pos.x < first.x {
                                continue;
                            }
                        }
                    }

                    let (first_index, second_index) = {
                        let mut guard = edge.lock();
                        let bends = guard.bend_points();
                        let first_index = bends.len();
                        bends.add_vector(KVector::new());
                        let second_index = bends.len();
                        bends.add_vector(KVector::new());
                        (first_index, second_index)
                    };

                    let key = TreeUtil::get_unique_long(cur_level, index as i32);
                    let neighbor_one = if index == 0 {
                        None
                    } else {
                        Some(next_level_nodes[index - 1].clone())
                    };
                    let neighbor_two = if index >= next_level_nodes.len() {
                        None
                    } else {
                        Some(next_level_nodes[index].clone())
                    };

                    if let Some(gap) = node_gaps.get_mut(&key) {
                        gap.add_bend_points(edge.clone(), first_index, second_index);
                    } else {
                        let gap = MultiLevelEdgeNodeNodeGap::new(
                            neighbor_one,
                            neighbor_two,
                            edge.clone(),
                            first_index,
                            second_index,
                            direction,
                            node_bendpoint_padding,
                        );
                        node_gaps.insert(key, gap);
                    }

                    let (graph_xmin, graph_xmax, graph_ymin, graph_ymax) = graph_bounds;
                    if let Some(gap) = node_gaps.get(&key) {
                        if !direction.is_horizontal() {
                            if gap.is_on_first_node_side() {
                                if let Some(neighbor_two) = gap.neighbor_two() {
                                    let pos = nd_pos(nd, &neighbor_two);
                                    if pos.x <= graph_xmin {
                                        side_one_edges += 1;
                                    }
                                }
                            }
                            if gap.is_on_last_node_side() {
                                if let Some(neighbor_one) = gap.neighbor_one() {
                                    let pos = nd_pos(nd, &neighbor_one);
                                    let size = nd_size(nd, &neighbor_one);
                                    if pos.x + size.x >= graph_xmax {
                                        side_two_edges += 1;
                                    }
                                }
                            }
                        } else {
                            if gap.is_on_first_node_side() {
                                if let Some(neighbor_two) = gap.neighbor_two() {
                                    let pos = nd_pos(nd, &neighbor_two);
                                    if pos.y <= graph_ymin {
                                        side_one_edges += 1;
                                    }
                                }
                            }
                            if gap.is_on_last_node_side() {
                                if let Some(neighbor_one) = gap.neighbor_one() {
                                    let pos = nd_pos(nd, &neighbor_one);
                                    let size = nd_size(nd, &neighbor_one);
                                    if pos.y + size.y >= graph_ymax {
                                        side_two_edges += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            } else if level_diff == 0 {
                self.middle_to_middle_edge_route(edge);
            } else if level_diff < 0 {
                let source_level_usize = source_level.max(0) as usize;
                let target_level_usize = target_level.max(0) as usize;
                if source_level_usize < outs_per_level.len() {
                    outs_per_level[source_level_usize] += 1;
                }
                if target_level_usize < ins_per_level.len() {
                    ins_per_level[target_level_usize] += 1;
                }

                let side_edges = Pair::of(side_one_edges, side_two_edges);
                let in_outs = Pair::of(
                    ins_per_level.get(target_level_usize).copied().unwrap_or(0),
                    outs_per_level.get(source_level_usize).copied().unwrap_or(0),
                );
                let updated = self.avoid_overlap_handle_cycle_inducing_edges(
                    special,
                    direction,
                    side_edges,
                    node_bendpoint_padding,
                    edge_end_texture_padding,
                    in_outs,
                    nd,
                    stats,
                );
                side_one_edges = *updated.first();
                side_two_edges = *updated.second();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn avoid_overlap_handle_cycle_inducing_edges(
        &self,
        special: &SpecialEdge<'_>,
        direction: Direction,
        side_edges: Pair<i32, i32>,
        node_bendpoint_padding: f64,
        edge_end_texture_padding: f64,
        in_outs: Pair<i32, i32>,
        nd: &FxHashMap<usize, NodeData>,
        stats: &GraphStats,
    ) -> Pair<i32, i32>
    {
        let mut side_one_edges = *side_edges.first();
        let mut side_two_edges = *side_edges.second();

        let edge = special.edge;
        let source = &special.source;
        let target = &special.target;

        let source_pos = nd_pos(nd, source);
        let source_size = nd_size(nd, source);
        let target_pos = nd_pos(nd, target);
        let target_size = nd_size(nd, target);

        let bend_tmp = if direction.is_horizontal() {
            let middle_tree = stats.average_center(true);
            if source_pos.y + source_size.y / 2.0 > middle_tree {
                side_two_edges += 1;
                stats.max_node_extent(true, node_bendpoint_padding * side_two_edges as f64)
            } else {
                side_one_edges += 1;
                stats.min_node_extent(true, node_bendpoint_padding * side_one_edges as f64)
            }
        } else {
            let middle_tree = stats.average_center(false);
            if source_pos.x + source_size.x / 2.0 > middle_tree {
                side_two_edges += 1;
                stats.max_node_extent(false, node_bendpoint_padding * side_two_edges as f64)
            } else {
                side_one_edges += 1;
                stats.min_node_extent(false, node_bendpoint_padding * side_one_edges as f64)
            }
        };

        {
            let mut edge_guard = edge.lock();
            let bends = edge_guard.bend_points();
            if direction == Direction::Left {
                let level_min = nd_level_min(nd, source);
                bends.add_values(level_min - node_bendpoint_padding, bend_tmp);
                bends.add_values(
                    target_pos.x
                        + target_size.x
                        + node_bendpoint_padding
                        + edge_end_texture_padding,
                    bend_tmp,
                );
                bends.add_values(
                    target_pos.x
                        + target_size.x
                        + node_bendpoint_padding
                        + edge_end_texture_padding,
                    target_pos.y + target_size.y / 2.0,
                );
                bends.add_values(
                    target_pos.x + target_size.x,
                    target_pos.y + target_size.y / 2.0,
                );
            } else if direction == Direction::Right {
                let level_max = nd_level_max(nd, source);
                bends.add_values(
                    level_max + node_bendpoint_padding,
                    source_pos.y + source_size.y / 2.0,
                );
                bends.add_values(
                    source_pos.x + source_size.x + node_bendpoint_padding,
                    bend_tmp,
                );
                bends.add_values(
                    target_pos.x - node_bendpoint_padding - edge_end_texture_padding,
                    bend_tmp,
                );
                bends.add_values(
                    target_pos.x - node_bendpoint_padding - edge_end_texture_padding,
                    target_pos.y + target_size.y / 2.0,
                );
                bends.add_values(target_pos.x, target_pos.y + target_size.y / 2.0);
            } else if direction == Direction::Up {
                let level_min = nd_level_min(nd, source);
                bends.add_values(bend_tmp, level_min - node_bendpoint_padding);
                bends.add_values(
                    bend_tmp,
                    target_pos.y
                        + target_size.y
                        + node_bendpoint_padding
                        + edge_end_texture_padding,
                );
                bends.add_values(
                    target_pos.x + target_size.x / 2.0,
                    target_pos.y
                        + target_size.y
                        + node_bendpoint_padding
                        + edge_end_texture_padding,
                );
                bends.add_values(
                    target_pos.x + target_size.x / 2.0,
                    target_pos.y + target_size.y + node_bendpoint_padding,
                );
            } else {
                if !bends.is_empty() {
                    let mut last = bends.get_last();
                    last.y =
                        nd_level_max(nd, source) + node_bendpoint_padding * *in_outs.second() as f64;
                    bends.set(bends.len() - 1, last);
                }
                bends.add_values(
                    bend_tmp,
                    nd_level_max(nd, source) + node_bendpoint_padding * *in_outs.second() as f64,
                );
                bends.add_values(
                    bend_tmp,
                    target_pos.y
                        - node_bendpoint_padding * *in_outs.first() as f64
                        - edge_end_texture_padding,
                );
            }
        }

        Pair::of(side_one_edges, side_two_edges)
    }

    fn avoid_overlap_set_start_points(
        &self,
        direction: Direction,
        node_bendpoint_padding: f64,
        nd: &FxHashMap<usize, NodeData>,
        incident: &mut [IncidentEdges],
        nodes: &[TNodeRef],
    ) {
        for node in nodes {
            let data = &nd[&(Arc::as_ptr(node) as usize)];
            if data.is_super_root {
                continue;
            }
            let outs = &mut incident[data.index].outgoing;
            if outs.len() > 1 {
                // Java `getAllOutgoingEdges` sorts by the x coordinate of the target, and then
                // the edges are sorted by their first point, the target: both sorts are stable.
                if direction.is_horizontal() {
                    outs.sort_by(|a, b| {
                        java_double_compare(a.1, b.1).then_with(|| java_double_compare(a.2, b.2))
                    });
                } else {
                    outs.sort_by(|a, b| java_double_compare(a.1, b.1));
                }
            }
            let compact_level_ascension = {
                let guard = node.lock();
                if guard
                    .properties()
                    .has_property(InternalProperties::COMPACT_LEVEL_ASCENSION)
                {
                    guard
                        .get_property(InternalProperties::COMPACT_LEVEL_ASCENSION)
                        .unwrap_or(false)
                } else {
                    false
                }
            };
            if outs.is_empty() {
                continue;
            }
            let num = outs.len();
            for (i, (entry, _, _)) in outs.iter().enumerate() {
                if compact_level_ascension && !entry.cycle_inducing {
                    continue;
                }
                let edge = entry.edge;
                let interpolation = if num == 1 {
                    Self::ONE_HALF
                } else {
                    (i + 1) as f64 / (num + 1) as f64
                };
                let pos = data.pos;
                let size = data.size;
                let level_min = data.level_min;
                let level_max = data.level_max;

                {
                    let mut edge_guard = edge.lock();
                    let bends = edge_guard.bend_points();
                    if direction == Direction::Left {
                        let y = pos.y + size.y * interpolation;
                        let level_end = level_min;
                        bends.add_first_values(level_end.min(pos.x - node_bendpoint_padding), y);
                        bends.add_first_values(pos.x, y);
                    } else if direction == Direction::Right {
                        let y = pos.y + size.y * interpolation;
                        let level_end = level_max + node_bendpoint_padding;
                        bends.add_first_values(level_end, y);
                        bends.add_first_values(pos.x + size.x, y);
                    } else if direction == Direction::Up {
                        let x = pos.x + size.x * interpolation;
                        let level_end = level_min;
                        bends.add_first_values(x, (pos.y - node_bendpoint_padding).min(level_end));
                        bends.add_first_values(x, pos.y);
                    } else {
                        let x = pos.x + size.x * interpolation;
                        let level_end = level_max + node_bendpoint_padding;
                        bends.add_first_values(x, level_end);
                        bends.add_first_values(x, pos.y + size.y);
                    }
                }
            }
        }
    }

    fn avoid_overlap_set_end_points(
        &self,
        direction: Direction,
        node_bendpoint_padding: f64,
        edge_end_texture_padding: f64,
        nd: &FxHashMap<usize, NodeData>,
        incident: &[IncidentEdges],
        nodes: &[TNodeRef],
    ) {
        let mut ins = Vec::new();
        for node in nodes {
            let data = &nd[&(Arc::as_ptr(node) as usize)];
            let incoming = &incident[data.index].incoming;
            if incoming.is_empty() {
                continue;
            }
            let slice: &[IncidentEdge<'_>] = if incoming.len() == 1 {
                incoming.as_slice()
            } else {
                ins.clear();
                ins.extend_from_slice(incoming);
                // Java `getAllIncomingEdges` sorts by the x coordinate of the source, and then
                // the edges are sorted by their last point (bends may exist from the start
                // points and the special edges); both sorts are stable.
                ins.sort_by(|a, b| java_double_compare(a.source_x, b.source_x));
                let mut keyed: Vec<(f64, IncidentEdge<'_>)> = ins
                    .iter()
                    .map(|entry| {
                        let last = TreeUtil::get_last_point(entry.edge);
                        let key = if direction.is_horizontal() {
                            last.y
                        } else {
                            last.x
                        };
                        (key, *entry)
                    })
                    .collect();
                keyed.sort_by(|a, b| java_double_compare(a.0, b.0));
                ins.clear();
                ins.extend(keyed.into_iter().map(|(_, entry)| entry));
                ins.as_slice()
            };

            let num = slice.len();
            for (i, entry) in slice.iter().enumerate() {
                let edge = entry.edge;
                let is_cycle_inducing = entry.cycle_inducing;
                let interpolation = if num == 1 {
                    Self::ONE_HALF
                } else {
                    (i + 1) as f64 / (num + 1) as f64
                };

                let pos = data.pos;
                let size = data.size;
                let level_min = data.level_min;
                let level_max = data.level_max;

                {
                    let mut edge_guard = edge.lock();
                    let bends = edge_guard.bend_points();
                    if direction == Direction::Left {
                        if pos.x + size.x + edge_end_texture_padding < level_max {
                            bends.add_values(
                                level_max + node_bendpoint_padding,
                                pos.y + size.y * interpolation,
                            );
                        } else if !bends.is_empty() {
                            let last = bends.get_last();
                            let next_x = pos.x + size.x / 2.0;
                            let next_y = pos.y + size.y / 2.0;
                            let denom =
                                (last.x - next_x).abs() / Self::STEEP_END_EDGE_SAMPLE_HEIGHT;
                            if edge_end_texture_padding > 0.0
                                && (last.y - next_y).abs() / denom
                                    > Self::STEEP_END_EDGE_THRESHOLD_DISTANCE
                            {
                                if next_y > last.y {
                                    bends.add_values(
                                        pos.x
                                            + size.x
                                            + edge_end_texture_padding / Self::STEEP_END_EDGE_RATIO,
                                        pos.y + size.y * interpolation
                                            - edge_end_texture_padding / 2.0,
                                    );
                                } else {
                                    bends.add_values(
                                        pos.x
                                            + size.x
                                            + edge_end_texture_padding / Self::STEEP_END_EDGE_RATIO,
                                        pos.y
                                            + size.y * interpolation
                                            + edge_end_texture_padding / 2.0,
                                    );
                                }
                            }
                        }
                        bends.add_values(pos.x + size.x, pos.y + size.y * interpolation);
                    } else if direction == Direction::Right {
                        if pos.x - edge_end_texture_padding > level_min {
                            bends.add_values(
                                level_min - node_bendpoint_padding,
                                pos.y + size.y * interpolation,
                            );
                        } else if !bends.is_empty() {
                            let last = bends.get_last();
                            let next_x = pos.x + size.x / 2.0;
                            let next_y = pos.y + size.y / 2.0;
                            let denom =
                                (last.x - next_x).abs() / Self::STEEP_END_EDGE_SAMPLE_HEIGHT;
                            if edge_end_texture_padding > 0.0
                                && (last.y - next_y).abs() / denom
                                    > Self::STEEP_END_EDGE_THRESHOLD_DISTANCE
                            {
                                if next_y > last.y {
                                    bends.add_values(
                                        pos.x
                                            - edge_end_texture_padding / Self::STEEP_END_EDGE_RATIO,
                                        pos.y + size.y * interpolation
                                            - edge_end_texture_padding / 2.0,
                                    );
                                } else {
                                    bends.add_values(
                                        pos.x
                                            - edge_end_texture_padding / Self::STEEP_END_EDGE_RATIO,
                                        pos.y
                                            + size.y * interpolation
                                            + edge_end_texture_padding / 2.0,
                                    );
                                }
                            }
                        }
                        bends.add_values(pos.x, pos.y + size.y * interpolation);
                    } else if direction == Direction::Up {
                        if pos.y + size.y + edge_end_texture_padding < level_max {
                            bends.add_values(
                                pos.x + size.x * interpolation,
                                level_max + node_bendpoint_padding,
                            );
                        } else if !bends.is_empty() {
                            let last = bends.get_last();
                            let next_x = pos.x + size.x / 2.0;
                            let next_y = pos.y + size.y / 2.0;
                            let denom =
                                (last.y - next_y).abs() / Self::STEEP_END_EDGE_SAMPLE_HEIGHT;
                            if edge_end_texture_padding > 0.0
                                && (last.x - next_x).abs() / denom
                                    > Self::STEEP_END_EDGE_THRESHOLD_DISTANCE
                            {
                                if next_x > last.x {
                                    bends.add_values(
                                        pos.x + size.x * interpolation
                                            - edge_end_texture_padding / 2.0,
                                        pos.y
                                            + edge_end_texture_padding / Self::STEEP_END_EDGE_RATIO
                                            + size.y,
                                    );
                                } else {
                                    bends.add_values(
                                        pos.x
                                            + size.x * interpolation
                                            + edge_end_texture_padding / 2.0,
                                        pos.y
                                            + edge_end_texture_padding / Self::STEEP_END_EDGE_RATIO
                                            + size.y,
                                    );
                                }
                            }
                        }
                        bends.add_values(pos.x + size.x * interpolation, pos.y + size.y);
                    } else {
                        if is_cycle_inducing {
                            if !bends.is_empty() {
                                bends
                                    .add_values(pos.x + size.x * interpolation, bends.get_last().y);
                            }
                        } else if pos.y - edge_end_texture_padding > level_min {
                            bends.add_values(
                                pos.x + size.x * interpolation,
                                level_min - node_bendpoint_padding,
                            );
                        } else if !bends.is_empty() {
                            let last = bends.get_last();
                            let next_x = pos.x + size.x / 2.0;
                            let next_y = pos.y + size.y / 2.0;
                            let denom =
                                (last.y - next_y).abs() / Self::STEEP_END_EDGE_SAMPLE_HEIGHT;
                            if edge_end_texture_padding > 0.0
                                && (last.x - next_x).abs() / denom
                                    > Self::STEEP_END_EDGE_THRESHOLD_DISTANCE
                            {
                                if next_x > last.x {
                                    bends.add_values(
                                        pos.x + size.x * interpolation
                                            - edge_end_texture_padding / 2.0,
                                        pos.y
                                            - edge_end_texture_padding / Self::STEEP_END_EDGE_RATIO,
                                    );
                                } else {
                                    bends.add_values(
                                        pos.x
                                            + size.x * interpolation
                                            + edge_end_texture_padding / 2.0,
                                        pos.y
                                            - edge_end_texture_padding / Self::STEEP_END_EDGE_RATIO,
                                    );
                                }
                            }
                        }
                        bends.add_values(pos.x + size.x * interpolation, pos.y);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::any::Any;
    use crate::org::eclipse::elk::alg::mrtree::graph::{TEdge, TGraph, TNode};
    use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;
    use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::IPropertyValueProxy;
    use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkReflect;

    struct OnResolve<F>(F);

    impl<F: Fn() + Send + Sync> IPropertyValueProxy for OnResolve<F> {
        fn resolve_value(&self, _id: &str) -> Option<Arc<dyn Any + Send + Sync>> {
            (self.0)();
            Some(Arc::new(false))
        }
    }

    #[test]
    fn start_point_proxies_see_previous_bends_and_can_add_fallback_edges() {
        ElkReflect::register_default_clone::<f64>();
        ElkReflect::register_default_clone::<i32>();
        ElkReflect::register_default_clone::<bool>();
        ElkReflect::register_default_clone::<Direction>();
        ElkReflect::register_default_clone::<EdgeRoutingMode>();

        let mut graph = TGraph::new();
        let super_root = TNode::new_with_label(0, Some(graph.clone()), "SUPER_ROOT");
        let source = TNode::new(1, Some(graph.clone()));
        let target = TNode::new(2, Some(graph.clone()));
        target.lock().position().y = 20.0;
        target.lock().set_property(MrTreeOptions::TREE_LEVEL, Some(1));
        let first = TEdge::new(&source, &target);
        graph.lock().edges_mut().push(first.clone());
        let added = TEdge::new(&source, &target);

        let option = InternalProperties::COMPACT_LEVEL_ASCENSION.id();
        super_root.lock().properties_mut().set_property_proxy(
            option,
            Arc::new(OnResolve(|| panic!("SUPER_ROOT cannot supply start points"))),
        );
        let weak = Arc::downgrade(&graph);
        let added_edge = added.clone();
        target.lock().properties_mut().set_property_proxy(
            option,
            Arc::new(OnResolve(move || {
                assert_eq!(first.lock().bend_points_ref().len(), 2);
                weak.upgrade().unwrap().lock().edges_mut().push(added_edge.clone());
            })),
        );

        EdgeRouter.process(&mut graph, &mut BasicProgressMonitor::new());
        assert_eq!(added.lock().bend_points_ref().len(), 2);
    }
}
