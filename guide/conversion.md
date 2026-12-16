# Conversion controls

Choose **Film negative** for RAW scans that need inversion and **Digital** for
photographs taken with a digital camera.

Switching to Digital asks before discarding authored Film settings. Individual photo
edits stay in place. Use **Undo** to restore the previous mode and Film settings.

## Flat-field correction

Use this to correct uneven light across the scan, such as darker corners. Photograph
the light source **without film**, using the same camera, lens, focus, aperture and
light as for the scans. Choose **Choose reference…**, select that RAW, then draw an
area inside the illuminated part of the frame that includes the centre and excludes
the holder. Click **Apply**.

Set up correction before calibration. Changing it preserves the film base and gamma
balance; rerun Analyze or pick the film base and gamma balance again for the new setup.
**Enabled** toggles the saved correction; the section reset removes it so you can
choose a different reference. The project saves the correction itself.

## Calibration

**Analyze roll…** [sets a starting grade](analyze.md) automatically.
**Dmin (film base)** anchors black in the positive. Analyze measures it from
clear film or estimates it from picture shadows. To set it yourself, use
**Pick Dmin (film base)** on clear film between or around frames. Click a patch to
measure it, or drag a rectangle and click **Apply**. The swatch and RGB readout show
the measurement. The first usable measurement switches the viewer from the source
negative to the positive. Use **View source** to inspect the negative again.

- **Gamma** changes the overall contrast of the conversion from negative to positive.
- **Gamma Balance** changes the contrast of the colour channels relative to one another.
  Use it when the cast varies with tone, for example cool shadows and warm highlights.
- **Gamma Balance eyedropper:** after measuring film base, pick a dense neutral patch to set the balance.
  Film white balance and exposure stay as set. To neutralize a patch, use the separate
  white balance eyedropper in Conversion.
- **Hold midtone colour** (pin, on by default) adjusts Film white balance when you
  adjust Gamma or Balance manually, to hold the current photo's midtone colour. Other tones or frames
  may still shift. Unpin to stop compensation without clearing the white balance
  already set.

**Reset Calibration** clears Dmin and restores Gamma and Gamma Balance. The viewer
returns to the source negative. Toe, Shoulder, Film white balance and exposure stay
as set. **Undo** restores the calibration.

## Scan geometry

Expand **Scan geometry** to turn or flip all film scans together. **Reset scan orientation**
clears the shared transform. Use the toolbar at the right of the viewer bar to turn
or flip one photograph.

**Auto-crop roll** proposes crops and angles for all frames. See
[Auto-crop](grading.md#auto-crop) for the review controls.

## Toe & shoulder

**Toe** and **Shoulder** describe where the negative's response compresses tones.
Inversion uses them to compensate for that compression when estimating scene light,
rather than adding a film curve to the positive. **Toe** compensates at low exposures
(shadows in the positive); **Shoulder** compensates at high exposures (highlights).
Set Toe to 1 and Shoulder to 0 for no toe or shoulder compensation; Gamma still
sets contrast.

## Noise Reduction

- **Grain Size** starts at 1 original-image pixel. Raise it when broader mottling remains.
- **Luminance** reduces brightness noise, including visible grain.
- **Chroma** reduces colour noise without smoothing luminance grain. Try it first
  if you want to keep the grain.

Both amounts start at zero and work independently. Judge changes in the settled
preview, not while navigating. Noise reduction applies across the roll and in
export; Analyze leaves it alone.

## White balance and exposure

Conversion's **White balance** and **Exposure** establish the starting point for
all film scans before any [Photo adjustments](grading.md). Exposure's slider covers
±3 EV; you can type values up to ±16 EV. Use Photo to adjust an individual scan or
digital photograph.
