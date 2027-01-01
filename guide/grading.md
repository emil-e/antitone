# Photo and Project controls

**Photo** contains adjustment layers for the active photograph. The photo toolbar at
the right of the viewer bar is available on every tab. Use its **Turn left / right** and
**Flip horizontal / vertical** to change one photograph, or
[Scan geometry](conversion.md#scan-geometry) to orient all film scans together.

## Grading controls

In **Photo**, the controls below edit the selected layer. The **Layers** header shows
which one is selected even when collapsed. New photos start with one **Global** layer.

In **Project**, the same controls apply to every photograph after its layers and before
[Rendering](rendering-and-export.md). For example, if a paper look makes the whole roll
too contrasty, lower **Project → Tone → Contrast** and compare several frames in Lightbox.

Hold **Shift** for finer adjustments. Double-click a control's name to reset it, or
use the section reset to restore that group of controls.

### Tone

- **Exposure** scales scene light in stops. +1 EV doubles it before display rendering.
  The slider covers ±3 EV; you can type values up to ±16 EV. For film scans this adds
  to the shared exposure set in Conversion.
- **Contrast** separates tones around the **Pivot**. Lower it to bring them closer.
  Set Pivot to the brightness you want Contrast to hold steady.
- **Toe** adjusts tones below middle grey and **Shoulder** those above it, after
  Contrast. Pivot doesn't move this dividing line. Both sliders run from −1 to +1
  (strength, not stops). Positive values brighten; negative values darken.
  They change the spacing between tones rather than setting black or white points.
  For example, lower Shoulder to bring bright tones closer together.
- **Preserve** restores colour affected by Contrast, Toe and Shoulder while keeping
  the adjusted lightness. Try raising it if lifting the shadows with Toe washes out
  the colours.

### White balance

**Warmth** shifts between cool and warm; **Tint** shifts between green and magenta.
The **White balance wheel** lets you adjust both at once.

In **Photo**, use the **eyedropper** on an area that should be neutral grey, even
outside the selected layer’s mask. It measures the average colour after the layers
below, before any adjustments on the selected layer. It sets the white balance
that would neutralize that colour at full strength. The mask and **Strength**
still control where and how much of the correction you see.

### Saturation

- **Saturation** scales colour strength in OKLab without changing lightness or hue.
  Zero makes the image grey; one leaves colour strength unchanged.
- **Vibrance** boosts or reduces weaker colours more than strong ones. Zero leaves
  them unchanged.

### Dynamic Range

Raise **Shadows** to lighten dark areas or lower **Highlights** to darken bright
areas. Unlike Toe and Shoulder, these adjustments use neighbouring pixels to
retain local detail. For example, try lowering Highlights to darken a bright sky
while keeping the texture in the clouds.

Both sliders run from −1 to +1. Zero leaves the image unchanged. The numbers
indicate strength, not stops of exposure.

## Adjustment layers

Use **Add global** for the whole image, **Add linear** for a straight fade, or
**Add radial** for an elliptical fade. Draw the gradient on the image and use its
handles to shape it. For a radial gradient, start at the centre and draw outwards.
Use the layer's **pencil** to return to its handles. All layers have the same grading
controls; the mask sets where and how strongly they apply.

- Select a row to edit it, double-click to rename, and use **Delete / Backspace**
  to remove it. The **power** button bypasses the layer without removing it.
- Layers apply **bottom to top**. Drag rows to reorder them; for example, put a
  global contrast layer above a sky gradient to adjust contrast after the gradient.
- **Strength** reduces the effect without changing the grade. **Invert mask**
  switches the covered and uncovered areas. **Feather** sets the width of the radial
  fade. **Mask overlay** shows coverage while editing.
- **Done** or the active pencil exits mask editing. **Escape** cancels an unfinished
  refinement, or exits the tool if there is no draft.

## Crop and straighten

Open **Crop & straighten** from the toolbar. Drag an edge or corner to
resize, inside to reframe, or outside to straighten. Hold **Shift** to keep the
current aspect ratio and **Option / Alt** to resize from the centre.

- **Aspect** can be **Free**, **Current**, **Original** or a fixed ratio.
  **Swap portrait / landscape** inverts the ratio.
- **Angle** sets the straightening angle. **Reset straighten** clears just the
  angle; **Reset draft** clears the crop and angle.
- Check **Show thirds guides** for a composition grid. **Fit crop** fits the
  current crop in the viewer.
- In the drawer above the inspector tabs, **Apply** accepts the crop and **Cancel**
  discards the draft.

### Auto-crop

Use **Auto-crop** in **Crop & straighten** to propose a crop and angle for one film
frame. Check the draft, adjust if needed, then click **Apply**. It uses detected frame edges, independently of
any picture area you draw for Analyze.

For a whole roll, use **Auto-crop roll** in **Conversion → Scan geometry**. In the review,
change **Margin** or drag the outline inwards to trim the same margin from the
proposed crops. Use **Show crop outline** to toggle the preview outline, or hold
**H** to hide it temporarily. **Apply** accepts the proposals; **Cancel** leaves
the existing crops.

## Find dust

After [measuring the film base](conversion.md#calibration), open **Find dust** on
the toolbar to look for specks and hairs in the current crop. The search uses the
scan before inversion or grading. It can mistake fine detail for dust, so review
the suggestions before creating repairs.

1. Start at the default **Sensitivity** of 50. Raise it to include weaker suggestions
   or lower it to see only the strongest. This filters the list without searching
   again; suggestions you uncheck stay unchecked.
2. Click a colour patch to inspect that spot at **100%**. Each patch adjusts
   brightness locally and skips added film texture to make specks easier to see.
   Rings show where to look, not the area that will be healed. Hold **H** to hide
   them while inspecting.
3. Uncheck anything you want to keep. Click **Create N repairs** in the drawer header
   to repair the checked suggestions currently shown. **Cancel** leaves the photo
   unchanged. If a location can't be repaired, the status message tells you.

Use [Repair](#repair) to adjust an individual result or paint over a
missed speck or hair. To remove the whole batch at once, use **Undo** immediately
after creating it.

## Repair

Use **Repair** on film or digital photos. Click a speck or paint over a scratch.
When you release the brush, Antitone finds a **donor**: an area of the photo it
uses to fill the mark. Check the result and drag the donor outline if a different
area would blend in better. Repairs are saved in the project and applied before grading.

- **Brush size** is measured in source pixels. Use the wheel while the tool is
  active to change it.
- Click a repair to select it. Hold **Shift** to add to its area or **Option / Alt**
  to subtract. **Delete / Backspace** removes the selected repair.
- **Show repair outlines** shows the marks; hold **H** to hide them temporarily.
- **Reset all repairs** removes every repair on this photo, including those created
  with **Find dust**. **Done** keeps completed repairs and discards unfinished strokes.
