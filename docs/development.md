# Making and checking a change

Read [architecture](architecture.md) before changing application code, then use the [topic guides](README.md) to understand the affected behavior. [Build and run](build-and-run.md) owns setup and commands; [build and delivery](build-and-delivery.md) owns packaging and CI.

## Engineering standards

### Code and design

Apply the architectural principles rather than copying neighboring code unquestioningly. Existing code, tests and documentation describe present choices; they can contain design defects. Identify the responsibilities, lifetimes, authority and contracts involved before choosing a structure.

Keep changes focused and preserve unrelated work. Explain consequential choices through their benefits, costs and affected callers or saved data. Distinguish product intent from implementation choices; an existing algorithm, numeric representation or API is not automatically a requirement. Surface conflicts instead of silently weakening a commitment or expanding the task into a rewrite.

Organize files and functions around coherent responsibilities, using conventional module layout. Keep related behavior understandable together and separate genuinely independent concerns. Extraction should reduce what a reader must understand, not merely shorten a file or distribute an operation across more places. Reuse shared behavior where its contract fits, without forcing superficially similar code into one abstraction.

Correctness and simplicity are joint design goals. Prefer the simplest useful baseline; justify additional machinery with an observed need or plausible failure in supported inputs or reachable states.

Readability requires manual layout as well as automated formatting. Inspect complete touched functions, including macro bodies and embedded shader/source strings. Separate declarations and logical phases with blank lines. Expand dense branches, macros and multi-step expressions so the sequence and purpose are apparent; use named intermediates where they clarify intent. Name values by role outside conventional mathematics. Passing a formatter is a baseline, not evidence that this inspection is complete.

Keep tools with an ongoing contributor/build/diagnostic role; retire obsolete paths and completed study scaffolding, recording lasting knowledge in its owning guide. Preserve useful rationale and meaningful test protection when simplifying; fewer lines, files or assertions are not improvements by themselves.

### Validation and failure handling

Name the concrete failure a check prevents and where that protection belongs. Prefer sound calculations and representations to layers of guards. Check uncertain inputs at their boundary rather than rechecking guarantees already established. Prefer carrying out the operation to running a separate preflight unless checking first avoids meaningful work or side effects.

Distinguish accepting input from being ready to use it. Preserve usable data and check readiness at the operation that needs it. Handle a simple fallback once where it can still give a useful result without misrepresenting what happened. When the operation cannot deliver its result, report the failure there. Keep checks that protect genuine numerical, compatibility or safety constraints, and justify additional recovery logic with a concrete need.

### Comments and documentation

Explain current behavior, rationale and non-obvious constraints. Omit obvious restatements, patch narration and task history. Public documentation describes supported behavior rather than private call paths; comments preserve important ownership, numerical, compatibility and platform knowledge.

Read a guide end-to-end before editing it. Improve the existing explanation rather than adding a parallel account, and link to the owning topic. Length is a cost. A negative sentence should prevent a concrete reader mistake, not merely disclaim a claim nobody would act on.

Run `python3 scripts/check-docs.py --base HEAD`. Fix broken links and judge its word-growth, long-paragraph and hedge reports. Keep execution notes local and untracked; contributor guides explain the system, not the work session.

### Meaningful tests

Keep related cases together in the owner’s existing test file, even as the suite grows. Use test names to distinguish regressions rather than making readers open a file for each one. Split out a group when a distinct workflow or substantial shared fixture makes it easier to navigate separately. For a new owner-local Rust suite, start with an inline `#[cfg(test)] mod tests`. Composed editor workflows can stay inside the crate when they need private application fixtures.

Use each package's `tests/` to exercise it from the outside. Each top-level `tests/*.rs` in a package normally builds a separate executable. The workspace's `tests/` holds shared fixtures and helpers. Add related public-API cases to the existing target, using submodules when useful; split targets for a distinct consumer or execution requirement, such as a custom native harness.

