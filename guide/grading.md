# Photo and Project controls

## Photo or Project?

Use **Photo** to adjust one photograph. You start with a **Global** layer
covering the whole image. When you [add layers](#adjustment-layers), the
controls below affect the selected layer.

Use **Project** for a shared grade after the individual adjustments. If your
chosen [paper](rendering-and-export.md#reproduction) makes the whole roll
too contrasty, try lowering **Project → Tone → Contrast** and compare several
frames in Lightbox.

Hold **Shift** for finer adjustments. Double-click a control’s name to reset it.

### Tone

- **Exposure** scales scene light in stops. +1 EV doubles it before display rendering.
  The slider covers ±3 EV; you can type values up to ±16 EV. For film scans this adds
  to the shared exposure set in Conversion.
- **Contrast** separates tones around the **Pivot**. Lower it to bring them closer.
  Set Pivot to the brightness you want Contrast to hold steady.
- **Toe** shapes tones below middle grey and **Shoulder** those above it.
  Positive values brighten and negative values darken. Try lowering Shoulder
  to bring bright tones closer together. Both work after Contrast and use
  middle grey regardless of Pivot.
- **Preserve** reduces colour shifts from Contrast, Toe and Shoulder. If
  increasing **Contrast** makes colours too intense, raise Preserve to bring
  them closer to their original appearance without losing the contrast.

### White balance

**Warmth** shifts between cool and warm; **Tint** shifts between green and magenta.
The **White balance wheel** lets you adjust both at once.

In **Photo**, use the **eyedropper** on an area that should be neutral grey, even
outside the mask. It measures the image with the layers below applied, but
before the selected layer’s adjustments. If the result still has a cast,
check the mask and layer **Strength**: the pick assumes full coverage and
strength.

### Saturation

- **Saturation** changes colour strength without changing lightness or hue.
  Set it to zero for a greyscale image.
- **Vibrance** affects muted colours more than strong ones. Try it when you
  want to bring out muted foliage without pushing a vivid sky much further.

### Dynamic Range

Raise **Shadows** to open up dark areas or lower **Highlights** to darken
bright ones. Unlike Toe and Shoulder, these controls take neighbouring
tones into account. Try Highlights to darken a bright sky while keeping
the texture in the clouds. The values measure strength, not stops.

## Adjustment layers

Each layer has the same grading controls. Choose **Add global** for the whole
photograph, **Add linear** for a straight fade or **Add radial** for an
elliptical fade. For a radial gradient, drag outwards from the centre.

To darken a sky, choose **Add linear** and drag from the sky down across the
horizon. The adjustment is strongest where you start and fades to nothing
where you release. Turn on **Mask overlay** to check the coverage, then
turn it off and lower **Exposure** on that layer.

![A linear gradient fading from the sky into the valley, with the mask overlay on](../assets/docs/sky-mask.png)

- Click the **pencil** to adjust a gradient’s handles. **Invert mask** swaps
  the covered and uncovered areas. **Feather** sets the width of a radial fade.
- Use **Strength** to dial back a layer or the **power** button to compare
  the photograph with and without it.
- Layers apply **bottom to top**. Drag a global contrast layer above the sky
  gradient to adjust contrast after darkening the sky.
- Double-click a layer to rename it. **Delete / Backspace** removes it.

## Crop and straighten

Use the toolbar below the photograph to turn or flip one frame. To orient
a roll, use [Scan geometry](conversion.md#scan-geometry).

Open **Crop & straighten**. Drag an edge or corner to resize, inside to
reframe or outside to straighten. Hold **Shift** to keep the aspect ratio
or **Option / Alt** to resize from the centre.

- Choose **Aspect** to constrain the crop. **Swap portrait / landscape**
  inverts the ratio.
- Use **Angle** for precise straightening. To start over without losing the
  crop, use **Reset straighten** rather than **Reset draft**.
- Use **Show thirds guides** to check composition and **Fit crop** to inspect
  the result before clicking **Apply**.

### Auto-crop

Auto-crop looks for the edges of the film frame, independently of any
[picture area](analyze.md#choose-a-picture-area) you drew for Analyze.

- For one frame, click **Auto-crop** in **Crop & straighten**, then refine
  the crop and angle by hand if needed.
- For the roll, use **Conversion → Scan geometry → Auto-crop roll**. Adjust
  **Margin** or drag the outline inwards to trim the same margin from every
  proposed crop. Hold **H** to hide the outline temporarily or turn off
  **Show crop outline**. Check several frames before clicking **Apply**.

![The proposed crop just inside the film border, before applying it](../assets/docs/auto-crop.png)

## Find dust

After [measuring the film base](conversion.md#calibration), open **Find dust** on
the toolbar to look for specks and hairs in the current crop. The search uses the
scan before inversion or grading. It can mistake fine detail for dust, so review
the suggestions before creating repairs.

1. Start at **Sensitivity** 50. Raise it to include weaker suggestions or
   lower it to see only the strongest.
2. Click a patch to inspect the spot at **100%**. The patches adjust brightness
   locally to make specks easier to see. Rings show where to look, not the
   area to be healed. Hold **H** to hide them or turn off **Show location outlines**.
3. In the viewer, click a ring to select the suggestion and reveal its patch.
   **Option-click** (macOS) or **Alt-click** (Windows) the ring to uncheck it.
   To accept just a few suggestions, use **Uncheck all** and tick the ones
   you want.
4. **Create N repairs** acts only on checked suggestions visible at the
   current sensitivity.

![Find dust at 100% with the first speck selected and its inspection patch highlighted](../assets/docs/find-dust.png)

Use [Repair](#repair) to adjust the results or paint over a missed speck.
To remove the whole batch, use **Undo** immediately after creating it.

## Repair

Choose **Repair** on the toolbar, then click a speck or paint over a scratch.
When you release the brush, Antitone finds a **donor**: the area it samples
to fill the mark. Drag the donor outline if a different area would blend
in better.

On the left, **Find dust** marks the location. On the right, the white outline
shows the actual repair and the cyan outline shows its donor.

![The same speck before and after repair, enlarged to show both outlines](../assets/docs/repair.png)

- **Brush size** is measured in source pixels. Use the wheel while the tool is
  active to change it.
- Click a repair to select it. Hold **Shift** to add to its area or **Option / Alt**
  to subtract. **Delete / Backspace** removes the selected repair.
- **Show repair outlines** shows the marks; hold **H** to hide them temporarily.
- **Reset all repairs** removes every repair on this photo, including those created
  with **Find dust**.
