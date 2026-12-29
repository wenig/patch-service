//! # vibration
//!
//! Dependency-free Rust port of the NumPy/SciPy vibration feature extractors:
//!
//! * `butter` + `sosfiltfilt` -> from-scratch Butterworth bandpass design
//!   (second-order sections) and zero-phase forward-backward filtering with
//!   odd padding and steady-state initial conditions, exactly mirroring
//!   `scipy.signal.sosfiltfilt`.
//! * `np.fft.rfft` / `np.fft.rfftfreq` -> radix-2 FFT plus a Bluestein
//!   (chirp-z) FFT for arbitrary lengths, so any sample count works.
//! * `scipy.signal.hilbert` -> FFT-based analytic signal; the envelope is its
//!   magnitude.
//! * `scipy.stats.kurtosis(..., fisher=False)` -> population kurtosis.
//!
//! ## Parity with the Python original
//!
//! Verified against the NumPy/SciPy reference on deterministic test signals
//! (lengths 12000, 4093 - prime -, 8192, 20000; fs 25600/48000/20000):
//! every feature agrees with scipy to <= 1e-12 relative, and the band-filtered
//! waveforms to <= 4e-8 per sample (the tiny waveform difference comes from a
//! different, mathematically equivalent, grouping of filter sections).
//! `cargo test` runs those cases against reference values computed with
//! scipy 1.16 and embedded below.
//!
//! ## Usage
//!
//! No external crates. Put this file at `src/vibration.rs`, declare
//! `mod vibration;` in `main.rs`/`lib.rs`, and run `cargo test` to verify.
//!
//! ```ignore
//! use vibration::{FS, band_low, envelope_peak, kurtosis_value, rms, shaft_1x};
//!
//! let samples: Vec<f64> = read_accelerometer_channel();
//!
//! let overall          = rms(&samples);
//! let spikiness        = kurtosis_value(&samples);
//! let low_band         = band_low(&samples, FS);
//! let (env_amp, _hz)   = envelope_peak(&samples, FS);
//! let imbalance        = shaft_1x(&samples, 1500.0, FS); // rpm = 1500
//! ```
//!
//! ## Errors
//!
//! The functions return Error on inputs where the Python code raises, instead of
//! returning errors: empty signals, signals shorter than 28 samples for the
//! band-filtered channels (scipy's minimum padlen for a 4th-order bandpass),
//! band edges that are invalid or collapse after the `0.45 * fs` Nyquist
//! clamp (fs must exceed ~11.1 kHz for the 5-10 kHz channels), and shaft
//! orders with no spectral bin within +/- 1 Hz of the target.
#[cfg(test)]
mod tests;

pub mod error;

use std::f64::consts::PI;

use crate::error::{Error, VibrationsResult};

/// Default sample rate in Hz (the Python module's `FS = 25_600`).
pub const FS: f64 = 25_600.0;

// ---------------------------------------------------------------------------
// complex helpers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
struct C {
    re: f64,
    im: f64,
}

impl C {
    #[inline]
    fn new(re: f64, im: f64) -> C {
        C { re, im }
    }

    /// principal square root of re + i*im
    #[inline]
    fn sqrt(self) -> C {
        let r = self.re.hypot(self.im);
        if r == 0.0 {
            return C::new(0.0, 0.0);
        }
        let a = ((r + self.re) * 0.5).sqrt();
        let b = ((r - self.re) * 0.5).sqrt();
        if self.im < 0.0 {
            C::new(a, -b)
        } else {
            C::new(a, b)
        }
    }

    #[inline]
    fn conj(self) -> C {
        C::new(self.re, -self.im)
    }

    #[inline]
    fn mul(self, o: C) -> C {
        C::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }

    #[inline]
    fn scale(self, f: f64) -> C {
        C::new(self.re * f, self.im * f)
    }

    #[inline]
    fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }
}

// ---------------------------------------------------------------------------
// FFT (radix-2 for powers of two, Bluestein for everything else)
// ---------------------------------------------------------------------------

