//! The sort that `java.util.Collections.sort` and `java.util.List.sort` run on a JVM.
//!
//! This is `java.util.TimSort` of OpenJDK 21: the same comparisons, with the same arguments, in
//! the same order. A comparator that defines a total order gives the same result with any stable
//! sort. Some comparators of ELK do not: they answer "less" for both orders of two elements that
//! they cannot tell apart, and they remember their answers. With such a comparator the result
//! depends on which pairs the sort compares and on the order of the arguments, so the Java
//! result can only be reproduced with the Java algorithm.

const MIN_MERGE: i32 = 32;
const MIN_GALLOP: i32 = 7;

/// Message of the `IllegalArgumentException` that `TimSort` throws when a merge finds that the
/// comparator contradicts itself.
pub const COMPARISON_CONTRACT_MESSAGE: &str = "Comparison method violates its general contract!";

/// Sorts `a` like `Collections.sort(list, comparator)` does on a JVM.
///
/// `compare` is the Java comparator: negative, zero or positive for less, equal or greater.
///
/// # Panics
///
/// Panics with [`COMPARISON_CONTRACT_MESSAGE`] where Java throws an `IllegalArgumentException`
/// with that message. That needs 32 or more elements.
pub fn java_tim_sort<T: Clone, C: FnMut(&T, &T) -> i32>(a: &mut [T], mut compare: C) {
    let mut lo = 0_i32;
    let hi = a.len() as i32;
    let mut n_remaining = hi - lo;
    if n_remaining < 2 {
        return;
    }

    // A short array is sorted without merges.
    if n_remaining < MIN_MERGE {
        let init_run_len = count_run_and_make_ascending(a, lo, hi, &mut compare);
        binary_sort(a, lo, hi, lo + init_run_len, &mut compare);
        return;
    }

    let mut sorter = TimSort {
        a,
        compare,
        min_gallop: MIN_GALLOP,
        run_base: Vec::new(),
        run_len: Vec::new(),
    };
    let min_run = min_run_length(n_remaining);
    loop {
        let mut run_len = count_run_and_make_ascending(sorter.a, lo, hi, &mut sorter.compare);
        if run_len < min_run {
            let force = if n_remaining <= min_run {
                n_remaining
            } else {
                min_run
            };
            binary_sort(sorter.a, lo, lo + force, lo + run_len, &mut sorter.compare);
            run_len = force;
        }

        sorter.run_base.push(lo);
        sorter.run_len.push(run_len);
        sorter.merge_collapse();

        lo += run_len;
        n_remaining -= run_len;
        if n_remaining == 0 {
            break;
        }
    }
    sorter.merge_force_collapse();
}

fn binary_sort<T: Clone, C: FnMut(&T, &T) -> i32>(
    a: &mut [T],
    lo: i32,
    hi: i32,
    mut start: i32,
    compare: &mut C,
) {
    if start == lo {
        start += 1;
    }
    while start < hi {
        let pivot = a[start as usize].clone();
        let mut left = lo;
        let mut right = start;
        while left < right {
            let mid = (left + right) >> 1;
            if compare(&pivot, &a[mid as usize]) < 0 {
                right = mid;
            } else {
                left = mid + 1;
            }
        }
        copy_within(a, left, left + 1, start - left);
        a[left as usize] = pivot;
        start += 1;
    }
}

fn count_run_and_make_ascending<T: Clone, C: FnMut(&T, &T) -> i32>(
    a: &mut [T],
    lo: i32,
    hi: i32,
    compare: &mut C,
) -> i32 {
    let mut run_hi = lo + 1;
    if run_hi == hi {
        return 1;
    }

    let descending = compare(&a[run_hi as usize], &a[lo as usize]) < 0;
    run_hi += 1;
    if descending {
        while run_hi < hi && compare(&a[run_hi as usize], &a[(run_hi - 1) as usize]) < 0 {
            run_hi += 1;
        }
        a[lo as usize..run_hi as usize].reverse();
    } else {
        while run_hi < hi && compare(&a[run_hi as usize], &a[(run_hi - 1) as usize]) >= 0 {
            run_hi += 1;
        }
    }
    run_hi - lo
}

fn min_run_length(mut n: i32) -> i32 {
    let mut r = 0;
    while n >= MIN_MERGE {
        r |= n & 1;
        n >>= 1;
    }
    n + r
}

/// `System.arraycopy(a, src, a, dest, len)`: the ranges may overlap.
fn copy_within<T: Clone>(a: &mut [T], src: i32, dest: i32, len: i32) {
    if dest <= src {
        for offset in 0..len {
            a[(dest + offset) as usize] = a[(src + offset) as usize].clone();
        }
    } else {
        for offset in (0..len).rev() {
            a[(dest + offset) as usize] = a[(src + offset) as usize].clone();
        }
    }
}

