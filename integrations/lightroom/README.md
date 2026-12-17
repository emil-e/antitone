# Lightroom round trip

For installation and use, see the [Lightroom Classic walkthrough](../../guide/lightroom.md).
This page describes development and packaging for the [plug-in](Antitone.lrplugin/).

## Run from a checkout

Follow [native setup and build](../../docs/build-and-run.md#build-and-run), add
`integrations/lightroom/Antitone.lrplugin` in Plug-in Manager, and choose that
checkout's `target/release/antitone` (`antitone.exe` on Windows). Ignored
`Config.local.lua` executable overrides are supported for development and excluded
from distribution.

Each invocation uses a temporary folder for the request, save and send receipts,
`session.log` (process output) and `protocol.txt` (compatibility check). **Show Log**
reveals the current diagnostic file in Finder or Explorer. Copy it before OS
temporary-file cleanup. Projects and TIFFs live outside this folder.

Saves use ordinary Antitone file semantics without multi-writer coordination.
Project compatibility follows the editor's
[saved format](../../docs/projects.md#source-interpretation-and-identity).

## Transport and catalogue identity

Transport version 5 uses JSON: see the shared [request](../../tests/lightroom/request.json), [save receipt](../../tests/lightroom/saved.json) and [send receipt](../../tests/lightroom/result.json) fixtures. An Open request carries a project path plus the old path if needed to rebase relative RAW locators. The save receipt identifies the project and maps its source IDs to paths. Each send publishes an immutable receipt mapping requested original UUIDs and paths to TIFF paths; the plug-in consumes those receipts in order while the app runs. UUIDs stay outside the project, and source IDs use strings to preserve their integer range in Lua.

Rust uses `serde_json`; the bundle vendors [rxi/json.lua v0.1.2](https://github.com/rxi/json.lua/tree/v0.1.2), compatible with Lua 5.1, with its MIT licence retained in [json.lua](Antitone.lrplugin/json.lua). Keep the toolkit identifier and metadata field IDs stable: existing catalogue associations use them independently of display names or bundle location.

## Check and package

From the checkout root:

```sh
python3 scripts/test-lightroom-plugin.py
cargo test --locked -p antitone-editor --bin antitone
cargo test --locked -p antitone-editor --lib lightroom
cargo test --locked -p antitone-editor --lib external_edit
cargo xtask package
cargo xtask verify-package
```

The [Lua runner](../../scripts/test-lightroom-plugin.py) uses installed Lightroom's macOS Lua runtime or a system Lua 5.1 shared library without launching Lightroom. Supply `--lua-library /path/to/library` explicitly, or `--plugin /path/to/Antitone.lrplugin` to test an extracted bundle. [SDK mocks](../../tests/lightroom/plugin.lua) cover configuration, JSON interchange, association, rerendering after failed or partial import, stacking, multi-folder selection and yielding metadata. GPU cases run locally; hosted CI runs the hardware-independent protocol, CLI, packaging and Lua cases.

The [package workflow](../../docs/build-and-delivery.md#package-boundary) places the plug-in in the Mac app's `Contents/Resources` or beside `antitone.exe`. The plug-in resolves the executable from its own location before consulting saved preferences, so a checkout's settings cannot redirect a bundled copy. Use a disposable catalogue to check native Plug-in Manager navigation, launching, moved projects and import with each extracted package. The [editor guide](../../docs/editor.md#external-edit-sessions) explains document ownership and shared output.
