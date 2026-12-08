//! Java string and number parsing that layout option values go through.
//!
//! ELK parses option values with `String.trim`, `String.split`, `Double.parseDouble` and
//! `Integer.parseInt`. Their Rust counterparts accept different strings: Rust `trim` removes
//! Unicode white space, `str::split` keeps trailing empty strings, `f64::from_str` accepts
//! `inf` and `nan` but not `1d` or `0x1p4`, and `i32::from_str` accepts only ASCII digits.
//! These functions accept and reject the same strings as Java 21.

/// Java `String.trim()`: removes every character up to U+0020 at both ends.
pub fn java_trim(value: &str) -> &str {
    value.trim_matches(|c: char| c <= '\u{0020}')
}

/// Java `value.equalsIgnoreCase(target)` for an ASCII `target`. Besides the other ASCII case,
/// Java takes U+0130 and U+0131 for `i`, U+212A for `k` and U+017F for `s`.
pub fn java_equals_ignore_case_ascii(value: &str, target: &str) -> bool {
    debug_assert!(target.is_ascii());
    value.chars().count() == target.len()
        && value.chars().zip(target.bytes()).all(|(c, t)| {
            let t = t.to_ascii_lowercase();
            c.is_ascii() && c.to_ascii_lowercase() == char::from(t)
                || matches!(
                    (c, t),
                    ('\u{0130}' | '\u{0131}', b'i') | ('\u{212A}', b'k') | ('\u{017F}', b's')
                )
        })
}

/// Java regular expression `\s`: the six ASCII white space characters.
pub fn is_java_regex_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\u{000B}' | '\u{000C}' | '\r')
}

/// Java `String.split(regex)` for a regular expression that matches one character of a class
/// (`runs == false`, such as `,|;`) or a run of them (`runs == true`, such as `[,\s]+`).
///
/// As in Java, a match at the start gives an empty first part, trailing empty parts are
/// removed, and a string without a match gives itself as the only part.
pub fn java_split(value: &str, is_delimiter: impl Fn(char) -> bool, runs: bool) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut matched = false;
    let mut chars = value.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if !is_delimiter(c) {
            continue;
        }
        let mut end = index + c.len_utf8();
        if runs {
            while let Some(&(next_index, next)) = chars.peek() {
                if !is_delimiter(next) {
                    break;
                }
                end = next_index + next.len_utf8();
                chars.next();
            }
        }
        parts.push(&value[start..index]);
        start = end;
        matched = true;
    }
    if !matched {
        return vec![value];
    }
    parts.push(&value[start..]);
    while parts.last().is_some_and(|part| part.is_empty()) {
        parts.pop();
    }
    parts
}

/// Java `String.split(regex)` for a regular expression that matches only the literal text
/// `separator`, with the same rules as [`java_split`].
pub fn java_split_literal<'a>(value: &'a str, separator: &str) -> Vec<&'a str> {
    let mut parts: Vec<&str> = value.split(separator).collect();
    if parts.len() > 1 {
        while parts.last().is_some_and(|part| part.is_empty()) {
            parts.pop();
        }
    }
    parts
}

/// Java `LayoutOptionData.enumForString`: the ordinal of the constant whose name is exactly
/// `value` (`Enum.valueOf`) or, failing that, the ordinal that `value` gives with
/// `Integer.parseInt`, if there is such a constant. `names` are the Java names of the constants
/// in the order of their declaration.
pub fn java_enum_ordinal<'a>(
    value: &str,
    names: impl IntoIterator<Item = &'a str>,
) -> Option<usize> {
    let mut count = 0;
    for (ordinal, name) in names.into_iter().enumerate() {
        if name == value {
            return Some(ordinal);
        }
        count = ordinal + 1;
    }
    let ordinal = usize::try_from(java_parse_int(value)?).ok()?;
    (ordinal < count).then_some(ordinal)
}

