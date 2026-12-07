//! Java `Math.sin` and `Math.cos` as the HotSpot JVM of OpenJDK 21 computes them on AArch64.
//!
//! The JVM does not call `StrictMath` for these two methods: the interpreter and the compilers
//! call a stub (`macroAssembler_aarch64_trig.cpp`) that follows fdlibm but evaluates the
//! polynomials and parts of the argument reduction with fused multiply-adds, and passes the
//! high word of the original argument instead of the reduced one to `__kernel_cos`. Its results
//! differ in the last bit from fdlibm, from `StrictMath` and from the system `libm` for many
//! arguments. ELK sometimes compares sums of such values, for example the radial layout picks
//! the first of several rotations with the same edge length, so the last bit can decide the
//! layout. These functions give the same bits as that stub for every argument.

const HALF: f64 = 0.5;
const INVPIO2: f64 = f64::from_bits(0x3FE4_5F30_6DC9_C883);
const PIO2_1: f64 = f64::from_bits(0x3FF9_21FB_5440_0000);
const PIO2_1T: f64 = f64::from_bits(0x3DD0_B461_1A62_6331);
const PIO2_2: f64 = f64::from_bits(0x3DD0_B461_1A60_0000);
const PIO2_2T: f64 = f64::from_bits(0x3BA3_198A_2E03_7073);
const PIO2_3: f64 = f64::from_bits(0x3BA3_198A_2E00_0000);
const PIO2_3T: f64 = f64::from_bits(0x397B_839A_2520_49C1);

const NPIO2_HW: [u32; 32] = [
    0x3FF921FB, 0x400921FB, 0x4012D97C, 0x401921FB, 0x401F6A7A, 0x4022D97C, 0x4025FDBB, 0x402921FB,
    0x402C463A, 0x402F6A7A, 0x4031475C, 0x4032D97C, 0x40346B9C, 0x4035FDBB, 0x40378FDB, 0x403921FB,
    0x403AB41B, 0x403C463A, 0x403DD85A, 0x403F6A7A, 0x40407E4C, 0x4041475C, 0x4042106C, 0x4042D97C,
    0x4043A28C, 0x40446B9C, 0x404534AC, 0x4045FDBB, 0x4046C6CB, 0x40478FDB, 0x404858EB, 0x404921FB,
];

const S1: f64 = f64::from_bits(0xBFC5_5555_5555_5549);
const S2: f64 = f64::from_bits(0x3F81_1111_1110_F8A6);
const S3: f64 = f64::from_bits(0xBF2A_01A0_19C1_61D5);
const S4: f64 = f64::from_bits(0x3EC7_1DE3_57B1_FE7D);
const S5: f64 = f64::from_bits(0xBE5A_E5E6_8A2B_9CEB);
const S6: f64 = f64::from_bits(0x3DE5_D93A_5ACF_D57C);

const C1: f64 = f64::from_bits(0x3FA5_5555_5555_554C);
const C2: f64 = f64::from_bits(0xBF56_C16C_16C1_5177);
const C3: f64 = f64::from_bits(0x3EFA_01A0_19CB_1590);
const C4: f64 = f64::from_bits(0xBE92_7E4F_809C_52AD);
const C5: f64 = f64::from_bits(0x3E21_EE9E_BDB4_B1C4);
const C6: f64 = f64::from_bits(0xBDA8_FAE9_BE88_38D4);

const TWO_OVER_PI: [i32; 66] = [
    0xA2F983, 0x6E4E44, 0x1529FC, 0x2757D1, 0xF534DD, 0xC0DB62, 0x95993C, 0x439041, 0xFE5163,
    0xABDEBB, 0xC561B7, 0x246E3A, 0x424DD2, 0xE00649, 0x2EEA09, 0xD1921C, 0xFE1DEB, 0x1CB129,
    0xA73EE8, 0x8235F5, 0x2EBB44, 0x84E99C, 0x7026B4, 0x5F7E41, 0x3991D6, 0x398353, 0x39F49C,
    0x845F8B, 0xBDF928, 0x3B1FF8, 0x97FFDE, 0x05980F, 0xEF2F11, 0x8B5A0A, 0x6D1F6D, 0x367ECF,
    0x27CB09, 0xB74F46, 0x3F669E, 0x5FEA2D, 0x7527BA, 0xC7EBE5, 0xF17B3D, 0x0739F7, 0x8A5292,
    0xEA6BFB, 0x5FB11F, 0x8D5D08, 0x560330, 0x46FC7B, 0x6BABF0, 0xCFBC20, 0x9AF436, 0x1DA9E3,
    0x91615E, 0xE61B08, 0x659985, 0x5F14A0, 0x68408D, 0xFFD880, 0x4D7327, 0x310606, 0x1556CA,
    0x73A8C9, 0x60E27B, 0xC08C6B,
];

