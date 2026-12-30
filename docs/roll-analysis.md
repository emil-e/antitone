# Analyze roll: estimating a starting grade

Analyze estimates a roll’s film base and exposure as a starting point for grading. For colour negatives it also fits channel balance and photographic white balance. The selected material determines which estimates apply, even when a colour picture has little colour variation.

Where [processing](processing.md) transforms pixels using supplied settings, analysis estimates those settings from sample images:

```text
eligible original camera samples with accepted flat-field correction
  → film-base reference and picture-shadow guard for shared Dmin
  → colour only: corrected density tails and roll plane for Gamma Balance
  → ungraded working positive
  → colour only: shared Film WB
  → median picture luminance for shared Film EV; Photo EV zero
```

## 1. Choose what to sample

The [GPU sampler](../crates/core/src/scan/analysis/sites.rs) gathers two grids from one capture: up to 1024 pixels on the long edge for regions and statistics, 384 for photo inference. Each independently selects the original site nearest each cell centre, preserving the frame offset without averaging film and holder together. Frames up to 384 pixels on the long edge share one grid.

Both hold signed, unbalanced f32 camera RGB with nominal white 1. Development includes embedded optical corrections. Analyze applies the roll flat field at the original site centres when measuring.

Picture statistics use a fixed two-dimensional pattern of up to 8,192 sites per frame, filtered by eligibility. A narrow rebate can fall between those rows. For rebate statistics the [sampler](../crates/core/src/scan/analysis/input.rs) instead marks eligible sites across the grid in a bitmap. It takes all of them up to 8,192 per frame; above that it divides the eligible population in raster order into equal-count bins and varies the offset deterministically within each bin. This limits the influence of a wide border without missing a thin one. Neither selection needs a new capture when the picture window changes.

Spatial support excludes the holder and unsuitable material. Pooled density and colour statistics limit the influence of isolated extremes.

**Analyze roll…** in Conversion's Calibration section requests [shared film/picture metadata and automatic sampling windows](spatial-metadata.md), then fits from the available pictures. If none have a window, it opens **Set picture area for roll**, also available directly beside Analyze. Draw one area inside the picture on an uncropped scan. Browse other photos to check it, then choose **Analyze roll**. Moving or resizing the outline anywhere changes it for the entire roll.

