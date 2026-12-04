# Training the dust detector

The [detector](../../crates/dust-detection/src/lib.rs) ranks possible defects in unhealed, scene-linear AP1 transmission before inversion or grading. The editor supplies native rows and the four crop corners in the original raster. It owns [review and approval](../../docs/editor.md#provisional-dust-cleanup); a suggestion is a location, not a repair or a donor.

## What the classifier sees

1. **Find possible locations.** Within the crop's bounding rectangle, subtract a fine Gaussian blur of log green (σ 1.6 original pixels) from a broader blur (σ 8). Normalize by local RMS response (σ 20) plus 0.012. Keep up to 1,200 strongest local maxima above 1, excluding the frame and crop edges. There is no input downsampling.
2. **Measure each location.** The [local measurements](../../crates/dust-detection/src/features.rs) compare the dark core to its surroundings at three radii and trace the connected dark shape at two contrast levels. The [wider measurements](../../crates/dust-detection/src/surround.rs) look for similar shapes and contrasts 52–96 original pixels away. This helps distinguish a speck from repeated scene detail. The model learns how strongly to use these measurements; a nearby repetition does not automatically disqualify a candidate.
3. **Rank for review.** Standardize the 42 measurements, clip each to ±5, then apply the [logistic coefficients](../../crates/dust-detection/model/classifier.json). The score is a decision value, not a calibrated probability. Keep the highest-scoring candidate within a 32-pixel suppression radius. Sensitivity filters this ordering by score rather than imposing a per-photo quota.

## Refit or check a model

Use the same [measurement implementation](measure.rs) for fitting and inference. For a private scan, supply a JSON array of four crop corners in **original developed pixel coordinates**, including the active-area origin, before canvas orientation. The executable uses unity white balance for negative development. Its `features` output holds the original point and ordered feature vector before suppression; `rank` outputs points and scores after suppression with the bundled weights.

```sh
cargo build --release --example dust-measure --features raw,dng-sdk,gpu
target/release/examples/dust-measure features private/scan.ARW private/corners.json > private/frame.json
python -m pip install -r scripts/find-dust/requirements.txt
python scripts/find-dust/test_training.py
python scripts/find-dust/train.py private/manifest.json private/candidate.json
python scripts/find-dust/calibrate.py private/manifest.json private/candidate.json
```

Keep inputs, labels, feature tables and catalog references private. Split **whole rolls** before extracting tables. In the manifest each record names its `roll`, `split` (`train`, `validation`, `test` or `reserve`) and a `table` relative to the manifest. Fitting opens training tables only; calibration opens validation tables only. For example, a training record can look like:

```json
{"roll":"roll-a","split":"train","table":"frame.json","marks":[[[4200,2500]],[[5200,3100],[5206,3102]]],"reviews":[[[3131,2407],"N"]]}
```

`marks` are manual target points or polylines, not donor positions. Assign the closest candidate within 16 original pixels of each mark as a positive, counting a candidate only once. `reviews` grade exact nominated points: likely defect (`Y`), likely scene detail (`N`), or uncertain (`U`). Omit contradictions between manual targets and negative reviews. An unmarked location by itself is not a negative label. In saved projects distinguish manual repairs from accepted detector suggestions; the latter reflect the model's selection.

The [fit](train.py) balances the two classes and, within each class, the contributing rolls. It includes a squared-weight penalty on the standardized measurements and leaves the intercept unpenalized. The shipped model used 470 positives and 120 reviewed negatives from 44 training rolls. Only aggregate coefficients are bundled, not the private dataset.

[Calibration](calibrate.py) proposes a default cutoff for a pooled validation budget (eight per photograph on average) after suppression. Inspect per-roll counts, empty lists and longer lists at the actual cutoff. Compare distinct manual targets and blind reviews of suggestions on identical photographs at equal review cost. Freeze representation, weights and cutoff before the final reserve check. Keep scanner results separate from camera-scan evidence. To check a candidate, replace the model JSON and calibrated cutoff on a test branch, rebuild, and compare `rank` with the offline ordering on development inputs before opening a reserve.
