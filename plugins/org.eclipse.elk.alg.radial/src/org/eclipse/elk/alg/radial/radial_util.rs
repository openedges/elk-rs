use org_eclipse_elk_core::org::eclipse::elk::core::util::java_math::{
    guava_fuzzy_compare, guava_fuzzy_equals,
};
use std::cmp::Ordering;
use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::f64::consts::PI;
use std::hash::BuildHasher;
use std::rc::Rc;

use rustc_hash::{FxHashMap, FxHashSet};

use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{ElkConnectableShapeRef, ElkNodeRef};

use crate::org::eclipse::elk::alg::radial::internal_properties::InternalProperties;
use crate::org::eclipse::elk::alg::radial::options::AnnulusWedgeCriteria;
use crate::org::eclipse::elk::alg::radial::p1position::wedge::AnnulusWedgeByNodeSpace;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;

pub struct RadialUtil;

impl RadialUtil {
    const TWO_PI: f64 = 2.0 * PI;
    const EPSILON: f64 = 1e-10;

    pub fn get_successors(node: &ElkNodeRef) -> Vec<ElkNodeRef> {
        // Build child_keys directly from iterator — avoid Vec<ElkNodeRef> allocation
        let child_keys: FxHashSet<usize> = {
            let mut node_mut = node.borrow_mut();
            let children = node_mut.children();
            if children.is_empty() {
                FxHashSet::default()
            } else {
                children.iter().map(node_key).collect()
            }
        };

        let mut successors = Vec::new();
        for outgoing_edge in ElkGraphUtil::all_outgoing_edges(node) {
            // Single edge borrow for both source and target
            let (source_shape, target_shape) = {
                let edge_borrow = outgoing_edge.borrow();
                (
                    edge_borrow.sources_ro().get(0),
                    edge_borrow.targets_ro().get(0),
                )
            };
            if let Some(ElkConnectableShapeRef::Port(_)) = source_shape {
                continue;
            }
            let Some(target_shape) = target_shape else {
                continue;
            };
            let Some(target) = ElkGraphUtil::connectable_shape_to_node(&target_shape) else {
                continue;
            };
            if child_keys.is_empty() || !child_keys.contains(&node_key(&target)) {
                successors.push(target);
            }
        }
        successors
    }

    pub fn get_successor_set(node: &ElkNodeRef) -> Vec<ElkNodeRef> {
        // Build child_keys directly from iterator — avoid Vec<ElkNodeRef> allocation
        let child_keys: FxHashSet<usize> = {
            let mut node_mut = node.borrow_mut();
            let children = node_mut.children();
            if children.is_empty() {
                FxHashSet::default()
            } else {
                children.iter().map(node_key).collect()
            }
        };

        let mut successors = Vec::new();
        let mut seen = FxHashSet::default();
        for outgoing_edge in ElkGraphUtil::all_outgoing_edges(node) {
            // Single edge borrow for both source and target
            let (source_shape, target_shape) = {
                let edge_borrow = outgoing_edge.borrow();
                (
                    edge_borrow.sources_ro().get(0),
                    edge_borrow.targets_ro().get(0),
                )
            };
            if let Some(ElkConnectableShapeRef::Port(_)) = source_shape {
                continue;
            }
            let Some(target_shape) = target_shape else {
                continue;
            };
            let Some(target) = ElkGraphUtil::connectable_shape_to_node(&target_shape) else {
                continue;
            };
            let target_key = node_key(&target);
            if (child_keys.is_empty() || !child_keys.contains(&target_key))
                && seen.insert(target_key)
            {
                successors.push(target);
            }
        }
        successors
    }

    pub fn find_root(graph: &ElkNodeRef) -> Option<ElkNodeRef> {
        let children: Vec<ElkNodeRef> = {
            let mut graph_mut = graph.borrow_mut();
            graph_mut.children().iter().cloned().collect()
        };
        for child in children {
            let incoming = ElkGraphUtil::all_incoming_edges(&child);
            if incoming.is_empty() {
                return Some(child);
            }
        }
        None
    }

    pub fn root_from_graph(graph: &ElkNodeRef) -> Option<ElkNodeRef> {
        // Single borrow: read root_id property and scan children together
        let mut graph_mut = graph.borrow_mut();
        let root_id = graph_mut
            .connectable()
            .shape()
            .graph_element()
            .properties_mut()
            .get_property(InternalProperties::ROOT_NODE);
        if let Some(root_id) = root_id {
            for child in graph_mut.children().iter() {
                if node_key(child) == root_id {
                    return Some(child.clone());
                }
            }
        }
        drop(graph_mut);
        Self::find_root(graph)
    }

