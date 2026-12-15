# Analyze roll: estimating a starting grade

Analyze turns a roll of camera scans into a shared colour and exposure baseline. It aims to make manual grading start from somewhere useful—not to finish every image or measure the film's physical response.

The distinction from [processing](processing.md) matters: processing transforms pixels using supplied settings; analysis **estimates those settings** from sampled images.

```text
eligible camera samples
  → measured film base and independent-channel dense tail
  → density spans for channel balance; picture shadows for effective Dmin
  → bounded working positive; shared photo inference for Film WB and optional turns
  → median picture luminance for shared Film EV; Photo EV zero
```

## 1. Choose what to sample

Analysis retains two regular grids of uncorrected original camera samples: up to 1024 pixels on the long edge for regions and statistics, and up to 384 for photo inference. Both capture camera RGB f32 directly at original sites from the same development lease. A small source can share one grid. Accepted scan correction is evaluated at the original coordinates when measurements are requested.

Rebate and picture statistics select bounded two-dimensional strata on this source-wide grid, then check their respective support. Rebate samples supply the low-density reference; picture samples supply dense tails and WB evidence. Reviewed regions can move or resize without recapturing either population.

Spatial support excludes the holder and unsuitable material. Pooled density and colour statistics limit the influence of isolated extremes.

**Analyze roll…** in Conversion's Calibration section requests reusable [shared film/picture metadata and automatic sampling windows](spatial-metadata.md), then opens one review for the roll. Analyzing, cropping and orienting can each prepare the shared description without accepting another feature’s edits. The viewer shows the full source in its scan and photo orientation with one editable picture outline. Draw or drag the picture area on the canvas and resize it by its edges or corners. Film-support and holder geometry stay internal to sampling. Warning icons identify missing picture areas and the consequence of replacing existing Photo adjustments. Browsing, selection and reordering remain available during review. Reviewed areas follow source IDs, so reordering neither retargets the areas nor changes which photos Analyze fits. Browse to edit individual exceptions, then confirm with **Analyze roll**. Missing areas are warnings, not a block on fitting. Cancel leaves the grade unchanged. Finishing or cancelling keeps the currently displayed photo.

The suggestions assume photographs from one actual roll/stock and a consistent scanning setup. Compatible captures strengthen one conservative holder interior — recurring edge-connected darkness supplies pooled exterior evidence, and an inscribed rectangle avoids rounded corners and terminal intrusions rather than merely intersecting four fitted rails. Opposing measured rails can support a translated photo exception; substantial inward departures stay local, and uncorroborated evidence can abstain and leave coverage bounds for review. Picture evidence remains independent inside that opening: own-source transitions, recurring material appearance and peer layout suggest frame edges and holder/gap exclusions, but weak transitions can supply statistical support without certifying a physical frame or crop. The film base supported by framing also qualifies material exclusions for sampling, without moving the holder evidence. These estimates define statistical support, not an exact physical aperture or every pixel's material identity.

Picture edits replace the suggestion for that run without moving shared physical boundaries. Each new review starts from automatic suggestions, reusing compatible detection when available. Picture statistics still obey known picture boundaries.

When framing supports a film-base colour, Analyze uses it to distinguish likely clear film, attenuated film and excluded cells in the spatial preview. The full sample footprint and a source-scaled safety band must fit the mask. A bright opening can be excluded without identifying a sprocket pattern. The preview supplies eligibility, never the numerical samples. A photo can supply rebate samples, picture samples, both or neither; any installed grade applies to every ordered photo.

## 2. Measure film base and the dense tail

**Film base** is the per-channel median of clear-film samples on the rebate side of measured picture boundaries. Analyze needs at least 64 qualifying rebate samples across the roll. If there are too few, it reports the missing evidence and leaves the grade unchanged.

**Dmax** is each channel's 0.5% picture quantile, after equal-count sampling gives contributing photos equal population weight. The fit uses the largest set whose equal-count sample budget can resolve the tail, so a tiny window cannot reduce the resolution of the whole fit. Channels are estimated independently so that one object's colour does not determine the entire span.

The quantiles use finite camera readings, including near-zero values. Gamma fitting needs a positive span in every channel (`base > Dmax > 0`). A damaged dense tail or holder contamination can bias the fit.

## 3. Fit channel gamma from the measured spans

Each channel’s span is `ln(base / Dmax)`. Balance uses the relative widths of the three measured spans; it does not require a shared pixel. The black-point adjustment below does not change those spans.

Channel gammas are proportional to their spans: a channel that travelled farther gets a larger divisor when inverting. Their geometric mean stays at the selected global gamma. If the validated spans suggest a balance outside the control range, Analyze keeps the incoming balance. Different scenes or capture conditions can still set the two ends of a span; the estimate is not a measured film slope.

### Protect supported picture shadows

Residual illumination or lens shading can make a picture shadow transmit more measured light than the rebate. Analyze checks overlapping three-by-three patches on the original-sample grid with the accepted correction. Patches must fit within eligible picture support, and a majority of samples must reach the clamp. This allows narrow shadows to count without letting isolated specks drive the roll.

If needed, Analyze raises all three Dmin channels by the same small factor so the supported shadow patch medians sit just above the clamp. The roll shares one effective Dmin; the gamma fit still uses the measured rebate base and dense tail. A patch requiring more than a 25% shift cannot set the roll black point. This guards the baseline against clipping, rather than correcting residual shading.

## 4. Set shared photographic WB

With effective Dmin and fitted gamma balance, the photographic evaluator applies the selected gamma and response to the corrected 384 grid, producing working AP1 before Film WB, EV and creative stages. The fixed capture pose uses the scan transform and captured photo orientation, not a crop or any accepted Photo turns. Analysis uses the supported picture window to prepare a luminance-normalized, chroma-centred RGB image for the 336-pixel DINOv2 input.

