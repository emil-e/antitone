# Analyze roll: estimating a starting grade

Analyze turns a roll of negative scans into a shared colour and exposure baseline. It aims to make manual grading start from somewhere useful—not to finish every image or measure the film's physical response.

The distinction from [processing](processing.md) matters: processing transforms pixels using supplied settings; analysis **estimates those settings** from sampled images.

```text
eligible camera samples
  → film-base reference and independent-channel dense tail
  → density spans for channel balance; picture shadows for effective Dmin
  → bounded working positive; shared photo inference for Film WB and optional turns
  → median picture luminance for shared Film EV; Photo EV zero
```

## 1. Choose what to sample

Analysis retains two regular grids of uncorrected original camera samples: up to 1024 pixels on the long edge for regions and statistics, and up to 384 for photo inference. Both capture camera RGB f32 directly at original sites from the same development lease. A small source can share one grid. Accepted scan correction is evaluated at the original coordinates when measurements are requested.

Picture statistics use a fixed two-dimensional pattern of up to 8,192 sites per frame, filtered by eligibility. A narrow rebate can fall between those rows. For rebate statistics the [sampler](../crates/core/src/scan/analysis/input.rs) instead marks eligible sites across the grid in a bitmap. It takes all of them up to 8,192 per frame; above that it divides the eligible population in raster order into equal-count bins and varies the offset deterministically within each bin. This limits the influence of a wide border without missing a thin one. Neither selection needs a new capture when the picture window changes.

Spatial support excludes the holder and unsuitable material. Pooled density and colour statistics limit the influence of isolated extremes.

**Analyze roll…** in Conversion's Calibration section requests [shared film/picture metadata and automatic sampling windows](spatial-metadata.md), then fits from the available pictures. If none have a window, it opens **Set picture area for roll**, also available directly beside Analyze. Draw one area inside the picture on an uncropped scan. Browse other photos to check it, then choose **Analyze roll**. Moving or resizing the outline anywhere changes it for the entire roll.

