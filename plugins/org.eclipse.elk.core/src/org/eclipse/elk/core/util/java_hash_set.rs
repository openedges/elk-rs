//! The iteration order of a `java.util.HashSet` whose elements have value-based hash codes.
//!
//! Java code that iterates over a `HashSet` (or copies it into a list) visits the elements in
//! the order of the hash table: bucket by bucket, and inside a bucket in the order in which the
//! elements were added. Where the result of an algorithm depends on that order (for example a
//! stable sort that keeps equal elements in iteration order), the Java result can only be
//! reproduced with the same table. This is the table of `java.util.HashMap` of OpenJDK 21:
//! initial capacity 16, load factor 0.75, capacity doubling, `hash ^ (hash >>> 16)` as the
//! bucket hash, and the capacity doubling that `HashMap` does instead of building a tree while
//! the table has fewer than 64 buckets.
//!
//! One part of `HashMap` is not reproduced: a bucket that receives a ninth element while the
//! table has 64 or more buckets is turned into a red-black tree by Java, which changes the
//! order of the elements of that bucket. Here such a bucket keeps the order in which its
//! elements were added.

use crate::org::eclipse::elk::core::math::KVector;

/// The value that `Object.hashCode()` returns for the Java counterpart of a type.
pub trait JavaHashCode {
    fn java_hash_code(&self) -> i32;
}

/// Java: `Double.hashCode(double)`.
pub fn java_double_hash_code(value: f64) -> i32 {
    // Double.doubleToLongBits: every NaN has the same bits
    let bits = if value.is_nan() {
        0x7ff8_0000_0000_0000_u64
    } else {
        value.to_bits()
    };
    (bits ^ (bits >> 32)) as u32 as i32
}

impl JavaHashCode for KVector {
    /// Java: `KVector.hashCode()`.
    fn java_hash_code(&self) -> i32 {
        java_double_hash_code(self.x).wrapping_add(java_double_hash_code(self.y).reverse_bits())
    }
}

const DEFAULT_INITIAL_CAPACITY: usize = 16;
const TREEIFY_THRESHOLD: usize = 8;
const MIN_TREEIFY_CAPACITY: usize = 64;

#[derive(Clone, Debug)]
struct Node<T> {
    hash: i32,
    value: T,
}

/// A set with the iteration order of `java.util.HashSet`.
#[derive(Clone, Debug)]
pub struct JavaHashSet<T> {
    /// The buckets. Empty until the first element is added, like the lazily created table of
    /// `HashMap`.
    table: Vec<Vec<Node<T>>>,
    size: usize,
    threshold: usize,
}

impl<T> Default for JavaHashSet<T> {
    fn default() -> Self {
        JavaHashSet {
            table: Vec::new(),
            size: 0,
            threshold: 0,
        }
    }
}

impl<T> JavaHashSet<T> {
    /// Java: `new HashSet<>()`.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.size
    }

    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// Java: `HashSet.clear()`. The table keeps its capacity.
    pub fn clear(&mut self) {
        for bucket in &mut self.table {
            bucket.clear();
        }
        self.size = 0;
    }

    /// The elements in the order of `HashSet.iterator()`.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.table
            .iter()
            .flat_map(|bucket| bucket.iter().map(|node| &node.value))
    }

    /// Java: a loop over `iterator()` that calls `Iterator.remove()` for the elements that are
    /// not kept.
    pub fn retain<F: FnMut(&T) -> bool>(&mut self, mut keep: F) {
        let mut size = 0;
        for bucket in &mut self.table {
            bucket.retain(|node| keep(&node.value));
            size += bucket.len();
        }
        self.size = size;
    }

    /// Java: `HashMap.resize()`.
    fn resize(&mut self) {
        let old_capacity = self.table.len();
        if old_capacity == 0 {
            self.table = (0..DEFAULT_INITIAL_CAPACITY).map(|_| Vec::new()).collect();
            self.threshold = DEFAULT_INITIAL_CAPACITY * 3 / 4;
            return;
        }
        let new_capacity = old_capacity * 2;
        self.threshold *= 2;
        let mut table: Vec<Vec<Node<T>>> = (0..new_capacity).map(|_| Vec::new()).collect();
        for (index, bucket) in std::mem::take(&mut self.table).into_iter().enumerate() {
            // the elements of a bucket stay at the index or move up by the old capacity, and
            // keep their relative order
            for node in bucket {
                let target = if (node.hash as u32 as usize) & old_capacity == 0 {
                    index
                } else {
                    index + old_capacity
                };
                table[target].push(node);
            }
        }
        self.table = table;
    }

    fn bucket_index(&self, hash: i32) -> usize {
        (self.table.len() - 1) & (hash as u32 as usize)
    }
}

/// Java: `HashMap.hash(Object)`.
fn spread(hash_code: i32) -> i32 {
    hash_code ^ ((hash_code as u32) >> 16) as i32
}

impl<T: JavaHashCode + PartialEq> JavaHashSet<T> {
    /// Java: `HashSet.add(E)`. Returns `false` and keeps the element that is in the set if the
    /// set has an equal element.
    pub fn insert(&mut self, value: T) -> bool {
        let hash = spread(value.java_hash_code());
        if self.table.is_empty() {
            self.resize();
        }
        let index = self.bucket_index(hash);
        let bucket = &mut self.table[index];
        if bucket
            .iter()
            .any(|node| node.hash == hash && node.value == value)
        {
            return false;
        }
        let bucket_len = bucket.len();
        bucket.push(Node { hash, value });
        // HashMap.putVal calls treeifyBin for the ninth element of a bucket. While the table
        // is smaller than MIN_TREEIFY_CAPACITY, treeifyBin doubles the table instead.
        if bucket_len >= TREEIFY_THRESHOLD && self.table.len() < MIN_TREEIFY_CAPACITY {
            self.resize();
        }
        self.size += 1;
        if self.size > self.threshold {
            self.resize();
        }
        true
    }

    /// Java: `HashSet.addAll(Collection)`, with the elements in the order of the collection.
    pub fn add_all<I: IntoIterator<Item = T>>(&mut self, values: I) {
        for value in values {
            self.insert(value);
        }
    }

    pub fn contains(&self, value: &T) -> bool {
        if self.table.is_empty() {
            return false;
        }
        let hash = spread(value.java_hash_code());
        self.table[self.bucket_index(hash)]
            .iter()
            .any(|node| node.hash == hash && node.value == *value)
    }

    /// Java: `HashSet.remove(Object)`.
    pub fn remove(&mut self, value: &T) -> bool {
        if self.table.is_empty() {
            return false;
        }
        let hash = spread(value.java_hash_code());
        let index = self.bucket_index(hash);
        let bucket = &mut self.table[index];
        match bucket
            .iter()
            .position(|node| node.hash == hash && node.value == *value)
        {
            Some(position) => {
                bucket.remove(position);
                self.size -= 1;
                true
            }
            None => false,
        }
    }
}

impl<T> IntoIterator for JavaHashSet<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    /// The elements in the order of `HashSet.iterator()`.
    fn into_iter(self) -> Self::IntoIter {
        self.table
            .into_iter()
            .flatten()
            .map(|node| node.value)
            .collect::<Vec<_>>()
            .into_iter()
    }
}

impl<'a, T> IntoIterator for &'a JavaHashSet<T> {
    type Item = &'a T;
    type IntoIter = std::vec::IntoIter<&'a T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter().collect::<Vec<_>>().into_iter()
    }
}
