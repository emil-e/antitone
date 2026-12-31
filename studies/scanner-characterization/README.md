# Predicting how a camera reads film

**A light’s spectrum matters even at a fixed camera matrix.** The [installed fit](../../assets/scan/README.md) predicts camera densities from net Academy printing densities (APD). Temperature selects an average response, not a particular lamp. A separated RGB exposure measures each channel under its own emitter; simultaneous capture lets every channel see all three emitters. Changing the emitter balance cannot turn one acquisition into the other.

## Test a model without the training bank

Use Python 3.12 with the [film dependencies](../../scripts/film/requirements.txt) and PyMuPDF 2.2 for PDF extraction. Supply the camera CSVs and LibRaw file [below](#camera-and-meter-sources), the Academy PDF and [Athanor 2027 at 826272ba](https://github.com/alchemy-color/athanor/tree/826272ba372b018f3051003bfff7f5e53a2feefe). The benchmark needs only `data/film_spectra/gold200_323_i1pro_transmission_b.cgats.txt` from that tree.

```sh
mkdir -p .cache
python -m scripts.film.benchmarks.scanner /path/to/athanor \
  --source /path/to/sources --academy /path/to/S-2008-002.pdf > .cache/scanner.csv
diff -u studies/scanner-characterization/baseline.csv .cache/scanner.csv
```

Pass `--coefficients /path/to/characterization.f64` to score a candidate. Use `--apd apd.csv` instead of `--academy` if you have the verified table. A separate experimental simultaneous model can be compared on both RGB acquisitions with `--simultaneous` (ten rows of 27 doubles, same feature and term order).

### What the scores mean

The [benchmark](../../scripts/film/benchmarks/scanner.py) uses measured film transmission but **simulates both instruments**. In the Gold 200 i1Pro 3 readings, divide clear base and A3–A24 by no-film power. Omit the two flagged misreads and unreliable wavelengths below 410 nm. Interpolate optical density linearly at 410–730 nm and hold endpoints outside. Integrate transmission for APD and for each camera; take net log₁₀ density relative to the clear base after integration.

Score predicted minus simulated camera density, pooling the 48 cameras, 22 patches and three channels equally (both nominal RGB sets for RGB). The [baseline](baseline.csv) gives RMS and 95th-percentile absolute error in optical density. On CIE LED-V1, selecting the matching knot instead of 6500 K cuts RMS from .0430 to .0128; on LED-V2, from .0217 to .0111. D65 tests daylight against the 6500 K phosphor fit. The separated model’s RMS rises from .0548 on separated readings to .0756 on simultaneous ones, though its 95th percentile falls.

This tests the forward polynomial, not the [runtime inverse](../../assets/scan/README.md#inversion). The film measurements are separate from synthetic training mixtures, but Gold, cameras and some lights overlap model development. Check transfer on paired real captures before changing a default. Film measurements © 2024–2026 Paulo Cunha Martins – Alchemy Color, [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/); the resampled comparison results retain those terms.

## Camera and meter sources

In one local source directory, place:

- The 48 CSV filenames in [cameras.csv](cameras.csv) under their original names, from `https://cameraspectra.alexmihai.org/spectra-data/`. These are the Wētā/Academy RAW to ACES sets. The [index](https://cameraspectra.alexmihai.org/) labels the bundle Apache-2.0 with permission status unknown. The reader checks the ordered spectra as one numerical array.
- [LibRaw 0.22.3](https://github.com/LibRaw/LibRaw/blob/0.22.3/src/tables/colordata.cpp) `src/tables/colordata.cpp`, also available in the native build dependencies. The second CSV column names the exact maker and table entry, including manually selected aliases.

Supply [Academy S-2008-002 v1.1](https://github.com/aces-aswf/aces-core/blob/v1.0.3/documents/LaTeX/TB-2014-005/S-2008-002.pdf) separately. The [reader](../../scripts/film/scanner_inputs.py) checks the PDF, extracts pages 18–20 and verifies 186 numerical rows against the APD digest. Keep the table local with the [Academy notices](../../assets/spektrafilm/NOTICE-Academy-APD.txt).

## Fit a candidate

Prepare the [optical donors](optics.md). Add these inputs to the source directory:

- Jiang et al., RIT [camera database](https://www.gujinwei.org/research/camspec/db.html), [camspec_database.txt](https://www.gujinwei.org/research/camspec/camspec_database.txt) ([CC BY-NC-SA 4.0](https://creativecommons.org/licenses/by-nc-sa/4.0/)). The last 18 names in the CSV select records. Interpolate 400:10:720 nm linearly, clip negative values and zero the exterior. Review the noncommercial and share-alike terms before reuse or distribution; the status of fitted coefficients is a separate question.
- IES TM-30-15 source spectra [IESTM30_15_Sspds.dat](https://github.com/ksmet1977/luxpy/blob/8c4cace718d3aabf50f2dd5419374b42a7801d7e/luxpy/data/spds/IESTM30_15_Sspds.dat) from LuxPy. Keep the supplied file external; repository access alone does not establish redistribution rights.
- For historical RGB only: private `emitters.csv` (SHA-256 `12d2dcd5452677329becaebd6b21e0cab0c00b265629207bf5271fa7b933fb28`). Header `nm,r1,g1,b1,r2,g2,b2`, two sets of relative powers at 400:5:720 nm, zero outside. These are fitted shapes recovered up to per-channel scale from normalized bright-patch responses of an older capture-derived calibration, not measured device spectra. The original capture fit cannot be replayed from these curves.

```sh
python -m scripts.film.scanner_inputs --source /path/to/sources \
  --academy /path/to/S-2008-002.pdf --nominal-bands --output .cache/banks
python -m scripts.film.calibrate --bank .cache/banks/bank.npz \
  --apd .cache/banks/apd.csv --optics .cache/donors/optics.npz --output .cache/scan-fit
```

Use fresh destinations. **The command above reproduces the six white fits and deliberately changes RGB.** It substitutes Gaussians centred at 665/525/455 and 650/540/450 nm, FWHM 20/35/22 nm. Both sets also drive the benchmark: scoring better on those same emitters is not evidence that they represent actual scanners better.

Omit `--nominal-bands` with the private file to replay all seven blocks. In the pinned environment the largest absolute difference from the [installed coefficients](../../assets/scan/characterization.f64) was 1.8 × 10⁻¹⁵ for white and 1.5 × 10⁻¹³ for separated RGB. Compare as little-endian float64 reshaped to 10 × 7 × 27, taking the maximum over features and terms per block. The archive and coefficient file hashes differ from [production](../../assets/scan/provenance.json); this is numerical agreement, not identical files or a measure of photographic accuracy.

### What changes the fit?

- Preserve all 66 pairings, including repeated matrices (59 distinct): deduplication changes the regression weights. The matrix conversion rounds the inverse to float32 before adapting to AP1. Training uses the sum of the rounded sRGB primaries as white; the [chart replay](../film-basis/) uses the tabulated D65 vector. To replace camera spectra in a separate training directory use `--revised-sensitivities`; retain the original sources for comparison.
- [Colour](../../scripts/film/requirements.txt) supplies the CIE 1931 2° observer, D55, D65 and LED-V1/V2 on 380:5:780 nm. For the other whites, select TM-30 spectrum indices 174, 175, 254, 286, 295 and 296 (zero-based after wavelength). Apply an exponential tilt in reciprocal wavelength to reach the closest Planckian temperature in CIE 1960 uv. The [fit](../../scripts/film/fit.py) pools 4000, 5000 and 6000 K at 5600 K and keeps 6500, 9000 and 11000 K separate.
- With the private curves, preparation also writes an experimental `rgb-bank.npz` with both fitted and both nominal sets. Scale sensitivities to match LibRaw D65 gains; balance each emitter by its own channel’s empty-gate flux before summing for simultaneous capture. For replay only, scale the 380 nm sample by D55(380)/D55(385): a historical recovery used the neighbouring ratio where its lamp had zero power. Use `--measured-edge` for a new fit. The benchmark always uses measured sensitivities.