For each case and each assertion, ask: **What plausible defect would this catch, and why would it matter?** Derive expectations from requirements, justified invariants or independent references. Agreement between two production paths can establish consistency without establishing correctness.

For photographic processing, GPU-rendered output is the implementation under assessment. An independent CPU renderer does not become an oracle through agreement. Prefer materially simpler analytic helpers, justified invariants or fixtures with established provenance; recording current output alone does not establish that provenance. Keep test-only implementations in helpers or fixtures.

Inspect fixture setup and control discovery as well as assertions. Positive controls and contrasting data should distinguish a working operation from a no-op or universally disabled UI. Avoid self-comparisons and expectations copied from implementation calculations. Test names should describe what the fixture actually exercises.

Distinguish meaningful interaction, accessibility, serialization and lifetime guarantees from incidental wording, dimensions, colours or layout. Exact assertions can be essential, but need that justification. Before removing or reshaping a test, identify the protection that must remain. A passing test is not a reason to freeze a poor design or accept an unjustified numerical tolerance.

## Verification

Choose checks for the changed contracts, including composed consumers—not only the edited function. Investigate failures before changing the test strategy; do not weaken assertions, suppress failures or force serial execution to obtain a pass. Confirm that filtered tests were discovered and report exclusions and uncertainty.

### Everyday checks

The numerical core needs no native libraries or GPU:

```sh
cargo test --locked --no-default-features
```

Use the committed lockfile; add `--offline` when dependencies are already available. Run `cargo test --locked -p antitone-evaluation` for the evaluator's GPU suite without building RAW development or the editor. The [package-boundary check](../scripts/test_package_boundaries.py) inspects Cargo declarations, including test, build and target-specific dependencies, without a GPU. For application work, run the owning library/integration cases and relevant production/all-feature checks. Check production separately so reference-feature unification cannot conceal a runtime dependency. `cargo xtask check` is the broader maintained workflow; [CI](build-and-delivery.md#continuous-integration) covers only its hardware-independent subset.

### Source formatting

