# Projects, identity and saved state

A project is a saved description of an accepted grade, not a copy of the RAW photographs or a cache of rendered pixels. Reopening it should restore the same processing choices without quietly estimating them again.

New projects and Save As use the `.antitone` extension; the document contents are JSON. Supported `.json` and `.antitone.json` projects remain openable, and Save updates them in place.

## Store sources in filmstrip order

Each registered source has a stable ID and owns its adjustment layers, composition and committed Dust repairs. The `sources` list is the filmstrip order. Sorting and dragging edit that list; there is no separate sort mode. Files store the IDs on existing records, not the counters for assigning new IDs. The open document owns the counters: they start above the largest retained ID per collection and stay live across Undo and Redo. Removing a photo deletes its source record; adding the RAW again registers a new source. Every source is an ordinary filmstrip photo; flat-field provenance is independent of this collection. [Selection/removal](editor.md#select-and-remove-roll-photos) is controlled by the editor.

Estimating a flat field stores its numeric map and reference filename, without importing the reference as a photo. Dmin is stored as RGB values and does not depend on reopening the photo from which it was picked. Paths locate external files — a path or stable ID is not proof of photographic capture identity.

## Save accepted choices, not working machinery

The project retains its input interpretation and stage-specific settings, Roll grading and adjustment layers, source IDs and locators, orientation/crop, committed repair instructions, accepted correction and Rendering settings — the choices that determine its processing. [Spatial metadata](spatial-metadata.md) is reused within the open document and regenerated on demand after reopening. Preparation does not dirty the project or enter undo history. Auto-crop saves applied crops. Analyze saves the accepted grade and calibration, not the sampling windows.

Each source can store its resolved [Digital starting exposure](processing.md#digital-starting-brightness) as `starting_ev`. Save omits a missing or non-finite EV, leaving metering to the next Digital acquisition after reopening. Zero is already resolved. Save preserves the finite EV, not the estimator's diagnostics. Metering does not dirty the grade or enter undo history. Only Digital positives use a recorded EV to construct a gain; a value outside the gain range fails that photo’s preview or export, not project Open or Film rendering.

It does not retain active/multi-selection, canvas navigation, source-inspection WB/exposure, picker selections, the midtone-lock toggle, tool drafts, GPU objects or caches. This distinction defines dirty state: accepted project changes are compared with the last successful Save/Open snapshot, and session-only [undo/redo](editor.md#undo-and-redo) preserves that baseline. Looking around, selecting a photo or cancelling a draft does not make a project modified; Auto-crop margin changes are drafts until Apply and never dirty project geometry. Export scope, filenames, format and target overrides belong to the export operation; the last destination folder is an application preference. Overriding the display target in Export leaves the project's Rendering target unchanged.

The `rendering` record stores the display target, coupled grain/image-MTF, independently enabled halation and the accepted colour treatments. Open and Save retain finite control values for inactive grain, halation and Film Noise Reduction even outside the corresponding active range. Activating an effect requires usable controls. Grain stores Size, image sigma, Amount and Colour; the shared enable and ratio-preserving Size adjustment keep image response and grain coordinated. Presets populate these values without a saved preset identity. The UI derives an exact match or shows Custom.

## Save colour treatment choices

The optional imported `lut` and generated `look` execute in that order. An imported LUT retains its name, grid size, domain and RGB float32 samples (little-endian, zlib-compressed and base64-encoded). A moved or deleted `.cube` cannot affect the saved LUT. Both records preserve their labels as stored; the editor substitutes **Unnamed LUT** or **Unnamed Film & paper** for labels unsuitable for display.

The `look` record (Film & paper in the editor) saves a fallback name and an explicit model. Photochemical stores a paper and optional negative; without a negative it prints directly from the positive. Frontier stores a scanner variant and optional colour negative; without one it uses Frontier's positive-input path. Open prepares the current catalogue treatment off the UI thread, reusing a compatible bake when available. Model updates can change the appearance without changing the saved selection. An unavailable treatment stays in the project; the editor warns and previews without it. Display export requires choosing an available treatment or resetting the section. Scene-linear export bypasses both colour treatments.

Baked Film & paper samples, preparation failures, the imported-LUT session list and GPU resources are working data. Preparing saved materials does not dirty the project or enter history. [Standalone diagnostic LUTs](../crates/core/src/looks/storage.rs) keep upstream attribution alongside their samples; the [bake cache](../crates/core/src/looks/cache.rs) keys numeric results by model, provider revision, generator and grid.

## Source-owned adjustment layers

The format stores each source's ordered adjustment layers with global, linear or radial coverage. New photos start with one ordinary global layer; an empty stack is valid. The [layer collection](../crates/core/src/project/adjustment_layers.rs) preserves unique, nonzero IDs through renaming and reordering. It checks IDs, mask geometry and controls when reading the array; edits check only the changed adjustment before storing it. Processing snapshots copy accepted adjustments in order. Names affect saved/dirty state, not pixels: a blank name is saved as entered and displayed as **Unnamed layer**.

## Source-owned Dust repairs

Each source retains its committed binary source-coordinate masks, repair IDs, provenance and donor offsets. The array records only committed repairs; deleting or clearing them does not recycle IDs within the open document. Removing the photo removes its repairs with the rest of the source record; undo restores them. Reimporting the same RAW creates a new source without the old repairs. Composition changes do not rewrite mask coordinates.

[Masks](../crates/core/src/dust_repair/mask.rs) hold nonempty, bounded, maximal row-major runs inside their declared rectangles. Authoring and Open establish those invariants; Save serializes the accepted runs as-is. Rendering checks mask and donor compatibility against the acquired RAW. Older builds that require disjoint masks cannot reopen a project saved with overlapping repairs. There is one project file without a document-wide size or repair-count budget; buffered I/O and same-directory failure-atomic writes retain destination safety.

Each repair stores one donor offset, shared by its components, for healing on the unrepaired, ungraded AP1 image. At a shared pixel the last successful repair in array order supplies the colour. Reopening heals deterministically from that offset and never searches; the best-effort donor search runs only when a repair mask is created or changed, and its result is stored. Evaluated pixels and GPU resources are never stored. Accepted repairs remain saveable before healing; strokes awaiting donor search are transient. Open restores accepted instructions lazily rather than healing every offscreen source before admission. Exports consume the accepted recipe independently of viewing history, and rendering readiness never changes dirty state.

## Source interpretation and identity

Negative requests unity WB; Digital uses the RAW's as-shot WB. The decoder supplies the applied gains and camera-to-AP1 matrix at acquisition. Preview and export share that development within the session; a cold reopen uses the current RAW metadata and decoder. Authored Roll and layer white balance remain part of the grade.

New projects start in Film negative, and Import preserves the selected mode and authored settings across batches. Both modes accept sources with independent camera models and matrices. A Film input stores its negative interpretation, roll-wide Noise Reduction and optional [flat-field correction](flat-field.md#save-the-accepted-result). Negative interpretation supplies one shared RGB film-base reference and the curve settings. Consistent capture conditions make those shared choices photographically useful; the user chooses which photos to grade together.

Switching stages accepts intent without reading RAWs or waiting for GPU resources. Switching to Digital requires confirmation when there are authored Film settings to discard, including an accepted correction. Shared grades, crops and repairs remain accepted. Each consumer acquires its captured photograph and interpretation; missing, corrupt or incompatible sources fail individually without rolling back the stage. Undo/Redo restores accepted settings and correction independently of source acquisition.

The current format is **schema 50**. The schema covers the structure and meaning of the saved settings, not the exact appearance produced by a particular build. There are no migrations; unsupported schemas and unknown fields reject. Open and Save validate record values and their relationships, including unique source IDs. Operations check their captured inputs rather than revalidating the document.

[Acquired development](../crates/source/src/development.rs) supplies the active rectangle and full raster dimensions, including embedded geometry correction. Preview and export bind crop, mask and repair coordinates to that raster. Edits that no longer fit fail at point of use; a decoder change can shift a source-coordinate edit even when it still fits. Cache identity uses acquired geometry, independently of project admission.

Already-applied capture WB stays with runtime decoder metadata. Lens/opcode fingerprints and fixed colour-space labels are not saved. [Calibration and inversion](processing.md#film-base-and-nominal-exposure) use measured film base and a derived exposure scale.

Registered RAWs are treated as immutable across sessions. Keep originals at their registered locators; caches reuse camera data by source locator and development. Missing or corrupt photos remain in the opened document with their IDs, paths, order and settings, even when every source is unavailable. Acquisition failures belong to those photos. Relinking UI is not implemented.

## Add photos

[Import](../crates/editor/src/editor/files.rs) adds paths and IDs in one undoable edit, ignoring duplicates without reading RAW headers. Adding photos leaves the active visit in place; an empty document selects its first photo through ordinary nonblocking loading. Unreadable photos keep their rows and report a failure when requested.

The first successful header read supplies initial orientation. It survives undo and redo of the import without adding an edit, and Save records known orientation, including identity. An explicit [Capture time sort](editor.md#select-and-remove-roll-photos) reads Exif `DateTimeOriginal` (camera-local time to the second) from RAW headers as needed. Capture times are reused within the session; Save records the resulting sequence, not the timestamps.

## Prepare before replacing

New installs an empty document directly. Open reads and validates project metadata privately, then replaces the document and resets its history and saved baseline. An unreadable or invalid project preserves the previous document and display, even after Discard. Successful replacement retires the old document and visit; physical workers retain their captured inputs through cleanup. The first photo uses the same nonblocking loader as later navigation. Its pixels, processing-domain checks and viewer resources do not gate metadata acceptance. Resource limits and renderability are checked by consumers; [architecture](architecture.md) explains worker ownership.

Save captures accepted choices and acquired facts, validates format and data integrity, then writes a same-directory temporary with no-clobber or explicit replacement semantics. It requires neither source services nor a GPU: device capacity and renderability do not limit the saved JSON. The document owns the write and accepts exactly its written baseline, preserving later edits. Save As rebases live and history locators only after success. A file-action caller independently awaits the result before continuing; retiring that caller does not cancel the document's write. New/Open/Close use Save/Discard/Cancel protection. [Control updates](editor.md#numeric-edits-own-their-input) are short accepted mutations; widget-private text and pending calculations remain outside the saved snapshot. This protects an existing file from ordinary operation failures, not every crash or power-loss scenario.

## Working on this area

[Project](../crates/core/src/project.rs) defines the saved records and validates them at the file boundary. [Source development](../crates/source/src/development.rs) binds a saved source to decoder facts for one acquisition. [Document](../crates/editor/src/editor/document.rs) and [file actions](../crates/editor/src/editor/files.rs) own staged editor transitions. [Preferences](../crates/editor/src/editor/preferences.rs) own separate UI persistence in `ui-preferences.json`. A recognized version restores usable settings independently and defaults or bounds just the unusable values. An unreadable or unsupported preferences file remains untouched, so older builds do not overwrite newer settings.

Exact serialization details belong to those types and [project tests](../crates/core/tests/project.rs), [repair persistence tests](../crates/core/tests/dust_project.rs), [source interpretation tests](../crates/core/tests/project/camera.rs), [film tests](../crates/core/tests/project/film.rs) and [correction tests](../crates/core/tests/flat_field_project.rs). Use [development checks](development.md#feature-specific-checks) before proposing recovery or source-identity changes.