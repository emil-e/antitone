# Native development

The [RAW development package](../crates/raw/src/lib.rs) owns decoder routing, native leases, and embedded optics, with optional Bayer acceleration. Core owns work scheduling, source identity and photographic interpretation. After [native setup](build-and-run.md#build-and-run), `cargo test --locked -p antitone-raw --features dng-sdk` runs authored Bayer and LinearRaw cases without a GPU. Add `gpu` to exercise Bayer acceleration with a real device.

## Editor scheduling


The editor's two [native owners](../src/source/loader.rs) at most serve foreground, visible-thumbnail and eager demand; each owner runs one synchronous unpack/development call at a time and keeps its own mutable RAW handles, so started work stays with its owner between phases. A pending foreground demand can start beside a running call on the free owner, while background work starts only while no foreground demand exists. Every editor development uses the foreground thread cap and CPU reservation; concurrent owners split that budget at each call. Optional retention and prefetch follow [cache pressure policy](editor.md#retention-settings-and-pressure), independently of native concurrency. The async source loader owns these workers and joins matching captured source keys across document caches. Priority travels with each acquisition through the cache; cancellation and immutable result ownership remain independent per consumer.




Worker-local ownership is a deliberate conservative boundary, not a LibRaw mandate: concurrent mutable use breaks the bridge's lend contract, while sequential thread migration is unaudited (the pinned source uses no thread-local state); relaxing it takes a migration audit, the lend contract revalidated across calls, and DNG SDK/XMP transaction serialization reviewed. Overlap trades contention during concurrent calls for roll throughput while keeping mutable ownership simple: worker-local handles, no general scheduler. Standalone APIs retain their explicit priority budgets.


The editor's direct-DNG route uses that same budget inside one SDK transaction, not a second source queue. SDK warp tiles can execute in parallel; workers join before cleanup/publication, and other SDK stages remain serial. The [bridge](../crates/dng-sdk/native/dng_bridge.cpp) serializes SDK transactions process-wide, so an SDK development step holds native execution exclusively instead of taking a split team: a second owner cannot overlap it, and a waiting SDK step cannot halve the team of the call that is actually running. Overlap therefore carries roll throughput through LibRaw decode, and SDK work keeps the throughput a single owner gives it. Header inspection during open is a serialized single-threaded transaction, so it has no team to divide.

## Embedded optics capture

During open, the [LibRaw bridge](../native/raw_bridge.cpp) forwards tag callbacks and supplies a bounded copy that restores the stream position. The [Rust optics adapter](../crates/raw/src/raw/optics.rs) collects candidate tags, then matches Sony and Nikon directories to the offset of the sensor image LibRaw selected. Tiled TIFF uses the offset table's location rather than its first tile's location; Panasonic RW2 uses LibRaw's separate Panasonic tag namespace. Source metadata retains one interpreted vendor variant, not the callback stream or the candidate buffers. Direct SDK DNG reads its own opcodes.

## RAW unpacking

The [RawSpeed adapter](../native/rawspeed/adapter.cpp) supplies sensor samples through LibRaw's RawSpeed3 handoff; LibRaw retains metadata interpretation and development. Eligibility follows codec support, not camera make. LibRaw's enabled families and additional modern codecs in the [bridge](../native/raw_bridge.cpp) attempt RawSpeed under its format/camera support checks. Unsupported files, decoder errors and incompatible rasters retain LibRaw's original unpacker. Direct SDK DNG routing remains separate.

Before publishing pixels, the adapter checks the uncropped integer raster's dimensions, channel count, CFA storage and pitch against LibRaw. It disables RawSpeed crop, bad-pixel interpolation, DNG opcodes, Fuji rotation and PhaseOne corrections. Curve-bearing codecs use LibRaw's lookup without RawSpeed dithering. Each native owner retains its own decoded image, not a decoder borrowing the temporary file buffer; retained-source accounting includes that pixel backing. Only the embedded, immutable camera database is shared.

Normal native setup runs authored sample/curve/ownership checks and actual LibRaw adoption/rejection with exact sensor and DHT parity at one and four threads. Debug `RAW unpack` events identify the selected backend and provider status (`-2`: no attempt, `0`: accepted decode, `5`: unsupported/layout rejection, other values: provider failure).

## Bayer GPU development

The editor supplies source loading with the host's device and guarded queue. The loader configures [DHT acceleration](../native/dht/README.md) for its workers. LibRaw lends a prepared Bayer RGBG image only during synchronous development; the callback is cleared before return, including exceptional exits. Successful GPU work replaces the image after completed readback, then native highlight handling and embedded lens reconstruction continue. Unsupported layouts and unavailable acceleration retain LibRaw development. Standalone native APIs without a supplied accelerator remain CPU-only; SDK DNG and non-Bayer paths are unchanged.

One shared loader serializes GPU demosaicing. The [accelerator](../crates/raw/src/raw/demosaic/gpu.rs) runs the compute passes over the whole frame, but batches upload, buffer initialization and readback separately. The worker completes each batch before submitting the next, using callbacks and nonblocking device polls: a blocking wgpu poll can hold a device lock needed by presentation.

The editor caps the accelerator's working allowance at the smaller of one quarter of physical RAM and 3 GiB. This covers full-frame buffers, readback and one upload staging batch. Pipelines survive calls; scratch is call-owned and independent of optional image retention. After taking its execution lock, the accelerator checks whether the host permits new GPU work. The editor defers it under warning or critical memory pressure. When deferred, limited by the device, or unable to complete GPU work, the decoder falls back to CPU DHT without publishing partial output. `gpu_bayer_demosaic` debug events identify successful acceleration; rejection events explain CPU fallback.

## Interpreting hardware scaling

The CPU thread budget does not parallelize every native phase. In the LibRaw 0.22.3 fallback, `sony_ljpeg_load_raw()` walks lossless-JPEG tiles and rows serially. Bayer DHT parallelizes independent reconstruction rows; its hot-pixel correction and final direction refinements update neighbours in place and execute in scan order. Its padded f32 RGB and direction-byte workspace costs roughly 13 bytes per source pixel, independent of team size, and is released before source publication. Concurrent owners each need that workspace, outside optional retention limits. The [bridge](../native/raw_bridge.cpp) scopes the same thread budget around RawSpeed unpack and LibRaw development. Both use one pinned LLVM OpenMP runtime; Windows RAW components compile with Visual Studio's Clang tools. Other source formats and the SDK have different costs.

Measure unpack and development separately before changing the eight-thread cap or adding owners. Faster unpacking leaves the CPU fallback's serial passes intact; GPU development has its own submission, transfer and working-storage costs. More development threads can shorten only the parallel portion; independent-source overlap uses separate mutable owners, foreground-yield checks and a shared thread budget. A native team budget describes participating threads, not CPU/GPU occupancy.

The maintained CPU-only `composed_native_overlap_throughput_and_foreground_latency` diagnostic measures the native schedule at production priorities on real sources: a solo development, two overlapped background ones, and foreground demands arriving beside queued and in-flight background work. It reports wall times and per-image contention, fails unless every schedule reproduces the solo development pixel for pixel, and each run prints the pressure reading it observed. The `raw_development` events in a [debug session log](diagnostics.md#collecting-a-session-log) report the thread team passed to each successful LibRaw call, confirming that the budget split reached the native call. Treat the timings as observations for that machine and source class, not acceptance thresholds:

```sh
ANTITONE_RAW_SAMPLES=/absolute/samples ANTITONE_LOG=debug \
ANTITONE_LOG_DIR="$PWD/.cache/logs" cargo test --locked --offline --release \
  -p antitone --features gpu,raw,project,render,logging \
  --lib composed_native_overlap -- --ignored --nocapture
```

When high-end hardware is unavailable, report conditional projections rather than measured speedups. A simple model separates unaccelerated decode/host/queue time from scalable processing time: `T_projected = T_unaccelerated + T_scalable / r`, where `r` is an explicitly assumed stage-speed ratio, not the ratio of advertised core counts. Matched local thread trials can constrain that assumption but do not validate another chip's memory bandwidth, scheduling, thermals, GPU feeding or mixed-load responsiveness. Keep hardware scaling acceptance open until those observations exist.

## Reusing native builds

Separate worktrees can use existing compatible dependencies without a second bootstrap. Set `LIBRAW_SOURCE` to the LibRaw source/build directory containing its static library: `lib/libraw_r.a` on macOS or `lib/libraw_static.lib` on Windows. Tests with `ocio-reference` and reference tools accept `OCIO_PREFIX` pointing to an installed macOS prefix containing `include/` and `lib/`. Use `cargo test` or `cargo run` for the Rust targets so Cargo supplies the reference library to the loader. Use absolute paths. These are build/probe overrides; `setup-native.sh` still builds the pinned checkout-local dependencies.

Normal setup applies the same [pinned DHT correction and regression checks](../native/libraw/README.md) on both platforms, using Git and verifying the complete source file against [known hashes](../native/libraw/dht-hashes.txt). If a change to either RAW developer affects cached camera pixels or framing, bump the [disk thumbnail cache revision](../crates/editor/src/thumbnails/disk.rs). LibRaw build directories include the correction hash and RawSpeed-enabled variant. RawSpeed/pugixml and LLVM OpenMP have separate [source](../native/rawspeed/pins.txt) and [runtime](../native/openmp/pins.txt) pins. Re-run native setup after pin or adapter changes, and reuse only matching builds.

RawSpeed's installed headers/libraries and OpenMP remain at their checkout-local prefixes, even with `LIBRAW_SOURCE`. Matching ignored native-cache links can share these dependencies. macOS uses `openmp-<version>-install`; Windows uses `openmp-<version>-windows-x64-install`, with Cargo staging its DLL beside build/test executables. Do not substitute a system/Homebrew or Visual Studio OpenMP runtime: the RAW components need the same LLVM runtime for scoped thread budgets. Little CMS is built statically through Cargo; `LCMS2_LIB_DIR` is not a supported override. Different native versions/settings require compatibility and numerical validation, not just a successful link.

## Repeated editor switching and busy input

[`editor_switching_observation.rs`](../native/editor_switching_observation.rs) exercises production source-card input, backend/thumbnail workers and offscreen GPU callbacks. It keeps two 8704×6144 sources (`DSC04378.ARW`, `DSC04393.ARW`) under 1100 MiB CPU/16 MiB GPU optional limits, with fresh temporary thumbnails. Two rapid pending replacements precede 17 accepted physical views. The diagnostic drains thumbnail continuations and waits for submitted GPU work before the final resource sample. It does not launch a window, edit samples or persist preferences.

```sh
ANTITONE_SWITCH_SAMPLES=/absolute/path/to/samples \
  cargo test --locked --offline --release -p antitone-editor --lib \
  editor::thumbnails::switch_observation::retained_source_switching_and_busy_input \
  -- --ignored --exact --nocapture
```

The [measurement helper](../native/cache_observation.rs) samples process footprint, resident memory and native GPU allocations. Native calls are noninterruptible, and sampled peaks are not exact maxima. Production cache admission uses [fixed preferences](editor.md#responsiveness-and-optional-caches).

The exercise counts source-provider requests after cache lookup and checks retained physical source identity across accepted visits. It reports Ready delivery and physical-view readiness separately. An unchanged retained source does not imply cached physical AP1 or original comparison output. Offscreen/single-pass measurements do not establish physical display latency or default-budget whole-roll residency.

## Runtime and acceptance limits

`otool -l .cache/native-deps/openmp-22.1.8-install/lib/libomp.dylib` should report `@rpath/libomp.dylib` and minimum OS 14.0; `otool -L` should show only system dependencies. The [local delivery workflow](build-and-delivery.md) copies OpenMP into the app, replaces checkout search paths with bundle-relative loading and verifies the extracted ZIP. Cargo-built binaries still use the local native prefix. Runtime inspection and relocated execution do not establish clean-machine/macOS-14 execution or public-release clearance.