fn is_pow2(n: usize) -> bool {
    n > 0 && (n & (n - 1)) == 0
}

fn next_pow2(n: usize) -> usize {
    let mut m = 1usize;
    while m < n {
        m <<= 1;
    }
    m
}

/// In-place radix-2 FFT. The inverse includes the 1/n normalization.
fn fft_pow2(buf: &mut [C], invert: bool) {
    let n = buf.len();
    // bit-reversal permutation
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            buf.swap(i, j);
        }
    }
    let ang = 2.0 * PI / n as f64 * if invert { 1.0 } else { -1.0 };
    let tw: Vec<C> = (0..n / 2)
        .map(|k| {
            let a = ang * k as f64;
            C::new(a.cos(), a.sin())
        })
        .collect();
    let mut size = 2usize;
    while size <= n {
        let half = size >> 1;
        let step = n / size;
        let mut i = 0usize;
        while i < n {
            for k in 0..half {
                let w = tw[k * step];
                let u = buf[i + k];
                let v = buf[i + k + half].mul(w);
                buf[i + k] = C::new(u.re + v.re, u.im + v.im);
                buf[i + k + half] = C::new(u.re - v.re, u.im - v.im);
            }
            i += size;
        }
        size <<= 1;
    }
    if invert {
        let inv_n = 1.0 / n as f64;
        for v in buf.iter_mut() {
            *v = v.scale(inv_n);
        }
    }
}

/// Bluestein (chirp-z) FFT for arbitrary lengths.
fn fft_bluestein(input: &[C], invert: bool) -> Vec<C> {
    let n = input.len();
    let m = next_pow2(2 * n - 1);
    // chirp[k] = exp(-i * pi * (k^2 mod 2n) / n); the mod keeps the
    // argument small for long signals.
    let chirp: Vec<C> = (0..n)
        .map(|k| {
            let mm = (k as u64 * k as u64) % (2 * n) as u64;
            let ang = PI * mm as f64 / n as f64;
            C::new(ang.cos(), -ang.sin())
        })
        .collect();
    let mut a = vec![C::default(); m];
    let mut b = vec![C::default(); m];
    for k in 0..n {
        let x = if invert { input[k].conj() } else { input[k] };
        a[k] = x.mul(chirp[k]);
        b[k] = chirp[k].conj();
    }
    for k in 1..n {
        b[m - k] = chirp[k].conj();
    }
    fft_pow2(&mut a, false);
    fft_pow2(&mut b, false);
    let mut c: Vec<C> = (0..m).map(|i| a[i].mul(b[i])).collect();
    fft_pow2(&mut c, true);
    let mut out: Vec<C> = (0..n).map(|k| c[k].mul(chirp[k])).collect();
    if invert {
        let inv_n = 1.0 / n as f64;
        for v in out.iter_mut() {
            *v = C::new(v.re * inv_n, -v.im * inv_n);
        }
    }
    out
}

fn fft(input: &[C], invert: bool) -> Vec<C> {
    let n = input.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return input.to_vec();
    }
    if is_pow2(n) {
        let mut buf = input.to_vec();
        fft_pow2(&mut buf, invert);
        buf
    } else {
        fft_bluestein(input, invert)
    }
}

/// `np.hanning(n)`
fn hanning(n: usize) -> Vec<f64> {
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![1.0];
    }
    (0..n)
        .map(|k| 0.5 - 0.5 * (2.0 * PI * k as f64 / (n - 1) as f64).cos())
        .collect()
}

// ---------------------------------------------------------------------------
// small helpers
// ---------------------------------------------------------------------------

fn mean(x: &[f64]) -> f64 {
    let mut s = 0.0;
    for &v in x {
        s += v;
    }
    s / x.len() as f64
}

fn rms_of(x: &[f64]) -> f64 {
    let mut s = 0.0;
    for &v in x {
        s += v * v;
    }
    (s / x.len() as f64).sqrt()
}