const PIO2: [f64; 8] = [
    f64::from_bits(0x3FF9_21FB_4000_0000),
    f64::from_bits(0x3E74_442D_0000_0000),
    f64::from_bits(0x3CF8_4698_8000_0000),
    f64::from_bits(0x3B78_CC51_6000_0000),
    f64::from_bits(0x39F0_1B83_8000_0000),
    f64::from_bits(0x387A_2520_4000_0000),
    f64::from_bits(0x36E3_8222_8000_0000),
    f64::from_bits(0x3569_F31D_0000_0000),
];

const TWO24: f64 = 16_777_216.0;
const TWON24: f64 = f64::from_bits(0x3E70_0000_0000_0000);

/// Java `Math.sin(x)` (HotSpot on AArch64).
pub fn java_sin(x: f64) -> f64 {
    sin_cos(x, false)
}

/// Java `Math.cos(x)` (HotSpot on AArch64).
pub fn java_cos(x: f64) -> f64 {
    sin_cos(x, true)
}

/// `(Math.sin(x), Math.cos(x))` (HotSpot on AArch64): the same bits as `java_sin` and
/// `java_cos`, with one argument reduction for both.
pub fn java_sin_cos(x: f64) -> (f64, f64) {
    let abs_bits = x.to_bits() & 0x7FFF_FFFF_FFFF_FFFF;
    let ix = (abs_bits >> 32) as u32;
    if ix < 0x3E40_0000 {
        return (x, 1.0);
    }
    if ix <= 0x3FE9_21FB {
        return (kernel_sin(x, 0.0, false), kernel_cos(x, 0.0, ix));
    }
    if abs_bits >= 0x7FF0_0000_0000_0000 {
        return (f64::NAN, f64::NAN);
    }
    let (n, y0, y1) = rem_pio2(x, ix);
    let s = kernel_sin(y0, y1, true);
    let c = kernel_cos(y0, y1, ix);
    let (sin, cos) = if n & 1 == 0 { (s, c) } else { (c, s) };
    let sin = if n & 2 != 0 { -sin } else { sin };
    let cos = if (n ^ (n >> 1)) & 1 != 0 { -cos } else { cos };
    (sin, cos)
}

fn sin_cos(x: f64, is_cos: bool) -> f64 {
    let abs_bits = x.to_bits() & 0x7FFF_FFFF_FFFF_FFFF;
    let ix = (abs_bits >> 32) as u32;
    if ix < 0x3E40_0000 {
        return if is_cos { 1.0 } else { x };
    }
    if ix <= 0x3FE9_21FB {
        return if is_cos {
            kernel_cos(x, 0.0, ix)
        } else {
            kernel_sin(x, 0.0, false)
        };
    }
    if abs_bits >= 0x7FF0_0000_0000_0000 {
        return f64::NAN;
    }
    let (n, y0, y1) = rem_pio2(x, ix);
    let use_sin = if is_cos { n & 1 != 0 } else { n & 1 == 0 };
    let negate = if is_cos {
        (n ^ (n >> 1)) & 1 != 0
    } else {
        n & 2 != 0
    };
    let result = if use_sin {
        kernel_sin(y0, y1, true)
    } else {
        kernel_cos(y0, y1, ix)
    };
    if negate {
        -result
    } else {
        result
    }
}

fn kernel_sin(x: f64, y: f64, iy_is_one: bool) -> f64 {
    let z = x * x;
    let v = z * x;
    let mut r = z.mul_add(S6, S5);
    r = z.mul_add(r, S4);
    r = z.mul_add(r, S3);
    r = z.mul_add(r, S2);
    if !iy_is_one {
        v.mul_add(z.mul_add(r, S1), x)
    } else {
        let mut t = HALF * y;
        t = (-v).mul_add(r, t);
        t = (-z).mul_add(t, y);
        t = v.mul_add(S1, t);
        x + t
    }
}

