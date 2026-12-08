//! Java `FanProcessor`.
//!
//! Java gives each node an identifier: the identifier of its parent followed by its index among
//! the nodes of its level with the same parent identifier. It walks the tree level by level, and a
//! node with more than one parent, which the breadth-first treeifier leaves, is in a level once for
//! every edge that leads to it. Java compares the identifiers of consecutive nodes by identity
//! (`pId != tNode.getProperty(ID)`): each identifier here carries the number of the `String` object
//! that Java would make for it. Identifiers of different lengths in one level make Java fail with
//! a `StringIndexOutOfBoundsException`; the layout fails with an `UnsupportedGraphException`.
//!
//! For each level, Java counts how many identifiers start with each prefix, and keeps the sum and
//! the largest count of each prefix over the levels; the fan and the descendants of a node are the
//! values of its identifier. Java builds every prefix as a string, which takes time quadratic in
//! the length of the identifiers. Here the identifiers are nodes of a trie of their characters, so
//! equal identifiers are one trie node and the prefixes of an identifier are its trie ancestors.
//!
//! Only the orders by fan, by descendants and by constraint read the fan and the descendants. For
//! the order by model order the identifiers are followed by their lengths only, which is enough to
//! fail where Java fails.

use std::collections::hash_map::Entry;

use rustc_hash::FxHashMap;

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;

use crate::org::eclipse::elk::alg::mrtree::graph::{TGraphRef, TNodeRef};
use crate::org::eclipse::elk::alg::mrtree::options::{
    InternalProperties, MrTreeOptions, OrderWeighting,
};
use crate::org::eclipse::elk::alg::mrtree::tree_util::{check_paths, LEVEL_CYCLE_MESSAGE};

const ID_LENGTH_MESSAGE: &str = "org.eclipse.elk.core.UnsupportedGraphException: Nodes with \
     more than one parent give the nodes of a level identifiers of different lengths, so the \
     fan of the tree cannot be computed.";
const ID_TOO_LONG_MESSAGE: &str = "org.eclipse.elk.core.UnsupportedGraphException: Nodes with \
     more than one parent make the identifiers of the nodes too long to compute the fan of the \
     tree.";
const TREE_TOO_DEEP_MESSAGE: &str = "org.eclipse.elk.core.UnsupportedGraphException: The tree \
     is too deep to compute its fan: the identifiers of its nodes are too long.";

/// Nodes with more than one parent can make the identifiers grow exponentially with the depth
/// of the tree; Java then builds strings of quadratic total length and does not finish. A very
/// deep tree (a chain of some 45,000 levels) has the same effect. The layout fails when the
/// characters of the prefixes that are counted exceed this number.
const MAX_PREFIX_STEPS: u64 = 1_000_000_000;

#[derive(Default)]
pub struct FanProcessor;

/// The nodes that the walk from the root reaches, and the identifier of each node.
struct Identifiers {
    nodes: Vec<TNodeRef>,
    /// Java `getChildren()`: the target of each outgoing edge, in the order of the edges. The
    /// children of node `i` are `child_list[child_start[i]..child_start[i + 1]]`.
    child_start: Vec<usize>,
    child_list: Vec<usize>,
    /// The number of the `String` object of the identifier; 0 for the default of Java `ID`, the
    /// empty string, which all nodes without an identifier share.
    object: Vec<u64>,
    length: Vec<usize>,
    /// The trie node of the identifier, if the fan is computed.
    trie_node: Vec<u32>,
    /// Whether an edge leads to a node that the walk had reached already. If not, the nodes form
    /// a tree: the walk by levels ends, and each node has one path from the root.
    reached_again: bool,
}

impl Identifiers {
    /// Reads the nodes that the walk from `root` reaches, with one lock for each node.
    fn read(root: &TNodeRef, capacity: usize) -> Self {
        let mut index: FxHashMap<usize, usize> =
            FxHashMap::with_capacity_and_hasher(capacity, Default::default());
        let mut nodes = Vec::with_capacity(capacity);
        nodes.push(root.clone());
        index.insert(node_key(root), 0);
        let mut child_start = vec![0];
        let mut child_list = Vec::new();
        let mut targets = Vec::new();
        let mut reached_again = false;
        let mut next = 0;
        while next < nodes.len() {
            targets.clear();
            nodes[next].lock().extend_children(&mut targets);
            for target in targets.drain(..) {
                let i = match index.entry(node_key(&target)) {
                    Entry::Occupied(entry) => {
                        reached_again = true;
                        *entry.get()
                    }
                    Entry::Vacant(entry) => {
                        nodes.push(target);
                        *entry.insert(nodes.len() - 1)
                    }
                };
                child_list.push(i);
            }
            child_start.push(child_list.len());
            next += 1;
        }
        let count = nodes.len();
        Identifiers {
            nodes,
            child_start,
            child_list,
            object: vec![0; count],
            length: vec![0; count],
            trie_node: vec![0; count],
            reached_again,
        }
    }

