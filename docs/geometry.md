# Coordinates, composition and pixel coverage

An image can be developed in one orientation, cropped in another, shown at a third resolution and placed anywhere on a canvas. Geometry keeps those descriptions connected without changing which original pixels a measurement or export represents.

## Give each space one job

| Space | What it describes |
| --- | --- |
| **Source** | Original developed-image pixels, before user orientation or framing |
| **Oriented source** | The active source after exact scan and photo turns/flips |
| **Frame** | The finished photograph after orientation, crop and straightening |
| **Raster** | A sampled representation of a declared region at a chosen resolution |
| **Canvas** | Logical UI positions, related to the image by viewport layout |

Source coordinates are developed RGB coordinates, not RAW Bayer coordinates. The metadata active area is a rectangle within the source; its origin need not be zero. A LibRaw inset with an unknown origin leaves the full decoded image active, because dimensions alone do not locate a crop. A thumbnail and an export can represent the same frame at different raster resolutions; zoom and pan move that frame on the canvas without changing composition.

Coordinates use a top-left origin, x right and y down. Integer positions describe pixel edges; integer regions are half-open. Mapping a point does not silently clamp it: an outside-image click must not turn into a measurement of an unrelated edge pixel.

## Orientation and straightening are different

The shared Film scan orientation comes first, followed by each photo's orientation. Digital uses only photo orientation. Each applies clockwise quarter-turns, then flips along the resulting axes. They are exact pixel permutations that transform the finished composition while preserving selected source content. Straightening instead rotates the image beneath the crop frame: the crop retains its source-coordinate centre and basis, and its corners must remain inside real source coverage — constraints may shrink the frame rather than invent blank corners.

The original source stays in place for development, illumination correction and calibration. Turning the photograph does not turn a flat-field pattern within the source.

## A bounding box is not coverage

Consider a rectangular picker over a straightened photograph. Mapping it back to the source produces a tilted polygon, and its bounding rectangle includes pixels the user never selected. Patch measurements therefore use the actual polygon: each intersecting original pixel cell contributes according to its covered area. A bounding box only limits the cells that need inspection; it cannot replace those weights. This keeps picks consistent through orientation, crop, zoom and arbitrary straightening, and full-resolution measurements never use display, proxy or already-resampled pixels.

Analyze qualifies retained original sample sites against film/material/holder support; picture samples also obey their selected shape and observed half-planes. GI separately requires complete valid spatial neighbourhoods around selected centres. A bounding box limits the [shared camera-grid view](roll-analysis.md#1-choose-what-to-sample), never membership in the selected shape. Compatible captures normally share a conservative holder interior, with measured departures and authored edits kept as photo exceptions. Statistical rectangles may extend off-source; these are sampling inputs for one run, not completed physical boundaries or accepted crops.

## Automatic framing consumes measurements, not sampling support

[Auto-crop](editor.md#auto-crop-is-an-explicit-accepted-edit) interprets [shared nominal picture regions](spatial-metadata.md) as source-space framing, including straightening. Credible native edges and common fitted dimensions can locate missing sides; measured and inferred boundaries stay distinct. Missing film does not move the original picture frame or veto its crop, while unresolved geometry and conflicting picture evidence still abstain. Analyze qualifies material and picture sampling separately.

The bounded capture raster and original source can have slightly different scale ratios because dimensions are rounded; metadata preserves both transformed source directions. The adapter inscribes an orthogonal rectangle in nominal picture/camera coverage and rounds inward, independently of film/holder exclusions. The optional margin is a crop-consumer policy, not a biased boundary measurement: it trims an equal distance from all four edges relative to the shorter side, with angle and source centre fixed and every adjustment starting from the untrimmed proposal. Margin does not relax eligibility or alter picture statistics.

During the Auto-crop draft the viewed frame is the uncropped oriented source, separate from both accepted composition and proposed framing, so a tilted proposal stays visibly tilted against its physical boundary. Apply or Cancel ends that view; only Apply promotes geometry. Evidence belongs to the source, not to Analyze or Auto-crop — Auto-crop does not run Analyze, approve support or change grading.

[The crop consumer](../crates/core/src/auto_crop.rs) owns eligibility and the rectangle adapter; [scan regions](../crates/core/src/scan_regions.rs) own the measurements and their coordinate conversion.

## Process before averaging

Nonlinear processing does not commute with averaging: averaging two negative samples and then inverting them generally gives a different result from inverting each and averaging the positives. The same issue applies to display rendering:

- Display-referred export and original-sample display reconstruction render original pixels first, then average **linear target RGB** before output encoding.
- Scene-linear export averages the signed/HDR working positives and converts to AP0, without display rendering.

A destination pixel inverse-maps to a source footprint, and exact intersection areas provide its reconstruction weights. Exact turns and integer framing retain simple permutation/rectangular paths; arbitrary-angle framing uses polygon coverage. Full-resolution export computes straightened footprints from absolute output indices and packs whole source cells separately from fractional offsets. The source window limits which cells are read; moving its origin does not change the footprint weights.

Navigation thumbnails trade sample precision for browsing speed: their camera proxy averages bounded stratified samples before correction/inversion and grading. Initial/inspection previews also use cheaper proxy approximations. The positive working view instead filters neutral calibrated AP1 at the visible physical-pixel footprint before grading; [processing](processing.md#physical-view-processing-is-an-approximation) explains its noncommutativity with original-sample reconstruction.

## Source-anchored local masks

Local gradients remain in original developed-source coordinates. Authoritative original-sample processing evaluates them at original pixel centres at their layer's position, before any rendered/working reconstruction; the working view evaluates original-coordinate masks at mapped footprint centres after filtering, which remains a sampling approximation rather than export authority. Crop, turns/flips, straightening and navigation transform the photograph and its overlay, not the stored mask.

Point-sampled proxies evaluate local masks at the chosen native pixel; averaged navigation proxies use source-cell centres. Regional processing preserves that raster addressing rather than replacing a proxy crop with rounded source bounds. Geometry is supplied independently of flat-field correction, so clearing correction must not erase it. [Layer interaction](editor.md#immutable-adjustment-layer-routing) describes gesture acceptance and cancellation.

## Drafts do not change accepted composition

Crop editing has a temporary frame and viewport. Apply accepts the proposed composition; Cancel restores the accepted composition and starting view. Save and Export consume only accepted state. Measurement pickers retain the current composition and navigation, mapping their selections back to original-source coverage. A flat-field reference uses its independent untransformed source. [Editor state](editor.md#accepted-state-and-drafts) explains ownership.

## Working on this area

[Geometry](../crates/core/src/geometry.rs) owns shared mappings; [coverage](../crates/core/src/coverage.rs) owns actual cell intersection; [viewport](../crates/editor/src/viewport.rs) owns image-to-canvas layout. [Frame rasters](../crates/core/src/frame_raster.rs), [refinement](../crates/core/src/refinement.rs) and [export](../crates/core/src/export.rs) consume those definitions rather than inventing parallel coordinate conventions.

Use asymmetric images and nonzero active-area origins when testing mappings: square, centred fixtures hide mistakes. [Affine reconstruction](../crates/core/src/reconstruction/affine_tests.rs), [geometry export](../crates/core/tests/gpu_export.rs), [viewer](../crates/editor/tests/viewer.rs) and [scope geometry](../crates/editor/tests/scopes.rs) cover the composed paths.
