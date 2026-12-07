//! `java_tim_sort` against what `Collections.sort` does on a JVM (OpenJDK 21).
//!
//! `tests/java_tim_sort/cases.txt` is the output of `tests/java_tim_sort/TimSortReference.java`.
//! The comparators here are the ones of that program.

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};

use org_eclipse_elk_core::org::eclipse::elk::core::util::java_tim_sort::{
    java_tim_sort, COMPARISON_CONTRACT_MESSAGE,
};

const CASES: &str = include_str!("../java_tim_sort/cases.txt");

struct Comparator {
    kind: i32,
    comparisons: i32,
    hash: i64,
    answers: HashMap<i64, i32>,
}

impl Comparator {
    fn new(kind: i32) -> Self {
        Comparator {
            kind,
            comparisons: 0,
            hash: 0,
            answers: HashMap::new(),
        }
    }

    fn compare(&mut self, x: i32, y: i32) -> i32 {
        self.comparisons += 1;
        self.hash = self
            .hash
            .wrapping_mul(1_000_003)
            .wrapping_add(i64::from(x) * 1009)
            .wrapping_add(i64::from(y));
        let order = |a: i32, b: i32| match a.cmp(&b) {
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => 1,
        };
        match self.kind {
            0 => order(x / 4, y / 4),
            1 => {
                if x / 4 != y / 4 {
                    return order(x / 4, y / 4);
                }
                let key = i64::from(x) * 100_000 + i64::from(y);
                if let Some(answer) = self.answers.get(&key) {
                    return *answer;
                }
                self.answers.insert(key, -1);
                self.answers
                    .insert(i64::from(y) * 100_000 + i64::from(x), 1);
                -1
            }
            _ => ((i64::from(x) * 31 + i64::from(y) * 17) % 3) as i32 - 1,
        }
    }
}

fn numbers(text: &str) -> Vec<i32> {
    if text.is_empty() {
        return Vec::new();
    }
    text.split(',')
        .map(|value| value.parse().expect("number"))
        .collect()
}

#[test]
fn sorts_like_collections_sort_on_a_jvm() {
    let mut cases = 0;
    let mut merged = 0;
    let mut failures = 0;
    for (index, line) in CASES.lines().enumerate() {
        let fields: Vec<&str> = line.split(';').collect();
        assert_eq!(fields.len(), 5, "case {index}");
        let kind: i32 = fields[0].parse().expect("kind");
        let mut values = numbers(fields[1]);
        let java_comparisons: i32 = fields[3].parse().expect("comparisons");
        let java_hash: i64 = fields[4].parse().expect("hash");

        let mut comparator = Comparator::new(kind);
        let result = catch_unwind(AssertUnwindSafe(|| {
            java_tim_sort(&mut values, |x, y| comparator.compare(*x, *y));
        }));

        if fields[2] == "!" {
            let message = result
                .expect_err("Java throws for this case")
                .downcast_ref::<String>()
                .cloned()
                .unwrap_or_default();
            assert_eq!(message, COMPARISON_CONTRACT_MESSAGE, "case {index}");
            failures += 1;
        } else {
            assert!(result.is_ok(), "case {index}: Java sorts this case");
            assert_eq!(values, numbers(fields[2]), "case {index}: order");
        }
        assert_eq!(
            comparator.comparisons, java_comparisons,
            "case {index}: number of comparisons"
        );
        assert_eq!(comparator.hash, java_hash, "case {index}: comparisons");

        cases += 1;
        if values.len() >= 32 {
            merged += 1;
        }
    }
    // Three comparators, twenty sizes, three input shapes. Sizes from 32 on run the merges.
    assert_eq!(cases, 180);
    assert_eq!(merged, 81);
    assert!(failures > 0, "no case covers the contract failure");
}

#[test]
fn keeps_the_order_of_equal_elements() {
    let mut values: Vec<(i32, char)> = vec![(2, 'a'), (1, 'b'), (2, 'c'), (1, 'd'), (0, 'e')];
    java_tim_sort(&mut values, |x, y| x.0 - y.0);
    assert_eq!(
        values,
        vec![(0, 'e'), (1, 'b'), (1, 'd'), (2, 'a'), (2, 'c')]
    );
}

/// The reason this sort exists: a comparator that answers "less" for both orders of two
/// elements. `Collections.sort` compares the later element with the earlier one, so it swaps
/// them; an insertion sort that compares the earlier one with the later one keeps them.
#[test]
fn swaps_two_elements_that_are_both_less_than_the_other() {
    let mut values = vec!['a', 'b'];
    java_tim_sort(&mut values, |_, _| -1);
    assert_eq!(values, vec!['b', 'a']);
}
