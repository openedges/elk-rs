//! Java `CompactionProcessor`.
//!
//! The nodes are read into arrays, and positions are read and written as Java reads and writes
//! them while it moves the nodes one after another. Java keeps the nodes that constrain a node in
//! its `COMPACT_CONSTRAINTS` property, which nothing else reads; here they stay in an array.

use rustc_hash::FxHashMap;

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::math::kvector::KVector;
use org_eclipse_elk_core::org::eclipse::elk::core::options::direction::Direction;
use org_eclipse_elk_core::org::eclipse::elk::core::util::java_math::java_double_compare;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;

use crate::org::eclipse::elk::alg::mrtree::graph::{TGraphRef, TNodeRef};
use crate::org::eclipse::elk::alg::mrtree::options::{
    EdgeRoutingMode, InternalProperties, MrTreeOptions,
};
use crate::org::eclipse::elk::alg::mrtree::tree_util::TreeUtil;

const NO_INCOMING_EDGE_MESSAGE: &str = "org.eclipse.elk.core.UnsupportedGraphException: The \
     compaction of the tree moves a node without incoming edges that is not the root.";
const NO_PARENT_MESSAGE: &str = "org.eclipse.elk.core.UnsupportedGraphException: The \
     compaction of the tree cannot find the parent of a node among the nodes of the graph.";

#[derive(Default)]
pub struct CompactionProcessor {
    /// The smallest and the largest coordinate of each level (Java `levels`).
    levels: Vec<(f64, f64)>,
}

/// The nodes of the graph and their positions, sizes and incoming edges.
struct Nodes {
    nodes: Vec<TNodeRef>,
    index: FxHashMap<usize, usize>,
    position: Vec<KVector>,
    size: Vec<KVector>,
}

impl Nodes {
    fn read(nodes: Vec<TNodeRef>) -> Self {
        let mut index = FxHashMap::with_capacity_and_hasher(nodes.len(), Default::default());
        let mut position = Vec::with_capacity(nodes.len());
        let mut size = Vec::with_capacity(nodes.len());
        for (i, node) in nodes.iter().enumerate() {
            index.entry(node_key(node)).or_insert(i);
            let guard = node.lock();
            position.push(*guard.position_ref());
            size.push(*guard.size_ref());
        }
        Nodes {
            nodes,
            index,
            position,
            size,
        }
    }
}

