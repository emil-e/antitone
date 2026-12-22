# Colour scanner characterization

[Interpretation](../../docs/processing.md#film-base-and-nominal-exposure) uses [characterization.f64](characterization.f64) to estimate the scanner response from the camera-to-AP1 matrix and the selected light. It is an aggregate fit, not a camera or stock catalogue. An arbitrary camera profile does not determine the sensor spectra, nor does a temperature determine the spectrum of an LED.

## Fit

The fit pairs LibRaw 0.22.3 colour matrices with 66 sets of camera sensitivities: 48 Wētā/Academy RAW to ACES sets from [Camera Spectral Sensitivities](https://cameraspectra.alexmihai.org/) and 18 additional RIT sets. It models nine still-film negatives from the [colour materials](../spektrafilm/README.md), using Academy printing density as the common observation. Linear maps relate the local dye-density Jacobians of the simulated scanner and the reference. White-light fits also regress the nonlinear forward response on 384 simulated dye mixtures per stock and estimate curvature in two chromatic directions. Narrowband RGB pools two modelled sets of three bands.

The forward fit adds a shared wavelength-dependent correction to the catalogue dyes for **both** camera and printing-density observations. The correction and RGB light bands come from bare-light ratios and paired density measurements on Gold 200, Portra 800 and Vision3 500T. They are empirical estimates; omitting the correction changes the forward model.

The neutral target uses **uncorrected** catalogue dyes. For each camera and light family, normalize each stock’s simulated densities at +2 EV to a common geometric mean, then take channel medians over the stock and light samples. Fit these and the forward coefficients separately by ridge regression on the nine row-normalized inverse-camera entries. For centred features `X`, the penalty is `0.1 trace(XᵀX) / 6`; the intercept is unpenalized. The [runtime](../../crates/core/src/photographic/stages/interpretation/scanner.rs) normalizes predicted slopes to the acquisition family’s nominal contrast.

## Coefficient layout

The 24,000-byte file contains ten rows of 300 little-endian doubles: intercept, then one row per feature in row-major order. Each row contains:

- Six white-light blocks of 45 at nominal 2724, 4070, 5600, 6500, 9000 and 11000 K. The daylight block pools high-colour-rendering spectra from 4000–6000 K. Higher-temperature blocks use spectrally tilted lights. Interpolate coefficients in reciprocal temperature; use the first knot below 2724 K.
- Nine coefficients for the RGB Jacobian.
- Seven neutral triples in the same family order.

Each white block starts with a 3×3 Jacobian in **sensor-row** order, as in the RGB block. Next come nine **output triples** for R, G, B, their squares, RG, GB and BR, then three triples for the quadratic bend in R−G and B−G. Confusing the two layouts can preserve neutral ramps yet change saturated colours. The scanner tests check both neutral and chromatic probes against direct evaluation of the fit.

The file’s SHA-256 is `387369e077f0d06438a246c5a056244193a2cd31a1f482f8fbfb3a834b464353`. The [offline refit](../../scripts/film/README.md) takes a supplied training bank. Check replacements against independent photographs across acquisition types, keeping frames used for calibration separate from evaluation.
