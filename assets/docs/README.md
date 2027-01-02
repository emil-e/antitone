# Documentation photographs and screenshots

The README shows a finished photograph from the maintainer’s Hasselblad roll. The
walkthrough starts over with the same scans, light and orientation. It follows one
valley frame from the source negative through Analyze and Auto-crop. The walkthrough
selects Supra Endura before raising Photo exposure by 0.25 EV. The scope and local
tool examples show that same grade with the paper active.

## Capture the windows

Keep the RAW files and project private. Use a copy of the finished project named
`Autumn in the mountains.antitone` with all 13 scans (`DSC04285.ARW`–`DSC04297.ARW`)
available. The harness imports the scans into a fresh project for the walkthrough,
then opens the saved project separately for the README. It saves neither project.

After [native setup](../../docs/build-and-run.md#build-and-run), run from the repository root:

```sh
ANTITONE_DOC_PROJECT='/absolute/path/to/Autumn in the mountains.antitone' \
ANTITONE_DOC_HERO=DSC04294.ARW ANTITONE_DOC_GUIDE_PHOTO=DSC04293.ARW \
ANTITONE_UI_CAPTURE="$PWD/.cache/doc-shots" \
  cargo test --locked --release -p antitone-editor --lib \
  editor::kittest_tests::guide_shots::documented_states_render
```

Without `ANTITONE_DOC_PROJECT`, the test uses synthetic RAW fixtures and skips the
hero, roll crop and local tools. Keep test-pattern shots under `.cache/`.

## Frame and inspect

Run [frame-guide.py](../../scripts/frame-guide.py) with Python 3 and Pillow on a
fresh capture directory. It writes a `framed/` subdirectory for review.

```sh
python3 scripts/frame-guide.py .cache/doc-shots
```

Check the four full windows at GitHub reading width. The hero should show the
hiker and dog with the saved crop and grade. The walkthrough should show the
same valley before and after inversion. Look for loading indicators, fallback
thumbnails and stale scopes. The 1440×900 captures use an sRGB preview and omit
the OS menu bar.

The script crops the reference details from those same window dimensions.
If the layout or the first dust suggestion changes, adjust the framing there.
Check that:

- Both the Analyze and Auto-crop outlines are visible against the film border.
- The sky gradient shows both handles and the selected layer.
- The highlighted dust patch matches the speck in the viewer. The enlarged
  comparison shows that same spot with the repair and donor outlines.
- Each scope includes the active icon and the whole trace.
- The three valley pictures have identical framing and grading. Only Reproduction
  changes: None, Supra Endura and Frontier Standard, in that order.

Copy only the reviewed PNGs and `SOURCES.txt` from `framed/` here, then run
`python3 scripts/check-docs.py`.
