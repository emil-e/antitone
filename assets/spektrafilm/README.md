# Spektrafilm-backed colour treatment

This catalogue supplies camera-negative and print-media processing for Antitone's native colour-treatment baker. It uses spektrafilm by Andrea Volpato, pinned at `3bb2c2d2801ff68b92019cf1dbcbb133d60832bc`, retaining the upstream stock/media names alongside independently reconstructed materials. [Provenance](provenance.json), [modifications](CHANGELOG.txt), the [GPLv3 code license](LICENSE-code.txt) and [CC BY-SA data license](LICENSE-data.txt) accompany it. Antitone's top-level MIT license does not relicense these components.

## Data and execution

The generator evaluates the upstream deterministic, nonspatial model. It exports characteristic curves and their DIR pre-correction, the donor/receiver matrix, windowed sensitivities, dye/base spectra, input-gamut remapping coordinates and enlarger calibration. Hanatos's spectral family is shared across stocks. Upstream profiles use stock-specific windows to [compensate for spectral reconstruction error](https://discuss.pixls.us/t/48209/634). The [exposure benchmark](../../scripts/film/README.md#check-reconstruction-independently-of-development) uses bare sensitivities when integrating measured spectra: applying the window there would also bias the reference. The chromaticity correction surface and additional camera UV/IR filters are disabled.

The Rust [consumer](../../crates/core/src/colour_treatments/spektrafilm.rs) uses [paper-independent stock formation](../../crates/core/src/colour_treatments/spektrafilm/negative.rs), shared with Frontier, and constructs pair-specific spectral printing lookups on demand before sampling a final ACEScct/AP1 LUT. Installed data does not contain final LUTs for every combination. The current on-demand spectral printing grid is 33³; its cubic interpolation is an implementation choice checked against source evaluations.

Each print medium has a sampled density-to-readout component combined with the pinned inverse authoring DRT. All media compress gamut directly in the same wide authoring reference, without a separate lightness rolloff. Neutral exposure calibration and final readout use this common finish. The component is not a measured scanner-device profile. The component stores ACEScct/AP1 coordinates; ordinary selected-output ACES still follows the accepted final LUT. End users need neither Python, an OCIO installation nor a compiler.

The camera-negative entry contains colour-negative profiles; printing media include papers and printing-film profiles. With a selected negative, the driver uses that stock's formation and spectral projection with a pair-specific neutral print calibration. With **Simulated negative: None**, the driver uses direct paper exposure.

Only final numeric LUTs execute on photographic pixels. Treatments use the shared 65³ float32 authoring grid; explicit bake dimensions remain available for diagnostics.

