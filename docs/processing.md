# From camera RGB to a graded photograph

An input stage interprets developed camera RGB before shared photographic grading. **Negative** inverts light transmitted through film using a film-base reference: denser film becomes a brighter positive. **Digital** treats the RAW as a scene-referred positive, without density inversion or anchors. [Roll analysis](roll-analysis.md) chooses starting calibration and grading for Negative.

The processing pipeline is:

```text
developed camera RGB
  → Film: optional flat-field correction, then
      Colour negative: scanner densities → balanced records → exposures → AP1
      B&W negative: combined transmission → one density → neutral AP1
    Digital: camera-to-AP1 conversion with fixed starting exposure
  → normalized, ungraded working positive → optional repairs
  → Film scan: optional noise reduction
  → Film scan: baseline exposure and, for colour, photographic white balance
  → Photo: ordered adjustment layers
  → Project: shared whole-image grade
  → optional emulation: image MTF → halation → grain
  → working positive, ready for display rendering or scene-linear export
```

[Colour and output](colour-and-output.md) explains what happens after the working positive. Display rendering is not part of negative inversion.

## Start with the camera's measurements

LibRaw interprets and develops non-DNG RAWs, using [RawSpeed for compatible unpacking](native-development.md#raw-unpacking) with its original decoder as fallback; the editor routes supported DNGs through Adobe's SDK. Both produce linear camera RGB, not sRGB or three isolated film dyes. Negative chooses unity WB, so the scanner's as-shot setting cannot change the inversion basis; Digital uses each RAW's as-shot WB at acquisition. The native developer still enforces its supported sensor domain.

Film shares calibration across the roll. For colour negatives the camera matrix informs the scanner model; only Digital and Source inspection apply the matrix directly to camera light. Input intent is accepted independently of source availability. [Photographic acquisition](../crates/core/src/photo_acquisition/native.rs) associates the physical source and camera conversion with the photo's starting exposure. Recipes retain that captured development so consumers use the same decoder facts. [Source interpretation](projects.md#source-interpretation-and-identity) owns persistence and stage switching.

LibRaw supplies three-channel camera RGB from both CFA and non-CFA RAWs, including reduced-size Sony YCbCr. Standard Bayer sources use DHT's ratio-based reconstruction, reducing green-texture transfer into weak channels in unbalanced scans. The [GPU formulation](../crates/raw/native/dht/README.md) reads fixed snapshots during refinement. [Development fails](native-development.md#bayer-gpu-development) if it cannot run, because LibRaw’s sequential refinements can give different samples. X-Trans retains three-pass interpolation (quality 3); other CFA layouts use LibRaw's fallback, and already-interpolated sources bypass demosaicing. Requested WB and the camera basis remain unchanged. Admission requires three camera colour channels and usable interpretation metadata, rather than a CFA pattern.

LibRaw undoes any declared capture-time WB before applying the requested balance. Its highlight-safe development divides the resulting effective gains by their maximum; for pre-balanced sources, the unused fourth RGB slot shares effective green. [Immutable source reads](../crates/core/src/scan.rs) restore `max(effective WB) / green(effective WB)` in floating point before camera conversion, retaining above-one headroom. CPU sampling, proxies, GPU views, repairs and exports share these samples. Direct SDK DNG keeps its own scale. This decoder correction leaves photographic exposure controls and deliberate capture exposure differences intact; camera/ISO exposure-reference calibration is a separate concern.

An optional [flat-field map](flat-field.md) corrects scan illumination at the original camera coordinates, before interpretation. Source inspection sees the same correction.

### Direct DNG development

The editor [checks the first TIFF directory](../crates/dng-sdk/src/identify.rs) for `DNGVersion`, regardless of filename. That declaration selects Adobe’s SDK for validation, capture metadata, preview extraction and development. Other RAWs bypass the serialized SDK parser. A scanner negative can develop with unity WB even if it lacks the `AsShotNeutral` needed for as-shot development.

The SDK backend develops compatible unsigned 8–16-bit Bayer and three-plane LinearRaw files, uncompressed or lossless JPEG. It applies the LinearRaw sample linearization table, when present, without demosaicing. Profile tone curves, profile gain tables and semantic masks are not part of the linear camera-RGB result.

Header and opcode inspection establish geometry and colour basis without decoding every offscreen sensor. Unsupported required opcodes reject without a LibRaw fallback. One immutable developed camera-RGB source supplies all consumers. [Project reopening](projects.md#source-interpretation-and-identity) restores the input choice and uses the current decoder when the source is needed.

### Early highlight handling

Both developers apply shared CPU camera-RGB Blend after LibRaw development or SDK demosaic, before geometric lens correction. SDK LinearRaw bypasses Blend: the RGB samples do not locate original photosite clipping. Capture balance estimates colour independently of requested output WB and input mode. Missing capture balance, pre-balanced LibRaw clipping, or unsupported numerical headroom retain baseline development.

An original developed sample reaching the highlight white reference admits the frame. The [LibRaw bridge](../crates/raw/native/raw_bridge.cpp) translates usable `linear_max` values into developed codes and otherwise uses nominal development white. These values can come from the file or from LibRaw's estimate. The reference controls Blend, not decoder exposure scaling, and need not equal sensor saturation. The SDK uses its normalized white.

In capture-balanced units, Blend compares chroma with a common-white-limited signal, mixes channels through quadratic shoulders, then progressively desaturates high lightness. A hue-direction bound keeps the result inside nonnegative camera light for negative inversion. This trades brightness and colour for smoother highlights; it neither preserves the original RGB sum nor reconstructs missing detail. Below common balanced white the operation is identity, but genuine brighter colour can change even far from the samples that admit the frame.

Blend can lift weaker channels above normalized sensor white. Before SDK warps, a temporary power-of-two scale protects that headroom and is restored at final output, raising the warps' effective clipping ceiling. Completed source pixels supply measurements, proxies and rendering alike.

### Embedded Sony lens correction

Sony RAW development automatically applies available embedded vignetting, distortion and lateral chromatic aberration before inversion or camera-to-AP1 conversion — no measured flat field required. Distortion/CA Off is a camera-rendering preference, not an unavailable profile; unavailable components are skipped, while malformed available data rejects development. Converted DNGs do not inherit Sony profiles.

The current binding reconstructs one conservative valid rectangle at unchanged pixel pitch from the active image geometry; distortion and red/blue CA scales combine at the radial knots before interpolation. Shading multiplies each original developed sample **before** bilinear reconstruction (`2^(0.5 - 2^(v/8192 - 1))` at the knots, interpolated then reciprocated) — this is the [darktable 5.6.2 v2](https://github.com/darktable-org/darktable/blob/release-5.6.2/src/iop/lens.cc) interpretation; [RawTherapee 5.12](https://github.com/RawTherapee/RawTherapee/blob/5.12/rtengine/lensmetadata.cc) instead interpolates reciprocal gains, agreeing at knots but not between them. Neither decoder inspection nor these public interpretations proves exact vendor output.

Corrected originals retain continuous f32 camera samples (fractions and values above native white included) and release LibRaw's redundant development buffer. Without optical correction, sources retain native integer storage unless early highlight handling produces changed float pixels. [The source-storage study](diagnostics.md#sony-source-storage-precision) distinguishes rounding differences from headroom loss. All consumers use the corrected developed raster rather than applying their own lens warp: [flat references](flat-field.md) estimate residual illumination in those coordinates.

### Embedded Panasonic distortion

Panasonic RW2 development applies enabled distortion profiles from `DistortionInfo` (`0x0119`). The [darktable 5.8 interpretation](https://github.com/darktable-org/darktable/pull/21656) defines a radial polynomial on the sensor's active half-diagonal; development inverts it on a sampled grid. Sensor bounds set the optical centre and radius; the camera's aspect crop sets the output framing. Reconstruction uses the same camera-RGB path as Sony and trims the frame as needed for valid sampling at native pixel pitch. RW2 correction does not include shading or chromatic aberration.

### Embedded Nikon Z lens correction

Nikon Z development applies enabled [distortion](https://github.com/storytold/lightcraft/blob/main/docs/nikon-lens-corrections.md) on supported FX captures (Z 6, Z 6II, Z 7, Z 8, Z 9 and Z f) and 3:2 captures from the Z 30, Z 50, Z 50II and Z fc. The warp uses the stabilizer-dependent optical centre, the recorded zoom and the capture's active half-diagonal. DX uses its own active raster despite recording the same 21.6 mm radius field as FX. Reconstruction trims only for valid source support; unvalidated framings keep native development.

Supported FX and DX captures also apply vignetting independently. The embedded strength scales four even radial terms to give `1 + strength × (a r² + b r⁴ + c r⁶ + d r⁸)`, consistent with controlled NX Studio exports. The gain uses the same active half-diagonal and multiplies linear camera RGB at the source samples before bilinear reconstruction. Camera Off and unsupported records skip that component without disabling the other. Lateral chromatic aberration is not applied.

## Digital starting brightness

Digital uses the embedded camera preview as a per-capture brightness reference. Source preparation resolves the fixed gain; captured interpretation includes it in the camera-to-AP1 transform, so tools, repairs, viewer, thumbnails and exports receive the same normalized baseline pixels. The native samples and recorded colour matrix remain unchanged; no additional full-image pass is needed. Adjustment-layer grading follows that baseline.

The [estimator](../crates/core/src/photo_acquisition/starting_exposure.rs) samples the as-shot development directly, independently of display proxies. It compares interior AP1 luminance quantiles before brightness normalization with the embedded preview’s display-linear luminance. Declared sRGB and Adobe RGB previews use their own transfer curves and luminance coefficients, without an intermediate sRGB image; embedded ICC profiles retain colour-managed interpretation. Filmstrip display separately converts Adobe RGB to sRGB. A small [generated inverse neutral-ACES lookup](../assets/ocio/README.md#neutral-exposure-reference) translates display luminance into the current 100-nit rendering convention. This chooses roughly camera-like brightness without copying the camera's contrast, saturation or monochrome style. Photographer-set exposure compensation is not subtracted.

[Lazy source preparation](architecture.md#services-and-workers) resolves the value before publishing a processed positive, including cache hits and cold exports. Edits to crop, WB, exposure or look do not re-meter the capture. Missing usable colour/framing or insufficient nonclipped luminance produces an explicit unavailable result with zero starting EV; manual exposure remains available. [Projects](projects.md#save-accepted-choices-not-working-machinery) retain completed values separately from accepted controls.

## Film base and nominal exposure

**Dmin** is the roll’s film base measured as positive linear scan RGB. A transmission ratio `T` gives optical density `−log10(T)`, limited to 0–38. Light above base clips that measurement to zero; nonpositive light takes the dense endpoint. [Analyze](roll-analysis.md#2-measure-film-base) can raise the whole reference to accommodate supported picture shadows. Rendering uses the accepted reference as supplied.

For **B&W**, divide the sum of the three corrected scan readings by the sum of the base readings **before** taking the logarithm. Invert that one density and give all AP1 channels the same exposure. Scan light, gamma balance, baseline WB and chroma noise reduction do not participate. Photo and Project grading can still tone the photograph.

For **Colour**, measure transmission and limit optical density separately in each channel before mixing. The [scanner model](../crates/core/src/photographic/stages/interpretation/scanner.rs) estimates common RGB densities from the source camera matrix and the selected light. Its neutral reference is a representative simulated ramp, independent of the picture and gamma balance. White light uses nominal slope 0.50 and narrowband RGB uses 0.60, both mapped to 0.60. Invert the predicted forward matrix once per scan configuration. White light adds a bounded chromatic correction that vanishes on the neutral ramp. [Model data](../assets/scan/README.md) describes the fit and its limits.

After [gamma balance](#curve-balance-is-not-white-balance), a fixed [density matrix](../crates/core/src/processing/film_basis.rs) separates the three film records. Floor negative record densities at zero, invert each with the same characteristic, then convert the exposures to AP1 with the paired linear matrix. This representative still-film fit leaves colour differences between stocks; it does not infer a film type from the picture. Keep signed and above-one AP1 values.

For record density `D`, Gamma `g`, Toe `t` and Shoulder `s`, let `q = t ln(10) D / (g − sD)`. The unscaled response is `expm1(q)^(1/t)`. Toe 1 without shoulder reduces this to `10^(D/g) − 1`. Both materials start at Toe 2.5 without shoulder. Gamma starts at **0.60** for Colour and **0.65** for B&W.

### Metered grey and the reference negative

For film speed `S`, a reflected meter with constant 12.5 and an ideal on-axis lens place grey at `(π/4) × 12.5/S` lux·s. The [characteristic](../crates/core/src/processing/characteristic.rs) uses a representative speed point for each material:

| Material | Density above base | Exposure (lux·s) | Grey / speed exposure |
| --- | ---: | ---: | ---: |
| [Colour](https://www.iso.org/standard/11948.html) | 0.15 | √2/S | 6.94 |
| [B&W](https://www.iso.org/standard/3868.html) | 0.10 | 0.8/S | 12.27 |

The divisor is the unscaled response at the speed point times the exposure ratio divided by 0.18. All records use the same divisor. Editing the shape preserves the speed point. [Analyze](roll-analysis.md) meters the resulting photograph separately.

With **Simulated negative: None**, reproduction runs the receiving process’s default material characteristic forward on the graded positive. Colour paper and Frontier [reverse the fitted matrix pair](../assets/spektrafilm/README.md#positive-input-records) around that characteristic. Grey placement follows default inversion, independent of the roll’s controls. The [authoring parameters](../assets/looks/reference-negative.json) mirror these defaults for offline calculations.

### Finite continuation at zero transmission

At a normalized response of `2^16`, inversion switches to the tangent in transmitted light, with matching value and slope. This continuation starts before the shoulder denominator can vanish and reaches a finite value at zero; nonpositive samples use that endpoint. The GPU uses prepared coefficients and f32 logs/exponentials for ordinary pixels.

## Curve balance is not white balance

Gamma balance divides the characterized RGB densities by three relative factors before record separation. Exponentiating zero-sum log offsets keeps their geometric mean at one. Zero balance trusts the scanner estimate. Changing balance can correct a colour trend across densities without changing the scanner or the characteristic.

Photographic WB instead acts on the interpreted positive. Antitone uses Bradford adaptation: AP1 is converted to a cone-response basis, adjusted, and converted back; warmth/tint are coordinates for that operation, not Kelvin measurements.

| Adjustment | Role |
| --- | --- |
| Development WB | Acquired per source: unity for Negative, as-shot for Digital |
| Gamma balance | Adjusts relative colour densities |
| Film baseline WB | Shared photographic colour balance before Photo grading |
| Layer WB | Photographic colour balance at that layer's position, after any Film baseline |
| Project WB | Shared colour balance after all Photo layers, before Project tone and saturation |

The **Pick Gamma Balance** eyedropper characterizes the density of the area’s mean corrected scan light relative to Dmin and balances its three spans. The patch supplies a density span, not a white reference. The picker changes gamma balance only; use the Film white balance picker separately to neutralize a patch.

Standalone WB picks estimate a replacement at their own scope. The Photo pick measures after preceding layers and fits the selected layer's WB before its tone and saturation controls, accounting for coverage, inversion, strength and exposure. An uncovered patch or correction outside the control range rejects. The Conversion WB pick bypasses layer grading and the existing Film white balance.

### Gamma colour pivot

**Hold midtone colour** compensates Film white balance for changes to gamma and gamma balance. It holds the selected photo's existing midtone chromaticity after that balance and before Photo layers, look and output. Brightness, other densities and other photos can still shift.

Each gesture samples the selected photo's crop, already-detected picture bounds, or active raster inset by 5% per side, in that order. The pivot does not start detection. From up to 4096 original samples it retains corrected camera RGB for the middle luminance half of usable ungraded positives. The evidence and camera matrix stay fixed for the gesture.

Each proposed gamma inverts the frozen originals through the shared GPU response before positive averaging. Bradford conversion of the mean AP1 gives log-cone opponents; the difference between starting and proposed chromaticity is added to the Film white balance. The edit requires defined chromaticity and compensation within the control range. A continuous gesture references its starting gamma/WB pair, allowing an exact return with no net edit.

## Grade in a common working space

All interpretations supply an exposure-like AP1/ACEScg photograph with a D60 white. Photographic exposures use stops.

### Ungraded positive and repair placement

The ungraded positive is full-resolution signed/HDR AP1 after interpretation, including fixed Digital brightness normalization, but before the Film baseline or adjustment layers. Production repair inputs evaluate this composition on the original grid, with correction and interpretation resolved for the captured source.

Repairs from [Repair and Find dust](editor.md#repair-and-find-dust) share the same healing stage. Changes to calibration, response, correction or development require reevaluation; downstream grading does not. Every independent repair reads the same unrepaired input and preserves signed/HDR values. The [healing stage](../crates/core/src/photographic/stages/healing.rs) declares target and donor rectangles. Evaluation assembles those inputs independently of upstream tiling. The stage masks unused target cells before validation, solves each repair on the CPU, and replaces marked cells on the GPU only where healing succeeds. Completed units can be reused as ordinary images across downstream grades.

[Donor matching](../crates/core/src/repair/matching.rs) uses unmarked input context. Consistent structure can guide translations and gradient weighting, while full-detail colour matching remains active. The selected translation is stored separately from deterministic reconstruction.

Healing and nonlinear grading do not commute, so pre-grade donor matching can differ from matching graded input. Full-resolution repair composition precedes view filtering. Viewer and export consume those repairs; [navigation thumbnails](editor.md#positive-thumbnail-reuse) and measurement inputs omit them.

### Negative noise reduction

**Noise Reduction** in Conversion fades existing Film grain across the roll. It survives Analyze and follows the [input stage's switch and undo behavior](editor.md#input-stage-changes). Both amounts start at zero, bypassing separation. Digital, proxies, measurements and repair donors skip the stage.

**Scale** sets the expected grain spectrum and analysis neighbourhood. The [filter](../crates/core/src/photographic/stages/denoise/spectral.rs) targets 128 × Scale original pixels, adjusted for grid pitch. Windows span 8–256 cells; above that limit only the spectrum stretches. Between supported scales the graph blends corrections in proportion to log Scale. Each endpoint is a reusable `Value`, so the evaluator can retain its pixels across slider edits.

Staggered, tapered windows estimate grain power after subtracting a plane. The estimator pools nearby frequencies and measures fine grain separately where resolution permits. Broad luminance structure helps protect colour detail only with evidence at the corresponding frequency and orientation or in the colour signal itself.

**Luminance** and **Chroma** [fade the correction](../crates/core/src/photographic/stages/denoise/finish.wgsl) in linear AP1. Equal amounts interpolate toward the joint result. When Chroma is higher, its extra share restores colour relative to the original brightness. Using fully denoised brightness for that share would turn retained brightness grain into saturation changes.

### One complete image recipe

An [image recipe](../crates/core/src/image_recipe.rs) binds photographic edits to a concrete development and composition. Its neutral source captures either Digital starting exposure or scan correction and effective negative interpretation. Film baseline and colour treatments are downstream, so changing them leaves the repair source identity intact. Export captures accepted edits before waiting for a source, then binds them to the acquired geometry and starting exposure. The live editor can instead capture working edits and unfinished repair instructions. Already-developed inputs can supply their camera basis and geometry directly.

Camera-preview loading and [starting-exposure preparation](../crates/core/src/photo_acquisition/starting_exposure.rs) happen before graph authoring. A file-bound Digital recipe awaiting exposure is not ready to render; an explicit unavailable result means zero starting EV. The graph validates samples and derives device resources from the recipe without reopening the RAW or filling in shared photo state. Rendering a positive validates calibration. Scene-linear export bypasses both colour assets. Donor search reads the same unrepaired prefix through the [repair source adapter](../crates/core/src/repair/image_source.rs).

The recipe describes intent. [Composition](../crates/core/src/photographic/graph/composition.rs) acquires resources for the requested endpoint and returns a complete `Value`. A ready calculation can finish on the first poll during paint. If composition suspends, the consumer retains the future while the request is live. The stage owns expensive work and sharing; consumers need no effect-specific preparation sequence.

Request equality tracks captured intent; graph identities determine computational compatibility. Reuse also needs available pixels on the requested grid: a fused intermediate need not have stored output. Repair bookkeeping and disabled controls remain captured values rather than mathematical operation arguments.

### Input and grading have separate contracts

[Photographic composition](../crates/core/src/photographic/graph/composition.rs) keeps recipe prefixes and quality variants beside their shared stage sequence. Graph construction captures repair instructions; [execution](../crates/evaluation/src/evaluation/context/unit.rs) owns readback and schedules whole-repair solves. Named endpoints select early reconstruction, repairs and emulation for originals, physical views, camera proxies and measurements. Render paths share MTF, halation and grain. Camera proxies omit original-coordinate repairs. [Requests](../crates/core/src/photographic/graph/request.rs) select endpoints. Canvas requests supply their presentation grid. Graded thumbnails retain their uploaded camera proxy for reuse across edits. The source recipe supplies calibration and camera conversion to graph construction and CPU repair input. Interpretation and grading retain the shader arguments they prepare for the requested calculation. Measurements and repairs consume original-grid prefixes without downstream emulation; measurements bypass repairs. [`InputTransform`](../crates/core/src/photographic/stages/interpretation.rs) and [`Grading`](../crates/core/src/photographic/stages/grading.rs) also support directly authored calculations. Uploaded camera samples and mapping are immutable; separate correction choices can share them.

[Photographic calculations](../crates/core/src/photographic/graph.rs) expose camera codes, corrected light, interpreted, neutral, baseline, graded, processed and output endpoints. Prefix functions author and admit their upstream needs; baseline measurements omit layer preparation. Inspection branches before inversion and uses its own viewing transform. [Photographic stages](../crates/core/src/photographic/stages.rs) own their mathematics, bindings and upstream reads. [Rendering requests](../crates/core/src/rendering/preview/view/rendering.rs), [original refinement](../crates/core/src/refinement.rs) and [export](../crates/core/src/gpu_export/job.rs) consume authored Values and raster demand. Generic [evaluation](../crates/evaluation/src/evaluation.rs) plans dependencies, resources and production. Original, resident-camera and physical-view graphs retain their distinct sampling order [below](#physical-view-processing-is-an-approximation). WGSL bodies live beside their mathematical Rust owners. [Interpretation and grading](../crates/core/src/photographic/stages/shader.rs) share shader functions; [flat-field correction](flat-field.md#working-on-this-area) binds its own gain map.

[Values](../crates/evaluation/src/evaluation/value.rs) own immutable mathematical definitions, ordered operands and captured assets. Requests select coverage without replacing those definitions. An operation describes [unit-local Calculations](../crates/evaluation/src/evaluation/value/calculation.rs) with actual input windows; the compiler chooses their backend work units. Publication and reuse follow the Value's declared [Output](../crates/evaluation/src/evaluation/contract.rs), rather than the temporary instructions. [Gaussian blur](../crates/core/src/gaussian/operation.rs) declares its neighbourhood and lowers to two passes sharing one WGSL body; healing uses whole f64 CPU calculations followed by GPU replacement composition. Pointwise inputs arrive as pixels; neighborhood inputs have sampling functions. Tables carry masks and spatial indices; byte-copy concatenation joins replacement arguments. The compiler supplies bindings and output writes. Shared [Programs](../crates/evaluation/src/evaluation/execute.rs) retains parsed, validated and linked shader code alongside GPU pipelines; argument bindings remain per request. The compiler bounds expression expansion and declared per-pixel sampling work.

Stored arguments retain their complete upstream definitions and actual layouts. Image reuse follows captured operations, upstream values, and raster bounds and sampling rather than shader bytes or output allocations; anonymous inputs require their actual shared definition. One [materialization store](../crates/evaluation/src/evaluation/materializations.rs) discovers immutable host and GPU images, including source uploads, independently of byte-bounded optional retention. Compatible overlapping pieces can supply a region without holes, within backend binding limits. Each retained key type supplies one hash consistent with its exact equality. A cached fingerprint narrows lookup to candidates in recency order; exact calculation and layout still govern reuse and joining. Hashing can skip large payloads that equality still checks. Pending commands and submissions own the buffers they need. Finished images don't keep their evaluation inputs; reuse across requests follows optional retention. Complete compatible RGBA32 buffer coverage can also be assembled by GPU copies when it exceeds sampling-binding limits. Recorded results become discoverable after submission, not abandoned preparation.

For preview and bounded export, the [region planner](../crates/evaluation/src/evaluation/plan.rs) chooses shader fusion from the graph, requested geometry and device limits. It can share a rectangle when one declared read contains all the others. Only then does it [bind stored images](../crates/evaluation/src/evaluation/plan/recording.rs) at raster boundaries. A hit can remove a whole producer but cannot split a fused expression or free capacity to fuse more operations. Changing those groups can change floating-point rounding, including in full-precision exports.

A [drawable image request](../crates/evaluation/src/evaluation/context/prepared.rs) is one future for the whole batch. The first poll can return cached images or record from resident inputs with ready programs. It never starts or waits for shader compilation. Continuing the same future lets workers finish planning, compilation and any missing image production. Dropping it withdraws demand. Preview composition declares its filtered input worth reusing across grading or inspection edits. Evaluation materializes that read when needed; its identity is independent of the producer's tiling. Workers claim declared natural units inline rather than queueing child work onto their occupied blocking pool.

[View reconstruction](../crates/core/src/reconstruction.rs) describes content over contributing source spans; noncontributing repairs do not alter content identity. [Evaluation](../crates/evaluation/src/evaluation/context/source_residency.rs) considers missing images together: a broad request can admit a lossless whole-source GPU texture even when the first request is narrow. The editor sizes this upload allowance from [hardware capacity](../crates/editor/src/editor/cache_limits.rs), independently of cache settings. The batch holds the texture through execution even when optional retention is zero. Preview production can retain the texture for later inversion edits. Streamed exports can reuse an existing texture but do not retain new ones. The calculation and sampling grid stay unchanged: without a texture, the evaluator acquires the needed source rectangles.

Complete frames and regional results share a byte-bounded cache. To keep a stream of large intermediates from displacing small, expensive results, [eviction](../crates/evaluation/src/evaluation/materializations/recency.rs) ranks images by estimated production work per byte. The [estimate](../crates/evaluation/src/evaluation/cost.rs) uses CPU kernel time and GPU dispatch and transfer sizes. It takes the higher of the image’s own work per byte and the total work per byte across all images produced for it. This gives a cheap final pass some credit for expensive inputs without charging their full cost to every consumer.

Evictions advance the priority of new and reused images relative to idle ones. Using a cached positive refreshes that image, not its camera source. Planning probes refresh neither. Live consumers keep their images independently of optional retention. An evicted image still in use can regain cache ownership only if there’s space, so repeated submissions cannot displace other results to readmit it.

[Bounded area reconstruction](../crates/core/src/reconstruction/phases.rs) lowers to contribution, ordered weighted-combination and coverage-output expressions. Paired records preserve means, mass and flags without packing away numerical precision. The compiler assigns live records to reusable scratch slots. View units use a 256-cell side for fine regional reuse. Reductions can group up to 768×768 output cells when their projected source window stays small enough. Fractional coordinates follow absolute grid indices so changing the unit origin does not shift the weights. Declared outputs, state and phase reads are checked against device/storage limits before acquisition. Whole-window coalescing uses the device's buffer/binding limits; otherwise ordinary source contributions execute. Compiler expansion and description limits protect planning. Unsupported units reject without searching for a smaller spatial subdivision. Traversal dimensions affect execution, not mathematical identity.

The same kernels record into caller-owned encoders or execute on workers. Recorded steps can sample upstream functions instead of allocating an image for every thin read. Isolated linkage keeps shader programs independent of preceding step count. Recording currently admits at most 32 compute/render passes to limit raw command-buffer accumulation inside an encoder on Metal. Longer calculations remain phased on workers.

Execution acquires enclosing source windows or aligned view slices with real-edge extension and packed-coordinate uncertainty, avoiding thousands of narrow reads for rotated footprints. [Area weights](../crates/core/src/reconstruction/footprint.wgsl) determine contribution. For a tilted footprint, integrating along its four edges gives the overlap without constructing a clipped polygon for each source cell. The worker executor can bind a produced GPU buffer directly to a read-only input with the same calculation, rectangle and layout. A declared read can span several producer units. The worker assembles the requested rectangle even when the producer units have different bounds. Composed sampling can reuse the assembled image through ordinary retention. Assembly uses fixed transfer traversal and commits ready-copy batches before calculating or waiting for another unit. Related roots can interleave phases and share containing source images through ordinary materializations.

A [run](../crates/evaluation/src/evaluation/working.rs) owns deduplicated physical resources through GPU completion independently of cross-request retention. GPU-only submissions can overlap within a bounded queue; readback and worker completion wait for required work. Cancellation preserves completion-owned cleanup. Cache limits control optional retention, not total GPU memory: live outputs, state, and inputs still depend on declared support.

### Photographic tone and saturation

Photo layers and the Project grade apply the same [controls](../crates/core/src/grade.rs) in order: exposure and Bradford WB in AP1, then Tone and OKLab Saturation/Vibrance. The Project grade shapes the input to Rendering across all photos, including those with no layers.

Shadows and Highlights apply one exposure gain per pixel before Contrast. AP1 luminance in the Contrast ACEScc coordinate selects the side of fixed middle grey (0.18), independently of Pivot. Each slider acts only on its side of grey. Its offset starts at zero with zero slope and grows toward the set EV without a hard cutoff. Zero is identity, and the gain leaves black at zero and retains RGB ratios and signed channel values.

Contrast scales an ACEScc coordinate around a pivot. Nonnegative inputs use the published encoding; negative inputs follow its tangent at zero, with matching inverse decoding and no interchange ceiling. This signed extension retains negative working values; reducing contrast still lifts black.

Preserve blends the combined Shadows, Highlights and Contrast result's OKLab a/b toward pre-Tone a/b while retaining its L. AP1/D60 is Bradford-adapted to D65 for OKLab, with signed cube roots and no gamut clipping. One restores pre-Tone OKLab hue and chroma, not necessarily perceived saturation. Neutral greys retain the same tone curve throughout.

Saturation scales OKLab a/b uniformly, retaining L and hue. Vibrance adds a selective chroma gain, strongest in muted colours: `gain = saturation * (1 + vibrance * w)`, with `w = (L/4)² / ((L/4)² + a² + b²)`. This smooth, exposure-independent weighting is half-strength at `C/|L| = 1/4`; black remains unchanged. Vibrance spans −1 to +1, with zero as identity. Exact neutrals stay neutral, and zero Saturation stays grey at every Vibrance setting. Neither control clips the working gamut or applies skin-tone protection. Preserved OKLab lightness is not constant AP1 luminance; downstream colour treatments and ACES can change the displayed relationship.

### Adjustment layers change controls, not rendered pixels

Photo layers run bottom to top in the editor's list with global, linear-gradient or radial-gradient coverage. The snapshot keeps the Project grade separate so a layer measurement can stop inside the Photo stack. Rendering evaluates it at full weight after the last layer in the same grading pass.

Coverage, inversion and strength produce a weight between zero and one: exposure, WB, Shadows, Highlights and Vibrance scale by it, while contrast and saturation interpolate toward identity. Thus half coverage of +1 EV means +0.5 EV — not a halfway blend of two output pixels. Masks are analytic gradients, not retained rasters; [geometry](geometry.md#source-anchored-local-masks) explains why composition and navigation must not move them. Grading consumes immutable snapshots. When a mask exceeds the shader's numerical range, its layer has no effect, even when inverted. The snapshot still retains the authored mask so it can be edited.

### Film texture

Rendering owns coupled image-MTF/grain and independently enabled halation after the Project grade, before LUT, Reproduction and ACES. [Composition](../crates/core/src/photographic/graph/composition.rs) places [image MTF](../crates/core/src/photographic/stages/image_mtf.rs), halation, then RGB log-light [grain](../crates/core/src/photographic/stages/grain.rs). The stages own their settings, mathematics and upstream reads; [common execution](architecture.md#pixel-stages-and-spatial-support) manages the supplied work and resources.

Size is a percentage of the accepted cropped frame's shorter side, measured in original-source pixels. A tighter crop therefore reduces the source-unit MTF blur and grain scale instead of magnifying an uncropped-frame blur. Exact turns/flips, viewport zoom, pan and output resolution do not redefine that reference. Size uses a fixed grain-basis unit; spectrum scale is 1.375 times that value. GrainSettings stores both lengths; its shared Size control scales them proportionally, preserving the authored image-response/grain relationship rather than adding independently scaled noise over the image.

The persistent source ID seeds the continuous grain field in original source coordinates. Amount is green log-light RMS of the continuous grain field before pixel integration. Averaging reduces its visible variance; magnification retains the original-pixel footprint. Neither the Amount reference nor the crop-relative spectrum depends on source resolution. Colour runs from shared monochrome through the fitted RGB covariance at its midpoint to stronger chroma. Mean compensation preserves expected AP1 light without tone-dependent strength compensation.

The Grain toggle controls MTF/grain, independently of Halation; both disabled produce the clean plate. Amount zero retains image MTF and omits the grain effect. A previously generated field may remain cached for reuse without executing grain. Controls are visible for Digital, while stored enabled settings can process other positive interpretations. Source inspection bypasses emulation. Immutable grain fields survive Amount, Colour and photographic edits; geometry, Size or seed changes require reevaluation. Cold generation grows with footprint relative to grain Size, so very fine grain in reduced views remains expensive; the current view-sized cache does not reuse overlapping fields across pan or zoom.

The **35mm** preset supplies the reference texture and halo values. **Medium format** uses a nominal 6×6 frame: its spatial lengths are multiplied by 24/56, while grain Amount/Colour and halo Strength stay unchanged. This is a geometric appearance starting point, not a stock profile. Finer relative grain naturally loses more visible contrast through pixel averaging. Preset selection replaces actual values while preserving each effect's enable state; subsequent controls keep the same units and ranges, rather than percentages of the chosen preset.

### Halation

[Halation](../crates/core/src/photographic/stages/halation.rs) redistributes positive AP1 light through a unit-sum Gaussian after completed image MTF and before grain, LUT, Reproduction and ACES. It runs independently of MTF/grain enablement. Its own Core size is Gaussian sigma as a percentage of the accepted crop's shorter side; grain Size does not change it. Both settings groups use Digital-only control visibility while allowing stored enabled settings on other positive interpretations. Source inspection bypasses both.

For each channel, `P = max(E, 0)` generates the halo and `H = E + alpha * (blur(P) - P)`, with `alpha = k / (1 + k)`. Strength is the red coefficient `k`; green uses 0.56 times it and blue is retained without redistribution. The starting values, Core size 0.109% and Strength 0.54, approximate a warm fringe merging into the highlight when composed with the 35mm reference image MTF. They redistribute about 35% of red and 23% of green light, adding channel-dependent spatial attenuation to the image MTF. The complete response is not a single Gaussian blur. These AP1 coefficients describe an appearance choice, not recovered film-layer sensitivities. The signed original remains in the result; negative neighbours can receive positive light but cannot generate it. Constant fields stay unchanged, while structured neutral edges can gain red/orange surrounds and complementary core shifts. There is no highlight threshold or clipped-highlight reconstruction.

The kernel uses separable, four-sigma-truncated discrete taps with constant extension at actual source edges and real neighbours across crop, tile and viewport boundaries. Physical views use the same effect at their declared pitch, retaining the [view approximation](#physical-view-processing-is-an-approximation); original-sample evaluation processes before reconstruction.

### One f32 photographic implementation

GPU source conversion, illumination correction, inversion, camera matrices, repair composition and photographic grades use ordinary f32 arithmetic. Preview, export, photographic measurements, candidate responses and repair inputs share those operators. Signed and above-one working values remain available to downstream stages; area reconstruction separately accumulates original-cell contributions.

Additional precision carries compilation and execution costs on every photograph. It needs evidence of a meaningful difference in real photographic output, rather than disagreement with f64 in a constructed cancellation case. CPU statistics, fitting and repair reconstruction retain f64 arithmetic, consuming shared f32 forward pixels. GPU fitters account for their forward model's residual resolution while retaining conditioning checks. [Photographic diagnostics](diagnostics.md#photographic-arithmetic) produce paired rendered files for that assessment.

Continuous signed contrast and the film-base continuation retain explicit zero-input limits. Interpretation, grading and multiplicative grain bound extreme arithmetic locally, leaving factor-four f32 headroom for subsequent sums and interpolation. Exponentials saturate before overflow; overflowing matrix products retry on normalized operands. Ordinary signed/HDR values retain their range for grading and [output rendering](colour-and-output.md#render-for-a-declared-target), rather than being clipped to display white. Repair magnitude does not veto grading or omit a requested patch. Film base must remain positive and normal after f32 packing so camera-light ratios stay defined.

### Physical-view processing is an approximation

Interpretation and repair precede affine-footprint reconstruction of the signed/HDR f32 AP1 positive. From Fit through 1:1, the viewer applies [negative noise reduction](#negative-noise-reduction) on the reconstructed view grid. Above 1:1 it filters original samples before enlargement, so repeated display pixels cannot distort the grain estimate. Both paths grade on the view grid. Export filters and grades original samples before output reconstruction.

The normal canvas reconstructs directly onto the presentation grid, then applies grading, MTF, halation, footprint-integrated grain and display rendering. Filters read real neighbours beyond the viewport on that grid. At fit-to-window, MTF or halation narrower than a preview pixel can be understated; zooming in resolves finer effects. Grain's Gaussian footprint approximation omits signal–grain correlation within a pixel. Original-sample evaluation for precision tools and export applies the complete photograph before output reconstruction. Framed proxy views use the same presentation-grid grading and effects, starting from reduced camera samples instead of repaired originals. Graded thumbnails use the proxy's own resolution.

Filtering before nonlinear grading does **not** commute with original-sample grading before reconstruction, and footprint-centre local masks are not the original-sample mask integral. These are preview approximations, not changes to the photographic model or export authority: the appearance requirement is the same photograph in the file, potentially with better-resolved detail. Source inspection similarly acquires filtered linear AP1 from corrected camera light without inversion, applying its [viewing WB and exposure](colour-and-output.md#source-inspection-has-its-own-exposure-convention) before pinned ACES. [Editor ownership](editor.md#a-stable-working-view-while-grading) and [diagnostics](diagnostics.md#stable-float32-view-grading) keep those distinctions explicit.

## Important boundaries

Inversion requires finite, positive Dmin in every camera channel. Inspection can use an uncalibrated scan. [Analyze](roll-analysis.md) evaluates the same graph up to the quantity it needs: changing the characteristic cannot change the measured densities.

## Working on this area

- [Processing](../crates/core/src/processing.rs): calibration, input interpretation and Film baseline settings.
- [Colour](../crates/core/src/color.rs): working-space matrices, balance coordinates and Bradford WB.
- [Photographic grading](../crates/core/src/photographic/stages/grading.rs): Film baseline, tone and colour, and stable signed evaluation.
- [Sampling](../crates/core/src/sampling.rs): manual reference and neutral fitting.
- [Photographic composition](../crates/core/src/photographic/graph/composition.rs): stage order, reusable prefixes and quality variants.
- [Adjustment layers](../crates/core/src/adjustment_layers.rs) and [grades](../crates/core/src/grade.rs): coverage, shared control settings and complete ordered snapshots.

GPU photographic components define the rendered pixels; CPU calculations prepare parameters and perform statistics, fitting and healing. Test expectations need their own justification: a second renderer establishes agreement, not photographic correctness. Start with the [test guidance](development.md#meaningful-tests) and relevant [development checks](development.md#feature-specific-checks).