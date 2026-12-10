# Roll controls

**Roll** holds the settings shared by every photograph in the project.

## Tool shelf and input mode

- **Turn left / right** and **Flip horizontal / vertical** orient all scans together.
  **Reset scan orientation** returns to the files' orientation. Use the Photo tool
  shelf to turn or flip just one photograph.
- **Auto-crop roll** proposes crop and straightening for the whole roll. See
  [Auto-crop](grading.md#auto-crop) for the review controls.
- **Analyze** opens the [sampling review](analyze.md) and estimates a starting grade.

Choose **Film negative** for camera scans that need inversion and **Digital** for
digital camera photographs. Analyze, flat-field correction, calibration, negative
response and noise reduction are Film negative controls. Switching to Digital discards
the film-specific settings after confirmation if any were set; the shared grade and
Photo edits remain. Use **Undo** to restore the prior mode and settings.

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

## Calibration: film base

**Dmin (film base)** anchors black in the positive. **Analyze** measures it, or use
**Pick Dmin (film base)** on clear film between or around frames. Click a patch to
measure it, or drag a rectangle and click **Apply**. The swatch and RGB readout show
the measurement. The first usable measurement switches the viewer from the source
negative to the positive. Use **View source** to inspect the negative again.

## Gamma & balance

- **Gamma** changes the overall contrast of the conversion from negative to positive.
- **Balance** (the gamma balance wheel) changes the contrast of the colour channels
  relative to one another. Use it when the cast varies with tone, for example cool
  shadows and warm highlights.
- **Eyedropper:** after measuring film base, pick a dense neutral patch to set **Gamma Balance**.
  Roll white balance and exposure stay as set. To neutralize a patch, use the separate
  Roll white balance eyedropper.
- **Hold midtone colour** (pin, on by default) adjusts Roll white balance when you
  adjust Gamma or Balance manually, to hold the current photo's midtone colour. Other tones or frames
  may still shift. Unpin to stop compensation without clearing the white balance
  already set.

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

The Roll **Warmth**, **Tint**, **White balance wheel** and neutral-patch **eyedropper**
work like their [Photo counterparts](grading.md#white-balance), but apply to every
photograph. Use Roll **Exposure** when the whole roll needs the same shift in stops.
The slider covers ±3 EV; you can type values up to ±16 EV. Use **Photo** exposure
for individual exceptions.