Run `python3 scripts/check-format.py` before handoff. It checks authored sources; `--write` applies the configured formatters without weakening their rules. The checked-in toolchain and maintained setup pin the tools. Use [normal setup](build-and-run.md#build-and-run) or existing compatible tools through `RUFF`, `CLANG_FORMAT` and `WGSLFMT`, rather than an agent-only bootstrap.

### Feature-specific checks

Find relevant tests through the [topic/module map](README.md#module-map) and the owning code. `antitone-editor` checks the production application; `ocio-reference` enables the native OCIO dev-dependency for comparisons and test diagnostics. Run `cargo test --locked -p antitone-ocio-tools` for the standalone tools. Native/GPU/editor checks need the corresponding [prerequisites](build-and-run.md). [Authored RAW fixtures](../tests/fixtures/raw/README.md) exercise declared sensor data without private photographs.

Justify numerical expectations independently; test exact supplied-sample serialization separately. Verify capture/routing, persistence, physical lifetimes and user interaction at their own boundaries. Unit or offscreen evidence must not be reported as photographic, native-window or physical-input acceptance.

#### Headless preview rendering

The core [preview checks](../crates/core/src/rendering/preview/view/headless_tests.rs) exercise RAW acquisition, frame submission and pixel readback without desktop dependencies. The [editor thumbnail worker check](../crates/editor/src/thumbnails/tests.rs) builds the normal editor package and exercises resident-camera and graded thumbnails without opening a window. Both need a GPU and native RAW dependencies.

```sh
cargo test --locked -p antitone --no-default-features --features gpu,render,raw,project \
  --lib without_a_painter
cargo test --locked -p antitone-editor --lib \
  authored_raw_produces_resident_and_graded_thumbnails_without_a_painter
```

#### Export checks

Check captured recipes, source-specific output, cold acquisition, failure continuation, collision races, atomic publication and preservation of completed files. [Original-processing comparisons](../crates/core/src/rendering/execution/photographic_tests.rs) check scalar/OCIO correspondence at linear GPU readback, independently of file storage. Their negative fixture measures calibration from the authored native-camera patches; nominal sensor ratios can introduce a near-base mismatch amplified by inversion and grading. [Writer checks](../crates/core/tests/gpu_export.rs) and [encoder checks](../crates/core/tests/export.rs) instead verify serialization of supplied samples and colour metadata. [Output](colour-and-output.md#render-and-encode-a-file) owns those contracts; [editor](editor.md#export-photographs) owns the composed interaction.

#### Roll analysis

Check source-footprint eligibility and forward sampling/fitting separately from review, confirmation and atomic acceptance. Exercise cancellation, failure and preservation of accepted state through the real interaction. [Roll analysis](roll-analysis.md) explains the model; [diagnostics](diagnostics.md#analyze-roll) covers supplied-photo exercises.

#### Adjustment layers and shared consumers

Check source/layer targeting and captured composition across consumers, alongside independent numerical expectations. A supported fixture alone does not establish complete-stack admission. [Processing](processing.md#adjustment-layers-change-controls-not-rendered-pixels) and [editor](editor.md#immutable-adjustment-layer-routing) own the contracts.

### Cancellation checks

Exercise before-first-poll, queued and running work at observed execution boundaries. Verify that owner retirement removes continuation rights while physical inputs survive cleanup and other consumers remain independent. Where Cancel retains feedback, verify acknowledgement. A stop after publication must preserve success; [architecture](architecture.md#cooperative-cancellation) explains the lifetime distinction.

### Shared editor UI checks

Use [shared presentation](editor.md#build-ui-from-shared-presentation) and check both component and composed feature. Fixtures must run production startup, bring controls into view before input, and execute admitted commands through the live application. Wait for the consumed operation result, control layout or rendered image; unrelated background repaint activity is not a readiness condition. Known chooser results are fixture inputs, not substitutes for controllers or workers. Supply explicit resource budgets/pressure rather than relying on the host's current state.

#### Framework UI regressions

Run affected [kittest cases](../crates/editor/src/editor/kittest_tests.rs) with `cargo test --locked --package antitone-editor --lib editor::kittest_tests` in both debug and release (add `--release`). The harness uses production UI and real GPU resources offscreen. Missing hardware is a verification failure/limit, never a reason to silently skip or pass. Device-dependent suites run locally before delivery because hosted CI cannot gate them.

Regenerate and inspect [guide screenshots](../assets/docs/README.md) for user-visible UI changes and [branding assets](../assets/branding/README.md) when their sources change. Offscreen captures do not verify native presentation or physical monitor appearance.

### Explicit native-host checks

The [native host](../crates/editor/tests/native_host.rs), [executor](../crates/editor/tests/native_executor.rs), [menus](../crates/editor/tests/native_menus.rs) and [termination](../crates/editor/tests/native_termination.rs) executables exercise real platform boundaries. Window launches require explicit `--run`, an unlocked desktop and authorization for application automation. Select the relevant scenario from the executable's usage/source; ordinary invocation does not launch it.

Require actual paints/completion and failure on premature closure or timeout. Fullscreen, focus, chooser, native input, accessibility and relaunch behavior need their corresponding real-use checks; kittest metadata is not a substitute.

### Specialist diagnostics

Ignored tests are opt-in for samples, hardware, windows or substantial resources. [Diagnostics](diagnostics.md) owns workloads and interpretation. Authored resource observations live with [acquisition/execution](../crates/core/src/rendering/preview/view/tests/resource_observation.rs) and [native output](../crates/core/src/gpu_export/native_resources.rs); sampled peaks and phase timings have limited coverage. Keep private inputs read-only and generated products ignored.

## Before handoff

Inspect the complete result, run proportionate checks and state what they establish and what remains unverified. Preserve meaningful tests and safety checks even when the design changes. A review supplements this evidence; neither green tests nor agreement with existing code establishes architectural soundness.
