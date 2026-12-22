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
| [Conversion](conversion.md) | Input mode, scan setup and the Film baseline |
| [Photo toolbar](grading.md#crop-and-straighten) | Individual orientation, crop, [Repair](grading.md#repair) and [Find dust](grading.md#find-dust) |
| [Photo](grading.md) | Adjustment layers for the current photograph |
| [Project](grading.md#grading-controls) | One shared grade after individual adjustments |
| [Rendering](rendering-and-export.md) | Project-wide film texture, creative LUT, reproduction, and display target |
| [Viewer](viewer.md) | Single Photo, Lightbox, source inspection, filmstrip and scopes |
| [Analyze](analyze.md) | Set the Film baseline automatically or choose a picture area |
| [Export](rendering-and-export.md#export) | Select photographs, format, colour space and destination |
| [Projects and saving](projects.md) | What an Antitone project keeps and how to save it |
| [Shortcuts](shortcuts.md) | macOS and Windows keys and gestures |

## Working image and display

Antitone grades the photograph before rendering it for a screen. For film scans this
means grading the positive after inversion. Exposure scales scene light in stops rather
than adjusting the brightness of an already-rendered preview. The [Rendering target](rendering-and-export.md#target)
then determines how the grade is rendered for display. See [Processing](../docs/processing.md)
for the full image path.

![The viewer and filmstrip with an analyzed roll](../assets/docs/window-overview.png)
