# Documentation screenshots

The root README shows a finished photograph from the maintainer's Hasselblad roll. The
user guide starts a fresh project from the same scans so readers can see what changes at
each step. Keep the RAW scans and `.antitone` project private; publish only the captures
and their `SOURCES.txt` record.

## Regenerate

1. Use the finished project for the roll `DSC04285.ARW`–`DSC04297.ARW`, with all 13 scans
   available. The project in the README capture is named `Autumn in the mountains.antitone`.
   The harness reads the project’s scan list and shared orientation for the walkthrough,
   then reopens the saved project separately for the hero. It never saves to either project.
2. After [native setup](../../docs/build-and-run.md#build-and-run), run from the repository root:

   ```sh
   ANTITONE_DOC_PROJECT='/absolute/path/to/Autumn in the mountains.antitone' \
   ANTITONE_DOC_HERO=DSC04294.ARW ANTITONE_DOC_GUIDE_PHOTO=DSC04293.ARW \
   ANTITONE_UI_CAPTURE="$PWD/.cache/doc-shots" \
     cargo test --locked --release -p antitone-editor --lib \
     editor::kittest_tests::guide_shots::documented_states_render
   ```

3. Inspect the PNGs before replacing the files here. The test checks that the states are
   reachable and the views are settled, not that the photographs look right. Captures are
   1440×900 at 1× with an sRGB preview; check the README hero at GitHub width too.
4. Copy the PNGs and `SOURCES.txt` here, then run `python3 scripts/check-docs.py --base HEAD`.

Without `ANTITONE_DOC_PROJECT`, the harness exercises the walkthrough on synthetic RAW
fixtures and omits the hero. Keep those test-pattern shots under `.cache/`.

## What to inspect

| Capture | State to show |
| --- | --- |
| `readme-hero` | Finished hiker-and-dog frame in Photo, with the saved crop and grade. |
| `getting-started-filmstrip` | Oriented source negative with the imported scans and no calibration yet. |
| `analyze-review` | Uncropped source negative with the editable Picture outline, before accepting Analyze. |
| `window-overview` | Analyzed, cropped positives in the viewer and filmstrip, with Conversion open. |
| `grading-photo` | The valley frame with its exposure refined in Photo, before adding a paper look. |
| `viewer-bar` | Viewer help open over the same photograph. |
| `rendering-paper` | Colour print with Supra Endura paper and Simulated negative set to None. |
| `export-dialog` | The export options, with counts matching the filmstrip and current selection. |

All shots should be upright, with no pointer, spinner, or fallback previews where the
walkthrough shows finished positives. The offscreen window omits the OS menu bar.
