//! Java `NodePlacer`, with the processors that Java runs around it: `LevelHeightProcessor` and
//! `NeighborsProcessor` before it, `DirectionProcessor` and `NodePositionProcessor` after it.
//!
//! The tree is read once into arrays, and the processors work on the arrays as Java works on the
//! properties of the nodes. The tree may be a DAG: the breadth-first treeifier and the edges to
//! earlier roots leave nodes with more than one parent. Java then walks such a node once for every
//! edge that leads to it, and a later walk overwrites what an earlier one set; the arrays are
//! written in the same order. Where Java does not finish (a cycle of siblings) or fails with a
//! `NullPointerException`, the layout fails with an `UnsupportedGraphException`.

use rustc_hash::FxHashMap;

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_phase::ILayoutPhase;
use org_eclipse_elk_core::org::eclipse::elk::core::alg::layout_processor_configuration::LayoutProcessorConfiguration;
use org_eclipse_elk_core::org::eclipse::elk::core::options::direction::Direction;
use org_eclipse_elk_core::org::eclipse::elk::core::util::java_math::java_round_to_int;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;

use crate::org::eclipse::elk::alg::mrtree::graph::{TGraphRef, TNodeRef};
use crate::org::eclipse::elk::alg::mrtree::intermediate::IntermediateProcessorStrategy;
use crate::org::eclipse::elk::alg::mrtree::options::{InternalProperties, MrTreeOptions};
use crate::org::eclipse::elk::alg::mrtree::tree_layout_phases::TreeLayoutPhases;
use crate::org::eclipse::elk::alg::mrtree::tree_util::{check_paths, LEVEL_CYCLE_MESSAGE};
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;

const SIBLING_CYCLE_MESSAGE: &str = "org.eclipse.elk.core.UnsupportedGraphException: Nodes \
     with more than one parent make the siblings of a level form a cycle, so the node \
     placement does not end.";
const NO_ANCESTOR_MESSAGE: &str = "org.eclipse.elk.core.UnsupportedGraphException: Nodes with \
     more than one parent make the node placement look for an ancestor above the root.";

/// The nodes of the tree and the properties that the placement reads and writes.
struct Placement {
    nodes: Vec<TNodeRef>,
    /// The index of each entry of the node list of the graph.
    graph_nodes: Vec<usize>,
    /// Java `getChildren()`: the target of each outgoing edge, in the order of the edges.
    children: Vec<Vec<usize>>,
    /// Java `getParent()`: the source of the first incoming edge.
    parent: Vec<Option<usize>>,
    size_x: Vec<f64>,
    size_y: Vec<f64>,
    position: Vec<(f64, f64)>,
    levelheight: Vec<f64>,
    left_neighbor: Vec<Option<usize>>,
    left_sibling: Vec<Option<usize>>,
    right_sibling: Vec<Option<usize>>,
    prelim: Vec<f64>,
    modifier: Vec<f64>,
    xcoor: Vec<i32>,
    ycoor: Vec<i32>,
    /// The length of the longest path from each node down to a leaf.
    height: Vec<usize>,
    /// Whether each node that the levels reach has one path from the root, so it is on one
    /// level, once.
    one_path: bool,
}

