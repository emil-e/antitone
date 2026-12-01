# Analyze

**Analyze** on the Roll tool shelf estimates a starting grade for one roll. It measures
[Dmin and Dmax](roll.md#calibration-dmin-and-dmax) and sets shared channel balance,
white balance and exposure. Analyze currently uses a common exposure and white balance
rather than correcting each photograph separately, so differences between frames remain.

## Review the sampling areas

The review shows the uncropped scan with two outlines:

- **Opening** marks the film inside the holder. Keep the holder out and include clear
  film around the picture where available; this helps measure the film base.
- **Picture** marks the image on the film. Keep the clear border and gaps outside this
  area; it supplies the samples used for dense tones, white balance and exposure.

Check the filmstrip for warnings, and browse the frames to check the outlines. Drag
edges or corners to resize an area, or drag inside to move it. If the outlines overlap,
click the label of the area you want to edit. Click **Analyze roll** to confirm the
whole set; **Cancel** leaves the grade unchanged.

> **Confirming replaces the calibration and Photo grading.** Analyze replaces the
> adjustment layers on analyzed photographs with one global layer each. Orientation,
> crop and noise reduction are kept. **Undo** restores the previous grade and masks.

![Analyze review showing the Opening and Picture outlines on a source negative](../assets/docs/analyze-review.png)

## Refine the result

- **The roll is too bright or dark:** adjust **Exposure** in Roll for a shared correction,
  or in Photo if only one frame needs it.
- **The whole roll has a colour cast:** check whether a holder, blank frame or exposed
  leader is influencing the measurements. If the film base is dirty or the border too
  narrow, [pick Dmin manually](roll.md#calibration-dmin-and-dmax) from a clean part of
  the film base. Use Roll white balance for a shared correction.
- **One frame has a cast:** use Photo white balance. If the colour belongs to the scene
  (stage lighting, for example), you don't need to neutralize it.

Analyze works best with exposed frames from one stock and a consistent scanning setup.
See [how Analyze estimates a grade](../docs/roll-analysis.md) for the calculation.