Source interpretation, photographic grading and existing grain remain upstream of this treatment. The [output guide](../../docs/colour-and-output.md) owns selection and viewing, and [project storage](../../docs/projects.md#save-colour-treatment-choices) owns saved material selections.

## Independently reconstructed colour materials

| Material | Source readings |
| --- | --- |
| Kodak EXR 50D 5245 · ECN-2 | [Kodak H-1-5245t, May 2003, pp. 3–4](sources/kodak_exr_50d_5245.json) |
| Fujifilm Fujiflex Crystal Archive · RA-4RT | [Fujifilm AF3-0172U6, October 2019, p. 4](sources/fujifilm_fujiflex.json) |
| Kodak Professional Pro Image II · RA-4 | [Kodak E-4002, June 2008, pp. 3–4](sources/kodak_pro_image_ii.json) |

[Reconstruction](../../scripts/spektrafilm/source_materials.py) recovers dye amounts from **net** Status M/A characteristic density by integrating transmission through the [densitometer spectral products](sources/densitometry.json). EXR 50D uses Kodak's separate minimum-density spectrum; both papers infer their base spectra from the sensitometric toes. Dye and base spectra extend constantly outside the plotted wavelengths; unplotted sensitivity contributes zero.

Each fitted curve sums three normal cumulative distributions per dye, as in Spektrafilm. Kodak's EXR 50D chart ends before the shoulder, so the fit uses Vision3 50D to constrain layer proportions and guide layer spacing and width. Its highlight tail is modeled, not measured. Grey under the reference illuminant meets the chart's zero camera stop. EXR 50D uses Spektrafilm's shared DIR coefficients with curve pre-correction, without an optimized spectral window.

The paper charts include shoulders, so their fits can vary each layer independently. Fujiflex uses laser-exposure sensitometry as an approximation for optical printing; Pro Image II uses the sheet's 0.5-second RA-4 Status A traces. Both use D50 viewing and model colour, not surface gloss or texture. Pairs involving a reconstruction fit neutral lamp filtration and print time with the shared enlarger. The provenance records fit residuals and pair calibrations.

## Positive input records

With **Simulated negative: None**, the [direct driver](../../crates/core/src/colour_treatments/spektrafilm/direct_paper.rs) starts from graded AP1, independently of how the positive was acquired. The [exposure transform](../../crates/core/src/colour_treatments/records.rs) reconstructs three effective records. They are a printing convention, not a recovery of the original negative’s spectrum.

The [record and receiver fits](../../scripts/film/README.md#refit-from-supplied-inputs) start from the inverse Academy exposure and density transforms. In the independent film-record basis, remove negative contributions from the linear matrix and restore each row’s original white. Compensate on the density side: if `A` becomes `A′`, replace `C` with `C × A × inverse(A′)`. This preserves the matrix product while changing which records enter the nonlinear characteristic. Paper retains the fitted white, including small channel residuals. [Frontier](../frontier/README.md#positive-input) uses unit-white rows and its own receiver calibration.

For a positive peak, leave records at or above 6% of that peak alone. For weaker records with ratio `r = record / peak`, use `peak × 0.06² / (0.12 − r)`. The continuation meets the identity with unit slope and approaches zero for increasingly negative inputs. An all-nonpositive triplet maps to black. This protects weak records without moving stronger ones or clipping upstream AP1.

## Paper exposure

The [default colour characteristic](../../docs/processing.md#metered-grey-and-the-reference-negative) converts the protected records to densities. Subtract them from reference grey density, mix the signed differences with the [medium’s density matrix](../looks/direct-paper.json), then add its layer-specific grey log exposures before developing the print curves. Increased density means less light at the paper.

The matrices combine the adjusted density transform with the receiving medium’s response to [Academy Printing Density](NOTICE-Academy-APD.txt). The nine reference stocks are Fujifilm C200, Pro 400H and X-TRA 400; Kodak Ektar 100, Gold 200, Portra 160/400/800 and Ultramax 400. For each, linearize the medium’s filtered transmission and APD at film grey. Multiply the paper density Jacobian by the inverse APD Jacobian and diagonal relative gamma, then average the resulting maps and normalize their rows. Each medium has its own response; the selected-stock path instead performs spectral projection for that specific stock/medium pair.

The [independent controls](../../tests/fixtures/spektrafilm/README.md) check log exposures, the interpolated AP1 carrier and the viewed result. When evaluating saturated lights, distinguish increasing exposure at fixed chromaticity from mixing the core with a different edge colour. The latter can darken as saturation rises.

## Regeneration

Normal Cargo builds and packages embed the versioned components here. Explicit upstream regeneration uses scientific Python and the upstream checkout, currently on macOS Apple Silicon.

Use an existing Python **3.14.6** interpreter and the normal [pinned OCIO setup](../../docs/build-and-run.md#build-and-run), or set `OCIO_PREFIX` to a compatible shared installation. The [build tool](../../scripts/spektrafilm/build.py) fetches the immutable source revision into `.cache/spektrafilm/upstream` and creates a local virtual environment from [hash-locked headless wheels](../../scripts/spektrafilm/requirements.lock). It does not install the upstream GUI or a system interpreter.

```sh
python3 scripts/spektrafilm/build.py setup --python /path/to/python3.14
python3 scripts/spektrafilm/build.py generate --output .cache/spektrafilm-candidate
python3 scripts/spektrafilm/build.py check
```

Generation requires a clean pinned upstream checkout and writes only a fresh candidate. The checker validates its producer and component digests before anything is copied into maintained assets. `--upstream` and `--python` allow reuse of an existing verified checkout or environment.

Inspect the candidate and stage runtime `*.z`, `index.rs`, `selection.json` and `provenance.json` here, with `conformance.json` in [test fixtures](../../tests/fixtures/spektrafilm/). Then run the native/component GPU conformance tests before committing the components and fixtures together:

```sh
cargo test --locked --release -p antitone --features gpu,raw,project,export,ocio-reference --lib colour_treatments::spektrafilm
python3 -m unittest discover -s scripts -p 'test_*.py'
```

The density-to-readout grid is currently 65³. A new upstream pin needs source and numerical review: data/parameter changes can regenerate, while algorithm changes may also require a native port update. If the fixed authoring DRT changes, regenerate its [reference resources](../ocio/README.md#fixed-reference-for-creative-look-generation) too. Compact data and model conformance are separate from the [public-release licensing review](../../NOTICE.md#local-packages-versus-public-releases).
