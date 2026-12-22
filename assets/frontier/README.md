# Frontier print response

**Frontier Standard** and **Soft** take graded AP1 after interpretation and film texture. The [provider](../../crates/core/src/colour_treatments/frontier.rs) prepares the entire treatment as a creative LUT. Both banks use the original Fujifilm photographic colour rendering into printer drive, with a reconstructed conversion from that drive to the AP1 output carrier. Standard and Soft are Antitone names for two negative banks.

## Positive input

With **Simulated negative: None**, the [positive adapter](../../crates/core/src/colour_treatments/frontier/positive.rs) uses the [adjusted Academy records](../spektrafilm/README.md#positive-input-records), normalized to unit white for the scanner. The [default colour characteristic](../../docs/processing.md#metered-grey-and-the-reference-negative) converts the three protected records to optical densities `D` above base. Both banks observe the same negative.

```text
delta = density_rows × (D − Dgrey)
q = grey_codes + codes_per_OD × gains_RGB × neutral_rows × delta
```

The [positive calibration](positive.json) and [shared readout](readout.json) place 18% grey at each bank’s native coordinates. Black follows from the reference density at grey and the gain. The scale of about 448 codes/OD gives 81 codes per stop on the straight line before channel gains, 1.15 times the Crystal Archive-aligned reference. Soft gives more open shadows and lower midtone contrast.

The density matrix combines the adjusted Academy density transform with an estimated **SP-2000** observation and the Frontier software’s negative correction. The [receiver fit](../../scripts/film/README.md#scanner-bank) estimates bands against a GFX/Scanlight observation at 0.35, 0.65 and 0.95 OD. It fits the mean response across nine stocks and levels to one paired-frame target. Both scanner and printing-density Jacobians use the [empirically corrected dyes](../scan/README.md#fit); relative gamma uses the catalogue dyes. Their conditional mean wavelengths are about 635.5, 525.6 and 448.5 nm; these are estimates, not factory spectral curves. For each stock, the software-corrected scanner Jacobian times the inverse Academy printing-density Jacobian and diagonal relative gamma maps balanced densities to the scanner. Average across stocks and normalize rows before composing with the density transform.

## Selected colour stock

The [stock adapter](../../crates/core/src/colour_treatments/frontier/negative.rs) shares [nominal exposure and development](../../crates/core/src/colour_treatments/spektrafilm/negative.rs) with colour film/paper processing. It integrates dye/base transmission against [RGB illumination bands](sensor.json), normalizes flux at film base and computes optical density `OD = −log10(relative transmission)`. This separate observer approximates SP3000 illumination on a monochrome detector with constant response within each band. Its original measurement provenance is unverified.

At scene grey, channel balance is `b = mean(Dgrey) / Dgrey`. The [stock parameters](negative.json) supply a common density scale and per-bank diagonal neutral slopes:

```text
delta = neutral_stock_bank × (b × (OD − Dgrey))
q = grey_codes_bank + codes_per_OD × delta × gains_RGB
```

The spectral channels already define the density basis; do not apply the positive adapter again. Retaining `mean(Dgrey)` preserves stock density strength. Diagonal calibration reduces tint without normalizing away each stock’s characteristic response. The stock scale, about 408 codes/OD, aligns the generic reference’s Standard neutral exposure curve to Fuji Crystal Archive Type II/None.

## Native readout and output reconstruction

Both adapters use the [same code continuation](../../crates/core/src/colour_treatments/frontier/readout.rs): negative codes clamp to zero; above 1015, `1023 − 64/(q − 1007)` approaches 1023. Grey is already in native coordinates. Adding a source-mode offset would move it twice.

The [authoring tool](../../scripts/frontier/bake.py) retains each source shaper’s first constant interval and grey ordinate, joins the interior with monotone Hermite curves and evaluates the 32³ printer-drive bank. It reconstructs paper colour from the regular 9³ patch subset of the 2002 Frontier Print PD profile. Spectra are integrated under CIE F8 with the paper white adapted to D65. Natural cubic interpolation in log XYZ preserves the measured grid including its shorter final interval.

To carry print colour into the display rendering, the tool fits the decoded printer response in Oklab. It separates the neutral track from the colour residuals and fits smooth local corrections across drive levels, giving weight to unclipped near-neutral samples and the outer surface. A radial shoulder approaches the Display P3 boundary. The inverse 100-nit Display P3 ACES transform yields the AP1 carrier. The print response retains its own black and grey tints, including stock-dependent floors; do not add a pedestal subtraction or neutral override.

A separable Gaussian smooths a 129³ formed-code grid in AP1 with σ0.5 and radius 2. Odd reflection preserves lower endpoints; upper boundaries extend constantly. Even nodes form `density-standard.f32.z` and `density-soft.f32.z`, zlib-compressed 65³ little-endian float32 AP1/D60 samples, first axis fastest. Preparation samples them trilinearly on uniform native codes in `[0,1023]³`. This smoothing acts on colour coordinates, not neighbouring image pixels.

## Regenerate from supplied files

Normal builds use the derived responses. For offline regeneration use Python 3.12 with the [pinned packages](../../scripts/frontier/requirements.txt). [Provenance](provenance.json) identifies the source files, digests and rights caveats. Supply the original installation’s `PARAM/imgp` directory, the PD profile’s DevD and CIED numeric rows as tab-separated text (918 rows including patch identifier and name, without headers), and the CIE tables:

```sh
python -m pip install -r scripts/frontier/requirements.txt
python scripts/frontier/bake.py /path/to/PARAM/imgp pd-chart0.txt pd-chart1.txt \
  CIE_xyz_1931_2deg.csv CIE_illum_FLs.csv .cache/frontier-response-candidate
```

The command checks source digests, requires a fresh destination and compares the uncompressed samples against the catalogue. Run `python -m unittest discover -s scripts -p test_bake.py` in the same environment for synthetic interpolation, smoothing and gamut controls. It rebuilds the output volumes, not the input calibration. Source availability does not establish redistribution permission.

## Preparation and saved projects

[Shared preparation](../../crates/core/src/colour_treatments/authoring.rs) samples the complete process into a uniform 65³ ACEScct/AP1 creative LUT. Interpolation approximates the analytic response, especially at weak-record transitions and on strongly signed colours. [Projects](../../docs/projects.md#save-colour-treatment-choices) store the variant and optional stock ID. All providers use the same GPU tetrahedral operation, followed by ordinary [selected-output ACES](../../docs/colour-and-output.md#colour-treatments-precede-output-rendering). [Controls](../../tests/fixtures/frontier/README.md) distinguish source-model correspondence, creative-cube execution and standalone LUT storage.