    pub fn find_root_of_node(node: &ElkNodeRef) -> ElkNodeRef {
        match Self::get_tree_parent(node) {
            Some(parent) => ensure_sufficient_stack(|| Self::find_root_of_node(&parent)),
            None => node.clone(),
        }
    }

    pub fn get_number_of_leaves(node: &ElkNodeRef) -> f64 {
        let successors = Self::get_successors(node);
        if successors.is_empty() {
            1.0
        } else {
            successors.iter().map(Self::get_number_of_leaves).sum()
        }
    }

    /// Build successor cache and leaf count cache for the entire tree rooted at `root`.
    /// Eliminates repeated O(n) `get_successors` and O(n²) `get_number_of_leaves` calls.
    pub fn build_tree_caches(
        root: &ElkNodeRef,
    ) -> (
        HashMap<usize, Vec<ElkNodeRef>>,
        HashMap<usize, f64>,
    ) {
        let mut successor_cache = HashMap::new();
        let mut leaf_cache = HashMap::new();
        Self::build_caches_recursive(
            root,
            AnnulusWedgeCriteria::LeafNumber,
            &mut successor_cache,
            &mut leaf_cache,
        );
        (successor_cache, leaf_cache)
    }

    pub(crate) fn build_tree_caches_fx(
        root: &ElkNodeRef,
        wedge_criteria: AnnulusWedgeCriteria,
    ) -> (
        FxHashMap<usize, Vec<ElkNodeRef>>,
        FxHashMap<usize, f64>,
    ) {
        let mut successor_cache = FxHashMap::default();
        let mut wedge_cache = FxHashMap::default();
        Self::build_caches_recursive(root, wedge_criteria, &mut successor_cache, &mut wedge_cache);
        (successor_cache, wedge_cache)
    }

    pub(crate) fn build_successor_cache_fx(
        root: &ElkNodeRef,
    ) -> FxHashMap<usize, Vec<ElkNodeRef>> {
        let mut successor_cache = FxHashMap::default();
        Self::build_successors_recursive(root, &mut successor_cache);
        successor_cache
    }

    fn build_successors_recursive(
        node: &ElkNodeRef,
        successor_cache: &mut FxHashMap<usize, Vec<ElkNodeRef>>,
    ) {
        let key = node_key(node);
        if successor_cache.contains_key(&key) {
            return;
        }
        let successors = Self::get_successors(node);
        for child in &successors {
            ensure_sufficient_stack(|| Self::build_successors_recursive(child, successor_cache));
        }
        successor_cache.insert(key, successors);
    }

    pub(crate) fn new_successor_cache_guard() -> SuccessorCacheGuard {
        SuccessorCacheGuard::new()
    }

    pub(crate) fn store_cached_successors(
        root: &ElkNodeRef,
        cache: FxHashMap<usize, Vec<ElkNodeRef>>,
    ) {
        RADIAL_SUCCESSOR_CACHE.with(|cell| {
            let mut state = cell.borrow_mut();
            if state.depth > 0 {
                state.entry = Some((node_key(root), cache));
            }
        });
    }

    pub(crate) fn take_cached_successors(
        root: &ElkNodeRef,
    ) -> Option<FxHashMap<usize, Vec<ElkNodeRef>>> {
        let expected_root = node_key(root);
        RADIAL_SUCCESSOR_CACHE.with(|cell| {
            let mut state = cell.borrow_mut();
            if state.entry.as_ref().is_some_and(|(k, _)| *k == expected_root) {
                state.entry.take().map(|(_, map)| map)
            } else {
                None
            }
        })
    }