/// `ix` is the high word of the absolute value of the argument of `sin`/`cos`, not of `x`.
fn kernel_cos(x: f64, y: f64, ix: u32) -> f64 {
    let z = x * x;
    let mut r = z.mul_add(C6, C5);
    r = z.mul_add(r, C4);
    let xy = x * y;
    r = z.mul_add(r, C3);
    r = z.mul_add(r, C2);
    let z2 = z * z;
    r = z.mul_add(r, C1);
    if ix <= 0x3FD3_3333 {
        let t = (-z2).mul_add(r, xy);
        let t = HALF.mul_add(z, t);
        1.0 - t
    } else {
        let qx = if ix > 0x3FE9_0000 {
            0.28125
        } else {
            f64::from_bits(u64::from(ix - 0x0020_0000) << 32)
        };
        let t = z2.mul_add(r, -xy);
        let h = HALF.mul_add(z, -qx);
        let a = 1.0 - qx;
        a - (h - t)
    }
}

fn exponent(value: f64) -> i64 {
    ((value.to_bits() >> 52) & 0x7FF) as i64
}

fn rem_pio2(x: f64, ix: u32) -> (i32, f64, f64) {
    let negative = (x.to_bits() as i64) < 0;
    if ix < 0x4002_D97C {
        if !negative {
            let mut z = x - PIO2_1;
            if ix != 0x3FF9_21FB {
                let y0 = z - PIO2_1T;
                (1, y0, (z - y0) - PIO2_1T)
            } else {
                z -= PIO2_2;
                let y0 = z - PIO2_2T;
                (1, y0, (z - y0) - PIO2_2T)
            }
        } else {
            let mut z = x + PIO2_1;
            if ix != 0x3FF9_21FB {
                let y0 = z + PIO2_1T;
                (-1, y0, (z - y0) + PIO2_1T)
            } else {
                z += PIO2_2;
                let y0 = z + PIO2_2T;
                (-1, y0, (z - y0) + PIO2_2T)
            }
        }
    } else if ix <= 0x4139_21FB {
        let t = x.abs();
        let v2 = t.mul_add(INVPIO2, HALF);
        let n = v2 as i32;
        let f_n = v2.trunc();
        let mut r = (-f_n).mul_add(PIO2_1, t);
        let mut w = f_n * PIO2_1T;
        let mut y0 = r - w;
        if n > 32 || ix == NPIO2_HW[(n - 1) as usize] {
            let j = i64::from(ix >> 20);
            let i = j - exponent(y0);
            if i > 16 {
                let t = r;
                let w1 = f_n * PIO2_2;
                r = t - w1;
                w = f_n.mul_add(PIO2_2T, w1 - (t - r));
                y0 = r - w;
                let i = j - exponent(y0);
                if i > 49 {
                    let t = r;
                    let w1 = f_n * PIO2_3;
                    r = t - w1;
                    w = f_n.mul_add(PIO2_3T, w1 - (t - r));
                    y0 = r - w;
                }
            }
        }
        let y1 = (r - y0) - w;
        if negative {
            (-n, -y0, -y1)
        } else {
            (n, y0, y1)
        }
    } else {
        let e0 = (ix >> 20) as i32 - 1046;
        let high = (ix as i32).wrapping_sub(e0 << 20) as u32;
        let z = f64::from_bits((u64::from(high) << 32) | (x.to_bits() & 0xFFFF_FFFF));
        let x0 = z.trunc();
        let z = (z - x0) * TWO24;
        let x1 = z.trunc();
        let z = z - x1;
        let x2 = z * TWO24;
        let jx: usize = if z != 0.0 {
            2
        } else if x1 != 0.0 {
            1
        } else {
            0
        };
        let (n, y0, y1) = kernel_rem_pio2([x0, x1, x2], jx, e0);
        if negative {
            (n.wrapping_neg(), -y0, -y1)
        } else {
            (n, y0, y1)
        }
    }
}

fn two_pow(exp: i32) -> f64 {
    f64::from_bits(u64::from(exp.wrapping_add(1023) as u32) << 52)
}

