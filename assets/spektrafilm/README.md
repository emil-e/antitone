# Colour film and printing

[Antitone’s model](../../crates/core/src/colour_treatments/colour_film.rs) builds on Andrea Volpato’s [spektrafilm](https://github.com/andreavolpato/spektrafilm/tree/3bb2c2d2801ff68b92019cf1dbcbb133d60832bc). It adapts material profiles and spectral printing algorithms, with its own exposure, development and print calibration. [Source comparisons](../../tests/fixtures/spektrafilm/README.md) test individual stages with supplied inputs, not equivalence of the finished photographs.

The [material library](../materials/catalogue.json) assigns stable project IDs independently of source profiles. [Material records](../../scripts/film/README.md#colour-material-library) store the actual numbers alongside their origins. The [generated index](../formation/provenance.json) identifies imported profiles by hash and records Antitone’s reconstructions and component sources. The [source export](provenance.json) records the pinned revision, reconstruction fits and pair calibrations. See [modifications](CHANGELOG.txt), [GPLv3 code license](LICENSE-code.txt) and [CC BY-SA data license](LICENSE-data.txt). These terms remain in force alongside Antitone’s GPL-3.0-only license.

## Data and execution

The [source exporter](../../scripts/spektrafilm/export.py) evaluates Spektrafilm’s nonspatial model. Its Hanatos spectra, compensating sensitivity windows and DIR pre-corrections are retained for offline calibration and source comparisons. [Generate application assets](../../scripts/film/README.md#colour-material-library) from the material records independently of this export. Cargo embeds the resulting [catalogue, exposure tables and print readouts](../formation/index.rs).

### Named colour negatives

The [reconstruction](../../scripts/film/reconstruction.py) maps chromaticity to plausible incident light. It preserves XYZ sum and rolls off distance from the stock white beyond 92% of a smoothed boundary formed by broad spectral bands (22 nm standard deviation, centres 420–650 nm). This avoids forcing extreme colours into line spectra. The boundary doesn’t limit the wavelengths in the reconstructed light.

One estimate starts from the reflectance table fitted to measured materials in [Athanor 2027](https://github.com/alchemy-color/athanor/tree/826272ba372b018f3051003bfff7f5e53a2feefe) by Paulo Cunha Martins (Alchemy Color). The other starts from the nearest daylight (D55 to 25,000 K), or the catalogue incandescent light for tungsten stocks. Both are adjusted multiplicatively to match the mapped XYZ. A Gaussian weight (σ 0.01 in CIE 1960 uv) favours the light estimate near its locus. This helps skies but cannot distinguish a similarly coloured surface from a light source.

[Projection](../../scripts/film/projection.py) integrates the 81 bands against each stock’s unwindowed sensitivities, placing 18% grey at the material’s reference exposure. The [baker](../../crates/core/src/colour_treatments/colour_film/negative.rs) interpolates a 192 × 192 table of three linear exposures, restores intensity and applies [S4 directional development](../../scripts/film/README.md#directional-training-observations). The interaction coefficients are empirical, shared across stocks; the characteristic curves, dyes and base remain stock-specific.

Frontier and paper use the same developed dye amounts. [Print calibration](../../scripts/film/README.md#colour-material-library) balances the shared enlarger separately for each stock and medium. Paper preparation projects the dyes through that filtered light onto the medium’s sensitive layers, building a 33³ printing grid on demand. Cubic interpolation is checked against direct spectral evaluation. No final stock/medium cubes are installed.

The [print readout](../../scripts/film/readout.py) integrates the viewing light through the base and dyes against the CIE 1931 2° observer. It adapts XYZ to the authoring white, compresses chroma in CAM16-UCS and applies the inverse authoring DRT. All media compress gamut directly in the same wide authoring reference, without a separate lightness rolloff. Neutral exposure calibration and final readout use this common finish. The component stores ACEScct/AP1 coordinates, not a measured scanner-device profile. The selected ACES output transform applies only to display rendering. End users need neither Python, an OCIO installation nor a compiler.

Printing media include papers and printing films. With **Simulated negative: None**, they see a [shared spectral reference negative](#paper-exposure) built from the graded positive.

Only final numeric LUTs execute on photographic pixels. Treatments use the shared 65³ float32 authoring grid; explicit bake dimensions remain available for diagnostics.

Source interpretation, photographic grading and existing grain remain upstream of this treatment. The [output guide](../../docs/colour-and-output.md) owns selection and viewing, and [project storage](../../docs/projects.md#save-colour-treatment-choices) owns saved material selections.

## Reading the evidence

A profile is a model, even when it comes from a manufacturer’s chart. Compare like quantities: published Status M or A densities are instrument readings, while the development curves specify amounts in a fitted dye basis. Recombine dyes and base and integrate transmission with the specified instrument response before comparing densities. The material/light mixture is an assumption about the scene. The shared S4 coefficients are empirical estimates; grey exposure and print time are calibration choices.

### Reading the manufacturer charts

A neutral spectrum alone does not determine three dye spectra. The [authoring tools](../../scripts/film/README.md#author-a-negative-from-status-m-readings) combine it with an explicit estimate. To compare the charts, convert the midscale spectrum to Status M and find each reading on its characteristic curve. The implied exposures need not agree.

- [Gold 200](../materials/measurements/kodak_gold_200.json) keeps the printed curves: the three exposures span about 0.11 stops. Its effective dyes use [Vision3 50D](../materials/measurements/kodak_vision3_50d.json) as a donor with density anchors at 680, 540 and 450 nm. This estimates separation, not the chemistry of Gold. Monotone fitting smooths a dip in the blue toe.
- [Portra 400](../materials/measurements/kodak_portra_400.json) uses the E-4050 sensitivity trace (the upstream curves lie about 5 nm short) and Spektrafilm’s effective dyes. The exposures span about 0.60 stops. Translate the three curves horizontally to put midscale at their mean log exposure. This favours agreement with the neutral spectrum over the printed inter-channel offsets; midscale is distinct from the 18% reference.
- [Vision Premier 2393](../materials/measurements/kodak_2393.json) uses the source curves with [CMY gains](../../scripts/film/print_response.py) fitted to Kodak’s Status A readings. Register the wedge with a single exposure offset and integrate transmission through the source dyes and base. The fit changes dye amounts, not the readout. A timing offset per layer preserves the same grey dye amounts for direct paper and all named negatives.
- Match Superia X-TRA 400 to [AF3-151E, X01+](https://filmcolors.org/wp-content/uploads/2025/12/Fujicolor-Superia-X-Tra-400_AF3-151E.pdf), Ektacolor Edge 7 to [E-19](https://125px.com/docs/paper/kodak/e19.pdf) and Ultra Endura HD to [E-4044](https://125px.com/docs/paper/kodak/e4044.pdf). The H74+, Edge and non-HD Ultra Endura sheets describe different materials.
- [Crystal Archive Type II, p. 4](https://www.freestylephoto.com/static/pdf/product_pdf/fujifilm/Fujicolor_Crystal_Archive_RA-_Color_Print_Paper_Type_II-Technical-Specs.pdf) supplies sensitivity and dye spectra but no characteristic curves. The [historical profile builder](https://github.com/andreavolpato/agx-emulsion/blob/77d448adb7d9562823c4b4e6cb5ba78eeef71452/scripts/make_profiles.py#L17) borrows those curves from Kodak Supra Endura. The pinned curves closely match Supra after normalization, but their exact derivation is undocumented.

## Independently reconstructed colour materials

| Material | Source readings |
| --- | --- |
| Kodak EXR 50D 5245 · ECN-2 | [Kodak H-1-5245t, May 2003, pp. 3–4](sources/kodak_exr_50d_5245.json) |
| Fujifilm Fujiflex Crystal Archive · RA-4RT | [Fujifilm AF3-0172U6, October 2019, p. 4](sources/fujifilm_fujiflex.json) |
| Kodak Professional Pro Image II · RA-4 | [Kodak E-4002, June 2008, pp. 3–4](sources/kodak_pro_image_ii.json) |

[Reconstruction](../../scripts/spektrafilm/source_materials.py) recovers dye amounts from **net** Status M/A characteristic density by integrating transmission through the [densitometer spectral products](sources/densitometry.json). EXR 50D uses Kodak's separate minimum-density spectrum; both papers infer their base spectra from the sensitometric toes. Dye and base spectra extend constantly outside the plotted wavelengths; unplotted sensitivity contributes zero.

Each fitted curve sums three normal cumulative distributions per dye, as in Spektrafilm. Kodak's EXR 50D chart ends before the shoulder, so the fit uses Vision3 50D to constrain layer proportions and guide layer spacing and width. Its highlight tail is modeled, not measured. Grey under the reference illuminant meets the chart's zero camera stop. EXR 50D’s source sensitivity is already unwindowed.

The paper charts include shoulders, so their fits can vary each layer independently. Fujiflex uses laser-exposure sensitometry as an approximation for optical printing; Pro Image II uses the sheet's 0.5-second RA-4 Status A traces. Both use D50 viewing and model colour, not surface gloss or texture. The [source export](provenance.json) records the reconstruction residuals and its own pair calibrations.

## Positive input records

With **Simulated negative: None**, the [direct driver](../../crates/core/src/colour_treatments/colour_film/direct_paper.rs) starts from graded AP1, independently of how the positive was acquired. The [build](../../crates/core/src/colour_treatments/records.rs) inverts the [matrix pair](../../crates/core/src/processing/film_basis.rs) used to interpret scans. It reconstructs balanced reference densities, not the original negative’s spectrum.

Apply inverse `K_TO_AP1` to get record exposures, protect weak records, then apply the [default colour characteristic](../../docs/processing.md#metered-grey-and-the-reference-negative). Inverse `K_DENSITY` maps the offsets from grey back to balanced density. This reverses an ungraded default inversion where the characteristic is analytic and no records need protection. Paper retains the fitted white; [Frontier](../frontier/README.md#positive-input) normalizes both inverse matrices to unit white for its neutral calibration.

For a positive peak, leave records at or above 6% of that peak alone. For weaker records with ratio `r = record / peak`, use `peak × 0.06² / (0.12 − r)`. The continuation meets the identity with unit slope and approaches zero for increasingly negative inputs. An all-nonpositive triplet maps to black. This protects weak records without moving stronger ones or clipping upstream AP1.

## Paper exposure

Three density readings don’t identify a unique spectrum. The [reference fit](../../scripts/film/README.md#spectral-reference-negative) estimates one without developing the positive through another camera stock. It pairs each of six Kodak still-film charts with four Vision3 dye sets. Each set is adjusted to the chart’s net midscale spectrum, then matched to the still film’s S4 grey in net printing density. The fit averages the resulting grey spectra and three directions of change. Each direction includes overlapping absorption; signed coefficients describe changes from grey, not amounts of isolated dyes.

[Academy Printing Density](NOTICE-Academy-APD.txt) gives the build a common meter. The fit preserves the pooled response to chromatic changes near grey and assigns equal meter changes to equal balanced density steps. It solves for the three coefficients that produce those readings through the non-flat spectrum. Matching the meter does not force the same readings on every paper.

The [baker](../../crates/core/src/colour_treatments/colour_film/direct_paper.rs) reads one precomputed coefficient triple at each corresponding 65³ node. It integrates transmission through the filtered enlarger against the chosen medium’s sensitivities, just as for named negatives. Only middle grey is balanced. Spectral interactions and the print curves can both introduce colour crossover. Off-grid diagnostics interpolate coefficients; photographs interpolate only the finished treatment.

The [independent controls](../../tests/fixtures/spektrafilm/README.md) check log exposures, the interpolated AP1 carrier and the viewed result. When evaluating saturated lights, distinguish increasing exposure at fixed chromaticity from mixing the core with a different edge colour. The latter can darken as saturation rises.

## Regeneration

Explicit upstream regeneration uses scientific Python and the upstream checkout, currently on macOS Apple Silicon.

Use an existing Python **3.14.6** interpreter and the normal [pinned OCIO setup](../../docs/build-and-run.md#build-and-run), or set `OCIO_PREFIX` to a compatible shared installation. The [build tool](../../scripts/spektrafilm/build.py) fetches the immutable source revision into `.cache/spektrafilm/upstream` and creates a local virtual environment from [hash-locked headless wheels](../../scripts/spektrafilm/requirements.lock). It does not install the upstream GUI or a system interpreter.

```sh
python3 scripts/spektrafilm/build.py setup --python /path/to/python3.14
python3 scripts/spektrafilm/build.py generate --output .cache/spektrafilm-candidate
python3 scripts/spektrafilm/build.py check
```

Generation requires a clean pinned upstream checkout and writes only a fresh candidate. The checker validates its producer and component digests before anything is copied into maintained assets. `--upstream` and `--python` allow reuse of an existing verified checkout or environment.

Inspect the candidate. Install `conformance.json` in [test fixtures](../../tests/fixtures/spektrafilm/) and the remaining export files here. Run `build.py check` against the installed files. [Import candidates](../../scripts/film/README.md#import-candidates-from-spektrafilm) separately and run the native/component GPU conformance tests:

```sh
cargo test --locked --release -p antitone --features gpu,raw,project,export,ocio-reference --lib colour_treatments::colour_film
python3 -m unittest discover -s scripts -p 'test_*.py'
```

The density-to-readout grid is currently 65³. A new upstream pin needs source and numerical review: data/parameter changes can regenerate, while algorithm changes may also require a native port update. If the fixed authoring DRT changes, regenerate its [reference resources](../ocio/README.md#fixed-reference-for-creative-look-generation) too. Compact data and model conformance are separate from the [public-release licensing review](../../NOTICE.md#local-packages-versus-public-releases).
