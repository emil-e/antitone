# Convert a roll of film negatives

This walkthrough takes one roll of RAW scans from import to a JPEG.
[Install Antitone](../README.md#download) before starting.

## 1. Add your scans

Start with one roll scanned under consistent lighting and exposure. Include
some clear film around each picture if possible, but leave out blank frames
and the leader.

Drag the RAW files into Antitone. Choose **File → Save** to create a
[project](projects.md) for your edits. The originals stay untouched.

## 2. Check the scan setup

In **Conversion** (the film-frame tab), select **Film negative**, then **Colour** or
**B&W**. For colour, set [Capture Setup](conversion.md#capture-setup) to match
the device and light you used. If the whole roll is sideways or mirrored,
turn or flip it in **Scan geometry**.

![An upright source negative and the filmstrip before calibration](../assets/docs/getting-started-filmstrip.png)

## 3. Analyze the roll

In **Calibration**, click **Analyze roll…**. The negatives turn into positives.
If Antitone can't locate the picture, [draw one picture area for the roll](analyze.md#choose-a-picture-area).

To trim the film borders, open **Scan geometry → Auto-crop roll…**. Check the
[outlines](grading.md#auto-crop) on a few frames, then click **Apply**.

## 4. Choose a print

The initial ACES rendering is a starting point. Choose a print in
**Rendering → Reproduction** now so you can judge each edit with the
paper’s colour and contrast.

For this roll, set **Process** to **Colour print** and **Paper** to
**Kodak Professional Supra Endura**. Leave **Simulated negative** at **None**.
For a black-and-white roll, try **Black & white print** instead.
Your choice applies to the whole roll.

## 5. Adjust a photograph

Select a frame in the filmstrip and open **Photo → Tone**. Move **Exposure**
to brighten or darken just that photograph. Here, a quarter of a stop (+0.25 EV)
brings out the sunlit valley without losing the clouds.

Choose **File → Save** to keep your edits.

![The cropped valley in Photo with Supra Endura selected and Exposure raised a quarter of a stop](../assets/docs/grading-photo.png)

## 6. Export a JPEG

With that frame selected, open **File → Export…**. Choose **Selected photos**,
a destination folder, **JPEG** and **sRGB**, then click **Export**.

To go further, [refine the roll](analyze.md#refine-the-result), [grade a photograph](grading.md)
or [compare different looks](rendering-and-export.md#reproduction).