    fn build_caches_recursive<S: BuildHasher>(
        node: &ElkNodeRef,
        wedge_criteria: AnnulusWedgeCriteria,
        successor_cache: &mut HashMap<usize, Vec<ElkNodeRef>, S>,
        wedge_cache: &mut HashMap<usize, f64, S>,
    ) -> f64 {
        let key = node_key(node);
        if let Some(&space) = wedge_cache.get(&key) {
            return space;
        }
        // Java: IAnnulusWedgeCriteria.calculateWedgeSpace (called first by
        // EadesRadial.positionNodes) follows the successors without a visited set and ends
        // with a StackOverflowError when they lead back to a node. A node with an entry in
        // the successor cache and none in the wedge cache is still being computed.
        match successor_cache.entry(key) {
            Entry::Occupied(_) => panic!(
                "org.eclipse.elk.core.UnsupportedGraphException: The edges that can be reached \
                 from the root node form a cycle, the radial layout algorithm can only lay out \
                 a tree."
            ),
            Entry::Vacant(entry) => {
                entry.insert(Vec::new());
            }
        }
        let successors = Self::get_successors(node);
        let child_space = successors
            .iter()
            .map(|child| {
                ensure_sufficient_stack(|| {
                    Self::build_caches_recursive(
                        child,
                        wedge_criteria,
                        successor_cache,
                        wedge_cache,
                    )
                })
            })
            .sum();
        let space = match wedge_criteria {
            AnnulusWedgeCriteria::LeafNumber if successors.is_empty() => 1.0,
            AnnulusWedgeCriteria::LeafNumber => child_space,
            AnnulusWedgeCriteria::NodeSize => {
                AnnulusWedgeByNodeSpace::combine_wedge_space(node, child_space)
            }
        };
        if let Some(cached) = successor_cache.get_mut(&key) {
            *cached = successors;
        }
        wedge_cache.insert(key, space);
        space
    }

    pub fn compare_polar(
        node1: &ElkNodeRef,
        node2: &ElkNodeRef,
        radial_offset: f64,
        node_offset_y: f64,
    ) -> Ordering {
        let arc1 = Self::polar_arc(node1, radial_offset, node_offset_y);
        let arc2 = Self::polar_arc(node2, radial_offset, node_offset_y);
        fuzzy_compare(arc1, arc2, Self::EPSILON)
    }

    pub fn find_largest_node_in_graph(graph: &ElkNodeRef) -> f64 {
        // Single borrow: get children + extract sizes in one pass
        let children_with_sizes: Vec<(ElkNodeRef, f64, f64)> = {
            let mut graph_mut = graph.borrow_mut();
            graph_mut
                .children()
                .iter()
                .map(|child| {
                    let mut child_mut = child.borrow_mut();
                    let shape = child_mut.connectable().shape();
                    let w = shape.width();
                    let h = shape.height();
                    drop(child_mut);
                    (child.clone(), w, h)
                })
                .collect()
        };
        let mut largest_child_size: f64 = 0.0;
        for (child, width, height) in children_with_sizes {
            let diameter = (width * width + height * height).sqrt();
            largest_child_size = largest_child_size.max(diameter);

            let largest_child =
                ensure_sufficient_stack(|| Self::find_largest_node_in_graph(&child));
            largest_child_size = largest_child_size.max(largest_child);
        }
        largest_child_size
    }

    pub fn get_next_level_nodes(nodes: &[ElkNodeRef]) -> Vec<ElkNodeRef> {
        let mut successors = Vec::new();
        for node in nodes {
            let next_level_nodes = Self::get_successors(node);
            successors.extend(next_level_nodes);
        }
        successors
    }

    /// Cached version of get_next_level_nodes — O(N) HashMap lookups, zero edge traversals.
    pub fn get_next_level_nodes_cached(
        nodes: &[ElkNodeRef],
        cache: &HashMap<usize, Vec<ElkNodeRef>>,
    ) -> Vec<ElkNodeRef> {
        let mut successors = Vec::new();
        for node in nodes {
            let key = node_key(node);
            if let Some(cached) = cache.get(&key) {
                successors.extend(cached.iter().cloned());
            }
        }
        successors
    }

    pub fn get_next_level_node_set(nodes: &[ElkNodeRef]) -> Vec<ElkNodeRef> {
        let mut successors = Vec::new();
        let mut seen = FxHashSet::default();
        for node in nodes {
            let next_level = Self::get_successor_set(node);
            for next in next_level {
                let key = node_key(&next);
                if seen.insert(key) {
                    successors.push(next);
                }
            }
        }
        successors
    }

    pub fn get_last_level_nodes(nodes: &[ElkNodeRef]) -> Vec<ElkNodeRef> {
        let mut parents = Vec::new();
        for node in nodes {
            if let Some(parent) = Self::get_tree_parent(node) {
                parents.push(parent);
            }
        }
        parents
    }

