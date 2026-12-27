# Local build and delivery

The [build and run](build-and-run.md) guide owns prerequisites and commands. Local packaging produces a macOS `.app` and ZIP on Apple Silicon and a portable ZIP on Windows x64; Linux packaging is not implemented. [Continuous integration](#continuous-integration) verifies both platforms, and tagging publishes both application packages.

## Build ownership

Cargo builds Rust and selects native dependencies. The [`antitone-raw` package](../crates/raw/Cargo.toml) builds the LibRaw bridge and consumes the [`antitone-dng-sdk` package](../crates/dng-sdk/Cargo.toml), which builds its own bridge and invokes CMake/Ninja for the vendored Adobe SDK. The [editor package](../crates/editor/Cargo.toml) enables both acquisition backends and owns the executable's OpenMP runtime lookup and Windows icon. The numerical core builds without native libraries or the desktop stack.

Crate-specific bridges, resources and build inputs live with their crates. The root `native/` holds shared build support, OpenMP pins, the bridge logger and the [highlight repair](../native/raw-development/highlights.h) used by both RAW backends.

LibRaw/RawSpeed/pugixml/OpenMP and the [OCIO reference](../crates/ocio-reference/Cargo.toml) use the maintained native setup scripts. Only tests and [authoring/diagnostic tools](../scripts/ocio-tools/Cargo.toml) link OCIO. RawSpeed and its embedded camera database have no runtime resource lookup; Cargo compiles the small C++20 unpack adapter against the installed headers. Their archives are pinned and SHA-256 checked before extraction/building. The SDK is already source in the checkout, with provenance and per-file checksums; its native library is assembled from source libraries rather than an Adobe validator executable's object cache.

`cargo xtask` is a small host-side orchestration crate, independent of application/native dependencies. It sequences the existing setup/format/package tools and Cargo commands. The Python standard-library packager remains responsible for macOS bundle metadata, dependency loading, notices and archive verification. Neither layer implements an incremental build engine. `build.rs` never downloads SDK source, installs tools, packages or signs the app.

## Checks and environment

The `cargo xtask` setup/check/package sequence below is the macOS workflow. Windows uses the PowerShell setup and packaging scripts in [build and run](build-and-run.md#windows), with ordinary Cargo commands for verification.

`setup` checks tools, runs native setup, installs pinned Ruff/clang-format into a local Python environment and installs the revision-pinned WGSL formatter locally through Cargo. `setup-native` stops after native setup; jobs that do not format sources use it. Rustup selects the checked-in Rust toolchain. All generated tools/dependencies stay in ignored storage or Cargo's normal cache; no system installation is performed.

`check` runs authored-source formatting, contributor-tool and package-boundary tests, numerical core tests, standalone RAW development, DNG SDK, GPU runtime and evaluator tests, production editor tests/lints, all-feature reference tests/lints, OCIO tools tests and release-profile composed UI tests. The production package verifies its runtime dependencies separately. No private samples are needed. Ignored photographic/resource diagnostics and explicitly launched native-window exercises remain separate, as described in [development](development.md).

Metal tests require a Metal device. Missing hardware is a verification failure/limit, not a reason to silently skip tests. The automated pipeline does not establish photographic, physical-input, native-window or actual macOS-14 acceptance. Relocated-package smoke checks run the bundled executable without opening an editor window.

Use `DEVELOPER_DIR` to select Xcode and the normal Cargo target-directory override if desired. Record tool versions when evaluating a build. The scripts do not alter your selected global Xcode or Rust default. Exact binary reproducibility is not the objective; a defined environment and pinned inputs should produce an equivalent working package.

## Package boundary

On Windows, `scripts/package-windows.ps1` stages `antitone.exe`, the Visual C++ CRT and LLVM OpenMP DLLs, and component notices. It rejects missing or mixed OpenMP imports, checks archived file hashes after extraction to a fresh path with spaces, and runs version and Burn CPU inference checks in both locations. A `SHA256SUMS` file accompanies the ZIP; keep the DLLs beside the executable when moving the folder.

On macOS, `package` first builds the production editor, then creates the bundle in staging. The packager accepts system libraries plus the explicitly bundled OpenMP library; unexpected non-system dependencies fail, including OCIO. It removes checkout-local search paths, installs a bundle-relative runtime path, copies notices and signs the runtime/app ad hoc. It never modifies the Cargo-built executable in place.

Both packages include a production Cargo dependency-license inventory. The Mac app also includes version/toolchain/source-state metadata, with an archive SHA-256 beside the ZIP. `verify-package` extracts the ZIP outside the checkout, checks libraries, search paths and signature, then executes it with an isolated home and no inherited loader overrides. Both headless inference checks use Burn's CPU backend so they can run without a GPU. They exercise the embedded models; the GPU backend needs separate hardware checks.

Both platforms ship [the Lightroom plug-in](../integrations/lightroom/README.md) inside the application ZIP. The [shared packager](../scripts/lightroom_package.py) stages only allowlisted files, stamps the app version and records component checksums. On macOS this happens before signing. Staged and relocated checks compare the plug-in with the executable's version and protocol and verify the file inventory and checksums. See the [Lightroom walkthrough](../guide/lightroom.md) for installation.

Ad-hoc signing permits local execution; it provides neither Developer ID identity nor notarization/Gatekeeper distribution approval. The package identifier is still development-local and file associations are not configured.

## Fresh-checkout exercise

Run the platform's [setup, checks and packaging](build-and-run.md) in a checkout with no `target/`, `.cache/` or native-prefix overrides. Preinstalled developer tools and normal Cargo/rustup download caches are allowed prerequisites; project build artifacts are not. To validate cold acquisition as well, use empty download caches and network access. Do not describe archive-seeded or reused-prefix checks as a successful cold-download exercise.

Re-run after preparation to check that setup/building is repeatable. A separate relocated-package check establishes the bundle's loading independence, not clean-machine or minimum-OS compatibility. Retain the relevant command results and limits when reporting verification.

## Continuous integration

Development is pull-request based: change work happens on task branches, opens a PR into `main`. Platform workflows [macos.yml](../.github/workflows/macos.yml) on `macos-15` (Apple Silicon) and [windows.yml](../.github/workflows/windows.yml) on `windows-latest` x64 cover the application; [lightroom.yml](../.github/workflows/lightroom.yml) exercises Lua 5.1 SDK mocks on Linux without Lightroom. They also run on pushes to `main` and manual dispatch.

CI covers the hardware-independent subset only. The split of responsibility:

| Verification | Where it runs |
| --- | --- |
| Authored-source formatting, documentation links, contributor-tool and package-boundary tests | macOS `checks` job, hosted (`cargo xtask tools` first) |
| Numerical-core tests | macOS `checks` job, hosted |
| Native setup, RAW development and SDK adapter tests, OCIO tools tests, Lightroom protocol/CLI tests, production and all-features clippy | macOS `editor-checks` job, hosted (Metal-free stages) |
| Native setup, package build, relocated ZIP verification and ZIP artifact | macOS `package` job, hosted |
| Windows formatting, clippy, numerical-core, authored RAW and direct-SDK tests | Windows `lint-and-tests` job, hosted |
| Windows editor build and portable ZIP artifact | Windows `package` job, hosted |
| Lightroom Lua SDK mocks using an open-source Lua 5.1 runtime | Linux `lua` job in the Lightroom workflow, hosted |
| Other editor library tests, offscreen kittest, GPU suites | Agent/local machine before integration — these need a Metal device on macOS or a Vulkan device on Windows, outside the hardware-independent hosted jobs |
| Photographic, physical-input, native-window acceptance | Unchanged: manual/local exercise, never CI |

Clippy compiles the core's reference checks and the editor's test targets without running them.

A green PR therefore does not authorize merging on its own: the device-dependent suites in [development checks](development.md) still need to run in an agent session or on the developer's machine before integration, until a labeled self-hosted runner joins CI. Do not respond to missing hosted coverage by making those tests skip or silently pass in the workflow.

GitHub's runner images change over time (Xcode and tool versions drift); the pinned native-dependency cache is keyed on the setup scripts, so force a fresh cache when a runner-image change needs re-verification. CI uses SHA-pinned actions with `contents: read` permissions, per-run concurrency cancellation, and selects Xcode 26.3 via `DEVELOPER_DIR` because the image's default Xcode (16.4) ships a `swift-format` too old for the checked-in `.swift-format` schema; a runner-image update may require re-pinning that path. The platform jobs run concurrently. They cache native dependencies by setup inputs, Cargo downloads by lockfile, and formatting tools only on an exact pin match. One job writes each of those archives; its consumers only restore it.

The editor checks and package jobs use [sccache](../.github/actions/compiler-cache/action.yml) for Rust compilation and the vendored SDK’s CMake objects. GitHub Actions stores individual compiler results rather than `target/`, so a new workspace layout need not invalidate every dependency. Cargo incremental compilation is disabled in those jobs for cacheability. Tests, linking and relocated-package verification still run; the job summary reports compiler hits and misses separately from elapsed build time.

## Releasing a tag

Pushing a `v*` tag publishes both platforms: [release.yml](../.github/workflows/release.yml) first validates that the tag matches the version in `crates/editor/Cargo.toml`, then builds macOS ARM64 and Windows x64 in separate jobs. macOS runs native setup, direct-SDK adapter tests, `cargo xtask package` and relocated-package verification; Windows reuses the [Windows workflow](../.github/workflows/windows.yml), including its tests and package smoke checks.

Only after both jobs succeed does [release assembly](../scripts/prepare-release.py) verify the downloaded ZIPs against each platform's SHA-256 manifest and check their integrity. It appends the tag to both published ZIP filenames (for example, `Antitone-macos-arm64-v0.2.0.zip`) and writes a combined `SHA256SUMS` with those names. The release notes link to `SOURCES.md` beside the binary downloads. It identifies the exact Antitone commit (including the vendored SDK, patches and build scripts), the pinned native downloads, the locked Rust sources and the [rebuild instructions](build-and-run.md#rebuild-with-modified-raw-libraries).

Publishing is direct rather than draft because pushing a tag is a deliberate act. Device-dependent suites remain the local pre-merge responsibility. Before tagging, complete the license review and clean-machine acceptance under [before public distribution](#before-public-distribution).

## Before public distribution

Before publishing, use [NOTICE.md](../NOTICE.md#local-packages-versus-public-releases) to review the terms of bundled dependencies and assets. The generated inventory lists declared licenses; it does not verify compliance. Keep the exact sources linked in `SOURCES.md` available while the binary downloads are offered. If an upstream download disappears, provide the same source from another accessible location and update the release's source links.

Run the packages on clean machines and complete platform-specific acceptance. Exercise the [modified library rebuild](build-and-run.md#rebuild-with-modified-raw-libraries) on both platforms when changing the native build or relinking instructions. If distributing with Developer ID, sign and notarize the macOS package.
