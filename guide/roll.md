# The Roll panel

Everything on the **Roll** tab is shared by the whole roll. Changes here affect every
photograph in the project — which is what makes a roll's photographs match each other.

The panel is best worked through top to bottom.

## Scan orientation

The tool shelf's turn and flip buttons rotate and mirror every scan — use them until
photographs are upright. **Reset scan orientation** returns to the file's own orientation.

Orientation is part of the scan setup, so it lives here rather than on Photo. (Each photo
can additionally be rotated for composition; see [Grading a photograph](grading.md).)

## Flat-field correction

Camera scanning rarely gives perfectly even illumination: the light source or lens may
darken the corners. **Flat-field correction** divides out that unevenness before anything
else happens.

To set it up, you need one extra frame from the same scanning setup: photograph the light
source itself — same lens, focus and aperture, **without film** in the holder. Choose
**Choose reference…** and select that "bare light" RAW. Adjust the area to exclude the holder
and include the image centre.

If your setup is even enough without it, leave this disabled. Sony scans may already carry
embedded lens correction (vignetting and distortion), which can make a flat field
unnecessary.

## Calibration: Dmin and Dmax

Calibration tells Antitone what "clear film" and "dense film" look like in *your* scans.
The names come from film density, but what you pick are measurements in the image:

- **Dmin (film base)** — a low-density part of the negative, usually the clear film base
  between or around frames. It anchors black in the positive.
- **Dmax** — a genuinely dense part of the negative. It anchors white in the positive.

Choose **Pick Dmin (film base)** or **Pick Dmax**, then click the patch to measure.
To choose a specific area, drag a rectangle and click **Apply**.
The viewer switches to the positive when the two picks give you a usable calibration.
Use **View source** to inspect the negative again.
The RGB readouts give the measurements from the original samples. The swatches show
an approximate colour preview on the same brightness scale, so the denser patch looks
darker. The two picks need not be the same kind of material.

If you used Analyze, these are measured for you; the status line shows "Dmin + Dmax
measured". Re-pick Dmin by hand if the film base is dirty or unusual — Analyze's status
message says as much.

## Gamma & balance

**Gamma** sets the overall contrast of the negative-to-positive development. New grades
start at 0.60, a sensible prior for most stocks; adjust to taste.

**Balance** (the gamma balance wheel) is *not* white balance. It changes the relative
response of the three colour channels across tones, so it can fix a colour cast that
differs between shadows and highlights — a negative that goes warm in the highlights and
cool in the shadows, for example. With Dmin and Dmax measured, use the eyedropper in
this section, then click a patch that should be neutral or drag a rectangle and click
**Apply**. This sets both Gamma Balance and Roll white balance in one undoable edit,
or changes neither if the fit fails. Check other tones across the roll: one patch cannot
tell whether they are balanced.

With **Hold midtone colour** on, editing Gamma or Balance also adjusts Roll white
balance to hold the current photo's midtone colour. This is on by default. Browsing
doesn't change the grade; your next adjustment uses the new photo. Brightness, other
tones and other photos can still shift.

Click the pin beside the eyedropper to turn compensation off for future edits. This
leaves the white balance you've already set in place.

## Toe & shoulder

**Toe** and **Shoulder** shape the ends of the response: how quickly the deepest shadows
and brightest highlights roll off; 0 turns the shoulder off. New rolls start at toe 2.5
with the shoulder off; a toe of 1 with no shoulder removes that shaping, and gamma still
sets the contrast between the anchors.

## White balance

This is ordinary photographic white balance, applied to the developed positive and shared
by the roll: **Warmth** and **Tint**, the **White balance wheel** beside them, or the
eyedropper in the section header on a grey/neutral area of the scene.

Roll Warmth and Tint range from −1.5 to +1.5, leaving room for gamma compensation.
Photo white balance and Gamma Balance still range from −1 to +1.

## Noise Reduction

For **Film negative** scans, use **Chroma** to reduce colour mottling and **Luminance** to
reduce brightness texture. Both start at 0%, which leaves the scan unchanged. Try Chroma
first if you want to keep the grain but see uneven colour in an otherwise smooth area.

**Scale** sets the texture size in original-image pixels. Increase it for broader mottling;
zooming or cropping doesn’t change the setting. Check the sharp preview as well as the
whole photo: the temporary navigation preview doesn’t show noise reduction.

The settings apply across the roll and are used in export. Analyze leaves them alone.
Switching to Digital discards them along with the other Film negative settings; Undo restores
the previous settings.

## Exposure

Roll **Exposure**, in EV, shifts the whole roll. Analyze splits each photograph's
estimated exposure into a shared Roll part and a per-photo residual on the Photo tab, so
this is usually where you set the roll's overall brightness after analysis.
