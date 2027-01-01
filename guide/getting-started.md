# Convert a roll of film negatives

This walkthrough takes one roll of RAW scans from import to a JPEG.
[Install Antitone](../README.md#download) before starting.

## 1. Add your scans

Use the exposed frames from one roll, with consistent scan setup and exposure settings.
Leave some clear film around the picture for measuring the film base if possible. Leave out the
leader and blank frames.

Drag RAW files from Finder or File Explorer into the Antitone window, or choose
**Add Scans…** on the Welcome screen or in an empty viewer. The scans appear in the
filmstrip. You can also add more with **+** in the filmstrip toolbar or **File → Add Scans…**.
Choose **File → Save** to create an Antitone project alongside your scans. The project
stores your edits; the RAW files stay separate and unchanged.

## 2. Check the scan setup

In **Conversion** (the film-frame tab), select **Film negative**, then **Colour** or
**B&W**. For colour, set [Capture Setup](conversion.md#capture-setup) to match the device and light you used.
Expand **Scan geometry** and use its turn and flip buttons to orient the scans.
If you photographed a bare-light reference to correct uneven lighting, set up
[Flat-field correction](conversion.md#flat-field-correction) before calibrating.

![An upright source negative and the filmstrip before calibration](../assets/docs/getting-started-filmstrip.png)

## 3. Analyze the roll

In **Calibration**, click **Analyze roll…** to develop the positives. If Antitone
can't locate the picture, [draw one picture area for the roll](analyze.md#choose-a-picture-area).

**Run Analyze before grading by hand.** It replaces the calibration and Photo
adjustment layers. Antitone asks before replacing existing Photo edits.

## 4. Adjust a photograph

Select a frame in the filmstrip and open **Photo**. Try **Exposure** on that frame,
or use [Crop & straighten](grading.md#crop-and-straighten) if you want to trim the border.
Use **Conversion** to adjust the roll's exposure or, for colour, white balance.
For a shared look after individual edits, try **Contrast** and **Saturation** in
[Project](grading.md#grading-controls). Save the project when you're happy with the grade.

![The Photo panel with a cropped and graded valley frame](../assets/docs/grading-photo.png)

## 5. Export a JPEG

With that frame selected, choose **File → Export…**. Choose **Selected photos**, a folder,
**JPEG** and **sRGB**. Click **Export** and open the JPEG from that folder.

For more options, see [Rendering and export](rendering-and-export.md).
