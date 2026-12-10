# Analyze

**Analyze roll…** in **Conversion → Calibration** estimates a starting grade for one roll. It measures
[film base](conversion.md#calibration) and fits shared gamma balance and white
balance. Exposure starts at **0 EV** on the nominal film exposure scale. The same
settings apply across the roll, so differences between frames remain.

## Review the sampling areas

The review shows the uncropped scan with one editable **Picture** outline. Keep the
holder, clear border and gaps outside it. This area supplies the dense samples for
gamma balance and the picture samples for white balance. Analyze detects clear film
on the rebate for the film-base measurement.

Browse the filmstrip to check each frame and look for missing-area warnings. Drag
an edge or corner to resize the outline, drag inside it to move it, or drag to draw
an outline where one is missing. If there are enough usable samples across the roll,
Analyze can still fit a grade and apply it to every frame. Click **Analyze roll** to
confirm; **Cancel** leaves the grade unchanged.

> **Confirming replaces the calibration and Photo grading.** Analyze replaces the
> adjustment layers on analyzed photographs with one global layer each. Orientation,
> crop and noise reduction are kept. **Undo** restores the previous grade and masks.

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

Analyze works best with exposed frames from one stock and a consistent scanning setup.
See [how Analyze estimates a grade](../docs/roll-analysis.md) for the calculation.