/// Java `LayoutOptionData.enumSetForStringArray`: the ordinals of the constants in a value
/// such as `[a, b, c]`, split at runs of `[`, `]`, `,` and `\s`. Parts that are empty after
/// `trim` are skipped; a part that is no constant makes the whole value invalid.
pub fn java_enum_set_ordinals<'a>(
    value: &str,
    names: impl IntoIterator<Item = &'a str> + Clone,
) -> Option<Vec<usize>> {
    let mut ordinals = Vec::new();
    let is_separator = |c: char| matches!(c, '[' | ']' | ',') || is_java_regex_space(c);
    for component in java_split(value, is_separator, true) {
        if java_trim(component).is_empty() {
            continue;
        }
        ordinals.push(java_enum_ordinal(component, names.clone())?);
    }
    Some(ordinals)
}

/// Java `Integer.parseInt(value)` (and `Integer.valueOf`): an optional sign and decimal digits,
/// which may be any digits that `Character.digit(c, 10)` knows, without white space.
pub fn java_parse_int(value: &str) -> Option<i32> {
    let mut chars = value.chars().peekable();
    let first = *chars.peek()?;
    let mut negative = false;
    if first < '0' {
        match first {
            '-' => negative = true,
            '+' => {}
            _ => return None,
        }
        chars.next();
        chars.peek()?;
    }
    // Accumulate negatively, as Java does, so that `i32::MIN` parses.
    let limit: i64 = if negative {
        i64::from(i32::MIN)
    } else {
        -i64::from(i32::MAX)
    };
    let mut result: i64 = 0;
    for c in chars {
        let digit = i64::from(java_decimal_digit(c)?);
        result = result * 10 - digit;
        if result < limit {
            return None;
        }
    }
    let value = if negative { result } else { -result };
    i32::try_from(value).ok()
}

/// The first character of each run of ten decimal digits in the Basic Multilingual Plane, as
/// Java 21 `Character.digit(c, 10)` gives them. Java parses UTF-16 code units, so digits
/// outside the BMP are not digits there.
const JAVA_DIGIT_ZEROS: [u32; 37] = [
    0x0030, 0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6,
    0x0D66, 0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80,
    0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0,
    0xFF10,
];

/// Java `Character.digit(c, 10)` for a character of the BMP, `None` where Java gives -1.
fn java_decimal_digit(c: char) -> Option<u32> {
    let code = u32::from(c);
    if c.is_ascii_digit() {
        return Some(code - 0x30);
    }
    let index = JAVA_DIGIT_ZEROS.partition_point(|&zero| zero <= code);
    let zero = JAVA_DIGIT_ZEROS[index.checked_sub(1)?];
    (code - zero < 10).then_some(code - zero)
}