impl Placement {
    fn build(graph_nodes: &[TNodeRef]) -> Self {
        let mut index: FxHashMap<usize, usize> =
            FxHashMap::with_capacity_and_hasher(graph_nodes.len(), Default::default());
        let mut nodes: Vec<TNodeRef> = Vec::with_capacity(graph_nodes.len());
        let mut intern = |node: &TNodeRef, nodes: &mut Vec<TNodeRef>| -> usize {
            *index
                .entry(std::sync::Arc::as_ptr(node) as usize)
                .or_insert_with(|| {
                    nodes.push(node.clone());
                    nodes.len() - 1
                })
        };
        let graph_order: Vec<usize> = graph_nodes
            .iter()
            .map(|node| intern(node, &mut nodes))
            .collect();

        let mut children: Vec<Vec<usize>> = Vec::with_capacity(nodes.len());
        let mut parent: Vec<Option<usize>> = Vec::with_capacity(nodes.len());
        let mut size_x: Vec<f64> = Vec::with_capacity(nodes.len());
        let mut size_y: Vec<f64> = Vec::with_capacity(nodes.len());
        let mut position: Vec<(f64, f64)> = Vec::with_capacity(nodes.len());
        // A child or parent outside the node list of the graph is added as it is found.
        let mut next = 0;
        while next < nodes.len() {
            let node = nodes[next].clone();
            let (node_children, node_parent, size, pos) = {
                let mut guard = node.lock();
                let size = (guard.size_ref().x, guard.size_ref().y);
                let pos = {
                    let pos = guard.position();
                    (pos.x, pos.y)
                };
                (guard.children(), guard.parent(), size, pos)
            };
            children.push(
                node_children
                    .iter()
                    .map(|child| intern(child, &mut nodes))
                    .collect(),
            );
            parent.push(node_parent.map(|parent| intern(&parent, &mut nodes)));
            size_x.push(size.0);
            size_y.push(size.1);
            position.push(pos);
            next += 1;
        }

        let n = nodes.len();
        Placement {
            nodes,
            graph_nodes: graph_order,
            children,
            parent,
            size_x,
            size_y,
            position,
            levelheight: vec![0.0; n],
            left_neighbor: vec![None; n],
            left_sibling: vec![None; n],
            right_sibling: vec![None; n],
            prelim: vec![0.0; n],
            modifier: vec![0.0; n],
            xcoor: vec![0; n],
            ycoor: vec![0; n],
            height: vec![0; n],
            one_path: false,
        }
    }

    /// The levels of the tree as Java `LevelHeightProcessor` and `NeighborsProcessor` walk them:
    /// the first level holds the root, and each level holds the children of the nodes of the
    /// level above, a node once for every edge that leads to it from that level.
    fn levels(&mut self, root: usize) -> Vec<Vec<usize>> {
        let children = &self.children;
        let walk = check_paths(
            self.nodes.len(),
            root,
            |node| children[node].as_slice(),
            LEVEL_CYCLE_MESSAGE,
        );
        self.one_path = walk.visits == walk.post_order.len() as u64;
        // The height of each node below the root, children first.
        for &node in &walk.post_order {
            self.height[node] = self.children[node]
                .iter()
                .map(|&child| self.height[child] + 1)
                .max()
                .unwrap_or(0);
        }
        let mut levels: Vec<Vec<usize>> = Vec::new();
        let mut level = vec![root];
        while !level.is_empty() {
            let next: Vec<usize> = level
                .iter()
                .flat_map(|&node| self.children[node].iter().copied())
                .collect();
            levels.push(level);
            level = next;
        }
        levels
    }

    /// Java `LevelHeightProcessor`: every node of a level gets the largest height of the level.
    /// A node on more than one level keeps the height of the last one.
    fn set_level_heights(&mut self, levels: &[Vec<usize>], horizontal: bool) {
        for level in levels {
            let mut height = 0.0;
            for &node in level {
                let size = if horizontal {
                    self.size_x[node]
                } else {
                    self.size_y[node]
                };
                if height < size {
                    height = size;
                }
            }
            for &node in level {
                self.levelheight[node] = height;
            }
        }
    }

    /// Java `NeighborsProcessor`: the levels below the root.
    fn set_neighbors(&mut self, levels: &[Vec<usize>]) {
        for level in levels.iter().skip(1) {
            let mut left: Option<usize> = None;
            for &node in level {
                if let Some(left) = left {
                    self.left_neighbor[node] = Some(left);
                    if self.parent[node] == self.parent[left] {
                        self.right_sibling[left] = Some(node);
                        self.left_sibling[node] = Some(left);
                    }
                }
                left = Some(node);
            }
        }
    }
}

pub struct NodePlacer {
    spacing: f64,
    x_top_adjustment: f64,
    y_top_adjustment: f64,
    direction: Direction,
}

impl Default for NodePlacer {
    fn default() -> Self {
        Self {
            spacing: 0.0,
            x_top_adjustment: 0.0,
            y_top_adjustment: 0.0,
            direction: Direction::Down,
        }
    }
}