fn kernel_rem_pio2(x: [f64; 3], jx: usize, e0: i32) -> (i32, f64, f64) {
    let jv = ((e0 - 3) / 24).max(0);
    let mut q0 = e0 - 24 * (jv + 1);
    let jv = jv as usize;
    let mut f = [0.0_f64; 20];
    for (i, value) in f.iter_mut().enumerate().take(jx + 4 + 1) {
        let j = jv as isize - jx as isize + i as isize;
        *value = if j < 0 {
            0.0
        } else {
            f64::from(TWO_OVER_PI[j as usize])
        };
    }
    let two_pow_q0 = two_pow(q0);
    let two_pow_neg_q0 = two_pow(-q0);

    let mut q = [0.0_f64; 20];
    for i in 0..=4 {
        q[i] = match jx {
            0 => f[i] * x[0],
            1 => f[i + 1].mul_add(x[0], f[i] * x[1]),
            _ => f[i + 2].mul_add(x[0], f[i + 1].mul_add(x[1], f[i] * x[2])),
        };
    }

    let mut iq = [0_i32; 20];
    let mut jz: usize = 4;
    let (mut n, mut z, ih, carry);
    loop {
        z = q[jz];
        let mut i = 0;
        let mut j = jz;
        while j > 0 {
            let fw = (TWON24 * z).trunc();
            iq[i] = (-TWO24).mul_add(fw, z) as i32;
            z = q[j - 1] + fw;
            i += 1;
            j -= 1;
        }
        z *= two_pow_q0;
        let floor = (z * 0.125).floor();
        z = (-floor).mul_add(8.0, z);
        let mut ih_local = 2;
        let fn_ = z.trunc();
        n = z as i32;
        z -= fn_;
        if q0 < 0 {
            if z < 0.5 {
                ih_local = 0;
            }
        } else {
            let last = iq[jz - 1];
            if q0 == 0 {
                ih_local = ((last as u32) >> 23) as i32;
            } else {
                let shift = (24 - q0) as u32;
                let i = ((last as u32) >> shift) as i32;
                let rest = last.wrapping_sub(i << shift);
                iq[jz - 1] = rest;
                n = n.wrapping_add(i);
                ih_local = ((rest as u32) >> (shift - 1)) as i32;
            }
        }
        let mut carry_local = 0;
        if ih_local > 0 {
            n = n.wrapping_add(1);
            let mut tmp3 = 0;
            for value in iq.iter_mut().take(jz) {
                let j = *value;
                tmp3 = 0x100_0000 - carry_local;
                if carry_local != 0 {
                    tmp3 -= j;
                    *value = tmp3;
                } else if j != 0 {
                    carry_local = 1;
                    tmp3 -= j;
                    *value = tmp3;
                }
            }
            if q0 > 0 {
                let mask = ((0xFFFF_FFFF_u64 >> q0) as u32) >> 8;
                iq[jz - 1] = tmp3 & mask as i32;
            }
            if ih_local == 2 {
                z = 1.0 - z;
                if carry_local != 0 {
                    z -= two_pow_q0;
                }
            }
        }
        if z == 0.0 {
            let mut j = 0;
            let mut i = jz as isize - 1;
            while i >= 4 {
                j |= iq[i as usize];
                i -= 1;
            }
            if j == 0 {
                let k = if iq[3] != 0 {
                    1
                } else if iq[2] != 0 {
                    2
                } else if iq[1] != 0 {
                    3
                } else {
                    4
                };
                for i in jz + 1..=jz + k {
                    f[jx + i] = f64::from(TWO_OVER_PI[jv + i]);
                    let mut fw = x[0] * f[jx + i];
                    if jx >= 1 {
                        fw = x[1].mul_add(f[jx + i - 1], fw);
                    }
                    if jx >= 2 {
                        fw = x[2].mul_add(f[jx + i - 2], fw);
                    }
                    q[i] = fw;
                }
                jz += k;
                continue;
            }
        }
        ih = ih_local;
        carry = carry_local;
        break;
    }
    let _ = carry;

    if z == 0.0 {
        loop {
            jz -= 1;
            q0 -= 24;
            if iq[jz] != 0 {
                break;
            }
        }
    } else {
        z *= two_pow_neg_q0;
        if z >= TWO24 {
            let fw = (TWON24 * z).trunc();
            iq[jz] = (-TWO24).mul_add(fw, z) as i32;
            q0 += 24;
            jz += 1;
            iq[jz] = fw as i32;
        } else {
            iq[jz] = z as i32;
        }
    }

    let mut fw = two_pow(q0);
    for i in (0..=jz).rev() {
        q[i] = f64::from(iq[i]) * fw;
        fw *= TWON24;
    }

    let mut fq = [0.0_f64; 20];
    for i in (0..=jz).rev() {
        let mut fw = 0.0;
        for k in 0..=(jz - i).min(4) {
            fw = q[i + k].mul_add(PIO2[k], fw);
        }
        fq[jz - i] = fw;
    }

    let mut fw = 0.0;
    for i in (0..=jz).rev() {
        fw += fq[i];
    }
    let y0 = if ih == 0 { fw } else { -fw };
    let mut fw = fq[0] - fw;
    for value in fq.iter().take(jz + 1).skip(1) {
        fw += *value;
    }
    let y1 = if ih == 0 { fw } else { -fw };
    (n, y0, y1)
}

