# Working colour, rendering and output

A working positive and a displayed photograph are not the same representation. The working image needs room for grading; the displayed image must fit a particular output. Antitone keeps those responsibilities separate.

```text
signed/HDR AP1 photographic grade
  → optional emulation (image MTF → independent halation → grain)
  ├→ scene-linear reconstruction → AP0 float samples → file codec
  └→ optional LUT → optional Reproduction → ACES output transform → target-linear RGB
       ├→ display-referred reconstruction → target transfer + quantization → file codec
       ├→ scopes
       └→ extended-sRGB presentation → OS monitor conversion
```

[Processing](processing.md) explains the working positive and [Film texture](processing.md#film-texture).

## A working space is not a display gamut

AP1/ACEScg supplies common RGB primaries and a D60 white for photographic processing. Negative components and values above one are retained: they may result from the camera matrix, inversion or grading, and should not be clipped merely to make intermediate data look display-ready.

AP0 is used for scene-linear interchange and internally by ACES, not as the space in which to invert the negative. The distinction prevents output conventions from changing the calibration model.

## Render for a declared target

Antitone uses pinned ACES 2 output transforms with D65 white: **100-nit sRGB and Display P3**, and **Rec.2020 HDR at 500, 1000, 2000 or 4000 nits**. The project's Rendering target selects the tone scale and limiting primaries. Display-linear values use 100 nits per unit, so a 1000-nit target preserves values up to 10. These range limits apply to display rendering, not to working data or scene-linear output.

The GPU [DRT stage](../crates/core/src/photographic/stages/display_rendering.rs) owns the target algorithms and tables. It adapts the pinned transform’s resource layout without rewriting its arithmetic; check changes against the independent OCIO reference and in composed consumers. [Pinned OCIO artifacts](../assets/ocio/README.md) and [ICC profiles](../assets/profiles/README.md) own generation and provenance.

## Colour treatments precede output rendering

Rendering applies an optional imported **LUT**, then optional **Reproduction**, after grading and grain and before selected-output ACES. Both interpolate ACEScct node values tetrahedrally and decode to linear AP1/D60. Imported LUTs use uniform ACEScct axes. Generated LUTs use [smooth RGB coordinates](../crates/core/src/colour_treatments/smooth.rs): a tone curve centres 18% grey and a coupled RGB adjustment concentrates samples near neutral while preserving the domain faces. Authoring inverts this map at each node; the pixel shader applies it before lookup. This redistributes resolution without changing the intended photographic response.

Positive views, graded thumbnails and display exports share [Reproduction preparation](../crates/core/src/photographic/stages/look/operation/reproduction.rs) by catalogue selection. The first request starts a cache lookup or bake on the blocking pool. Other requests can join; dropping the last wait requests cancellation. Calculations share immutable GPU LUTs by numeric identity. [Looks](../crates/core/src/photographic/stages/look/operation.rs) keeps the two most recently used uploads warm between requests, enough for an import and a Reproduction. [Critical memory pressure](editor.md#retention-settings-and-pressure) releases those cache references without disrupting active users. Scopes use the displayed calculation. Source inspection, calibration measurements, Analyze and ungraded repair evaluation bypass both treatments.

Import declares this working-space contract: a `.cube` cannot prove colour intent, so use a creative ACEScct/AP1 LUT rather than an output-rendering, display or camera-conversion LUT. Import checks dimensions, domain, sample layout and that the samples decode to finite scene-linear float32. Finite values outside each LUT's declared input window clip component-wise at that sampling boundary; upstream working data and stored samples remain unchanged. Reusable LUT/Display values identify ordered numeric content and output target independently of any texture attachment.

[Projects embed imported LUTs and record Reproduction selections](projects.md#save-colour-treatment-choices). [Antitone’s colour film and print model](../assets/spektrafilm/README.md) adapts Spektrafilm profiles and printing algorithms. Colour printing exposes the medium through a selected stock or a [reference negative](../assets/spektrafilm/README.md#paper-exposure) built from the graded positive. Independently sourced [B&W materials](../assets/papers/README.md) supply scalar negative formation and filter-specific paper responses with neutral transmission/reflection and print-to-display lightness matching. Providers retain their own selection and source models; shared preparation samples them into 65³ float32 LUTs. [Frontier Standard and Soft](../assets/frontier/README.md) accept the positive or a simulated colour negative and bake their complete formation, scanner readout and density response through this same boundary. Provider provenance does not select a pixel executor. Ordinary selected-output ACES follows.

## Source inspection has its own exposure convention

[Negative source viewing](../crates/core/src/photographic/stages/interpretation.rs) balances unity-developed camera light for inspection before ACES. LibRaw uses green-relative daylight/as-shot gain ratios, expressed in the cached source's AP1 basis. The DNG SDK supplies profile-adapted viewing matrices; applying generic gains on top would balance it twice. Header preparation retains these per-source transforms separately from development identity. Unavailable as-shot WB falls back to daylight; unavailable daylight leaves the source's existing balance.

Canvas and source-preview thumbnails use a common **+1 EV** ACES inspection baseline, with manual inspection EV relative to it. They consume the [shared source exposure scale](processing.md#start-with-the-cameras-measurements) without repeating WB normalization. This extra stop belongs only to inspection; Digital positives and exports use their [per-capture starting exposure](processing.md#digital-starting-brightness). [Source inspection](editor.md#source-inspection-is-a-view) owns the transient controls.

## Let the OS handle the monitor

The canvas, filmstrip and scopes use the requested rendering target if the window's presentation path can carry its gamut and luminance. Otherwise they use the 100-nit Display P3 transform if the path can carry it, or sRGB. This changes the preview render, not the project or export. The OS handles conversion to the physical monitor.

The canvas and filmstrip share an encoded extended-sRGB float attachment with the UI. The macOS layer can carry P3 without EDR and enables EDR for brighter targets when available. On Windows, all rendering targets use the same presentation path: FP16 scRGB when Windows HDR is active and Vulkan offers it, otherwise the ordinary sRGB swapchain. The photo shader encodes relative to Windows' SDR white, then the swapchain pass decodes the composite to linear scRGB (80 nits per unit). Opaque photo pixels retain absolute luminance while UI white follows the system setting.

## Render and encode a file

The target selects what the [photographic graph](../crates/core/src/photographic/graph/composition.rs) renders. **Display-referred** output includes the ordered colour assets and ACES for the chosen display target. **Scene-linear** output takes the graded AP1 image after Film texture, before either colour asset or display rendering. The [export plan](../crates/core/src/export.rs) checks that the selected codec supports the target before rendering. The Export dialog offers JPEG with display-referred RGB8, TIFF with display-referred RGB16, or EXR with scene-linear half or full float. SDR files use the segmented sRGB transfer. Rec.2020 TIFF uses full-range ST 2084 PQ and a matching ICC profile with a `cicp` tag. The selected ACES peak shapes the render; PQ always encodes absolute luminance against its 10,000-nit scale.

Export executes the selected `Value` using accepted composition and full-resolution source pixels. The [render adapter](../crates/core/src/gpu_export/area.rs) chooses destination tiles independently of the codec. It uses up to 512 × 512 pixels to amortize planning and submission, with nearby tiles visited together for straightened frames. The graph processes original samples and reconstructs with source-cell area weights. [Evaluation traversal](../crates/evaluation/src/evaluation/context/traversal.rs) holds the input leases across bounded deliveries and lets the consumer append destination-only readback to the image submission. It acquires real source neighbours from the stages' [composed support](architecture.md#pixel-stages-and-spatial-support), plus reconstruction roundoff, so tile edges never become filter boundaries. A cropped-out repair can still influence a filtered edge. The [repair-local fallback](processing.md#ungraded-positive-and-repair-placement) preserves underlying pixels for failed heals. Other evaluation failures abort export without replacing the destination.

Sample conversion follows reconstruction. One [display packing pass](../crates/core/src/rendering/display_pack.rs) applies sRGB or PQ and quantizes in the same GPU submission, reading back four bytes per RGB8 pixel or eight per RGB16 pixel. It clips channels to the target range and substitutes zero for NaN; an individual pixel excursion does not prevent publishing the file. Scene-linear export converts AP1 to linear AP0/D60 and uses only floating-point layouts; signed and above-white values survive within storage range. Finite values outside that range saturate at the signed limits of the chosen precision. Invalid reconstructed pixels fail scene-linear export.

The [scanline adapter](../crates/core/src/export/scanlines.rs) assembles one bounded band of tiles at a time and supplies complete rows in file order. Each codec controls how it groups those rows. [TIFF](../crates/core/src/export/codec/tiff.rs) uses eight-row, horizontally predicted Deflate strips. [JPEG](../crates/core/src/export/codec/jpeg.rs) keeps the eight rows needed by its encoder. Both embed the target ICC profile. [EXR](../crates/core/src/export/codec/exr.rs) declares AP0 chromaticities. It compresses bounded batches of independent ZIP16 chunks in parallel and writes them in scanline order. Output workspace covers the band, compression scratch and offset tables; native decoding still retains the complete source.

Quality means preserving the photographic model and reconstruction, with additional arithmetic cost justified by meaningful differences in real photographs. Scalar/OCIO comparisons check the model and expose differences for investigation; their numerical tolerances are not visibility thresholds. Encoder tests check lossless sample serialization separately from rendering; JPEG tests decode the result with a tolerance. [Processing](processing.md#one-f32-photographic-implementation) explains the shared f32 arithmetic; [encoding observations](diagnostics.md#tiff-encoding-cost) cover Deflate cost and compatibility; [geometry](geometry.md#process-before-averaging) explains rotated and reduced reconstruction.

Exports use immutable settings snapshots, including ordered adjustment layers, grain/halation and both accepted colour assets, so subsequent editor changes cannot affect an in-flight file. Same-directory temporary writes protect existing destinations, and replacement needs explicit confirmation. Worker stop tokens cover repair preparation, bounded source work and the final publication barrier; a stop observed before publication leaves the destination unchanged, while a stop after successful publication does not turn a committed file into a cancellation. This is not a complete power-loss durability guarantee.

Selected/all-filmstrip exports run sequentially from captured recipes and source specifications, independently of viewing history. Each photo executes its demanded graph, encodes and publishes before the next original is acquired. Keep both/Skip use exclusive publication and handle competing destination creation; confirmed Replace permits atomic replacement. Duplicate and filesystem-equivalent batch names are disambiguated so one photo cannot replace an earlier output. Source/project destinations are protected. Individual-photo failures continue. Failure to initialize shared display resources stops a display-referred batch; scene-linear exports do not acquire them. A worker panic stops the batch. Completed files survive cancellation and are counted in the partial summary. [Editor](editor.md#export-photographs) owns the dialog and progress interaction.

## Working on this area

- [Display rendering](../crates/core/src/photographic/stages/display_rendering.rs) and [native transform definition](../crates/ocio-reference/native/rendering_transform.h): pinned ACES and the independent OCIO reference. [Encoding](../crates/core/src/rendering.rs) handles output transfer and quantization.
- [Window presentation](../crates/editor/src/platform/presentation.rs) owns the surface and final conversion. The [shared host](../crates/editor/src/platform/host.rs) draws the composite; [macOS](../crates/editor/src/platform/macos.rs) and [Windows](../crates/editor/src/platform/windows.rs) choose the output.
- [Export](../crates/core/src/export.rs) and [profiles](../crates/core/src/profiles.rs): file encoding, colour tagging and destination safety.
- [Rendering tests](../crates/core/tests/rendering.rs), [export tests](../crates/core/tests/export.rs) and [GPU writer tests](../crates/core/tests/gpu_export.rs): reference agreement and numerical reopening.

Use the [rendering and output diagnostics](diagnostics.md#rendering-gamut-and-icc) for target/ICC checks, and [presentation diagnostics](diagnostics.md#macos-presentation) for the native layer.