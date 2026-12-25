//! Takes the noise out of a voice. This runs DPDFNet, a neural network by Ceva
//! (https://github.com/ceva-ip/DPDFNet, Apache-2.0), with nothing but this file
//! and the weights in assets/voice.bin, which tools/voice_model.py writes.
//!
//! It takes 48 kHz sound in steps of 10 ms and gives it back 50 ms later. The
//! network looks at a spectrum every step: one part guesses how loud the voice
//! is in each of 481 bands, the other repairs the lowest 96 bands from the last
//! five spectra. All values are laid out as rows of bands and columns of channels.

use std::collections::VecDeque;
use std::f32::consts::PI;

/// Samples in one step.
pub const STEP: usize = 480;
/// How much later than the input the output is.
pub const DELAY: usize = 5 * STEP;

const BANDS: usize = 481;
const LOW: usize = 96;
const CH: usize = 64;
static WEIGHTS: &[u8] = include_bytes!("../assets/voice.bin");

// ---- numbers ----

/// Reads the weights in order. They are 16-bit floats.
struct Reader(std::slice::Iter<'static, [u8; 2]>);

impl Drop for Reader {
    /// The numbers are unpacked now. This lets go of the file's own copy in
    /// memory, 5 MB, which is read from the program file again for the next call.
    fn drop(&mut self) {
        crate::os::let_go(WEIGHTS);
    }
}

impl Reader {
    fn take(&mut self, n: usize) -> Vec<f32> {
        let v: Vec<f32> = self.0.by_ref().take(n).map(|b| half(u16::from_le_bytes(*b))).collect();
        assert_eq!(v.len(), n, "weights are cut short");
        v
    }
}

fn half(h: u16) -> f32 {
    let (sign, exp, frac) = (h >> 15, h >> 10 & 31, h & 1023);
    let v = match exp {
        0 => frac as f32 / 16_777_216.0,
        _ => (1.0 + frac as f32 / 1024.0) * 2f32.powi(exp as i32 - 15),
    };
    if sign == 1 {
        -v
    } else {
        v
    }
}

/// Makes a function twice: for any processor, and for those with wide registers
/// and `F` on, where multiplying and adding is one instruction. Closures would
/// not get the second treatment, so the busy loops are written out.
macro_rules! busy {
    ($(#[$doc:meta])* fn $name:ident($($a:ident: $t:ty),* $(,)?) $body:block) => {
        $(#[$doc])*
        fn $name($($a: $t),*) {
            #[inline(always)]
            fn plain<const F: bool>($($a: $t),*) $body
            #[cfg(target_arch = "x86_64")]
            #[target_feature(enable = "avx2,fma")]
            unsafe fn wide($($a: $t),*) {
                plain::<true>($($a),*)
            }
            #[cfg(target_arch = "x86_64")]
            if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
                // SAFETY: the processor has just said that it can do this.
                return unsafe { wide($($a),*) };
            }
            plain::<{ cfg!(target_arch = "aarch64") }>($($a),*)
        }
    };
}

/// `a * b + c`, in one instruction where there is one.
#[inline(always)]
fn mad<const F: bool>(a: f32, b: f32, c: f32) -> f32 {
    if F {
        a.mul_add(b, c)
    } else {
        a * b + c
    }
}

/// Columns handled at once: two registers of eight.
const W: usize = 16;

/// A matrix with its bias, stored in strips of `W` columns.
struct Mat {
    wide: usize,
    high: usize,
    strips: Vec<[f32; W]>,
    bias: Vec<f32>,
}

impl Mat {
    fn new(r: &mut Reader, wide: usize, high: usize) -> Mat {
        let w = r.take(wide * high);
        let bias = r.take(high);
        Mat::from(wide, high, &w, bias)
    }

    fn from(wide: usize, high: usize, w: &[f32], bias: Vec<f32>) -> Mat {
        let mut strips = vec![[0.0; W]; wide * high.div_ceil(W)];
        for (i, row) in w.chunks_exact(high).enumerate() {
            for (j, v) in row.iter().enumerate() {
                strips[j / W * wide + i][j % W] = *v;
            }
        }
        Mat { wide, high, strips, bias }
    }
}

/// Adds up `R` rows of `x` times `S` strips of a matrix. Nearly all of the time
/// goes here, so on common processors it is spelled out for them.
#[inline(always)]
fn block<const F: bool, const R: usize, const S: usize>(m: &Mat, x: &[f32], at: usize, out: &mut [f32]) {
    let n = m.wide;
    let (x, w) = (&x[..R * n], &m.strips[at * n..][..S * n]);
    let mut sum = [[[0f32; W]; S]; R];
    #[cfg(target_arch = "x86_64")]
    if F {
        // SAFETY: `F` is only on where the processor has AVX2 and FMA, and the
        // slices above are as long as the loops assume.
        unsafe { sums::<R, S>(n, x.as_ptr(), w.as_ptr().cast(), &mut sum) };
    }
    if !F || cfg!(not(target_arch = "x86_64")) {
        for i in 0..n {
            for r in 0..R {
                let v = x[r * n + i];
                #[allow(clippy::needless_range_loop)]
                for s in 0..S {
                    for k in 0..W {
                        sum[r][s][k] = mad::<F>(v, w[s * n + i][k], sum[r][s][k]);
                    }
                }
            }
        }
    }
    for r in 0..R {
        #[allow(clippy::needless_range_loop)]
        for s in 0..S {
            let from = (at + s) * W;
            let to = (from + W).min(m.high);
            let row = &mut out[r * m.high..][from..to];
            for ((o, v), b) in row.iter_mut().zip(&sum[r][s]).zip(&m.bias[from..to]) {
                *o = v + b;
            }
        }
    }
}

/// # Safety
/// Needs AVX2 and FMA, `R * n` values at `x` and `S * n` strips at `w`.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
unsafe fn sums<const R: usize, const S: usize>(n: usize, x: *const f32, w: *const f32, out: &mut [[[f32; W]; S]; R]) {
    use std::arch::x86_64::*;
    let mut sum = [[[_mm256_setzero_ps(); 2]; S]; R];
    for i in 0..n {
        #[allow(clippy::needless_range_loop)]
        for s in 0..S {
            let w = w.add((s * n + i) * W);
            let (a, b) = (_mm256_loadu_ps(w), _mm256_loadu_ps(w.add(8)));
            for r in 0..R {
                let v = _mm256_broadcast_ss(&*x.add(r * n + i));
                sum[r][s] = [_mm256_fmadd_ps(v, a, sum[r][s][0]), _mm256_fmadd_ps(v, b, sum[r][s][1])];
            }
        }
    }
    for r in 0..R {
        #[allow(clippy::needless_range_loop)]
        for s in 0..S {
            _mm256_storeu_ps(out[r][s].as_mut_ptr(), sum[r][s][0]);
            _mm256_storeu_ps(out[r][s].as_mut_ptr().add(8), sum[r][s][1]);
        }
    }
}

busy! {
    /// Every row of `x` times a matrix.
    fn times(m: &Mat, x: &[f32], out: &mut [f32]) {
        let rows = x.len() / m.wide;
        let strips = m.high.div_ceil(W);
        let mut r = 0;
        while r + 6 <= rows {
            for s in 0..strips {
                block::<F, 6, 1>(m, &x[r * m.wide..], s, &mut out[r * m.high..]);
            }
            r += 6;
        }
        while r < rows {
            let (x, out) = (&x[r * m.wide..], &mut out[r * m.high..]);
            let mut s = 0;
            while s + 4 <= strips {
                block::<F, 1, 4>(m, x, s, out);
                s += 4;
            }
            while s < strips {
                block::<F, 1, 1>(m, x, s, out);
                s += 1;
            }
            r += 1;
        }
    }
}

/// e to the power of x, close enough and without branches.
#[inline(always)]
fn exp<const F: bool>(x: f32) -> f32 {
    let x = x.clamp(-87.0, 87.0) * std::f32::consts::LOG2_E;
    let n = (x + 0.5).floor();
    let f = (x - n) * std::f32::consts::LN_2;
    let mut p = 1.0 / 720.0;
    for k in [1.0 / 120.0, 1.0 / 24.0, 1.0 / 6.0, 0.5, 1.0, 1.0] {
        p = mad::<F>(p, f, k);
    }
    p * f32::from_bits(((n as i32 + 127) << 23) as u32)
}

#[inline(always)]
fn sigmoid<const F: bool>(x: f32) -> f32 {
    1.0 / (1.0 + exp::<F>(-x))
}

#[inline(always)]
fn tanh<const F: bool>(x: f32) -> f32 {
    1.0 - 2.0 / (1.0 + exp::<F>(2.0 * x))
}

fn relu(v: &mut [f32]) {
    v.iter_mut().for_each(|x| *x = x.max(0.0));
}

/// Matrices side by side, each with its own part of the row.
struct Groups(Vec<Mat>);

impl Groups {
    fn new(r: &mut Reader, n: usize, wide: usize, high: usize) -> Groups {
        let w = r.take(n * wide * high);
        let b = r.take(n * high);
        let part = |i: usize| Mat::from(wide, high, &w[i * wide * high..][..wide * high], b[i * high..][..high].into());
        Groups((0..n).map(part).collect())
    }

    fn run(&self, x: &[f32]) -> Vec<f32> {
        let (wide, high) = (self.0[0].wide, self.0[0].high);
        let mut out = vec![0.0; self.0.len() * high];
        for (i, m) in self.0.iter().enumerate() {
            times(m, &x[i * wide..][..wide], &mut out[i * high..][..high]);
        }
        out
    }
}

busy! {
    /// Mixes the parts of one row of a `Gru`, both with the values for reset,
    /// update and new.
    fn gate(a: &[f32], b: &[f32], h: &mut [f32]) {
        let n = h.len();
        let (ar, ak, an) = (&a[..n], &a[n..2 * n], &a[2 * n..3 * n]);
        let (br, bk, bn) = (&b[..n], &b[n..2 * n], &b[2 * n..3 * n]);
        for i in 0..n {
            let reset = sigmoid::<F>(ar[i] + br[i]);
            let keep = sigmoid::<F>(ak[i] + bk[i]);
            let new = tanh::<F>(mad::<F>(reset, bn[i], an[i]));
            h[i] = mad::<F>(keep, h[i] - new, new);
        }
    }
}

/// A gated recurrent unit: what it knows, `h`, changes with every row it sees.
struct Gru {
    inp: Mat,
    own: Mat,
}

impl Gru {
    fn new(r: &mut Reader, n: usize) -> Gru {
        Gru { inp: Mat::new(r, n, 3 * n), own: Mat::new(r, n, 3 * n) }
    }

    /// Every row of `x` has its own row of `h`.
    fn step(&self, x: &[f32], h: &mut [f32]) {
        let mut a = vec![0.0; 3 * x.len()];
        let mut b = vec![0.0; 3 * h.len()];
        times(&self.inp, x, &mut a);
        times(&self.own, h, &mut b);
        let n = self.inp.wide;
        for ((a, b), h) in a.chunks_exact(3 * n).zip(b.chunks_exact(3 * n)).zip(h.chunks_exact_mut(n)) {
            gate(a, b, h);
        }
    }
}

struct Norm(Vec<f32>, Vec<f32>);

impl Norm {
    fn new(r: &mut Reader) -> Norm {
        Norm(r.take(CH), r.take(CH))
    }

    fn add(&self, v: &[f32], to: &mut [f32]) {
        even(v, &self.0, &self.1, to);
    }
}

busy! {
    /// Evens out each row of `v`, scales it and adds it to `to`.
    fn even(v: &[f32], scale: &[f32], off: &[f32], to: &mut [f32]) {
        let (scale, off) = (&scale[..CH], &off[..CH]);
        for (v, to) in v.as_chunks::<CH>().0.iter().zip(to.as_chunks_mut::<CH>().0) {
            // Eight sums side by side; one long sum can't use wide registers.
            let (mut sum, mut far) = ([0.0; 8], [0.0; 8]);
            for i in 0..CH {
                sum[i % 8] += v[i];
            }
            let mean = sum.iter().sum::<f32>() / CH as f32;
            for i in 0..CH {
                far[i % 8] += (v[i] - mean) * (v[i] - mean);
            }
            let k = 1.0 / (far.iter().sum::<f32>() / CH as f32 + 1e-5).sqrt();
            for i in 0..CH {
                to[i] += mad::<F>((v[i] - mean) * k, scale[i], off[i]);
            }
        }
    }
}

/// Looks along the bands both ways, then along time in each band.
struct Dual {
    up: Gru,
    down: Gru,
    across: Mat,
    across_norm: Norm,
    time: Gru,
    along: Mat,
    along_norm: Norm,
    h: Vec<f32>,
}

impl Dual {
    fn new(r: &mut Reader, rows: usize) -> Dual {
        Dual {
            up: Gru::new(r, CH),
            down: Gru::new(r, CH),
            across: Mat::new(r, 2 * CH, CH),
            across_norm: Norm::new(r),
            time: Gru::new(r, CH),
            along: Mat::new(r, CH, CH),
            along_norm: Norm::new(r),
            h: vec![0.0; rows * CH],
        }
    }

    fn run(&mut self, x: &mut [f32]) {
        let rows = x.len() / CH;
        let mut both = vec![0.0; rows * 2 * CH];
        let mut a = vec![0.0; rows * 3 * CH];
        let mut b = [0.0; 3 * CH];
        for (d, gru) in [&self.up, &self.down].into_iter().enumerate() {
            times(&gru.inp, x, &mut a);
            let mut h = [0.0; CH];
            for i in 0..rows {
                let i = if d == 0 { i } else { rows - 1 - i };
                times(&gru.own, &h, &mut b);
                gate(&a[i * 3 * CH..], &b, &mut h);
                both[(2 * i + d) * CH..][..CH].copy_from_slice(&h);
            }
        }
        let mut v = vec![0.0; rows * CH];
        times(&self.across, &both, &mut v);
        self.across_norm.add(&v, x);
        self.time.step(x, &mut self.h);
        times(&self.along, &self.h, &mut v);
        self.along_norm.add(&v, x);
    }
}

busy! {
    /// Adds a scaled row to another. With an offset, nothing falls below zero.
    fn blend(x: &[f32], scale: &[f32], off: Option<&[f32]>, to: &mut [f32]) {
        let (x, scale, to) = (&x[..CH], &scale[..CH], &mut to[..CH]);
        if let Some(off) = off {
            let off = &off[..CH];
            for c in 0..CH {
                to[c] += mad::<F>(x[c], scale[c], off[c]).max(0.0);
            }
        } else {
            for c in 0..CH {
                to[c] = mad::<F>(x[c], scale[c], to[c]);
            }
        }
    }
}

/// Mixes each channel with its neighbours, once for every part, then the
/// channels with each other. With several parts the bands multiply.
struct Conv {
    near: Vec<Vec<f32>>,
    mix: Mat,
    skip: usize,
}

impl Conv {
    fn new(r: &mut Reader, parts: usize, skip: usize) -> Conv {
        Conv { near: (0..parts).map(|_| r.take(3 * CH)).collect(), mix: Mat::new(r, CH, CH), skip }
    }

    fn run(&self, x: &[f32]) -> Vec<f32> {
        let rows = x.len() / CH;
        let n = self.near.len();
        let mut mid = vec![0.0; rows.div_ceil(self.skip) * n * CH];
        for (i, to) in mid.as_chunks_mut::<CH>().0.iter_mut().enumerate() {
            let (at, w) = (i / n * self.skip, &self.near[i % n]);
            for (k, w) in w.as_chunks::<CH>().0.iter().enumerate() {
                let Some(from) = (at + k).checked_sub(1).filter(|f| *f < rows) else { continue };
                blend(&x[from * CH..][..CH], w, None, to);
            }
        }
        let mut out = vec![0.0; mid.len()];
        times(&self.mix, &mid, &mut out);
        relu(&mut out);
        out
    }
}

busy! {
    /// The first look at the spectrum: three bands by the last three steps.
    fn look(x: [&[f32]; 3], w: &[f32], each: usize, out: &mut [f32], from: usize, chans: usize) {
        let rows = out.len() / chans;
        for (t, x) in x.iter().enumerate() {
            for k in 0..3 {
                let w = &w[(3 * t + k) * each..][..each];
                for f in 1usize.saturating_sub(k)..rows.min(rows + 1 - k) {
                    let (v, row) = (x[f + k - 1], &mut out[f * chans + from..][..each]);
                    for i in 0..each {
                        row[i] = mad::<F>(v, w[i], row[i]);
                    }
                }
            }
        }
    }
}

// ---- the network ----

struct Skip(Vec<f32>, Vec<f32>);

impl Skip {
    /// Scales what the first half saw and adds it to what the second half has.
    fn add(&self, seen: &[f32], to: &mut [f32]) {
        for (s, to) in seen.as_chunks::<CH>().0.iter().zip(to.as_chunks_mut::<CH>().0) {
            blend(s, &self.0, Some(&self.1), to);
        }
    }
}

pub type Spec = Vec<[f32; 2]>;

struct Net {
    all0: (Vec<f32>, Vec<f32>),
    all: [Conv; 3],
    all_dual: [Dual; 2],
    low0: [Vec<f32>; 2],
    low0_mix: Mat,
    low1: Conv,
    low_dual: [Dual; 2],
    low_sum: Groups,
    all_sum: Groups,
    core_in: Groups,
    core: Gru,
    core_out: Groups,

    gain_in: Groups,
    gain: [Gru; 2],
    gain_out: Groups,
    gain_wide: Groups,
    skips: [Skip; 4],
    grow: [Conv; 3],
    last: (Vec<f32>, f32),

    fix_in: Groups,
    fix: [Gru; 2],
    fix_skip: Groups,
    fix_near: [Vec<f32>; 2],
    fix_mix: Mat,
    fix_out: Groups,

    // What it remembers from step to step.
    loud: Vec<f32>,
    power: Vec<f32>,
    seen_all: Vec<Vec<f32>>,
    seen_low: Vec<[Vec<f32>; 2]>,
    seen_near: Vec<Vec<f32>>,
    know: [Vec<f32>; 5],
    raw: Vec<Spec>,
    clean: Vec<Spec>,
    taps: Vec<Spec>,
}

/// Puts the newest last and drops the oldest.
fn shift<T>(v: &mut Vec<T>, new: T) -> T {
    v.push(new);
    v.remove(0)
}

impl Net {
    fn new() -> Net {
        let r = &mut Reader(WEIGHTS.as_chunks::<2>().0.iter());
        let zero = || vec![[0.0; 2]; BANDS];
        let grow = |r: &mut Reader, n| (Skip(r.take(CH), r.take(CH)), Conv::new(r, n, 1));
        // The order is that of the file.
        let all0 = (r.take(9 * CH), r.take(CH));
        let all = [3, 2, 2].map(|s| Conv::new(r, 1, s));
        let all_dual = [40; 2].map(|n| Dual::new(r, n));
        let low0 = [r.take(9 * CH / 2), r.take(9 * CH / 2)];
        let low0_mix = Mat::new(r, CH, CH);
        let low1 = Conv::new(r, 1, 2);
        let low_dual = [48; 2].map(|n| Dual::new(r, n));
        let low_sum = Groups::new(r, 32, 96, 16);
        let all_sum = Groups::new(r, 32, 80, 16);
        let core_in = Groups::new(r, 16, 64, 16);
        let core = Gru::new(r, 256);
        let core_out = Groups::new(r, 16, 16, 32);
        let gain_in = Groups::new(r, 16, 32, 16);
        let gain = [Gru::new(r, 256), Gru::new(r, 256)];
        let gain_out = Groups::new(r, 16, 16, 32);
        let gain_wide = Groups::new(r, 32, 16, 80);
        let (s3, g3) = grow(r, 2);
        let (s2, g2) = grow(r, 2);
        let (s1, g1) = grow(r, 3);
        let s0 = Skip(r.take(CH), r.take(CH));
        let last = (r.take(3 * CH), r.take(1)[0]);
        let fix_in = Groups::new(r, 8, 64, 32);
        let fix = [Gru::new(r, 256), Gru::new(r, 256)];
        let fix_skip = Groups::new(r, 16, 32, 16);
        let fix_near = [r.take(5 * 32 * 5), r.take(5 * 32 * 5)];
        let fix_mix = Mat::new(r, 10, 10);
        let fix_out = Groups::new(r, 16, 16, 60);
        let loud = r.take(BANDS);
        let power = r.take(LOW).into_iter().map(|v| v / 1024.0).collect();
        assert!(r.0.next().is_none(), "weights are too long");
        Net {
            all0,
            all,
            all_dual,
            low0,
            low0_mix,
            low1,
            low_dual,
            low_sum,
            all_sum,
            core_in,
            core,
            core_out,
            gain_in,
            gain,
            gain_out,
            gain_wide,
            skips: [s3, s2, s1, s0],
            grow: [g3, g2, g1],
            last,
            fix_in,
            fix,
            fix_skip,
            fix_near,
            fix_mix,
            fix_out,
            loud,
            power,
            seen_all: vec![vec![0.0; BANDS]; 3],
            seen_low: vec![[vec![0.0; LOW], vec![0.0; LOW]]; 3],
            seen_near: vec![vec![0.0; LOW * CH]; 5],
            know: std::array::from_fn(|_| vec![0.0; 256]),
            raw: vec![zero(); 3],
            clean: vec![zero(); 5],
            taps: vec![vec![[0.0; 2]; LOW * 5]; 3],
        }
    }

    /// Takes one spectrum and gives back the clean one of four steps before.
    fn run(&mut self, spec: Spec) -> Spec {
        // How loud each band is against how loud it usually is.
        let size = |s: &[f32; 2]| (s[0] * s[0] + s[1] * s[1]).sqrt();
        let mut all = vec![0.0; BANDS];
        for ((o, s), l) in all.iter_mut().zip(&spec).zip(&mut self.loud) {
            let db = 10.0 * (size(s) + 1e-10).log10();
            *l = *l * 0.98 + db * 0.02;
            *o = (db - *l) / 40.0;
        }
        let mut low = [vec![0.0; LOW], vec![0.0; LOW]];
        for (i, (s, p)) in spec.iter().zip(&mut self.power).enumerate() {
            *p = *p * 0.98 + size(s) * 0.02;
            let k = 1.0 / (*p + 1e-12).sqrt();
            (low[0][i], low[1][i]) = (s[0] * k, s[1] * k);
        }
        shift(&mut self.seen_all, all);
        shift(&mut self.seen_low, low);

        // First half: boil it down to 512 numbers.
        let mut a0: Vec<f32> = self.all0.1.repeat(STEP);
        look(std::array::from_fn(|t| &self.seen_all[t][..]), &self.all0.0, CH, &mut a0, 0, CH);
        relu(&mut a0);
        let a1 = self.all[0].run(&a0);
        let a2 = self.all[1].run(&a1);
        let a3 = self.all[2].run(&a2);
        let mut deep = a3.clone();
        self.all_dual.iter_mut().for_each(|d| d.run(&mut deep));
        let mut mid = vec![0.0; LOW * CH];
        for (k, w) in self.low0.iter().enumerate() {
            look(std::array::from_fn(|t| &self.seen_low[t][k][..]), w, CH / 2, &mut mid, k * CH / 2, CH);
        }
        let mut l0 = vec![0.0; LOW * CH];
        times(&self.low0_mix, &mid, &mut l0);
        relu(&mut l0);
        let mut l1 = self.low1.run(&l0);
        self.low_dual.iter_mut().for_each(|d| d.run(&mut l1));
        let mut sum = self.all_sum.run(&deep);
        sum.extend(self.low_sum.run(&l1));
        relu(&mut sum);
        let [k0, k1, k2, k3, k4] = &mut self.know;
        let mut v = self.core_in.run(&sum);
        relu(&mut v);
        self.core.step(&v, k0);
        let mut core = self.core_out.run(k0);
        relu(&mut core);

        // Second half: how much of each band to keep.
        let mut v = self.gain_in.run(&core);
        relu(&mut v);
        self.gain[0].step(&v, k1);
        self.gain[1].step(k1, k2);
        let mut v = self.gain_out.run(k2);
        relu(&mut v);
        let mut v = self.gain_wide.run(&v);
        relu(&mut v);
        for ((skip, grow), seen) in self.skips.iter().zip(&self.grow).zip([&a3, &a2, &a1]) {
            skip.add(seen, &mut v);
            v = grow.run(&v);
        }
        self.skips[3].add(&a0, &mut v);
        let mut keep = vec![0.0; BANDS];
        for (f, o) in keep[..STEP].iter_mut().enumerate() {
            let mut s = self.last.1;
            for (k, w) in self.last.0.as_chunks::<CH>().0.iter().enumerate() {
                if let Some(f) = (f + k).checked_sub(1).filter(|f| *f < STEP) {
                    s += v[f * CH..][..CH].iter().zip(w).map(|(a, b)| a * b).sum::<f32>();
                }
            }
            *o = sigmoid::<false>(s);
        }
        keep[STEP] = keep[STEP - 2];

        // And how to mix the last five spectra in the low bands.
        let mut v = self.fix_in.run(&core);
        relu(&mut v);
        self.fix[0].step(&v, k3);
        self.fix[1].step(k3, k4);
        let mut v = self.fix_skip.run(&core);
        v.iter_mut().zip(k4).for_each(|(v, k)| *v += *k);
        let out = self.fix_out.run(&v);
        shift(&mut self.seen_near, l0);
        let mut near = vec![0.0; LOW * 10];
        for (t, x) in self.seen_near.iter().enumerate() {
            for (x, o) in x.as_chunks::<CH>().0.iter().zip(near.as_chunks_mut::<10>().0) {
                for g in 0..2 {
                    let w = &self.fix_near[g][t * 160..][..160];
                    for (x, w) in x[g * 32..][..32].iter().zip(w.as_chunks::<5>().0) {
                        for k in 0..5 {
                            o[g * 5 + k] += x * w[k];
                        }
                    }
                }
            }
        }
        let mut v = vec![0.0; LOW * 10];
        times(&self.fix_mix, &near, &mut v);
        let taps = v.iter().zip(&out).map(|(a, b)| a.max(0.0) + tanh::<false>(*b)).collect::<Vec<_>>();
        shift(&mut self.taps, taps.as_chunks::<2>().0.iter().map(|t| [t[0], t[1]]).collect());

        shift(&mut self.raw, spec);
        let clean = self.raw[0].iter().zip(&keep).map(|(s, k)| [s[0] * k, s[1] * k]).collect();
        shift(&mut self.clean, clean);
        let mut out = self.clean[2].clone();
        for (f, (o, taps)) in out.iter_mut().zip(self.taps[0].as_chunks::<5>().0).enumerate() {
            *o = [0.0; 2];
            for (s, t) in self.clean.iter().zip(taps) {
                o[0] += s[f][0] * t[0] - s[f][1] * t[1];
                o[1] += s[f][0] * t[1] + s[f][1] * t[0];
            }
        }
        out
    }
}

// ---- spectra ----

/// A Fourier transform of 960 samples, done as one of 480 pairs.
pub struct Fft {
    turns: Vec<[f32; 2]>,
}

pub fn mul(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
}

impl Fft {
    pub fn new() -> Fft {
        let at = |i| -2.0 * std::f64::consts::PI * i as f64 / 960.0;
        Fft { turns: (0..960).map(|i| [at(i).cos() as f32, at(i).sin() as f32]).collect() }
    }

    /// Splits by 5, 3 and then 2, as 480 is 5 * 3 * 2^5.
    fn go(&self, x: &[[f32; 2]], gap: usize, out: &mut [[f32; 2]]) {
        let n = out.len();
        if n == 1 {
            out[0] = x[0];
            return;
        }
        let p = [5, 3, 2].into_iter().find(|p| n.is_multiple_of(*p)).unwrap_or(n);
        let m = n / p;
        for k in 0..p {
            self.go(&x[k * gap..], gap * p, &mut out[k * m..][..m]);
        }
        let step = 960 / n;
        for i in 0..m {
            let part: [[f32; 2]; 5] =
                std::array::from_fn(|k| if k < p { mul(out[k * m + i], self.turns[k * i * step]) } else { [0.0; 2] });
            for j in 0..p {
                let mut s = part[0];
                for (k, v) in part.iter().enumerate().take(p).skip(1) {
                    let v = mul(*v, self.turns[k * j * m * step % 960]);
                    s = [s[0] + v[0], s[1] + v[1]];
                }
                out[j * m + i] = s;
            }
        }
    }

    pub fn forth(&self, x: &[f32]) -> Spec {
        let pairs: Spec = x.as_chunks::<2>().0.iter().map(|p| [p[0], p[1]]).collect();
        let mut z = vec![[0.0; 2]; 480];
        self.go(&pairs, 1, &mut z);
        (0..BANDS)
            .map(|k| {
                let (a, b) = (z[k % 480], z[(480 - k) % 480]);
                let even = [(a[0] + b[0]) / 2.0, (a[1] - b[1]) / 2.0];
                let odd = mul([(a[1] + b[1]) / 2.0, (b[0] - a[0]) / 2.0], self.turns[k]);
                [even[0] + odd[0], even[1] + odd[1]]
            })
            .collect()
    }

    pub fn back(&self, s: &[[f32; 2]]) -> Vec<f32> {
        // Swapping the halves of the pairs turns the transform around.
        let pairs: Spec = (0..480)
            .map(|k| {
                let (a, b) = (s[k], [s[480 - k][0], -s[480 - k][1]]);
                let even = [a[0] + b[0], a[1] + b[1]];
                let t = self.turns[k];
                let odd = mul([a[0] - b[0], a[1] - b[1]], [t[0], -t[1]]);
                let z = [even[0] - odd[1], even[1] + odd[0]];
                [z[1], z[0]]
            })
            .collect();
        let mut z = vec![[0.0; 2]; 480];
        self.go(&pairs, 1, &mut z);
        z.into_iter().flat_map(|p| [p[1] / 960.0, p[0] / 960.0]).collect()
    }
}

pub struct Denoiser {
    net: Box<Net>,
    fft: Fft,
    window: Vec<f32>,
    before: [f32; STEP],
    rest: Vec<f32>,
    /// The last spectra as they came in, from the one that comes out now.
    past: VecDeque<Spec>,
    /// Steps of silence so far. The network sleeps once nothing is left in it.
    quiet: u32,
}

impl Denoiser {
    pub fn new() -> Denoiser {
        let rise = |i: usize| (PI * (i as f32 + 0.5) / 960.0).sin();
        Denoiser {
            net: Box::new(Net::new()),
            fft: Fft::new(),
            window: (0..960).map(|i| (PI / 2.0 * rise(i) * rise(i)).sin()).collect(),
            before: [0.0; STEP],
            rest: vec![0.0; STEP],
            past: vec![vec![[0.0; 2]; BANDS]; DELAY / STEP - 1].into(),
            quiet: 0,
        }
    }

    /// Replaces a step of sound with the clean sound of 50 ms before. `strength` goes
    /// up to 100, which leaves nothing of the noise. Half of it makes noise 12 dB
    /// quieter.
    pub fn run(&mut self, x: &mut [f32; STEP], strength: i32) {
        self.quiet = if x.iter().all(|v| v.abs() < 1e-6) { self.quiet.saturating_add(1) } else { 0 };
        if self.quiet > 10 {
            return x.fill(0.0);
        }
        let both: Vec<f32> = self.before.iter().chain(x.iter()).zip(&self.window).map(|(v, w)| v * w).collect();
        self.before = *x;
        let mut spec = self.fft.forth(&both);
        spec.iter_mut().flatten().for_each(|v| *v /= 960.0);
        self.past.push_back(spec.clone());
        let mut clean = self.net.run(spec);
        let left = (1.0 - strength.clamp(0, 100) as f32 / 100.0).powi(2);
        for (c, was) in clean.iter_mut().zip(self.past.pop_front().unwrap_or_default()) {
            *c = [c[0] + (was[0] - c[0]) * left, c[1] + (was[1] - c[1]) * left];
        }
        let y = self.fft.back(&clean);
        for i in 0..STEP {
            x[i] = y[i] * 960.0 * self.window[i] + self.rest[i];
            self.rest[i] = y[STEP + i] * 960.0 * self.window[STEP + i];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt()
    }

    /// Something like speech: pulses through three resonances that move from vowel
    /// to vowel, four syllables a second.
    fn voice(n: usize) -> Vec<f32> {
        const VOWELS: [[f32; 3]; 4] =
            [[730.0, 1090.0, 2440.0], [270.0, 2290.0, 3010.0], [300.0, 870.0, 2240.0], [530.0, 1840.0, 2480.0]];
        let (mut phase, mut old, mut air) = (0.0, [[0.0f32; 2]; 3], 0.0);
        let one = |i: usize| {
            let t = i as f32 / 48000.0;
            phase += (120.0 + 25.0 * (t * 5.0).sin()) / 48000.0;
            let pulse = if phase >= 1.0 { 1.0 } else { 0.0 };
            phase -= pulse;
            air = air * 0.97 + pulse;
            let mut sum = 0.0;
            let (now, part) = ((t * 4.0) as usize, (t * 4.0).fract());
            for (f, o) in old.iter_mut().enumerate() {
                let (a, b) = (VOWELS[now % 4][f], VOWELS[(now + 1) % 4][f]);
                let hz = a + (b - a) * part;
                let r = (-PI * (60.0 + 40.0 * f as f32) / 48000.0).exp();
                let y = air * (1.0 - r) + 2.0 * r * (2.0 * PI * hz / 48000.0).cos() * o[0] - r * r * o[1];
                *o = [y, o[0]];
                sum += y;
            }
            sum * 0.02 * (part * PI).sin()
        };
        (0..n).map(one).collect()
    }

    /// White noise, the same every time.
    fn hiss(n: usize, loud: f32) -> Vec<f32> {
        let mut s = 1u32;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s as f32 / u32::MAX as f32 * 2.0 - 1.0
        };
        (0..n).map(|_| next() * loud).collect()
    }

    fn run(x: &[f32], strength: i32) -> Vec<f32> {
        let mut d = Denoiser::new();
        let mut out = vec![];
        for step in x.as_chunks::<STEP>().0 {
            let mut s = *step;
            d.run(&mut s, strength);
            out.extend(s);
        }
        out
    }

    #[test]
    fn noise_goes_and_a_voice_stays() {
        let n = 60000;
        let out = run(&hiss(n, 0.05), 100);
        let (was, is) = (rms(&hiss(n, 0.05)[n / 2..]), rms(&out[n / 2..]));
        assert!(is < was / 10.0, "noise from {was} to {is}");
        let v = voice(n);
        let out = run(&v, 100);
        // Compared with the input at the time it was said.
        let (a, b) = (&v[n / 2..n - DELAY], &out[n / 2 + DELAY..]);
        let same = a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>() / (rms(a) * rms(b) * a.len() as f32);
        assert!(same > 0.9, "like the input: {same}");
        assert!(rms(b) > rms(a) * 0.6, "from {} to {}", rms(a), rms(b));
    }

    #[test]
    fn less_strength_leaves_some_of_the_noise() {
        let n = 48000;
        let x = hiss(n, 0.05);
        let part = |s| rms(&run(&x, s)[n / 2..]) / rms(&x[n / 2..]);
        let (most, half) = (part(80), part(50));
        assert!(most < 0.1 && (0.2..0.3).contains(&half), "{most} {half}");
        // Without any, everything comes out as it went in, only later.
        let (out, late) = (run(&x, 0), &x[DELAY..n - DELAY]);
        let off = out[2 * DELAY..].iter().zip(late).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(off < 1e-3, "{off}");
    }
}
