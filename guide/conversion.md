# Conversion controls

Choose **Film negative** for scans that need inversion. Select **Colour** or
**B&W** before calibration: switching between them resets Gamma, Gamma Balance,
Toe and Shoulder. B&W combines the scan channels into a neutral positive.
You can tint it later in Photo or Project.

Choose **Digital** for digital photographs. Antitone starts with the camera’s
as-shot white balance and uses the embedded preview as a brightness reference
when available.

## Capture Setup

For colour negatives, set **Device** and **Light** to match your scanning setup.
Antitone doesn’t select them from the RAW file.

- **Camera → White**: set **Temperature** to the colour temperature of the backlight
  in kelvin, not the light in the original scene.
- **Camera → RGB**: the camera made one exposure with red, green and blue LEDs on together.
- **Scanner → White**: a flatbed or dedicated film scanner used white light.
- **Scanner → RGB**: the scanner illuminated the film separately with red, green and blue light.

For scans made from **three RAW files**, one exposure under each colour,
Antitone uses all three measurements automatically. Capture Setup only
affects single-file scans.

Changing Capture Setup reinterprets the scan without recalibrating the roll.
If you change it after calibration, rerun [Analyze](analyze.md) or repeat your measurements.

## Flat-field correction

Uneven lighting or lens vignetting can leave bright corners in the positive.
To correct this, photograph the backlight **without film**. Keep the camera,
lens, focus, aperture and lighting the same as for the scans. The bare light
is brighter, so use a faster shutter speed if needed to avoid clipping any
colour channel.

Click **Choose reference…**, select that RAW and draw a rectangle inside the
lit area. Include the centre but exclude the holder. Click **Apply**, then
calibrate the roll. If you change the correction later, rerun Analyze or
repeat your manual measurements.

Use **Bypass in preview** to compare the result. Picks and exports still use
the saved correction. To remove it or choose another reference, reset the section.

## Calibration

Start with [**Analyze roll…**](analyze.md) or measure the film base yourself.
**Dmin (film base)** anchors black in the positive. With **Pick Dmin (film base)**,
click a clean patch of clear film between or around frames, or drag a rectangle
and click **Apply**. Once you see the positive, use [View source](viewer.md#source-inspection)
to check the negative again.

- **Gamma** changes the overall contrast of the conversion.
- **Gamma Balance** changes the contrast of the colour channels relative to
  one another. Try it if neutral shadows look cool and neutral highlights
  look warm across the roll.
- Use the **Gamma Balance eyedropper** on a dense neutral patch of the negative
  after measuring the film base. To neutralize a colour in the positive instead,
  use the **White balance eyedropper**.
- **Hold midtone colour** (the pin) adjusts Film white balance as you change
  Gamma or Gamma Balance. Leave it on to keep middle grey steady while
  correcting the shadows and highlights.

**Reset Calibration** clears Dmin and resets Gamma and Gamma Balance.
It leaves Toe, Shoulder, white balance and exposure alone.

## Scan geometry

- **All scans sideways or mirrored?** Turn or flip the whole roll here.
  **Reset scan orientation** removes the shared turns and flips.
- **A mix of portrait and landscape frames?** After calibration, use
  **Auto-orient roll**. It turns individual photographs without changing the
  shared scan orientation. Check the results in **Lightbox** and correct any
  missed turns with the [photo toolbar](grading.md#crop-and-straighten).
- **Film borders still visible?** Use **Auto-crop roll** to
  [review the proposed crops and angles](grading.md#auto-crop).

## Toe & shoulder

Film compresses tones near the ends of its exposure range. During inversion,
**Toe** compensates for that compression in the shadows of the positive and
**Shoulder** in the highlights. For no compensation, set Toe to 1 and Shoulder
to 0.

To shape the tones of the positive without changing the inversion, use
[Photo or Project → Tone](grading.md#tone) instead.

## Noise Reduction

Check the image at 100%. On colour negatives, raise **Chroma** to reduce
colour noise without smoothing the grain. Raise **Luminance** to soften
the grain on colour or black-and-white film. Both adjustments apply across the roll.

Start with **Scale** at 1×. Raise it if coarse grain remains, or lower it if
fine detail looks soft.

## White balance and exposure

In **Conversion**, these controls apply to the whole roll. **Exposure** is
available for both colour and B&W negatives, **White balance** for colour
negatives only. For digital photographs or individual film frames, use
[Photo](grading.md) instead.
