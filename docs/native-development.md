# Native development

The [RAW package](../crates/raw/src/lib.rs) identifies and decodes the capture. [Source acquisition](../crates/source/src/lib.rs) schedules this work and shares immutable results. [Development](../crates/core/src/photographic/camera/development.rs) starts the photographic calculation on the GPU. After [native setup](build-and-run.md#build-and-run), `cargo test --locked -p antitone-source --features dng-sdk` exercises acquisition without a GPU. Use the [photographic tests](../tests/fixtures/raw/README.md) to check the resulting light.

## Editor scheduling

The [loader](../crates/source/src/loader.rs) joins matching demands, taking their highest live priority. Its two workers select foreground, visible-thumbnail, then eager requests. A pending foreground request can use a free worker beside a running decode and prevents new background work from starting. Cancelling one consumer releases its demand; running native calls can finish and supply other consumers. [Cache pressure](editor.md#retention-settings-and-pressure) controls optional retention separately.

Identification resolves the route without keeping a decoder open. Each decode owns its mutable handles locally and returns Rust-owned data. The [DNG bridge](../crates/dng-sdk/native/dng_bridge.cpp) serializes SDK transactions process-wide. The loader admits one SDK decode at a time so a second worker can still serve LibRaw. At the start of a [LibRaw decode](../crates/raw/src/raw/capture/libraw.rs), the OpenMP team size allows for other active LibRaw calls, reserves two CPUs where possible and caps the team at eight. Starting another call does not resize a running team.

## Embedded optics capture

During open, the [LibRaw bridge](../crates/raw/native/raw_bridge.cpp) forwards tag callbacks and supplies a bounded copy that restores the stream position. The [Rust optics adapter](../crates/raw/src/raw/optics.rs) collects candidate tags, then matches Sony and Nikon directories to the offset of the sensor image LibRaw selected. Tiled TIFF uses the offset table's location rather than its first tile's location; Panasonic RW2 uses LibRaw's separate Panasonic tag namespace. Source metadata retains one interpreted vendor variant, not the callback stream or the candidate buffers. Direct SDK DNG reads its own opcodes.

## RAW unpacking

The [capture API](../crates/raw/src/raw/capture.rs) separates header inspection from decoding. Both report the unrotated measurement raster, active support and active-relative frame. Decode also supplies Rust-owned integer sites or interleaved camera RGB, with calibration and ordered corrections still to apply. The CFA repeats from the stored raster origin, black levels from the active origin. LibRaw supplies active rows; [SDK Stage 1](../crates/dng-sdk/src/sensor.rs) retains inactive margins because defect locations and first-list corrections can address them. Profile matrices consume unbalanced camera light; a fixed camera-to-sRGB matrix needs the chosen gains separately.

With `dng-sdk`, a [DNG declaration](../crates/dng-sdk/src/identify.rs) selects the SDK regardless of file extension. Unsupported declared files fail on that route. The bridge accepts compatible integer Bayer and three-plane LinearRaw. It extracts gain maps in Lists 1 and 2, Bayer defects in List 1 and rectilinear warps in List 3. Unsupported optional opcodes are skipped; unsupported required operations fail. The [profile data](../crates/dng-sdk/src/profile.rs) and opcode parameters survive the transaction. The SDK does not build the photographic result.

For other files the [RawSpeed adapter](../crates/raw/native/rawspeed/adapter.cpp) offers sensor samples through LibRaw's RawSpeed3 handoff. Unsupported files, decoder errors and incompatible rasters retain LibRaw's unpacker. Compressed Phase One uses LibRaw directly for its row and column black tables and corrected white level.

The adapter checks the uncropped integer raster's dimensions, channel count, CFA storage and pitch against LibRaw. It disables RawSpeed crop, bad-pixel interpolation, DNG opcodes, Fuji rotation and Phase One corrections. Curve-bearing codecs use LibRaw's lookup without RawSpeed dithering. The bridge reads ordinary Bayer and X-Trans rows directly where possible. Formats requiring decoder-specific layout or correction use LibRaw's raster preparation before copying the measurements. Capture storage outlives both native owners.

Native setup checks sample ownership, curves and actual LibRaw adoption and rejection against the fallback's sensor codes, levels and CFA at one and four threads. Debug `RAW unpack` events identify backend and provider status (`-2`: no attempt, `0`: accepted, `5`: unsupported/layout rejection, other values: provider failure).

## Interpreting hardware scaling

Measure decode and photographic execution separately. A native thread budget does not parallelize every codec: LibRaw 0.22.3's fallback `sony_ljpeg_load_raw()` walks lossless-JPEG tiles and rows serially. GPU execution depends on the requested region, neighbourhoods, concurrent submissions and retained results.

The [overlap diagnostic](../crates/source/src/loader/tests.rs) measures solo decodes, background overlap and foreground demand beside queued and running work on two Sony files. It compares captured sites and source facts across schedules. Timings describe that machine and workload:

```sh
ANTITONE_RAW_SAMPLES=/absolute/samples cargo test --locked --offline --release \
  -p antitone-source --features native \
  --lib composed_native_overlap -- --ignored --nocapture
```

## Reusing native builds

Separate worktrees can use existing compatible dependencies without a second bootstrap. Set `LIBRAW_SOURCE` to the LibRaw source/build directory containing its static library: `lib/libraw_r.a` on macOS or `lib/libraw_static.lib` on Windows. Tests with `ocio-reference` and reference tools accept `OCIO_PREFIX` pointing to an installed macOS prefix containing `include/` and `lib/`. Use `cargo test` or `cargo run` for the Rust targets so Cargo supplies the reference library to the loader. Use absolute paths. These are build/probe overrides; `setup-native.sh` still builds the pinned checkout-local dependencies.

The LibRaw build directory includes the [archive hash](../crates/raw/native/libraw/source.txt) and RawSpeed-enabled variant. RawSpeed/pugixml and LLVM OpenMP have separate [source](../crates/raw/native/rawspeed/pins.txt) and [runtime](../native/openmp/pins.txt) pins. Re-run native setup after pin or adapter changes, and reuse only matching builds.

RawSpeed's installed headers/libraries and OpenMP remain at their checkout-local prefixes, even with `LIBRAW_SOURCE`. Matching ignored native-cache links can share these dependencies. macOS uses `openmp-<version>-install`; Windows uses `openmp-<version>-windows-x64-install`, with Cargo staging its DLL beside build/test executables. Do not substitute a system/Homebrew or Visual Studio OpenMP runtime: the RAW components need the same LLVM runtime for scoped thread budgets. Little CMS is built statically through Cargo; `LCMS2_LIB_DIR` is not a supported override. Different native versions/settings require compatibility and numerical validation, not just a successful link.

## Repeated editor switching and busy input

[The switching diagnostic](../crates/editor/src/editor/thumbnails/switch_observation.rs) exercises production source-card input, backend/thumbnail workers and offscreen GPU callbacks. It keeps two 8704×6144 sources (`DSC04378.ARW`, `DSC04393.ARW`) under 1100 MiB CPU/16 MiB GPU optional limits, with fresh temporary thumbnails. Two rapid pending replacements precede 17 accepted physical views. The diagnostic drains thumbnail continuations and waits for submitted GPU work before the final resource sample. It does not launch a window, edit samples or persist preferences.

```sh
ANTITONE_SWITCH_SAMPLES=/absolute/path/to/samples \
  cargo test --locked --offline --release -p antitone-editor --lib \
  editor::thumbnails::switch_observation::retained_source_switching_and_busy_input \
  -- --ignored --exact --nocapture
```

The [measurement helper](../tests/support/cache_observation/mod.rs) samples process footprint, resident memory and native GPU allocations. Native calls are noninterruptible, and sampled peaks are not exact maxima. Production cache admission uses [fixed preferences](editor.md#responsiveness-and-optional-caches).

The exercise counts source-provider requests after cache lookup and checks retained physical source identity across accepted visits. It reports Ready delivery and physical-view readiness separately. An unchanged retained source does not imply cached physical AP1 or original comparison output. Offscreen/single-pass measurements do not establish physical display latency or default-budget whole-roll residency.

## Runtime and acceptance limits

`otool -l .cache/native-deps/openmp-22.1.8-install/lib/libomp.dylib` should report `@rpath/libomp.dylib` and minimum OS 14.0; `otool -L` should show only system dependencies. The [local delivery workflow](build-and-delivery.md) copies OpenMP into the app, replaces checkout search paths with bundle-relative loading and verifies the extracted ZIP. Cargo-built binaries still use the local native prefix. Runtime inspection and relocated execution do not establish clean-machine/macOS-14 execution or public-release clearance.
