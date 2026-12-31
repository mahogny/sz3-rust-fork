//! Error-bound conversion and quality metrics.

use crate::config::{Config, eb, fmt_g_prec};
use crate::error::{Error, Result};
use crate::types::{SzData, SzFloat};

/// max - min, computed in `T` as SZ3 does: a NaN never displaces an extreme, and a NaN first
/// value poisons both.
///
/// # Panics
/// If `data` is empty.
pub fn data_range<T: SzFloat>(data: &[T]) -> T {
    // Eight independent lanes so the comparisons vectorize; max and min do not depend on the order.
    const L: usize = 8;
    let (mut max, mut min) = ([data[0]; L], [data[0]; L]);
    let (chunks, rest) = data[1..].as_chunks::<L>();
    for c in chunks {
        for k in 0..L {
            max[k] = if max[k] < c[k] { c[k] } else { max[k] };
            min[k] = if min[k] > c[k] { c[k] } else { min[k] };
        }
    }
    let (mut mx, mut mn) = (max[0], min[0]);
    for k in 1..L {
        mx = if mx < max[k] { max[k] } else { mx };
        mn = if mn > min[k] { min[k] } else { mn };
    }
    for &v in rest {
        mx = if mx < v { v } else { mx };
        mn = if mn > v { v } else { mn };
    }
    mx - mn
}

/// `std::min`, which keeps a NaN first argument where `f64::min` drops it.
fn min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// `std::max`, as [`min`].
fn max(a: f64, b: f64) -> f64 {
    if a < b { b } else { a }
}

/// `n!`, for `n` up to 20.
pub fn factorial(n: usize) -> usize {
    (1..=n).product::<usize>().max(1)
}

pub fn abs_eb_from_psnr(psnr: f64, threshold: f64, value_range: f64) -> f64 {
    let v1 = psnr + 10.0 * (1.0 - 2.0 / 3.0 * threshold).log10();
    let v2 = v1 / -20.0;
    let v3 = 10f64.powf(v2);
    value_range * v3
}

/// Turns any error bound mode into an absolute bound (`calAbsErrorBound`). `range` > 0 skips
/// computing the value range.
///
/// # Panics
/// If `data` is empty or shorter than the dimensions of `conf`.
pub fn cal_abs_error_bound<T: SzFloat>(conf: &mut Config, data: &[T], range: Option<T>) -> Result<()> {
    if conf.error_bound_mode == eb::ABS {
        return Ok(());
    }
    let range = || -> f64 {
        match range {
            Some(r) if r > T::ZERO => r.to_f64(),
            _ => data_range(&data[..conf.num]).to_f64(),
        }
    };
    conf.abs_error_bound = match conf.error_bound_mode {
        eb::REL => conf.rel_error_bound * range(),
        eb::PSNR => abs_eb_from_psnr(conf.psnr_error_bound, 0.99, range()),
        eb::L2NORM => (3.0 / conf.num as f64).sqrt() * conf.l2norm_error_bound,
        eb::ABS_AND_REL => min(conf.abs_error_bound, conf.rel_error_bound * range()),
        eb::ABS_OR_REL => max(conf.abs_error_bound, conf.rel_error_bound * range()),
        _ => return Err(Error::InvalidArgument("Error bound mode not supported".into())),
    };
    conf.error_bound_mode = eb::ABS;
    Ok(())
}

/// Distortion of `dec` against `ori`.
#[derive(Debug, Clone, Copy)]
pub struct Quality {
    pub min: f64,
    pub max: f64,
    pub range: f64,
    pub max_abs_err: f64,
    pub max_rel_err: f64,
    pub max_pw_rel_err: f64,
    pub psnr: f64,
    pub nrmse: f64,
    pub norm_err: f64,
    pub norm_err_norm: f64,
    pub ac_eff: f64,
}

/// C's `%.{prec}G`.
fn upper_g(v: f64, prec: usize) -> String {
    fmt_g_prec(v, prec).to_uppercase()
}

/// C's `%f`.
fn fixed(v: f64) -> String {
    if v.is_nan() { "nan".into() } else { format!("{v:.6}") }
}

impl Quality {
    /// The lines SZ3's `verify` prints. It sums squares in the type of the data, so its last digits
    /// can differ, and all of them where that overflows.
    pub fn report(&self) -> String {
        let q = self;
        [
            format!(
                "Min={}, Max={}, range={}",
                upper_g(q.min, 20),
                upper_g(q.max, 20),
                upper_g(q.range, 20)
            ),
            format!("Max absolute error = {}", upper_g(q.max_abs_err, 2)),
            format!("Max relative error = {}", upper_g(q.max_rel_err, 2)),
            format!("Max pw relative error = {}", upper_g(q.max_pw_rel_err, 2)),
            format!("PSNR = {}, NRMSE= {}", fixed(q.psnr), upper_g(q.nrmse, 10)),
            format!(
                "normError = {}, normErr_norm = {}",
                fixed(q.norm_err),
                fixed(q.norm_err_norm)
            ),
            format!("acEff={}\n", fixed(q.ac_eff)),
        ]
        .join("\n")
    }
}

/// Compares two data sets of the same size, which must not be empty.
///
/// # Panics
/// If `ori` is empty or `dec` is shorter.
pub fn verify<T: SzData>(ori: &[T], dec: &[T]) -> Quality {
    // Not collected, which would take twice the memory of `f32` data or more.
    let pairs = || ori.iter().zip(&dec[..ori.len()]).map(|(a, b)| (a.to_f64(), b.to_f64()));
    let n = ori.len() as f64;
    let (mut hi, mut lo) = (ori[0].to_f64(), ori[0].to_f64());
    let mut max_diff = (dec[0].to_f64() - ori[0].to_f64()).abs();
    let mut maxpw = 0f64;
    let (mut sum1, mut sum2, mut l2sum) = (0f64, 0f64, 0f64);
    for (a, b) in pairs() {
        sum1 += a;
        sum2 += b;
        l2sum += b * b;
    }
    let (mean1, mean2) = (sum1 / n, sum2 / n);
    let (mut sum3, mut sum4, mut sum, mut prod) = (0f64, 0f64, 0f64, 0f64);
    for (a, b) in pairs() {
        hi = max(hi, a);
        lo = min(lo, a);
        let err = (b - a).abs();
        if a != 0.0 {
            maxpw = max(maxpw, err / a.abs());
        }
        max_diff = max(max_diff, err);
        prod += (a - mean1) * (b - mean2);
        sum3 += (a - mean1) * (a - mean1);
        sum4 += (b - mean2) * (b - mean2);
        sum += err * err;
    }
    let ac_eff = (prod / n) / (sum3 / n).sqrt() / (sum4 / n).sqrt();
    let mse = sum / n;
    let range = hi - lo;
    Quality {
        min: lo,
        max: hi,
        range,
        max_abs_err: max_diff,
        max_rel_err: max_diff / range,
        max_pw_rel_err: maxpw,
        psnr: 20.0 * range.log10() - 10.0 * mse.log10(),
        nrmse: mse.sqrt() / range,
        norm_err: sum.sqrt(),
        norm_err_norm: sum.sqrt() / l2sum.sqrt(),
        ac_eff,
    }
}