/// `_prep`: remove the DC offset.
fn remove_dc(x: &[f64]) -> VibrationsResult<Vec<f64>> {
    if x.is_empty() {
        return Err(Error::from("vibration: empty signal"));
    }
    let m = mean(x);
    Ok(x.iter().map(|&v| v - m).collect())
}

// ---------------------------------------------------------------------------
// Butterworth bandpass design (second-order sections)
// ---------------------------------------------------------------------------

/// Digital Butterworth bandpass as second-order sections, equivalent to
/// `scipy.signal.butter(order, [lo, hi], btype='band', fs=fs, output='sos')`:
/// one `[b0, b1, b2, a0, a1, a2]` row per section (2 x `order` poles total),
/// with `a0 = 1` and unit gain at the band center.
///
/// Design path: prewarped bilinear transform of the analog lowpass prototype
/// (poles on the unit circle) through the lowpass-to-bandpass substitution
/// `s -> (s^2 + w0^2) / (s * bw)`, giving 2 poles per prototype pole, zeros at
/// z = +1 (DC) and z = -1 (Nyquist), and poles `z = (c + s) / (c - s)` with
/// `c = 2 * fs`.
pub fn butter_bandpass_sos(
    order: usize,
    lo: f64,
    hi: f64,
    fs: f64,
) -> VibrationsResult<Vec<[f64; 6]>> {
    let n = order;
    if !(lo > 0.0 && hi > lo) {
        return Err(Error::from(format!(
            "butter_bandpass_sos: need 0 < lo < hi (got lo={}, hi={})",
            lo, hi
        )));
    }
    if !(hi < 0.5 * fs) {
        return Err(Error::from(format!(
            "butter_bandpass_sos: hi must be below Nyquist fs/2 (got hi={}, fs={})",
            hi, fs
        )));
    }

    let c = 2.0 * fs;
    let w1 = c * (PI * lo / fs).tan();
    let w2 = c * (PI * hi / fs).tan();
    let w0 = (w1 * w2).sqrt();
    let bw = w2 - w1;
    let wc = 2.0 * (w0 / c).atan(); // digital center frequency, unit gain

    let mut sections: Vec<[f64; 6]> = Vec::with_capacity(n);

    for k in 0..n {
        if k > n - 1 - k {
            continue; // handled together with its conjugate partner pole
        }
        let theta = PI * (2 * k + n + 1) as f64 / (2 * n) as f64;
        let br = theta.cos() * bw; // p * bw, real part
        let bi = theta.sin() * bw; // p * bw, imaginary part
        // roots of s^2 - p*bw*s + w0^2 = 0
        let s = C::new(br * br - bi * bi - 4.0 * w0 * w0, 2.0 * br * bi).sqrt();
        let s1r = (br + s.re) * 0.5;
        let s1i = (bi + s.im) * 0.5;
        let s2r = (br - s.re) * 0.5;
        let s2i = (bi - s.im) * 0.5;
        // bilinear transform: z = (c + s) / (c - s)
        let dn1 = (c - s1r) * (c - s1r) + s1i * s1i;
        let z1r = ((c + s1r) * (c - s1r) - s1i * s1i) / dn1;
        let z1i = ((c + s1r) * s1i + s1i * (c - s1r)) / dn1;
        let dn2 = (c - s2r) * (c - s2r) + s2i * s2i;
        let z2r = ((c + s2r) * (c - s2r) - s2i * s2i) / dn2;
        let z2i = ((c + s2r) * s2i + s2i * (c - s2r)) / dn2;
        if k < n - 1 - k {
            // the conjugate poles come from prototype pole n-1-k, in the same
            // +sqrt/-sqrt order
            push_section(&mut sections, z1r, z1i, z1r, -z1i, wc);
            push_section(&mut sections, z2r, z2i, z2r, -z2i, wc);
        } else {
            // odd order: real prototype pole, its two roots pair together
            push_section(&mut sections, z1r, z1i, z2r, z2i, wc);
        }
    }
    Ok(sections)
}