impl ILayoutProcessor<TGraphRef> for CompactionProcessor {
    fn process(&mut self, graph: &mut TGraphRef, progress_monitor: &mut dyn IElkProgressMonitor) {
        progress_monitor.begin("Process compaction", 1.0);

        let (enabled, direction, node_node_spacing, routing_mode, nodes) = {
            let graph_guard = graph.lock();
            (
                graph_guard
                    .get_property(MrTreeOptions::COMPACTION)
                    .unwrap_or(false),
                graph_guard
                    .get_property(MrTreeOptions::DIRECTION)
                    .unwrap_or(Direction::Undefined),
                graph_guard
                    .get_property(MrTreeOptions::SPACING_NODE_NODE)
                    .unwrap_or(0.0),
                graph_guard
                    .get_property(MrTreeOptions::EDGE_ROUTING_MODE)
                    .unwrap_or(EdgeRoutingMode::AvoidOverlap),
                graph_guard.nodes().clone(),
            )
        };

        if !enabled {
            progress_monitor.done();
            return;
        }

        let mut graph_nodes = Nodes::read(nodes);
        self.set_up_levels(&graph_nodes, direction);
        let constraints =
            Self::compute_node_constraints(&graph_nodes, direction, node_node_spacing / 2.0 / 2.0);

        // Java sorts the node list of the graph itself, and the later processors see it sorted.
        let dir_vec = TreeUtil::get_direction_vector(direction);
        let keys: Vec<f64> = graph_nodes
            .position
            .iter()
            .map(|position| dir_vec.dot_product(position))
            .collect();
        let mut order: Vec<usize> = (0..graph_nodes.nodes.len()).collect();
        order.sort_by(|&a, &b| java_double_compare(keys[a], keys[b]));
        graph.lock().nodes_mut().clone_from(
            &order
                .iter()
                .map(|&i| graph_nodes.nodes[i].clone())
                .collect::<Vec<_>>(),
        );
        // The rank of each node in the sorted list, for `getLowestParent`.
        let mut rank = vec![0usize; order.len()];
        for (position, &i) in order.iter().enumerate() {
            rank[i] = position;
        }

        for &n in &order {
            let node = graph_nodes.nodes[n].clone();
            let is_root = node
                .lock()
                .get_property(InternalProperties::ROOT)
                .unwrap_or(false);
            if is_root {
                continue;
            }
            let dependent =
                Self::get_lowest_dependent_node(&graph_nodes, &constraints[n], direction);
            let parent = Self::get_lowest_parent(&graph_nodes, &node, &rank, &order, dir_vec);
            let size = graph_nodes.size[n];

            let mut new_pos = 0.0;
            let mut new_pos_size = 0.0;
            if let Some(d) = dependent {
                let pos = graph_nodes.position[d];
                // Java reads the position of the parent without a check.
                let p = parent.unwrap_or_else(|| panic!("{NO_INCOMING_EDGE_MESSAGE}"));
                let parent_pos = graph_nodes.position[p];
                let parent_size = graph_nodes.size[p];
                match direction {
                    Direction::Left => {
                        new_pos = pos.x - node_node_spacing - size.x;
                        if parent_pos.x - node_node_spacing - size.x < new_pos {
                            new_pos = parent_pos.x - node_node_spacing - size.x;
                        }
                        new_pos_size = new_pos + size.x;
                    }
                    Direction::Right => {
                        new_pos = pos.x + graph_nodes.size[d].x + node_node_spacing;
                        // Java compares without the width of the parent.
                        if parent_pos.x + node_node_spacing > new_pos {
                            new_pos = parent_pos.x + parent_size.x + node_node_spacing;
                        }
                        new_pos_size = new_pos + size.x;
                    }
                    Direction::Up => {
                        new_pos = pos.y - node_node_spacing - size.y;
                        if parent_pos.y - node_node_spacing - size.y < new_pos {
                            new_pos = parent_pos.y - node_node_spacing - size.y;
                        }
                        new_pos_size = new_pos + size.y;
                    }
                    Direction::Down => {
                        new_pos = pos.y + graph_nodes.size[d].y + node_node_spacing;
                        // Java compares without the height of the parent.
                        if parent_pos.y + node_node_spacing > new_pos {
                            new_pos = parent_pos.y + parent_size.y + node_node_spacing;
                        }
                        new_pos_size = new_pos + size.y;
                    }
                    _ => {}
                }
            } else if let Some(p) = parent {
                let parent_pos = graph_nodes.position[p];
                let parent_size = graph_nodes.size[p];
                match direction {
                    Direction::Left => {
                        new_pos = parent_pos.x - node_node_spacing - size.x;
                        new_pos_size = new_pos + size.x;
                    }
                    Direction::Right => {
                        new_pos = parent_pos.x + parent_size.x + node_node_spacing;
                        new_pos_size = new_pos + size.x;
                    }
                    Direction::Up => {
                        new_pos = parent_pos.y - node_node_spacing - size.y;
                        new_pos_size = new_pos + size.y;
                    }
                    Direction::Down => {
                        new_pos = parent_pos.y + parent_size.y + node_node_spacing;
                        new_pos_size = new_pos + size.y;
                    }
                    _ => {}
                }
            }

            if routing_mode == EdgeRoutingMode::AvoidOverlap {
                let mut level = self
                    .levels
                    .iter()
                    .position(|&(first, second)| first <= new_pos && second >= new_pos_size);
                if level.is_some() {
                    set_coordinate(&mut graph_nodes, n, direction, new_pos);
                } else {
                    level = if direction == Direction::Left || direction == Direction::Up {
                        self.levels
                            .iter()
                            .enumerate()
                            .skip(1)
                            .find(|(_, &(first, _))| first <= new_pos)
                            .map(|(i, _)| i)
                    } else {
                        self.levels
                            .iter()
                            .enumerate()
                            .skip(1)
                            .find(|(_, &(first, _))| first >= new_pos)
                            .map(|(i, _)| i)
                    };
                    if let Some(level) = level {
                        set_coordinate(&mut graph_nodes, n, direction, self.levels[level].0);
                    }
                }
                if let Some(level) = level {
                    // Java `levels.indexOf(level)`: the first level with the same bounds.
                    let found = self.levels[level];
                    let new_index = self
                        .levels
                        .iter()
                        .position(|&pair| pair_equals(pair, found))
                        .unwrap_or(level) as i32;
                    let mut node_guard = node.lock();
                    let tree_level = node_guard
                        .get_property(MrTreeOptions::TREE_LEVEL)
                        .unwrap_or(0);
                    if new_index > 0 && new_index != tree_level {
                        node_guard
                            .set_property(InternalProperties::COMPACT_LEVEL_ASCENSION, Some(true));
                        node_guard.set_property(MrTreeOptions::TREE_LEVEL, Some(new_index));
                    }
                }
            } else {
                set_coordinate(&mut graph_nodes, n, direction, new_pos);
            }
        }

        progress_monitor.done();
    }
}