The [roll search](spatial-metadata.md#preparation-and-common-dimensions) shares film colour and nominal dimensions but fits picture and holder position and rotation separately for each scan. A measured frame can supply a sampling window, as can picture content without a visible border. Neither a statistical window nor a holder edge establishes a crop.

The selection maps proportionally between active source rectangles, independently of display orientation and project crops. It replaces inferred picture bounds for this run. Measured picture edges still keep known rebate out of the picture, and film, material and holder restrictions still apply. The selection supplies no evidence of clear film and does not change Auto-crop.

When framing supports a film-base colour, Analyze uses it to distinguish likely clear film, attenuated film and excluded cells in the spatial preview. The full sample footprint and a source-scaled safety band must fit the mask. A bright opening can be excluded without identifying a sprocket pattern. The preview supplies eligibility, never the numerical samples. A photo can supply rebate samples, picture samples, both or neither; any installed grade applies to every ordered photo.

## 2. Measure film base and the dense tail

**Measured film base** is the per-channel median of at least 64 clear-film samples on the rebate side of measured picture boundaries, pooled across the roll.

When too little rebate qualifies, Analyze estimates the reference from [picture shadows](../crates/core/src/roll_analysis/gpu/fit/picture_base.rs). Each frame contributes the eighth-highest median per channel from eligible disjoint 3×3 patches of corrected original samples. This discounts isolated bright defects. To reject flat pictures, each channel also needs eight patches below 80% of its estimated reference. The frame with the largest product of the three channel estimates supplies the whole reference. If neither method yields a usable reference, the grade stays unchanged.

Analyze reports when it uses shadows. Even a consistent shadow can retain dye: the picture alone cannot establish absolute film density. Prefer a manual Dmin pick on clear film when available.

**Dmax** is each channel's 0.5% picture quantile, after equal-count sampling gives contributing photos equal population weight. The fit uses the largest set whose equal-count sample budget can resolve the tail, so a tiny window cannot reduce the resolution of the whole fit. Channels are estimated independently so that one object's colour does not determine the entire span.

The quantiles use finite camera readings, including near-zero values. Gamma fitting needs a positive span in every channel (`base > Dmax > 0`). A damaged dense tail or holder contamination can bias the fit.

## 3. Fit channel gamma from the measured spans

Each channel’s span is `ln(base / Dmax)`. Balance uses the relative widths of the three measured spans; it does not require a shared pixel. The black-point adjustment below does not change those spans.

Channel gammas are proportional to their spans: a channel that travelled farther gets a larger divisor when inverting. Their geometric mean stays at the selected global gamma. If the validated spans suggest a balance outside the control range, Analyze keeps the incoming balance. Different scenes or capture conditions can still set the two ends of a span; the estimate is not a measured film slope.

### Protect supported picture shadows

Residual illumination or lens shading can make a picture shadow transmit more light than the reference, whether measured or estimated. Analyze checks overlapping three-by-three patches on the original-sample grid with the accepted correction. Patches must fit within eligible picture support, and a majority of samples must reach the clamp. This allows narrow shadows to count without letting isolated specks drive the roll.

If needed, Analyze raises all three Dmin channels by the same small factor so the supported shadow patch medians sit just above the clamp. The roll shares one effective Dmin; the gamma fit still uses the initial film-base reference and dense tail. A patch requiring more than a 25% shift cannot set the roll black point. This guards the baseline against clipping, rather than correcting residual shading.

## 4. Set shared photographic WB

With effective Dmin and fitted gamma balance, the photographic evaluator applies the selected gamma and response to the corrected 384 grid, producing working AP1 before Film WB, EV and creative stages. The fixed capture pose uses the scan transform and captured photo orientation, not a crop or any accepted Photo turns. Analysis uses the supported picture window to prepare a luminance-normalized, chroma-centred RGB image for the 336-pixel DINOv2 input.

The WB head predicts patch chroma from the aligned photo tokens. Each photo supplies one vote: the mean difference between predicted and observed patch chroma. The coordinate-wise roll median normally sets Film WB, within its control range.

Analyze uses the original-site statistical balance when there are no usable votes or every photo has enough measured patches with very low chroma spread. Spread is measured around each photo’s mean log-cone chroma, excluding uniform casts. Statistical WB can neutralize a cast or deliberate uniform toning; it does not convert the output to monochrome. If the statistical balance is needed but unavailable, the grade stays unchanged.

The same encoder pass supplies quarter-turn suggestions for [Auto Orient roll](editor.md#auto-orient-roll-applies-photo-turns-directly). Auto Orient uses automatic picture windows and the installed Film inversion, whether set manually or by Analyze. It doesn’t require clear rebate or refit calibration. Analyze fits its own inversion and reuses photo predictions when the picture evidence and inversion match. Auto-crop uses regions only. Find dust uses the same embedded DINOv2 backbone with separate input preparation and outputs.

## 5. Meter one exposure for the roll

With the final Film white balance, each contributing photo supplies one median of its positive AP1 luminance samples. Analyze takes the median of those frame medians and sets the shared Film EV to place it at 0.18 in working space, within the Film exposure control’s range. It meters the [ISO-model positive](processing.md#one-shared-exposure-divisor), not the look or display rendering.

Every photo receives the same gain and starts at **0 Photo EV**. This preserves relative brightness across the roll. Use Conversion exposure to adjust the whole roll and Photo exposure for individual exceptions.

## Preparation and fitting

The document owns [Analyze](../crates/editor/src/editor/analysis.rs), which installs its tool and requests shared regions. During review, the tool follows the Viewer’s current photo but keeps its own zoom and drag. Browsing resets those controls while preserving the roll-wide selection and filmstrip outlines. The [workspace](../crates/editor/src/editor/analysis/workspace.rs) chooses the tab and viewing mode.

Analyze captures the accepted document, correction and source-keyed windows when automatic preparation succeeds or the user confirms the area. Undo during review therefore affects the fit; browsing and reordering cannot retarget it.

The [source sampler](../crates/editor/src/editor/source_sampling.rs) joins compatible captures and retains both grids independently of the optional full-image LRU. The maximum RGB payload is 13.69 MiB per source. Reopening starts without retained camera grids or analysis. Physical-correction, interpretation, support and pose changes can require a new prediction without developing the RAW again.

The [photo analysis service](../crates/editor/src/editor/photo_analysis.rs) joins compatible fits and shares the photo-prediction cache across commands. Closing the document releases the cache. Each command validates its own result before editing the project.

## Install the baseline, not a partial result

Analyze replaces calibration, channel balance, the Film baseline and all Photo grading. Photo exposure and WB start at zero; contrast, pivot, colour preservation, saturation and density return to their actual defaults. Each analyzed photo's layer stack is replaced with one ordinary global layer at default settings; its non-reusing ID allocator is retained.

If a photo has nondefault adjustments or additional layers, automatic Analyze asks before starting work. Manual selection shows the same consequence beside its confirmation action. Selected global gamma/response, accepted correction, scan orientation and individual framing are preserved. The result is one undoable history entry; the selection is not saved.

Core validates the fit using each photo’s camera matrix and correction. Analyze commits through Editing only if the fit inputs and the settings it replaces still match. An unrelated treatment edit survives. Failure or cancellation preserves accepted processing and multi-selection.

Replacing the tool retires its action but leaves shared region preparation running. Explicit Cancel can stop preparation that Analyze started. During area calculation and fitting, feedback stays visible until workers acknowledge cancellation.

## Where the estimate can fail

Faint/off-image or scene-confounded boundaries can defeat area suggestions; holder fuzz and narrow rebates remain uncertain at bounded evidence resolution. A damaged frame can still dominate independent Dmax tails, and correlated scene colour can bias the channel spans and WB. Check the grade across the roll and retry with a shared picture area if necessary.

## Working on this area

- [Original camera evidence](../crates/core/src/scan/analysis/input.rs) and [GPU camera sampling](../crates/core/src/roll_analysis/gpu/sampling.rs): eligible original pixels.
- [Core Film fit](../crates/core/src/roll_analysis/gpu/fit.rs) and [photo inference](../crates/core/src/photo_inference.rs): eligible sites, provisional inversion, photo heads, and numerical grade validation.
- [Spatial hypotheses](../crates/core/src/scan_regions.rs), [shared preparation](../crates/editor/src/editor/spatial/preparation.rs) and [document retention](../crates/editor/src/editor/document_scope.rs): reusable source-owned support and original sampling inputs.
- [Editor Analyze](../crates/editor/src/editor/analysis.rs): tool interaction, review assembly, awaited preparation, cancellation acknowledgement and atomic installation of the grade.
- [Editor fit orchestration](../crates/editor/src/editor/roll_fit.rs): captured inputs, worker scheduling and prediction reuse.
- [Anchor and baseline tests](../crates/core/src/roll_analysis/anchor_spans/tests.rs), [GPU camera sampling tests](../crates/core/src/roll_analysis/gpu/sampling/tests.rs) and [editor tests](../crates/editor/src/editor/analysis/tests.rs): synthetic recovery, abstention, original-coordinate eligibility and transaction behavior.

Use [development checks](development.md#roll-analysis) for changes and [diagnostics](diagnostics.md#analyze-roll) for real-RAW exercises.