# Training the dust detector

[Find dust](../../crates/dust-detection/src/search.rs) and the [measurement tool](measure.rs) share a [GPU reader](../../crates/dust-detection/src/photo.rs). It evaluates the immutable RAW capture in bounded regions at native resolution, before flat-field correction, repair, inversion or grading. Camera RGB is signed and unbalanced, with nominal white at 1. Spot measurements use the camera-to-AP1 matrix for unity white balance. Strand contrast and mask fitting use camera RGB directly.

Find dust groups spot and [strand](#learning-to-recognize-strands) suggestions for [review and approval](../../docs/editor.md#repair-and-find-dust). A suggestion does not choose a donor or commit a repair. The refit commands below are for spots only.

## What the spot classifier sees

1. **Find possible locations.** Within the crop's bounding rectangle, [compute log green](../../crates/dust-detection/src/nomination.rs) as `ln(clamp(65535 × G, 1, 65535))` from scene-linear AP1 green. Subtract a fine Gaussian blur (σ 1.6 original pixels) from a broader blur (σ 8). Normalize by local RMS response (σ 20) plus 0.012. Keep up to 1,200 strongest local maxima above 1, excluding the frame and crop edges. There is no input downsampling.
2. **Measure each location.** The [local measurements](../../crates/dust-detection/src/features.rs) compare the dark core to its surroundings at three radii and trace the connected dark shape at two contrast levels. The [wider measurements](../../crates/dust-detection/src/surround.rs) look for similar shapes and contrasts 52–96 original pixels away. This helps distinguish a speck from repeated scene detail. The model learns how strongly to use these measurements; a nearby repetition does not automatically disqualify a candidate.
3. **Rank for review.** Standardize the 42 measurements, clip each to ±5, then apply the [logistic coefficients](../../crates/dust-detection/model/classifier.json). The score is a decision value, not a calibrated probability. Keep the highest-scoring candidate within a 32-pixel suppression radius. Sensitivity filters this ordering by score rather than imposing a per-photo quota.

## Refit or check the spot model

Run [native setup](../../docs/build-and-run.md#build-and-run) before building. Both `dust-measure` modes require a GPU; the Python scripts work from saved tables. Supply a JSON array of four crop corners in **original source pixel coordinates**, including the active-area origin, before canvas orientation. Output points use the same coordinates. `features` reports ordered feature vectors before suppression; `rank` reports scores after suppression with the bundled weights.

```sh
cargo build --release -p antitone-dust-detection --example dust-measure --features measure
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

## Learning to recognize strands

The strand detector aims to add removable marks without filling review lists with photographed lines. The training question (“is this a strand?”) and the editing question (“would you remove this?”) have different answers for a speck. Keep the original editing judgment, optional subtype and feature identity together:

| Reviewed target | Use in a strand comparison |
| --- | --- |
| M, strand | Positive site; useful suggestion |
| M, other dust | Non-strand site; **still a useful suggestion** |
| M, unspecified | Useful suggestion; subtype unknown |
| L | Unwanted suggestion at this target |
| ? / ungraded | Uncertain judgment / no judgment; keep separate |

A site label is not a segmentation mask. A strand can lie across peeling paint, fur or wire. Labeling the surroundings as scene pixels, or treating the whole patch as a clean synthetic background, can train against the very distinction the model needs to learn. Keep unmarked pixels unknown. Neither a catalog stroke nor an unchecked box in the editor is an adjudicated subtype label.

### Why keep the local CNN and the context verifier?

The corrected baseline uses a CNN trained from scratch with site labels, partial real pixel labels and paired synthetic insertions. Its local-only readout is a cheap filter; the final readout uses the same local features **plus** frozen DINOv2 detail and wider-context features. Spots bypass the filter. The CNN's response map is recognition evidence, not the editor's repair mask.

The reason to keep DINO is whole-photo behavior, not a better score at known centers. On 48 ordinary photos from 12 familiar rolls, the full model gave 281 grouped items versus 2,193 for local-only at their respective calibrated cutoffs. Even at 281 visits each, the full model found at least 15 more distinct removable marks in the blind comparison. The local filter skipped 96.2% of DINO locations without changing a default list on those photos, but rejected one full-model positive on the separate calibration panel. Compare a new cascade to its **ungated** counterpart to detect this failure.

More labels or finer spatial features did not automatically improve the ranking. Adding 46 subtype-informative site labels raised admissions at 22 omitted-roll strand centers from 10 to 17, yet tripled raw visits on 20 previously checked photos (132 to 398). At equal pooled workload the enriched model found fewer known removable marks and more non-dust. Holding the final classifier's training labels fixed while changing the CNN was enough to reproduce the flood. These are matched comparisons on familiar material, not evidence against adding expert labels or changing the architecture.

### What would make the next comparison informative?

- **Acquire contrasts on fitting rolls.** Seek independently located missed strands on textured backgrounds and confirmed high-ranking photographed lines that the current model actually confuses with them. Repeated points on one crack are one feature, not a diverse negative set. Check the complete photo before calling a supplied-center rejection a miss: a different center on the same strand may already be suggested.
- **Assign roles before inspecting images.** Keep whole rolls together, check for rescans, and distinguish fitting, stopping, cutoff calibration and final comparison. Fresh captures on familiar rolls are not new-roll evidence. Preserve the existing review cohorts for comparisons, not fitting or threshold selection.
- **Replay before changing anything.** Match the baseline's initialization, sampling, synthetic backgrounds, partial masks, stopping rule and calibration. Compare a data-only change first; test architecture on identical data. Synthetic before/after pairs can isolate a response to an insertion but cannot demonstrate recognition of natural marks.
- **Evaluate the actual review.** Freeze the model and cutoff, then search complete photos with the spot path unchanged. Review registered native detail and context, unaided before reveal, with complete primary lists before comparison-only targets. Report distinct M/L/? and ungraded features, repeats, empty and worst lists, and concentration by photo and roll. Compare both at calibrated cutoffs and at equal *pooled* review workload; the latter is diagnostic, not a per-photo quota. Separate nomination misses, classifier rejections, grouping errors and incomplete heals.

The [Dust manifest](../../crates/dust-detection/model/inference.sha256) pins the local CNN and verifier graphs. To regenerate them from the [frozen TorchScript graphs](../../crates/dust-detection/model/export/), run the [Dust exporter](../../crates/dust-detection/scripts/export-onnx.py) with PyTorch 2.15.0, ONNX 1.23.2 and onnxsim 0.8.1:

```sh
python crates/dust-detection/scripts/export-onnx.py .cache/dust-onnx
```

Compare gate/admission decisions and full ordered review lists before replacing a graph and updating its hash. The shared encoder has a separate [provenance record](../../crates/dinov2/model/PROVENANCE.md).