impl CompactionProcessor {
    fn set_up_levels(&mut self, graph_nodes: &Nodes, direction: Direction) {
        self.levels.clear();
        for (i, node) in graph_nodes.nodes.iter().enumerate() {
            let level = node
                .lock()
                .get_property(MrTreeOptions::TREE_LEVEL)
                .unwrap_or(0) as usize;
            while level >= self.levels.len() {
                self.levels.push((f64::MAX, -f64::MAX));
            }
            let pos = graph_nodes.position[i];
            let size = graph_nodes.size[i];
            let (start, end) = if direction.is_horizontal() {
                (pos.x, pos.x + size.x)
            } else {
                (pos.y, pos.y + size.y)
            };
            if start < self.levels[level].0 {
                self.levels[level].0 = start;
            }
            if end > self.levels[level].1 {
                self.levels[level].1 = end;
            }
        }
    }

    /// Java `computeNodeConstraints`: a sweep across the levels, with the nodes that the sweep
    /// line crosses in a `TreeSet` ordered by their position along the layout direction. The set
    /// holds one node for each position: a node at the position of another one is not added, and
    /// removing it removes the other one.
    fn compute_node_constraints(
        graph_nodes: &Nodes,
        direction: Direction,
        node_node_spacing: f64,
    ) -> Vec<Vec<usize>> {
        let right = if direction.is_horizontal() {
            Direction::Down
        } else {
            Direction::Right
        };
        let actual_nodes: Vec<usize> = (0..graph_nodes.nodes.len())
            .filter(|&i| {
                !graph_nodes.nodes[i]
                    .lock()
                    .label()
                    .is_some_and(|label| label.contains("SUPER_ROOT"))
            })
            .collect();

        // Java adds the start points of all nodes, and then their end points.
        let mut points: Vec<(usize, KVector, bool)> = Vec::with_capacity(actual_nodes.len() * 2);
        for &i in &actual_nodes {
            let mut start = graph_nodes.position[i];
            start.sub_values(node_node_spacing, node_node_spacing);
            points.push((i, start, true));
        }
        for &i in &actual_nodes {
            let mut end = graph_nodes.position[i];
            end.add_values(
                graph_nodes.size[i].x + node_node_spacing,
                graph_nodes.size[i].y + node_node_spacing,
            );
            points.push((i, end, false));
        }
        let right_vec = TreeUtil::get_direction_vector(right);
        let point_keys: Vec<f64> = points
            .iter()
            .map(|(_, point, _)| right_vec.dot_product(point))
            .collect();
        let mut point_order: Vec<usize> = (0..points.len()).collect();
        point_order.sort_by(|&a, &b| java_double_compare(point_keys[a], point_keys[b]));

        let dir_vec = TreeUtil::get_direction_vector(direction);
        let keys: Vec<f64> = graph_nodes
            .position
            .iter()
            .map(|position| dir_vec.dot_product(position))
            .collect();
        // The `TreeSet`: nodes with distinct keys, in the order of their keys.
        let mut set: Vec<usize> = Vec::new();
        let lower_bound = |set: &[usize], key: f64| {
            set.partition_point(|&other| java_double_compare(keys[other], key).is_lt())
        };
        let mut candidates: FxHashMap<usize, usize> = FxHashMap::default();
        let mut constraints: Vec<Vec<usize>> = vec![Vec::new(); graph_nodes.nodes.len()];

        for &p in &point_order {
            let (r, _, is_start) = points[p];
            let key = keys[r];
            if is_start {
                let at = lower_bound(&set, key);
                if set
                    .get(at)
                    .is_none_or(|&other| java_double_compare(keys[other], key).is_ne())
                {
                    set.insert(at, r);
                }
                // headSet(r): the nodes before the key; tailSet(r): the nodes from the key on.
                if at > 0 {
                    candidates.insert(r, set[at - 1]);
                }
                if set.len() - at > 1 {
                    candidates.insert(set[at + 1], r);
                }
            } else {
                let at = lower_bound(&set, key);
                if at > 0 {
                    let left_node = set[at - 1];
                    if candidates.get(&r) == Some(&left_node) {
                        constraints[r].push(left_node);
                    }
                }
                if set.len() - at > 1 {
                    let right_node = set[at + 1];
                    if candidates.get(&right_node) == Some(&r) {
                        constraints[right_node].push(r);
                    }
                }
                if set
                    .get(at)
                    .is_some_and(|&other| java_double_compare(keys[other], key).is_eq())
                {
                    set.remove(at);
                }
            }
        }
        constraints
    }