The WB head predicts patch chroma from the aligned photo tokens. Each photo supplies one vote: the mean difference between predicted and observed patch chroma. The coordinate-wise roll median normally sets Film WB, within its control range.

Analyze uses the original-site statistical balance when there are no usable votes or every photo has enough measured patches with very low chroma spread. Spread is measured around each photo’s mean log-cone chroma, excluding uniform casts. Statistical WB can neutralize a cast or deliberate uniform toning; it does not convert the output to monochrome. If the statistical balance is needed but unavailable, the grade stays unchanged.

The same encoder pass supplies quarter-turn suggestions for [Auto Orient roll](editor.md#auto-orient-roll-applies-photo-turns-directly). Auto Orient uses automatic picture windows and the installed Film inversion, whether set manually or by Analyze. It doesn’t require clear rebate or refit calibration. Analyze fits its own inversion and reuses photo predictions when the picture evidence and inversion match. Auto-crop uses regions only. Find dust uses the same embedded DINOv2 backbone with separate input preparation and outputs.

## 5. Meter one exposure for the roll

With the final Film white balance, each contributing photo supplies one median of its positive AP1 luminance samples. Analyze takes the median of those frame medians and sets the shared Film EV to place it at 0.18 in working space, within the Film exposure control’s range. It meters the [ISO-model positive](processing.md#one-shared-exposure-divisor), not the look or display rendering.

Every photo receives the same gain and starts at **0 Photo EV**. This preserves relative brightness across the roll. Use Conversion exposure to adjust the whole roll and Photo exposure for individual exceptions.

## Review uses finished detection

The document-placed [Analyze tool](../crates/editor/src/editor/analysis.rs) owns its unfinished task, source-keyed sampling edits, gestures and temporary view. Its task awaits shared detection and review confirmation before fitting. Confirmation captures the accepted document and the reviewed areas for each photo; fitting remains provisional until validated installation. Browsing replaces the photo visit while the tool's drafts survive ([architecture](architecture.md#scopes-nested-disposable-ui-state) owns that model). Reusable original sampling inputs belong to the document; active fitting retains its own input snapshot.

The [source sampler](../crates/editor/src/editor/source_sampling.rs) joins compatible captures and retains both grids independently of the optional full-image LRU. The maximum RGB payload is 13.69 MiB per source. Reopening starts without retained camera grids or analysis. Physical-correction, interpretation, support and pose changes can require a new prediction without developing the RAW again.

The [document’s analysis owner](../crates/editor/src/editor/photo_analysis.rs) joins compatible Analyze fits and shares the photo-prediction cache across commands. Closing the document releases the cache. Each command validates its own result before editing the project.

## Install the baseline, not a partial result

Analyze replaces calibration, channel balance, the Film baseline and all Photo grading. Photo exposure and WB start at zero; contrast, pivot, colour preservation, saturation and density return to their actual defaults. Each analyzed photo's layer stack is replaced with one ordinary global layer at default settings; its non-reusing ID allocator is retained.

Every run reviews sampling areas. Nondefault layer settings or a stack other than the initial global layer add an explicit reset warning to that same review, not a second modal; the warning names layer replacement, and the accepted installation is one undoable history entry. Complete numeric entry to include it in the accepted settings captured at confirmation. Switching tools retires the unfinished analysis. Selected global gamma/response, accepted correction and scan orientation and individual framing are preserved; no review draft is saved.

Core fits from captured source evidence and validates the resulting numerical domain using each photo’s acquired camera matrix and correction. The editor installs the checked grade and calibration in one atomic edit after checking that the captured inputs still match. Failure or cancellation preserves accepted processing and multi-selection. Replacing Analyze leaves the displayed photo in place for the next tool. Explicit cancellation waits for worker acknowledgement; tool replacement retires the action immediately while native/GPU work cleans up cooperatively.

## Where the estimate can fail

Faint/off-image or scene-confounded boundaries can defeat area suggestions; holder fuzz and narrow rebates remain uncertain at bounded evidence resolution. A damaged frame can still dominate independent Dmax tails, and correlated scene colour can bias the channel spans and WB. Review the sampling areas and check the resulting grade across the roll before relying on it.

## Working on this area

- [Original camera evidence](../crates/core/src/scan/analysis/input.rs) and [GPU camera sampling](../crates/core/src/roll_analysis/gpu/sampling.rs): eligible original pixels.
- [Core Film fit](../crates/core/src/roll_analysis/gpu/fit.rs) and [photo inference](../crates/core/src/photo_inference.rs): eligible sites, provisional inversion, photo heads, and numerical grade validation.
- [Spatial hypotheses](../crates/core/src/scan_regions.rs), [shared preparation](../crates/editor/src/editor/spatial/preparation.rs) and [document retention](../crates/editor/src/editor/document_scope.rs): reusable source-owned support and original sampling inputs.
- [Editor Analyze](../crates/editor/src/editor/analysis.rs): tool interaction, review assembly, awaited preparation, cancellation acknowledgement and atomic installation of the grade.
- [Editor fit orchestration](../crates/editor/src/editor/roll_fit.rs): captured inputs, worker scheduling and prediction reuse.
- [Anchor and baseline tests](../crates/core/src/roll_analysis/anchor_spans/tests.rs), [GPU camera sampling tests](../crates/core/src/roll_analysis/gpu/sampling/tests.rs) and [editor tests](../crates/editor/src/editor/analysis/tests.rs): synthetic recovery, abstention, original-coordinate eligibility and transaction behavior.

Use [development checks](development.md#roll-analysis) for changes and [diagnostics](diagnostics.md#analyze-roll) for real-RAW exercises.