/// `System.arraycopy(src, src_pos, a, dest, len)` from another array.
fn copy_from<T: Clone>(a: &mut [T], dest: i32, src: &[T], src_pos: i32, len: i32) {
    a[dest as usize..(dest + len) as usize]
        .clone_from_slice(&src[src_pos as usize..(src_pos + len) as usize]);
}

/// `ofs = (ofs << 1) + 1`, and `max_ofs` if that overflows.
fn next_gallop_offset(ofs: i32, max_ofs: i32) -> i32 {
    let next = ofs.wrapping_shl(1).wrapping_add(1);
    if next <= 0 {
        max_ofs
    } else {
        next
    }
}

fn gallop_left<T, C: FnMut(&T, &T) -> i32>(
    key: &T,
    a: &[T],
    base: i32,
    len: i32,
    hint: i32,
    compare: &mut C,
) -> i32 {
    let mut last_ofs = 0_i32;
    let mut ofs = 1_i32;
    if compare(key, &a[(base + hint) as usize]) > 0 {
        let max_ofs = len - hint;
        while ofs < max_ofs && compare(key, &a[(base + hint + ofs) as usize]) > 0 {
            last_ofs = ofs;
            ofs = next_gallop_offset(ofs, max_ofs);
        }
        if ofs > max_ofs {
            ofs = max_ofs;
        }
        last_ofs += hint;
        ofs += hint;
    } else {
        let max_ofs = hint + 1;
        while ofs < max_ofs && compare(key, &a[(base + hint - ofs) as usize]) <= 0 {
            last_ofs = ofs;
            ofs = next_gallop_offset(ofs, max_ofs);
        }
        if ofs > max_ofs {
            ofs = max_ofs;
        }
        let previous = last_ofs;
        last_ofs = hint - ofs;
        ofs = hint - previous;
    }

    last_ofs += 1;
    while last_ofs < ofs {
        let m = last_ofs + ((ofs - last_ofs) >> 1);
        if compare(key, &a[(base + m) as usize]) > 0 {
            last_ofs = m + 1;
        } else {
            ofs = m;
        }
    }
    ofs
}

fn gallop_right<T, C: FnMut(&T, &T) -> i32>(
    key: &T,
    a: &[T],
    base: i32,
    len: i32,
    hint: i32,
    compare: &mut C,
) -> i32 {
    let mut ofs = 1_i32;
    let mut last_ofs = 0_i32;
    if compare(key, &a[(base + hint) as usize]) < 0 {
        let max_ofs = hint + 1;
        while ofs < max_ofs && compare(key, &a[(base + hint - ofs) as usize]) < 0 {
            last_ofs = ofs;
            ofs = next_gallop_offset(ofs, max_ofs);
        }
        if ofs > max_ofs {
            ofs = max_ofs;
        }
        let previous = last_ofs;
        last_ofs = hint - ofs;
        ofs = hint - previous;
    } else {
        let max_ofs = len - hint;
        while ofs < max_ofs && compare(key, &a[(base + hint + ofs) as usize]) >= 0 {
            last_ofs = ofs;
            ofs = next_gallop_offset(ofs, max_ofs);
        }
        if ofs > max_ofs {
            ofs = max_ofs;
        }
        last_ofs += hint;
        ofs += hint;
    }

    last_ofs += 1;
    while last_ofs < ofs {
        let m = last_ofs + ((ofs - last_ofs) >> 1);
        if compare(key, &a[(base + m) as usize]) < 0 {
            ofs = m;
        } else {
            last_ofs = m + 1;
        }
    }
    ofs
}

struct TimSort<'a, T, C> {
    a: &'a mut [T],
    compare: C,
    min_gallop: i32,
    /// The pending runs: run `i` starts at `run_base[i]` and has `run_len[i]` elements.
    run_base: Vec<i32>,
    run_len: Vec<i32>,
}

