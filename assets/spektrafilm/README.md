# Spektrafilm-backed colour treatment

This catalogue supplies camera-negative and print-media processing for Antitone's native colour-treatment baker. It uses spektrafilm by Andrea Volpato, pinned at `3bb2c2d2801ff68b92019cf1dbcbb133d60832bc`, retaining the upstream stock/media names. [Provenance](provenance.json), [modifications](CHANGELOG.txt), the [GPLv3 code license](LICENSE-code.txt) and [CC BY-SA data license](LICENSE-data.txt) accompany it. Antitone's top-level MIT license does not relicense these components.

## Data and execution

The generator evaluates the upstream deterministic, nonspatial model. It exports characteristic curves and their DIR pre-correction, the donor/receiver matrix, windowed sensitivities, dye/base spectra, input-gamut remapping coordinates and enlarger calibration. Hanatos's spectral family is shared across stocks. The stock-specific optimized window is enabled; the chromaticity correction surface and additional camera UV/IR filters are disabled.

The Rust [consumer](../../src/looks/spektrafilm.rs) uses [paper-independent stock formation](../../src/looks/spektrafilm/negative.rs), shared with Frontier, and constructs pair-specific spectral printing lookups on demand before sampling a final ACEScct/AP1 LUT. Installed data does not contain final LUTs for every combination. The current on-demand spectral printing grid is 33³; its cubic interpolation is an implementation choice checked against source evaluations.

Each print medium has a sampled density-to-readout component combined with the pinned inverse authoring DRT. All media compress gamut directly in the same wide authoring reference, without a separate lightness rolloff. Neutral exposure calibration and final readout use this common finish. The component is not a measured scanner-device profile. The component stores ACEScct/AP1 coordinates; ordinary selected-output ACES still follows the accepted final LUT. End users need neither Python, an OCIO installation nor a compiler.

The camera-negative entry contains upstream negative-film profiles; printing media include papers and printing-film profiles. With a selected negative, the driver uses that stock's formation and spectral projection, with print time calibrated to viewed Y=0.1 through the common finish. With **Negative None**, the driver uses direct paper exposure.

Only final numeric LUTs execute on photographic pixels. Treatments use the shared 65³ float32 authoring grid; explicit bake dimensions remain available for diagnostics.

