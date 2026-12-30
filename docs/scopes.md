# What the image scopes measure

The waveform and vectorscope measure the **requested photograph** in the canvas’s output target, before OS monitor conversion. That includes source inspection and temporary tool views.

## Read the preview target

The waveform plots R/G/B or their weighted sum against horizontal position. For sRGB and Display P3, it plots transfer-encoded values and luma as a percentage of nominal encoded white. For Rec.2020 HDR, it plots linear channels and luminance in nits, up to the rendering target's peak.

The vectorscope derives two chroma coordinates from the same channels and target weights; blue is shown to the right and yellow to the left. Primary and secondary directions come from the target equations.

## Measure the visible image

Pan and zoom isolate the visible region — a face, for example — while Fit covers the displayed composition. Waveform x follows left-to-right position within that visible region, never the letterbox or canvas. Crop, orientation and straightening use the same affine composition mapping as the viewer.

Scopes follow the image beneath tool artwork. Auto-crop shows the full oriented scan; manual Crop can show source content beyond its draft frame. Measurement pickers leave the image unchanged. [Flat](flat-field.md#choose-the-illuminated-support) shows the bare-light reference in its own viewport. These viewing choices leave Analyze’s sampling populations unchanged.

Reduction samples at most 1024 points along the longest visible edge, so it can miss a tiny highlight or colour patch. The plots omit uncovered and unusable samples rather than treating them as black. This cap limits sampling, not the size of the photographic raster.

## Magnification changes the plot, not the grade

The vectorscope's zoom buttons and vertical wheel input step from 1× to 8×. Zoom narrows the chroma range around neutral. Samples beyond the enlarged plot's range are omitted from the trace but still contribute to its density normalization.

Small coloured boxes mark full-scale RGB/CMY colours; magnification can move them outside the plot. The dashed ray on SDR plots is a conventional skin-tone hue heuristic. Complexion, light and grading can legitimately move skin away from it.

## Keep feedback coherent

Viewer and Scopes converge independently. Both can work from a camera proxy until the native source arrives. A plot can already measure native detail while the canvas still shows a proxy, a navigation composite or no pixels. During grading and navigation, a panel can keep a previous trace for the same source, composition, viewing mode, target and plot scale. Hiding the panel or withdrawing the image request clears it.

The Scopes disclosure collapses the plot and suspends its work. The header switches between the vectorscope and waveform; the waveform's settings choose RGB or luma. Visibility and plot size are application preferences; plot selection, waveform mode and zoom are transient.

## Working on this area

Every [canvas request](../crates/editor/src/editor/canvas/request.rs) pairs the visible mapping and photographic intent with a native capture or, until it arrives, a camera proxy. Each [panel](../crates/editor/src/editor/scopes/reduction.rs) adds a [trace calculation](../crates/core/src/gpu_scopes.rs) to the requested target-linear image rather than sampling the painted texture. The output grid is the plot: even a request for one corner needs the whole sample population.

The panel replaces pending demand and waits for its previous GPU submission before starting another. A queue-ready trace triggers repaint. The [paint callback](../crates/editor/src/paint/trace.rs) reads the trace buffer directly; RGB and luma select channels of one waveform result.

Check [measurement and geometry](../crates/editor/tests/scopes.rs), [independent convergence](../crates/editor/src/editor/kittest_tests/scope_binding.rs) and [composed controls](diagnostics.md#responsive-image-scopes).
