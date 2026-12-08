//! Port of Java's `CompareFuzzy`, which compares with Guava `DoubleMath.fuzzyEquals` and
//! `DoubleMath.fuzzyCompare`. Two equal infinities are equal, and NaN is equal to itself and
//! greater than every other value.

use org_eclipse_elk_core::org::eclipse::elk::core::util::java_math::{
    guava_fuzzy_compare, guava_fuzzy_equals,
};

pub const TOLERANCE: f64 = 0.0001;

pub fn eq(d1: f64, d2: f64) -> bool {
    guava_fuzzy_equals(d1, d2, TOLERANCE)
}

pub fn gt(d1: f64, d2: f64) -> bool {
    guava_fuzzy_compare(d1, d2, TOLERANCE) > 0
}

pub fn lt(d1: f64, d2: f64) -> bool {
    guava_fuzzy_compare(d1, d2, TOLERANCE) < 0
}

pub fn ge(d1: f64, d2: f64) -> bool {
    guava_fuzzy_compare(d1, d2, TOLERANCE) >= 0
}

pub fn le(d1: f64, d2: f64) -> bool {
    guava_fuzzy_compare(d1, d2, TOLERANCE) <= 0
}
