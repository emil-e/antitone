# The two colour-negative matrices

**Start at the [simulation fits](fits.json) to reproduce the chart refinement.** The first matrix separates gamma-balanced density into three film records. The second maps their independently inverted exposures to AP1. They also run in reverse for [positive-input printing](../../assets/spektrafilm/README.md#positive-input-records), so changing one matrix affects more than negative inversion.

The [chart fit](../../scripts/film/README.md#chart-refinement) uses 22 frames in eight series of Kodak Gold 200, Portra 400 and Ultramax 400. Each matrix can move by a single zero-sum row added to every row. That preserves the neutral response and each pair of output-channel differences while letting brightness depend on colour. These are training charts, not independent evidence of colour accuracy or transfer to other stocks.

## Reproduce the chart stage

Use Python 3.12 and the [pinned film environment](../../scripts/film/requirements.txt). Supply:

- The [Athanor 2027 tree](https://github.com/alchemy-color/athanor/tree/826272ba372b018f3051003bfff7f5e53a2feefe): [shared chart, lamp and bracket files](../../scripts/film/benchmarks/athanor.py), plus `data/film_patches/hal_portra.npz` (Portra SG under LED, `p07`). The reader checks the file hashes and aligns patches by name.
- LibRaw 0.22.3 `src/tables/colordata.cpp`, for the Sony ILCE-7M4 camera matrix.
- The [Academy ADX10 input transform](https://github.com/aces-aswf/aces-core/blob/ed0c686a2067ee1daf60178fecc88633a0af26dc/transforms/ctl/csc/ADX/ACEScsc.ADX10_to_ACES.ctl). Preparation reads `CDD_TO_CID` and transposes it to put channel-independent densities in output rows. Expected SHA-256 of the transposed matrix as row-major little-endian float64 values: `06396c57a96099bdaa6216c03ce8e1d72a8389a90856125f68709ea6f5720314`.

Use the archived scanners for the baseline, not the current [scanner fit](../../assets/scan/README.md). Run from the checkout root with a fresh output directory:

```sh
mkdir -p .cache/chart-study
git show ce63977c:assets/scan/characterization.f64 > .cache/chart-study/screen.f64
git show 4bc21615:assets/scan/characterization.f64 > .cache/chart-study/scanner.f64
python -m scripts.film.chart_inputs /path/to/athanor \
  --libraw /path/to/LibRaw/src/tables/colordata.cpp --academy /path/to/ACEScsc.ADX10_to_ACES.ctl \
  --legacy .cache/chart-study/screen.f64 --scanner .cache/chart-study/scanner.f64 \
  --output .cache/chart-study/charts.npz
python -m scripts.film.basis --charts .cache/chart-study/charts.npz \
  --output .cache/chart-study/result
python -m scripts.film.benchmarks.basis .cache/chart-study/charts.npz > .cache/chart-study/scores.csv
diff -u studies/film-basis/baseline.csv .cache/chart-study/scores.csv
```

[Preparation](../../scripts/film/chart_inputs.py) reports series, frames and supported observations. The baseline has **6,759 supported frame–patch observations**. Compare `result/film-basis.json` in row order with the [installed pair](../../crates/core/src/processing/film_basis.rs) constructed from **columns**. The largest absolute coefficient difference in the pinned environment was 1.2 × 10⁻⁹. Compare numbers rather than archive hashes: the `4bc21615` coefficients differ from the [original chart scanner](../../assets/scan/provenance.json) by at most 3 × 10⁻¹³.

### Does the refinement transfer?

The [comparison](../../scripts/film/benchmarks/basis.py) evaluates the simulation fits, the restrained seed and the refinement. In `excluded`, refit from the same seed without any chart series of the stock being scored. This tests transfer of the four-parameter adjustment, not independence from earlier tuning, the stock simulations or the shared scanner.

In the [baseline](baseline.csv), even the excluded fits improve both colour and brightness RMS over the seed in all eight series. Repeatability is the tradeoff: the joint refinement increases colour drift in **all six** multi-frame series. On tungsten Portra, colour error falls from 4.33 to 4.05 while drift rises from 1.95 to 2.04.

- `ab`: RMS distance in the Oklab a,b plane × 100 after matching Y to 0.18. `stops`: RMS log₂ brightness residual relative to the photographed grey trajectory at the patch’s target luminance.
- `drift_*`: RMS change in those residuals for the same patch across each pair of frames. Report only supported observations and pairs, leaving drift blank for single frames. The fit also guards colour drift on weaker pairs.

### Why two scanners?

The historical screen fixes which patches contribute to accuracy; replacing it would change both the observations and the objective. Apply the `ce63977c` inverse at 4890 K, then require all three Academy records above 0.08 and peak balanced density below 1.55. For the fitted densities, invert the `--scanner` polynomial at the same temperature. Both paths balance each frame by the relative channel slopes on grey patches above 5% luminance.

To test the current scanner, repeat the fit in a fresh directory with `--scanner assets/scan/characterization.f64`. Keep `--legacy` fixed so the comparison uses the same patches. This produces a candidate matrix pair, not a replay of the installed pair.

Targets integrate chart reflectance under the measured LED or tungsten light, or D55 for daylight. The [CIE 1931 2° observer](https://doi.org/10.25039/CIE.DS.xvudnb9b) and [D65](https://doi.org/10.25039/CIE.DS.hjfjmt59) samples come from the pinned Colour package at 380:5:780 nm. Use D65 Lab chroma ≥ 4 for colour, and the remaining HR-1 patches or the six SG grey steps for neutral references. Place the average of greys with 10–45% luminance at neutral 18% in Bradford coordinates. Supported colours also need luminance above 2.5% and coverage by the binned grey trajectory. Other colour pairs guard against drift across exposures.

## Where reproduction stops

[Seed construction](../../scripts/film/chart_inputs.py) starts at three Antitone fits in mathematical row order. Move `mixed_joint` a quarter of the way toward `s4_joint`, then add the full Kodak preference (`s4_kodak − s4_joint`). Rounding to 12 decimal places reproduces the pair in `200b97d8` exactly, checked against `seed_numeric_sha256` in [provenance](../../assets/scan/provenance.json).

The [simulation optimizer](../../scripts/film/README.md#film-basis-moments) needs both mixed and directional moment banks. The mixed bank is missing. The historical joint solutions survive as `fitted.npz:KJ` and `surplus.npz:s4J`; `surplus.npz:s4` includes the preference. The private directional moments (`s4.npz`, SHA-256 `a93e103ab61ec16f985aa8fd2464d7512e0d0fe03a10b2e22fd756a82972144c`) allow the individual S4 solves to be checked separately. Do not treat the three fitted pairs as observations from which the original simulation can be recovered.

The simulation used random seed 941612 and 250 synthetic spectra per Gaussian smoothing width (4, 8 and 15 samples). It normalized each to 18% luminance under D65, then exposed at −1, 0 and +1 EV. An additional white patch set Bradford balance separately per camera and exposure and was excluded from scoring. The nine-stock fit compared direct APD, white-light scans and RGB scans. Its held-out scanner corrections exclude the tested stock and camera brand and depend on an earlier empirical dye correction from private observations.

The scanner simulations used camera positions 22, 37, 44 and 63 in the zero-based camera order from `4bc21615:studies/scanner-characterization/cameras.csv`: Fujifilm GFX 100, Sony DSC-RX100M4, Sony ILCE-7RM4 and Pentax K-5. White light used the measured [Aputure STORM 700x at 5600 K](https://www.newsshooter.com/2026/04/02/aputure-storm-700x-review/) (`fixture-15-5600-spd`, index 7 in `ssi-fixtures.json`, SHA-256 `15b48a8c0785ce4e5587c401a730c305cc6f98ed4c2cca7efa7c5ba486f87a19`), not a blackbody. RGB used the first of two fitted scanner lights.

Keep external observations and generated chart archives local. Athanor measurements © 2024–2026 Paulo Cunha Martins – Alchemy Color, [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). See the [Academy notice](../../assets/spektrafilm/NOTICE-Academy-APD.txt) and [Spektrafilm credits](../../assets/spektrafilm/README.md).