#[cfg(test)]
mod tests {
    use super::{java_cos, java_sin, java_sin_cos};

    fn check(x: u64, sin: u64, cos: u64) {
        let x = f64::from_bits(x);
        assert_eq!(java_sin(x).to_bits(), sin, "sin({x:e})");
        assert_eq!(java_cos(x).to_bits(), cos, "cos({x:e})");
        let (both_sin, both_cos) = java_sin_cos(x);
        assert_eq!(both_sin.to_bits(), sin, "sin_cos({x:e}).0");
        assert_eq!(both_cos.to_bits(), cos, "sin_cos({x:e}).1");
    }

    // Values from `Math.sin` and `Math.cos` of OpenJDK 21.0.13 on AArch64.
    #[test]
    fn same_bits_as_hotspot() {
        // pi + 2 degrees: StrictMath and libm give 0xbfeffb0278bf0567 for the cosine.
        check(
            (std::f64::consts::PI + 2.0 * (std::f64::consts::PI / 180.0)).to_bits(),
            0xbfa1_de58_c9f7_dc1d,
            0xbfef_fb02_78bf_0566,
        );
        check(
            0xbfe6_03de_47c5_eea4,
            0xbfe4_51b0_ae93_6066,
            0x3fe8_b89b_bbbf_a43d,
        );
        check(
            0x4031_51da_712b_d04a,
            0xbfef_f91f_533d_38f8,
            0x3fa4_f9cd_a4a8_8d15,
        );
        check(
            0xc115_2ea1_f339_87b6,
            0xbfbc_70c0_7d63_715c,
            0xbfef_cd4a_1575_aea4,
        );
        check(
            0xc25b_4bc9_0893_21bb,
            0xbfef_b771_a8cc_42ba,
            0x3fc0_ff8a_1374_d069,
        );
        check(
            0xff1d_54a9_8c58_a6b1,
            0xbfe5_2295_4d4e_624a,
            0x3fe8_06f8_c3cd_f745,
        );
    }

    #[test]
    fn sin_cos_has_the_bits_of_sin_and_cos() {
        // Every exponent from tiny to huge, with pseudo-random mantissas and both signs.
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        for _ in 0..200_000 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let x = f64::from_bits(state);
            let (sin, cos) = java_sin_cos(x);
            assert_eq!(sin.to_bits(), java_sin(x).to_bits(), "sin({x:e})");
            assert_eq!(cos.to_bits(), java_cos(x).to_bits(), "cos({x:e})");
        }
        for k in -2000..2000 {
            let x = f64::from(k) * (std::f64::consts::PI / 360.0);
            let (sin, cos) = java_sin_cos(x);
            assert_eq!(sin.to_bits(), java_sin(x).to_bits(), "sin({x:e})");
            assert_eq!(cos.to_bits(), java_cos(x).to_bits(), "cos({x:e})");
        }
        for x in [0.0, -0.0, 1e-10, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let (sin, cos) = java_sin_cos(x);
            assert_eq!(sin.to_bits(), java_sin(x).to_bits(), "sin({x:e})");
            assert_eq!(cos.to_bits(), java_cos(x).to_bits(), "cos({x:e})");
        }
    }

    #[test]
    fn special_arguments() {
        assert_eq!(java_sin(-0.0).to_bits(), (-0.0_f64).to_bits());
        assert_eq!(java_cos(-0.0), 1.0);
        assert_eq!(java_sin(1e-10), 1e-10);
        assert!(java_sin(f64::NAN).is_nan());
        assert!(java_cos(f64::INFINITY).is_nan());
        assert!(java_sin(f64::NEG_INFINITY).is_nan());
    }
}
