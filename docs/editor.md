# Editor state and interaction

The editor connects photographic settings, image tools and asynchronous work. Its central rule is simple: **a view may be temporary, but accepted photographic state must remain coherent**.

Conversion selects the input mode and presents Film setup. Photo combines Layers with grading controls for the selected layer. Project grades every photograph after its layers. Rendering owns Film texture, LUT, Reproduction and the [preview target](colour-and-output.md#render-for-a-declared-target). The tabs change available controls, not the image's processing. [Architecture](architecture.md) describes how these scopes are owned and disposed.

The editor uses a neutral dark workspace with amber identity and active-state accents. The application header carries the noninteractive film-edge wordmark. The native title bar shows the project name and unsaved state. [Branding assets](../assets/branding/README.md) explain the artwork and regeneration.

## Application menus and settings

macOS uses AppKit menus; Windows places the menu bar inside the window and puts application commands under File. File → **Add Scans…** adds camera RAW source references without moving or modifying originals; Export belongs under File. Settings and About open focused in-editor panels. **Help → Antitone User Guide** opens the [user guide](../guide/README.md) on GitHub in the default browser. Settings adjusts or resets the [cache limits](#retention-settings-and-pressure) across projects.

The [shared menu model](../crates/editor/src/platform/menu.rs) supplies actions, grouping and shortcuts to native and egui presentation; the [host](../crates/editor/src/platform/host.rs) owns native menu lifetime and forwards activations through winit's event-loop proxy, restoring a minimized editor so panels do not open invisibly. The editor revalidates menu activations against their input, decision and operation constraints; an active tool alone does not prevent activating another. Text-targeting Edit actions receive pending input before focus changes. File actions capture accepted values; unfinished numeric text stays with its widget. The egui fallback uses the same commands and state when native menus are not installed.

The [Windows host's menu hook](../crates/editor/src/platform/menu/windows.rs) translates Control-based accelerators against the attached menu before winit dispatches keyboard input. Translated shortcuts follow the same path as menu clicks. Unmodified shortcuts stay with the editor so focused controls and popups can handle typing first.

The [application panel host](../crates/editor/src/editor/panels.rs) owns the active modal's input reservation. On a plain launch, [Welcome](../crates/editor/src/editor/welcome.rs) takes the place of the photo workspace without reserving input. Its buttons, menus and shortcuts enter the same [file workflows](../crates/editor/src/editor/files.rs). Recent projects pass a path to Open without a picker.

### Native quit negotiation

Dock and system Quit enter the same unsaved-change guard as menu Quit: the editor reports live close continuations, and reserved input or an active edit preview declines the request without accepting or discarding anything. The [termination bridge](../crates/editor/src/platform/termination.rs) uses AppKit's deferred decision — winit owns its delegate, so the bridge adds only the missing optional decision method — and coalesces repeated termination requests while a decision is pending.

## Accepted state and drafts

[Editing](../crates/editor/src/editor/editing/session.rs) exposes two views of a document. Read the **accepted** version for history, dirty checks, saving and export. Read the **effective** version for controls and rendering: it includes the live edit’s latest successful update. Both are immutable snapshots. A tool’s private proposal belongs to neither.

Acquiring a project edit starts from accepted values and revokes the previous edit, including any preview. Each successful update previews a working version. Commit publishes it with history; dropping the edit withdraws its preview. A superseded edit cannot commit, even if its successor is abandoned.

[LUT selection](#colour-selection-prepares-before-acceptance) and [Capture time sorting](#select-and-remove-roll-photos) hold ordinary project edits without previewing changes while they wait. Both leave the workspace usable, with Cancel in the footer. Starting another edit, even an unrelated one, or applying Undo or Redo supersedes the pending result.

A photo edit’s weak `PhotoTarget` identifies its source for history and expires with the view. A retained draft then loses both preview and commit rights, even after returning to the same photo. Conversion, Project and Rendering edits belong to the document. Features validate their inputs and targets before committing. Film baseline and layer edits remain available even when calibration or rendering is unavailable.

Crop, dragged picker rectangles and reference areas are drafts until Apply. Accepted state changes only after validation. Cancel discards the draft. Changing inspector tabs preserves these drafts; browsing to another photo retires photo-owned drafts without accepting them. Local gradients accept a validated release. Save/Save As captures the accepted project; Export captures accepted edits on confirmation. Private drafts and pending searches do not participate in capture or unsaved-change decisions. New/Open/Close/Quit protect accepted changes through Save/Discard/Cancel; successful departure retires unfinished proposals without applying them. Cancelled transitions and failed Open preserve surviving owners, subject to ordinary pointer interruption. Later accepted edits remain live without rewriting the written baseline or frozen export request.

The [measurement picker](../crates/editor/src/editor/picking.rs) takes the canvas immediately and shares the visit’s PhotoView, navigation and [source inspection](#source-inspection-is-a-view). Click to submit a patch on release, or drag a rectangle and choose Apply. Cancelling or replacing the open picker returns `None`. Submission dismisses the tool and delivers coverage to the caller. Opening another tool then leaves that measurement alone.

Dmin, Gamma Balance and both [white balance](../crates/editor/src/editor/white_balance.rs) pickers acquire an edit at patch submission, before the task resumes. Each runs a cancellable [measurement](../crates/editor/src/editor/measurement.rs) on original samples at its processing stage. A later edit or history restore supersedes the result without having to cancel the worker. Restarting a workflow replaces its task; leaving the visit retires all four.

The right end of the viewer bar holds the photo toolbar: individual orientation, Crop, [Repair](../crates/editor/src/editor/repair.rs) and [Find dust](../crates/editor/src/editor/find_dust.rs). The active tool drawer sits above the tabs. The host reveals the drawer on entry; its body then scrolls with the tabs and stage controls. The header stays below the fixed scopes and keeps warnings and actions visible. Clicking an active Crop or Auto-crop launcher cancels its draft; opening Crop, Auto-crop, Repair or Find dust cancels gradient interaction without changing layer selection or accepted grades. Central activation replaces the unfinished interaction without accepting its draft. Interactive tools can be replaced; working modals reserve the interaction until completion or cancellation acknowledgement. [Manual Analyze](roll-analysis.md#1-choose-what-to-sample) keeps a single roll-wide picture selection across visits.

The document and visit share one active tool through [ToolHost](../crates/editor/src/editor/tool/host.rs). Crop, Repair, Find dust, measurement picking and mask editing are visit-bound, so browsing ends their interactions. Batch Auto-crop, Analyze and [reference setup](flat-field.md#choose-the-illuminated-support) belong to the document. Analyze and batch Auto-crop keep proposals across visits but reset current-photo navigation and gestures on departure.

A feature can keep a weak `Tools` handle. A successful installation returns an `Installation` that reports whether that interaction is active and can dismiss it alone. Abandoning a picker, for example, cannot close its successor. Dispatch keeps the receiver alive until the call returns, but dismissal, replacement and owner departure take effect immediately without synthesizing a button action.

The [workspace](../crates/editor/src/editor/workspace/tools.rs) uses the tool’s declared actions for both buttons and shortcuts. Enter invokes an enabled confirmation or Done; Escape invokes Cancel or the sole Done action. A tool can consume a key first for a specific interaction.

The [editor](../crates/editor/src/editor/canvas.rs) handles bar commands and gives the active tool a Canvas. The tool chooses source or photograph controls, lays out and paints the surface, and can supply filmstrip framing and warnings. Ordinary grading, layer and Rendering controls remain available alongside tools; working modals reserve input. Starting an input-stage or orientation command waits until the tool ends. Apply commits geometry; Cancel discards the draft without undoing previously accepted grading. Rendering follows effective image demand.

For each pass, [Canvas](../crates/editor/src/canvas.rs) carries the egui surface, input response and display destination: the effective output target and the transform from linear sRGB to the window’s compositing space. The caller supplies a composition and a [viewport](../crates/editor/src/viewport.rs) that remembers zoom and position. Layout applies pending zoom commands. `navigate` combines explicit navigation (scroll, pinch, Space-drag and middle-button drag) with ordinary primary clicks and drags. Call `navigate_explicit` alone to handle primary input yourself, or delegate unhandled clicks and drags to `navigate_primary`. Each returns the updated layout and whether a pan owns the drag, leaving egui’s response intact. Repair resizes its brush before navigation and handles strokes afterward. Crop supplies its own layout calculation and skips navigation during a drag. Fit targets the chosen viewport: Crop and batch Auto-crop keep private viewports, while Repair and measurement picks share normal photo navigation.

[Area gestures](../crates/editor/src/editor/canvas/area.rs) give measurement picking, reference setup and Analyze the same drag capture and cursor behavior. Each tool chooses where the drag can start and what to do with the proposed area. Crop and Auto-crop share [outline and handle geometry](../crates/editor/src/editor/canvas/outline.rs); Auto-crop also accepts drags along the full edge.

Crop continuously centers the frame during handle resizing, retaining screen-space pan and physical magnification. Pointer motion accounts for both moving screen edges so the grabbed handle follows the cursor, subject to source coverage, aspect constraints and pixel rounding. Fit crop is explicit. Option/Alt resizes around the crop center; Shift temporarily preserves the gesture-start aspect, and both combine.

### Input-stage changes

The [workspace](../crates/editor/src/editor/workspace.rs) puts the input selector in **Conversion** and shows the document’s [Negative panel](../crates/editor/src/editor/conversion_ui.rs) beneath it for **Film negative**. **Digital** hides the panel without losing its midtone pin preference. The panel borrows the current visit’s [pickers](../crates/editor/src/editor/conversion_ui/picks.rs). Analyze, Auto-crop, Auto-orient and Flat-field own their workflows independently of the panel.

The workspace [confirms the switch](../crates/editor/src/editor/input_mode.rs) before discarding authored Film settings. Acceptance records one edit and replaces the visit immediately, retiring tools and pending measurements and resetting zoom and Layers. Undo restores the Film settings. Neither transition waits for pixels.

Film and Digital [interpret the same camera light](projects.md#source-interpretation-and-identity). For the same photo and file, the [new visit](../crates/editor/src/editor/source.rs) takes over the pending request or live capture, even with zero optional retention. Digital resolves any missing starting exposure before reporting the photo ready. Acquisition failures leave the stage change intact.

Within Film, changing [material or scan light](../crates/editor/src/editor/conversion_ui/film.rs) preserves the visit, Dmin, scan geometry, flat-field correction and exposure. An open picker stays with the visit. Gamma Balance and Film white balance require Colour when the patch is submitted. Switching between **Colour** and **B&W** resets gamma, toe, shoulder and gamma balance to the material defaults in one edit. B&W leaves the saved scan light, Film white balance and chroma noise reduction inactive. Photo and Project grading remain independent.

For Colour, **Scan light** selects White light with a temperature in kelvin or Narrowband RGB. Changing the light preserves the manual calibration. **Calibration** groups **Analyze roll…**, **Set picture area for roll**, the film-base pick and Gamma. Colour adds Gamma Balance, its picker and the midtone pin. The Calibration header reset clears Dmin and restores the material’s gamma controls; **Toe & shoulder** has its own reset. **Scan geometry** groups manual scan orientation above **Auto-orient roll** and **Auto-crop roll…**.

### Gamma colour pivot

**Hold midtone colour** is on by default for calibrated colour negatives. The pin toggles [fixed-grey compensation](processing.md#gamma-colour-pivot) for manual Gamma and Gamma Balance edits without changing the grade or history. Each preview uses the gesture’s starting values. The control commits the adjustment and Film white balance together, so Undo and Redo restore the exact pair.

### Auto-orient roll applies Photo turns directly

**Auto-orient roll** uses [shared photo analysis](roll-analysis.md#4-set-shared-photographic-wb) to turn Film photos upright across the whole roll. It edits individual Photo orientations, never Scan orientation or mirrors. The command acquires one edit before preparing picture regions. Browsing and opening another tool leave it running; another edit or history restore supersedes the whole command. It skips photos without usable turns and applies the rest in one **Undo Auto Orient** entry unless a confirmed Open or Close is pending.

### Auto-crop is an explicit accepted edit

The Crop tool's **Auto-crop** button requests a crop and straightening suggestion for the current photo. The [manual Crop tool](../crates/editor/src/editor/crop_editor.rs) owns the request and uses the result to seed its draft for refinement. Ending Crop retires the request; only Apply accepts the crop. Conversion's **Auto-crop roll** proposes crops for the whole roll, independently of browsing or selection. Batch Auto-crop also works on a captured selection, including one photo.

[Shared preparation](spatial-metadata.md) can infer nominal picture bounds from credible edges and common dimensions. Missing film alone does not veto that frame; unresolved geometry or conflicting picture evidence abstains and keeps previous crops. Photos that merely fall outside the captured selection are not failures; abstentions carry a warning cue with their specific reason. [Geometry](geometry.md#automatic-framing-consumes-measurements-not-sampling-support) explains the evidence boundary and inward margin.

The document’s [Auto-crop component](../crates/editor/src/editor/auto_crop.rs) installs its own review through a weak tool handle and tracks the receipt. Manual Crop gets a suggestion handle that can read the photograph and request regions without installing another tool. Both entry points start at a 0.5% inward margin. The review keeps its proposals and adjusted margin across browsing, resetting its viewport and drag for each visit. Cancelling abandons its wait for regions but leaves shared preparation running.

Margin changes leave accepted crops and dirty state untouched. The filmstrip reuses validated framing evidence across paints. Apply checks live inputs again and records all proposed crops as one edit, preserving intervening grades. A stale target rejects the batch and leaves the review open.

### Repair and Find dust

**Find dust** detects and reviews candidate locations on one calibrated film negative. Sensitivity filters a stable set of scored locations, including previously unchecked ones. Outlines mark suspected dust locations, not healing footprints. Click an outline to reveal its patch without moving the canvas; Option-click (Alt-click on Windows) also unchecks it. Recheck it in the list to include it again. Select a patch to inspect at 100%, or hold H to hide the outlines. **Create repairs** searches for donors for checked, visible suggestions and creates accepted repairs; one undo removes the batch. Each created repair can then be edited with **Repair**. The [review](../crates/editor/src/editor/find_dust/standalone.rs) shares navigation with the visit’s PhotoView.

The [Find dust detector](../crates/dust-detection/src/search.rs) uses the capture, framing and existing repair masks to nominate locations in uninverted AP1 and fit masks in camera RGB, independently of flat-field correction and positive rendering. The review retains the capture for patches and donor search.

[Review patches](../crates/editor/src/editor/find_dust/patches.rs) use the recipe captured on opening. They start from the [graded positive](processing.md#input-and-grading-have-separate-contracts), including correction, repairs and noise reduction, but omit image MTF, halation and grain to keep specks visible. Each patch normalizes exposure from the local median luminance before colour treatments and sRGB display rendering. The canvas keeps the authored exposure.

**Create repairs** acquires one photo edit before donor search, using the interpretation and correction accepted at confirmation. Grading during review survives. A later edit supersedes the batch. Cancelling donor search keeps the selection; cancelling detection closes the review.

**Repair** is direct canvas work for film or digital photos, not a per-repair Apply/Cancel transaction. The tool shares the visit’s PhotoView for navigation and uses Editing to validate and accept changes. Its private mask/donor drafts and search feedback end on photo departure; the selected repair is document-owned and persists across visits. An unmodified click or stroke on free image content creates a source-pixel mask; release starts its donor search. Clicking an existing mask or its outline selects the repair and focuses the canvas. Shift adds to the mask, Option removes from it, and Delete/Backspace deletes the selected repair while the canvas has focus. Dragging a donor adjusts its stored offset; ordinary wheel input resizes the brush while Cmd/Ctrl-wheel zooms.

Mask admission is based on marked pixels and a bounded processing area, not a fixed side length. If a held stroke exceeds the budget, the draft and brush turn red and release discards the whole rejected stroke, preserving existing repairs rather than committing a truncated prefix.

Donor search for Find dust and Repair reads the image graph's original-grid **unrepaired neutral AP1** tap: correction and input interpretation are upstream; Film baseline, layer grading and emulation are downstream. Rendering uses that same tap for the [healing stage](../crates/core/src/photographic/stages/healing.rs), with common evaluation supplying inputs and managing reuse. Each repair stores one donor offset shared by its components. Healing is deterministic from that offset, and reopening never searches. Calculation identity follows neutral inputs and repair instructions, independently of downstream grading and viewport demand.

A released manual mask stays pending while a best-effort search finds a donor or rejects an impossible placement. Only a completed choice becomes accepted and undoable; its donor remains adjustable even if healing fails. Each search edits the current project when ready, provided its neutral inputs and repair target still match. Independent strokes can finish in either order, and Undo/Redo can proceed while they run. Visit departure retires unfinished strokes and searches through [scoped cancellation](architecture.md#cooperative-cancellation).

Accepted repair instructions participate in ordinary [project saving and dirty protection](projects.md#source-owned-repairs). Rendering captures effective mask/donor instructions without retaining either interaction. Failed healing leaves the underlying pixels unchanged in previews and exports, preserving the accepted repair for later editing. Repair queries the same healing calculations and marks failed outlines in the error colour. Closing or replacing it retires its feedback queries while the photo's rendering demand remains intact. Export consumes the accepted set, including before the photo has been viewed.

## Colour selection prepares before acceptance

Each document owns a [Rendering panel](../crates/editor/src/editor/rendering_ui.rs) with **Film texture**, **LUT**, **Reproduction** and **Target**. Film texture groups coupled image-MTF/grain and separate halation. Its presets apply starting values while preserving enablement; edited values display Custom rather than retaining a preset identity.

[Reproduction](../crates/editor/src/editor/treatments/reproduction.rs) starts at **Process: None**. Selecting a process applies a complete configuration: Colour print starts with Portra Endura, Black & white print with Ilford Multigrade RC Deluxe, and Frontier with Standard. The controls offer only that process's parameters. Switching between Colour print and Frontier carries over the simulated colour negative; switching to or from Black & white print clears it. **Simulated negative: None** uses the positive directly, independently of source inversion.

Each Reproduction choice is an immediate undoable edit. [Rendering](colour-and-output.md#colour-treatments-precede-output-rendering) prepares the captured selection; failure leaves the edit intact.

When the user [selects a library LUT](../crates/editor/src/editor/treatments/lut.rs) or the chooser returns a file, the panel replaces any pending request and acquires an edit. The [preparation task](../crates/editor/src/editor/treatments.rs) then validates the LUT against device limits and can apply it even while the panel is hidden. Cancelling the chooser leaves the previous request running.

Stock/media names retain upstream attribution. Imported names remain as saved. The session comparison list collects LUTs from successful imports and opened documents. Identical numeric payloads share an entry. [Project storage](projects.md#save-colour-treatment-choices) preserves imported LUTs and the reproduction settings independently of this list.

## Undo and redo

The Edit menu and Cmd–Z / Shift–Cmd–Z traverse one chronological history for the whole project. All four inspector tabs share it, including calibration, correction, accepted Analyze results and project-only photo removal. Navigation itself is not recorded; undoing a Photo edit activates its photo.

A continuous gesture is one action; numeric text commits, resets and commands are separate actions. Undo/Redo restores the retained accepted project version and advances history synchronously, without revalidation or resource preparation. An active edit preview or document import blocks history commands. Acquiring a project edit without previewing it leaves history available. The visit survives while the selected photo, file and input stage stay the same, even if loading failed. A change to any of these retires the visit and its tool drafts. Document tools follow their own input lifetimes. Features validate retained targets before acceptance. Unapplied draft gestures are not history entries. Cancelled, rejected and unchanged edits add no entries; new accepted edits discard redo. The implementation retains up to 100 actions in memory through shared immutable project versions — not RAW pixels or rendered images. History is neither stored in the project file nor restored on relaunch.

## Numeric edits own their input

A displayed number is not necessarily a rounded stored value. Controls preserve precise values while the user reads or redraws them; only a deliberate edit may change processing. Slider, numeric drag and wheel gestures preview one working edit. The control commits when it receives release, even without a final change. Escape, window focus loss or disappearance discards the preview, including when the control is hidden in the release pass. Continuing the same press cannot restart it.

Enter or Tab confirms numeric text. Clicking elsewhere or pressing Escape discards it. A tool’s Apply button uses the previewed value, not unconfirmed text. Escape cancels text editing before it can cancel an image tool.

Colour wheels drag relative to the accepted value; holding Shift gives ten-times finer motion without a jump when Shift changes. Popovers, numeric controls and toolbar gestures own input ahead of the canvas, so one action cannot also pan, pick or apply a draft.

## Dialogs return answers to their workflows

Notifications and decisions use one [dialog host](../crates/editor/src/editor/dialogs.rs). Features submit presentation and await a typed answer when their continuation needs one. Captured targets and subsequent actions stay in the feature's async workflow, retained by its document or photo visit. The host presents one dialog at a time until an explicit user answer; later submissions wait. Dropping a response waiter or succeeding on a later attempt does not erase an unread dialog.

A decision asks permission before changing or replacing something; a failure explains why an attempt did not complete. [Notice presentation](../crates/editor/src/editor/ui/feedback.rs) supplies named severity, glyph, restrained colour and expandable diagnostic Details. Required choices are not labelled operation failures. Automatic Analyze asks before replacing existing Photo edits; manual Analyze shows that warning beside the action that confirms the selection. Failed project opens and failed import batches require acknowledgement; failures loading individual photos and Analyze sampling failures remain passive.

## Working feedback follows what remains usable

Working feedback answers two questions: **what is happening, and what can I still do?** It is neutral activity, not a warning or a request for approval; its prominence comes from the operation's actual input restrictions.

| Work | Presentation and retained use |
| --- | --- |
| RAW import, project Open/Save, correction estimation/validation | A centred working modal after a brief delay; the transaction already blocks the workspace |
| Export | A delayed working modal with finished-photo counts and Cancel; workspace, inspection and application panels stay blocked until completion or cancellation acknowledgement |
| Selected RAW preparation, including the first photo after Open | Nonblocking progressive display; cached previews remain usable while precise inputs prepare |
| Reference preparation, picker measurement | A delayed working modal; quick measurements complete without showing a dialog |
| Shared region preparation and running Analyze | A delayed working modal with counted or indeterminate progress and Cancel |
| Auto Orient, capture-time sort, colour treatment preparation | Non-modal footer activity; browsing and editing remain available |
| Thumbnails, camera previews, scopes | In-place image/card/scope feedback |

New installs an empty document without resource preparation. Input-stage acceptance is synchronous after any confirmation. History restores accepted choices immediately; source and correction consumers prepare asynchronously afterward, with failures local to those consumers. Selected-photo preparation remains nonblocking. Opening accepts [project metadata](projects.md#prepare-before-replacing) before loading photos; correction-resource failures appear in the [flat-field section](flat-field.md#save-the-accepted-result). Active edit previews and reserved workspace input disable Save/Export; blocked requests are not replayed. Modal input reservations leave image requests, evaluation and presentation running. Save's document-owned write retains its input restriction without retiring photo work. Its caller awaits the write's result separately for Save/Discard/Cancel continuation. [Projects](projects.md#prepare-before-replacing) owns persistence validation and publication. Shared region preparation owns its feedback independently of the tools awaiting its result.

[Activities](../crates/editor/src/editor/activity.rs) are scoped handles carrying status, progress and cancellation feedback. Their owners retain them through completion or cancellation acknowledgement; destruction removes the feedback. Worker reporters and UI snapshots observe weakly.

[Workspace input](../crates/editor/src/editor/workspace_input.rs) observes scoped reservations held by modal activities, queued dialogs, Export forms, application panels and guarded file continuations. Each owner reserves input immediately and releases only its own reservation on destruction, independently of feedback delay. Workspace commands consult this shared authority rather than enumerating modal features. A modal's own controls route separately; input reservation neither grants edit authority nor prevents captured resource work from completing.

Escape invokes the active modal activity’s Cancel action, even before progress appears. [Modal progress](../crates/editor/src/editor/ui/progress.rs) replaces counts and the Cancel button with cancelling text until acknowledgement. The [workspace footer](../crates/editor/src/editor/ui/footer.rs) keeps ordinary status or a preview failure on the left and non-modal activity on the right. The spinner and optional count fit a fixed-height row; text truncates before the Cancel × loses its space. During cancellation, the spinner and cancelling text stay visible and × stays in place, disabled, until the owner acknowledges. Modal activities take precedence over footer activity; within either class the newest live activity is shown.

## Export photographs

File → **Export…** captures Selected photos or All photos in the displayed filmstrip order on confirmation. Choose an existing destination folder and a file format. JPEG and TIFF offer sRGB or Display P3. TIFF also offers the Rec.2020 PQ presets and defaults to the project's Rendering target. JPEG uses 8-bit RGB and adjustable quality; TIFF uses 16-bit RGB and lossless Deflate. EXR writes scene-linear AP0 in half or full float. [Colour and output](colour-and-output.md#render-and-encode-a-file) explains what each target renders.

Filenames use the source stem with an optional suffix. Keep both is the non-destructive default, Skip leaves existing files alone, and Replace requires explicit batch confirmation. The last accepted folder is an application preference. Export choices and target overrides do not edit the project or dirty state.

The [export action](../crates/editor/src/editor/export.rs) uses [shared photographic output](../crates/editor/src/editor/output.rs) to capture the accepted project version and requested photos. It binds that version to each photo’s [discovered facts](projects.md#add-photos) as it acquires the full-resolution inputs, without visiting the photo. Acquisition and execution validate each photo's actual interpretation, correction, numerical domain and resources for the selected target; unrelated photos do not participate in rendering admission. Cancel stops subsequent work and may stop the current photo at existing safe checkpoints; an in-flight native/encoder call can finish before acknowledgement. The modal stays open until cancellation is acknowledged. Completion summarizes exported, skipped, failed and remaining photos, with diagnostics and, on macOS, Show in Finder for completed output. Individual failures leave other photos exportable; published files are never rolled back as a batch.

## External edit sessions

An [external edit session](../crates/editor/src/editor/external_edit.rs) attaches a caller to an ordinary roll document. Opening one linked photograph restores the saved roll and selects that member; returning uses captured requested source IDs, independently of subsequent browsing or selection. The document scope owns caller access and return work. Import and history preserve that context; document replacement retires it. Accepted project snapshots contain editing state, not caller context.

[Host adapters](../crates/editor/src/editor/integrations.rs) resolve source access and publish output. The shared coordinator captures accepted edits, excluding private drafts and pending calculations, and runs shared photographic output with scoped progress and cancellation. Sending images neither sets a saved baseline nor closes the document. File Save uses the ordinary project writer and lets the adapter notify its caller after a successful write. The [Lightroom plug-in](../integrations/lightroom/README.md) consumes separate receipts for saved projects and sent images.

## Source inspection is a view

[Viewer](../crates/editor/src/editor/viewer/paint.rs) owns the source/positive choice and viewing WB and EV. Source inspection bypasses inversion, Digital starting exposure and grading. Negative’s **Viewing WB** defaults to Daylight, with As shot available for comparison. Digital requests As shot. The [viewing transform](../crates/source/src/source_preview.rs) falls back to daylight, then unity, without changing the positive. The exposure control adjusts brightness relative to the [source-display baseline](colour-and-output.md#source-inspection-has-its-own-exposure-convention). Both controls apply to the canvas and source-preview thumbnails; calibrated filmstrip cards retain their positive grade. Viewing choices do not affect calibration, fitting, grades or exports.

Browsing preserves viewing WB and EV but selects the positive when calibration and correction permit. Negative shows the source until Dmin is available. The first usable Dmin pick switches to the positive; re-picking preserves the chosen view. Digital does not need film-base calibration.

## Immutable adjustment-layer routing

Adjustment layers are recipe values, not rendered pixels: selected and cached previews, thumbnails and scopes share complete processing snapshots, and each image owns its output/preparation state. Graph nodes capture calibration, correction, camera interpretation, Film baseline, ordered layers and Project grade where those arguments apply. Request freshness follows complete intent; unchanged upstream definitions remain reusable after downstream edits. [Processing](processing.md#one-complete-image-recipe) owns capture and graph identity.

Each visit owns a [Photo panel](../crates/editor/src/editor/photo_panel.rs). It presents [Layers](../crates/editor/src/editor/adjustment_layers.rs) first so [grading](../crates/editor/src/editor/photo_grade.rs) sees selection changes in the same pass. Layers resolves selection against accepted layer IDs. If the selected row disappears, including when Analyze replaces the stack, Layers drops its private rename and overlay and selects the last remaining row. Grading, Strength and Feather each use one `SelectedLayer` for both display and editing.

The panel captures the layer identity when starting white balance and holds list selection until the picker resolves. A subsequent tool can select another layer before measurement resumes without redirecting the edit.

The Layers header names the selection and offers global, linear and radial creation even when collapsed. New layers go above the selection; the list shows processing order bottom to top. Below the list, Strength and radial Feather use the inspector's value rows; gradients share one row for inversion and mask overlay. Ineffective grading controls stay visible but greyed out. The initial global layer behaves like any other layer.

The gradient icons and each gradient row’s pencil launch the [mask tool](../crates/editor/src/editor/adjustment_layers/mask.rs) without changing the view. The active pencil is amber; clicking it again ends editing. Global layers have no geometry action. Each row's power icon enables or bypasses the layer; bypass mutes its name and icon. Linear drawing starts at full effect and fades toward the release position; radial drawing starts at the centre. A valid release creates and selects a new adjustment, keeping the tool active for refinement and grading. A rejected creation stays armed for retry. The drawer shows the active gradient, creation guidance and errors, with Cancel during creation and Done during refinement.

Gradient handles and coverage stay active across tabs and in fullscreen. Both views support drawing and refinement, including source inspection before calibration. Only the positive shows the gradient’s effect. During a drag, only the canvas preview uses unfinished geometry. Drags outside the handles navigate. Release checks the original mask and edits only the geometry, preserving intervening grades. The [standalone interaction](../crates/editor/src/editor/adjustment_layers/standalone.rs) exercises both edits and their independent history. **Done** ends refinement, dropping any unfinished gesture and keeping accepted changes. Changing the selected layer, leaving the photo or replacing the tool retires unfinished geometry.

Rows drag to reorder with an insertion line. A drop moves the dragged layer relative to the target row in the current stack, preserving intervening edits. Double-click starts inline rename; Enter or focus loss commits it, and Escape cancels. Layers retains its selection and inline text independently of image-tool replacement. Click a layer row to select and focus it. Delete/Backspace requests deletion while the selected row has focus. Confirmation applies only if the visit is still live and the captured source record is unchanged.

## A stable working view while grading

[Viewer](../crates/editor/src/editor/viewer.rs) keeps viewing preferences across visits. It [starts a visit](../crates/editor/src/editor/viewer/navigation.rs) by installing a [PhotoScope](../crates/editor/src/editor/photo_scope.rs) with a fresh PhotoView and its interactions, before pixels arrive. PhotoView owns zoom and pan and reads effective framing and photographic intent from Editing. One working view follows the latest canvas request. Use [independent viewers](../crates/editor/src/editor/viewer/tests.rs) for simultaneous working images of the same live edit, each with its own selection and viewport.

Each visit owns its [source acquisition](../crates/editor/src/editor/source.rs) and a [PhotoPreview](../crates/editor/src/editor/canvas/preview.rs). At each paint the preview uses camera inputs, a photographic snapshot, geometry and the Canvas destination to reuse or start work and return the best available image. Edits and Undo change the inputs; starting work from those commands could render the previous paint’s snapshot.

Previews retain shared rendering and presentation resources on the device and can outlive their `Display`. Dropping a preview retires only its own [fallback](../crates/editor/src/editor/canvas/fallback.rs) and [working view](../crates/editor/src/editor/canvas/interactive.rs) requests.

The [renderer](../crates/core/src/rendering/preview/renderer.rs) produces [provisional frames](../crates/core/src/rendering/preview/renderer/proxy.rs) from uploaded samples and [working views](../crates/core/src/rendering/preview/renderer/working.rs) from the [capture’s camera-light graph](../crates/core/src/photographic/camera/development.rs). [Preview composition](../crates/core/src/photographic/graph/composition/preview.rs) binds the captured photograph or inspection settings to each requested frame. It acquires only the resources that calculation uses, so a view that bypasses flat-field correction need not wait for the map. [View requests](../crates/core/src/rendering/preview/view/rendering.rs) await a batch of rasters from evaluation. A [prepared raster](../crates/core/src/rendering/preview/view/raster.rs) owns its definition, region, sample buffer and pending commands; a [display frame](../crates/core/src/rendering/preview/view.rs) supplies the target-linear texture and owns submission for its captured request. Evaluation chooses dependencies, fusion and reuse. Physical-view quality processes correction and inversion on originals before early AP1 reconstruction and grading. [Processing](processing.md#physical-view-processing-is-an-approximation) and [geometry](geometry.md#process-before-averaging) distinguish arithmetic agreement from sampling quality.

Same-layout calculations can finish coherently while subsequent edits coalesce to the latest request. Superseded sampling layouts retire at safe checkpoints instead of delaying the newest viewport. Evaluation can retain sensor uploads across visits; active products hold their own leases. Missing inputs use bounded source work. Submitted work retains resources through completion.

Fit samples the whole composition on the canvas’s physical pixel grid. For a partial viewport, the renderer requests detail and Fit in one evaluation batch and publishes them together. Both use the same source, composition, grade and target. During navigation, Fit fills exposed regions or covers the entire viewport if a pan outruns the in-flight composite. An edit can regrade the previous grid while the next viewport loads. This request can wait for shaders but skips the whole pair if either image needs new input production. The next settled view comes from originals, not from resampling the composite. [Architecture](architecture.md) owns the workflow and admission model.

A failed preview keeps usable previous pixels and reports the failure in the existing status bar, with diagnostics on hover. Editing remains available; a changed preview request starts a new attempt, and changing photos retires the failure. The Single Photo viewer bar shows a spinner during photo loading and preview updates.

The viewer bar precedes the [canvas](../crates/editor/src/editor/canvas.rs), so navigation readouts use the previous paint’s layout, available even before pixels arrive. Each canvas pass replaces that record; opening or closing a tool leaves it intact. [Scopes](scopes.md) follow the canvas and use the current paint’s submitted image, mapping and size when available.

Crop uses the same Fit and detail rendering as Photo. Its [viewport](../crates/editor/src/viewport.rs) shows the uncropped photograph beneath the draft. When straightening, it requests the rectangle enclosing the visible area and maps that image back under the handles. Fit covers only its own composition, so a cropped rendering cannot supply newly exposed margins.

Analyze requests source inspection of the uncropped photograph without changing Viewer’s normal mode. The rectangle selects [which original samples to measure](roll-analysis.md#1-choose-what-to-sample), independently of the displayed pixels. Measurement pickers also use the working view. Flat paints its own [original-sample reconstruction](../crates/editor/src/editor/canvas/original.rs) of the reference, even before a photo is imported.

## Lightbox and single-photo views

Use the viewer bar or View → **Lightbox** (G) and **Single Photo** (E) to switch the canvas. Lightbox fills the available canvas width. Both surfaces show source previews before calibration. The viewer bar changes tile size without changing preview resolution. Filenames are available on hover.

[Filmstrip](../crates/editor/src/editor/filmstrip.rs) and [Lightbox](../crates/editor/src/editor/lightbox.rs) borrow the same Viewer for roll order and selection. Each manages its own focus and scrolls to reveal the active photo. Arrows move by row and column in the grid and left or right in the strip. Both use the same [card gestures](../crates/editor/src/editor/roll_selection.rs), including double-click to open Single Photo.

[Editor](../crates/editor/src/editor.rs) owns the inspector tab and viewer mode. The [photo scope](../crates/editor/src/editor/photo_scope.rs) holds the last canvas paint for the toolbar and scopes. Switching modes clears it even when the visit continues. The workspace shows hosted tools in Single Photo and stays there after dismissal. Opening a tool preserves the selected tab, including during Analyze review.

## Fullscreen viewer

F or the fullscreen action enlarges the viewer, including Lightbox and empty, loading or unavailable views. Welcome has no viewer. Workspace input reservations and pending window closure block the toggle; shortcuts also yield to text entry, popups and active gestures.

The host makes the window borderless without entering a native fullscreen Space. Tools remain interactive. The floating viewer bar identifies the tool and offers its actions. Guidance and warnings keep it visible. Otherwise it fades after inactivity, freeing the canvas beneath. Moving near the bottom or pressing Tab reveals it.

Entering or leaving fullscreen resizes the same viewport. Fit adapts to the available space; explicit zoom keeps physical magnification with the usual pan limits.

Tool completion or replacement leaves fullscreen active. F or Escape exits without accepting or discarding drafts. The transition ends when the host confirms window restoration.

## Fast feedback is not authoritative data

The editor uses several image representations for different jobs:

| Representation | Purpose |
| --- | --- |
| Decoded capture | Sensor measurements and metadata for camera-light evaluation |
| Original-grid camera light | Measurement, refinement and export |
| Source proxy | Reduced, unbalanced camera RGB for the provisional canvas and navigation cards |
| Graded proxy | Positive navigation cards with current grading, look and framing |
| Physical-view calculation | Preview-quality photograph on the requested grid |
| Accepted target-linear view | Shared viewer/scope input; never graded or composed again |
| Original-sample regional result | Precision-tool refinement |
| Embedded camera preview | Roll navigation placeholder and Digital brightness reference |

Each [Viewer visit](../crates/editor/src/editor/viewer/camera.rs) checks for a [shared source proxy](architecture.md#source-acquisition-and-retention) alongside capture acquisition. It can reuse a card’s live GPU upload even with zero optional retention. Otherwise it looks for [RGB16F samples](../crates/source/src/pixels.rs) (up to 512 pixels on the long edge) in CPU memory, then on disk. A resident hit with ready shaders can paint in the same pass as selection; header inspection and disk reads finish asynchronously. Digital needs the registration’s starting exposure before using a cached preview.

On a miss, cards can request and sample a capture. Viewer requests its working image directly instead of generating a provisional image first. A compatible disk hit can still supply a fallback after the capture arrives. The [preview](../crates/editor/src/editor/canvas/preview.rs) prefers a drawable working image.

The photo and Flat canvases use the same [render request](../crates/core/src/rendering/preview/view/rendering.rs) as the working view: record when possible, otherwise produce on a worker. Measurement and export consume original data regardless of the displayed preview.

An embedded preview is already camera-rendered and carries a **Camera** badge. The filmstrip and Lightbox use it only when no usable processed thumbnail is available. The preview worker decodes it onto source axes without waiting for project orientation. Cards apply the current scan and photo orientation without reloading it, but the placeholder keeps the camera's crop. Its colour-managed luminance can seed [Digital starting brightness](processing.md#digital-starting-brightness), but RAW pixels still supply inversion, correction, measurements and exports.

## Select and remove roll photos

Viewer’s [roll selection](../crates/editor/src/editor/viewer/selection.rs) tracks the active photograph, selected set and range anchor by ID. Positions follow the filmstrip order. The active photo always belongs to the selected set and has a lighter neutral card background plus the selection outline.

- Plain click and arrows activate a photo, retaining the set if it already contains that photo and selecting only that photo otherwise.
- Cmd-click toggles membership. Deselecting the active photo activates the next selected photo, or the last selected predecessor. The sole selection cannot be deselected.
- Shift-click selects the range from the last plain selection and activates that anchor. Shift–Cmd–A selects only the active photo.

The [bottom panel](../crates/editor/src/editor/roll_panel.rs) places the Add Scans and Sort toolbar beside Filmstrip. Filmstrip owns the drag gesture. The document’s [RollOrder](../crates/editor/src/editor/roll_order.rs) applies moves and runs sorts, so hiding the panel cancels a drag but leaves a running sort alone. Sorting by File name or Capture time makes one undoable edit if the order changes. Ties keep their previous order. The Capture time command acquires its edit before reading missing dates from RAW headers in the background, without developing pixels. Undated or unreadable photos stay at the end in either direction.

A drag moves the selected photos as a block if it starts on a selected card, or one photo otherwise. Sorting and dragging preserve the active photo, selection and range anchor. Lightbox, arrow navigation, Shift-click ranges and export use the same order that Save writes.

Browsing replaces the visit only when the active photo changes. Selecting the active photo preserves its interaction and acquisition, including when source loading is pending or has failed. Adding scans appends them to the roll without changing the active visit or input interpretation.

**Remove selected photos…** (a selected card's context menu, or Delete/Backspace with a filmstrip card focused) requires confirmation and participates in undo. It deletes each selected photo's source record; RAW files stay on disk and project calibration and output remain. Undo restores the removed records. The next active position is the old displayed index in the shortened roll rather than the next surviving identity. Cancel preserves surviving drafts; confirmation retires the removed photo's work through its visit. Document-wide reviews retain their owners and validate current targets on Apply.

## Responsiveness and optional caches

Optional reuse of decoded captures, camera-light proxies and decoded camera previews shares a byte-bounded CPU store; [retention settings](#retention-settings-and-pressure) control its limit in whole MiB, including zero. [Async acquisition](architecture.md#source-acquisition-and-retention) separates consumer leases from cache ownership. A live or cached capture avoids another decode. Flat-field correction, grade and crop remain independent consumer state. A [registered RAW](projects.md#source-interpretation-and-identity) is treated as immutable.

### Scheduling and readiness

The [source loader](../crates/source/src/loader.rs) joins requests for the same capture at their highest active priority. Its two decode workers admit foreground work before visible cards, then eager requests. Background decodes start only when no foreground demand exists. [Native scheduling](native-development.md#editor-scheduling) explains how the workers share decoder resources.

Thumbnails keys each request by photo ID, file, display target and version. An uninspected photo starts with a camera request. The [worker](../crates/editor/src/thumbnails/worker.rs) resolves [source facts and a shared proxy](../crates/core/src/photo_acquisition/proxy.rs). Once the frame is known, a positive card can request a graded recipe. A Digital positive uses its registration’s starting exposure even when it reuses another photo’s upload.

The document owns [Thumbnails](../crates/editor/src/editor/thumbnails.rs) and its pending work. Filmstrip and Lightbox share a pass. Looking up a photo makes it visible for that pass, even if its image isn’t ready. Thumbnails serves the active visible photo first, then other visible photos in lookup order, counting each photo once. Completion checks the current registration, effective edits and window target before publishing, even between paints.

For resident camera samples, Thumbnails requests [processing and display recordings](../crates/core/src/rendering/preview/calculation.rs) together. Evaluation compiles missing shaders on a worker. The [paint callback](../crates/editor/src/paint/image.rs) encodes only the requested recording or draws an already finished texture, so a superseded request cannot overwrite the visible image while it prepares.

Thumbnail and embedded-preview work follows all document photos, including those never painted. An empty visible pass releases card protection without suspending background preparation. Offscreen rendering uses available optional retention; CPU/disk work can finish without room. Embedded-preview entries retain completion and measured image size after pixel eviction, avoiding extraction loops and permitting rewarming when room returns. Retiring a thumbnail GPU ticket preserves useful document-owned CPU/disk completion. [Architecture](architecture.md#source-acquisition-and-retention) describes their asynchronous acquisition and scoped publication.

### Positive thumbnail reuse

Positive navigation cards capture the complete [photographic intent](processing.md#one-complete-image-recipe). Cards interpret [area-averaged camera light](geometry.md#process-before-averaging), omit original-site repairs and noise reduction, then apply grading, texture, look and output target. This favors responsive browsing over original-sample fidelity. Use the main viewer or exports to inspect repairs rather than inferring their accuracy from a small navigation card.

Embedded camera placeholders and Digital preparation share bounded JPEG and RGB extraction and decoding, including in-flight work. ICC profiles and explicit colour labels guide interpretation. The [DNG adapter](../crates/dng-sdk/native/dng_metadata.h) selects primary previews, including 16-bit RGB. For colour DNG previews without a profile or label, a missing `PreviewColorSpace` defaults to sRGB; an explicit `Unknown` does not. The registration’s starting EV survives pixel eviction.

A [finished card](../crates/core/src/rendering/preview/renderer/thumbnail.rs) keeps its display texture and the shared GPU proxy for later edits. After submission completes, it releases the calculation and recording. Document replacement releases cards; disk-cached proxies provide reuse across opens. While a replacement is pending, a compatible previous thumbnail stays visible. A finished positive covers the full photographic frame, so the card can use the current framing and the texture's own colour target while the new grade or correction renders. Source inspection uses the camera proxy rather than the finished positive. The editor coalesces updates while the previous image is usable, then refreshes in card priority order. Replacements retire older outputs for that source.

### Retention settings and pressure

Settings limits optional retention in whole MiB. Zero disables the named cache. **CPU cache** retains decoded sources and previews. After upload, a CPU proxy stays resident only while in use or within this allowance. **GPU cache** retains reusable evaluation results, including sensor uploads. Active work and visible images have independent lifetimes.

**Disk cache** keeps camera-RGB proxies across projects and restarts, with a 4 GiB default. [Proxy storage](../crates/source/src/source_proxies/disk.rs) refreshes file timestamps on verified reads and removes the oldest previews first. Writers share a measured allowance between directory scans. Lowering the limit trims files in the background; zero clears the stored previews.

The [hardware defaults](../crates/editor/src/editor/cache_limits.rs) also size the processed card cache independently of Settings. The cache charges each card for its camera and display rasters, plus a working raster for live inspection. Charging the full upload even when shared keeps this estimate conservative as owners change. Embedded-preview textures have a separate small allowance. Neither browsing a roll nor applying a large [colour treatment](colour-and-output.md#colour-treatments-precede-output-rendering) changes the evaluator's limit.

[Memory pressure](../crates/editor/src/editor/memory.rs) reaches the caches even without a paint or across document replacement. Warning halves the in-memory allowances and pauses eager work. Critical pressure releases optional images and colour resources and retires thumbnail and embedded-preview tickets. The Viewer visit’s source-proxy lookup continues. Neither pressure level changes saved settings. Visible processed cards stay protected without pinning CPU samples.

## Build UI from shared presentation

Use the existing component families rather than copying their painting or interaction logic:

- [UI](../crates/editor/src/editor/ui.rs): the shared entry point; [theme](../crates/editor/src/editor/ui/theme.rs) owns colours and typography, [application](../crates/editor/src/editor/ui/application.rs) owns header/branding.
- [Inspector](../crates/editor/src/editor/ui/inspector.rs), [parameter rows](../crates/editor/src/editor/ui/parameter.rs), [balance](../crates/editor/src/editor/ui/balance.rs): section hierarchy, row layout and value widgets.
- [Viewer framing](../crates/editor/src/editor/ui/viewer.rs), [tools](../crates/editor/src/editor/ui/tools.rs), [actions](../crates/editor/src/editor/ui/actions.rs), [icons](../crates/editor/src/editor/ui/icons.rs), [cards](../crates/editor/src/editor/ui/cards.rs): shared framing and interaction components.
- [Dialogs](../crates/editor/src/editor/ui/dialogs.rs), [feedback](../crates/editor/src/editor/ui/feedback.rs), [working](../crates/editor/src/editor/ui/progress.rs): shared modal layout, notices and progress presentation.

The [workspace](../crates/editor/src/editor/workspace.rs) composes the header, filmstrip, inspector and viewer in one pass. It orders competing shortcuts and dispatches menu commands after controls have handled input. Features own their actions; focused controls handle their own keys in place. Ordinary shortcuts that yield to popups and text editing use [`shortcuts_allowed`](../crates/editor/src/editor/workspace_input.rs) at the point of input, so a reservation acquired during the same pass takes effect immediately.

Features compose `editor::ui` components through body closures and ordinary egui layout, owning availability, accepted/draft state and dispatch. [ParameterRow](../crates/editor/src/editor/ui/parameter.rs) receives an explicit identity, label, bounds and value options together at its call site; shared spacing and gestures stay inside the component. [Balance presentation](../crates/editor/src/editor/ui/balance.rs) supplies the wheel and shared White balance section. Photo and Project share [photographic controls](../crates/editor/src/editor/ui/grade.rs) with separate preference keys and edit routing. Only Photo supplies a white balance picker. Non-numeric controls use the fixed-name inspector row where they share that layout, and ordinary themed egui controls inside it.

Borrow [Pass](../crates/editor/src/editor/ui/pass.rs) alongside egui’s layout UI. A widget takes its previous state by ID and type and retains it only while needed. Even an empty inspector pass drops unclaimed state before the viewer reads the photograph. Keep work that outlives presentation with its feature.

Shared value widgets bound manual values and return interaction responses. Features route responses to [control edits](../crates/editor/src/editor/editing/controls.rs) with a target and undo label. Route unchanged responses too: they can keep a gesture alive or end it. Inspector dropdowns fill the section width, with truncation rather than value-dependent sizing.

Use [`Segments`](../crates/editor/src/editor/ui/segments.rs) for a short set of mutually exclusive choices. The compact layout uses icons with tooltips; the fill-width layout shows labels. Give each segment an accessible name and keep commands and popup actions outside the frame.

The [viewer bar](../crates/editor/src/editor/ui/viewer.rs) lays out navigation and photo commands with the same [toolbar metrics](../crates/editor/src/editor/ui/tools.rs), including when the photo commands stack below navigation. Inspector tool rows use `ToolBar::INSPECTOR` and `ToolBar::separator` between command groups. Compact segmented selectors share the normal control glyph weight but keep their selection frame.

[Anchored popups](../crates/editor/src/editor/ui/popovers.rs) use a command menu for one-shot selections and a control popover for in-place interaction. Both close when their launcher becomes disabled. Dismissing a keyboard-opened popup returns focus to its launcher if focus stayed within it; outside clicks keep their own target.

### Dialog bodies and actions

Supply modal content and typed actions separately to [`Dialog`](../crates/editor/src/editor/ui/dialogs.rs). It scrolls the body as needed and keeps the action footer visible. The footer follows macOS order: Cancel leads a row or sits last in a stack. Use primary emphasis for a recommended action and the destructive role for an action that discards work or replaces data. Initial focus and Escape are explicit and independent of visual emphasis.

### Inspector density and value grammar

The [inspector](../crates/editor/src/editor/ui/inspector.rs) uses a tighter spacing scale than the rest of the application. `inspector_spacing` sets the column defaults. Use the shared row, slider and numeric field dimensions for new controls. A section header carries the disclosure, changed cue, reset and related tools.

In a mixed section, express grouping through `SectionBody` rather than adding gaps by hand. Put related rows in one `controls` call; separate calls distinguish groups such as manual and automatic geometry. Use `lead_action` for a prominent opening command. Both align under the title, leaving the disclosure gutter clear. `parameters` returns to the full-width value grid, adding space only where it follows controls so consecutive tracks read as one block.

Use [InspectorAction](../crates/editor/src/editor/ui/actions.rs) for standalone commands. Text and icon-and-text commands share a neutral resting frame; icon-only tools use the quieter toolbar treatment. The split form gives **Analyze roll…** and the picture-area pencil separate keyboard and pointer targets. The button keeps its size when calibration removes the accent. For equal-weight commands, `ToolButton::inspector_pair` drops both icons together before sacrificing label space.

A parameter is one row: a right-aligned name, a flexible track and a fixed-width editable value. The compact name column aligns track starts across sections; longer names truncate. A unit is a muted suffix inside the value field, not a column. It stays out of the text while editing, and its presence does not move any column boundary. Reset is a name gesture rather than a control — double-click or Option-click the name — backed by a **Reset to default** item in the value's context menu; a section reset still covers its whole group. Keep the row to those three parts: a per-row icon competes with the value for the narrow column.

Dragging a track is absolute. Starting with Shift keeps the thumb at the current value, hides the pointer for the drag, and adjusts the value at one-tenth speed. The thumb shows the adjusted value throughout. Shift also reduces keyboard steps to one-tenth.

White balance and Gamma Balance share the same two axis rows and a label-free hue wheel at the right end of the block. White balance has a reset in every tab that offers it, and a picker in Conversion and Photo. For colour negatives, `BalanceControl::leading_row` aligns Gamma with the axes and centres the midtone pin and picker over the wheel. The axes use the same parameter grid: the wheel shortens the tracks from the right without moving their starts. The wheel is a correction surface rather than a measurement device, so it sizes with the panel width and drags relatively from the press origin — Shift gives ten-times finer motion and a double-click resets the balance. Precision and stepping stay with the axis rows and their numeric fields.

[Scopes](scopes.md) sit above the stage tabs. The resize handle adjusts a persisted height-to-width ratio; double-clicking restores the default so the stage controls stay reachable.

The inspector reserves a band for the scroll bar because dense rows put values and header actions near the right edge, where a floating bar would take their pointer input.

A tool’s `Presentation` supplies identity, actions, optional canvas guidance and warnings to both the drawer and fullscreen bar. Confirmations and Done take the accent; Cancel stays neutral even alone. Use guidance for the next gesture, and a pinned warning for a failure or consequence that must stay visible. Compose optional counts, progress and control groups with [DrawerBody](../crates/editor/src/editor/ui/drawer.rs). An empty body leaves just the header.

The workspace and standalone hosts dispatch the same [Tool](../crates/editor/src/editor/tool.rs) interface without lending `Editor`. Give the tool its photographic handles at construction. [Crop](../crates/editor/src/editor/auto_crop/standalone.rs) holds a fixed `PhotoHandle`, including for its asynchronous suggestion. Batch Auto-crop and Analyze use `viewer::Handle::current()` when they need the photograph. Flat needs only source viewing settings for its own preview.

Callbacks borrow the drawer or Canvas and receive a [Context](../crates/editor/src/editor/context.rs) for execution and feedback. Each PhotoView can record [selection timing](../crates/editor/src/editor/selected_preview.rs) at the first cached and ready [paint callbacks](../crates/editor/src/paint/image.rs), not at submission.

An action returns `Stay` or `Finish`. Finish dismisses only the installation that received the action, even if the callback installed a successor. Share continuation state directly with the tool; the host never hands out the installed object. For asynchronous completion, keep the installation receipt and dismiss it when the operation succeeds.

### Contextual status indicators

Use the named [contextual status pattern](../crates/editor/src/editor/ui/feedback.rs) for a local condition, not a feature-specific badge or global notification. `ContextualStatus` carries display-ready reason and level; cards and tool warning identities reuse the same primitive, and controllers own the condition and its retirement.

| Condition | Presentation |
| --- | --- |
| Pending work | Neutral activity; photo cards show loading only while they have no image |
| Missing/abstained result | Warning with the specific reason: Auto-crop lacks frame evidence, Analyze lacks sampling support |
| Failed operation | Error with the specific reason: a repair mask reaches the edge of the processed area |
| Current/complete | No indicator; the presence of repairs is not a warning |

Error takes precedence over warning, then activity, and concurrent reasons combine into one indicator per surface. Give icon-only status a meaningful accessible name; retire each condition when its owning work completes. Photo cards and Find dust describe a missing preview on the existing action so the target stays focusable as its image changes.

### Tooltips and contextual help

A tooltip earns its place by answering a question about the hovered item that its visible label does not already answer. **No tooltip is the default for a self-explanatory labelled control.** Do not attach documentation to a widget just because the API accepts help text.

- **Useful content:** name an icon-only action, give its shortcut, clarify a non-obvious unit or effect, explain how an unavailable action becomes available, or reveal a full path/truncated value.
- **Keep it local and brief:** normally one short sentence. Say what to do, what happened, or what will change. Leave diagnostics and implementation details out of routine copy.
- **Delete repetition:** do not restate a visible label, stack generic input instructions on built-in widget help, or enumerate everything an action leaves unchanged.
- **Use the right home:** Viewer help puts the active tool's gestures and shortcuts above general navigation. The drawer shows controls, status, and a brief next step when the task is not self-explanatory. Keep processing theory and cache guarantees in the owning guide. A filmstrip card reveals its path, not preview internals or selection instructions.
- **Never hide a requirement:** show blocked steps, destructive consequences and failures without requiring a tooltip or opening help.

Before adding help, ask: *What is unclear here? Does this text resolve it? Is this the right place? Can it be deleted or shortened?* Verify the composed feature as well as the shared component, including disabled state. Use the shared/egui tooltip path, not feature-local hover windows. The content policy follows [Apple's help guidance](https://developer.apple.com/design/human-interface-guidelines/offering-help) and [Fluent's tooltip guidance](https://fluent2.microsoft.design/components/web/react/core/tooltip/usage); [W3C's hover/focus guidance](https://www.w3.org/WAI/WCAG22/Understanding/content-on-hover-or-focus.html) is a behavioral checklist when working on the interaction itself.

### Typography roles

Reading text should be quiet; short instrument markings give the workspace its camera-body character. The editor embeds [IBM Plex Sans](../assets/fonts/README.md): Text for ordinary controls, explanations, filenames and numeric entry; Medium for active tool names and compact readouts. [Theme](../crates/editor/src/editor/ui/theme.rs) installs the fonts and owns `instrument_label` and `instrument_readout`; [text actions](../crates/editor/src/editor/ui/actions.rs) share the readout role. Use those roles rather than restyling per feature. The Arimo wordmark remains separate artwork. Chevrons between icon tabs show the order of image processing; the underline marks the selected tab. Hover or focus a tab to see its name and what it controls.

### Colour roles

Colour expresses interaction state, not feature ownership. The shared UI theme installs the editor colours once; ordinary egui widgets and shared components inherit its selection, active-state and link colours. Custom interaction painting reads the applicable role from `ui.visuals()` or `ui.style().interact(&response)` rather than copying brand RGB values. Contact-sheet fills and image wells stay deliberately neutral; photographic wheels and scope plots keep colours that represent image data.

## Working on this area

Start with the [workspace layout](../crates/editor/src/editor/workspace.rs) and [photo toolbar](../crates/editor/src/editor/photo_toolbar.rs). Inspector controls enter through [Conversion](#input-stage-changes), [Photo](../crates/editor/src/editor/photo_panel.rs), [Project grade](../crates/editor/src/editor/project_grade.rs) and [Rendering](../crates/editor/src/editor/rendering_ui.rs). The [tool host](../crates/editor/src/editor/tool/host.rs) keeps interactions exclusive across tabs. Follow the workflow to its owner: [viewer controls](../crates/editor/src/editor/canvas/controls.rs), [picking](../crates/editor/src/editor/picking.rs), [measurement](../crates/editor/src/editor/measurement.rs), [crop](../crates/editor/src/editor/crop_editor.rs), [auto-crop](../crates/editor/src/editor/auto_crop.rs), [analysis](../crates/editor/src/editor/analysis.rs), [correction](../crates/editor/src/editor/flat.rs), [filmstrip](../crates/editor/src/editor/filmstrip.rs), [provisional previews](../crates/editor/src/editor/viewer/camera.rs) or [camera placeholders](../crates/editor/src/editor/thumbnails/embedded.rs).

Use both component and composed-event checks from [development](development.md#shared-editor-ui-checks).