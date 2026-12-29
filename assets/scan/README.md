# Colour scanner characterization

[Interpretation](../../docs/processing.md#film-base-and-nominal-exposure) uses [characterization.f64](characterization.f64) to estimate net Academy printing densities (APD) from the camera-to-AP1 matrix, selected scan light and measured densities above film base. This is an aggregate fit: a camera profile does not determine the sensor spectra, nor does a temperature determine the spectrum of an LED.

## Fit

The [offline fit](../../scripts/film/fit.py) pairs LibRaw 0.22.3 colour matrices with 66 sets of camera sensitivities: 48 Wētā/Academy RAW to ACES sets from [Camera Spectral Sensitivities](https://cameraspectra.alexmihai.org/) and 18 additional RIT sets. The [negative spectra](../../scripts/film/optics.py) combine six Kodak still-film sheets with four sets of relative Vision3 dye curves. Each combination uses the still film’s measured base and wavelength support, with the dyes adjusted to reproduce its net midscale spectrum.

For each still film, sample 384 mixtures in net APD, spanning 0–1.85 per channel. Solve for dye amounts under the [Academy observer](../spektrafilm/NOTICE-Academy-APD.txt) and project their transmission through the same base to each camera and light. Fit sensor density as a quadratic in APD with zero intercept, so film base maps to zero. Pool coefficients across negative spectra and within each light family. Regress them on the nine row-normalized inverse-camera entries. For centred features `X`, the ridge penalty is `0.1 trace(XᵀX) / 6`; the camera regression intercept is unpenalized.

## Coefficient layout

The 15,120-byte file contains ten rows of 189 little-endian doubles: intercept, then one row per feature in row-major order. Each row contains seven forward models:

- Six white-light knots at nominal 2724, 4070, 5600, 6500, 9000 and 11000 K. The 5600 K block pools high-colour-rendering spectra from 4000–6000 K. Higher-temperature blocks use spectrally tilted lights. Interpolate coefficients in reciprocal temperature before inversion; use the first knot below 2724 K.
- One narrowband RGB model pooling two sets of three bands.

Each model stores nine sensor RGB triples, one per APD term in order `R G B R² G² B² RG GB BR`. The file’s SHA-256 is `15dea3253943df5d1f9bf0c68ba1ec5955708c9f5f11a2d69575894c8c858993`. The [offline refit](../../scripts/film/README.md) takes supplied training data. Check replacements against independent photographs across acquisition types.

## Inversion

The [runtime](../../crates/core/src/photographic/stages/interpretation/scanner.rs) factors out the linear part, leaving `x + Q(x) = y` for net APD `x` and transformed sensor reading `y`. It starts at `y` and takes four Newton steps. Strong channel differences can make the quadratic fold, even within the sampled density range. When the Frobenius norm of the quadratic derivative exceeds 0.7, the solver smoothly pulls the tangent point toward zero to keep the system invertible. This extends the estimate through extreme readings without clipping signed densities or forcing a neutral slope. [Gamma balance](../../docs/processing.md#curve-balance-is-not-white-balance) follows inversion.
