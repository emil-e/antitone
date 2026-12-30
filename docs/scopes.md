# What the image scopes measure

Scopes measure the **requested photograph**, including source inspection and temporary tool views. Choose **Vectorscope**, **Balance** or **Waveform** in the header. The vectorscope can measure **Display** (the default) or **Scene** colour.

## Read the preview target

The waveform and Display vectorscope measure the canvas’s output target before OS monitor conversion. The waveform plots R/G/B or their weighted sum against horizontal position. For sRGB and Display P3, it plots transfer-encoded values and luma as a percentage of nominal encoded white. For Rec.2020 HDR, it plots linear channels and luminance in nits, up to the rendering target's peak.

The Display vectorscope derives two chroma coordinates from the same channels and target weights, with blue to the right and yellow to the left. Coloured boxes mark full-scale RGB/CMY colours. The dashed SDR ray is a conventional skin-tone hue guide; complexion, lighting and grading can move skin away from it.

## Read the graded scene

The Scene vectorscope and Balance measure linear AP1 after the [Photo and Project grades](processing.md#photographic-tone-and-saturation), before film effects, LUTs, Reproduction and display rendering. Both include the working view’s reconstruction and any repairs and noise reduction applied there. During source inspection they measure the inspected AP1 image with its viewing white and exposure, without developing a positive.

The [scene basis](../crates/core/src/scopes.rs) divides each Bradford cone response by its response to AP1 white (D60), then projects the natural logs onto the white balance control’s Warmth and Tint axes. Nonfinite or nonpositive cone responses exclude the sample. Signed AP1 channels alone do not.

The Scene vectorscope orients those coordinates like the [wheel](../crates/editor/src/editor/ui/balance.rs). Bradford white balance translates points along **+W** and **+T**. A common positive gain leaves the point fixed: the log offset cancels.

**Balance** plots the two coordinates separately against exposure. Read shadows on the left and highlights on the right. Exposure is the base-2 log of the geometric mean of the three normalized cone responses divided by 0.18. Neutral 18% grey sits at 0 EV. A stop of gain moves both distributions one stop right. Adding Warmth moves the upper distribution up; adding Tint moves the lower one up. These relationships describe the measured pixels. Further nonlinear grading after exposure or white balance can also change the shape.

Both rows span ±4 EV. The vertical ranges are ±1.0 Warmth and ±0.3 Tint, with zero at the centre of each row. A point outside one vertical range can still appear in the other row. Brightness reflects the share of all usable samples, including those outside the plot, rather than normalizing each exposure separately.

## Read trace colour

Brightness shows sample density. Colour helps identify what contributes to a cluster: blue sky, for example, can appear in both Balance rows. The trace emphasizes hue rather than matching the photograph’s brightness or saturation. Select **Monochrome** in the instrument’s settings to read density alone. The RGB waveform always uses channel colours.

- Each vectorscope recovers a representative colour from the bin’s chroma. Display chooses a brightness that fits the target gamut where possible. Scene uses 0 EV.
- Balance knows exposure and one opponent coordinate. Each bin averages the other coordinate over its samples, even if they fall outside the other row.
- The luma waveform averages the contributing pixels in linear target RGB.

Scene and Balance render those bin colours through the fixed [sRGB ACES transform](colour-and-output.md#render-for-a-declared-target). Changing the canvas target or adding a creative LUT therefore leaves both the measurement and its colours alone. If the transform is unavailable, the scene plots use monochrome.

## Measure the visible image

Pan and zoom isolate the visible region — a face, for example — while Fit covers the displayed composition. Waveform x follows left-to-right position within that visible region, never the letterbox or canvas. Crop, orientation and straightening use the same affine composition mapping as the viewer.

Scopes follow the image beneath tool artwork. Auto-crop shows the full oriented scan; manual Crop can show source content beyond its draft frame. Measurement pickers leave the image unchanged. [Flat](flat-field.md#choose-the-illuminated-support) shows the bare-light reference in its own viewport. These viewing choices leave Analyze’s sampling populations unchanged.

Reduction samples at most 1024 points along the longest visible edge, so it can miss a tiny highlight or colour patch. The plots omit uncovered and unusable samples rather than treating them as black. This cap limits sampling, not the size of the photographic raster.

## Magnification changes the plot, not the grade

The vectorscope's zoom buttons and vertical wheel input step from 1× to 8×. Zoom narrows the chroma range around neutral. Samples beyond the enlarged plot's range are omitted from the trace but still contribute to its density normalization.

## Keep feedback coherent

Viewer and Scopes converge independently. Both can work from a camera proxy until the native source arrives. A plot can already measure native detail while the canvas still shows a proxy, a navigation composite or no pixels. During grading and navigation, a panel can keep a previous trace for the same source, composition, viewing mode, measurement and plot scale. Only display measurements depend on the target. Hiding the panel or withdrawing the image request clears it.

The Scopes disclosure collapses the plot and suspends its work. Visibility and plot size are application preferences; instrument, mode, monochrome and zoom are transient. Display and Scene share the vectorscope’s monochrome setting.

## Working on this area

Every [canvas request](../crates/editor/src/editor/canvas/request.rs) pairs the visible mapping and photographic intent with a native capture or, until it arrives, a camera proxy. Each [panel](../crates/editor/src/editor/scopes/reduction.rs) adds a [trace calculation](../crates/core/src/gpu_scopes.rs) to the graded or target-linear value rather than sampling the painted texture. The output grid is the plot: even a request for one corner needs the whole sample population.

The panel replaces pending demand and waits for its previous GPU submission before starting another. A queue-ready trace triggers repaint. The [paint callback](../crates/editor/src/editor/scopes/paint.rs) reads the trace buffer directly. RGB and luma share one reduction, as do the two Balance rows. Monochrome selects the density already in the buffer. When drawing a short row, each pixel shows the strongest bin it covers so a thin distribution can’t fall between pixels.

Check [measurement and geometry](../crates/editor/tests/scopes.rs), [independent convergence](../crates/editor/src/editor/kittest_tests/scope_binding.rs) and [composed controls](diagnostics.md#responsive-image-scopes).
