//! Dense kernels with runtime CPU dispatch (shared by the native Experts). The baseline build targets plain x86-64
//! (SSE2), which every target laptop has; AVX and AVX2+FMA versions are selected at
//! runtime only when CPUID reports them (Sandy Bridge has AVX, Skylake has AVX2+FMA).

pub mod pool;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Baseline,
    Avx,
    Avx2Fma,
}

impl Level {
    pub fn detect() -> Level {
        #[cfg(target_arch = "x86_64")]
        {
            if std::env::var("AURIOUN_KERNELS").as_deref() == Ok("baseline") {
                return Level::Baseline;
            }
            if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
                if std::env::var("AURIOUN_KERNELS").as_deref() != Ok("avx") {
                    return Level::Avx2Fma;
                }
            }
            if std::is_x86_feature_detected!("avx") {
                return Level::Avx;
            }
        }
        Level::Baseline
    }

    pub fn name(self) -> &'static str {
        match self {
            Level::Baseline => "sse2",
            Level::Avx => "avx",
            Level::Avx2Fma => "avx2+fma",
        }
    }
}

/// Portable reference dot product (used on non-x86 targets and as the test oracle).
#[inline(always)]
pub fn dot_scalar(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Explicit SIMD dot products. Four independent accumulator registers hide add/FMA latency;
/// four is also the most that leaves room for the loaded operands in 16 SSE registers.
#[cfg(target_arch = "x86_64")]
mod simd {
    use std::arch::x86_64::*;

    #[inline(always)]
    unsafe fn hsum128(v: __m128) -> f32 {
        let hi = _mm_movehl_ps(v, v);
        let s = _mm_add_ps(v, hi);
        let s2 = _mm_shuffle_ps(s, s, 0b01);
        _mm_cvtss_f32(_mm_add_ss(s, s2))
    }

    /// SSE2: 4 x 4 lanes.
    #[inline(always)]
    pub unsafe fn dot_sse(a: &[f32], b: &[f32]) -> f32 {
        let n = a.len().min(b.len());
        let (pa, pb) = (a.as_ptr(), b.as_ptr());
        let (mut s0, mut s1, mut s2, mut s3) = (_mm_setzero_ps(), _mm_setzero_ps(), _mm_setzero_ps(), _mm_setzero_ps());
        let mut i = 0;
        while i + 16 <= n {
            s0 = _mm_add_ps(s0, _mm_mul_ps(_mm_loadu_ps(pa.add(i)), _mm_loadu_ps(pb.add(i))));
            s1 = _mm_add_ps(s1, _mm_mul_ps(_mm_loadu_ps(pa.add(i + 4)), _mm_loadu_ps(pb.add(i + 4))));
            s2 = _mm_add_ps(s2, _mm_mul_ps(_mm_loadu_ps(pa.add(i + 8)), _mm_loadu_ps(pb.add(i + 8))));
            s3 = _mm_add_ps(s3, _mm_mul_ps(_mm_loadu_ps(pa.add(i + 12)), _mm_loadu_ps(pb.add(i + 12))));
            i += 16;
        }
        let mut s = hsum128(_mm_add_ps(_mm_add_ps(s0, s1), _mm_add_ps(s2, s3)));
        while i < n {
            s += *pa.add(i) * *pb.add(i);
            i += 1;
        }
        s
    }

    #[inline(always)]
    unsafe fn hsum256(v: __m256) -> f32 {
        hsum128(_mm_add_ps(_mm256_castps256_ps128(v), _mm256_extractf128_ps(v, 1)))
    }

    /// AVX (Sandy Bridge): 4 x 8 lanes, separate multiply and add.
    #[target_feature(enable = "avx")]
    pub unsafe fn dot_avx(a: &[f32], b: &[f32]) -> f32 {
        let n = a.len().min(b.len());
        let (pa, pb) = (a.as_ptr(), b.as_ptr());
        let (mut s0, mut s1, mut s2, mut s3) = (_mm256_setzero_ps(), _mm256_setzero_ps(), _mm256_setzero_ps(), _mm256_setzero_ps());
        let mut i = 0;
        while i + 32 <= n {
            s0 = _mm256_add_ps(s0, _mm256_mul_ps(_mm256_loadu_ps(pa.add(i)), _mm256_loadu_ps(pb.add(i))));
            s1 = _mm256_add_ps(s1, _mm256_mul_ps(_mm256_loadu_ps(pa.add(i + 8)), _mm256_loadu_ps(pb.add(i + 8))));
            s2 = _mm256_add_ps(s2, _mm256_mul_ps(_mm256_loadu_ps(pa.add(i + 16)), _mm256_loadu_ps(pb.add(i + 16))));
            s3 = _mm256_add_ps(s3, _mm256_mul_ps(_mm256_loadu_ps(pa.add(i + 24)), _mm256_loadu_ps(pb.add(i + 24))));
            i += 32;
        }
        let mut s = hsum256(_mm256_add_ps(_mm256_add_ps(s0, s1), _mm256_add_ps(s2, s3)));
        while i < n {
            s += *pa.add(i) * *pb.add(i);
            i += 1;
        }
        s
    }

    /// AVX2 + FMA (Haswell and later): 4 x 8 lanes, fused multiply-add.
    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn dot_fma(a: &[f32], b: &[f32]) -> f32 {
        let n = a.len().min(b.len());
        let (pa, pb) = (a.as_ptr(), b.as_ptr());
        let (mut s0, mut s1, mut s2, mut s3) = (_mm256_setzero_ps(), _mm256_setzero_ps(), _mm256_setzero_ps(), _mm256_setzero_ps());
        let mut i = 0;
        while i + 32 <= n {
            s0 = _mm256_fmadd_ps(_mm256_loadu_ps(pa.add(i)), _mm256_loadu_ps(pb.add(i)), s0);
            s1 = _mm256_fmadd_ps(_mm256_loadu_ps(pa.add(i + 8)), _mm256_loadu_ps(pb.add(i + 8)), s1);
            s2 = _mm256_fmadd_ps(_mm256_loadu_ps(pa.add(i + 16)), _mm256_loadu_ps(pb.add(i + 16)), s2);
            s3 = _mm256_fmadd_ps(_mm256_loadu_ps(pa.add(i + 24)), _mm256_loadu_ps(pb.add(i + 24)), s3);
            i += 32;
        }
        let mut s = hsum256(_mm256_add_ps(_mm256_add_ps(s0, s1), _mm256_add_ps(s2, s3)));
        while i < n {
            s += *pa.add(i) * *pb.add(i);
            i += 1;
        }
        s
    }

    // ---- register-blocked tiles: 4 weight rows x T inputs at once ----------------------
    // Each loaded weight vector feeds T multiply-adds and each input vector 4, instead of
    // one load per multiply-add in a plain dot product. With T = 3 on AVX2+FMA the 12
    // accumulators, 3 input vectors and 1 weight vector use exactly the 16 vector registers.
    // `out` receives the 4 x T dot products (row-major), without bias.

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn tile_fma<const T: usize>(w: *const f32, cols: usize, x: [*const f32; T], out: &mut [[f32; T]; 4]) {
        let mut acc = [[_mm256_setzero_ps(); T]; 4];
        let mut k = 0;
        while k + 8 <= cols {
            let mut xv = [_mm256_setzero_ps(); T];
            for t in 0..T {
                xv[t] = _mm256_loadu_ps(x[t].add(k));
            }
            for (r, acc_r) in acc.iter_mut().enumerate() {
                let wv = _mm256_loadu_ps(w.add(r * cols + k));
                for t in 0..T {
                    acc_r[t] = _mm256_fmadd_ps(wv, xv[t], acc_r[t]);
                }
            }
            k += 8;
        }
        for r in 0..4 {
            for t in 0..T {
                let mut s = hsum256(acc[r][t]);
                for kk in k..cols {
                    s += *w.add(r * cols + kk) * *x[t].add(kk);
                }
                out[r][t] = s;
            }
        }
    }

    #[target_feature(enable = "avx")]
    pub unsafe fn tile_avx<const T: usize>(w: *const f32, cols: usize, x: [*const f32; T], out: &mut [[f32; T]; 4]) {
        let mut acc = [[_mm256_setzero_ps(); T]; 4];
        let mut k = 0;
        while k + 8 <= cols {
            let mut xv = [_mm256_setzero_ps(); T];
            for t in 0..T {
                xv[t] = _mm256_loadu_ps(x[t].add(k));
            }
            for (r, acc_r) in acc.iter_mut().enumerate() {
                let wv = _mm256_loadu_ps(w.add(r * cols + k));
                for t in 0..T {
                    acc_r[t] = _mm256_add_ps(acc_r[t], _mm256_mul_ps(wv, xv[t]));
                }
            }
            k += 8;
        }
        for r in 0..4 {
            for t in 0..T {
                let mut s = hsum256(acc[r][t]);
                for kk in k..cols {
                    s += *w.add(r * cols + kk) * *x[t].add(kk);
                }
                out[r][t] = s;
            }
        }
    }

    #[inline(always)]
    pub unsafe fn tile_sse<const T: usize>(w: *const f32, cols: usize, x: [*const f32; T], out: &mut [[f32; T]; 4]) {
        let mut acc = [[_mm_setzero_ps(); T]; 4];
        let mut k = 0;
        while k + 4 <= cols {
            let mut xv = [_mm_setzero_ps(); T];
            for t in 0..T {
                xv[t] = _mm_loadu_ps(x[t].add(k));
            }
            for (r, acc_r) in acc.iter_mut().enumerate() {
                let wv = _mm_loadu_ps(w.add(r * cols + k));
                for t in 0..T {
                    acc_r[t] = _mm_add_ps(acc_r[t], _mm_mul_ps(wv, xv[t]));
                }
            }
            k += 4;
        }
        for r in 0..4 {
            for t in 0..T {
                let mut s = hsum128(acc[r][t]);
                for kk in k..cols {
                    s += *w.add(r * cols + kk) * *x[t].add(kk);
                }
                out[r][t] = s;
            }
        }
    }
}

/// One 4-row x T-input tile at the given level, bias added, written into `ys`
/// ([inputs x rows], row-major).
///
/// # Safety
/// `ys` must be valid for writes at `(t0 + j) * rows + r + i` for i < 4, j < T, and no other
/// thread may write those elements concurrently.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
unsafe fn run_tile<const T: usize>(level: Level, w: &[f32], b: &[f32], xs: &[f32], cols: usize, ys: *mut f32, rows: usize, r: usize, t0: usize) {
    let mut out = [[0f32; T]; 4];
    let x: [*const f32; T] = std::array::from_fn(|j| xs[(t0 + j) * cols..(t0 + j + 1) * cols].as_ptr());
    let wp = w[r * cols..(r + 4) * cols].as_ptr();
    // rows r..r+4 of `w` and inputs t0..t0+T of `xs` are in bounds (sliced above); the AVX /
    // AVX2+FMA variants are only called after CPUID reported those features.
    match level {
        Level::Avx2Fma => simd::tile_fma::<T>(wp, cols, x, &mut out),
        Level::Avx => simd::tile_avx::<T>(wp, cols, x, &mut out),
        Level::Baseline => simd::tile_sse::<T>(wp, cols, x, &mut out),
    }
    for (i, row) in out.iter().enumerate() {
        for (j, v) in row.iter().enumerate() {
            *ys.add((t0 + j) * rows + r + i) = v + b[r + i];
        }
    }
}

/// Dot product at the given level.
#[inline(always)]
pub fn dot(level: Level, a: &[f32], b: &[f32]) -> f32 {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: SSE2 is part of the x86-64 baseline; AVX / AVX2+FMA levels are only
        // selected after CPUID reports them. Lengths are bounded by min(a.len(), b.len()).
        unsafe {
            match level {
                Level::Avx2Fma => simd::dot_fma(a, b),
                Level::Avx => simd::dot_avx(a, b),
                Level::Baseline => simd::dot_sse(a, b),
            }
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = level;
        dot_scalar(a, b)
    }
}

#[inline(always)]
fn axpy_generic(y: &mut [f32], a: f32, x: &[f32]) {
    for (yi, xi) in y.iter_mut().zip(x) {
        *yi += a * xi;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
unsafe fn axpy_avx(y: &mut [f32], a: f32, x: &[f32]) {
    axpy_generic(y, a, x)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn axpy_avx2(y: &mut [f32], a: f32, x: &[f32]) {
    axpy_generic(y, a, x)
}

fn check_matmat(w: &[f32], b: &[f32], xs: &[f32], cols: usize, ys: &[f32], rows: usize) {
    assert!(cols > 0 && xs.len() % cols == 0 && ys.len() == xs.len() / cols * rows);
    assert!(w.len() >= rows * cols && b.len() >= rows);
}

/// Y[t] = W X[t] + b for a tile of inputs. `xs` and `ys` are row-major [tile x cols] and
/// [tile x rows]. Computed in register-blocked tiles of 4 weight rows x up to 3 inputs.
pub fn matmat(level: Level, w: &[f32], b: &[f32], xs: &[f32], cols: usize, ys: &mut [f32], rows: usize) {
    check_matmat(w, b, xs, cols, ys, rows);
    // SAFETY: shapes checked above; this thread is the only writer of `ys`.
    unsafe { matmat_range(level, w, b, xs, cols, ys.as_mut_ptr(), rows, 0, rows) }
}

/// Like [`matmat`], with the output rows split across the threads of `pool` when the
/// product is large enough to repay the hand-off (each thread writes its own rows, so the
/// result is identical to the single-threaded one).
pub fn matmat_par(pool: Option<&pool::Pool>, level: Level, w: &[f32], b: &[f32], xs: &[f32], cols: usize, ys: &mut [f32], rows: usize) {
    check_matmat(w, b, xs, cols, ys, rows);
    let tile = xs.len() / cols;
    let pool = match pool {
        Some(p) if p.threads() > 1 && rows >= 64 && rows * cols * tile >= 100_000 => p,
        _ => return matmat(level, w, b, xs, cols, ys, rows),
    };
    // about 4 chunks per thread, so a thread that starts late takes fewer of them
    let blocks = rows.div_ceil(4);
    let parts = (pool.threads() * 4).min(blocks);
    let out = SendPtr(ys.as_mut_ptr());
    pool.run(parts, &|part: usize| {
        let (r0, r1) = ((blocks * part / parts * 4).min(rows), (blocks * (part + 1) / parts * 4).min(rows));
        let out = &out;
        // SAFETY: shapes checked above; chunks cover disjoint row ranges [r0, r1), and `run`
        // returns only after every chunk has finished.
        unsafe { matmat_range(level, w, b, xs, cols, out.0, rows, r0, r1) }
    });
}

struct SendPtr(*mut f32);
// SAFETY: used only to hand disjoint output rows to the pool's threads.
unsafe impl Send for SendPtr {}
unsafe impl Sync for SendPtr {}

/// Output rows `r0..r1`: register-blocked tiles, then single dot products for the rest.
///
/// # Safety
/// Shapes as checked by `check_matmat`; `ys` points to `xs.len() / cols * rows` floats and no
/// other thread writes rows `r0..r1` concurrently.
#[allow(clippy::too_many_arguments)]
unsafe fn matmat_range(level: Level, w: &[f32], b: &[f32], xs: &[f32], cols: usize, ys: *mut f32, rows: usize, r0: usize, r1: usize) {
    let tile = xs.len() / cols;
    let mut r = r0;
    #[cfg(target_arch = "x86_64")]
    {
        // 3 inputs per tile with FMA (12 accumulators + 3 inputs + 1 weight = 16 registers),
        // 2 without (the multiply needs a temporary register).
        let tb = if level == Level::Avx2Fma { 3 } else { 2 };
        while r + 4 <= r1 {
            let mut t = 0;
            while t < tile {
                let n = (tile - t).min(tb);
                match n {
                    3 => run_tile::<3>(level, w, b, xs, cols, ys, rows, r, t),
                    2 => run_tile::<2>(level, w, b, xs, cols, ys, rows, r, t),
                    _ => run_tile::<1>(level, w, b, xs, cols, ys, rows, r, t),
                }
                t += n;
            }
            r += 4;
        }
    }
    for r in r..r1 {
        let wr = &w[r * cols..(r + 1) * cols];
        for t in 0..tile {
            *ys.add(t * rows + r) = dot(level, wr, &xs[t * cols..(t + 1) * cols]) + b[r];
        }
    }
}

/// y = W x + b for a row-major W (rows = y.len()).
pub fn matvec(level: Level, w: &[f32], b: &[f32], x: &[f32], y: &mut [f32]) {
    let cols = x.len();
    assert!(w.len() >= y.len() * cols && b.len() >= y.len());
    for (r, yr) in y.iter_mut().enumerate() {
        *yr = dot(level, &w[r * cols..(r + 1) * cols], x) + b[r];
    }
}

pub fn axpy(level: Level, y: &mut [f32], a: f32, x: &[f32]) {
    match level {
        // SAFETY: as above.
        #[cfg(target_arch = "x86_64")]
        Level::Avx2Fma => unsafe { axpy_avx2(y, a, x) },
        #[cfg(target_arch = "x86_64")]
        Level::Avx => unsafe { axpy_avx(y, a, x) },
        _ => axpy_generic(y, a, x),
    }
}

/// erf with |error| < 1.2e-7 (Numerical Recipes erfc, Chebyshev fit), in f64.
pub fn erf(x: f64) -> f64 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.5 * z);
    let r = t * (-z * z - 1.26551223
        + t * (1.00002368
            + t * (0.37409196
                + t * (0.09678418
                    + t * (-0.18628806 + t * (0.27886807 + t * (-1.13520398 + t * (1.48851587 + t * (-0.82215223 + t * 0.17087277)))))))))
        .exp();
    if x >= 0.0 { 1.0 - r } else { r - 1.0 }
}

/// f32 erf as a rational function of x on [-4, 4] (the approximation used by Eigen and
/// XLA for float erf): no exp, branch-free, vectorisable. Accuracy is checked against the
/// f64 reference in the tests and end-to-end by the PyTorch parity test.
#[inline(always)]
pub fn erf_f32(x: f32) -> f32 {
    let x = x.clamp(-4.0, 4.0);
    let x2 = x * x;
    let mut p = x2 * -2.726_142_3e-10 + 2.770_681_4e-8;
    p = x2 * p + -2.101_024e-6;
    p = x2 * p + -5.692_506_4e-5;
    p = x2 * p + -7.349_906_3e-4;
    p = x2 * p + -2.954_6e-3;
    p = x2 * p + -1.609_603_3e-2;
    p *= x;
    let mut q = x2 * -1.456_607_2e-5 + -2.133_740_6e-4;
    q = x2 * q + -1.682_827e-3;
    q = x2 * q + -7.373_329e-3;
    q = x2 * q + -1.426_474e-2;
    p / q
}

/// PyTorch nn.GELU() (approximate="none"): 0.5 x (1 + erf(x / sqrt 2)).
/// (The f64 `erf` above, through `exp`, cost 86 us per text: more than all six matrix products.)
pub fn gelu(v: &mut [f32]) {
    for x in v {
        *x = 0.5 * *x * (1.0 + erf_f32(*x * std::f32::consts::FRAC_1_SQRT_2));
    }
}

pub fn layer_norm(x: &[f32], w: &[f32], b: &[f32], eps: f32, out: &mut [f32]) {
    let n = x.len() as f64;
    let mean = x.iter().map(|&v| v as f64).sum::<f64>() / n;
    let var = x.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / n;
    let inv = 1.0 / (var + eps as f64).sqrt();
    for i in 0..x.len() {
        out[i] = (((x[i] as f64 - mean) * inv) as f32) * w[i] + b[i];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn erf_known_values() {
        for (x, want) in [(0.0, 0.0), (0.5, 0.5204998778), (1.0, 0.8427007929), (-2.0, -0.9953222650), (3.0, 0.9999779095)] {
            assert!((erf(x) - want).abs() < 2e-7, "{x}");
        }
    }

    #[test]
    fn fast_erf_matches_reference() {
        let mut worst = 0f64;
        let mut x = -6.0f64;
        while x <= 6.0 {
            worst = worst.max((erf_f32(x as f32) as f64 - erf(x)).abs());
            x += 0.001;
        }
        assert!(worst < 5e-7, "max |erf_f32 - erf| = {worst:e}");
    }

    #[test]
    fn kernels_agree_across_levels() {
        let cols = 37;
        let rows = 11;
        let w: Vec<f32> = (0..rows * cols).map(|i| ((i * 7919 % 101) as f32 - 50.0) / 25.0).collect();
        let b: Vec<f32> = (0..rows).map(|i| i as f32 * 0.1).collect();
        let x: Vec<f32> = (0..cols).map(|i| ((i * 31 % 17) as f32 - 8.0) / 4.0).collect();
        let mut base = vec![0.0; rows];
        matvec(Level::Baseline, &w, &b, &x, &mut base);
        let mut naive = vec![0.0f64; rows];
        for r in 0..rows {
            naive[r] = (0..cols).map(|c| w[r * cols + c] as f64 * x[c] as f64).sum::<f64>() + b[r] as f64;
        }
        for r in 0..rows {
            assert!((base[r] as f64 - naive[r]).abs() < 1e-4);
        }
        let mut fast = vec![0.0; rows];
        matvec(Level::detect(), &w, &b, &x, &mut fast);
        for r in 0..rows {
            assert!((fast[r] - base[r]).abs() < 1e-4);
        }
    }

    #[test]
    fn tiled_matmat_matches_f64_reference_at_every_level() {
        let mut levels = vec![Level::Baseline];
        if std::is_x86_feature_detected!("avx") {
            levels.push(Level::Avx);
        }
        if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
            levels.push(Level::Avx2Fma);
        }
        // rows not a multiple of 4, inputs not a multiple of 2 or 3, cols not a multiple of 8
        for &(rows, cols, tile) in &[(11usize, 37usize, 7usize), (8, 384, 1), (12, 40, 2), (4, 8, 3), (3, 5, 4), (16, 1536, 5)] {
            let w: Vec<f32> = (0..rows * cols).map(|i| ((i * 7919 % 101) as f32 - 50.0) / 25.0).collect();
            let b: Vec<f32> = (0..rows).map(|i| i as f32 * 0.1).collect();
            let xs: Vec<f32> = (0..tile * cols).map(|i| ((i * 31 % 17) as f32 - 8.0) / 4.0).collect();
            for &level in &levels {
                let mut ys = vec![f32::NAN; tile * rows];
                matmat(level, &w, &b, &xs, cols, &mut ys, rows);
                for t in 0..tile {
                    for r in 0..rows {
                        let want: f64 = (0..cols).map(|c| w[r * cols + c] as f64 * xs[t * cols + c] as f64).sum::<f64>() + b[r] as f64;
                        let got = ys[t * rows + r] as f64;
                        assert!((got - want).abs() <= 1e-4 * want.abs().max(1.0), "{} rows={rows} cols={cols} t={t} r={r}: {got} vs {want}", level.name());
                    }
                }
            }
        }
    }

    #[test]
    fn parallel_matmat_is_bit_identical() {
        for threads in [2, 3, 4, 7] {
            let pool = pool::Pool::new(threads);
            for &(rows, cols, tile) in &[(384usize, 384usize, 26usize), (1536, 384, 3), (384, 1536, 11), (66, 40, 5), (130, 384, 1)] {
                let w: Vec<f32> = (0..rows * cols).map(|i| ((i * 7919 % 101) as f32 - 50.0) / 25.0).collect();
                let b: Vec<f32> = (0..rows).map(|i| i as f32 * 0.1).collect();
                let xs: Vec<f32> = (0..tile * cols).map(|i| ((i * 31 % 17) as f32 - 8.0) / 4.0).collect();
                let level = Level::detect();
                let (mut one, mut par) = (vec![0f32; tile * rows], vec![f32::NAN; tile * rows]);
                matmat(level, &w, &b, &xs, cols, &mut one, rows);
                matmat_par(Some(&pool), level, &w, &b, &xs, cols, &mut par, rows);
                assert!(one.iter().zip(&par).all(|(a, b)| a.to_bits() == b.to_bits()), "threads={threads} rows={rows} cols={cols} tile={tile}");
            }
        }
    }

    #[test]
    fn layer_norm_zero_mean_unit_var() {
        let x = [1.0f32, 2.0, 3.0, 4.0];
        let mut o = [0.0f32; 4];
        layer_norm(&x, &[1.0; 4], &[0.0; 4], 1e-5, &mut o);
        let mean: f32 = o.iter().sum::<f32>() / 4.0;
        assert!(mean.abs() < 1e-6);
        assert!((o.iter().map(|v| v * v).sum::<f32>() / 4.0 - 1.0).abs() < 1e-3);
    }
}
