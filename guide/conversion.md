# Conversion controls

Choose **Film negative** for RAW scans that need inversion and **Digital** for
photographs taken with a digital camera. For film, choose **Colour** or **B&W**
before calibration. B&W combines the scan channels into a neutral positive, so
Capture Setup, Gamma Balance, Chroma noise reduction and Film white balance are hidden.
You can still tint the result in Photo or Project.

Switching between Colour and B&W resets Gamma, Gamma Balance, Toe and Shoulder.
It keeps the measured film base and exposure. Returning to Colour also restores
the stored capture setup and Film white balance.

Switching to Digital asks before discarding authored Film settings. Individual photo
edits stay in place. Use **Undo** to restore the previous mode and Film settings.

## Capture Setup

For colour negatives, choose the **Device** and **Light** you used to scan the roll.
Antitone doesn’t choose them from the file.

- **Camera → White**: set **Temperature** to the colour temperature of the backlight
  in kelvin, not the light in the original scene. It starts at 6500 K.
- **Camera → RGB**: the camera made one exposure with red, green and blue LEDs on together.
- **Scanner → White**: a flatbed or dedicated film scanner used white light.
- **Scanner → RGB**: the scanner illuminated the film separately with red, green and blue light.

For a photo built from **three RAW files**, one exposure under each colour,
Antitone uses the three measurements automatically. On a mixed roll, Capture Setup
affects only single-file photos, even when you’re viewing a three-file photo.

Changing or resetting Capture Setup keeps your measured film base and grade.
Rerun [Analyze](analyze.md) before grading if you want a fresh starting point.

## Flat-field correction

Use this to correct uneven light across the scan, such as darker corners. Photograph
the light source **without film**, using the same camera, lens, focus, aperture and
light as for the scans. Choose **Choose reference…**, select that RAW, then draw an
area inside the illuminated part of the frame that includes the centre and excludes
the holder. Click **Apply**.

Set up correction before calibration. Changing it preserves the film base and gamma
balance; rerun Analyze or repeat your manual measurements for the new setup.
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
- **Hold midtone colour** (pin, on by default) adjusts Film white balance as you
  change Gamma or Gamma Balance manually. It keeps the colour of a fixed middle
  grey steady across the roll. Shadows and highlights can still shift. Unpin to
  stop compensation without clearing the white balance already set.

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

To reduce colour noise while keeping the grain, raise **Chroma** and leave
**Luminance** at zero. Raise Luminance to fade brightness grain too.

Judge the settled preview at 1:1. Start with **Scale** at 1×. Raise it if
coarse grain remains, or lower it if fine detail looks soft.

Both amounts start at zero. Noise reduction applies across the roll and in
export; Analyze leaves it alone.

## White balance and exposure

Conversion's **Exposure** and, for colour, **White balance** establish the starting
point for all scans before any [Photo adjustments](grading.md). Exposure's slider covers
±3 EV; you can type values up to ±16 EV. Use Photo to adjust an individual scan or
digital photograph.
