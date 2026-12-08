//! Java `Math.min`, `Math.max`, `Math.round`, `Double.compare` and `Double.toString` for
//! `double` values, and Guava `DoubleMath.fuzzyEquals` and `DoubleMath.fuzzyCompare`.
//!
//! `f64::min` and `f64::max` return the other value when one value is NaN. Java returns NaN,
//! so a layout whose arithmetic gives NaN in Java gives NaN here too. The two functions also
//! order the zeros like Java: -0.0 is less than 0.0.

/// Java `Math.min(a, b)`.
pub fn java_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_negative() { a } else { b };
    }
    if a <= b {
        a
    } else {
        b
    }
}

/// Java `Math.max(a, b)`.
pub fn java_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_positive() { a } else { b };
    }
    if a >= b {
        a
    } else {
        b
    }
}

/// Java `Math.round(double)`: the closest `long`, the higher one for a value halfway between
/// two integers. NaN gives 0, and values beyond the range of `long` give its limits.
pub fn java_round(value: f64) -> i64 {
    let floor = value.floor();
    let rounded = if value - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    };
    // `as` gives 0 for NaN and saturates at the limits, like Java.
    rounded as i64
}

/// Java `(int) Math.round(value)`: the cast to `int` keeps the low 32 bits of the `long`, so
/// for example infinity gives -1.
pub fn java_round_to_int(value: f64) -> i32 {
    java_round(value) as i32
}

/// Java `Double.doubleToLongBits(value)`: the bits of `value`, with every NaN mapped to the same
/// value. `Double.equals` and `Double.hashCode` use it.
pub fn java_double_to_long_bits(value: f64) -> i64 {
    if value.is_nan() {
        0x7ff8_0000_0000_0000_i64
    } else {
        value.to_bits() as i64
    }
}

/// Java `Double.compare(a, b)`: -0.0 is less than 0.0, and NaN is equal to itself and greater
/// than every other value.
pub fn java_double_compare(a: f64, b: f64) -> std::cmp::Ordering {
    if a < b {
        std::cmp::Ordering::Less
    } else if a > b {
        std::cmp::Ordering::Greater
    } else {
        java_double_to_long_bits(a).cmp(&java_double_to_long_bits(b))
    }
}

/// Java `Double.toString(value)` of OpenJDK 21, which `StringBuilder.append(double)` and string
/// concatenation use: the shortest decimal that reads back as the same value, with at least one
/// digit after the point, and the `E` notation below `1e-3` and from `1e7` on.
pub fn java_double_to_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-Infinity".to_string()
        } else {
            "Infinity".to_string()
        };
    }
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0".to_string()
        } else {
            "0.0".to_string()
        };
    }

    let neg = value.is_sign_negative();
    let abs = value.abs();
    // OpenJDK 21 DoubleToDecimal keeps 2 significant digits for 8 tiny subnormal
    // magnitudes (t < C_TINY or s < 100 guard) where Rust's {:e} rounds to 1 digit.
    if let Some(subnormal) = match abs.to_bits() {
        1 => Some("4.9E-324"),
        2 => Some("9.9E-324"),
        10 => Some("4.9E-323"),
        12 => Some("5.9E-323"),
        14 => Some("6.9E-323"),
        16 => Some("7.9E-323"),
        18 => Some("8.9E-323"),
        20 => Some("9.9E-323"),
        _ => None,
    } {
        return if neg {
            format!("-{subnormal}")
        } else {
            subnormal.to_string()
        };
    }
    let sci = format!("{abs:e}");
    let (mantissa, exp_str) = sci.split_once('e').expect("scientific format contains 'e'");
    let exp: i32 = exp_str.parse().expect("valid exponent");

    let mut digits = String::with_capacity(mantissa.len());
    for ch in mantissa.chars() {
        if ch != '.' {
            digits.push(ch);
        }
    }

    let mut out = String::with_capacity(digits.len() + 8);
    if neg {
        out.push('-');
    }

    if (-3..7).contains(&exp) {
        if exp < 0 {
            out.push_str("0.");
            for _ in 0..(-exp - 1) {
                out.push('0');
            }
            out.push_str(&digits);
        } else {
            let int_digits = (exp + 1) as usize;
            if int_digits >= digits.len() {
                out.push_str(&digits);
                for _ in 0..(int_digits - digits.len()) {
                    out.push('0');
                }
                out.push_str(".0");
            } else {
                out.push_str(&digits[..int_digits]);
                out.push('.');
                out.push_str(&digits[int_digits..]);
            }
        }
    } else {
        out.push_str(&digits[..1]);
        out.push('.');
        if digits.len() == 1 {
            out.push('0');
        } else {
            out.push_str(&digits[1..]);
        }
        out.push('E');
        out.push_str(&exp.to_string());
    }
    out
}

