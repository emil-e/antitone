# Spektrafilm-backed colour treatment

This catalogue supplies camera-negative and print-media processing for Antitone's native colour-treatment baker. It uses spektrafilm by Andrea Volpato, pinned at `3bb2c2d2801ff68b92019cf1dbcbb133d60832bc`, retaining the upstream stock/media names. [Provenance](provenance.json), [modifications](CHANGELOG.txt), the [GPLv3 code license](LICENSE-code.txt) and [CC BY-SA data license](LICENSE-data.txt) accompany it. Antitone's top-level MIT license does not relicense these components.

## Data and execution

The generator evaluates the upstream deterministic, nonspatial model. It exports characteristic curves and their DIR pre-correction, the donor/receiver matrix, windowed sensitivities, dye/base spectra, input-gamut remapping coordinates and enlarger calibration. Hanatos's spectral family is shared across stocks. The stock-specific optimized window is enabled; the chromaticity correction surface and additional camera UV/IR filters are disabled.

The Rust [consumer](../../crates/core/src/colour_treatments/spektrafilm.rs) uses [paper-independent stock formation](../../crates/core/src/colour_treatments/spektrafilm/negative.rs), shared with Frontier, and constructs pair-specific spectral printing lookups on demand before sampling a final ACEScct/AP1 LUT. Installed data does not contain final LUTs for every combination. The current on-demand spectral printing grid is 33³; its cubic interpolation is an implementation choice checked against source evaluations.

Each print medium has a sampled density-to-readout component combined with the pinned inverse authoring DRT. All media compress gamut directly in the same wide authoring reference, without a separate lightness rolloff. Neutral exposure calibration and final readout use this common finish. The component is not a measured scanner-device profile. The component stores ACEScct/AP1 coordinates; ordinary selected-output ACES still follows the accepted final LUT. End users need neither Python, an OCIO installation nor a compiler.

The camera-negative entry contains upstream negative-film profiles; printing media include papers and printing-film profiles. With a selected negative, the driver uses that stock's formation and spectral projection, with print time calibrated to viewed Y=0.1 through the common finish. With **Simulated negative: None**, the driver uses direct paper exposure.

Only final numeric LUTs execute on photographic pixels. Treatments use the shared 65³ float32 authoring grid; explicit bake dimensions remain available for diagnostics.

Source interpretation, photographic grading and existing grain remain upstream of this treatment. The [output guide](../../docs/colour-and-output.md) owns selection and viewing, and [project storage](../../docs/projects.md#save-colour-treatment-choices) owns saved material selections.

## Direct-paper calibration target

The [direct driver](../../crates/core/src/colour_treatments/spektrafilm/direct_paper.rs) uses two shared matrices. **A** maps linear AP1 to exposure records. Weak records are compressed relative to the strongest record before the [reference-negative curve](../../crates/core/src/colour_treatments/characteristic.rs): the knee is 18% of the peak and the asymptotic floor is 10%. Subtract the resulting densities from the reference grey density, then apply **B** to those signed log-exposure offsets. Add the paper's layer-specific grey log exposures before developing its curves. Negative offsets mean less exposure than grey. Mixing offsets rather than the absolute log exposures preserves the paper's grey anchor.

### Reference and eligibility

For each paper, sample its equal-channel lightness ramp and invert the ACES neutral response to find the scalar curve that matches it. Apply that curve to each AP1 channel before ACES. The resulting 100-nit Display P3 CIELAB supplies all three targets: lightness, chroma and hue. Matching the neutral contrast does not transfer the paper's neutral tint.

The [benchmark](../looks/direct-paper-calibration.json) defines synthetic colours; scans are not inputs to the fit. Each anchor supplies a colour path from equal-luminance grey toward its AP1 ratios, scaled to the recorded `Y`, and an exposure path covering one stop either side of `center_ev`. The latter can use a separate `exposure_chroma_fraction` of the way from grey to the anchor. Skip the invariant grey endpoint of the colour path. Dark colours also sample the equal-luminance plane beyond the first zero AP1 channel, so the fit sees signed inputs with positive luminance. Separate anchors and papers probe generalization.

To decide whether a reference lightness and chroma are feasible together, vary the three paper densities independently across the modeled ranges. The search compares only `L*` and `C*`, so a target can be admitted if those are reachable at another hue. Keep each eligible point's original ACES colour, including hue. The reported counts describe the numerical gamut search, not an exact boundary of printable colours.

### Score and interpretation

Fit A and B together with row sums of one to preserve neutrals at every exposure. The loss is the mean of `4 ΔL*² + ΔC*² + 0.25 × 2 C*fit C*ref (1 − cos Δh)`. The last term weights hue less than chroma and naturally goes to zero at grey. Average points within each paper/family, then papers within a family, then families equally. A deterministic multistart search runs from identity and seeded perturbations without starting from the recorded fit. Report fitting and holdout errors and coverage separately. Verify the baked response on off-grid and signed input independently of the point score.

### Regenerate the matrices

In a Python 3.12 virtual environment, install the [pinned calibration dependencies](../../scripts/spektrafilm/direct-paper-requirements.txt) and run:

```sh
python -m pip install -r scripts/spektrafilm/direct-paper-requirements.txt
python scripts/spektrafilm/calibrate_direct.py --check
python scripts/spektrafilm/calibrate_direct.py --output .cache/direct-paper-candidate
```

`--check` compares the regenerated matrices against the recorded coefficients and checks the independent 65³ bake probes. `--output` writes candidate parameters, fitting and holdout scores, neutral contrast errors, input digests, and sampled output for the [bake conformance fixture](../../tests/fixtures/spektrafilm/README.md). Review the candidate's baked appearance before promoting its parameters and probes together. The fitter uses the checked-in paper tables and runs independently of Cargo or an upstream checkout.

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
cargo test --locked --release -p antitone --features gpu,project,ocio-reference --lib colour_treatments::spektrafilm
python3 -m unittest discover -s scripts -p 'test_*.py'
```

The density-to-readout grid is currently 65³. A new upstream pin needs source and numerical review: data/parameter changes can regenerate, while algorithm changes may also require a native port update. If the fixed authoring DRT changes, regenerate its [reference resources](../ocio/README.md#fixed-reference-for-creative-look-generation) too. Compact data and model conformance are separate from the [public-release licensing review](../../NOTICE.md#local-packages-versus-public-releases).
