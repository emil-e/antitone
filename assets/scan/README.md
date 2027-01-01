# Colour scanner characterization

[Interpretation](../../docs/processing.md#film-base-and-nominal-exposure) estimates net Academy printing densities (APD) from measured densities above film base and the [source’s acquisition model](../../docs/processing.md#ordered-rgb-source-measurements). This is an aggregate fit: a camera profile does not determine the sensor spectra, nor does a temperature determine the spectrum of an LED.

## Fit

The [offline fit](../../scripts/film/fit.py) pairs LibRaw 0.22.3 colour matrices with 48 [RAWtoACES camera sensitivity measurements](../../studies/scanner-characterization/#camera-and-meter-sources). The [negative spectra](../../scripts/film/optics.py) combine six Kodak still-film sheets with four sets of relative Vision3 dye curves. Each combination uses the still film’s measured base and wavelength support, with the dyes adjusted to reproduce its net midscale spectrum.

For each still film, sample 384 mixtures in net APD, spanning 0–1.85 per channel. Solve for dye amounts under the [Academy observer](../spektrafilm/NOTICE-Academy-APD.txt) and project their transmission through the same base to each camera and light. Fit sensor density as a quadratic in APD with zero intercept, so film base maps to zero. Pool coefficients across negative spectra and within each light family. For camera captures, regress them on the nine row-normalized inverse-camera entries. For centred features `X`, the ridge penalty is `0.1 trace(XᵀX) / 6`; the camera regression intercept is unpenalized.

For a single camera exposure under **RGB**, each sensor channel sees all three emitters. For each of four sets of bands, scale the emitters to equal readings on their respective red, green and blue photosites without film. Sum their spectra before integrating film transmission, normalizing to film base and taking the logarithm. This assumes a representative light balance, not a measured setting.

For an **ordered RGB source**, each emitter illuminates a separate exposure. Multiply each band by the sum of all three camera sensitivities, matching the source’s channel sums. Emitter power cancels against its own base reading. Average the coefficients over the cameras: there is no single camera matrix for the constructed image. The [comparisons](../../studies/scanner-characterization/) also test selecting just the corresponding channel per exposure, a different measurement.

## Broadband scanners

The [DNG reader](../../crates/raw/src/raw/capture/dng/acquisition.rs) recognizes specific LinearRaw layouts, not scanner models in general. It checks declarations before SDK rounding. A VueScan transparency matrix with the expected encoding, white and device identity can inform the fit even after a Lightroom metadata edit. A generic sRGB declaration cannot. The matrix predictor uses the same normalized inverse transform as the camera fits but different coefficients.

In supported SilverFast files the transparency profile is attached to reduced RGB previews, **not** to the raw raster. Matching writer, layout, scanner identity, profile description and agreement between preview copies support that association; they don’t establish its accuracy. The [profile reader](../../crates/raw/src/raw/capture/dng/acquisition/icc.rs) measures the inverse local log slope at 8%, 18% and 35% D50-relative neutral luminance. Normalize each row to sum to one before averaging. This describes changes in device signals given changes in relative XYZ. Never render the negative through the preview profile.

If neither observation is available, a fixed linear fit estimates APD from measured densities. It minimizes error in *differences* within a film and simulated scanner. It has no offset: clear film still maps to zero. See the [fit, controls and limitations](../../studies/scanner-characterization/broadband.md).

## Coefficient layout

Each model stores nine RGB triples of little-endian doubles per row, one per APD term in order `R G B R² G² B² RG GB BR`. Conditioned fits use ten rows: intercept, then one per matrix or profile feature in row-major order.

- [characterization.f64](characterization.f64) contains six white-light knots at nominal 2724, 4070, 5600, 6500, 9000 and 11000 K, then a selected-channel RGB model pooling two sets of bands. The latter approximates RGB scanners; it was fitted with cameras, not measured scanner sensitivities. The 5600 K block pools high-colour-rendering spectra from 4000–6000 K. Higher-temperature blocks use spectrally tilted lights. Interpolate white coefficients in reciprocal temperature before inversion; use the first knot below 2724 K.
- [simultaneous-rgb.f64](simultaneous-rgb.f64) contains the single-exposure RGB fit.
- [summed-rgb.f64](summed-rgb.f64) contains one row for ordered RGB sources.
- [broadband-matrix.f64](broadband-matrix.f64) and [broadband-icc.f64](broadband-icc.f64) use AP1→device rows and relative XYZ→device slopes respectively. [broadband-generic.f64](broadband-generic.f64) stores one row: the inverse of the fitted linear map, then zeros for all quadratic terms. [Broadband provenance](broadband-provenance.json) records the generated systems, sources and outputs.

[Provenance](provenance.json) identifies the files and [refit inputs](../../scripts/film/README.md#scanner-bank). Check replacements against independent photographs across acquisition types.

## Inversion

The [runtime](../../crates/core/src/photographic/stages/interpretation/scanner.rs) factors out the linear part, leaving `x + Q(x) = y` for net APD `x` and transformed sensor reading `y`. It starts at `y` and takes four Newton steps. Strong channel differences can make the quadratic fold, even within the sampled density range. When the Frobenius norm of the quadratic derivative exceeds 0.7, the solver smoothly pulls the tangent point toward zero to keep the system invertible. This extends the estimate through extreme readings without clipping signed densities or forcing a neutral slope. [Gamma balance](../../docs/processing.md#curve-balance-is-not-white-balance) follows inversion.