/// Guava `DoubleMath.fuzzyEquals(a, b, tolerance)`: the values are at most `tolerance` apart,
/// or equal (two infinities of the same sign), or both NaN.
pub fn guava_fuzzy_equals(a: f64, b: f64, tolerance: f64) -> bool {
    (a - b).abs() <= tolerance || a == b || (a.is_nan() && b.is_nan())
}

/// Guava `DoubleMath.fuzzyCompare(a, b, tolerance)`: `0` for fuzzily equal values, else the
/// sign of `a - b`, with NaN above every other value.
pub fn guava_fuzzy_compare(a: f64, b: f64, tolerance: f64) -> i32 {
    if guava_fuzzy_equals(a, b, tolerance) {
        0
    } else if a < b {
        -1
    } else if a > b {
        1
    } else {
        i32::from(a.is_nan()) - i32::from(b.is_nan())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        guava_fuzzy_compare, guava_fuzzy_equals, java_double_compare, java_double_to_string,
        java_max, java_min, java_round, java_round_to_int,
    };
    use std::cmp::Ordering;

    #[test]
    fn compare_like_java() {
        assert_eq!(java_double_compare(-0.0, 0.0), Ordering::Less);
        assert_eq!(
            java_double_compare(f64::NAN, f64::INFINITY),
            Ordering::Greater
        );
        assert_eq!(java_double_compare(f64::NAN, -f64::NAN), Ordering::Equal);
        assert_eq!(java_double_compare(1.0, 2.0), Ordering::Less);
    }

    #[test]
    fn round_like_java() {
        assert_eq!(java_round(2.5), 3);
        assert_eq!(java_round(-2.5), -2);
        assert_eq!(java_round(0.49999999999999994), 0);
        assert_eq!(java_round(f64::NAN), 0);
        assert_eq!(java_round(f64::INFINITY), i64::MAX);
        assert_eq!(java_round(f64::NEG_INFINITY), i64::MIN);
        assert_eq!(java_round_to_int(f64::INFINITY), -1);
        assert_eq!(java_round_to_int(f64::NEG_INFINITY), 0);
        assert_eq!(java_round_to_int(4.0), 4);
    }

    #[test]
    fn nan_wins() {
        assert!(java_min(1.0, f64::NAN).is_nan());
        assert!(java_min(f64::NAN, 1.0).is_nan());
        assert!(java_max(1.0, f64::NAN).is_nan());
        assert!(java_max(f64::NAN, 1.0).is_nan());
    }

    #[test]
    fn zeros_are_ordered() {
        assert!(java_min(0.0, -0.0).is_sign_negative());
        assert!(java_min(-0.0, 0.0).is_sign_negative());
        assert!(java_max(0.0, -0.0).is_sign_positive());
        assert!(java_max(-0.0, 0.0).is_sign_positive());
    }

    #[test]
    fn ordinary_values() {
        assert_eq!(java_min(1.0, 2.0), 1.0);
        assert_eq!(java_max(1.0, 2.0), 2.0);
        assert_eq!(java_min(1.0, f64::INFINITY), 1.0);
        assert_eq!(java_max(-1.0, f64::NEG_INFINITY), -1.0);
    }

    #[test]
    fn guava_fuzzy_comparison() {
        assert!(guava_fuzzy_equals(1.0, 1.05, 0.1));
        assert!(guava_fuzzy_equals(f64::INFINITY, f64::INFINITY, 0.0));
        assert!(guava_fuzzy_equals(f64::NAN, f64::NAN, 0.0));
        assert!(!guava_fuzzy_equals(f64::NAN, 1.0, 10.0));
        assert_eq!(guava_fuzzy_compare(1.0, 2.0, 0.5), -1);
        assert_eq!(guava_fuzzy_compare(2.0, 1.0, 0.5), 1);
        assert_eq!(guava_fuzzy_compare(f64::INFINITY, f64::INFINITY, 0.0), 0);
        assert_eq!(guava_fuzzy_compare(f64::NAN, 1.0, 0.0), 1);
        assert_eq!(guava_fuzzy_compare(1.0, f64::NAN, 0.0), -1);
        assert_eq!(guava_fuzzy_compare(f64::NAN, f64::NAN, 0.0), 0);
    }

    #[test]
    fn double_to_string_like_java() {
        assert_eq!(java_double_to_string(0.0), "0.0");
        assert_eq!(java_double_to_string(-0.0), "-0.0");
        assert_eq!(java_double_to_string(30.0), "30.0");
        assert_eq!(java_double_to_string(0.1), "0.1");
        assert_eq!(java_double_to_string(0.001), "0.001");
        assert_eq!(java_double_to_string(0.0001), "1.0E-4");
        assert_eq!(java_double_to_string(1234567.0), "1234567.0");
        assert_eq!(java_double_to_string(12345678.0), "1.2345678E7");
        assert_eq!(java_double_to_string(f64::NAN), "NaN");
        assert_eq!(java_double_to_string(f64::NEG_INFINITY), "-Infinity");
    }
}
