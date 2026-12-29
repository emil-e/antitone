# Coordinates, composition and pixel coverage

An image can be developed in one orientation, cropped in another, shown at a third resolution and placed anywhere on a canvas. Geometry keeps those descriptions connected without changing which original pixels a measurement or export represents.

## Give each space one job

| Space | What it describes |
| --- | --- |
| **Source** | Developed camera light at native pitch, before user orientation or cropping |
| **Oriented source** | The developed frame after exact scan and photo turns/flips |
| **Frame** | The finished photograph after orientation, crop and straightening |
| **Raster** | A sampled representation of a declared region at a chosen resolution |
| **Canvas** | Logical UI positions, related to the image by viewport layout |

An **original sample** is a cell of the [developed frame](processing.md#start-with-the-cameras-measurements), not a stored sensor code. Source coordinates start at the active area’s top left, excluding inactive sensor margins. Camera crops and optical corrections can inset the frame. Preserve its offset in measurements and edits. LibRaw inset dimensions alone cannot locate a crop, so an unknown inset origin leaves the active area intact.

Thumbnails and exports can sample one frame at different resolutions. Zoom and pan change only its canvas placement.

Coordinates use a top-left origin, x right and y down. Integer positions describe pixel edges; integer regions are half-open. Mapping a point does not silently clamp it: an outside-image click must not turn into a measurement of an unrelated edge pixel.

## Orientation and straightening are different

The shared Film scan orientation comes first, followed by each photo's orientation. Digital uses only photo orientation. Each applies clockwise quarter-turns, then flips along the resulting axes. They are exact pixel permutations that transform the finished composition while preserving selected source content. Straightening instead rotates the image beneath the crop frame: the crop retains its source-coordinate centre and basis, and its corners must remain inside real source coverage — constraints may shrink the frame rather than invent blank corners.

The original source stays in place for development, illumination correction and calibration. Turning the photograph does not turn a flat-field pattern within the source.

## A bounding box is not coverage

A rectangular picker over a straightened photograph maps back to a tilted source polygon. Its bounding box includes pixels the user never selected. Use the box to limit reads, then weight each original pixel by its intersection with the polygon. Measuring the display or a proxy instead would make the pick depend on zoom or preview resolution.

[Analyze](roll-analysis.md#1-choose-what-to-sample) tests each sampled original pixel against film, material and holder limits. Picture samples must also fall inside the selected shape and measured picture edges. A sampling rectangle can extend beyond the developed frame; it neither supplies missing boundary evidence nor defines a crop.

## Automatic framing consumes measurements, not sampling support

[Auto-crop](editor.md#auto-crop-is-an-explicit-accepted-edit) interprets [shared nominal picture regions](spatial-metadata.md) as source-space framing, including straightening. Credible native edges and common fitted dimensions can locate missing sides; measured and inferred boundaries stay distinct. Missing film does not move the original picture frame or veto its crop, while unresolved geometry and conflicting picture evidence still abstain. Analyze qualifies material and picture sampling separately.

The bounded analysis grid and original source can have slightly different scale ratios because dimensions are rounded; metadata preserves both transformed source directions. The adapter inscribes an orthogonal rectangle in nominal picture/camera coverage and rounds inward, independently of film/holder exclusions. The optional margin is a crop-consumer policy, not a biased boundary measurement: it trims an equal distance from all four edges relative to the shorter side, with angle and source centre fixed and every adjustment starting from the untrimmed proposal. Margin does not relax eligibility or alter picture statistics.

During the Auto-crop draft the viewed frame is the uncropped oriented source, separate from both accepted composition and proposed framing, so a tilted proposal stays visibly tilted against its physical boundary. Apply or Cancel ends that view; only Apply promotes geometry. Evidence belongs to the source, not to Analyze or Auto-crop — Auto-crop does not run Analyze, approve support or change grading.

[The crop consumer](../crates/core/src/auto_crop.rs) owns eligibility and the rectangle adapter; [scan regions](../crates/core/src/scan_regions.rs) own the measurements and their coordinate conversion.

## Process before averaging

Nonlinear processing does not commute with averaging: averaging two negative samples and then inverting them generally gives a different result from inverting each and averaging the positives. Every export applies the selected [colour treatments](colour-and-output.md#colour-treatments-precede-output-rendering) to original samples before averaging:

- Display-referred export and original-sample display reconstruction render original pixels first, then average **linear target RGB** before output encoding.
- Scene-linear export averages signed/HDR **linear AP1** samples and converts to AP0 without display rendering.

A destination pixel inverse-maps to a source footprint, and exact intersection areas provide its reconstruction weights. Exact turns and integer framing retain simple permutation/rectangular paths; arbitrary-angle framing uses polygon coverage. Full-resolution export computes straightened footprints from absolute output indices and packs whole source cells separately from fractional offsets. The source window limits which cells are read; moving its origin does not change the footprint weights.

[Camera proxies](../crates/core/src/photographic/camera/measurement.rs) divide the developed frame into equal-area cells and average linear camera RGB over each footprint. Navigation cards and provisional views therefore reduce the image **before** flat-field correction and interpretation. The positive [working view](processing.md#physical-view-processing-is-an-approximation) instead averages neutral AP1 after interpretation and repair, before grading.

## Source-anchored local masks

Local gradients remain in original developed-source coordinates. Authoritative original-sample processing evaluates them at original pixel centres at their layer's position, before any rendered/working reconstruction; the working view evaluates original-coordinate masks at mapped footprint centres after filtering, which remains a sampling approximation rather than export authority. Crop, turns/flips, straightening and navigation transform the photograph and its overlay, not the stored mask.

A graded navigation card maps each proxy cell centre back into the developed frame. A provisional canvas uses the requested view grid for grading. Preserve those mappings through regional reads rather than rounding a proxy crop to source bounds. Geometry is supplied independently of flat-field correction, so clearing correction must not erase it. [Layer interaction](editor.md#immutable-adjustment-layer-routing) describes gesture acceptance and cancellation.

## Drafts do not change accepted composition

Crop editing has a temporary frame and viewport. Apply accepts the proposed composition; Cancel restores the accepted composition and starting view. Save and Export consume only accepted state. Measurement pickers retain the current composition and navigation, mapping their selections back to original-source coverage. A flat-field reference uses its own unoriented developed frame. [Editor state](editor.md#accepted-state-and-drafts) explains ownership.

## Working on this area

[Geometry](../crates/core/src/geometry.rs) owns shared mappings; [coverage](../crates/core/src/coverage.rs) owns actual cell intersection; [viewport](../crates/editor/src/viewport.rs) owns image-to-canvas layout. [Frame rasters](../crates/core/src/frame_raster.rs), [refinement](../crates/core/src/refinement.rs) and [export](../crates/core/src/export.rs) consume those definitions rather than inventing parallel coordinate conventions.

Test asymmetric images with nonzero active-area and developed-frame offsets: square, centred fixtures hide mistakes. [Affine reconstruction](../crates/core/src/reconstruction/affine_tests.rs), [geometry export](../crates/core/tests/gpu_export.rs), [viewer](../crates/editor/tests/viewer.rs) and [scope geometry](../crates/editor/tests/scopes.rs) cover the composed paths.
