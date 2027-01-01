# Architecture

> Express relationships in the program's structure instead of repeatedly maintaining them through procedure.

Correctness should follow naturally from the shape of the program, rather than from everyone remembering to coordinate things correctly. These principles guide design decisions; existing implementation is not an exemption from them. [Development](development.md) covers engineering and verification; the [topic guides](README.md) explain photographic and feature behavior.

## Fundamentals

### Give responsibilities meaningful owners

Ownership should express responsibility, not merely where data happens to be stored. It should be clear who maintains a thing's guarantees, who may change it, and who is responsible for ending it.

Put related state, behavior and obligations together when they share a reason to exist. Give genuinely independent responsibilities independent ownership.

### Make lifetime dependencies structural

When something exists only on behalf of an owner, its usable lifetime should follow that owner. Beginning, transferring and ending ownership should naturally establish, transfer and release the corresponding obligations.

This is the RAII mentality beyond resource cleanup: ordinary program structure carries the lifecycle. Cleanup should follow ownership, rather than depend on every exit path remembering what to undo. Things with different lifetimes need an explicit relationship, rather than being kept alive together for convenience.

### Establish invariants by construction

Prefer representations and interfaces that naturally preserve valid relationships. Make invalid situations difficult to create instead of relying on repeated checks to detect them or repair them afterwards.

Checks remain necessary at boundaries where facts are uncertain or outside the program's control. Distinguish validating genuine uncertainty from continually checking relationships that the program itself could guarantee.

### Keep authority unambiguous

A fact should have a clear authoritative home. Derive what follows from it rather than maintaining several independent accounts that must stay synchronized.

Multiple representations can be useful, provided their meanings and relationship are explicit. The problem is competing authority or redundant bookkeeping, not copying data in itself.

### Enable local reasoning

A component should be understandable through its own responsibilities and contracts. Using or changing it should not require knowing all of its consumers, their internal state, or their cleanup obligations.

Good encapsulation lets someone safely ignore implementation details. Dependencies and effects should be apparent at the boundary rather than hidden in ambient state or distant conventions.

### Compose coherent behavior

Build larger behavior from parts with clear meanings and useful contracts. Boundaries should follow responsibilities and purpose, not merely technical stages or superficial similarities.

When an action naturally consists of a sequence, express that sequence coherently. Other parts of the program should not have to reconstruct where it was, what it meant, and how to resume it. Introduce independent coordination when there is genuine independence to represent.

### Prefer the least machinery that expresses the design

An abstraction earns its place by reducing what a reader must understand or coordinate. More types, layers, indirection or genericity do not automatically produce better structure.

Prefer names that reveal intent and focused operations that explain the whole. Measure simplicity by the number of independent concepts and relationships, not just by line count or the amount of code moved behind an interface.

### Applying the principles

Use judgment, not maximal enforcement through types or a single architectural template. Ask:

- Does the structure tell us who is responsible, and for how long?
- Which guarantees follow from the representation, and which depend on discipline elsewhere?
- How much unrelated machinery must someone understand to change this part safely?
- Does an abstraction remove complexity, or merely relocate it?

## Current execution model