/// Java `Double.parseDouble(value)` (and `Double.valueOf`), a port of
/// `FloatingDecimal.readJavaFormatString` in Java 21.
///
/// It removes characters up to U+0020 at both ends, then accepts `NaN`, `Infinity`, decimal
/// numbers with an optional exponent, and hexadecimal numbers with a binary exponent, each with
/// an optional sign and an optional `f`, `F`, `d` or `D` at the end. It rejects `inf`, `nan` and
/// any other text that Java rejects.
pub fn java_parse_double(value: &str) -> Option<f64> {
    let text = java_trim(value).as_bytes();
    let len = text.len();
    if len == 0 {
        return None;
    }
    let mut i = 0;
    let mut negative = false;
    let mut sign_seen = false;
    match text[0] {
        b'-' => {
            negative = true;
            i = 1;
            sign_seen = true;
        }
        b'+' => {
            i = 1;
            sign_seen = true;
        }
        _ => {}
    }
    let first = *text.get(i)?;
    if first == b'N' {
        return (&text[i..] == b"NaN").then_some(f64::NAN);
    }
    if first == b'I' {
        return (&text[i..] == b"Infinity").then_some(if negative {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        });
    }
    if first == b'0' && matches!(text.get(i + 1), Some(b'x' | b'X')) {
        return parse_hex(text);
    }

    // Digits without the leading and trailing zeros, and where the decimal point was.
    let mut digits = String::new();
    let mut dec_seen = false;
    let mut dec_pt: i64 = 0;
    let mut n_lead_zero: i64 = 0;
    let mut n_trail_zero: i64 = 0;
    while i < len {
        match text[i] {
            b'0' => n_lead_zero += 1,
            b'.' => {
                if dec_seen {
                    return None;
                }
                dec_pt = i as i64 - i64::from(sign_seen);
                dec_seen = true;
            }
            _ => break,
        }
        i += 1;
    }
    while i < len {
        match text[i] {
            c @ b'1'..=b'9' => {
                digits.push(char::from(c));
                n_trail_zero = 0;
            }
            b'0' => {
                digits.push('0');
                n_trail_zero += 1;
            }
            b'.' => {
                if dec_seen {
                    return None;
                }
                dec_pt = i as i64 - i64::from(sign_seen);
                dec_seen = true;
            }
            _ => break,
        }
        i += 1;
    }
    digits.truncate(digits.len() - n_trail_zero as usize);
    let n_digits = digits.len() as i64;
    let is_zero = n_digits == 0;
    if is_zero && n_lead_zero == 0 {
        return None;
    }
    let mut dec_exp = if dec_seen {
        dec_pt - n_lead_zero
    } else {
        n_digits + n_trail_zero
    };

    if i < len && matches!(text[i], b'e' | b'E') {
        i += 1;
        let mut exp_sign: i64 = 1;
        match text.get(i)? {
            b'-' => {
                exp_sign = -1;
                i += 1;
            }
            b'+' => i += 1,
            _ => {}
        }
        let exp_at = i;
        let really_big = i64::from(i32::MAX / 10);
        let mut exp_val: i64 = 0;
        let mut exp_overflow = false;
        while i < len {
            if exp_val >= really_big {
                exp_overflow = true;
            }
            let c = text[i];
            if !c.is_ascii_digit() {
                break;
            }
            // Java computes this in `int` and may wrap after it has noted the overflow.
            exp_val = i64::from(
                (exp_val as i32)
                    .wrapping_mul(10)
                    .wrapping_add(i32::from(c - b'0')),
            );
            i += 1;
        }
        // `BIG_DECIMAL_EXPONENT` is 324.
        let exp_limit = 324 + n_digits + n_trail_zero;
        if exp_overflow || exp_val > exp_limit {
            if !exp_overflow && exp_sign == 1 && dec_exp < 0 && exp_val + dec_exp < exp_limit {
                dec_exp += exp_val;
            } else {
                dec_exp = exp_sign * exp_limit;
            }
        } else {
            dec_exp += exp_sign * exp_val;
        }
        if i == exp_at {
            return None;
        }
    }
    if i < len && (i != len - 1 || !matches!(text[i], b'f' | b'F' | b'd' | b'D')) {
        return None;
    }
    if is_zero {
        return Some(if negative { -0.0 } else { 0.0 });
    }
    // The value is 0.<digits> * 10^dec_exp. Java rounds it to the closest double, ties to even,
    // as the Rust parser does.
    let magnitude: f64 = format!("0.{digits}e{dec_exp}").parse().ok()?;
    Some(if negative { -magnitude } else { magnitude })
}

