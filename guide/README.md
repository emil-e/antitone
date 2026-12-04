# Antitone user guide

[Download and install Antitone](../README.md#download), then choose a walkthrough.
For camera and file support, see the [README](../README.md#current-state).

## Walkthroughs

- [Convert a roll of film negatives](getting-started.md) from camera RAW scans to a JPEG.
- [Edit a digital RAW photograph](digital-raw.md) without film calibration.
- [Round-trip through Lightroom Classic](lightroom.md): open originals, save an editable
  project and send TIFFs back to the catalog.

## Reference

| Where | What it controls |
| --- | --- |
| [Roll](roll.md) | Input mode, shared scan setup, negative calibration and roll grade |
| [Photo](grading.md) | Individual orientation, crop, [finding dust](grading.md#find-dust), manual repair and adjustment layers |
| [Rendering](rendering-and-export.md) | Project-wide film texture, creative LUT, film and paper, and display target |
| [Viewer](viewer.md) | Single Photo, Lightbox, source inspection, filmstrip and scopes |
| [Analyze](analyze.md) | Review the sampling areas and establish a roll grade |
| [Export](rendering-and-export.md#export) | Select photographs, format, colour space and destination |
| [Projects and saving](projects.md) | What an Antitone project keeps and how to save it |
| [Shortcuts](shortcuts.md) | macOS and Windows keys and gestures |

## Working image and display

Antitone grades the photograph before rendering it for a screen. For film scans this
means grading the positive after inversion. Exposure scales scene light in stops rather
than adjusting the brightness of an already-rendered preview. The [Rendering target](rendering-and-export.md#target)
then determines how the grade is rendered for display. See [Processing](../docs/processing.md)
for the full image path.

![The viewer and filmstrip with an analyzed roll and the Roll panel open](../assets/docs/window-overview.png)