impl ILayoutPhase<TreeLayoutPhases, TGraphRef> for NodePlacer {
    fn process(&mut self, graph: &mut TGraphRef, progress_monitor: &mut dyn IElkProgressMonitor) {
        progress_monitor.begin("Processor order nodes", 2.0);

        let (spacing, graph_direction, nodes) = {
            let graph_guard = graph.lock();
            let spacing = graph_guard
                .get_property(MrTreeOptions::SPACING_NODE_NODE)
                .unwrap_or(0.0);
            let direction = graph_guard
                .get_property(MrTreeOptions::DIRECTION)
                .unwrap_or(Direction::Undefined);
            (spacing, direction, graph_guard.nodes().clone())
        };

        // Java: the first node with the root property.
        let Some(root_node) = nodes.iter().find(|node| {
            node.lock()
                .get_property(InternalProperties::ROOT)
                .unwrap_or(false)
        }) else {
            progress_monitor.done();
            return;
        };

        let mut placement = Placement::build(&nodes);
        let root = placement
            .nodes
            .iter()
            .position(|node| std::sync::Arc::ptr_eq(node, root_node))
            .expect("the root is a node of the graph");

        // Before the node placement: `LevelHeightProcessor` reads the direction of the graph,
        // which is still undefined if it was not set, and `NeighborsProcessor`.
        let levels = placement.levels(root);
        placement.set_level_heights(&levels, graph_direction.is_horizontal());
        placement.set_neighbors(&levels);

        // Set Direction to DOWN if its UNDEFINED
        self.spacing = spacing;
        self.direction = graph_direction;
        if self.direction == Direction::Undefined {
            self.direction = Direction::Down;
            graph
                .lock()
                .set_property(MrTreeOptions::DIRECTION, Some(self.direction));
        }

        self.first_walk(&mut placement, root);
        progress_monitor.worked(1.0);

        let level_height = placement.levelheight[root];
        self.second_walk(
            &mut placement,
            root,
            self.y_top_adjustment - (level_height / 2.0),
            self.x_top_adjustment,
        );
        progress_monitor.worked(1.0);

        progress_monitor.done();

        // After the node placement.
        self.process_directions(&mut placement);
        Self::set_positions(&mut placement, root, &levels);
    }

    fn get_layout_processor_configuration(
        &self,
        _graph: &TGraphRef,
    ) -> Option<LayoutProcessorConfiguration<TreeLayoutPhases, TGraphRef>> {
        let mut config = LayoutProcessorConfiguration::create();
        // LevelHeight and NeighborsProc before this phase, and DirectionProc and
        // NodePositionProc after it, run as part of it.
        config
            .before(TreeLayoutPhases::P2NodeOrdering)
            .add(std::sync::Arc::new(IntermediateProcessorStrategy::RootProc));
        Some(config)
    }
}

impl NodePlacer {
    fn first_walk(&self, placement: &mut Placement, node: usize) {
        placement.modifier[node] = 0.0;
        let left_sibling = placement.left_sibling[node];

        if placement.children[node].is_empty() {
            placement.prelim[node] = match left_sibling {
                Some(left_sibling) => {
                    placement.prelim[left_sibling]
                        + self.spacing
                        + self.mean_node_width(placement, left_sibling, node)
                }
                None => 0.0,
            };
            return;
        }

        for position in 0..placement.children[node].len() {
            let child = placement.children[node][position];
            ensure_sufficient_stack(|| self.first_walk(placement, child));
        }

        let children = &placement.children[node];
        let left_most = children[0];
        let right_most = children[children.len() - 1];
        let mid_point = (placement.prelim[right_most] + placement.prelim[left_most]) / 2.0;

        if let Some(left_sibling) = left_sibling {
            let prelim = placement.prelim[left_sibling]
                + self.spacing
                + self.mean_node_width(placement, left_sibling, node);
            placement.prelim[node] = prelim;
            placement.modifier[node] = placement.prelim[node] - mid_point;
            self.apportion(placement, node);
        } else {
            placement.prelim[node] = mid_point;
        }
    }

