<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/branding/wordmark-amber.svg">
    <img src="assets/branding/wordmark-density.svg" alt="Antitone" width="320">
  </picture>
</h1>

Antitone is an editor for camera-scanned film negatives and digital RAW photographs.
It converts negative scans to positives and grades photographs in a scene-referred,
linear-light working space. Display rendering is a separate step. Calibration and a
starting grade can be shared across a roll; each photograph has its own adjustments.

[**User guide**](guide/README.md) · [**Download**](https://github.com/emil-e/antitone/releases)

![Antitone’s Photo panel with a finished Hasselblad frame of a hiker and dog above an autumn valley](assets/docs/readme-hero.png)

## Download

Get the ZIP for your platform from [GitHub Releases](https://github.com/emil-e/antitone/releases).
The release includes a `SHA256SUMS` file for checking the download.

- **macOS 14 or later, Apple Silicon:** Unzip the ARM64 package and move `Antitone.app`
  to Applications. The app is not notarized. Try opening it once, then choose
  **Open Anyway** under **System Settings → Privacy & Security** if macOS blocks it.
- **Windows 11 x64, with a Vulkan-capable GPU driver:** Extract the entire x64 ZIP and
  run `antitone.exe`, keeping the DLLs beside it.

## Current state

- Input is camera RAW, not developed JPEG, TIFF or EXR. Formats include Sony ARW
  (including lossless-compressed ILCE-1M2 files), Canon CR2/CR3 including CRAW, Nikon NEF,
  Olympus ORF, Panasonic RW2 and Fujifilm RAF. DNG support covers compatible
  integer Bayer and three-channel LinearRaw files, including compatible Apple ProRAW captures.
  Support can vary by camera and recording mode.
- For film, use one project per roll and scanning setup. Antitone has no catalog;
  [the Lightroom Classic plug-in](guide/lightroom.md) can open RAW originals and return TIFFs.
- Use [Repair](guide/grading.md#repair) to paint over blemishes on film or digital photos.
  On film negatives, [Find dust](guide/grading.md#find-dust) can also suggest spots to repair.

## License

Antitone's original code is licensed under **GPL-3.0-only**; see [LICENSE](LICENSE)
and [third-party notices](NOTICE.md). Earlier versions were released under MIT; the
MIT grant for those versions remains available in the [historical LICENSE](https://github.com/emil-e/antitone/blob/09f5773e5c746a95243fece2bf83caaba6635aec/LICENSE).

## Contributing

See the [contributor guide](docs/README.md) for [building from source](docs/build-and-run.md),
architecture and checks.
