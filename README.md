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
