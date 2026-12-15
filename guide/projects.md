# Projects and saving

An `.antitone` project stores your edits and references the original RAW files.
Antitone does not copy or modify the RAWs. Keep the originals with your project
when backing it up.

## File commands

| Command | What it does |
| --- | --- |
| **New** | Start a new project. |
| **Open…** | Open a saved project. |
| **Add Scans…** | Add RAW originals by reference. |
| **Save** | Save the current edits to the project. |
| **Save As…** | Save a separate project with the current edits. |
| **Export…** | Write photographs to disk. Export does not save edits to the project. |

Antitone asks what to do when you close a project with unsaved edits or choose an
existing file as a new save destination. Apply any tool draft you want to keep
before saving. See [Shortcuts](shortcuts.md) for keys.

## What the project keeps

The project records accepted calibration, corrections, grades, crops, repairs, and
rendering choices. It saves the [reproduction process](rendering-and-export.md#reproduction)
and its settings, and embeds the imported LUT so you don't need the original LUT file.
Viewer zoom, selection and source-inspection settings are for the current session.

Exported files are separate from the project. If you change a grade after exporting,
export again to write the revised image.

## Remove photographs from the project

Select the photographs in the filmstrip, then right-click a thumbnail and choose
**Remove selected photos…**. This removes their project edits as well as their
entries in the filmstrip. It does not delete the original files. Use **Undo** to
restore the entries and edits.
