# From RAW measurements to a graded photograph

Preview and export describe **one photograph**. [Photographic composition](../crates/core/src/photographic/graph/composition.rs) defines the order through the final colour treatments. Display rendering adds only the target transform. Tools can stop at an earlier result. [Preview quality](#physical-view-processing-is-an-approximation) determines which samples enter that sequence and where to move work to the view grid.

Read the sequence first at original resolution:

```text
decoded sensor measurements + calibration and embedded corrections
  → GPU development → unbalanced linear camera RGB
  → source construction → optional scan flat-field correction
  → interpretation
      Negative:
        Colour: scanner densities → balanced records → exposures → AP1
        B&W: combined transmission → one density → neutral AP1
      Digital: as-shot camera-to-AP1 transform with fixed starting exposure
  → ungraded working positive → optional repairs
  → Film scan: optional noise reduction
  → Film scan: baseline exposure and, for colour, photographic white balance
  → Photo: ordered adjustment layers
  → Project: shared whole-image grade
  → optional emulation: image MTF → halation → grain
  → optional creative LUT → optional Reproduction
  → scene-linear AP1 photograph
      scene-linear export: reconstruct and convert to AP0
      display rendering: apply the ACES target transform
```

**Negative** inverts light transmitted through film relative to its base: denser film becomes a brighter positive. [Roll analysis](roll-analysis.md) chooses starting calibration and grading. **Digital** treats the capture as a positive. Source inspection branches from corrected camera light before either interpretation. [Colour and output](colour-and-output.md) explains the viewing and file transforms.

## Start with the camera's measurements

[Native decoding](native-development.md) supplies an immutable [capture](../crates/raw/src/raw/capture.rs): stored measurements, sensor calibration, geometry, colour metadata and correction instructions. LibRaw handles non-DNG RAWs and Adobe’s SDK handles DNGs. [Acquisition](../crates/core/src/photo_acquisition/native.rs) checks the capture against the registered file and its inspected facts. Registered files are treated as immutable. Switching between Negative and Digital can reuse a capture even while it is loading.

[GPU development](../crates/core/src/photographic/camera/development.rs) takes only that capture and file identity. Its result is a `Value`: a definition of unbalanced linear camera RGB, evaluated for the requested regions. **Zero is the calibrated black level and one is nominal white**, not a clamp or a brightness target. Keep negative noise excursions and above-white headroom. Clipping before averaging would bias shadow measurements and discard highlight differences.

Follow the samples through development:

1. **Stored raster.** Apply recorded corrections such as DNG bad-pixel repair and gain maps in their declared order, including support in inactive margins. Integer-domain gains round and saturate at this stage.
2. **Active sensor.** [Linearize](../crates/core/src/photographic/camera/development/linear.rs) the codes, subtract the local black level, undo any balance already applied by the camera, normalize by the usable range and apply linear gain maps. The minimum white-minus-black range per stored plane sets the scale; spatial black offsets are additive.
3. **Reconstruction.** [Bayer DHT](../crates/core/src/photographic/camera/development/bayer.rs) uses colour ratios to limit transfer of green texture into weaker channels. [X-Trans](../crates/core/src/photographic/camera/development/xtrans.rs) compares directional candidates in a fixed colour basis. Three-channel captures such as LinearRaw skip demosaicing.
4. **Developed frame.** After highlight handling and embedded optical correction, expose the valid frame at native pitch on the unrotated active-area grid. Its origin can be nonzero. A default crop limits the result, not the neighbours available for demosaicing or a warp. [Composition and orientation](geometry.md) act on this frame.

A measured [flat field](flat-field.md) corrects **residual** scan illumination in developed-frame coordinates, before interpretation. Source inspection sees the same correction. A film base and its picture must be measured in the same camera-light units.

### Early highlight handling

[Highlight repair](../crates/core/src/photographic/camera/development/repair.wgsl) estimates missing colour after demosaicing and before geometric correction. It needs a usable capture balance and evidence of which photosites clipped. Already-balanced mosaics and three-channel captures skip it. The estimate uses the capture balance internally and returns **unbalanced** light, independently of the chosen interpretation.

Each measured site carries its clipping decision through the linear gain map. A gain below one can dim a clipped site; a gain above one can lift an unclipped site above nominal white. Use the declared linear limit when available, otherwise 99.9% of the local range for LibRaw or nominal white for SDK DNG.

For each channel, `f` is the fraction of that colour’s measured sites reaching the threshold in the original 3×3 neighbourhood. Without a hit the channel stays unchanged. Otherwise its repair weight ramps from zero to one over the last `6% × f` below threshold.

In capture balance, each channel’s weight controls its lift towards the **opposed estimate**: average the cube roots of the other two channel means in that neighbourhood, then cube the result. The channel with the highest capture-balanced white anchors the **neutral estimate**. The others rise towards its centre value in proportion to the smaller of their weights. Each channel takes the larger lift. This suppresses casts but can brighten and desaturate genuine colour.

### Embedded optical correction

The [optical stage](../crates/core/src/photographic/camera/development/optics.rs) applies source shading before mixing neighbours. For a geometric correction it maps each output position back to the source for each colour, then [interpolates](../crates/core/src/photographic/camera/development/optics.wgsl) with a 4×4 Catmull–Rom kernel. Keeping displacement separate from the integer position preserves small chromatic shifts far from the origin. DNG rectilinear warps use the active bounds for their optical centre, not the default crop. Converted DNGs follow their own correction instructions.

#### Sony

Sony RAW development applies available embedded vignetting, distortion and lateral chromatic aberration. Distortion/CA Off is a camera-rendering preference, not an unavailable profile; unavailable components are skipped, while malformed available data rejects development.

The [profile](../crates/raw/src/raw/sony.rs) combines distortion and red/blue CA scales at the radial knots before interpolation. Shading uses attenuation `2^(0.5 - 2^(v/8192 - 1))` at the knots, interpolated then reciprocated. This follows the [darktable 5.6.2 v2](https://github.com/darktable-org/darktable/blob/release-5.6.2/src/iop/lens.cc) interpretation; [RawTherapee 5.12](https://github.com/RawTherapee/RawTherapee/blob/5.12/rtengine/lensmetadata.cc) interpolates reciprocal gains, agreeing at knots but not between them. The [storage study](diagnostics.md#sony-source-storage-precision) distinguishes rounding differences from headroom loss.

#### Panasonic

Panasonic RW2 development applies enabled distortion profiles from `DistortionInfo` (`0x0119`). The [darktable 5.8 interpretation](https://github.com/darktable-org/darktable/pull/21656) defines a radial polynomial on the sensor's active half-diagonal; development inverts it on a sampled grid. Sensor bounds set the optical centre and radius; the camera's aspect crop sets the output framing. Reconstruction uses the same camera-RGB path as Sony and trims the frame as needed for valid sampling at native pixel pitch. RW2 correction does not include shading or chromatic aberration.

#### Nikon Z

Nikon Z development applies enabled [distortion](https://github.com/storytold/lightcraft/blob/main/docs/nikon-lens-corrections.md) on supported FX captures (Z 6, Z 6II, Z 7, Z 8, Z 9 and Z f) and 3:2 captures from the Z 30, Z 50, Z 50II and Z fc. The warp uses the stabilizer-dependent optical centre, the recorded zoom and the capture's active half-diagonal. DX uses its own active raster despite recording the same 21.6 mm radius field as FX. Reconstruction trims only for valid source support; unvalidated framings skip this correction.

Supported FX and DX captures also apply vignetting independently. The embedded strength scales four even radial terms to give `1 + strength × (a r² + b r⁴ + c r⁶ + d r⁸)`, consistent with controlled NX Studio exports. The gain uses the same active half-diagonal and multiplies linear camera RGB at the source samples before cubic reconstruction. Camera Off and unsupported records skip that component without disabling the other. Lateral chromatic aberration is not applied.

### Ordered RGB source measurements

An authored [project source](projects.md#source-interpretation-and-identity) can recursively combine three ordered sources. [Construction](../crates/core/src/photographic/graph/source.rs) develops each capture independently, then forms `(sum(red), sum(green), sum(blue))` at each original cell. Each sum uses that input’s three unbalanced channels, retaining signed noise and headroom rather than applying luminance weights or a camera matrix. The current construction assumes identity registration and requires identical developed frame origins, dimensions and grids.

Inspection and Digital use a synthetic linear-sRGB-to-AP1 matrix for these intensities, not a physical camera characterization. Film-base and transmission measurements use the unmixed sums before that colour conversion; colour negatives use the same scanner model as single-capture sources. The accepted [flat field](flat-field.md#apply-gains-before-inversion) applies after combination.

## Digital starting brightness

For a single capture, Digital uses the embedded camera preview as a brightness reference. [Interpretation](../crates/core/src/processing.rs) combines the fixed gain with the as-shot camera-to-AP1 transform. Tools, repairs, viewer, thumbnails and export use the same starting brightness without altering the sensor samples or recorded colour matrix.

The [estimator](../crates/core/src/photo_acquisition/starting_exposure.rs) requests equal-area means of developed camera light on its own grid, independently of display proxies. It applies the as-shot transform and compares interior AP1 luminance quantiles before brightness normalization with the embedded preview’s display-linear luminance. Declared sRGB and Adobe RGB previews use their own transfer curves and luminance coefficients, without an intermediate sRGB image; embedded ICC profiles retain colour-managed interpretation. Filmstrip display separately converts Adobe RGB to sRGB.

A small [generated inverse neutral-ACES lookup](../assets/ocio/README.md#neutral-exposure-reference) translates display luminance into the current 100-nit rendering convention. This chooses roughly camera-like brightness without copying the camera's contrast, saturation or monochrome style. Photographer-set exposure compensation is not subtracted.

An RGB source uses **zero starting EV**: no constituent’s embedded preview describes the combined photograph.

[Photo acquisition](architecture.md#capture-acquisition-and-retention) resolves the value before publishing a processed positive, including cache hits and cold exports. Edits to crop, WB, exposure or look do not re-meter the capture. If the preview is missing or incomparable, or too few unclipped samples remain, the meter reports an unavailable reference. That means zero starting EV; manual exposure remains available. [Projects](projects.md#save-accepted-choices-not-working-machinery) retain completed values separately from accepted controls.

## Film base and nominal exposure

**Dmin** is the roll’s film base, measured as linear scan RGB. Inversion requires a finite, positive value in each channel. A transmission ratio `T` gives optical density `−log10(T)`, limited to 0–38. Light above base clips that measurement to zero; nonpositive light takes the dense endpoint. [Analyze](roll-analysis.md#2-measure-film-base) can raise the whole reference to accommodate supported picture shadows. Rendering uses the accepted reference as supplied.

For **B&W**, divide the sum of the three corrected scan readings by the sum of the base readings **before** taking the logarithm. Invert that one density and give all AP1 channels the same exposure. Scan light, gamma balance, baseline WB and chroma noise reduction do not participate. Photo and Project grading can still tone the photograph.

For **Colour**, measure transmission and limit optical density separately in each channel before mixing. The [scanner model](../crates/core/src/photographic/stages/interpretation/scanner.rs) estimates the developed negative’s net Academy Printing Density (APD). The capture’s camera matrix and selected light predict how the camera would read a given APD triple. Invert this [quadratic response](../assets/scan/README.md#inversion) per pixel, limiting the tangent step near folds. The result is a common measurement across scanners, not a reconstruction of individual dyes or an adjustment to the film’s contrast.

After [gamma balance](#curve-balance-is-not-white-balance), a fixed [density matrix](../crates/core/src/processing/film_basis.rs) separates the three film records. Floor negative record densities at zero, invert each with the same characteristic, then convert the exposures to AP1 with the paired linear matrix. The [shared still-film fit](../scripts/film/README.md#chart-refinement) leaves colour differences between stocks; it does not infer a film type from the picture. Keep signed and above-one AP1 values.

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
| Camera interpretation | Unity basis for colour negatives, as-shot camera transform for Digital |
| Gamma balance | Adjusts relative colour densities |
| Film baseline WB | Shared photographic colour balance before Photo grading |
| Layer WB | Photographic colour balance at that layer's position, after any Film baseline |
| Project WB | Shared colour balance after all Photo layers, before Project tone and saturation |

The **Pick Gamma Balance** eyedropper characterizes the density of the area’s mean corrected scan light relative to Dmin and balances its three spans. The patch supplies a density span, not a white reference. The picker changes gamma balance only; use the Film white balance picker separately to neutralize a patch.

The Photo picker measures the patch’s area-weighted mean AP1 after preceding layers, before any controls on the selected layer. It replaces that layer’s WB with the full-strength correction that neutralizes the mean. The patch can lie entirely outside the mask: mask and strength scale the correction only when applying the layer. The picker rejects corrections outside the control range. The Conversion WB pick bypasses layer grading and the existing Film white balance.

### Gamma colour pivot

**Hold midtone colour** uses the same reference for every photo: equal scanner-corrected RGB densities at the [default colour curve’s metered grey](#metered-grey-and-the-reference-negative), about 0.627 above film base. The [inversion model](../crates/core/src/photographic/stages/interpretation/model.rs) evaluates this fixed patch at the starting and proposed gamma and gamma balance.

Adding the difference in Bradford log-cone opponent coordinates (starting minus proposed) to Film white balance preserves the patch’s existing chromaticity. Brightness and colours at other densities can change. If gamma balance stays neutral, changing gamma alone leaves Film white balance untouched. Undefined colour or compensation outside the Film WB range rejects the edit.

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

Size is a percentage of the accepted cropped frame's shorter side, measured in original-source pixels. A tighter crop therefore reduces the source-unit MTF blur and grain scale instead of magnifying an uncropped-frame blur. Exact turns/flips, viewport zoom, pan and output resolution do not redefine that reference. The **35mm** preset pairs Size 0.040% (spectrum scale 1.375 × Size, or 0.055%) with image Gaussian sigma 0.033%. This blur acts on top of the digital camera’s own response. The Size control scales both lengths proportionally, preserving the [saved ratio](projects.md#save-accepted-choices-not-working-machinery).

The persistent photo ID seeds the continuous grain field in original source coordinates. Amount is green log-light RMS of the continuous grain field before pixel integration. Averaging reduces its visible variance; magnification retains the original-pixel footprint. Neither the Amount reference nor the crop-relative spectrum depends on source resolution. Mean compensation preserves expected AP1 light without tone-dependent strength compensation.

Colour runs from monochrome through the [fitted RGB mixture](../crates/core/src/photographic/stages/grain.rs) at 0.5 to stronger chroma. The two spatial scales mix channels differently so colour correlations can change as pixels are averaged. The fit uses smooth 35 mm scan patches at native sampling and after 2× and 4× averaging. Subtracting estimated camera noise covariance before fitting helps avoid reproducing digitisation noise as film grain.

The Grain toggle controls MTF/grain, independently of Halation; both disabled produce the clean plate. Amount zero retains image MTF and omits the grain effect. A previously generated field may remain cached for reuse without executing grain. Controls are visible for Digital, while stored enabled settings can process other positive interpretations. Source inspection bypasses emulation. Immutable grain fields survive Amount, Colour and photographic edits; geometry, Size or seed changes require reevaluation. Cold generation grows with footprint relative to grain Size, so very fine grain in reduced views remains expensive; the current view-sized cache does not reuse overlapping fields across pan or zoom.

**Medium format** uses a nominal 6×6 frame: all 35mm texture and halo lengths are multiplied by 24/56, while grain Amount/Colour and halo Strength stay unchanged. This is a geometric appearance starting point, not a stock profile. Finer relative grain naturally loses more visible contrast through pixel averaging. Preset selection replaces actual values while preserving each effect's enable state; subsequent controls keep the same units and ranges, rather than percentages of the chosen preset.

### Halation

[Halation](../crates/core/src/photographic/stages/halation.rs) redistributes positive AP1 light after image MTF and before grain. Core size sets the core Gaussian sigma as a percentage of the accepted crop’s shorter side, independently of grain Size.

For each channel, `P = max(E, 0)` generates the halo and `H = E + alpha * (blur(P) - P)`, with `alpha = k / (1 + k)`. Strength is the red coefficient `k`; green uses 0.56 times it and blue is unchanged. At Strength 0.54, about 35% of red and 23% of green light is redistributed. Negative values can receive light but cannot generate it. Constant fields stay unchanged.

The blur puts 98% of that redistributed light in the core and 2% in a wider Gaussian. At the 35mm preset’s 0.109% Core size, the sigmas correspond to 26.16 and 150 µm on a 24 mm short side. They scale together. The weak tail lets bright areas cast a warm fringe farther into shadow without a highlight threshold. This is an appearance fit, not a measured stock response or a reconstruction of clipped highlights.

Both Gaussians filter the same input with separately normalized, separable four-sigma kernels. Only actual source edges extend constantly; crop, tile and viewport edges use real neighbours. Physical views use their declared pitch, retaining the [view approximation](#physical-view-processing-is-an-approximation); original-sample evaluation processes before reconstruction.

## Composing and evaluating the photograph

### One complete image recipe

A [source recipe](../crates/core/src/source_recipe.rs) binds the complete ordered source tree, its inspected captures and any scan correction. It exposes the original grid and camera transforms without loading pixels. [Source construction](../crates/core/src/photographic/graph/source.rs) checks the available pixels and correction against that recipe and returns a linear measurement `Value`. RAW development is independently reusable: changing the flat field leaves it intact. On the proxy path, construction starts with already averaged light.

The [image recipe](../crates/core/src/image_recipe.rs) pairs the source with its interpretation in `NeutralRecipe`, the input to donor search and grading. Digital needs an as-shot transform and a [resolved starting exposure](#digital-starting-brightness). Negative needs a film base to produce a positive. Inspection and calibration can use the source before either positive is ready. Changing scan light changes the interpretation, not the measurements.

The rest of the recipe holds repairs, noise reduction, Film baseline, grading, composition, emulation and colour treatments. Export captures accepted edits before waiting for pixels. The live editor can instead capture working edits and unfinished repair instructions.

### Input and grading have separate contracts

[`InputTransform`](../crates/core/src/photographic/stages/interpretation.rs) turns corrected camera light into the ungraded positive. For colour negatives, the unity camera basis characterizes the scanner independently of the viewing white. Digital applies the as-shot transform directly. For a fixed camera matrix, as-shot gains scale the **camera channels**; a [DNG profile transform](../crates/capture/src/camera_basis.rs) already includes its selected neutral. Applying those gains again would balance the picture twice.

[Grading](../crates/core/src/photographic/stages/grading.rs) applies Film baseline, Photo and Project controls to a supplied positive. That separation lets composition insert repairs on the original grid and reconstruct a view before grading. Changing Film baseline or a Photo layer leaves the input to repairs intact.

[Viewing](../crates/core/src/rendering/preview/view/rendering.rs), [precision tools](../crates/core/src/refinement.rs) and [export](../crates/core/src/gpu_export/job.rs) share [`composition::photograph`](../crates/core/src/photographic/graph/composition.rs). It builds the graded positive, including repairs and noise reduction where [sampling](#physical-view-processing-is-an-approximation) permits, then applies film effects. Finally, `apply_treatments` adds the enabled [LUT and Reproduction](colour-and-output.md#colour-treatments-precede-output-rendering), in that order, regardless of output target.

Tools call the composition function for the result they need:

- [Analyze](roll-analysis.md) samples an uncorrected source so its grids survive flat-field edits. The fit applies the selected correction at the original sites before computing densities.
- [Donor matching](../crates/core/src/repair/image_source.rs), healing and both WB measurements share the original, unrepaired positive. The measurement functions apply just the Film baseline or the requested grade directly to it, bypassing repairs and noise reduction. A baseline query needs no adjustment layers.
- [Find dust review patches](editor.md#repair-and-find-dust) use the graded positive so they can adjust local exposure before colour treatments without adding film effects.

Each [stage](../crates/core/src/photographic/stages.rs) owns its mathematics and upstream reads; [evaluation](../crates/evaluation/src/evaluation.rs) produces the region the consumer needs. For example, composition records repairs while evaluation schedules readbacks and whole-repair solves.

### Physical-view processing is an approximation

Original-sample processing defines the result for export. [Composition](../crates/core/src/photographic/graph/composition.rs) makes two independent quality choices: whether the [source measurements](../crates/core/src/photographic/graph/source.rs) are original or reduced, and whether to finish on their grid or a presentation grid (`Finish`). Follow the point where samples are averaged:

| Consumer | Camera light | Where reconstruction happens |
| --- | --- | --- |
| Export | Original | After the requested processing, including display rendering when selected |
| Working view (positive) | Original | After interpretation and repair, before grading |
| Graded navigation card | Reduced camera proxy | Before flat-field correction and interpretation; finish on the proxy grid |
| Provisional view (positive) | Reduced camera proxy | The same early reduction, then reconstruct the positive onto the view grid before grading |

On the normal canvas, [noise reduction](#negative-noise-reduction) runs **after** reconstruction from Fit through 1:1, saving work on smaller grids. Above 1:1 it runs **before** enlargement so repeated display pixels cannot distort the grain estimate. In either case grading, MTF, halation, footprint-integrated grain, colour treatments and display rendering run on the view grid. Filters read real neighbours beyond the viewport.

A [proxy](../crates/core/src/photographic/camera/measurement.rs) averages developed light over equal-area cells covering the frame, then [stores](../crates/capture/src/pixels.rs) the signed RGB means in binary16. Creating one from scratch can require developing the whole frame. Reuse saves that work: later edits can start from the small camera raster. Original-site repairs and noise reduction are omitted. Averaging transmitted light before inversion gives a different positive from averaging the inverted samples.

Even with original camera input, grading the average can differ from averaging the graded pixels. A mask at the footprint centre does not integrate its original-sample weights. At Fit, a blur narrower than a view pixel can be understated; zooming in resolves finer effects. Grain’s footprint approximation omits signal–grain correlation within a pixel. These are preview approximations. The appearance goal is the same photograph in the file, potentially with better-resolved detail. [Geometry](geometry.md#process-before-averaging) explains coverage and [diagnostics](diagnostics.md#stable-float32-view-grading) covers comparisons.

Source inspection reconstructs linear AP1 from corrected camera light without inversion, then applies [viewing white and exposure](colour-and-output.md#source-inspection-has-its-own-exposure-convention) before pinned ACES. [Flat](flat-field.md#choose-the-illuminated-support) uses this view without the roll’s correction.

### What gets computed and reused

Development works backwards from the requested frame region through lens displacement, highlight neighbourhoods, demosaicing and recorded corrections to the [stored measurements](../crates/core/src/photographic/camera/development/sensor.rs). Aligned regions let nearby requests reuse camera light, but even a single-pixel query can require developing a whole region. These regions currently cover up to 1536 × 1024 cells, or 512 × 512 for X-Trans because its eight directional candidates need more temporary storage.

Request equality tracks captured intent. Reuse depends on the calculation, the grid and which results are actually available. A fused intermediate may never have had its own image. Repair bookkeeping and disabled controls can differ between snapshots without changing the calculation.

[Values](../crates/evaluation/src/evaluation/value.rs) own immutable mathematical definitions, ordered operands and captured assets. Requests select coverage without replacing those definitions. An operation describes [unit-local Calculations](../crates/evaluation/src/evaluation/value/calculation.rs) with actual input windows; the compiler chooses their backend work units. Publication and reuse follow the Value's declared [Output](../crates/evaluation/src/evaluation/contract.rs), rather than the temporary instructions. [Gaussian blur](../crates/core/src/gaussian/operation.rs) declares its neighbourhood and lowers to two passes sharing one WGSL body; healing uses whole f64 CPU calculations followed by GPU replacement composition. Pointwise inputs arrive as pixels; neighborhood inputs have sampling functions. Tables carry masks and spatial indices; byte-copy concatenation joins replacement arguments. The compiler supplies bindings and output writes. Shared [Programs](../crates/evaluation/src/evaluation/execute.rs) retain parsed, validated and linked shader code alongside GPU pipelines; argument bindings remain per request. The compiler bounds expression expansion and declared per-pixel sampling work.

Stored arguments retain their complete upstream definitions and actual layouts. Image reuse follows captured operations, upstream values, and raster bounds and sampling rather than shader bytes or output allocations; anonymous inputs require their actual shared definition. One [materialization store](../crates/evaluation/src/evaluation/materializations.rs) discovers immutable host and GPU images, including source uploads, independently of byte-bounded optional retention. Compatible overlapping pieces can supply a region without holes, within backend binding limits. Each retained key type supplies one hash consistent with its exact equality. A cached fingerprint narrows lookup to candidates in recency order; exact calculation and layout still govern reuse and joining. Hashing can skip large payloads that equality still checks. Pending commands and submissions own the buffers they need. Finished images release their evaluation inputs. Live buffers remain reusable even with zero optional retention. Complete compatible RGBA32 buffer coverage can also be assembled by GPU copies when it exceeds sampling-binding limits. The evaluator publishes newly recorded images only after submission.

For preview and bounded export, the [region planner](../crates/evaluation/src/evaluation/plan.rs) chooses shader fusion from the graph, requested geometry and device limits. It can share a rectangle when one declared read contains all the others. Only then does it [bind stored images](../crates/evaluation/src/evaluation/plan/recording.rs) at raster boundaries. A hit can remove a whole producer but cannot split a fused expression or free capacity to fuse more operations. Changing those groups can change floating-point rounding, including in full-precision exports.

The first poll of a [GPU image batch](../crates/evaluation/src/evaluation/context/prepared.rs) can deliver cached buffers or submit work from resident inputs with ready programs. Otherwise it yields without starting workers or submitting a subset. Polling again lets workers compile programs and produce missing images. Dropping the future withdraws demand. Resident-only requests allow compilation but skip the whole batch if any member needs production.

The buffer of a [queue-ready image](architecture.md#native-and-gpu-ownership) holds the pixels of the requested `Value`. The evaluator submits an optional texture write together with any pending processing for that image. [Preview rendering](../crates/core/src/rendering/attachment.rs) maps coverage to opacity in the texture alone, preserving the buffer and its reuse identity.

Preview composition declares its filtered input worth reusing across grading or inspection edits. Evaluation materializes that read when needed; its identity is independent of the producer's tiling. Workers claim declared natural units inline rather than queueing child work onto their occupied blocking pool.

[View reconstruction](../crates/core/src/reconstruction.rs) describes content over contributing source spans; noncontributing repairs do not alter content identity. [Evaluation](../crates/evaluation/src/evaluation/context/source_residency.rs) considers missing images together. Broad demand can justify uploading a whole lossless **sensor** texture instead of acquiring rectangles. That saves repeated transfers, not the cost of developing the camera light. The editor sizes this upload allowance from [hardware capacity](../crates/editor/src/editor/cache_limits.rs), independently of cache settings. The batch holds the texture through execution even at zero retention. Preview production can retain it; streamed export can reuse it without retaining a new one.

Complete frames and regional results share a byte-bounded cache. To keep a stream of large intermediates from displacing small, expensive results, [eviction](../crates/evaluation/src/evaluation/materializations/recency.rs) ranks images by estimated production work per byte. The [estimate](../crates/evaluation/src/evaluation/cost.rs) uses CPU kernel time and GPU dispatch and transfer sizes. It takes the higher of the image’s own work per byte and the total work per byte across all images produced for it. This gives a cheap final pass some credit for expensive inputs without charging their full cost to every consumer.

Evictions advance the priority of new and reused images relative to idle ones. Using a cached positive refreshes that image, not its camera source. Planning probes refresh neither. Live consumers keep their images independently of optional retention. An evicted image still in use can regain cache ownership only if there’s space, so repeated submissions cannot displace other results to readmit it.

[Bounded area reconstruction](../crates/core/src/reconstruction/phases.rs) lowers to contribution, ordered weighted-combination and coverage-output expressions. Paired records preserve means, mass and flags without packing away numerical precision. The compiler assigns live records to reusable scratch slots. View units use a 256-cell side for fine regional reuse. Reductions can group up to 768×768 output cells when their projected source window stays small enough. Fractional coordinates follow absolute grid indices so changing the unit origin does not shift the weights. Declared outputs, state and phase reads are checked against device/storage limits before acquisition. Whole-window coalescing uses the device's buffer/binding limits; otherwise ordinary source contributions execute. Compiler expansion and description limits protect planning. Unsupported units reject without searching for a smaller spatial subdivision. Traversal dimensions affect execution, not mathematical identity.

The evaluator can record a single tile with resident inputs. To limit command-buffer accumulation in a Metal encoder, a recording admits up to 32 compute/render passes including any texture write. Workers run longer calculations in phases using the same kernels. Recorded steps can sample upstream functions instead of allocating an image for every thin read. Isolated linkage keeps shader programs independent of preceding step count.

Execution acquires enclosing source windows or aligned view slices with real-edge extension and packed-coordinate uncertainty, avoiding thousands of narrow reads for rotated footprints. [Area weights](../crates/core/src/reconstruction/footprint.wgsl) determine contribution. For a tilted footprint, integrating along its four edges gives the overlap without constructing a clipped polygon for each source cell. The worker executor can bind a produced GPU buffer directly to a read-only input with the same calculation, rectangle and layout. A declared read can span several producer units. The worker assembles the requested rectangle even when the producer units have different bounds. Composed sampling can reuse the assembled image through ordinary retention. Assembly uses fixed transfer traversal and commits ready-copy batches before calculating or waiting for another unit. Related roots can interleave phases and share containing source images through ordinary materializations.

A [run](../crates/evaluation/src/evaluation/working.rs) owns deduplicated physical resources through GPU completion independently of cross-request retention. GPU-only submissions can overlap within a bounded queue; readback and worker completion wait for required work. Cancellation preserves completion-owned cleanup. Cache limits control optional retention, not total GPU memory: live outputs, state, and inputs still depend on declared support.

### One f32 photographic implementation

GPU source conversion, illumination correction, inversion, camera matrices, repair composition and photographic grades use ordinary f32 arithmetic. Preview, export, photographic measurements, candidate responses and repair inputs share those operators. Signed and above-one working values remain available to downstream stages; area reconstruction separately accumulates original-cell contributions.

Additional precision carries compilation and execution costs on every photograph. It needs evidence of a meaningful difference in real photographic output, rather than disagreement with f64 in a constructed cancellation case. CPU statistics, fitting and repair reconstruction retain f64 arithmetic, consuming shared f32 forward pixels. GPU fitters account for their forward model's residual resolution while retaining conditioning checks. [Photographic diagnostics](diagnostics.md#photographic-arithmetic) produce paired rendered files for that assessment.

Continuous signed contrast and the film-base continuation retain explicit zero-input limits. Interpretation, grading and multiplicative grain bound extreme arithmetic locally, leaving factor-four f32 headroom for subsequent sums and interpolation. Exponentials saturate before overflow; overflowing matrix products retry on normalized operands. Ordinary signed/HDR values retain their range for grading and [output rendering](colour-and-output.md#render-for-a-declared-target), rather than being clipped to display white. Repair magnitude does not veto grading or omit a requested patch. Film base must remain positive and normal after f32 packing so camera-light ratios stay defined.

## Working on this area

- [Camera development](../crates/core/src/photographic/camera/development.rs): RAW to linear light and regional support.
- [Processing](../crates/core/src/processing.rs): calibration, input interpretation and Film baseline settings.
- [Colour](../crates/core/src/color.rs): working-space matrices, balance coordinates and Bradford WB.
- [Photographic grading](../crates/core/src/photographic/stages/grading.rs): Film baseline, tone and colour, and stable signed evaluation.
- [Sampling](../crates/core/src/sampling.rs): manual reference and neutral fitting.
- [Photographic composition](../crates/core/src/photographic/graph/composition.rs): stage order, reusable prefixes and quality variants.
- [Adjustment layers](../crates/core/src/adjustment_layers.rs) and [grades](../crates/core/src/grade.rs): coverage, shared control settings and complete ordered snapshots.

GPU photographic components define the rendered pixels; CPU calculations prepare parameters and perform statistics, fitting and healing. Test expectations need their own justification: a second renderer establishes agreement, not photographic correctness. Start with the [test guidance](development.md#meaningful-tests) and relevant [development checks](development.md#feature-specific-checks).