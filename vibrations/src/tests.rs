// ---------------------------------------------------------------------------
// tests: reference values computed with numpy 2.x / scipy 1.16.2
// ---------------------------------------------------------------------------

use super::*;

/// Deterministic test signal: shaft sines (25 / 50.5 Hz), gear mesh
/// (1210 Hz), bearing tones (6300 / 9123 Hz), periodic impacts every
/// 2137 samples, and a slow wobble. The same generator produced the
/// scipy reference values.
fn generate(n: usize, fs: f64) -> Vec<f64> {
    let mut x = vec![0.0; n];
    for i in 0..n {
        let t = i as f64 / fs;
        let mut v = 1.7 * (2.0 * PI * 25.0 * t).sin()
            + 0.9 * (2.0 * PI * 50.5 * t).sin()
            + 0.5 * (2.0 * PI * 1210.0 * t).sin()
            + 0.35 * (2.0 * PI * 6300.0 * t).sin()
            + 0.2 * (2.0 * PI * 9123.0 * t).sin();
        let ph = i % 2137;
        if ph < 400 {
            v += 0.8 * (-(ph as f64) / 60.0).exp();
        }
        v += 0.4 * (2.0 * PI * 7.3 * t + 2.0 * (2.0 * PI * 0.31 * t).sin()).sin();
        x[i] = v;
    }
    x
}

fn assert_close(name: &str, got: f64, want: f64) {
    let rel = (got - want).abs() / want.abs().max(1e-300);
    assert!(
        rel <= 1e-9,
        "{}: got {:.16e}, want {:.16e}, rel diff {:.3e}",
        name,
        got,
        want,
        rel
    );
}

#[test]
fn matches_scipy_reference() {
    // (n, fs, rpm) plus scipy reference values for
    // [rms, kurtosis, band_low, band_mid, band_high, band_very_high,
    //  env_amp, env_freq, shaft_1x, shaft_2x, shaft_3x]
    let cases: Vec<(usize, f64, f64, [f64; 11])> = vec![
        (
            12000,
            25600.0,
            1500.0,
            [
                1.474592385320621,
                2.293749553978102,
                1.3612651230392474,
                0.051446321320893516,
                0.3255791013230312,
                0.28366269772431424,
                0.00047681338292459376,
                192.0,
                1.6425094710686454,
                0.6378307903706006,
                0.008886184123901875,
            ],
        ),
        (
            4093, // prime length -> exercises the Bluestein FFT
            25600.0,
            1490.0,
            [
                1.4651860862730168,
                2.2662317996247605,
                1.3645981962283515,
                0.048115739211746576,
                0.32459311991381457,
                0.28384148701154416,
                0.00024750405469920427,
                193.8920107500611,
                1.7375159179566633,
                0.9320656471556532,
                0.03207466282444295,
            ],
        ),
        (
            8192,
            20000.0, // 0.45*fs = 9000 < 10000: exercises the Nyquist clamp
            3510.0,
            [
                1.469053486043029,
                2.2939887201211744,
                1.347076758244826,
                0.04697847798316821,
                0.3215126962171166,
                0.24834627804013865,
                0.0005524955296480795,
                56.15234375,
                0.015488457663176487,
                0.0006932561149759278,
                0.008056745683125985,
            ],
        ),
    ];

    for (n, fs, rpm, want) in cases {
        let x = generate(n, fs);
        let tag = format!("n={} fs={}", n, fs);
        assert_close(&format!("{} rms", tag), rms(&x).unwrap(), want[0]);
        assert_close(&format!("{} kurtosis", tag), kurtosis_value(&x).unwrap(), want[1]);
        assert_close(&format!("{} band_low", tag), band_low(&x, fs).unwrap(), want[2]);
        assert_close(&format!("{} band_mid", tag), band_mid(&x, fs).unwrap(), want[3]);
        assert_close(&format!("{} band_high", tag), band_high(&x, fs).unwrap(), want[4]);
        assert_close(
            &format!("{} band_very_high", tag),
            band_very_high(&x, fs).unwrap(),
            want[5],
        );
        let (ea, ef) = envelope_peak(&x, fs).unwrap();
        assert_close(&format!("{} env_amp", tag), ea, want[6]);
        assert_close(&format!("{} env_freq", tag), ef, want[7]);
        assert_close(
            &format!("{} shaft_1x", tag),
            shaft_1x(&x, rpm, fs).unwrap(),
            want[8],
        );
        assert_close(
            &format!("{} shaft_2x", tag),
            shaft_2x(&x, rpm, fs).unwrap(),
            want[9],
        );
        assert_close(
            &format!("{} shaft_3x", tag),
            shaft_3x(&x, rpm, fs).unwrap(),
            want[10],
        );
    }
}

#[test]
fn too_short_signal_errors_like_scipy() {
    let x = vec![0.25; 27]; // scipy requires len > 3 * (2*4 + 1) = 27
    let err = band_low(&x, FS).unwrap_err();
    assert!(
        err.to_string()
            .contains("sosfiltfilt: len(x) must be greater than 27"),
        "unexpected error: {err}"
    );
}

#[test]
fn empty_signal_errors() {
    assert!(rms(&[]).is_err());
    assert!(kurtosis_value(&[]).is_err());
    assert!(band_low(&[], FS).is_err());
    assert!(envelope_peak(&[], FS).is_err());
}

#[test]
fn invalid_band_edges_error() {
    assert!(butter_bandpass_sos(4, 0.0, 200.0, FS).is_err());
    assert!(butter_bandpass_sos(4, 200.0, 100.0, FS).is_err());
    assert!(butter_bandpass_sos(4, 10.0, 20_000.0, FS).is_err()); // above Nyquist
}