    pub fn center_nodes_on_radi(node: &ElkNodeRef, x_pos: f64, y_pos: f64) {
        let mut node_mut = node.borrow_mut();
        let shape = node_mut.connectable().shape();
        let w = shape.width();
        let h = shape.height();
        shape.set_location(x_pos - w / 2.0, y_pos - h / 2.0);
    }

    pub fn shift_closest_edge_to_radi(node: &ElkNodeRef, x_pos: f64, y_pos: f64) {
        // Single borrow for read + write (was 4 separate borrows)
        let mut node_mut = node.borrow_mut();
        let shape = node_mut.connectable().shape();
        let width = shape.width();
        let height = shape.height();

        if fuzzy_equals(x_pos, 0.0, Self::EPSILON) && fuzzy_equals(y_pos, 0.0, Self::EPSILON) {
            shape.set_location(x_pos - width / 2.0, y_pos - height / 2.0);
        } else if x_pos < 0.0 {
            if y_pos < 0.0 {
                shape.set_location(x_pos - width, y_pos);
            } else {
                shape.set_location(x_pos - width, y_pos + height);
            }
        } else if y_pos < 0.0 {
            shape.set_location(x_pos, y_pos);
        } else {
            shape.set_location(x_pos, y_pos + height);
        }
    }

    pub fn get_tree_parent(node: &ElkNodeRef) -> Option<ElkNodeRef> {
        let incoming_edges = ElkGraphUtil::all_incoming_edges(node);
        let edge = incoming_edges.first()?;
        let source = {
            let edge_borrow = edge.borrow();
            edge_borrow.sources_ro().get(0)
        }?;
        ElkGraphUtil::connectable_shape_to_node(&source)
    }

    fn polar_arc(node: &ElkNodeRef, radial_offset: f64, node_offset_y: f64) -> f64 {
        let position = {
            let mut node_mut = node.borrow_mut();
            node_mut
                .connectable()
                .shape()
                .graph_element()
                .properties_mut()
                .get_property(CoreOptions::POSITION)
        }
        // Java: the comparator reads `position1.x` (NullPointerException without a position).
        .unwrap_or_else(|| {
            panic!(
                "org.eclipse.elk.core.UnsupportedGraphException: A node has no position \
                 (elk.position), which the sorter POLAR_COORDINATE needs to order the nodes \
                 below a common parent."
            )
        });

        let x_pos = position.x;
        let y_pos = position.y + node_offset_y;
        let mut arc = y_pos.atan2(x_pos);
        if arc < 0.0 {
            arc += Self::TWO_PI;
        }
        arc += radial_offset;
        if arc > Self::TWO_PI {
            arc -= Self::TWO_PI;
        }
        arc
    }
}

fn fuzzy_compare(a: f64, b: f64, epsilon: f64) -> Ordering {
    guava_fuzzy_compare(a, b, epsilon).cmp(&0)
}

fn fuzzy_equals(a: f64, b: f64, epsilon: f64) -> bool {
    guava_fuzzy_equals(a, b, epsilon)
}

fn node_key(node: &ElkNodeRef) -> usize {
    Rc::as_ptr(node) as usize
}

struct RadialSuccessorCacheState {
    depth: usize,
    entry: Option<(usize, FxHashMap<usize, Vec<ElkNodeRef>>)>,
}

thread_local! {
    static RADIAL_SUCCESSOR_CACHE: std::cell::RefCell<RadialSuccessorCacheState> =
        const {
            std::cell::RefCell::new(RadialSuccessorCacheState {
                depth: 0,
                entry: None,
            })
        };
}

pub(crate) struct SuccessorCacheGuard {
    prev: Option<(usize, FxHashMap<usize, Vec<ElkNodeRef>>)>,
}

impl SuccessorCacheGuard {
    fn new() -> Self {
        let prev = RADIAL_SUCCESSOR_CACHE.with(|cell| {
            let mut state = cell.borrow_mut();
            state.depth += 1;
            state.entry.take()
        });
        Self { prev }
    }
}

impl Drop for SuccessorCacheGuard {
    fn drop(&mut self) {
        RADIAL_SUCCESSOR_CACHE.with(|cell| {
            let mut state = cell.borrow_mut();
            state.depth = state.depth.saturating_sub(1);
            state.entry = self.prev.take();
        });
    }
}