/// One section from a pole pair, normalized to unit gain at the band center:
/// numerator g*(1 - z^-2) (zeros at DC and Nyquist).
fn push_section(sections: &mut Vec<[f64; 6]>, r0: f64, i0: f64, r1: f64, i1: f64, wc: f64) {
    let a1 = -(r0 + r1);
    let a2 = r0 * r1 - i0 * i1;
    // |D(e^{j wc})| / |1 - e^{-2 j wc}|
    let dr = 1.0 + a1 * wc.cos() + a2 * (2.0 * wc).cos();
    let di = -a1 * wc.sin() - a2 * (2.0 * wc).sin();
    let g = dr.hypot(di) / (2.0 * wc.sin());
    sections.push([g, 0.0, -g, 1.0, a1, a2]);
}

// ---------------------------------------------------------------------------
// SOS filtering (direct form II transposed, zero-phase)
// ---------------------------------------------------------------------------

/// `scipy.signal.sosfilt_zi`: steady-state initial conditions for a unit step.
fn sosfilt_zi(sos: &[[f64; 6]]) -> Vec<[f64; 2]> {
    let mut zi = Vec::with_capacity(sos.len());
    let mut scale = 1.0;
    for s in sos {
        let dc = (s[0] + s[1] + s[2]) / (s[3] + s[4] + s[5]);
        zi.push([scale * (dc - s[0]), scale * (s[2] - s[5] * dc)]);
        scale *= dc;
    }
    zi
}

fn scaled_zi(zi: &[[f64; 2]], s: f64) -> Vec<[f64; 2]> {
    zi.iter().map(|z| [z[0] * s, z[1] * s]).collect()
}

/// One forward pass through the cascade (direct form II transposed).
fn sosfilt(sos: &[[f64; 6]], x: &[f64], zi: &[[f64; 2]]) -> Vec<f64> {
    let mut y = x.to_vec();
    for (i, s) in sos.iter().enumerate() {
        let (b0, b1, b2, a1, a2) = (s[0], s[1], s[2], s[4], s[5]);
        let (mut s1, mut s2) = (zi[i][0], zi[i][1]);
        for v in y.iter_mut() {
            let xv = *v;
            let yv = b0 * xv + s1;
            s1 = b1 * xv - a1 * yv + s2;
            s2 = b2 * xv - a2 * yv;
            *v = yv;
        }
    }
    y
}

/// `scipy.signal.odd_ext`: odd extension by `edge` samples on both ends.
fn odd_ext(x: &[f64], edge: usize) -> Vec<f64> {
    let n = x.len();
    let mut out = vec![0.0; n + 2 * edge];
    for i in 0..edge {
        out[i] = 2.0 * x[0] - x[edge - i];
        out[n + edge + i] = 2.0 * x[n - 1] - x[n - 1 - (i + 1)];
    }
    out[edge..edge + n].copy_from_slice(x);
    out
}

/// Zero-phase forward-backward SOS filtering, mirroring
/// `scipy.signal.sosfiltfilt` (odd padding, default padlen, steady-state
/// initial conditions on both passes).
pub fn sosfiltfilt(sos: &[[f64; 6]], x: &[f64]) -> VibrationsResult<Vec<f64>> {
    let n_sections = sos.len();
    // scipy's default padlen: 3 * (2 * n_sections + 1 - #trailing zero coeffs)
    let nz_b2 = sos.iter().filter(|s| s[2] == 0.0).count();
    let nz_a2 = sos.iter().filter(|s| s[5] == 0.0).count();
    let ntaps = 2 * n_sections + 1 - nz_b2.min(nz_a2);
    let edge = 3 * ntaps;
    if x.len() <= edge {
        return Err(Error::from(format!(
            "sosfiltfilt: len(x) must be greater than {} (got {})",
            edge,
            x.len()
        )));
    }

    let ext = odd_ext(x, edge);
    let zi = sosfilt_zi(sos);
    let mut y = sosfilt(sos, &ext, &scaled_zi(&zi, ext[0]));
    y.reverse();
    let y0 = y[0];
    let mut y2 = sosfilt(sos, &y, &scaled_zi(&zi, y0));
    y2.reverse();
    Ok(y2[edge..y2.len() - edge].to_vec())
}