    fn apportion(&self, placement: &mut Placement, node: usize) {
        let mut leftmost = placement.children[node].first().copied();
        let mut neighbor = leftmost.and_then(|leftmost| placement.left_neighbor[leftmost]);
        let mut compare_depth = 1;
        while let (Some(leftmost_node), Some(neighbor_node)) = (leftmost, neighbor) {
            let mut left_mod_sum = 0.0;
            let mut right_mod_sum = 0.0;
            let mut ancestor_leftmost = leftmost_node;
            let mut ancestor_neighbor = neighbor_node;
            for _ in 0..compare_depth {
                // Java: `getParent()` gives null above the root, and reading its modifier
                // ends with a NullPointerException.
                let (Some(leftmost_parent), Some(neighbor_parent)) = (
                    placement.parent[ancestor_leftmost],
                    placement.parent[ancestor_neighbor],
                ) else {
                    panic!("{NO_ANCESTOR_MESSAGE}");
                };
                ancestor_leftmost = leftmost_parent;
                ancestor_neighbor = neighbor_parent;
                right_mod_sum += placement.modifier[ancestor_leftmost];
                left_mod_sum += placement.modifier[ancestor_neighbor];
            }

            let neighbor_prelim = placement.prelim[neighbor_node];
            let leftmost_prelim = placement.prelim[leftmost_node];
            let mean = self.mean_node_width(placement, leftmost_node, neighbor_node);
            let mut move_distance = neighbor_prelim + left_mod_sum + self.spacing + mean
                - leftmost_prelim
                - right_mod_sum;

            if 0.0 < move_distance {
                // Count the left siblings up to the ancestor of the neighbor. Java does not
                // finish when they form a cycle without it.
                let mut left_sibling = Some(node);
                let mut left_siblings = 0usize;
                while let Some(sibling) = left_sibling {
                    if sibling == ancestor_neighbor {
                        break;
                    }
                    left_siblings += 1;
                    if left_siblings > placement.nodes.len() {
                        panic!("{SIBLING_CYCLE_MESSAGE}");
                    }
                    left_sibling = placement.left_sibling[sibling];
                }
                if left_sibling.is_none() {
                    return;
                }
                let portion = move_distance / left_siblings as f64;
                let mut sibling = node;
                while sibling != ancestor_neighbor {
                    placement.prelim[sibling] += move_distance;
                    placement.modifier[sibling] += move_distance;
                    move_distance -= portion;
                    sibling = placement.left_sibling[sibling]
                        .expect("the left siblings lead to the ancestor of the neighbor");
                }
            }

            compare_depth += 1;
            leftmost = if placement.children[leftmost_node].is_empty() {
                Self::get_left_most(placement, &placement.children[node], compare_depth)
            } else {
                placement.children[leftmost_node].first().copied()
            };
            neighbor = leftmost.and_then(|leftmost| placement.left_neighbor[leftmost]);
        }
    }

    /// Java `TreeUtil.getLeftMost(currentlevel, depth)`: the first node `depth - 1` levels
    /// below the given level, or of the deepest level for a negative depth; the given level for
    /// a depth of 0 or 1. Java builds each level below, with a node once for each edge that leads
    /// to it, and takes the first node of the last one. That node ends the first path, in the
    /// order of the children, that goes down far enough, which the heights of the nodes find
    /// without building the levels: they grow exponentially when nodes have more than one parent.
    fn get_left_most(placement: &Placement, level: &[usize], depth: i32) -> Option<usize> {
        let first = *level.first()?;
        let distance = if depth < 0 {
            level
                .iter()
                .map(|&node| placement.height[node])
                .max()
                .unwrap_or(0)
        } else if depth > 1 {
            (depth - 1) as usize
        } else {
            return Some(first);
        };
        let mut node = *level
            .iter()
            .find(|&&node| placement.height[node] >= distance)?;
        for remaining in (0..distance).rev() {
            node = *placement.children[node]
                .iter()
                .find(|&&child| placement.height[child] >= remaining)
                .expect("a node of this height has a child one lower");
        }
        Some(node)
    }

    fn mean_node_width(&self, placement: &Placement, left: usize, right: usize) -> f64 {
        let half = |node: usize| {
            if self.direction.is_vertical() {
                placement.size_x[node] / 2.0
            } else {
                placement.size_y[node] / 2.0
            }
        };
        let mut node_width = 0.0;
        node_width += half(left);
        node_width += half(right);
        node_width
    }

