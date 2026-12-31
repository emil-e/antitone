# Spectral reconstruction at film exposure

**Keep the shared [material and light reconstruction](../../assets/spektrafilm/README.md#named-colour-negatives) as the comparison point for named negatives.** Against direct spectral integration it lowers pooled RMS and 95th-percentile absolute error on both charts under both stock whites. Matching the observer’s XYZ alone leaves different possible film exposures: the [grey metamer control](../../scripts/film/test_exposure_benchmark.py) changes the spectrum without changing XYZ.

RMS error in stops, pooled over patches, layers and distinct exposure grids:

| Chart | Stock white | Hanatos, catalogue | Hanatos, bare | Installed |
| --- | --- | ---: | ---: | ---: |
| HR-1 | D55 | 0.347 | 0.383 | 0.224 |
| HR-1 | Incandescent | 0.382 | 0.485 | 0.258 |
| SG | D55 | 0.220 | 0.306 | 0.108 |
| SG | Incandescent | 0.286 | 0.399 | 0.110 |

The [baseline](baseline.json) breaks out RGB layers. On HR-1 under incandescent light, red RMS rises from 0.327 (catalogue) to 0.380 stops even as blue falls from 0.484 to 0.117. Compare within rows: the daylight and tungsten groups contain different stocks.

## What the comparison isolates

The [exposure benchmark](../../scripts/film/README.md#check-reconstruction-independently-of-development) integrates each reflectance × stock illuminant against bare stock sensitivities. Only the predictions go through CIE 1931 2° XYZ. Each layer is matched at a separate perfect diffuser; no patch fitting. Compare `formation` to `bare` to hold sensitivities fixed, or to `catalogue` for the whole source exposure recipe. The latter changes sensitivities as well as reconstruction.

The RGB input supplies neither a scene lamp spectrum nor a material label. The daylight estimate can help skies but compete with a surface of the same colour. Near the gamut boundary, rolling off chroma trades exact XYZ for smoother feasible spectra instead of forcing narrow peaks.

The reference bypasses reconstruction, but **the charts are not held out**. Athanor trained on both, and exploratory gamut and material/light blend choices used these chart families. The comparison tests the combined model, not the optimality of its settings. Use unseen materials and independently measured lighting to test transfer. A lower exposure error need not predict a better scan: film sensitivity, development and readout can compensate for one another.

## Reproduce

Use Python 3.12 with the [film dependencies](../../scripts/film/requirements.txt). Supply the two original `data/charts/*_i1Pro3_M0.cgats.txt` files under their paths in the [pinned Athanor tree](https://github.com/alchemy-color/athanor/tree/826272ba372b018f3051003bfff7f5e53a2feefe). From the repository root:

```sh
mkdir -p .cache
python -m scripts.film.benchmarks.exposure /path/to/athanor > .cache/exposure.json
diff -u studies/spectral-reconstruction/baseline.json .cache/exposure.json
```

To score a [candidate catalogue](../../scripts/film/README.md#colour-material-library) before installing it, add `--exposures .cache/formation-candidate` and write a separate report.

The [reader](../../scripts/film/benchmarks/athanor.py) checks file hashes, interpolates linearly from 10 to 5 nm and holds 730 nm through 780 nm. Selecting the files’ D50 `LAB_C` ≥ 4 limits repeated neutrals and gives 868 HR-1 patches (one more than Athanor’s training selection) and 81 SG. The [runner](../../scripts/film/benchmarks/exposure.py) scores exposure grids once each, including just one Portra 800 development variant. `projection_mismatches` lists any stock whose matrix or float32 grid fails exact regeneration from the checked prior. Inspect numerical differences before interpreting them as model changes.

Measurements and prior © 2024–2026 Paulo Cunha Martins - Alchemy Color (Athanor 2027); [Spektrafilm data and credits](../../assets/spektrafilm/README.md). The resampled comparison results retain [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/).
