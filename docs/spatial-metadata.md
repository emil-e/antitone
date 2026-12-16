# Shared film and picture metadata

Spatial metadata describes the developed source rather than a tool's preferred crop or sampling inset. Analyze, Auto-crop and Auto Orient request the same document-owned preparation through normal source/CPU services. Ready regions are reused within the open document independently of their accepted choices.

## One description, independent consumers

The document owns reusable source-keyed data: picture regions, available film limits, holder-opening estimates, coarse film/holder/light/unknown classification and finished automatic sampling windows. Some components can be unavailable. Native observations remain distinct from fitted picture bounds; each boundary is measured, inferred, camera-limited or unresolved. Coordinates are developed source pixels, before user orientation/crop; planes use inward unit normals. Source pose and axis skew retain both transformed raster directions even when companion boundaries are absent; unequal scale and active-area origin are not discarded.

A camera-limited side records unavailable physical extent, not a measured line at the sensor edge. Missing film or holder coverage describes availability separately from where the original picture frame would be. Unknown data cannot certify a full frame. Material labels and holder limits are estimates, not exact contours.

Auto-crop derives nominal picture framing within the available camera raster, independently of film, holder and material exclusions. Its inward margin is a photographic choice. Analyze uses [film eligibility and picture windows](roll-analysis.md#1-choose-what-to-sample) to qualify original sample footprints. These edits leave shared facts unchanged.

Each feature can prepare regions on demand, leaving reusable data even if the feature is cancelled. Auto Orient can request [provisional photo analysis](roll-analysis.md#4-set-shared-photographic-wb) without accepting an Analyze grade. Browsing or changing grades/margins does not redetect compatible sources. Requests capture batch target IDs before awaiting preparation, so changed selection cannot retarget a queued operation. A queued Photo proposal belongs to its original manual Crop visit.

## Preparation and common dimensions

Captured acquisition supplies verified original sample sites, their captured locator and resolved development. Region detection consumes these source resources independently of grading and rendering resources. Preparation overlaps at most two acquisition/capture jobs, retaining shared [sample grids](roll-analysis.md#preparation-and-fitting) rather than full-image leases. Geometry bilinearly resamples the whole uncorrected raster to at most 768 pixels on its longest side, retaining the same active extent. Detection and fitting keep native f32 RGB in source units, including fractional and above-white light; 65535 denotes nominal white, not a clipping sentinel. Geometric calculations remain f64. Statistics and GI retain their original sample sites. Geometry includes dark holder/film sites rather than using GI's eligibility mask; log-colour evidence needs positive light. Gradient comparisons are relative, and directional fitting estimates noise from the observed profile rather than an integer code step. A separate bound from the samples' f32 rounding intervals prevents coherent numerical residuals from becoming measured edges through pooling.

Measurement excludes the optional roll flat-field: embedded Sony/DNG development correction remains part of the source interpretation. One search covers the whole roll. It assumes one camera, format and film stock, consistent capture exposure and channel gains, and the same scanning resolution or copy magnification. This makes source-pixel spans comparable across different scan sizes and origins. Each photo keeps its own raster pitch and development matrix.

[Holder fitting](../crates/core/src/scan_regions/material/framing/scene/fit/aperture.rs) starts with dark runs from each scan edge. Distributed straight sections give local rotation and rails. Opposing rails on multiple photos supply a median opening width or height. An observed side can then locate its missing partner. When two placements disagree, prefer the one leaving less transmitted material outside. Keep dark contours near rounded corners but trim darkness extending through a rail into the picture.

Independently, [picture support](../crates/core/src/scan_regions/material/framing/scene/fit/interior.rs) finds sustained bands of intermediate transmission. Coherent variation with distributed detail or a bright surround can support a sampling window. A continuous bright separator can split it. Upper ranks of patch medians summarize transmission inside this window before any proposed film colour can exclude samples. The window alone supplies neither crop boundaries nor clear film.

Recurring log-RGB peaks nominate roll film-base colours. [Narrow rebates](../crates/core/src/scan_regions/material/framing/scene/fit/strips.rs) can fall between grid rows, so the fitter also samples beside long lines near the raster edge. A consistently brighter exterior strip can support even one measured edge under a matching roll colour. A distinct orange mask can nominate its own colour, including on a single scan.

For each colour, measured opposing picture edges nominate sizes independently of fitted crops. Each axis tries the overall median and the medians of a two-group split minimizing absolute residuals. Groups need more than one observation to add a size; medians within one typical analysis cell share a search seed. Different photographs can supply complementary dimensions. Source IDs record the donors behind the chosen dimensions.

Framing fits each photo to distributed directional edge evidence and a relative roll-size preference. Picture-to-rebate evidence helps a candidate; picture continuation and reversed transitions count against it. Native line families, adjacent lines and roll positions relative to each scan centre seed the search. Guidance does not constrain local placement. Comparison discounts loss of usable area without pulling inferred sides inward during refinement. A partial measurement can contribute one dimension without locating a crop. Camera-limited sides need distributed evidence of picture continuation.

The [search](../crates/core/src/scan_regions/material/framing/scene/fit/search.rs) sums placement scores and subtracts evidence of picture patches transmitting substantially more than the proposed clear film. The no-visible-rebate alternative wins ties at zero. In that case the holder and independent sampling window remain available without a film classifier. Otherwise the winning colour qualifies material for Analyze, which measures numerical Dmin from original sites. A bounded worker pool evaluates photos in parallel and collects results in source order. The search compares a limited set of cues and refinements, not every possible pose.

Camera-limit inference uses distributed photo-compatible edge support with local inward continuation. It is deliberately separate from transition measurement and does not require uniform darkness. Its current station/band settings are exploratory choices, not calibrated clipping uncertainty; ambiguous/missing support stays unresolved. Authored controls exercise all-clipped cases, a disconnected three-pixel edge strip, heterogeneous support, blanks and film cuts. These supplied-candidate controls do not prove native discovery or photographic accuracy.

Runtime estimates use measurements from the same roll they describe. The legacy fixed-size comparison remains test-only, with target exclusion upstream of its pooled calibration.

## Reuse and publication

Runtime metadata records source IDs, captured locators, development, measurement correction and a preparation version. Changing any input or adding or removing a source invalidates the whole fit: any picture can affect the colour, dimensions or placement guidance. A reused ID cannot substitute for the original locator. Selecting, hiding, reordering, grading and changing consumer insets do not change the observations.

The document's [source-sampling owner](../crates/editor/src/editor/source_sampling.rs) loads native pixels on a grid miss and retains both compatible original-site grids independently of region detection and the full-image cache. A failed region calculation leaves completed grids reusable. Numerical fitting requests missing grids on demand.

The region store's request token belongs to its publication epoch: cancelled, superseded or foreign requests cannot publish. Captured data snapshots carry no publication authority. Consumers use ready regions matching current inputs. Completing a project write preserves live metadata and independent preparation.

DocumentScope owns the store and preparation task; immutable Document captures hold ready data without publication authority. Feature actions await [compatible ready regions](../crates/editor/src/editor/spatial.rs) through borrowed UiContext, then resume their own tools outside painting. Auto-crop's batch action belongs to the document; a Photo proposal belongs to its manual Crop draft. Retiring that draft drops its waiter while shared preparation continues; document replacement or application retirement cancels preparation. Running work retains its source leases through cleanup. Region publication validates captured inputs against the live document; Analyze verification and Auto-crop Apply also check supporting peers, including those not visible or targeted.

## Runtime evidence and saved choices

Automatic observations, fitted geometry and sampling suggestions live with the open document. Open starts without spatial evidence and prepares it when a consumer requests it. Analyze uses a manual picture area only for the current fit; Auto-crop skips photographs without usable prepared framing. Preparation alone neither creates an undoable edit nor prompts for Save.

Shared preparation owns one cancellable modal and blocks ordinary UI file actions. The photo count tracks acquisition only; when detection is needed, the modal switches to indeterminate progress before processing the captured roll. An internal captured write can overlap preparation without cancelling it or replacing its live results. A consumer that becomes ready during the write resumes after completion; a failed write retains it until failure acknowledgement. [Project I/O](projects.md#prepare-before-replacing) owns accepted-state validation and failure-atomic writes.

## Checking the library

```sh
cargo test --locked --offline --features project --lib spatial_metadata
cargo test --locked --offline --release --features project --lib preparation_tests
cargo test --locked --offline --release --features project --lib
cargo test --locked --offline --features project --test project
cargo clippy --locked --offline --features project --lib --tests -- -D warnings
```

Start in [spatial metadata](../crates/core/src/spatial_metadata.rs), [preparation](../crates/core/src/scan_regions/material/framing/mod.rs), [consumer geometry](../crates/core/src/auto_crop.rs) and [project I/O](../crates/core/src/project.rs).

## Evidence and remaining acceptance

Authored controls exercise geometry and consumer consistency. Assess photographic content preservation with independent marks on corrected Sony, HDR and direct-DNG captures, including partial frames and neighbours. Bounded native searches and camera-continuation rules have no calibrated photographic error rate. Native keyboard/pointer use and aggregate preparation memory/latency remain separate checks in [diagnostics](diagnostics.md). Shared detection and Analyze's original-pixel numerical sampling remain separate workloads; bounded captures do not establish their aggregate resource acceptance.
