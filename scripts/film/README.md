# Refitting and evaluating colour film

The [scanner characterization](../../assets/scan/README.md) estimates densities from camera scans. A separate [matrix pair](../../crates/core/src/processing/film_basis.rs) turns balanced densities into film records and their linear exposures into AP1. The inverse pair builds the [positive-input records](../../assets/spektrafilm/README.md#positive-input-records) used by paper and Frontier. Changing the basis calls for checking both receivers, even if the scanner fit stays fixed.

## Refit from supplied inputs

Run from the checkout root with Python 3.12 and the [pinned numerical packages](../frontier/requirements.txt). The tools write candidates to fresh directories. The original measurements and training aggregates are external: they include observations derived from private scans and third-party data. Keep inputs outside version control. The [Academy notice](../../assets/spektrafilm/NOTICE-Academy-APD.txt) identifies the APD/ADX reference. Spektrafilm adaptations retain the [upstream terms](../../assets/spektrafilm/README.md).

```sh
python -m scripts.film.basis --moments moments.npz --output .cache/basis
python -m scripts.film.calibrate --apd apd.csv --bank bank.npz \
  --paper --correction ez171scnsc-nega.dat \
  --output .cache/calibration
python -m unittest discover -s scripts/film -t scripts -p 'test_*.py'
```

Supply `--apd` plus `--bank` alone for the scanner or `--apd` plus `--paper` alone for paper. The combined command also calibrates both [Frontier inputs](../../assets/frontier/README.md#shared-scanner) using the [identified correction file](../../assets/frontier/provenance.json). APD is headerless numeric CSV: wavelength from 360 to 730 nm every 2 nm, then the three Academy responsivities. Input digests use row-major little-endian float64 values, independent of container metadata.

Compare `film-basis.json` to `K_DENSITY` and `K_TO_AP1`. JSON uses rows; Rust constructs these matrices from **columns**. The build inverts the installed pair when preparing a treatment. The [paper](../../assets/looks/direct-paper.json) and Frontier receivers take balanced density offsets, so their calibration is independent of the pair. For the [packed scanner matrices](../../assets/scan/README.md#coefficient-layout) in `characterization.f64`, finite differences amplify rounding; check coefficient errors as well as file identity across environments.

## Film-basis moments

The [fit](basis.py) starts from two `reference` matrices (2×3×3): Academy density, then Academy exposure followed by AP0-to-AP1 conversion. Each row can move by `(u, −u−v, v)`, preserving its neutral response. The same NPZ supplies two banks of mean Gram matrices, `moments` and `s4`. Both use the same reference, samples and axis order:

| Size | Meaning |
| --- | --- |
| 3 | APD, white-light scan, RGB scan |
| 6 or 2 | `moments`: full, half and selective cross-layer inhibition (donor factors 0, 1, ½ for red, green, blue), retaining self-inhibition. `s4`: directional inhibition only. Each model uses windowed then bare sensitivity. |
| 9 | [Reference stocks](fit.py) in sorted ID order |
| 9 | All samples, then eight 45° target hue sectors starting at 0° |
| 2 | Equal-luminance Oklab a,b × 100 and log₂ luminance relative to 0.18 |
| 13 × 13 | `[J r]ᵀ[J r] / sample count`, summing both chromatic components per sample. `r` is prediction minus target; columns of `J` follow matrix, row, then u/v, using a forward step of 0.00005. |

The optimizer balances the two metrics relative to their reference errors, penalizes coefficient movement and limits regressions by acquisition, formation, manufacturer and hue. Solve each bank jointly across stocks, then solve `s4` separately for each stock. **Restrained S4** takes ¾ of the mixed-model joint solution and ¼ of the directional joint solution, then adds the difference between the Kodak and overall means of the individual S4 solutions. The quarter weight limits the rotation of saturated reds toward orange while retaining some of the improvement in blues. It weights fitted matrices, not inhibitor strength. Check the final pair separately: the constraints apply to each solve, not to the combination.

### Directional training observations

The directional training bank and [named negatives](../../assets/spektrafilm/README.md#named-colour-negatives) share the S4 development law. The fitted inversion matrices do not participate in named-negative exposure or development. For each donor and receiver, sample the donor’s original density curve at the donor’s log₁₀ exposure (`a`) and at the receiver’s (`r`). Add the following shift to the receiver’s log₁₀ exposure, evaluating all terms at the original exposures:

- Red and green receivers: `(M / γ) (r − a) r / (r + 4a)`.
- Blue receiver: `(M / γ) (r − a) r / (r + ½ max(a − r, 0))`.

A zero denominator gives zero shift. In RGB order the donor rows of `M` are `(0, .3, 0)`, `(.3, 0, .25)` and `(.1, .3, 0)`; `γ` is the donor density difference between +0.5 and −0.5 log exposure. Sample the original curves at the shifted exposures without pre-correction: equal exposures already give zero shift. Recompute the APD bright reference at +2 EV and reuse the half-inhibition bank’s held-out scanner corrections. Changing observations, reference matrices or characteristic requires rebuilding the moments.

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

- `frontier-density-rows.json` supplies `density_rows` in [positive.json](../../assets/frontier/positive.json), mapping balanced density offsets to the corrected scanner response.
- [negative.json](../../assets/frontier/negative.json) stores the same bands and correction, with a scale derived from the positive gain and the nine stocks’ corrected neutral spans. Use catalogue dyes for these spans, not the empirical correction used to estimate the bands.

## Bake named-negative exposures

Use the numerical environment above, the [source export](../../assets/spektrafilm/README.md#regeneration) and the [pinned Athanor table](https://github.com/alchemy-color/athanor/blob/826272ba372b018f3051003bfff7f5e53a2feefe/tables/athanor2027_reflectance_xy_tc.npy). Supply the original profile directory and a headerless CSV at 380:5:780 nm. Its ten columns are wavelength, [CIE 1931 2° observer](https://files.cie.co.at/CIE_xyz_1931_2deg.csv) x̄/ȳ/z̄, D55, D65, Incandescent and CIE daylight basis S0/S1/S2. Take the last six columns from [Colour 0.4.7](https://github.com/colour-science/colour/tree/v0.4.7/colour/colorimetry/datasets) without normalizing or rounding: `DATA_ILLUMINANTS_CIE`, `DATA_LIGHT_SOURCES_NIST_TRADITIONAL` and `DATA_BASIS_FUNCTIONS_CIE_ILLUMINANT_D_SERIES`, respectively. Incandescent is the catalogue’s T, not illuminant A.

```sh
python -m scripts.film.formation --profiles .cache/spektrafilm/upstream/src/spektrafilm/data/profiles \
  --material athanor2027_reflectance_xy_tc.npy --standards illumination.csv \
  --output .cache/formation-candidate
```

[Generation](formation.py) verifies the table, numeric CSV and profiles by digest. Compare the candidate with [the installed files](../../assets/formation/provenance.json) before replacing them as a set. The catalogue shares identical exposure tables across pushed variants. Run the formation tests above, including the interpolation positivity check, and check both paper and Frontier controls after changes.

## Check reconstruction independently of development

```sh
python -m scripts.film.exposure samples.csv /path/to/profiles/kodak_gold_200.json
```

Supply one or more negative profiles from the [pinned source](../../assets/spektrafilm/README.md#regeneration), with a common reference illuminant. The headerless CSV has one row per wavelength (380–780 nm, 5 nm): nm, CIE 1931 2° x̄, ȳ, z̄, reference illuminant power, then one reflectance column per sample. Use separate files for material families so numerous similar spectra cannot hide a regression elsewhere.

The [benchmark](exposure.py) integrates measured radiance directly against bare sensitivities. It also reduces that radiance to XYZ and compares the installed exposure tables (`formation`) with the Hanatos source model using windowed (`catalogue`) and bare sensitivities. It matches each layer at a perfect diffuser and reports RMS and 95th-percentile absolute log₁₀ exposure error. Dividing by log₁₀(2) gives stops. Use this comparison to isolate reconstruction. Check development separately with separation and mixed-exposure wedges, and evaluate scanner response on already-developed negatives. Fitting exposure or colour to the same patches being scored can conceal the error under study.
