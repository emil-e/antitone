# Rendering and export

## Rendering

The **Rendering** panel sets a project-wide look and display target.

### Film texture

The Film texture controls are available in **Digital** mode. **Preset** sets starting
values for **35mm** or **Medium format** without turning Grain or Halation on or off.

- **Grain → Enable** switches grain and its associated softness on together.
  **Amount** changes grain contrast (zero leaves just the softness). **Size** scales
  grain and softness together relative to the cropped frame. **Colour** ranges from
  monochrome to stronger colour grain.
- **Halation → Enable halation** adds a warm halo independently of Grain. **Strength**
  controls its intensity; **Core size** controls its width relative to the cropped
  frame's shorter side.

### LUT

**Load LUT…** imports a creative 3D `.cube` with ACEScct / AP1 input and output.
Choose a loaded LUT in the menu, or **None** to bypass it. The LUT runs after
**Film texture** and before **Reproduction**. You can use either treatment on its
own. Don't use a display or camera-conversion LUT in this slot.

### Reproduction

Choose a **Process** to apply it to the whole project:

- **None** bypasses reproduction. This is the starting setting.
- **Colour print** and **Black & white print** start with a default **Paper**.
  Choose another paper to compare prints. In **Black & white print**, move **Filter**
  left for softer contrast or right for harder contrast. It starts at **2**. Changing
  filters keeps middle gray steady. The same number can look quite different across
  papers. Switching from Ilford **00** to Foma selects **0**, its softest grade.
- **Frontier** starts with **Standard**. Set **Variant** to **Soft** for more open
  shadows and gentler midtone contrast.

Leave **Simulated negative** at **None** to work directly from the positive, or choose
a film stock. This setting doesn't affect film-scan inversion. Switching between Colour
print and Frontier keeps your colour stock. Switching to or from Black & white print
clears the stock. **Undo** restores the whole previous selection.

**Where the processes come from**

- **Colour film and paper** use [Antitone’s model](../assets/spektrafilm/README.md).
  It builds on profiles and printing methods from Andrea Volpato’s
  [spektrafilm](https://github.com/andreavolpato/spektrafilm) and adds materials
  reconstructed from manufacturer publications. Antitone models exposure and
  development differently, so the same stock and paper can look different in the
  two applications. Simulated colour negatives use reflectance data from
  [Athanor 2027](https://github.com/alchemy-color/athanor) by Paulo Cunha Martins
  (Alchemy Color). With **Simulated negative: None**, the paper uses a reference
  response instead of a named film stock.
- **Black-and-white film and paper** come from [manufacturer publications](../assets/papers/README.md).
  Antitone reconstructs the film and paper response curves from those sources. The
  film names include the developer and time because the published curves are specific
  to those development conditions.
- **Frontier Standard** and **Frontier Soft** are [minilab-inspired renderings](../assets/frontier/README.md)
  derived from Fujifilm Frontier 350/370 software parameters, rather than measured
  profiles of a particular scanner or print.

![Rendering with Supra Endura paper and Simulated negative set to None](../assets/docs/rendering-paper.png)

### Target

**Target** sets the colour space and tone scale for the preview and the starting
choice for display-rendered export. It is not your monitor profile.

- **sRGB** and **Display P3** are standard-dynamic-range targets. P3 can represent a
  wider range of colours; use sRGB for broad compatibility.
- **Rec.2020 HDR** adds **Target peak** to select the peak brightness of the render.
  Previewing the full range requires an HDR-capable display and system setup. If the
  selected target can't be shown, Antitone uses a supported preview target without
  changing your project's target.

## Export

**File → Export…** applies the selected LUT and Reproduction in every format.
To export without these treatments, set **LUT** and
**Reproduction → Process** to **None** in the Rendering panel.

The preview can omit an unavailable treatment with a warning. To export, you
must first replace or disable that treatment.

### Choose a format

To match the preview in JPEG or TIFF, use the same target and a display that supports it.

| Format | Use it for | Output |
| --- | --- | --- |
| **JPEG** | Sharing a finished photograph | Display rendering in sRGB or Display P3, with an embedded colour profile |
| **TIFF** | A finished image in lossless 16-bit RGB | Same display rendering, with Rec.2020 PQ HDR also available |
| **EXR** | Continuing the grade or compositing in a scene-linear workflow | Scene-linear AP0 with the selected treatments, without display rendering |

### Export dialog

Finish or cancel any active edit before opening **File → Export…**.

1. **Photos:** choose **Selected photos** from the filmstrip selection or **All photos**.
2. **Destination:** click **Choose…** to select the output folder.
3. **Output:** set **Format** and, for JPEG or TIFF, **Target**. An export target
   override doesn't change the preview or the project's target. JPEG has **Quality**;
   EXR has **Precision** (half or full float).
4. **Files:** the original filename supplies the base name; add an optional **Suffix**.
   For an existing filename, choose **Keep both**, **Skip** or **Replace…**.
   Replacement asks for confirmation.

Click **Export**. Check the summary for exported, skipped and failed files; a failed
photo doesn't stop the batch. On macOS use **Show in Finder** to open the destination.

![The export dialog showing scope, destination, output format and filename options](../assets/docs/export-dialog.png)
