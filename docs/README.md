# Contributing to Antitone

Before changing application code, read [architecture](architecture.md) and [development](development.md). Use [build and run](build-and-run.md) for setup, then choose the relevant topic guides; you do not need to read the whole documentation set.

## Understand the system

[Architecture](architecture.md) establishes the design fundamentals and essential execution boundaries. The topic guides explain the models behind the code:

| If you are wondering… | Read… |
| --- | --- |
| How does a negative become a positive? | [Processing](processing.md) |
| What evidence supports the photographic models? | [Studies and reproducible comparisons](../studies/) |
| How does Analyze choose its starting grade? | [Roll analysis](roll-analysis.md) |
| What does the bare-light reference correct? | [Flat-field correction](flat-field.md) |
| Where do image MTF and grain enter the picture? | [Film texture](processing.md#film-texture) |
| How do display and scene-linear output differ? | [Colour and output](colour-and-output.md) |
| How do reproduction processes work? | [Colour film and printing](../assets/spektrafilm/README.md), [independent B&W materials](../assets/papers/README.md) and [Frontier](../assets/frontier/README.md) |
| Which pixels does a crop, pick or export represent? | [Geometry](geometry.md) |
| How can features share film and picture locations? | [Spatial metadata](spatial-metadata.md) |
| How do tools, workers and previews stay coherent? | [Editor](editor.md) |
| How does the editor run slow work without freezing the UI? | [Architecture](architecture.md) |
| What is saved, and what makes a capture compatible? | [Projects](projects.md#store-photos-in-filmstrip-order) |
| What do the vectorscope, Balance and waveform measure? | [Scopes](scopes.md) |

Each guide explains the idea, the important boundaries and where to find its implementation. Types, comments and tests show the current mechanics; the guides are not parallel API specifications or a reason to freeze implementation choices.

## Module map

Where each area's implementation lives — navigation, not specification. Follow the links, then use each guide's "Working on this area" for the full module list:

| Area | Start here | Responsibility |
| --- | --- | --- |
| Processing | [processing](../crates/core/src/processing.rs), [photographic calculations](../crates/core/src/photographic/graph.rs), [camera adapter](../crates/core/src/photographic/camera.rs), [colour](../crates/core/src/color.rs) | Camera inputs to evaluation, response, grading and stage composition |
| Adjustment layers | [controls and masks](../crates/core/src/adjustment_layers.rs), [Grading stage](../crates/core/src/photographic/stages/grading.rs), [editor routing](../crates/editor/src/editor/processing.rs) | Immutable snapshots, analytic masks, per-photo layers and consumer-local numerical admission |
| RAW capture | [capture decoder](../crates/raw/src/lib.rs), [capture acquisition](../crates/capture/src/lib.rs), [photographic preparation](../crates/core/src/photo_acquisition/mod.rs) | Native sensor measurements and calibration, capture identity and consumer leases |
| DNG backend | [adapter](../crates/dng-sdk/src/lib.rs), [native owner](../crates/dng-sdk/native/dng_bridge.cpp) | SDK Stage 1 decode, profile and correction metadata, header inspection |
| Scan correction | [flat-field model](../crates/core/src/flat_field.rs), [correction stage](../crates/core/src/photographic/stages/flat_field.rs) | Source-coordinate illumination gains |
| Image recipe and repairs | [captured recipe](../crates/core/src/image_recipe.rs), [repair model](../crates/core/src/repair.rs), [Repair](../crates/editor/src/editor/repair.rs), [Find dust](../crates/editor/src/editor/find_dust.rs), [healing stage](../crates/core/src/photographic/stages/healing.rs) | Captured intent, donor search, fixed-donor healing |
| Roll analysis | [spatial support](../crates/core/src/scan_regions.rs), [Film fit and baseline](../crates/core/src/roll_analysis/gpu/fit.rs), [photo heads](../crates/core/src/photo_inference.rs) | Per-photo sampling hypotheses, sample-derived starting settings |
| GPU | [runtime](../crates/gpu/src/lib.rs), [submission](../crates/gpu/src/submission.rs), [photographic limits](../crates/core/src/gpu.rs) | Native device setup, guarded queue and consumer-selected device limits |
| Image evaluation | [framework](../crates/evaluation/src/evaluation.rs), [operations and values](../crates/evaluation/src/evaluation/value.rs) | Graph planning, bounded execution and reuse |
| Rendering/output | [display rendering](../crates/core/src/photographic/stages/display_rendering.rs), [preview rendering](../crates/core/src/rendering/preview.rs), [export](../crates/core/src/export.rs), [OCIO reference](../crates/ocio-reference/native/rendering_transform.h) | ACES, file encoding and output safety |
| Film texture | [photographic stages](../crates/core/src/photographic/stages.rs), [graph composition](../crates/core/src/photographic/graph/composition.rs) | Coordinated source-scale image MTF and RGB grain, with independent halation |
| Colour treatments | [asset/import](../crates/core/src/colour_treatments.rs), [reproduction](../crates/core/src/colour_treatments/reproduction.rs), [LUT execution](../crates/core/src/photographic/stages/look.rs), [selection](../crates/editor/src/editor/treatments.rs) | Creative LUTs and catalogue reproduction processes in the scene-linear photograph |
| Geometry | [geometry](../crates/core/src/geometry.rs), [coverage](../crates/core/src/coverage.rs), [crop](../crates/core/src/crop.rs), [auto-crop](../crates/core/src/auto_crop.rs) | Coordinate mappings, source-cell coverage, measured-frame proposals |
| Canvas | [image request](../crates/editor/src/editor/canvas/request.rs), [working preview](../crates/editor/src/editor/canvas/preview.rs), [display frames](../crates/core/src/rendering/preview/view.rs), [desktop paint](../crates/editor/src/paint.rs), [viewport](../crates/editor/src/viewport.rs) | Navigation, physical-view grading, source inspection and presentation |
| Scopes | [measurement](../crates/core/src/scopes.rs), [GPU reduction](../crates/core/src/gpu_scopes.rs) | Scene and display measurements of the visible image |
| Editor | [editor](../crates/editor/src/editor.rs) and its feature modules | Live state, controls and transactions |
| Workflows | [application](../crates/editor/src/application.rs), [blocking execution](../crates/core/src/background.rs), [picking](../crates/editor/src/editor/picking.rs), [export](../crates/editor/src/editor/export.rs) | Feature-owned async execution, borrowed UI context, off-thread work |
| Persistence | [project](../crates/core/src/project.rs), [document](../crates/editor/src/editor/document.rs), [document owner](../crates/editor/src/editor/document_scope.rs) | Accepted state, history and cache lifetime, compatibility |
| Host | [host](../crates/editor/src/platform/host.rs), [macOS](../crates/editor/src/platform/macos.rs), [Windows](../crates/editor/src/platform/windows.rs), [full-display inspection](../crates/editor/src/platform/fullscreen.rs) | Event loop, surface, presentation, native menus, window placement |
| Branding | [assets](../assets/branding/README.md), [generator](../scripts/branding_assets.swift), [macOS packaging](../scripts/package-macos.py) | Portable artwork and relocatable local-test application bundle |

The editor binary opts into host-owned placement. AppKit stores the window frame in native defaults; [Win32 placement](../crates/editor/src/platform/windows/window_placement.rs) uses `%LOCALAPPDATA%\Antitone\window-placement.json` and remembers whether the window was maximized. Keep fullscreen geometry out of this state and keep placement out of editor preferences and projects.

## Make a change

Use the [development guide](development.md) for engineering standards, the normal edit/test loop and targeted subsystem checks. [Diagnostics](diagnostics.md) covers sample-dependent, numerical, export and presentation exercises; [native development](native-development.md) covers native scheduling, build reuse and runtime limits. [Build and delivery](build-and-delivery.md) explains the automated local setup/check/package workflow, native build ownership and local-package versus public-release boundaries.

The supported platforms are macOS on Apple Silicon and Windows 11 on x64. Local RAWs and generated photographic outputs are private, ignored inputs/products—not contributor prerequisites or repository fixtures to upload.

For Repair and Find dust, see the [editor workflow](editor.md#repair-and-find-dust). The [detector training guide](../scripts/find-dust/README.md) explains how source-space suggestions are ranked and how to refit the embedded model.
