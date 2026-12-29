# patch-service

## Channels per WAV window (1 s window, 50% overlap)

### General channels (any machine)
- **band_low**: RMS energy, 10-200 Hz (g)
- **band_mid**: RMS energy, 200-1,000 Hz (g)
- **band_high**: RMS energy, 1,000-5,000 Hz (g)
- **band_very_high**: RMS energy, 5,000-10,000 Hz (g)
- **rms**: overall vibration strength (g)
- **kurtosis**: spikiness of the signal (no unit)
- **envelope_peak**: strongest repeating impact, 20-500 Hz,
  from the envelope of the 5,000-10,000 Hz band (g)

### Shaft-speed channels (RPM needed, 1x = RPM / 60)
- **shaft_1x**: amplitude at 1x shaft speed (g)
- **shaft_2x**: amplitude at 2x shaft speed (g)
- **shaft_3x**: amplitude at 3x shaft speed (g)

```python
import numpy as np
from scipy.signal import butter, sosfiltfilt, hilbert
from scipy.stats import kurtosis

FS = 25_600  # sample rate in Hz


# ---------- helpers ----------

def _prep(samples: list[float]) -> np.ndarray:
    x = np.asarray(samples, dtype=float)
    return x - x.mean()                               # remove DC offset

def _bandpass(x: np.ndarray, lo: float, hi: float, fs: int) -> np.ndarray:
    hi = min(hi, 0.45 * fs)                           # stay below Nyquist
    sos = butter(4, [lo, hi], btype="band", fs=fs, output="sos")
    return sosfiltfilt(sos, x)

def _rms(x: np.ndarray) -> float:
    return float(np.sqrt(np.mean(x ** 2)))

def _spectrum(x: np.ndarray, fs: int) -> tuple[np.ndarray, np.ndarray]:
    w = np.hanning(len(x))
    amp = np.abs(np.fft.rfft(x * w)) * 2 / w.sum()
    freqs = np.fft.rfftfreq(len(x), 1 / fs)
    return freqs, amp


# ---------- general channels ----------

def band_low(samples: list[float], fs: int = FS) -> float:
    """RMS energy 10-200 Hz: imbalance, misalignment, looseness."""
    return _rms(_bandpass(_prep(samples), 10, 200, fs))

def band_mid(samples: list[float], fs: int = FS) -> float:
    """RMS energy 200-1,000 Hz: looseness, some gear problems."""
    return _rms(_bandpass(_prep(samples), 200, 1_000, fs))

def band_high(samples: list[float], fs: int = FS) -> float:
    """RMS energy 1,000-5,000 Hz: gear teeth, developing bearing damage."""
    return _rms(_bandpass(_prep(samples), 1_000, 5_000, fs))

def band_very_high(samples: list[float], fs: int = FS) -> float:
    """RMS energy 5,000-10,000 Hz: friction, lubrication, early bearing wear."""
    return _rms(_bandpass(_prep(samples), 5_000, 10_000, fs))

def rms(samples: list[float]) -> float:
    """Overall vibration strength."""
    return _rms(_prep(samples))

def kurtosis_value(samples: list[float]) -> float:
    """Spikiness: about 3 for random noise, higher with impacts."""
    return float(kurtosis(_prep(samples), fisher=False))

def envelope_peak(samples: list[float], fs: int = FS) -> tuple[float, float]:
    """Strongest repeating impact in the high band.
    Returns (amplitude, frequency in Hz); only amplitude is the alarm channel."""
    high = _bandpass(_prep(samples), 5_000, 10_000, fs)
    env = np.abs(hilbert(high))                       # outline of the signal
    f, E = _spectrum(env - env.mean(), fs)
    keep = (f >= 20) & (f <= 500)                     # typical bearing fault rates
    i = np.argmax(E[keep])
    return float(E[keep][i]), float(f[keep][i])


# ---------- shaft-speed channels (RPM needed) ----------

def _shaft_order(samples: list[float], rpm: float, order: int, fs: int) -> float:
    f, X = _spectrum(_prep(samples), fs)
    near = np.abs(f - order * rpm / 60) <= 1.0        # ±1 Hz tolerance
    return float(X[near].max())

def shaft_1x(samples: list[float], rpm: float, fs: int = FS) -> float:
    """One push per turn: imbalance."""
    return _shaft_order(samples, rpm, 1, fs)

def shaft_2x(samples: list[float], rpm: float, fs: int = FS) -> float:
    """Two pushes per turn: misalignment."""
    return _shaft_order(samples, rpm, 2, fs)

def shaft_3x(samples: list[float], rpm: float, fs: int = FS) -> float:
    """Rises with 1x and 2x: looseness."""
    return _shaft_order(samples, rpm, 3, fs)
```