    /// Java `getLowestDependentNode`: of the nodes that constrain the node, the first one that
    /// lies farthest against the layout direction.
    fn get_lowest_dependent_node(
        graph_nodes: &Nodes,
        constraints: &[usize],
        direction: Direction,
    ) -> Option<usize> {
        match constraints {
            [] => return None,
            [only] => return Some(*only),
            _ => {}
        }
        let value = |i: usize| {
            let pos = graph_nodes.position[i];
            let size = graph_nodes.size[i];
            match direction {
                Direction::Left => pos.x,
                Direction::Right => pos.x + size.x,
                Direction::Up => pos.y,
                _ => pos.y + size.y,
            }
        };
        let smallest = direction == Direction::Left || direction == Direction::Up;
        let largest = direction == Direction::Right || direction == Direction::Down;
        if !smallest && !largest {
            return None;
        }
        // Java `Stream.min` and `Stream.max` keep the first of equal elements.
        let mut best = constraints[0];
        for &candidate in &constraints[1..] {
            let order = java_double_compare(value(candidate), value(best));
            if (smallest && order.is_lt()) || (largest && order.is_gt()) {
                best = candidate;
            }
        }
        Some(best)
    }

    /// Java `TreeUtil.getLowestParent`: of the sources of the incoming edges, in the order of the
    /// node list of the graph, the first one whose center lies farthest along the layout
    /// direction.
    fn get_lowest_parent(
        graph_nodes: &Nodes,
        node: &TNodeRef,
        rank: &[usize],
        order: &[usize],
        dir_vec: KVector,
    ) -> Option<usize> {
        let sources: Vec<TNodeRef> = {
            let guard = node.lock();
            if guard.incoming_edges().is_empty() {
                return None;
            }
            guard
                .incoming_edges()
                .iter()
                .filter_map(|edge| edge.lock().source())
                .collect()
        };
        let mut parents: Vec<usize> = sources
            .iter()
            .filter_map(|source| graph_nodes.index.get(&node_key(source)).copied())
            .map(|i| rank[i])
            .collect();
        parents.sort_unstable();
        parents.dedup();
        let center_dot = |i: usize| {
            let pos = graph_nodes.position[i];
            let size = graph_nodes.size[i];
            KVector::with_values(pos.x + size.x / 2.0, pos.y + size.y / 2.0).dot_product(&dir_vec)
        };
        let lowest = parents
            .iter()
            .map(|&r| center_dot(order[r]))
            .reduce(|a, b| {
                if java_double_compare(a, b).is_ge() {
                    a
                } else {
                    b
                }
            })
            .unwrap_or_else(|| panic!("{NO_PARENT_MESSAGE}"));
        let found = parents
            .iter()
            .map(|&r| order[r])
            .find(|&i| center_dot(i) == lowest)
            .unwrap_or_else(|| panic!("{NO_PARENT_MESSAGE}"));
        Some(found)
    }
}

fn set_coordinate(graph_nodes: &mut Nodes, n: usize, direction: Direction, value: f64) {
    if direction.is_horizontal() {
        graph_nodes.position[n].x = value;
    } else {
        graph_nodes.position[n].y = value;
    }
    let position = graph_nodes.position[n];
    *graph_nodes.nodes[n].lock().position() = position;
}

/// Java `Pair.equals` of two `Double` pairs: `Double.equals` compares the bits, so NaN equals
/// NaN and -0.0 differs from 0.0.
fn pair_equals(a: (f64, f64), b: (f64, f64)) -> bool {
    java_double_compare(a.0, b.0).is_eq() && java_double_compare(a.1, b.1).is_eq()
}

fn node_key(node: &TNodeRef) -> usize {
    std::sync::Arc::as_ptr(node) as usize
}
