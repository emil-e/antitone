# Colour scanner characterization

[Interpretation](../../docs/processing.md#film-base-and-nominal-exposure) uses [characterization.f64](characterization.f64) to estimate the scanner response from the camera-to-AP1 matrix and the selected light. It is an aggregate fit, not a camera or stock catalogue. An arbitrary camera profile does not determine the sensor spectra, nor does a temperature determine the spectrum of an LED.

## Fit

The fit pairs LibRaw 0.22.3 colour matrices with 66 sets of camera sensitivities: 48 Wētā/Academy RAW to ACES sets from [Camera Spectral Sensitivities](https://cameraspectra.alexmihai.org/) and 18 additional RIT sets. It models nine still-film negatives from the [colour materials](../spektrafilm/README.md), using Academy printing density as the common observation. For each camera and light family, the [offline fit](../../scripts/film/fit.py) pools local mappings from printing to sensor densities across stocks and lights. Narrowband RGB pools two modelled sets of three bands.

The forward fit adds a shared wavelength-dependent correction to the catalogue dyes for **both** camera and printing-density observations. The correction and RGB light bands come from bare-light ratios and paired density measurements on Gold 200, Portra 800 and Vision3 500T. They are empirical estimates; omitting the correction changes the forward model.

The neutral ramp uses **uncorrected** catalogue dyes. Normalize each simulated +2 EV reading to a geometric mean of 0.50 for white or 0.60 for RGB, then take channel medians over stocks and lights. Calibrate the pooled mapping so its forward matrix `F` takes `(0.60, 0.60, 0.60)` to these medians `n`.

White light mixes the dyes differently at different densities. Fit a quadratic forward response on 384 simulated mixtures per stock. Keep the calibrated mapping’s mean density, but use the inverse tangent near 0.8 density on the neutral ramp for the residual. Invert this combined correction to obtain `F` before camera regression. A separate bend models curvature in two chromatic directions without changing neutral densities.

Regress the matrices on the nine row-normalized inverse-camera entries. For centred features `X`, the ridge penalty is `0.1 trace(XᵀX) / 6`; the intercept is unpenalized. Predicting in the forward direction lets the [runtime](../../crates/core/src/photographic/stages/interpretation/scanner.rs) recover `n` as 0.60 times the row sums: regression and light interpolation are linear in the targets. They need not preserve the geometric mean, so scale `F⁻¹` by `geometric_mean(n) / nominal_slope`.

## Coefficient layout

The 9,360-byte file contains ten rows of 117 little-endian doubles: intercept, then one row per feature in row-major order. Each row contains thirteen **row-major 3×3 matrices**:

- Six white-light pairs (forward, bend) at nominal 2724, 4070, 5600, 6500, 9000 and 11000 K. The 5600 K block pools high-colour-rendering spectra from 4000–6000 K. Higher-temperature blocks use spectrally tilted lights. Interpolate both matrices in reciprocal temperature before inversion; use the first knot below 2724 K.
- One RGB forward matrix.

Forward rows correspond to sensor channels. The bend maps `(x², xy, y²)` to density corrections for `x = R−G`, `y = B−G` after the linear correction. Check chromatic probes as well as neutral ramps: transposing the bend preserves greys.

The file’s SHA-256 is `105c8ed2b3099c9d5d49b03935a044a2c14c0eb5512983fc045fb40932621778`. The [offline refit](../../scripts/film/README.md) takes a supplied training bank. Check replacements against independent photographs across acquisition types, keeping frames used for calibration separate from evaluation.