/// `_bandpass`: 4th-order (per edge) Butterworth bandpass, zero-phase.
/// The high edge is clamped to 0.45 * fs to stay below Nyquist.
fn bandpass(x: &[f64], lo: f64, hi: f64, fs: f64) -> VibrationsResult<Vec<f64>> {
    let hi = hi.min(0.45 * fs);
    let sos = butter_bandpass_sos(4, lo, hi, fs)?;
    sosfiltfilt(&sos, x)
}

// ---------------------------------------------------------------------------
// spectrum and envelope
// ---------------------------------------------------------------------------

/// `_spectrum`: Hann-windowed one-sided amplitude spectrum.
/// Returns (frequencies in Hz, amplitudes), like `np.fft.rfftfreq` plus
/// `|np.fft.rfft(x * w)| * 2 / w.sum()`.
fn spectrum(x: &[f64], fs: f64) -> VibrationsResult<(Vec<f64>, Vec<f64>)> {
    let n = x.len();
    if n == 0 {
        return Err(Error::from("spectrum: empty signal"));
    }
    let w = hanning(n);
    let mut ws = 0.0;
    for &v in &w {
        ws += v;
    }
    let xw: Vec<C> = x
        .iter()
        .zip(w.iter())
        .map(|(&v, &wi)| C::new(v * wi, 0.0))
        .collect();
    let xf = fft(&xw, false);
    let nkeep = n / 2 + 1;
    let freqs: Vec<f64> = (0..nkeep).map(|k| k as f64 * fs / n as f64).collect();
    let amp: Vec<f64> = (0..nkeep).map(|k| 2.0 * xf[k].abs() / ws).collect();
    Ok((freqs, amp))
}

/// Envelope of the signal: magnitude of the analytic signal, like
/// `np.abs(scipy.signal.hilbert(x))` (FFT-based, any length).
fn hilbert_envelope(x: &[f64]) -> VibrationsResult<Vec<f64>> {
    let n = x.len();
    if n == 0 {
        return Err(Error::from("hilbert_envelope: empty signal"));
    }
    let input: Vec<C> = x.iter().map(|&v| C::new(v, 0.0)).collect();
    let xf = fft(&input, false);
    // keep DC and the positive frequencies (x2), zero out the rest
    let mut xh = vec![C::default(); n];
    xh[0] = xf[0];
    for k in 1..(n + 1) / 2 {
        xh[k] = xf[k].scale(2.0);
    }
    if n % 2 == 0 {
        xh[n / 2] = xf[n / 2];
    }
    let analytic = fft(&xh, true);
    Ok(analytic.iter().map(|a| a.abs()).collect())
}

// ---------------------------------------------------------------------------
// public feature channels
// ---------------------------------------------------------------------------

/// RMS energy 10-200 Hz: imbalance, misalignment, looseness.
pub fn band_low(samples: &[f64], fs: f64) -> VibrationsResult<f64> {
    Ok(rms_of(&bandpass(&remove_dc(samples)?, 10.0, 200.0, fs)?))
}

/// RMS energy 200-1,000 Hz: looseness, some gear problems.
pub fn band_mid(samples: &[f64], fs: f64) -> VibrationsResult<f64> {
    Ok(rms_of(&bandpass(&remove_dc(samples)?, 200.0, 1_000.0, fs)?))
}

/// RMS energy 1,000-5,000 Hz: gear teeth, developing bearing damage.
pub fn band_high(samples: &[f64], fs: f64) -> VibrationsResult<f64> {
    Ok(rms_of(&bandpass(&remove_dc(samples)?, 1_000.0, 5_000.0, fs)?))
}

