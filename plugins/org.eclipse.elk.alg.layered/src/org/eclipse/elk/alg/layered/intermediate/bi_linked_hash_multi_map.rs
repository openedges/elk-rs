//! Port of `BiLinkedHashMultiMap`, the layer map of the model order node promotion.
//!
//! Java declares it generic, `BiLinkedHashMultiMap<K extends Comparable<K>, V>`. Its only user,
//! `NodePromotion`, instantiates it as `BiLinkedHashMultiMap<Integer, LNode>`, so this port has
//! exactly these types: layer ids as `java.lang.Integer` objects ([`BoxedInteger`]) and nodes
//! by identity (`LNode` does not override `equals`).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::org::eclipse::elk::alg::layered::graph::LNodeRef;

/// A `java.lang.Integer` object: its value and the boxing that made it.
///
/// `NodePromotion` compares two layer ids with `==` on `Integer` references, which is true only
/// for the same object. `Integer.valueOf` returns a shared object for the values -128..=127 and
/// a new object for every other value.
#[derive(Clone, Copy, Debug)]
pub struct BoxedInteger {
    value: i32,
    /// 0 for the shared objects of `Integer.valueOf`, a number unique per boxing otherwise.
    identity: u64,
}

impl BoxedInteger {
    /// The unboxed value (`intValue()`).
    pub fn value(self) -> i32 {
        self.value
    }

    /// Java `==` on two `Integer` references.
    pub fn same_object(self, other: BoxedInteger) -> bool {
        self.value == other.value && self.identity == other.identity
    }
}

/// `BiLinkedHashMultiMap<Integer, LNode>`.
///
/// Java keeps the keys in a `LinkedHashMap<Integer, LinkedList<LNode>>`. Its users only ask
/// for the number of keys, for the extreme keys and for the keys sorted by value, so the
/// insertion order of the keys is not kept here. A key, once added, is never removed, also
/// when its list becomes empty.
#[derive(Default)]
pub struct BiLinkedHashMultiMap {
    multi_map_key_to_values: BTreeMap<i32, Vec<LNodeRef>>,
    hash_map_values_to_key: HashMap<usize, BoxedInteger>,
    next_identity: u64,
}

impl BiLinkedHashMultiMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// `Integer.valueOf(value)`, the boxing that Java does when it passes an `int` as a key.
    pub fn box_key(&mut self, value: i32) -> BoxedInteger {
        if (-128..=127).contains(&value) {
            BoxedInteger { value, identity: 0 }
        } else {
            self.next_identity += 1;
            BoxedInteger {
                value,
                identity: self.next_identity,
            }
        }
    }

    /// Adds all values to the given key.
    pub fn put_all(&mut self, key: BoxedInteger, values: &[LNodeRef]) {
        for value in values {
            self.put(key, value);
        }
    }

    /// Adds a value to the given key and removes it from the list of its previous key.
    pub fn put(&mut self, key: BoxedInteger, value: &LNodeRef) {
        let value_key = node_key(value);
        if let Some(old_key) = self.hash_map_values_to_key.get(&value_key).copied() {
            // `LinkedList.remove(Object)` removes the first occurrence.
            if let Some(values) = self.multi_map_key_to_values.get_mut(&old_key.value) {
                if let Some(position) = values
                    .iter()
                    .position(|candidate| Arc::ptr_eq(candidate, value))
                {
                    values.remove(position);
                }
            }
        }
        self.multi_map_key_to_values
            .entry(key.value)
            .or_default()
            .push(value.clone());
        self.hash_map_values_to_key.insert(value_key, key);
    }

    /// The key of the given value, `null` (`None`) for a value that was never added.
    pub fn get_key(&self, value: &LNodeRef) -> Option<BoxedInteger> {
        self.hash_map_values_to_key.get(&node_key(value)).copied()
    }

    /// The values of the given key, an empty list for a key that has none.
    ///
    /// Java returns the stored `LinkedList` itself. Callers that keep the list while the map
    /// changes read it again through [`Self::values_len`] and [`Self::value_at`].
    pub fn values(&self, key: i32) -> &[LNodeRef] {
        self.multi_map_key_to_values
            .get(&key)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// `getValues(key).size()`.
    pub fn values_len(&self, key: i32) -> usize {
        self.values(key).len()
    }

    /// `getValues(key).get(index)`.
    pub fn value_at(&self, key: i32, index: usize) -> LNodeRef {
        self.values(key)[index].clone()
    }

    /// `keySet().size()`.
    pub fn key_count(&self) -> usize {
        self.multi_map_key_to_values.len()
    }

    /// The keys sorted by value (`keySet().stream().sorted()`).
    pub fn sorted_keys(&self) -> Vec<i32> {
        self.multi_map_key_to_values.keys().copied().collect()
    }

    /// True if no key is greater than the given key.
    pub fn is_maximal_key(&self, key: i32) -> bool {
        self.multi_map_key_to_values
            .keys()
            .all(|other_key| key >= *other_key)
    }

    /// True if no key is smaller than the given key.
    pub fn is_minimal_key(&self, key: i32) -> bool {
        self.multi_map_key_to_values
            .keys()
            .all(|other_key| key <= *other_key)
    }
}

fn node_key(node: &LNodeRef) -> usize {
    Arc::as_ptr(node) as usize
}
