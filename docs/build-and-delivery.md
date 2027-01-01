# From a checkout to a release

Use [build and run](build-and-run.md) to make a local package. Before distributing it, check what the archive depends on, test it outside the build environment and review the terms of the bundled material.

## Build ownership

The [native setup](build-and-run.md#build-and-run) scripts download and verify pinned dependencies. Cargo builds the bridges and the vendored [DNG SDK](../vendor/dng-sdk/PROVENANCE.md) from source. Keep downloads out of Cargo build scripts so a prepared checkout builds offline. Only tests and authoring tools should link OpenColorIO.

To test a fresh checkout, start without `target/`, `.cache/` or native prefix overrides. To test downloading as well, start with empty download caches. Repeat setup to check that it works with the results of the first build.

## Package boundary

Test the extracted ZIP away from the build tree. A runnable Cargo binary can still depend on a library in the checkout.

- **macOS:** `cargo xtask verify-package` checks the relocated bundle with an isolated home and no loader overrides. OpenMP should resolve inside the bundle; other dynamic dependencies should come from the system. The app is signed ad hoc for local execution, not notarized.
- **Windows:** the [packaging script](../scripts/package-windows.ps1) checks imports and file hashes and runs the extracted app from a path with spaces. Keep the Visual C++ runtime and LLVM OpenMP DLLs beside the executable.

Both packages include the [Lightroom plug-in](../integrations/lightroom/README.md) and a dependency licence inventory. The headless smoke checks exercise the embedded inference models on CPU. Test the GPU and the desktop application on real hardware.

## Continuous integration

[macOS](../.github/workflows/macos.yml) and [Windows](../.github/workflows/windows.yml) build packages and run hardware-independent checks. The [Lightroom workflow](../.github/workflows/lightroom.yml) uses Lua 5.1 mocks on Linux. Before integration, run the [device-dependent tests](development.md#choosing-checks) locally, including the editor and offscreen UI suites. Compiling a test target with Clippy doesn’t run it.

If a runner image changes, check the selected Xcode version against the formatter configuration and rebuild cached native dependencies when necessary. The cache key tracks setup inputs, not every change in the runner image.

## Releasing a tag

**Pushing a `v*` tag publishes a release, not a draft.** First complete the checks [below](#before-public-distribution). Match the version in [the editor manifest](../crates/editor/Cargo.toml).

The [release workflow](../.github/workflows/release.yml) builds both platforms. [Release assembly](../scripts/prepare-release.py) verifies the archives, adds the tag to their filenames and publishes a combined `SHA256SUMS`. The accompanying `SOURCES.md` identifies the exact checkout, native dependencies, locked Rust sources and [rebuild instructions](build-and-run.md#rebuild-with-modified-raw-libraries).

## Before public distribution

Review [the terms of bundled components](../NOTICE.md#local-packages-versus-public-releases). The inventory lists declared licences; it doesn’t verify compliance. Keep the exact sources linked in `SOURCES.md` accessible while offering the binaries. If an upstream download disappears, provide the same source elsewhere and update the links.

Run both packages on clean machines, including the minimum supported OS versions. Exercise the [modified library rebuild](build-and-run.md#rebuild-with-modified-raw-libraries) on both platforms when changing the native build or relinking instructions. For Developer ID distribution, sign and notarize the macOS package.
