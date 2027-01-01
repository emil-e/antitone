# RGB acquisitions on the same negatives

**Which estimates stay close to selecting one sensor plane per exposure?** [Trichroma Lab’s comparison](https://trichromalab.com/compare/frontier-vs-narrowband) supplies Scanlight and Cute New Design archives with 28 common scenes across five stocks. Use Scanlight’s complete second ColorPlus scan and omit its unmatched Fuji and Vision3 frames. Each lamp provides three separate GFX100S exposures per negative. Take R under red, G under green and B under blue, then invert with the separated fit and LibRaw’s GFX 100 matrix (shared with the 100S). This comparator favours reusing that fit. It measures agreement, not accuracy against a printing densitometer; compare the [spectral tests](README.md) separately.

## What the camera measures

The [benchmark](../../scripts/film/benchmarks/scanner_photographs.py) subtracts the RAF black level and averages 64 × 64 photosites per cell, weighting the two green planes equally. This coarse sampling avoids a demosaic; it assumes the film stayed still. Each cell has three exposures by three sensor channels:

- **Summed:** add the three sensor channels within each exposure, as for an [ordered RGB source](../../docs/processing.md#ordered-rgb-source-measurements). Compare the pooled `summed` model with `separated` using the physical GFX 100 matrix and `separated-srgb` using the synthetic viewing matrix.
- **Simultaneous:** add exposures within each sensor channel, first scaling each emitter to equal centre intensity on its matching photosites without film. Compare `simultaneous` with `separated`, both at the GFX 100 matrix. This synthesizes all-on illumination from real signals; it cannot reproduce single-exposure noise, clipping or changes in emitter output.

Combine the empty-gate exposures (DSCF0007–9) the same way before dividing. Estimate clear base per frame from three bright rebate columns selected by the green plane, excluding open gate. For each of 11,700 interior cells take base-relative optical density, then apply the [scanner inverse](../../assets/scan/README.md#inversion).

## Reading the results

Each pair gives RMS difference in net APD over all cells and channels, **direct / after fitting scales**. The second score fits one multiplier per channel by least squares on the *other* frames of the same stock and lamp. This tests how much disagreement remains after a transferable slope adjustment. Only that adjustment holds out the frame; the scanner fits include the camera family.

| Capture | Model | Scanlight | Cute New Design |
| --- | --- | ---: | ---: |
| Summed | Separated, GFX | .00759 / .00280 | .01959 / .00464 |
| Summed | Separated, sRGB | .01168 / .00363 | .02372 / .00547 |
| Summed | Pooled | .01367 / .00295 | .02178 / .00531 |
| Simultaneous | Separated, GFX | .03416 / .02836 | .03282 / .02362 |
| Simultaneous | Simultaneous, GFX | .02178 / .01013 | .02208 / .00638 |

The simultaneous fit reduces adjusted error on all 56 lamp–frame pairs, but **direct error rises on Cute ColorPlus** (.02168 to .02264). Pooled sums beat the sRGB control after adjustment on 28/28 Scanlight and 13/28 Cute frames, yet beat the GFX control on only 8 and 0 respectively. Without adjustment, pooling increases the Scanlight gap even against sRGB.

The [per-stock results](photographs.csv) include direct 95th-percentile absolute error and frame counts with lower adjusted RMS than each separated control. Blank counts mean no comparison. To recover the table, average squared RMS weighted by frame count, then take the square root.

## Replay

Use NumPy 2.4.4 and rawpy 0.27.0 (tested on Python 3.13). Supply the original `Trichroma_Frontier_vs_NarrowbandLights_SCANLIGHT.zip` and `Trichroma_Frontier_vs_NarrowbandLights_CUTE-NEW-DESIGN.zip` locally. The archive notes describe acquisition but give no redistribution terms. Keep the photographs private. The reader checks the RAF name and CRC lists and decodes each triple in parallel. Limit nested threads on a shared machine:

```sh
mkdir -p .cache
OMP_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1 VECLIB_MAXIMUM_THREADS=1 \
  python -m scripts.film.benchmarks.scanner_photographs /path/to/archives > .cache/photos.csv
diff -u studies/scanner-characterization/photographs.csv .cache/photos.csv
```

Pass `--summed` or `--simultaneous` with a candidate coefficient file to compare it against the same reference. Replacing `--coefficients` changes the separated comparator too.
