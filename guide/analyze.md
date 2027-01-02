# Analyze

Use **Conversion → Calibration → Analyze roll…** to set a common starting
point for the roll. Analyze estimates film base and exposure, plus gamma
balance and white balance for colour negatives. It uses one exposure for
the roll rather than trying to make every frame equally bright.

Use one camera, format and film stock per roll. Keep the scanning exposure,
channel gains and resolution or copy magnification consistent. For colour,
check [Capture Setup](conversion.md#capture-setup) first.

Running Analyze again keeps your Photo layers and masks. Check frames you’ve
already graded: the same edits can look different over a new calibration.

## Choose a picture area

If Analyze can’t locate the picture, draw a rectangle inside it on the uncropped
scan. To try this after a poor result, click **Set picture area for roll**
beside **Analyze roll…**.

Include as much of the picture as possible without the holder, clear border
or gaps. Check several frames in the filmstrip: the same relative area must
fit every scan, even if you’ve turned or cropped some photographs.

Click **Analyze roll** to use the area for this measurement. It won’t crop
your photographs.

![Analyze review showing the editable Picture outline on an uncropped negative](../assets/docs/analyze-review.png)

## Refine the result

- **Too bright or dark?** Adjust **Exposure** in Conversion for the whole roll
  or in Photo for one frame.
- **Missing shadow detail?** If there’s too little clear film, Analyze estimates
  the film base from picture shadows. That can push dark tones to black in a
  scene with no deep shadows. Try [picking Dmin](conversion.md#calibration)
  on a clean strip of clear film.
- **Colour cast across the roll?** Check for a holder, blank frame or exposed
  leader influencing the measurements. Use Conversion white balance for a
  shared correction.
- **Cast on one frame?** Use Photo white balance. If the colour belongs to the
  scene, as with stage lighting, you may want to keep it.

See [why Analyze works across a roll](../docs/roll-analysis.md) for the reasoning
behind these estimates.