    /// Java recurses into the first child and then into the right sibling. A node with more than
    /// one parent can be walked more than once, and the last walk sets its coordinates.
    fn second_walk(&self, placement: &mut Placement, root: usize, y_coor: f64, mod_sum: f64) {
        // The walk goes from a node to its first child and to its right sibling: to the next
        // level, or to the next node of the level. If each node is on one level once, the walk
        // ends, and if no node is the first child or the right sibling of two nodes, it reaches
        // each node once.
        let once = placement.one_path && {
            let mut reached = vec![false; placement.nodes.len()];
            (0..placement.nodes.len()).all(|node| {
                placement.children[node]
                    .first()
                    .into_iter()
                    .chain(placement.right_sibling[node].as_ref())
                    .all(|&successor| !std::mem::replace(&mut reached[successor], true))
            })
        };
        if !once {
            Self::check_second_walk(placement, root);
        }

        let mut stack: Vec<(usize, f64, f64)> = vec![(root, y_coor, mod_sum)];
        while let Some((node, y_coor, mod_sum)) = stack.pop() {
            let x_temp = placement.prelim[node] + mod_sum;
            let y_temp = y_coor + (placement.levelheight[node] / 2.0);
            placement.xcoor[node] = java_round_to_int(x_temp);
            placement.ycoor[node] = java_round_to_int(y_temp);
            // The right sibling after the subtree of the first child.
            if let Some(right_sibling) = placement.right_sibling[node] {
                stack.push((right_sibling, y_coor, mod_sum));
            }
            if let Some(&first_child) = placement.children[node].first() {
                stack.push((
                    first_child,
                    y_coor + placement.levelheight[node] + self.spacing,
                    mod_sum + placement.modifier[node],
                ));
            }
        }
    }

    /// Fails where Java's second walk does not end, or makes too many paths.
    fn check_second_walk(placement: &Placement, root: usize) {
        let successors: Vec<([usize; 2], usize)> = (0..placement.nodes.len())
            .map(|node| {
                let mut list = [0; 2];
                let mut count = 0;
                if let Some(&first_child) = placement.children[node].first() {
                    list[count] = first_child;
                    count += 1;
                }
                if let Some(right_sibling) = placement.right_sibling[node] {
                    list[count] = right_sibling;
                    count += 1;
                }
                (list, count)
            })
            .collect();
        check_paths(
            placement.nodes.len(),
            root,
            |node| &successors[node].0[..successors[node].1],
            SIBLING_CYCLE_MESSAGE,
        );
    }

    /// Java `DirectionProcessor`, for every node of the graph.
    fn process_directions(&self, placement: &mut Placement) {
        if self.direction == Direction::Down {
            return;
        }
        for position in 0..placement.graph_nodes.len() {
            let node = placement.graph_nodes[position];
            let mut x = placement.xcoor[node];
            let mut y = placement.ycoor[node];
            match self.direction {
                Direction::Up => y = y.wrapping_neg(),
                Direction::Right => std::mem::swap(&mut x, &mut y),
                Direction::Left => {
                    let tmp = x;
                    x = y.wrapping_neg();
                    y = tmp;
                }
                _ => {}
            }
            placement.xcoor[node] = x;
            placement.ycoor[node] = y;
        }
    }

    /// Java `NodePositionProcessor`: the root and the nodes of the levels below it get their
    /// coordinates, and then every node of the graph moves by half its size.
    fn set_positions(placement: &mut Placement, root: usize, levels: &[Vec<usize>]) {
        let mut changed = vec![false; placement.nodes.len()];
        for &node in std::iter::once(&root).chain(levels.iter().skip(1).flatten()) {
            placement.position[node] = (
                f64::from(placement.xcoor[node]),
                f64::from(placement.ycoor[node]),
            );
            changed[node] = true;
        }
        for position in 0..placement.graph_nodes.len() {
            let node = placement.graph_nodes[position];
            let (x, y) = placement.position[node];
            placement.position[node] = (
                x - placement.size_x[node] / 2.0,
                y - placement.size_y[node] / 2.0,
            );
            changed[node] = true;
        }
        for (node, changed) in changed.into_iter().enumerate() {
            if changed {
                let (x, y) = placement.position[node];
                let mut guard = placement.nodes[node].lock();
                let position = guard.position();
                position.x = x;
                position.y = y;
            }
        }
    }
}