    fn children(&self, node: usize) -> &[usize] {
        &self.child_list[self.child_start[node]..self.child_start[node + 1]]
    }
}

/// The strings of the identifiers and of their prefixes, with the values that Java keeps for
/// each prefix in `gloFanMap` and `gloDescMap`. Node 0 is the empty string.
struct Trie {
    parent: Vec<u32>,
    depth: Vec<u32>,
    child: FxHashMap<(u32, u8), u32>,
    fan: Vec<i32>,
    descendants: Vec<i32>,
    /// The number of identifiers of the current level with the prefix of each node.
    count: Vec<i32>,
}

impl Trie {
    fn new() -> Self {
        Trie {
            parent: vec![0],
            depth: vec![0],
            child: FxHashMap::default(),
            fan: vec![0],
            descendants: vec![0],
            count: vec![0],
        }
    }

    /// The node of the string of `node` followed by `suffix`.
    fn extend(&mut self, mut node: u32, suffix: &[u8]) -> u32 {
        for &character in suffix {
            let next = self.parent.len() as u32;
            node = *self.child.entry((node, character)).or_insert_with(|| {
                self.parent.push(node);
                self.depth.push(self.depth[node as usize] + 1);
                self.fan.push(0);
                self.descendants.push(0);
                self.count.push(0);
                next
            });
        }
        node
    }
}

impl ILayoutProcessor<TGraphRef> for FanProcessor {
    fn process(&mut self, graph: &mut TGraphRef, progress_monitor: &mut dyn IElkProgressMonitor) {
        progress_monitor.begin("Processor compute fanout", 1.0);

        let (root, node_count, weighting) = {
            let graph_guard = graph.lock();
            let nodes = graph_guard.nodes();
            (
                nodes
                    .iter()
                    .find(|node| {
                        node.lock()
                            .get_property(InternalProperties::ROOT)
                            .unwrap_or(false)
                    })
                    .cloned(),
                nodes.len(),
                graph_guard
                    .get_property(MrTreeOptions::WEIGHTING)
                    .unwrap_or(OrderWeighting::ModelOrder),
            )
        };
        let compute_fan = weighting != OrderWeighting::ModelOrder;

        let mut values: FxHashMap<usize, (i32, i32)> = FxHashMap::default();
        if let Some(root) = root {
            let mut ids = Identifiers::read(&root, node_count);
            let visits = if ids.reached_again {
                check_paths(
                    ids.nodes.len(),
                    0,
                    |node| ids.children(node),
                    LEVEL_CYCLE_MESSAGE,
                )
                .visits
            } else {
                ids.nodes.len() as u64
            };
            if compute_fan {
                let mut trie = Trie::new();
                Self::calculate_fan(&mut ids, Some(&mut trie));
                for (i, node) in ids.nodes.iter().enumerate() {
                    if ids.object[i] != 0 {
                        let t = ids.trie_node[i] as usize;
                        values.insert(node_key(node), (trie.fan[t], trie.descendants[t]));
                    }
                }
            } else if visits > ids.nodes.len() as u64 {
                // In a tree, all identifiers of a level have the same length.
                Self::calculate_fan(&mut ids, None);
            }
        }

        if compute_fan {
            let nodes = graph.lock().nodes().clone();
            for node in nodes {
                // A node without an identifier gets the values of the key `""`, the default of
                // Java `ID`, which no prefix is.
                let (fan, descendants) = values.get(&node_key(&node)).copied().unwrap_or((0, 0));
                let mut node_guard = node.lock();
                node_guard.set_property(InternalProperties::FAN, Some(fan));
                node_guard.set_property(InternalProperties::DESCENDANTS, Some(1 + descendants));
            }
        }

        progress_monitor.done();
    }
}

