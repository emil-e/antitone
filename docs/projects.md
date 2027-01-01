# Projects, identity and saved state

A project is a saved description of an accepted grade, not a copy of the RAW photographs or a cache of rendered pixels. Reopening it should restore the same processing choices without quietly estimating them again.

New projects and Save As use the `.antitone` extension; the document contents are JSON. Supported `.json` and `.antitone.json` projects remain openable, and Save updates them in place.

## Store photos in filmstrip order

A **photo** owns its **source**, orientation, crop, adjustment layers and committed repairs. The source defines the photographic input in [original coordinates](geometry.md#give-each-space-one-job). A **capture** is a physical RAW and its camera measurements. The project refers to it by path: `"source": {"kind": "capture", "path": "scans/01.dng"}`.

An [RGB source](../crates/core/src/project/source.rs) stores `"kind": "rgb"` and an `inputs` array of exactly three sources, in red, green and blue illumination order. The tree belongs to the photo. The first capture supplies a display name, capture time and initial orientation; every capture participates in path rebasing and overwrite protection. Builds that only recognize capture sources reject projects containing RGB sources.

[`Project.photos`](../crates/core/src/project.rs) lists photos in filmstrip order. Sorting and dragging change the order without changing any `PhotoId`. [Removing a photo](editor.md#select-and-remove-roll-photos) deletes its record; reimporting the RAW creates a new photo. Files store IDs, not counters. The open document starts each counter above the largest retained ID in its collection and keeps it live across Undo and Redo.

Estimating a flat field stores its numeric map and reference filename, without importing the reference as a photo. Dmin is stored as RGB values and does not depend on reopening the photo from which it was picked. Paths locate external files — a path or stable ID is not proof of photographic capture identity.

## Save accepted choices, not working machinery

The project retains its input mode and settings, photo IDs and file locators, per-photo adjustments and framing, committed repairs, the project grade and Rendering settings — the choices that determine its processing. [Spatial metadata](spatial-metadata.md) is reused within the open document and regenerated on demand after reopening. Preparation does not dirty the project or enter undo history. Auto-crop saves applied crops. Analyze saves the accepted grade and calibration, not the sampling windows.

A single-capture source stores the resolved [Digital starting exposure](processing.md#digital-starting-brightness) as `starting_ev` alongside `path`. Save omits a missing or non-finite EV, leaving metering to the next Digital acquisition after reopening. Zero is already resolved, including the fallback when no usable camera preview is available. Open restores the value to the photo’s registration, outside the editable grade. Save preserves the finite EV, not the estimator’s diagnostics. Only Digital positives use a recorded EV to construct a gain; a value outside the gain range fails that photo’s preview or export, not project Open or Film rendering.

It does not retain active/multi-selection, canvas navigation, source-inspection WB/exposure, picker selections, the midtone-lock toggle, tool drafts, GPU objects or caches. This distinction defines dirty state: accepted project changes are compared with the last successful Save/Open snapshot, and session-only [undo/redo](editor.md#undo-and-redo) preserves that baseline. Looking around, selecting a photo or cancelling a draft does not make a project modified; Auto-crop margin changes are drafts until Apply and never dirty project geometry. Export scope, filenames, format and target overrides belong to the export operation; the last destination folder is an application preference. Overriding the display target in Export leaves the project's Rendering target unchanged.

The `rendering` record stores the display target, coupled grain/image-MTF, independently enabled halation and the accepted colour treatments. Open and Save retain finite Film baseline exposure and white balance, Film Noise Reduction amounts, Grain Amount and Colour, and Halation strength as stored. Processing uses the nearest supported endpoint. A null value in one of these controls loads as zero (neutral, off or monochrome); Save writes zero for a non-finite value. The same null-to-neutral rule applies to each axis of photographic white balance and gamma balance. Film Noise Reduction stores Scale as a multiplier (1× is `scale: 1`). It must be finite and, when active, between 0.25 and 4. Inactive texture settings can retain finite values outside their active ranges.

[Grain](processing.md#film-texture) stores Size, image sigma, Amount and Colour, not a preset identity or the RGB calibration. The UI shows an exact preset match or Custom. Reopening preserves the authored lengths even when a preset changes, but uses the renderer’s current colour mixture. Builds that require image sigma ≥ 0.005% cannot open active grain saved below that limit.

## Save colour treatment choices

The optional imported `lut` and `reproduction` execute in that order. An imported LUT retains its name, grid size, domain and RGB float32 samples (little-endian, zlib-compressed and base64-encoded). A moved or deleted `.cube` cannot affect the saved LUT. The editor displays **Unnamed LUT** for an unsuitable label but preserves the original on Save.

The optional `reproduction` record identifies a process and its catalogue IDs. Both `colour_print` and `black_and_white_print` specify a paper; `frontier` specifies a variant. Each can include a simulated negative. Without one the process takes the positive directly. [Resolution](../crates/core/src/colour_treatments/reproduction.rs) looks up IDs only within the selected process and derives the display name from the catalogue.

Open restores the selection. [Photographic calculations](colour-and-output.md#colour-treatments-precede-output-rendering) prepare it on demand, so model updates can change the appearance without changing the project. An unavailable treatment stays selected. The editor can warn and preview without it, but export in any format requires replacing or disabling it.

Baked reproduction samples, preparation failures, the imported-LUT session list and GPU resources are working data. Preparing a saved reproduction does not dirty the project or enter history. [Standalone diagnostic LUTs](../crates/core/src/colour_treatments/storage.rs) identify uniform or smooth RGB coordinates alongside their samples and attribution; the [bake cache](../crates/core/src/colour_treatments/cache.rs) keys numeric results by process and parameters, provider revision, generator, coordinate contract and grid.

## Photo-owned adjustment layers

The project and each adjustment layer store the same [grade settings](../crates/core/src/grade.rs): exposure, white balance, tone and saturation. Save omits the top-level `grade` only at its exact defaults. A custom pivot survives even when contrast is neutral.

Each photo owns its ordered adjustment layers with global, linear or radial coverage. New photos start with one ordinary global layer; an empty stack is valid. The [layer collection](../crates/core/src/project/adjustment_layers.rs) preserves unique, nonzero IDs through renaming and reordering. It checks IDs, mask geometry and controls when reading the array; edits check only the changed adjustment before storing it. Processing snapshots copy accepted adjustments in order. Names affect saved/dirty state, not pixels: a blank name is saved as entered and displayed as **Unnamed layer**.

## Photo-owned repairs

Each photo retains its committed binary source-coordinate masks, repair IDs, provenance and donor offsets. The array records only committed repairs; deleting or clearing them does not recycle IDs within the open document. Removing the photo removes its repairs with the rest of its record; undo restores them. Reimporting the same RAW creates a new photo without the old repairs. Composition changes do not rewrite mask coordinates.

[Masks](../crates/core/src/repair/mask.rs) hold nonempty, bounded, maximal row-major runs inside their declared rectangles. Authoring and Open establish those invariants; Save serializes the accepted runs as-is. Rendering checks mask and donor compatibility against the acquired RAW. Older builds that require disjoint masks cannot reopen a project saved with overlapping repairs. There is one project file without a document-wide size or repair-count budget; buffered I/O and same-directory failure-atomic writes retain destination safety.

Each repair stores one donor offset, shared by its components, for healing on the unrepaired, ungraded AP1 image. At a shared pixel the last successful repair in array order supplies the colour. Reopening heals deterministically from that offset and never searches; the best-effort donor search runs only when a repair mask is created or changed, and its result is stored. Evaluated pixels and GPU resources are never stored. Accepted repairs remain saveable before healing; strokes awaiting donor search are transient. Open restores accepted instructions lazily rather than healing every offscreen photo before admission. Exports consume the accepted recipe independently of viewing history, and rendering readiness never changes dirty state.

## Source interpretation and identity

Film and Digital interpret the same [constructed source](processing.md#one-complete-image-recipe). For an RGB source, Digital starts at 0 EV and leaves any individual capture EVs intact. For a single RAW, both interpretations start from unbalanced camera light. [Camera transforms](../crates/capture/src/camera_basis.rs) map that light into AP1. [Negative inversion](processing.md#film-base-and-nominal-exposure) uses the unity basis and measured film base. A Digital positive needs the as-shot transform and the photo’s starting exposure. A missing capture white can block Digital rendering without preventing Film processing. Film baseline, layer and project white balance remain authored settings.

New projects start in Film negative, Colour, with white scan light at 6500 K. Import preserves the chosen settings across batches. Film shares the scan light, orientation and optional [flat-field correction](flat-field.md#save-the-accepted-result), negative interpretation, photographic baseline and noise reduction across the roll.

The negative stores one optional RGB film base, a characteristic (gamma, toe and shoulder) and the material. Only Colour stores gamma balance. Changing material resets the characteristic and relative balance, keeping the base and other Film settings. B&W retains scan light, baseline WB and chroma noise reduction without applying them. Changing the light preserves the calibration. [Analyze](roll-analysis.md) supplies editable values, not ongoing dependencies.

An unusable base leaves the project openable for Source inspection and remeasurement. Save represents a non-finite base as unmeasured.

[Switching stages](editor.md#input-stage-changes) preserves Photo and Project grades, individual photo orientations, crops and repairs. Switching to Digital requires confirmation when there are authored Film settings to discard, including scan orientation or an accepted correction. Undo/Redo restores accepted settings and correction independently of capture acquisition.

The current format is **schema 56**. The schema covers the structure and meaning of the saved settings, not the exact appearance produced by a particular build. There are no migrations; unsupported schemas and unknown fields reject. Open and Save validate record values and their relationships, including unique photo IDs. Operations check their captured inputs rather than revalidating the document.

[CaptureInfo](../crates/capture/src/info.rs) supplies the unoriented frame after embedded geometry correction and the available camera transforms. These are runtime facts, derived again from the RAW on a cold reopen. Preview and export bind crops, masks and repairs to the [original grid](geometry.md#give-each-space-one-job), preserving the frame’s offset from the active-area origin. A decoder change can shift an edit even when it still fits; incompatible edits fail at point of use.

Registered RAWs are treated as immutable across sessions. Keep originals at their registered locators. [CaptureKey](../crates/capture/src/key.rs) compares file identity and `CaptureInfo`, independently of interpretation, photo ID and edits. Photos retain their IDs, sources, order and settings even if every RAW is missing or corrupt. Acquisition failures belong to the affected photos. Relinking UI is not implemented.

## Add photos

[Import](../crates/editor/src/editor/files.rs) creates a photo for each new path in one undoable edit. It checks paths against the capture references in the project without reading RAW headers. Adding photos leaves the active visit in place; an empty document selects its first photo through ordinary nonblocking loading. An import that cannot add the batch shows an acknowledgement dialog. Unreadable photos keep their rows and report a failure when requested.

Each [registration](../crates/editor/src/editor/document.rs) shares one set of [discovered facts](../crates/core/src/photo_acquisition/facts.rs) across edits, stages, Undo and Redo. Inspection binds `CaptureInfo` and the available capture orientation. An explicit photo orientation, including identity, takes precedence. Digital acquisition resolves a missing starting exposure separately. A shared capture or proxy does not transfer another registration’s exposure. Inspecting a flat-field reference can warm the cache without initializing the photograph.

An explicit [Capture time sort](editor.md#select-and-remove-roll-photos) reads Exif `DateTimeOriginal` (camera-local time to the second) from RAW headers as needed. Capture times are reused within the session; Save records the resulting sequence, not the timestamps.

## Prepare before replacing

New installs an empty document directly. Open reads and validates project metadata privately, then replaces the document and resets its history and saved baseline. An unreadable or invalid project preserves the previous document and display, even after Discard. An acknowledgement dialog explains the rejection and offers diagnostic details. Successful replacement retires the old document and visit; physical workers retain their captured inputs through cleanup. The first photo uses the same nonblocking loader as later navigation. Its pixels, processing-domain checks and viewer resources do not gate metadata acceptance. Resource limits and renderability are checked by consumers; [architecture](architecture.md) explains worker ownership.

Save freezes accepted choices and any known photo orientation and starting exposure at dispatch. Later discoveries stay with the live registration for the next Save. The writer validates the snapshot and writes a same-directory temporary with no-clobber or explicit replacement semantics. It requires neither capture services nor a GPU: device capacity and renderability do not limit the saved JSON. [Editing](../crates/editor/src/editor/editing/session/files.rs) accepts exactly the written baseline, preserving later edits. Save As rebases relative capture paths across accepted, working and history versions, including removed photos reachable through Undo. A file-action caller independently awaits the result before continuing; retiring that caller does not cancel the document's write. New/Open/Close use Save/Discard/Cancel protection. [Live control edits](editor.md#numeric-edits-own-their-input) block Save. Widget-private text and pending calculations stay outside the saved snapshot. This protects an existing file from ordinary operation failures, not every crash or power-loss scenario.

## Working on this area

[Project](../crates/core/src/project.rs) defines the saved records and validates them at the file boundary. [Photographic acquisition](../crates/core/src/photo_acquisition/native.rs) resolves a registration’s source and Digital reference on demand. [Document](../crates/editor/src/editor/document.rs) and [file actions](../crates/editor/src/editor/files.rs) own staged editor transitions. [Preferences](../crates/editor/src/editor/preferences.rs) own separate UI persistence in `ui-preferences.json`. A recognized version restores usable settings independently and defaults or bounds just the unusable values. An unreadable or unsupported preferences file remains untouched, so older builds do not overwrite newer settings.

Exact serialization details belong to those types and [project tests](../crates/core/tests/project.rs), [repair persistence tests](../crates/core/tests/repair_project.rs), [source interpretation tests](../crates/core/tests/project/camera.rs), [film tests](../crates/core/tests/project/film.rs) and [correction tests](../crates/core/tests/flat_field_project.rs). Use [development checks](development.md#feature-specific-checks) before proposing recovery or capture-identity changes.