impl<T: Clone, C: FnMut(&T, &T) -> i32> TimSort<'_, T, C> {
    fn merge_collapse(&mut self) {
        while self.run_len.len() > 1 {
            let mut n = self.run_len.len() - 2;
            if (n > 0 && self.run_len[n - 1] <= self.run_len[n] + self.run_len[n + 1])
                || (n > 1 && self.run_len[n - 2] <= self.run_len[n] + self.run_len[n - 1])
            {
                if self.run_len[n - 1] < self.run_len[n + 1] {
                    n -= 1;
                }
            } else if self.run_len[n] > self.run_len[n + 1] {
                break;
            }
            self.merge_at(n);
        }
    }

    fn merge_force_collapse(&mut self) {
        while self.run_len.len() > 1 {
            let mut n = self.run_len.len() - 2;
            if n > 0 && self.run_len[n - 1] < self.run_len[n + 1] {
                n -= 1;
            }
            self.merge_at(n);
        }
    }

    fn merge_at(&mut self, i: usize) {
        let mut base1 = self.run_base[i];
        let mut len1 = self.run_len[i];
        let base2 = self.run_base[i + 1];
        let mut len2 = self.run_len[i + 1];

        self.run_len[i] = len1 + len2;
        if i + 3 == self.run_len.len() {
            self.run_base[i + 1] = self.run_base[i + 2];
            self.run_len[i + 1] = self.run_len[i + 2];
        }
        self.run_base.pop();
        self.run_len.pop();

        let k = gallop_right(
            &self.a[base2 as usize],
            self.a,
            base1,
            len1,
            0,
            &mut self.compare,
        );
        base1 += k;
        len1 -= k;
        if len1 == 0 {
            return;
        }

        len2 = gallop_left(
            &self.a[(base1 + len1 - 1) as usize],
            self.a,
            base2,
            len2,
            len2 - 1,
            &mut self.compare,
        );
        if len2 == 0 {
            return;
        }

        if len1 <= len2 {
            self.merge_lo(base1, len1, base2, len2);
        } else {
            self.merge_hi(base1, len1, base2, len2);
        }
    }

    fn merge_lo(&mut self, base1: i32, mut len1: i32, base2: i32, mut len2: i32) {
        // `tmp` holds the first run; `cursor1` is an index into it.
        let tmp: Vec<T> = self.a[base1 as usize..(base1 + len1) as usize].to_vec();
        let mut cursor1 = 0_i32;
        let mut cursor2 = base2;
        let mut dest = base1;

        self.a[dest as usize] = self.a[cursor2 as usize].clone();
        dest += 1;
        cursor2 += 1;
        len2 -= 1;
        if len2 == 0 {
            copy_from(self.a, dest, &tmp, cursor1, len1);
            return;
        }
        if len1 == 1 {
            copy_within(self.a, cursor2, dest, len2);
            self.a[(dest + len2) as usize] = tmp[cursor1 as usize].clone();
            return;
        }

        let mut min_gallop = self.min_gallop;
        'outer: loop {
            let mut count1 = 0_i32;
            let mut count2 = 0_i32;

            loop {
                if (self.compare)(&self.a[cursor2 as usize], &tmp[cursor1 as usize]) < 0 {
                    self.a[dest as usize] = self.a[cursor2 as usize].clone();
                    dest += 1;
                    cursor2 += 1;
                    count2 += 1;
                    count1 = 0;
                    len2 -= 1;
                    if len2 == 0 {
                        break 'outer;
                    }
                } else {
                    self.a[dest as usize] = tmp[cursor1 as usize].clone();
                    dest += 1;
                    cursor1 += 1;
                    count1 += 1;
                    count2 = 0;
                    len1 -= 1;
                    if len1 == 1 {
                        break 'outer;
                    }
                }
                if (count1 | count2) >= min_gallop {
                    break;
                }
            }

            loop {
                count1 = gallop_right(
                    &self.a[cursor2 as usize],
                    &tmp,
                    cursor1,
                    len1,
                    0,
                    &mut self.compare,
                );
                if count1 != 0 {
                    copy_from(self.a, dest, &tmp, cursor1, count1);
                    dest += count1;
                    cursor1 += count1;
                    len1 -= count1;
                    if len1 <= 1 {
                        break 'outer;
                    }
                }
                self.a[dest as usize] = self.a[cursor2 as usize].clone();
                dest += 1;
                cursor2 += 1;
                len2 -= 1;
                if len2 == 0 {
                    break 'outer;
                }

                count2 = gallop_left(
                    &tmp[cursor1 as usize],
                    self.a,
                    cursor2,
                    len2,
                    0,
                    &mut self.compare,
                );
                if count2 != 0 {
                    copy_within(self.a, cursor2, dest, count2);
                    dest += count2;
                    cursor2 += count2;
                    len2 -= count2;
                    if len2 == 0 {
                        break 'outer;
                    }
                }
                self.a[dest as usize] = tmp[cursor1 as usize].clone();
                dest += 1;
                cursor1 += 1;
                len1 -= 1;
                if len1 == 1 {
                    break 'outer;
                }
                min_gallop -= 1;
                if count1 < MIN_GALLOP && count2 < MIN_GALLOP {
                    break;
                }
            }
            if min_gallop < 0 {
                min_gallop = 0;
            }
            min_gallop += 2;
        }
        self.min_gallop = min_gallop.max(1);

        if len1 == 1 {
            copy_within(self.a, cursor2, dest, len2);
            self.a[(dest + len2) as usize] = tmp[cursor1 as usize].clone();
        } else if len1 == 0 {
            panic!("{}", COMPARISON_CONTRACT_MESSAGE);
        } else {
            copy_from(self.a, dest, &tmp, cursor1, len1);
        }
    }

    fn merge_hi(&mut self, base1: i32, mut len1: i32, base2: i32, mut len2: i32) {
        // `tmp` holds the second run; `cursor2` is an index into it.
        let tmp: Vec<T> = self.a[base2 as usize..(base2 + len2) as usize].to_vec();
        let mut cursor1 = base1 + len1 - 1;
        let mut cursor2 = len2 - 1;
        let mut dest = base2 + len2 - 1;

        self.a[dest as usize] = self.a[cursor1 as usize].clone();
        dest -= 1;
        cursor1 -= 1;
        len1 -= 1;
        if len1 == 0 {
            copy_from(self.a, dest - (len2 - 1), &tmp, 0, len2);
            return;
        }
        if len2 == 1 {
            dest -= len1;
            cursor1 -= len1;
            copy_within(self.a, cursor1 + 1, dest + 1, len1);
            self.a[dest as usize] = tmp[cursor2 as usize].clone();
            return;
        }

        let mut min_gallop = self.min_gallop;
        'outer: loop {
            let mut count1 = 0_i32;
            let mut count2 = 0_i32;

            loop {
                if (self.compare)(&tmp[cursor2 as usize], &self.a[cursor1 as usize]) < 0 {
                    self.a[dest as usize] = self.a[cursor1 as usize].clone();
                    dest -= 1;
                    cursor1 -= 1;
                    count1 += 1;
                    count2 = 0;
                    len1 -= 1;
                    if len1 == 0 {
                        break 'outer;
                    }
                } else {
                    self.a[dest as usize] = tmp[cursor2 as usize].clone();
                    dest -= 1;
                    cursor2 -= 1;
                    count2 += 1;
                    count1 = 0;
                    len2 -= 1;
                    if len2 == 1 {
                        break 'outer;
                    }
                }
                if (count1 | count2) >= min_gallop {
                    break;
                }
            }

            loop {
                count1 = len1
                    - gallop_right(
                        &tmp[cursor2 as usize],
                        self.a,
                        base1,
                        len1,
                        len1 - 1,
                        &mut self.compare,
                    );
                if count1 != 0 {
                    dest -= count1;
                    cursor1 -= count1;
                    len1 -= count1;
                    copy_within(self.a, cursor1 + 1, dest + 1, count1);
                    if len1 == 0 {
                        break 'outer;
                    }
                }
                self.a[dest as usize] = tmp[cursor2 as usize].clone();
                dest -= 1;
                cursor2 -= 1;
                len2 -= 1;
                if len2 == 1 {
                    break 'outer;
                }

                count2 = len2
                    - gallop_left(
                        &self.a[cursor1 as usize],
                        &tmp,
                        0,
                        len2,
                        len2 - 1,
                        &mut self.compare,
                    );
                if count2 != 0 {
                    dest -= count2;
                    cursor2 -= count2;
                    len2 -= count2;
                    copy_from(self.a, dest + 1, &tmp, cursor2 + 1, count2);
                    if len2 <= 1 {
                        break 'outer;
                    }
                }
                self.a[dest as usize] = self.a[cursor1 as usize].clone();
                dest -= 1;
                cursor1 -= 1;
                len1 -= 1;
                if len1 == 0 {
                    break 'outer;
                }
                min_gallop -= 1;
                if count1 < MIN_GALLOP && count2 < MIN_GALLOP {
                    break;
                }
            }
            if min_gallop < 0 {
                min_gallop = 0;
            }
            min_gallop += 2;
        }
        self.min_gallop = min_gallop.max(1);

        if len2 == 1 {
            dest -= len1;
            cursor1 -= len1;
            copy_within(self.a, cursor1 + 1, dest + 1, len1);
            self.a[dest as usize] = tmp[cursor2 as usize].clone();
        } else if len2 == 0 {
            panic!("{}", COMPARISON_CONTRACT_MESSAGE);
        } else {
            copy_from(self.a, dest - (len2 - 1), &tmp, 0, len2);
        }
    }
}