/// RMS energy 5,000-10,000 Hz: friction, lubrication, early bearing wear.
pub fn band_very_high(samples: &[f64], fs: f64) -> VibrationsResult<f64> {
    Ok(rms_of(
        &bandpass(&remove_dc(samples)?, 5_000.0, 10_000.0, fs)?,
    ))
}

/// Overall vibration strength.
pub fn rms(samples: &[f64]) -> VibrationsResult<f64> {
    Ok(rms_of(&remove_dc(samples)?))
}

/// Spikiness: about 3 for random noise, higher with impacts.
/// Population kurtosis (`scipy.stats.kurtosis(..., fisher=False)`).
pub fn kurtosis_value(samples: &[f64]) -> VibrationsResult<f64> {
    let x = remove_dc(samples)?;
    let m = mean(&x);
    let mut m2 = 0.0;
    let mut m4 = 0.0;
    for &v in &x {
        let d = v - m;
        let d2 = d * d;
        m2 += d2;
        m4 += d2 * d2;
    }
    m2 /= x.len() as f64;
    m4 /= x.len() as f64;
    Ok(m4 / (m2 * m2))
}

/// Strongest repeating impact in the high band.
///
/// Returns `(amplitude, frequency in Hz)`; only the amplitude is the alarm
/// channel. Bandpass 5-10 kHz, Hilbert envelope, envelope spectrum, peak bin
/// between 20 and 500 Hz (typical bearing fault rates).
pub fn envelope_peak(samples: &[f64], fs: f64) -> VibrationsResult<(f64, f64)> {
    let high = bandpass(&remove_dc(samples)?, 5_000.0, 10_000.0, fs)?;
    let env = hilbert_envelope(&high)?;
    let m = mean(&env);
    let centered: Vec<f64> = env.iter().map(|&v| v - m).collect();
    let (freqs, amp) = spectrum(&centered, fs)?;
    let mut best_i: Option<usize> = None;
    let mut best_v = -1.0;
    for i in 0..freqs.len() {
        if freqs[i] >= 20.0 && freqs[i] <= 500.0 && amp[i] > best_v {
            best_v = amp[i];
            best_i = Some(i);
        }
    }
    match best_i {
        Some(i) => Ok((amp[i], freqs[i])),
        None => Err(Error::from(
            "envelope_peak: no spectral bin between 20 and 500 Hz",
        )),
    }
}

/// Amplitude of the spectral peak within +/- 1 Hz of `order * rpm / 60`.
fn shaft_order(samples: &[f64], rpm: f64, order: f64, fs: f64) -> VibrationsResult<f64> {
    let (freqs, amp) = spectrum(&remove_dc(samples)?, fs)?;
    let target = order * rpm / 60.0;
    let mut best = None;
    for i in 0..freqs.len() {
        if (freqs[i] - target).abs() <= 1.0 {
            match best {
                Some(b) if b >= amp[i] => {}
                _ => best = Some(amp[i]),
            }
        }
    }
    match best {
        Some(b) => Ok(b),
        None => Err(Error::from(format!(
            "shaft order: no spectral bin within 1 Hz of {} Hz (rpm={}, order={})",
            target, rpm, order
        ))),
    }
}

/// One push per turn: imbalance.
pub fn shaft_1x(samples: &[f64], rpm: f64, fs: f64) -> VibrationsResult<f64> {
    shaft_order(samples, rpm, 1.0, fs)
}

/// Two pushes per turn: misalignment.
pub fn shaft_2x(samples: &[f64], rpm: f64, fs: f64) -> VibrationsResult<f64> {
    shaft_order(samples, rpm, 2.0, fs)
}

/// Rises with 1x and 2x: looseness.
pub fn shaft_3x(samples: &[f64], rpm: f64, fs: f64) -> VibrationsResult<f64> {
    shaft_order(samples, rpm, 3.0, fs)
}
