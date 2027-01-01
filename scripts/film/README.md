# Refitting and evaluating colour film

The [scanner characterization](../../assets/scan/README.md) estimates densities from camera scans. A separate [matrix pair](../../crates/core/src/processing/film_basis.rs) turns balanced densities into film records and their linear exposures into AP1. The inverse pair builds the [positive-input records](../../assets/spektrafilm/README.md#positive-input-records) used by paper and Frontier. Changing the basis calls for checking both receivers, even if the scanner fit stays fixed.

## Refit from supplied inputs

Run from the checkout root with Python 3.12 and the [pinned numerical packages](requirements.txt). The tools write candidates to fresh directories. The [photographic studies](../../studies/) explain how to [prepare the scanner bank](../../studies/scanner-characterization/), [reproduce the chart stage](../../studies/film-basis/) and compare alternatives. The earlier mixed-model moments are unavailable; start with the recovered joint fits for the chart replay. Keep private and externally supplied observations outside version control. The [Academy notice](../../assets/spektrafilm/NOTICE-Academy-APD.txt) identifies the APD/ADX reference. Spektrafilm adaptations retain the [upstream terms](../../assets/spektrafilm/README.md).

```sh
python -m scripts.film.calibrate --apd apd.csv --bank bank.npz --optics optics.npz \
  --output .cache/calibration
python -m scripts.film.calibrate --apd apd.csv --rgb-bank rgb-bank.npz --optics optics.npz \
  --output .cache/rgb-calibration
python -m scripts.film.basis --moments moments.npz --output .cache/seed
python -m scripts.film.basis --charts charts.npz --output .cache/basis
python -m unittest discover -s scripts/film -t scripts -p 'test_*.py'
```

APD is headerless numeric CSV: wavelength from 360 to 730 nm every 2 nm, then the three Academy responsivities. The [calibration manifest](../../assets/scan/provenance.json) identifies the external archives, fit sources and outputs by file SHA-256. Numeric digests, including those printed during fitting, use row-major little-endian float64 values. The `basis.chart_scanner_sha256` digest identifies the original chart fit’s scanner. The [chart replay](../../studies/film-basis/#reproduce-the-chart-stage) uses the `4bc21615` coefficients (within 3×10⁻¹³ of the original), not the current scanner.

Compare `film-basis.json` to `K_DENSITY` and `K_TO_AP1`. JSON uses rows; Rust constructs these matrices from **columns**. Changing the installed pair changes the [spectral reference negative](#spectral-reference-negative). Check the [packed scanner coefficients](../../assets/scan/README.md#coefficient-layout) against independent scans before recomputing chart densities.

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

## Chart refinement

The [refinement](charts.py) adds one common row `(u, −u−v, v)` to every row of each restrained S4 matrix. These four parameters can adjust brightness as a function of colour while preserving both neutral responses and the channel differences within each linear transform. Fit chart colour and brightness relative to the measured grey scale, plus repeatability across exposures. The loss weights stocks equally, then series within each stock, and penalizes movement from the seed.

Supply `charts.npz` with `seed` (the two restrained matrices in row order) and row-vector transforms `ap1_to_bradford` and `ap1_to_xyz_d65`. Each `stock/series/` prefix groups one bracket of F frames with P corresponding patches:

- `density` (F×P×3): scanner APD after gamma balance, before record separation. `target` (P×3) is linear AP1. `placement` (P) selects the grey patches for per-frame Bradford balance and exposure.
- `supported` and `valid` (F×P) are binary masks. Supported patches contribute to accuracy and repeatability; other valid pairs guard only against colour drift.
- `bins` (B×P) averages log₂ luminance into B grey levels. `interpolate` (P×B) evaluates that trajectory at each patch’s target luminance.

## Scanner bank

The [scanner](fit.py) and [reference negative](#spectral-reference-negative) use the same [optical donors](optics.py). Spectral axes run from 380 to 780 nm every 5 nm. In `optics.npz`, each of the six still-film IDs in `STILLS` names an 81×3 table of base density, **net** midscale density and binary wavelength support. Each Vision3 number (5203, 5207, 5213, 5219) names an 81×3 table of relative CMY dye densities. Fit each set to each still sheet as a positive mixture, then correct the residual with a common gain per wavelength to preserve dye ratios.

White light and the separated, selected-channel RGB control use these fields in `bank.npz`:

| Field | Shape | Meaning |
| --- | --- | --- |
| `camera`, `css` | 48×3×3, 48×81×3 | Camera-to-AP1 matrices and matching RGB sensitivities in the same camera order |
| `white` | 38×81 | Two warm lamps, then six high-CRI phosphor spectra per temperature at 4000, 5000, 6000, 6500, 9000 and 11000 K |
| `bands` | 2×81×3 | Two fitted RGB illuminants, multiplied by camera sensitivities |
| `delta` | 81×3 | Frontier only: additive correction to the three dye spectra |
| `target` | 3×3 | Frontier only: paired-frame density mapping relative to `bands[0]` and the GFX 100 at `css[22]` |

For [simultaneous and summed RGB](../../assets/scan/README.md#fit), `rgb-bank.npz` contains `camera` and `css` with the same shapes and four sets of `bands` (4×81×3). The first two come from the separated fit. Two Gaussian approximations add peaks at 665/525/455 and 650/540/450 nm with assumed FWHM of 20/35/22 nm. These are training examples, not measured device profiles. The [nominal replay](../../studies/scanner-characterization/#fit-a-candidate) uses only the two Gaussians and produces alternative fits.

Both empty-gate balancing and summing photosite responses depend on relative channel sensitivity. The supplied `css` scales each channel’s D65 integral to the matching LibRaw XYZ-to-camera matrix applied to D65 white. Row-normalized camera features alone omit those gains.

### Frontier

To refit [Frontier/None](../../assets/frontier/README.md#positive-input) using the installed scanner bands and correction:

```sh
python -m scripts.film.calibrate --apd apd.csv --optics optics.npz \
  --frontier assets/frontier/negative.json --output .cache/frontier-positive
```

The [fit](receiver.py) uses the camera characterization’s 384 net APD mixtures per optical donor. Convert each mixture to balanced offsets using the [reference negative’s](#spectral-reference-negative) grey and relative +2 EV gains. Compare the corrected Frontier observation of that mixture with the observation of a neutral at the same mean offset. Divide each channel difference by its neutral slope at grey, then fit a quadratic to the residual from the input colour difference. Average the 24 fits. The resulting [positive.json](../../assets/frontier/positive.json) retains the installed neutral scale.

To re-estimate the bands as well, add `--reference assets/spektrafilm --correction ez171scnsc-nega.dat` to the **bank** command with the [identified file](../../assets/frontier/provenance.json). This step fits the paired-frame target with nine source stocks at 0.35, 0.65 and 0.95 OD using the empirical dye correction. It widens red to 84.24 nm FWHM while preserving its tapered centroid. [negative.json](../../assets/frontier/negative.json) stores the bands, row-normalized software correction and scale from the nine stocks’ unadjusted dye spans. Check it together with the regenerated positive calibration.

## Spectral reference negative

For [positive-input printing](../../assets/spektrafilm/README.md#paper-exposure), the Rust [build](../../crates/core/src/colour_treatments/records.rs) exports balanced density offsets at the exact production nodes, red fastest. Refit after changing the inversion matrices, default characteristic, weak-record protection, sampling grid or spectral model:

```sh
ANTITONE_REFERENCE_GRID="$PWD/.cache/grid" cargo test --locked --release --features project \
  --lib export_reference_grid -- --ignored
python -m scripts.film.reference --grid .cache/grid --apd apd.csv --optics optics.npz \
  --output .cache/reference-print
```

The [fit](reference.py) takes S4 grey and relative +2 EV net APD from `--formation` (default: installed catalogue) for the six still films. For each of the 24 [optical combinations](#scanner-bank), solve for dye amounts matching that film’s grey APD. At this grey, invert the APD differential and scale by the relative +2 EV readings. Average the resulting spectral directions and grey densities over supported donors at 400:5:700 nm. Extend endpoints only for APD integration.

The target map uses the pooled APD differential on mean-zero changes and unit gain on the common component. Solve the nonlinear transmission integral by Newton iteration and check optical density after rounding the coefficients to float32. Inspect and install both outputs in [reference-print](../../assets/looks/reference-print/), then regenerate the catalogue below. The reference stays fixed when editing selectable materials; to adopt changed donors, refit explicitly against the candidate catalogue.

## Colour material library

The [catalogue](../../assets/materials/catalogue.json) lists stable project IDs in display order. Edit the corresponding [negative](../../assets/materials/negative/) or [print medium](../../assets/materials/paper/) directly. `credit` travels with standalone looks. `origin` records sources and modifications; the compiler copies it into [provenance](../../assets/formation/provenance.json) without interpreting it.

- `response`: log₁₀ exposures and CMY dye amounts, not instrument readings. Both families store linear layer sensitivities, base and dye spectra at 380:5:780 nm. Set the viewing illuminant for each print medium.
- `calibration`: the stock illuminant and layer exposures at 18% grey, or the medium’s dye gains. A [wedge fit](print_response.py) estimates gains from Status A readings.
- [Enlarger](../../assets/materials/enlarger.json): the shared lamp spectrum and full-insertion CMY filter transmittances.

[Generate](formation.py) runtime assets from the edited library using the numerical environment above:

```sh
python -m scripts.film.formation --output .cache/formation-candidate
```

[Projection](projection.py) adapts AP1 to each stock white and integrates the [shared reconstruction](../../assets/materials/illumination/provenance.json) against the sensitivity curves. The compiler stores identical exposure grids once. [Readout](readout.py) integrates light through the developed print, solves for neutral grey and samples a 65³ density grid. The [fixed authoring transform](../../assets/ocio/authoring-reference.json) sets the reference gamut and grey target. Timing offsets preserve that grey when dye gains change.

[Print calibration](printing.py) uses the fitted reference grey or develops an AP1 18% patch through the named stock table and S4. For every medium, it filters the lamp through the negative to match the ratios of the three target layer exposures, then sets a common exposure time. The target precedes dye-gain timing: the print developer applies that correction once, for both named negatives and direct paper.

The solver tries each pair of filters at 0–300 CC (100 CC gives one optical density in the blocked band). It chooses the solution with the least total filtration and records the CMY settings in provenance. The native weights combine the filtered lamp with each layer’s sensitivity. If generation reports an unreachable grey, check the spectral overlap and grey placements for the named pair. The compiler rejects the catalogue rather than substituting a default.

Compare the candidate with [assets/formation](../../assets/formation/) and replace the directory as a unit. The 40-hex revision identifies the sources, computed catalogue and tables. Run the formation tests above, including interpolation positivity, and check paper and Frontier controls. Use `--exposures .cache/formation-candidate` in the benchmark below to evaluate the generated tables before installing them.

### Author a negative from Status M readings

Retain the publication, PDF digest, units and sampling with the [chart readings](../../assets/materials/measurements/). Record sensitivity every 5 nm (zero linear response outside the trace), minimum and midscale spectra at 400:5:700 nm and Status M densities every 0.01 log₁₀ lux-second. The printed reference exposure places 18% grey.

[Choose the dye basis and registration separately](../../assets/spektrafilm/README.md#reading-the-manufacturer-charts). For a donor, fit three amounts to the net midscale spectrum, then scale all three dyes together at each wavelength to match it exactly. Express the mixture in units of net density at the selected red, green and blue wavelengths. These coordinates matter: S4 acts on individual records even when their sum for a neutral is unchanged.

[Inversion](negative_response.py) solves for dye amounts through the base and Status M spectral products every 0.05 log exposure. Check the intervening readings after enforcing monotonicity. Outside the fit, amounts fall linearly to zero over 0.2 log exposure below the toe; above the last knot the slope decays exponentially with a 0.35 log exposure scale for two log units. These continuations are estimates.

The [authoring tests](test_formation.py) demonstrate the dye and registration choices for [Gold](../../assets/materials/negative/kodak_gold_200.json) and [Portra](../../assets/materials/negative/kodak_portra_400.json).

### Import candidates from Spektrafilm

After verifying the [source export](../../assets/spektrafilm/README.md#regeneration), run:

```sh
python -m scripts.film.import_materials \
  --profiles .cache/spektrafilm/upstream/src/spektrafilm/data/profiles \
  --output .cache/import-candidate
```

[Import](import_materials.py) checks the source hashes and writes editable records, including Antitone’s three reconstructions in the export. Compare them with the library and take the properties you want. Replacing the whole directory would discard independent fits, edits and edition labels. Retain the [credits, data licence and modification history](../../assets/spektrafilm/README.md).

## Check reconstruction independently of development

```sh
python -m scripts.film.exposure samples.csv kodak_gold_200
```

Supply one or more negative IDs with a common reference illuminant. The headerless CSV has one row per wavelength (380–780 nm, 5 nm): nm, CIE 1931 2° x̄, ȳ, z̄, reference illuminant power, then one reflectance column per sample. Use separate files for material families so numerous similar spectra cannot hide a regression elsewhere.

The [benchmark](exposure.py) integrates measured radiance directly against bare sensitivities. It also reduces that radiance to XYZ and evaluates the installed exposure tables (`formation`). For stocks with matching source IDs, add `--catalogue assets/spektrafilm` to compare the Hanatos model using windowed (`catalogue`) and bare sensitivities. For Gold 200 and Portra 400 the direct reference and bare projection use the Kodak traces; the windowed comparison retains the source export’s sensitivity. The benchmark matches each layer at a perfect diffuser and reports RMS and 95th-percentile absolute log₁₀ exposure error. Dividing by log₁₀(2) gives stops. Use this comparison to isolate reconstruction. Check development separately with separation and mixed-exposure wedges, and evaluate scanner response on already-developed negatives. Fitting exposure or colour to the same patches being scored can conceal the error under study.
