# Projects and saving

An `.antitone` project stores your edits and references the original RAW files.
Antitone does not copy or modify the RAWs. Keep the originals with your project
when backing it up.

## Saving and exporting

Use **File → Add Scans…** or **+** in the filmstrip to add more originals.
Apply any unfinished crop or other edit you want to keep before saving.

- **Save** records your calibration, corrections, grades, crops, repairs and
  [rendering choices](rendering-and-export.md). The project embeds the LUT,
  so you don’t need to keep the original LUT file with it.
- **Save As…** lets you explore another grade in a separate project.
- [**Export…**](rendering-and-export.md#export) writes photographs without
  saving your edits to the project.

Zoom, selection and source inspection settings last only for the session.

## Remove photographs from the project

Select the photographs in the filmstrip, right-click a thumbnail and choose
**Remove selected photos…**. This removes the photographs and their edits
from the project but leaves the RAW files on disk.

## Settings

Open **Antitone → Settings…** on macOS or **File → Settings…** on Windows.
These limits apply across projects. They control what Antitone keeps for reuse,
not its total memory use.

- **CPU cache** holds decoded sources and previews in memory.
- **GPU cache** holds intermediate images while you edit.
- **Disk cache** keeps camera previews between sessions. Lowering its limit
  removes older previews.

Limits are in MiB. Set a limit to **0** to disable that cache, or click
**Reset cache limits** to restore the defaults.