impl FanProcessor {
    /// Java `calculateFan`, one level after the other. Without a trie, only the lengths of the
    /// identifiers are followed.
    fn calculate_fan(ids: &mut Identifiers, mut trie: Option<&mut Trie>) {
        let mut next_object = 1u64;
        let mut steps = 0u64;
        let mut current_level: Vec<usize> = vec![0];
        // The trie nodes whose count the current level has set, by depth.
        let mut touched: Vec<Vec<u32>> = Vec::new();
        while !current_level.is_empty() {
            let mut next_level: Vec<usize> = Vec::new();
            let digits = decimal_digits(current_level.len());
            let mut parent_object = 0u64;
            let mut parent_length = 0usize;
            let mut parent_trie_node = 0u32;
            let mut index = 0usize;
            let mut last_length = 0usize;

            for &node in &current_level {
                if parent_object != ids.object[node] {
                    parent_object = ids.object[node];
                    parent_length = ids.length[node];
                    parent_trie_node = ids.trie_node[node];
                    index = 0;
                }
                let suffix = Self::format_right(index as i32, digits);
                index += 1;
                // Java: the parent identifier and the suffix. The default identifier is the empty
                // string, so a child of a node without an identifier gets only the suffix.
                let (length, trie_node) = if parent_object != 0 {
                    (parent_length + suffix.len(), parent_trie_node)
                } else {
                    (suffix.len(), 0)
                };
                let trie_node = match trie.as_deref_mut() {
                    Some(trie) => trie.extend(trie_node, suffix.as_bytes()),
                    None => 0,
                };
                let object = next_object;
                next_object += 1;
                ids.object[node] = object;
                ids.length[node] = length;
                ids.trie_node[node] = trie_node;
                for k in ids.child_start[node]..ids.child_start[node + 1] {
                    let child = ids.child_list[k];
                    next_level.push(child);
                    ids.object[child] = object;
                    ids.length[child] = length;
                    ids.trie_node[child] = trie_node;
                }
                last_length = length;
            }

            // Java counts, for each `i` below `id.length() - digits` of the last identifier, the
            // first `i + 1` characters of the identifier that each node of the level has now.
            let prefixes = last_length.saturating_sub(digits);
            if prefixes > 0 {
                if current_level
                    .iter()
                    .any(|&node| ids.length[node] < prefixes)
                {
                    panic!("{ID_LENGTH_MESSAGE}");
                }
                if let Some(trie) = trie.as_deref_mut() {
                    Self::count_prefixes(
                        trie,
                        ids,
                        &current_level,
                        prefixes,
                        &mut touched,
                        &mut steps,
                    );
                }
            }

            current_level = next_level;
        }
    }

    /// Adds the counts of the prefixes of the identifiers of `level` up to `prefixes` characters
    /// to the values of the trie: Java `locFanMap` and its merge into the global maps.
    fn count_prefixes(
        trie: &mut Trie,
        ids: &Identifiers,
        level: &[usize],
        prefixes: usize,
        touched: &mut Vec<Vec<u32>>,
        steps: &mut u64,
    ) {
        if touched.len() <= prefixes {
            touched.resize_with(prefixes + 1, Vec::new);
        }
        let mut add_steps = |count: usize| {
            *steps += count as u64;
            if *steps > MAX_PREFIX_STEPS {
                if ids.reached_again {
                    panic!("{ID_TOO_LONG_MESSAGE}");
                }
                panic!("{TREE_TOO_DEEP_MESSAGE}");
            }
        };
        // The prefix with `prefixes` characters of each identifier.
        for &node in level {
            let mut prefix = ids.trie_node[node];
            let up = ids.length[node] - prefixes;
            add_steps(up);
            for _ in 0..up {
                prefix = trie.parent[prefix as usize];
            }
            if trie.count[prefix as usize] == 0 {
                touched[prefixes].push(prefix);
            }
            trie.count[prefix as usize] += 1;
        }
        // The shorter prefixes, from the longest to the shortest.
        for depth in (1..=prefixes).rev() {
            let nodes = std::mem::take(&mut touched[depth]);
            add_steps(nodes.len());
            for &prefix in &nodes {
                let prefix = prefix as usize;
                let count = trie.count[prefix];
                trie.count[prefix] = 0;
                trie.descendants[prefix] += count;
                if trie.fan[prefix] < count {
                    trie.fan[prefix] = count;
                }
                let parent = trie.parent[prefix];
                if depth > 1 {
                    if trie.count[parent as usize] == 0 {
                        touched[depth - 1].push(parent);
                    }
                    trie.count[parent as usize] += count;
                }
            }
            touched[depth] = nodes;
            touched[depth].clear();
        }
    }

    pub fn format_right(value: i32, len: usize) -> String {
        let mut s = value.to_string();
        while s.len() < len {
            s.insert(0, '0');
        }
        s
    }
}

/// Java `(int) (Math.floor(Math.log10(size)) + 1)` for a positive size: Java `Math.log10` is
/// exact at the powers of ten, so this is the number of decimal digits.
fn decimal_digits(size: usize) -> usize {
    let mut digits = 1;
    let mut rest = size / 10;
    while rest > 0 {
        digits += 1;
        rest /= 10;
    }
    digits
}

fn node_key(node: &TNodeRef) -> usize {
    std::sync::Arc::as_ptr(node) as usize
}
