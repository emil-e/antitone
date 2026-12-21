# Correcting scan illumination

A photograph of a negative contains both the film image and the scanning setup's illumination. Uneven backlighting, lens shading or colour variation across the field can therefore look like part of the photograph.

A **flat-field reference** is a film-free photograph of the light source made with the same scanning setup. Antitone estimates a smooth camera-RGB gain map from it, so later scans receive the corresponding correction before negative inversion.

```text
bare-light reference → accepted gain map
                              ↓
negative scan → camera-RGB correction → inversion → positive grade
```

This is scan correction, not film-base calibration, dust removal or a colour grade painted over the positive.

## Choose the illuminated support

Use **Choose reference…** in Roll's **Flat-field correction** section to select a reference and adjust the illuminated area, then Apply or Cancel. Once accepted, the section shows the reference filename and **Bypass in preview**. Reset removes the map from the project.

Setup measures the RAW in source coordinates with unity white balance and automatic embedded lens development. It can reuse compatible developed pixels from a filmstrip photo without reading or initializing that photo’s settings. Viewing white balance and exposure affect only the preview. Adjust the suggested rectangle to exclude the holder and other unsuitable content while keeping the image centre inside it.

The estimator fits a smooth illumination surface per camera channel and corrects the field to match the centre. Each channel has unity gain at the centre, preserving its brightness and colour. Capture the reference without clipping: saturation erases the illumination differences needed for correction. For useful correction, match the reference's lighting, aperture, focus and positioning to the photographs being corrected. Developed values above one after embedded shading are valid headroom, not evidence of capture clipping.

The workspace supplies the chosen path. [Flat-field](../crates/editor/src/editor/flat.rs) installs a reference tool with its own acquisition, viewport and area selection. The tool reads viewing white balance and exposure through a Viewer handle, but uses the reference’s own camera metadata and [works on an empty roll](../crates/editor/src/editor/flat/standalone.rs). Browsing leaves the reference in place; Cancel or replacement discards it.

Apply captures the prepared uncorrected source and rectangle, then closes the tool immediately. The document’s Flat-field component holds a [project edit](../crates/editor/src/editor/editing/session.rs) while it estimates the map and prepares its GPU copy. Only then does it commit the correction and record history. Reset uses the same edit path. Failure preserves the previous correction and working photo, with [acknowledged feedback](editor.md#dialogs-return-answers-to-their-workflows).

Map preparation depends on the map and GPU limits. Photographic consumers check their captured source identity, geometry and numerical execution when using it. The reference filename is descriptive provenance.

## Apply gains before inversion

The rectangle limits measurement, not correction. Antitone applies the map across the whole scan at original developed-source pixel centres. Inside the rectangle it interpolates the measured gains. Beyond each edge the gain follows the local slope, gradually levelling off to avoid a visible step or an unbounded correction. At corners both slopes contribute. The extension is limited to one stop per channel relative to the nearest edge or corner. Include as much clean illumination as possible to minimise reliance on extrapolation.

Correction belongs in camera RGB because it compensates the light measured by the scan; inversion is nonlinear, so a gain applied afterward to the positive would mean something different. Crop, turn and straightening do not relocate the illumination pattern in source coordinates, and the retained camera source is unchanged by illumination gains.

Sony embedded shading/geometric development and DNG SDK opcodes run before measured correction. The map therefore estimates residual setup illumination in developed-source coordinates. Reopening reuses the accepted numeric map with the current decoder. Capture the reference with matching optics and illumination, and remeasure when the physical setup changes.

## Correction and measurements

Changing correction changes the camera light measured by the pickers, but preserves Dmin and gamma balance. Re-pick the film base or rerun Analyze if the correction changes the calibration evidence.

## Save the accepted result

Film input saves the numeric map and reference filename in `input.flat_field`. Reopening derives the extension from the saved gains without rereading the reference.

Correction owns shared GPU preparation of the accepted numeric map. Processing requests retain the correction current when captured and await its working copy when needed; later edits or document replacement leave their inputs unchanged. Open and Undo/Redo restore accepted values independently of preparation. Preparation failures are reported here and can fall back to source inspection; Save retains the accepted map.

**Bypass in preview** compares the working photograph or source inspection without the map. It does not change the saved project or enter undo history. Tools suspend the comparison: measurements and Analyze use the accepted map, as do thumbnails and exports. The comparison is off after reopening.

Importing or removing the reference as a photo is independent of correction. Switching to Digital discards the Film settings, including correction, after confirmation. Applying, bypassing in preview or resetting correction preserves composition and inspection mode. [Projects](projects.md#source-interpretation-and-identity) owns stage switching and source identity.

## Working on this area

[Reference measurement](../crates/core/src/flat_field/reference.rs) reads uncorrected developed pixels for support and gain estimation. The [flat-field model](../crates/core/src/flat_field.rs) fits and interpolates the gain map; the [correction stage](../crates/core/src/photographic/stages/flat_field.rs) owns the prepared gain map and its application to camera light. Correction and grading share [source-coordinate mapping](../crates/core/src/photographic/camera/coordinates.rs). [Editor correction](../crates/editor/src/editor/flat.rs) connects reference interaction to document acceptance; [Film input settings](../crates/core/src/processing.rs) own the saved correction, and the flat-field model validates its map on load.

Start with [project tests](../crates/core/tests/flat_field_project.rs), [export tests](../crates/core/tests/flat_field_export.rs) and [editor tests](../crates/editor/src/editor/flat/tests.rs). [Diagnostics](diagnostics.md#flat-field-correction) provides sample-dependent exercises.