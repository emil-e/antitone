# Analyze

**Analyze roll…** in **Conversion → Calibration** sets a starting grade for the roll.
It estimates film base and exposure. For colour negatives it also fits gamma balance
and white balance using each photo’s [scan light](conversion.md#scan-light).
The resulting calibration applies across the roll, so differences between frames remain.

If possible, include clear, unexposed film around the picture. When too little
clear film is visible, Analyze estimates the film base from picture shadows.
Check the darkest parts of the positives: if the original scene had no deep
shadows, the estimate can leave too little shadow detail.

> **Analyze replaces the calibration and Photo grading.** If you have edited a
> photo, Antitone asks before replacing the layers and masks on every photo with
> one global layer each. Orientation, crop and noise reduction are kept.
> **Undo** restores the previous grade and masks.

## Choose a picture area

If Analyze can't locate the picture, it asks you to draw inside it. You can also
click **Set picture area for roll** beside **Analyze roll…** to retry a poor result.

Draw one rectangle on the uncropped scan, keeping the holder, clear border and
gaps outside it. Include as much of the picture as you can. The same relative
area applies to every scan, even if you've turned or cropped a photo. Browse the
filmstrip to check the fit. Drag inside the outline to move it or drag an edge
or corner to resize it for the whole roll.

Click **Analyze roll** to use this area once. It doesn't crop your photographs.
**Cancel** leaves the grade unchanged.

![Analyze review showing the editable Picture outline on an uncropped negative](../assets/docs/analyze-review.png)

## Refine the result

- **The roll is too bright or dark:** adjust **Exposure** in Conversion for a shared correction,
  or in Photo if only one frame needs it.
- **The whole roll has a colour cast:** check whether a holder, blank frame or exposed
  leader is influencing the measurements. If the film base is dirty or the border too
  narrow, [pick Dmin manually](conversion.md#calibration) from a clean part of
  the film base. Use Conversion white balance for a shared correction.
- **One frame has a cast:** use Photo white balance. If the colour belongs to the scene
  (stage lighting, for example), you don't need to neutralize it.

Use film from one camera, format and stock per roll. Keep the **scanning** exposure,
channel gains and resolution (or copy magnification) the same. Scan one frame
per file. The scan sizes and amounts of visible border can vary.

See [how Analyze estimates a grade](../docs/roll-analysis.md) for the calculation.