The [roll search](spatial-metadata.md#preparation-and-common-dimensions) shares film colour and nominal dimensions but fits picture and holder position and rotation separately for each scan. A measured frame can supply a sampling window, as can picture content without a visible border. Neither a statistical window nor a holder edge establishes a crop.

The selection maps proportionally between developed frames, independently of display orientation and project crops. It replaces inferred picture bounds for this run. Measured picture edges still keep known rebate out of the picture, and film, material and holder restrictions still apply. The selection supplies no evidence of clear film and does not change Auto-crop.

When framing supports a film-base colour, Analyze uses it to distinguish likely clear film, attenuated film and excluded cells in the spatial preview. The full sample footprint and a source-scaled safety band must fit the mask. A bright opening can be excluded without identifying a sprocket pattern. The preview supplies eligibility, never the numerical samples. A photo can supply rebate samples, picture samples, both or neither; any installed grade applies to every ordered photo.

## 2. Measure film base

**Measured film base** is the per-channel median of at least 64 clear-film samples on the rebate side of measured picture boundaries, pooled across the roll.

When too little rebate qualifies, Analyze estimates the reference from [picture shadows](../crates/core/src/roll_analysis/gpu/fit/picture_base.rs). Each frame contributes the eighth-highest median per channel from eligible disjoint 3×3 patches on the statistical grid. These medians discount isolated bright defects. The corrected sites need not be adjacent source pixels. To reject flat pictures, each channel also needs eight patches below 80% of its estimated reference. The frame with the largest product of the three channel estimates supplies the whole reference. If neither method yields a usable reference, the grade stays unchanged.

Analyze reports when it uses shadows. Even a consistent shadow can retain dye: the picture alone cannot establish absolute film density. Prefer a manual Dmin pick on clear film when available.

### Protect supported picture shadows

Residual shading can make picture shadows transmit more light than the reference, even with [flat-field correction](flat-field.md). The [guard](../crates/core/src/roll_analysis/gpu/fit/shadows.rs) measures transmission before inversion: `scan / base` per channel for colour, `sum(scan) / sum(base)` for B&W.

Taking the strongest patch across a roll also selects for grain and scan noise. Analyze estimates their scatter from absolute transmission differences between consecutive rebate samples within each frame. It skips pairs more than eight statistical grid steps apart so a jump between opposite edges doesn’t count as noise. The scatter estimate σ is the pooled upper median difference divided by 0.953873, the median absolute difference of two independent standard normal samples.

For positive excess `e` above 1×, the guard uses `√max(0, e² − (2.25σ)²)`. This empirical discount suppresses small fluctuations while retaining most of a strong signal. Colour takes the largest remaining excess at each site. The guard applies no discount with a picture-derived base or fewer than 33 local pairs.

Analyze takes the median in each overlapping 3×3 grid patch whose full footprint lies inside eligible picture support. This admits narrow shadows but rejects isolated specks. Patches with a median above 2× before discount are rejected as possible leaks. The largest supported excess across the roll raises all base channels by the same factor, preserving film-base colour. A small safety margin applies only when raising the base, with a final limit of 2×. Raising the shared base can lift blacks elsewhere on the roll.

## 3. Fit channel gamma from the measured spans

For colour negatives, the [photographic graph](../crates/core/src/photographic/graph/camera_response.rs) converts each sampled site to corrected densities using guarded Dmin, the selected scan light and that photo’s camera-to-AP1 matrix for unbalanced light. Scanner correction mixes channels, so combining three independent camera-light quantiles before correction would describe a different colour.

Each channel’s span is its **99.5th percentile corrected density**, measured before Gamma Balance and record separation. Contributing photos supply equal sample counts. The fit uses the largest set with enough combined samples to resolve the tail, so a tiny window cannot reduce precision for the whole roll.

The three spans give an initial neutral direction. Normalizing them to unit geometric mean leaves the characteristic in charge of overall contrast. Each span must be positive and distinguishable from zero. If the initial balance exceeds the control range, Analyze keeps the incoming balance.

The [roll plane](../crates/core/src/roll_analysis/density_plane.rs) constrains one component of that direction. Analyze centres each contributing picture’s densities separately and averages the covariance matrices with equal weight. This excludes differences in average exposure and colour between photos. The least-variance direction is the plane normal: we expect less scene variation across the plane than along it.

To measure the smallest adjustment, Analyze maps densities balanced by the initial spans through the film matrices to relative cone changes near neutral. It moves the neutral ray onto the plane at constant mean, preserving the component along the plane, then converts back to Gamma Balance. If the samples don’t resolve a plane or the adjustment cannot produce valid divisors within range, the initial balance stands.

## 4. Set shared photographic WB

For colour negatives, the GPU evaluator applies the fitted inversion to the corrected photo grid, producing working AP1 before Film WB, EV and creative stages. The fixed capture pose uses the scan transform and captured photo orientation, not a crop or any accepted Photo turns. Analysis uses the supported picture window to prepare a luminance-normalized, chroma-centred RGB image for the 336-pixel DINOv2 input.

The WB head predicts patch chroma from the aligned photo tokens. Each photo supplies one vote: the mean difference between predicted and observed patch chroma. Analyze takes the median along each of two chromatic axes: across and along the fitted plane in cone space. Without a usable plane it takes Warmth and Tint medians directly. The result is bounded in Warmth and Tint after conversion back to the controls.

Only when no photo supplies a usable vote does Analyze fall back to statistical WB. It centres each photo’s mean log-cone chroma from the original-site working positives and takes the median correction across photos. If that estimate is also unavailable, the grade stays unchanged.

The same encoder pass supplies quarter-turn suggestions for [Auto Orient roll](editor.md#auto-orient-roll-applies-photo-turns-directly). Auto Orient uses automatic picture windows and the installed Film inversion, whether set manually or by Analyze. The commands share predictions when picture evidence and inversion match. For B&W, Auto Orient runs the orientation head alone and Analyze skips photo inference entirely.

## 5. Meter one exposure for the roll

The meter uses the ungraded AP1 samples, with the final Film WB for colour and no WB for B&W. A signed AP1 channel can still contribute positive luminance. Each photo supplies one median of its positive luminances. Analyze takes the median of those frame medians and sets Film EV to place it at 0.18 in working space, within the control’s range. Looks and display rendering come later.

Every photo receives the same gain and starts at **0 Photo EV**. This preserves relative brightness across the roll. Use Conversion exposure to adjust the whole roll and Photo exposure for individual exceptions.

## Preparation and fitting

The document owns [Analyze](../crates/editor/src/editor/analysis.rs), which installs its tool and requests shared regions. During review, the tool follows the Viewer’s current photo but keeps its own zoom and drag. Browsing resets those controls while preserving the roll-wide selection and filmstrip outlines.

Automatic Analyze acquires a [project edit](editor.md#accepted-state-and-drafts) before preparing regions, after any replacement confirmation. If no picture window is available it drops the edit and opens manual review.

Manual review holds only a draft. Undo during review affects the fit. **Analyze roll** checks the source-keyed windows against the current roll and acquires the edit with the accepted settings and correction.

The document’s [source sampler](../crates/editor/src/editor/source_sampling.rs) joins requests for the same capture and publishes both grids together after tiled readback. They retain up to 13.69 MiB of RGB per source on the CPU without pinning decoded sensor data.

Changing the flat field, interpretation, picture support or pose can require a new prediction while reusing the grids. Reopening starts without retained grids or analysis.

The [photo analysis service](../crates/editor/src/editor/photo_analysis.rs) joins compatible fits and shares the photo-prediction cache across commands. Closing the document releases the cache. Each command validates its own result before editing the project.

## Install the baseline, not a partial result

Analyze replaces Dmin, Film EV and all Photo grading. For colour it also sets Gamma Balance and Film WB. B&W leaves stored Film WB intact for a return to colour. Each analyzed photo starts with one global layer at default settings, including zero exposure and WB. Its non-reusing ID allocator is retained.

If a photo has nondefault adjustments or additional layers, automatic Analyze asks before starting work. Manual selection shows the same consequence beside its confirmation action. Analyze preserves the chosen material, characteristic, scan light, correction, orientation and framing. The result is one undoable history entry; the selection is not saved.

Core checks the fit against each photo’s correction and, for colour, its camera matrix. Fitting is modal. Success commits the original edit; failure, cancellation or supersession leaves the grade and multi-selection alone.

Replacing the tool retires its action but leaves shared region preparation running. Explicit Cancel can stop preparation that Analyze started. During area calculation and fitting, feedback stays visible until workers acknowledge cancellation.

## Where the estimate can fail

Faint/off-image or scene-confounded boundaries can defeat area suggestions; holder fuzz and narrow rebates remain uncertain at bounded evidence resolution. A damaged frame can still dominate individual density tails, and correlated scene colour can bias the spans, plane and WB. Check the grade across the roll and retry with a shared picture area if necessary.

## Working on this area

- [Original camera evidence](../crates/core/src/scan/analysis/input.rs) and [GPU camera sampling](../crates/core/src/roll_analysis/gpu/sampling.rs): eligible original pixels.
- [Core Film fit](../crates/core/src/roll_analysis/gpu/fit.rs) and [photo inference](../crates/core/src/photo_inference.rs): eligible sites, provisional inversion, photo heads, and numerical grade validation.
- [Spatial hypotheses](../crates/core/src/scan_regions.rs), [shared preparation](../crates/editor/src/editor/spatial/preparation.rs) and [document retention](../crates/editor/src/editor/document_scope.rs): reusable source-owned support and original sampling inputs.
- [Editor Analyze](../crates/editor/src/editor/analysis.rs): tool interaction, review assembly, awaited preparation, cancellation acknowledgement and atomic installation of the grade.
- [Editor fit orchestration](../crates/editor/src/editor/roll_fit.rs): captured inputs, worker scheduling and prediction reuse.
- [Density and baseline tests](../crates/core/src/roll_analysis/anchor_spans/tests.rs), [GPU camera sampling tests](../crates/core/src/roll_analysis/gpu/sampling/tests.rs) and [editor tests](../crates/editor/src/editor/analysis/tests.rs): synthetic recovery, abstention, original-coordinate eligibility and transaction behavior.

Use [development checks](development.md#roll-analysis) for changes and [diagnostics](diagnostics.md#analyze-roll) for real-RAW exercises.
