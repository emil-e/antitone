# Predicting how a scan reads film

**Match the model to what each channel measures.** The [installed fits](../../assets/scan/README.md) predict camera densities from net Academy printing densities (APD). A simultaneous RGB capture measures three sensor channels under one mixture of lights. An ordered RGB triple measures three lights, summing the sensor channels within each exposure. A third, separated model assumes that only the matching sensor channel contributes under each light.

For a white-light flatbed or dedicated scanner, see [Broadband scanners](broadband.md). That comparison tests the inverse with and without calibration evidence, including the effect of film controls.

## Test a model without the training bank

Use Python 3.12 with the [film dependencies](../../scripts/film/requirements.txt) and PyMuPDF 2.2 for PDF extraction. Supply the camera JSON files and LibRaw file [below](#camera-and-meter-sources), the Academy PDF and [Athanor 2027 at 826272ba](https://github.com/alchemy-color/athanor/tree/826272ba372b018f3051003bfff7f5e53a2feefe). The benchmark needs only `data/film_spectra/gold200_323_i1pro_transmission_b.cgats.txt` from that tree.

```sh
mkdir -p .cache
python -m scripts.film.benchmarks.scanner /path/to/athanor \
  --source /path/to/sources --academy /path/to/S-2008-002.pdf > .cache/scanner.csv
diff -u studies/scanner-characterization/baseline.csv .cache/scanner.csv
```

Use `--apd apd.csv` instead of `--academy` for the verified table. To score candidates, override any of the [coefficient files](../../assets/scan/README.md#coefficient-layout) with `--coefficients characterization.f64`, `--simultaneous simultaneous-rgb.f64` or `--summed summed-rgb.f64`.

### What the scores mean

The [benchmark](../../scripts/film/benchmarks/scanner.py) uses measured film transmission but **simulates both instruments**. In the Gold 200 i1Pro 3 readings, divide clear base and A3–A24 by no-film power. Omit the two flagged misreads and unreliable wavelengths below 410 nm. Interpolate optical density linearly at 410–730 nm and hold endpoints outside. Integrate transmission for APD and for each camera; take net log₁₀ density relative to the clear base after integration.

The [baseline](baseline.csv) reports RMS and 95th-percentile absolute error in optical density, weighting all 48 cameras, 22 patches and three channels equally. On CIE LED-V1, selecting the matching knot instead of 6500 K cuts RMS from .0440 to .0126; on LED-V2, from .0225 to .0109. D65 tests daylight against the 6500 K phosphor fit.

For RGB, pool both nominal emitter sets equally. Compare each reading with all three models, evaluating the separated model twice: with the camera matrix (`separated`) and with the triple’s [linear sRGB viewing transform](../../crates/core/src/source_recipe.rs) (`separated-srgb`).

- On simultaneous readings the matching fit reduces RMS from .0755 (separated) to .0413. Using that same fit on ordered sums gives .0877.
- On ordered sums the pooled fit gives .0430, versus .0493 with the viewing transform and .0545 with the camera matrix. It also beats the separated model on separated readings. The fits differ in training emitters as well as acquisition.

These scores test the forward polynomial, not the [runtime inverse](../../assets/scan/README.md#inversion). The film readings differ from the synthetic mixtures, but Gold, cameras and some lights overlap model development. Check transfer on [paired photographs](photographs.md). Film measurements © 2024–2026 Paulo Cunha Martins – Alchemy Color, [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/); the resampled comparison results retain those terms.

### Hold out a camera manufacturer

Add `--holdout .cache/donors/optics.npz` to the benchmark command after preparing the [optical donors](optics.md). This refits all RGB models on the same two nominal emitter sets, excluding each manufacturer in turn from regression and pooling. Read `all` as one prediction per held-out camera per patch, channel and lamp set. D850 is a subset of the Nikon fold.

- Simultaneous RMS is .0319 against .0778 for separated. Equalizing the emitters through clear Gold instead of at the empty gate (`simultaneous-base`) narrows the advantage to .0482 against .0701. For the D850 alone it nearly disappears: .0454 against .0473.
- On ordered sums the pooled fit (.0312) falls between the two separated predictions (.0303 with the viewing transform, .0321 with camera matrices). With emitter sets matched, these readings alone show no clear advantage for pooling.

## Camera and meter sources

In one local source directory, place:

- The 48 JSON files named in [cameras.csv](cameras.csv), directly from the Academy Software Foundation’s [rawtoaces-data camera directory](https://github.com/AcademySoftwareFoundation/rawtoaces-data/tree/e9b8503cf8a0641f40e5345d9757bde60c15f423/data/camera) at `e9b8503cf8a0641f40e5345d9757bde60c15f423`. Each file declares [Apache-2.0](../../licenses/Apache-2.0.txt). The reader checks the declaration, RGB channels, 380:5:780 nm grid and numerical digest of the ordered sensitivities.
- [LibRaw 0.22.3](https://github.com/LibRaw/LibRaw/blob/0.22.3/src/tables/colordata.cpp) `src/tables/colordata.cpp`, also available in the native build dependencies. The second CSV column names the exact maker and table entry, including manually selected aliases.

Supply [Academy S-2008-002 v1.1](https://github.com/aces-aswf/aces-core/blob/v1.0.3/documents/LaTeX/TB-2014-005/S-2008-002.pdf) separately. The [reader](../../scripts/film/scanner_inputs.py) checks the PDF, extracts pages 18–20 and verifies 186 numerical rows against the APD digest. Keep the table local with the [Academy notices](../../assets/spektrafilm/NOTICE-Academy-APD.txt).

## Fit a candidate

Prepare the [optical donors](optics.md). Add these inputs to the source directory:

- IES TM-30-15 source spectra [IESTM30_15_Sspds.dat](https://github.com/ksmet1977/luxpy/blob/8c4cace718d3aabf50f2dd5419374b42a7801d7e/luxpy/data/spds/IESTM30_15_Sspds.dat) from LuxPy. Keep the supplied file external; repository access alone does not establish redistribution rights.
- To reproduce the installed RGB fits: private `emitters.csv` (SHA-256 `12d2dcd5452677329becaebd6b21e0cab0c00b265629207bf5271fa7b933fb28`). Header `nm,r1,g1,b1,r2,g2,b2`, two sets of relative powers at 400:5:720 nm, zero outside. These are fitted shapes recovered up to per-channel scale from normalized bright-patch responses of an older capture-derived calibration, not measured device spectra. The original capture fit cannot be replayed from these curves.

```sh
python -m scripts.film.scanner_inputs --source /path/to/sources \
  --academy /path/to/S-2008-002.pdf --nominal-bands --output .cache/banks
python -m scripts.film.calibrate --bank .cache/banks/bank.npz \
  --apd .cache/banks/apd.csv --optics .cache/donors/optics.npz --output .cache/scan-fit
python -m scripts.film.calibrate --rgb-bank .cache/banks/rgb-bank.npz \
  --apd .cache/banks/apd.csv --optics .cache/donors/optics.npz --output .cache/rgb-fit
```

Use fresh destinations. **`--nominal-bands` reproduces the six white fits but changes all RGB fits.** It uses Gaussians centred at 665/525/455 and 650/540/450 nm, FWHM 20/35/22 nm. Both sets also drive the benchmark: scoring better on those same emitters is not evidence that they represent actual scanners better.

With the private file, omit `--nominal-bands` to fit separated RGB on both private sets and simultaneous and summed RGB on all four sets. All three files reproduce the [installed digests](../../assets/scan/provenance.json) in the pinned environment. This checks the derivation, not photographic accuracy.

### Comparing earlier results

The scanner at `4bc21615` also used 18 [Jiang et al. measurements](../../NOTICE.md) and read the Academy spectra via [Camera Spectral Sensitivities](https://cameraspectra.alexmihai.org/). All 48 Academy profiles match the direct JSON samples exactly. To reproduce the earlier comparison, use its code, source list, coefficients and baseline together. For a comparison on the current camera population, pass the older `characterization.f64` with `--coefficients`. This replaces the separated comparator as well as the white-light fit.

### What changes the fit?

- Preserve all 48 pairings, including repeated matrices (43 distinct): deduplication changes the regression weights. The matrix conversion rounds the inverse to float32 before adapting to AP1. Training uses the sum of the rounded sRGB primaries as white; the [chart replay](../film-basis/) uses the tabulated D65 vector. To replace camera spectra in a separate training directory use `--revised-sensitivities`; retain the original sources for comparison.
- [Colour](../../scripts/film/requirements.txt) supplies the CIE 1931 2° observer, D55, D65 and LED-V1/V2 on 380:5:780 nm. For the other whites, select TM-30 spectrum indices 174, 175, 254, 286, 295 and 296 (zero-based after wavelength). Apply an exponential tilt in reciprocal wavelength to reach the closest Planckian temperature in CIE 1960 uv. The [fit](../../scripts/film/fit.py) pools 4000, 5000 and 6000 K at 5600 K and keeps 6500, 9000 and 11000 K separate.
- The RGB bank scales sensitivities to match LibRaw D65 gains. For replay with the private curves, scale the 380 nm sample by D55(380)/D55(385): a historical recovery used the neighbouring ratio where its lamp had zero power. Use `--measured-edge` for a new fit. The nominal-only bank and benchmark always use measured sensitivities.