Antitone is a Rust application with native RAW bridges and wgpu. The boundaries below describe its current mechanisms, not a required feature layout or universal task/service abstraction. [README](README.md#module-map) maps the implementation.

The [host](../crates/editor/src/platform/host.rs) owns the UI thread. [Application tasks](../crates/editor/src/application.rs) advance outside painting. Task handles own cancellation and expose completed outputs. `Executor` schedules work and requests repaint without access to the application model. Task completion alone does not repaint; `UiContext` updates notify after releasing the model borrow.

Features that need a [file picker](../crates/editor/src/editor/file_picker.rs) receive it separately. The feature owns what happens after selection; the picker reserves input until dismissal even if the feature goes away. On macOS it presents a sheet attached to the host window, avoiding a nested event loop that could re-enter winit’s callback.

The editor’s cloneable [Context](../crates/editor/src/editor/context.rs) combines `Executor` with weak handles for dialogs, activities and status. A workflow can keep it across awaits without retaining the presenters or gaining access to `Editor`. Pass photographic inputs and services separately: [measurement](../crates/editor/src/editor/measurement.rs), for example, takes the work to run alongside the context that supplies cancellation and feedback.

Capture operation inputs and edit targets at the relevant action. Where a workflow needs the application model, use short `UiContext` transactions around awaits. Validate candidates before promotion; accepted edits and their history form one transaction. Never hold an Editor or UI borrow across an await, or perform RAW development, GPU waits or file IO in a paint callback. Shutdown destroys pending futures before retiring host/GPU state.

### Scopes: nested, disposable UI state

The [document scope](../crates/editor/src/editor/document_scope.rs) owns [Editing](../crates/editor/src/editor/editing/session.rs), [Viewer](../crates/editor/src/editor/viewer.rs) and caches. Editing owns the registered document, history and saved baseline. Its weak reader and writer handles let features observe or edit a live document without keeping it open. [Photographic snapshots](../crates/editor/src/editor/document.rs) combine a project version with each photo’s registered facts. Tools apply private drafts to the snapshots they present, keeping document reads independent of the installed tool.

Viewer owns [roll selection](editor.md#select-and-remove-roll-photos) and the current [photo scope](../crates/editor/src/editor/photo_scope.rs). Changing the active photo replaces that scope, including the [photographic view](editor.md#a-stable-working-view-while-grading) and its interactions. A Viewer handle follows browsing; a PhotoView handle expires with its owner, even when revisiting the same photo. The [tool host](../crates/editor/src/editor/tool.rs) keeps unfinished interactions exclusive. A document-owned tool can span visits; dropping a photo scope retires only its own work. [Editor](editor.md#accepted-state-and-drafts) describes their actual admission and navigation behavior.

### Services and workers

Synchronous work runs through [the blocking pool](../crates/core/src/background.rs); each job retains its captured inputs and returns panics as errors. [Native owners](native-development.md#editor-scheduling) keep mutable RAW handles worker-local. Resource ownership can justify a service; stateless work can remain an ordinary function.

### Capture acquisition and retention

[RAW decoding](../crates/raw/src/raw/capture.rs) supplies immutable sensor measurements, calibration and correction data. [Capture acquisition](../crates/capture/src/lib.rs) owns [capture identity](projects.md#source-interpretation-and-identity), compatible leases and optional retention. Both build independently of the GPU and image evaluation. The [camera calculation](../crates/core/src/photographic/camera/development.rs) takes that capture into the photographic graph.

`CaptureProvider` supplies headers, [LoadedCapture](../crates/capture/src/pixels.rs) leases and embedded previews. The editor’s [CaptureCache](../crates/capture/src/provider.rs) wraps [CaptureLoader](../crates/capture/src/loader.rs). Inspections and Capture Time lookups join by file identity; a date can come from an existing inspection without unpacking the sensor. Decodes use the captured locator and verify the result against the inspected facts. Digital, Negative and source inspection share the same capture. Joined requests share the highest active priority. Cancellation and eviction preserve other consumers’ leases. Registered RAWs are treated as immutable across sessions.

A [CaptureProxy](../crates/capture/src/pixels.rs) holds reduced unbalanced camera light on the CPU. [CaptureProxies](../crates/capture/src/capture_proxies.rs) shares the document’s [PixelCache](../crates/capture/src/cache.rs) with capture acquisition. It can reuse a [disk entry](../crates/capture/src/capture_proxies/disk.rs), sample a live capture or acquire one. Core supplies the [sampling calculation](../crates/core/src/photo_acquisition/proxy.rs); concurrent requests for that capture share the work. Changes to stored samples, framing or encoding require a new disk format identifier.

The document’s [GpuCaptureProxies](../crates/core/src/rendering/preview/capture_proxies.rs) lets [Viewer and navigation cards](editor.md#fast-feedback-is-not-authoritative-data) share one `GpuCaptureProxy` per compatible source key and GPU device. RGB sources combine the reduced samples from their constituent captures; only the individual capture proxies enter the disk cache. It joins concurrent uploads and tracks live inputs through weak references. Consumers own the uploads, so reuse needs neither a retained CPU copy nor a separate GPU cache. [Editor retention](editor.md#responsiveness-and-optional-caches) and [native scheduling](native-development.md#editor-scheduling) explain current policy.

[Photographic acquisition](../crates/core/src/photo_acquisition/mod.rs) resolves a photo’s whole source. A [SourceKey](../crates/core/src/source_recipe/native.rs) preserves the grouping and order of inspected capture keys. Loading it leases the captures through the same provider. [Source construction](../crates/core/src/photographic/graph/source.rs) gives downstream processing one linear image value regardless of the number of inputs.

Selection, export and graded thumbnails share [Digital starting exposure](processing.md#digital-starting-brightness). Each [photo registration](../crates/core/src/photo_acquisition/facts.rs) owns the saved or lazily measured exposure independently of pixel retention. Camera inspection alone leaves it unset. Reusing a capture across documents does not transfer an exposure between registrations.

### Cooperative cancellation

A [background wait](../crates/core/src/background.rs) owns a cancellation signal for its job. Retirement withdraws continuation rights; physical work retains inputs through safe cleanup and checks stop at appropriate boundaries. Explicit Cancel can retain the continuation for acknowledgement. A departing acquisition consumer does not cancel independent joined consumers. Represent cancellation distinctly from failure, and preserve already-committed side effects as successes. [Editor](editor.md#working-feedback-follows-what-remains-usable) owns the interaction choices; [output](colour-and-output.md#render-and-encode-a-file) owns file publication.

### Native and GPU ownership

The host requests one device and a cloneable [guarded queue](../crates/gpu/src/submission.rs) for GPU consumers. The [GPU runtime](../crates/gpu/src/lib.rs) supplies device and submission mechanics; [photographic limits](../crates/core/src/gpu.rs) belong to its consumer. The queue owns the lock shared by submission and surface configuration. Encoding, uploads, polling and completion waits stay outside the lock. wgpu completion and mapping callbacks can run under it and must not re-enter submission. Blocking GPU waits run off the UI thread. Jobs and recorded commands retain resources through their actual use, independently of optional cache ownership. Cache budgets limit optional retention; bounded work units and concurrency control active work separately. [Output](colour-and-output.md) and [native development](native-development.md) own the detailed contracts.

[Editor startup](../crates/editor/src/editor.rs) shares one device-scoped evaluation context and Look cache with [preview rendering](../crates/core/src/rendering/preview/renderer.rs). The renderer prepares immutable display transforms at startup and reports failures only to display consumers. The evaluator compiles programs on demand. Numeric queries and scene-linear exports need no display transform.

The evaluator owns submission for [GPU image requests](processing.md#what-gets-computed-and-reused), including [resident camera cards](editor.md#scheduling-and-readiness). A [`GpuImage`](../crates/evaluation/src/evaluation/context/prepared/delivery.rs) is ready for subsequent work on the same queue. Its `Completion` tracks only outstanding work submitted for that delivery: reusing a buffer alone adds none, even if its producer is still running. Poll the device to drive callbacks. CPU access requires a separate readback.

Rendering, photographic measurements, repair inputs and validation lower captured intent through shared [photographic components](processing.md#input-and-grading-have-separate-contracts). Preparation supplies missing capture facts. Each consumer requests the calculation it needs and owns publication of its result. Analyze and interactive fitting author proposed interpretation or grading from source evidence through those same mathematical operations.

### Pixel stages and spatial support

[Recipes](processing.md#one-complete-image-recipe) capture complete photographic intent. The [composition](../crates/core/src/photographic/graph/composition.rs) defines photographic order, starting with RAW development. Quality choices identify where an approximation may enter, such as a proxy in place of original camera light or grading after view reconstruction. [Image evaluation](../crates/evaluation/src/evaluation.rs) plans their operations and resources, using stored arguments without replacing upstream definitions. The evaluator package depends on the shared GPU runtime; photographic stages and their consumers depend on the evaluator. Each stage declares its upstream neighbourhood on an explicit raster grid. Propagate support backwards and use the declared grid pitch rather than recomputing it from rounded geometry. Only actual source bounds extend constantly for filtering: viewport, composition and tile edges retain their declared neighbours. Extract the requested output after processing. Spatial, pointwise and colour-space operations compose in the same graph. The normal canvas applies MTF, halation and footprint-aware grain on its presentation grid. Measurements and repair inputs use their own declared grids. Preserve the distinction between original-sample execution and view approximations described in [processing](processing.md#physical-view-processing-is-an-approximation) and [geometry](geometry.md#process-before-averaging).
