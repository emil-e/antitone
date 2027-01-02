# Rendering and export

## Rendering

**Rendering** sets the look and display target for the entire project.
After the Photo and Project grades, Antitone applies film texture, the LUT
and Reproduction, in that order. For the preview, JPEG and TIFF, it then
renders the result for the [display target](#target). See
[From a negative to a photograph](../docs/processing.md) for the full image path.

### Film texture

In **Digital** mode, start with the **35mm** or **Medium format** preset.
Enable **Grain** and **Halation** separately. Judge the texture at 100%.

- **Grain** adds grain and softness. **Amount** changes grain contrast;
  set it to zero for softness alone. **Size** scales both effects. **Colour**
  ranges from monochrome to stronger colour grain.
- **Halation** adds a warm halo. Adjust **Strength** for intensity and
  **Core size** for width relative to the shorter side of the crop.

### LUT

Use **Load LUT…** for a creative 3D `.cube` with ACEScct / AP1 input and
output. Don’t use a display or camera-conversion LUT here. Choose **None**
to compare the result without the LUT.

### Reproduction

Choose a **Process** for the whole project before you grade. Antitone applies
it *after* the grade, so you see how the print or scan will respond as you edit.
If you change processes later, check the shadows, highlights and colour again.

- **Colour print**: change **Paper** to compare how different prints render
  skin, saturated colours and the deepest shadows.
- **Black & white print** lets you choose a paper and adjust contrast with
  **Filter**. Move left for softer contrast or right for harder contrast.
  Middle grey stays steady, but the same filter number can look quite
  different on different papers.
- **Frontier** gives a minilab look. Set **Variant** to **Soft** for more
  open shadows and gentler midtone contrast than **Standard**.
- **None** returns to the initial ACES rendering without a print or minilab look.

Leave **Simulated negative** at **None** to judge the paper or minilab look
on its own. Choose a film stock to add its response to the graded positive.
This setting doesn’t change how Antitone inverts a scanned negative.

Look at the sky and the foreground shadows in these three versions of the
same grade. From left to right: **None**, **Colour print** on Kodak Professional
Supra Endura and **Frontier → Standard**, all without a simulated negative.

![The same valley photograph without reproduction, on Supra Endura and with Frontier Standard](../assets/docs/reproduction.png)

**Where the processes come from**

- [Colour film and paper](../assets/spektrafilm/README.md) build on Andrea
  Volpato’s [spektrafilm](https://github.com/andreavolpato/spektrafilm) and
  manufacturer data. Antitone models exposure and development differently,
  so the same stock and paper can look different in the two applications.
  Simulated colour negatives use reflectance data from [Athanor 2027](https://github.com/alchemy-color/athanor)
  by Paulo Cunha Martins (Alchemy Color).
- [Black-and-white film and paper](../assets/papers/README.md) use response
  curves from manufacturer publications. The developer and time in a film’s
  name tell you how the test negative was developed.
- [Frontier](../assets/frontier/README.md) uses Fujifilm Frontier 350/370
  software parameters, not measurements of a particular scanner or print.

### Target

**Target** sets the colour space and tone scale for the preview and the
default for JPEG or TIFF export. It’s not your monitor profile.

- Choose **sRGB** for broad compatibility or **Display P3** for a wider gamut.
- For **Rec.2020 HDR**, set **Target peak** to the desired peak brightness.
  Judging the full range requires an HDR display and system setup.

If your display can’t show the selected target, Antitone uses a supported
preview without changing the project target. Check the export target before
relying on a match.

## Export

**File → Export…** applies the selected LUT and Reproduction in every format.
To export without these treatments, set **LUT** and
**Reproduction → Process** to **None** in the Rendering panel.

The preview can omit an unavailable treatment with a warning. To export, you
must first replace or disable that treatment.

### Choose a format

| Format | Use it for | Output |
| --- | --- | --- |
| **JPEG** | Sharing a finished photograph | Display rendering in sRGB or Display P3, with an embedded colour profile |
| **TIFF** | A finished image in lossless 16-bit RGB | Same display rendering, with Rec.2020 PQ HDR also available |
| **EXR** | Continuing the grade or compositing in a scene-linear workflow | Scene-linear AP0 with the selected treatments, without display rendering |

### Export dialog

Open **File → Export…** after finishing any active edit.

1. Choose **All photos** or **Selected photos** from the [filmstrip](viewer.md#selection-and-sorting)
   and select a destination folder.
2. Choose the format and, for JPEG or TIFF, the **Target**. This changes
   the export only. JPEG offers **Quality** and EXR offers half or full
   **Precision**.
3. Add a **Suffix** to distinguish versions of the same photograph. If a
   filename already exists, choose **Keep both**, **Skip** or **Replace…**.

A failed photograph doesn’t stop the batch. Check the export summary for
skipped or failed files.