Source interpretation, photographic grading and existing grain remain upstream of this treatment. The [output guide](../../docs/colour-and-output.md) owns selection and viewing, and [project storage](../../docs/projects.md#embed-accepted-colour-assets) owns saved numeric assets.

## Direct-paper calibration target

The [direct driver](../../src/looks/spektrafilm/direct_paper.rs) applies one shared AP1 matrix, compresses weak records relative to the strongest, and subtracts their [reference-negative density](../../src/looks/characteristic.rs) from paper log exposure. Each paper keeps its own curves and fixed grey exposure. [Recorded parameters](../looks/direct-paper.json) supply the matrix and the compressor ratios to both the native baker and the fitting tool.

The [direct-paper benchmark](../looks/direct-paper-calibration.json) defines authored linear AP1 colour paths for calibrating and comparing shared matrices. Its sky, foliage and skin-like anchors are synthetic controls, not measurements of those subjects. Other anchors and a separate paper are held out; fabric-like reds and blues probe generalization rather than defining the target. The shared matrix is fit on these controls; private scans are not inputs to the fit.

### Reference and eligibility

The contrast reference measures the chroma produced by applying the same contrast adjustment independently to the three AP1 channels. For each paper, sample its equal-channel luminance ramp and invert the ACES neutral response to find the scalar curve that gives the same luminance. Apply that curve to each AP1 channel before ACES. This transfers contrast, not the paper's neutral tint.

For input AP1 colour `x`, let `n` be an equal-channel input with the same linear AP1 luminance, using the Y row of [AP1 to XYZ](../../src/color.rs). In D65 CIELAB after the 100-nit Display P3 output, measure the change from `n` to `x` through both the identity-matrix paper driver and the contrast-matched ACES reference. Start the target at the paper's Lab for `n`, then add:

- **Lightness:** the reference's `ΔL*`.
- **Hue:** the direction of the paper's `(Δa*, Δb*)`. Use the reference direction if the paper's chromatic difference vanishes.
- **Chroma:** the full length of the reference's `(Δa*, Δb*)`.

This preserves the neutral ramp and guides separation in ordinary colours, rather than prescribing an optical print. The fit and bake use the same compression parameters: an 18%-of-peak knee and an asymptotic 10% floor.

For each anchor, scale its AP1 ratios to the recorded `Y`. The colour path interpolates linearly from equal-luminance grey to the anchor. The exposure path scales a fixed RGB ratio by powers of two over one stop either side of `center_ev` (default 0). First interpolate from grey to the anchor by `exposure_chroma_fraction` (default 1) to set that path's fixed ratio. Both paths include their endpoints. The fraction tempers the exposure path independently of the full colour path.

To fit ordinary colours without asking the shared matrix to chase saturation, admit fitting samples only when their grey-relative target chroma is at most 30% of the target's absolute `L*`. This selects samples without changing their targets. Holdout scoring has no chroma cutoff so it can probe stronger colours.

Determine reachability before fitting A. Vary the three modeled paper densities independently within their represented ranges, inset by the recorded fraction at each end, and test whether the resulting display Lab can come within the recorded ΔE76 tolerance of the target. Keep the contiguous segment that passes the applicable checks and contains the grey end of the colour path or the centre of the exposure path. Omit the colour path's invariant grey sample from scoring. Report retained counts and empty segments along with scores.

### Score and interpretation

At each retained point, subtract the target from the rendered Lab and score `4 ΔL*² + Δa*² + Δb*²`. The factor of four comes from doubling the lightness residual before squaring. Average over points within each paper/path, then over nonempty paper/path combinations within each family, then equally across fitting families. Take the square root for reporting. Report lightness RMS and opponent-colour RMS separately so a drop in the aggregate cannot hide darker colours or a colour shift. Score the holdout anchors and holdout paper separately from fitting.

Fit the six off-diagonal coefficients together, setting each diagonal to one minus the sum of the other two entries in its row. This preserves equal records for neutral input at any exposure. The calibration uses a deterministic multistart minimization from identity and seeded perturbations of identity; a previously fitted matrix is not part of the objective or required as an initial guess.

The objective measures performance in the modeled interior. Check neutral preservation, smooth behaviour on saturated colour and exposure ramps, and the baked LUT separately; those checks answer questions the interior score cannot.

### Regenerate the matrix

In a Python 3.11 virtual environment, install the [pinned calibration dependencies](../../scripts/spektrafilm/direct-paper-requirements.txt) and run:

```sh
python -m pip install -r scripts/spektrafilm/direct-paper-requirements.txt
python scripts/spektrafilm/calibrate_direct.py --check
python scripts/spektrafilm/calibrate_direct.py --output .cache/direct-paper-candidate
```

`--check` compares against the recorded coefficients with a numerical tolerance. `--output` writes candidate parameters, fitting and holdout scores, neutral contrast errors, and input digests. Review the candidate and the baked response before replacing the recorded parameters. This command uses the checked-in paper tables; it does not require an upstream checkout or run during Cargo builds.

## Regeneration

Normal Cargo builds and packages embed the versioned components here. Explicit upstream regeneration uses scientific Python and the upstream checkout, currently on macOS Apple Silicon.

Use an existing Python **3.14.6** interpreter and the normal [pinned OCIO setup](../../docs/build-and-run.md#build-and-run), or set `OCIO_PREFIX` to a compatible shared installation. The [build tool](../../scripts/spektrafilm/build.py) fetches the immutable source revision into `.cache/spektrafilm/upstream` and creates a local virtual environment from [hash-locked headless wheels](../../scripts/spektrafilm/requirements.lock). It does not install the upstream GUI or a system interpreter.

```sh
python3 scripts/spektrafilm/build.py setup --python /path/to/python3.14
python3 scripts/spektrafilm/build.py generate --output .cache/spektrafilm-candidate
python3 scripts/spektrafilm/build.py check
```

Generation requires a clean pinned upstream checkout and writes only a fresh candidate. The checker validates its producer and component identities before anything is copied into maintained assets. The existing packed components retain the original producer manifest and are checked against its published digests. `--upstream` and `--python` allow reuse of an existing verified checkout or environment.

Inspect the candidate and stage runtime `*.z`, `index.rs`, `selection.json` and `provenance.json` here, with `conformance.json` in [test fixtures](../../tests/fixtures/spektrafilm/). Then run the native/component GPU conformance tests before committing the components and fixtures together:

```sh
cargo test --locked --release -p antitone --features gpu,project,ocio-reference --lib looks::spektrafilm
python3 -m unittest discover -s scripts -p 'test_*.py'
```

The density-to-readout grid is currently 65³. A new upstream pin needs source and numerical review: data/parameter changes can regenerate, while algorithm changes may also require a native port update. If the fixed authoring DRT changes, regenerate its [reference resources](../ocio/README.md#fixed-reference-for-creative-look-generation) too. Compact data and model conformance are separate from the [public-release licensing review](../../NOTICE.md#local-packages-versus-public-releases).