/// The hexadecimal form, `[+-]0[xX](h+.?|h*.h+)[pP][+-]?d+[fFdD]?`, which must be the whole
/// (trimmed) text.
fn parse_hex(text: &[u8]) -> Option<f64> {
    let mut i = 0;
    let mut negative = false;
    if matches!(text[0], b'+' | b'-') {
        negative = text[0] == b'-';
        i = 1;
    }
    i += 2; // "0x"
    let int_start = i;
    while i < text.len() && text[i].is_ascii_hexdigit() {
        i += 1;
    }
    let int_digits = &text[int_start..i];
    let mut frac_digits: &[u8] = &[];
    if text.get(i) == Some(&b'.') {
        i += 1;
        let frac_start = i;
        while i < text.len() && text[i].is_ascii_hexdigit() {
            i += 1;
        }
        frac_digits = &text[frac_start..i];
    }
    if int_digits.is_empty() && frac_digits.is_empty() {
        return None;
    }
    if !matches!(text.get(i), Some(b'p' | b'P')) {
        return None;
    }
    i += 1;
    let mut exponent_negative = false;
    if matches!(text.get(i), Some(b'+' | b'-')) {
        exponent_negative = text[i] == b'-';
        i += 1;
    }
    let exponent_start = i;
    while i < text.len() && text[i].is_ascii_digit() {
        i += 1;
    }
    let exponent_digits = &text[exponent_start..i];
    if exponent_digits.is_empty() {
        return None;
    }
    if i < text.len() && (i != text.len() - 1 || !matches!(text[i], b'f' | b'F' | b'd' | b'D')) {
        return None;
    }
    let signed = |magnitude: f64| if negative { -magnitude } else { magnitude };

    let digits: Vec<u8> = int_digits.iter().chain(frac_digits).copied().collect();
    let Some(first_nonzero) = digits.iter().position(|&d| d != b'0') else {
        return Some(signed(0.0));
    };
    // Java parses the exponent with `Integer.parseInt` and gives infinity or zero when it
    // does not fit.
    let Some(raw_exponent) = std::str::from_utf8(exponent_digits)
        .ok()
        .and_then(|digits| digits.parse::<i32>().ok())
    else {
        return Some(signed(if exponent_negative {
            0.0
        } else {
            f64::INFINITY
        }));
    };
    let raw_exponent = if exponent_negative {
        -i64::from(raw_exponent)
    } else {
        i64::from(raw_exponent)
    };

    // The value is the integer of all digits times 2^(exponent - 4 * fraction digits). Keep at
    // most 30 digits (120 bits) and remember whether any dropped digit was not zero.
    let significant = &digits[first_nonzero..];
    let kept = significant.len().min(30);
    let mut mantissa: u128 = 0;
    for &digit in &significant[..kept] {
        mantissa = (mantissa << 4) | u128::from(hex_value(digit));
    }
    let sticky = significant[kept..].iter().any(|&d| d != b'0');
    let exponent =
        raw_exponent - 4 * frac_digits.len() as i64 + 4 * (significant.len() - kept) as i64;
    Some(signed(round_binary(mantissa, exponent, sticky)))
}

fn hex_value(digit: u8) -> u8 {
    match digit {
        b'0'..=b'9' => digit - b'0',
        b'a'..=b'f' => digit - b'a' + 10,
        _ => digit - b'A' + 10,
    }
}

/// Rounds `mantissa * 2^exponent`, plus a positive amount below the last mantissa bit when
/// `sticky`, to the closest double, ties to even, as Java's `parseHexString` does.
fn round_binary(mantissa: u128, exponent: i64, sticky: bool) -> f64 {
    let bits = i64::from(128 - mantissa.leading_zeros());
    // The exponent of the last bit that the double keeps.
    let mut last = (exponent + bits - 53).max(-1074);
    if last > 971 {
        return f64::INFINITY;
    }
    let shift = last - exponent;
    let mut kept: u128 = if shift <= 0 {
        mantissa << (-shift)
    } else if shift > 128 {
        // The value is below half of the last bit.
        0
    } else {
        let (kept, rest) = if shift == 128 {
            (0, mantissa)
        } else {
            (mantissa >> shift, mantissa & ((1_u128 << shift) - 1))
        };
        let half = 1_u128 << (shift - 1);
        let round_up = rest > half || (rest == half && (sticky || kept & 1 == 1));
        kept + u128::from(round_up)
    };
    if kept == 1_u128 << 53 {
        kept >>= 1;
        last += 1;
        if last > 971 {
            return f64::INFINITY;
        }
    }
    // A kept value of 53 bits is normal; with fewer bits it is subnormal and `last` is -1074.
    // Both give the same formula for the bits.
    f64::from_bits((((last + 1074) as u64) << 52) + kept as u64)
}
