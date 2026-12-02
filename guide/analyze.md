# Analyze

**Analyze** on the Roll tool shelf estimates a starting grade for one roll. It measures
[Dmin and Dmax](roll.md#calibration-dmin-and-dmax) and sets shared channel balance,
white balance and exposure. Analyze currently uses a common exposure and white balance
rather than correcting each photograph separately, so differences between frames remain.

## Review the sampling areas

The review shows the uncropped scan with one editable **Picture** outline. Keep the
holder, clear border and gaps outside it. This area supplies samples for dense tones,
white balance and exposure. Analyze detects the usable film area for the film-base
measurement automatically.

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
