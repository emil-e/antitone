# Refitting and evaluating colour film

The [scanner characterization](../../assets/scan/README.md) estimates densities from camera scans. A separate [matrix pair](../../crates/core/src/photographic/stages/interpretation/model.rs) turns balanced densities into film records and their linear exposures into AP1. The fitted exposure basis also informs the [positive-input records](../../assets/spektrafilm/README.md#positive-input-records) used by paper and Frontier. Changing the basis calls for checking both receivers, even if the scanner fit stays fixed.

## Refit from supplied inputs

Run from the checkout root with Python 3.12 and the [pinned numerical packages](../frontier/requirements.txt). The tools write candidates to fresh directories. The original measurements and training aggregates are external: they include observations derived from private scans and third-party data. Keep inputs outside version control. The [Academy notice](../../assets/spektrafilm/NOTICE-Academy-APD.txt) identifies the APD/ADX reference. Spektrafilm adaptations retain the [upstream terms](../../assets/spektrafilm/README.md).

```sh
python -m scripts.film.basis --moments moments.npz --output .cache/basis
python -m scripts.film.calibrate --apd apd.csv --bank bank.npz \
  --records .cache/basis/records-input.json --correction ez171scnsc-nega.dat \
  --output .cache/calibration
python -m unittest discover -s scripts/film -t scripts -p 'test_*.py'
```

Supply `--apd` plus `--bank` alone for the scanner or `--apd` plus `--records` alone for paper. The combined command also calibrates both [Frontier inputs](../../assets/frontier/README.md#shared-scanner) using the [identified correction file](../../assets/frontier/provenance.json). APD is headerless numeric CSV: wavelength from 360 to 730 nm every 2 nm, then the three Academy responsivities. Input digests use row-major little-endian float64 values, independent of container metadata.

Compare `film-basis.json` to `K_DENSITY` and `K_TO_AP1` and `records.json` to [AP1_TO_RECORDS](../../crates/core/src/colour_treatments/records.rs). JSON uses rows; Rust constructs these matrices from **columns**. Pass the full-precision fit through to calibration before rounding the Rust constants. `records-input.json` contains the inverse reference transforms (`density`, `exposure`) and fitted `basis`, not the inverse of the fitted pair. Compare the [packed scanner matrices](../../assets/scan/README.md#coefficient-layout) in `characterization.f64`, [direct-paper.json](../../assets/looks/direct-paper.json) and both Frontier candidates separately. Finite differences amplify rounding; check coefficient errors as well as file identity across environments.

## Film-basis moments

The [fit](basis.py) starts from two `reference` matrices (2×3×3): Academy density, then Academy exposure followed by AP0-to-AP1 conversion. Each row can move by `(u, −u−v, v)`, preserving its neutral response. `moments` stores mean Gram matrices of the twelve residual derivatives followed by the residual itself. Both arrays are numeric NPZ fields. Axis order:

| Size | Meaning |
| --- | --- |
| 3 | APD, white-light scan, RGB scan |
| 6 | Full, half and selective interlayer inhibition, each with windowed then bare sensitivity. The selective donor factors are 0, 1, ½ for red, green, blue; all variants retain self-inhibition. |
| 9 | [Reference stocks](fit.py) in sorted ID order |
| 9 | All samples, then eight 45° target hue sectors starting at 0° |
| 2 | Equal-luminance Oklab a,b × 100 and log₂ luminance relative to 0.18 |
| 13 × 13 | `[J r]ᵀ[J r] / sample count`, summing both chromatic components per sample. `r` is prediction minus target; columns of `J` follow matrix, row, then u/v, using a forward step of 0.00005. |

The optimizer balances the two metrics relative to their reference errors, penalizes coefficient movement and limits regressions by acquisition, formation, manufacturer and hue. It shifts the joint solution by the difference between the Kodak and overall means of individual stock solutions. This preference is applied **after** the constrained fits. Re-evaluate the final pair. Moments support changing weights and constraints; changing the underlying observations, reference or nonlinear response requires rebuilding them.

## Scanner bank

The [scanner fit](fit.py) and [Frontier fit](receiver.py) share the following numeric NPZ fields. Spectral axes run from 380 to 780 nm every 5 nm.

| Field | Shape | Meaning |
| --- | --- | --- |
| `camera`, `css` | 66×3×3, 66×81×3 | Camera-to-AP1 matrices and matching RGB sensitivities in the same camera order |
| `white` | 38×81 | Two warm lamps, then six high-CRI phosphor spectra per temperature at 4000, 5000, 6000, 6500, 9000 and 11000 K |
| `bands` | 2×81×3 | Two fitted RGB illuminants, multiplied by camera sensitivities |
| `delta` | 81×3 | Shared additive correction to the three dye spectra |
| `target` | 3×3 | Frontier only: paired-frame density mapping relative to `bands[0]` and the GFX 100 at `css[22]` |

The Frontier fit matches the mean corrected response across nine stocks and three density levels (0.35, 0.65 and 0.95 OD) to that single target. The tool then sets the red Gaussian width to 84.24 nm FWHM and solves for the peak that preserves the fitted centroid after tapering. It normalizes each software correction row to preserve common OD.

Check the two derived files as a pair:

- `frontier-density-rows.json` supplies `density_rows` in [positive.json](../../assets/frontier/positive.json), folding the observation into the reference density matrix.
- [negative.json](../../assets/frontier/negative.json) stores the same bands and correction, with a scale derived from the positive gain and the nine stocks’ corrected neutral spans. Use catalogue dyes for these spans, not the empirical correction used to estimate the bands.

## Check reconstruction independently of development

```sh
python -m scripts.film.exposure samples.csv /path/to/profiles/kodak_gold_200.json
```

Supply one or more negative profiles from the [pinned source](../../assets/spektrafilm/README.md#regeneration), with a common reference illuminant. The headerless CSV has one row per wavelength (380–780 nm, 5 nm): nm, CIE 1931 2° x̄, ȳ, z̄, reference illuminant power, then one reflectance column per sample. Use separate files for material families so numerous similar spectra cannot hide a regression elsewhere.

The [benchmark](exposure.py) integrates measured radiance directly against bare sensitivities. It also reduces that radiance to XYZ and reconstructs a spectrum, testing both the catalogue response and bare sensitivities. It matches each layer at a perfect diffuser and reports RMS and 95th-percentile absolute log₁₀ exposure error. Dividing by log₁₀(2) gives stops. Use this comparison to isolate reconstruction. Check development separately with separation and mixed-exposure wedges, and evaluate scanner response on already-developed negatives. Fitting exposure or colour to the same patches being scored can conceal the error under study.
