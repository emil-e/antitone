# What can a white-light scanner profile tell us?

A device matrix and an ICC profile can both suggest how much the scanner’s channels overlap. Neither uniquely identifies its spectral sensitivities. In this [comparison](broadband.csv), **the association with the scanner matters**: matched observations roughly halve median printing-density error on Gold, but assigning another scanner’s calibration loses the gain. Without evidence, the unconditioned fit gives mixed results.

All scanners here are simulated. The measured Gold transmission tests the film side of the calculation, not the accuracy of a particular scanner or the link between a file and its profile. See [which observations the reader accepts](../../assets/scan/README.md#broadband-scanners).

## Reproduce the fits and scores

Use the [film environment](../../scripts/film/requirements.txt) with Python 3.12. Prepare the [optical donors](optics.md), [APD table](README.md#camera-and-meter-sources) and [TM-30-15 source file](README.md#fit-a-candidate). No camera bank or private emitter curves are needed. From [Athanor 2027](https://github.com/alchemy-color/athanor/tree/826272ba372b018f3051003bfff7f5e53a2feefe), use the [HR-1 and ColorChecker SG charts](../../scripts/film/benchmarks/athanor.py) and [Gold transmission file](README.md#test-a-model-without-the-training-bank), keeping their paths under `data/`.

```sh
python -m scripts.film.broadband --apd .cache/banks/apd.csv \
  --optics .cache/donors/optics.npz --source /path/to/sources \
  --athanor /path/to/athanor --output .cache/broadband --holdouts
python -m scripts.film.benchmarks.broadband /path/to/athanor \
  --apd .cache/banks/apd.csv --fits .cache/broadband > .cache/broadband.csv
diff -u studies/scanner-characterization/broadband.csv .cache/broadband.csv
```

Choose a fresh fit directory. Its top level contains the installed candidates; subdirectories omit one film each. Compare the [provenance](../../assets/scan/broadband-provenance.json) first, including package versions, bank counts and input digests. Numerical libraries can change the last bits of the fit.

## From calibration to density

The [generator](../../scripts/film/broadband_inputs.py) combines asymmetric bells or soft-edged passbands with leakage, a common spectral window and eight possible lamps. It keeps responses with ordered RGB centroids and a dye-to-channel derivative condition number below four at mid-grey on all nine screening films. The retained 10,851 bells and 13,988 passbands have equal weight **by family**. This favours systems that separate dyes well; it isn’t a survey of scanners.

For each system the [fit](../../scripts/film/broadband.py) predicts the 27 [forward coefficients](../../assets/scan/README.md#coefficient-layout) from nine normalized entries. Fixing the three row sums leaves six chromatic degrees of freedom. The two predictors use different coordinates, calibration simulations and ridge penalties:

- **Matrix:** fit device to D65 XYZ preserving white, using HR-1 reflectances or simulated 2383 transmissions. Adapt to AP1, invert and normalize. Ridge standard deviation 0.055.
- **ICC:** use local inverse log slopes at three D50 neutrals on simulated 2383, or invert a global linear profile of the same medium. Normalize in relative XYZ coordinates. Ridge standard deviation 0.060.

Each simulation gets half the weight within its predictor. The penalties model uncertainty in those observations, not the probability that a profile belongs to the scan.

**Generic** fits a linear inverse instead, using 2,048 systems per family. For each of six [spektrafilm](../../assets/spektrafilm/) negatives, develop 384 exposures spanning ±4 stops with independent 0.5-stop channel variation. Centre readings within each film and system to weight relative changes rather than absolute offsets. Use the resulting slope without an offset at application time. This is not a camera fit evaluated at sRGB.

## Interpreting the comparison

The [benchmark](../../scripts/film/benchmarks/broadband.py) uses 32 new triangular sensor sets under D65, LED-V1 and FL11. Matrix observations come from HR-1 and profile slopes from simulated 2393. The controls apply the installed 6500 K camera fit to the same matrix, profile slopes converted to AP1, or an sRGB placeholder. The `-wrong` controls exchange observations between systems under the same lamp.

- **Gold-out** omits Gold from the scanner training targets. Score measured A3–A23, reserving A24 for control adjustments. **Gold-full** uses all films for training.
- **Kodak-SG-out** holds out each of six Kodak films in turn. **Fuji-SG-full** tests three more films absent from the targets. Both use simulated SG exposures at −2, 0 and +2 stops and a separate 18% grey pick. The screening films stay fixed. The camera controls are not refitted.

For each case, take the largest absolute channel error per patch in net Academy printing density (APD), then the median or 95th percentile across patches. `neutral_apd` subtracts the pick’s error first. Display scores are median distances in 100×Oklab after the default negative curve and ACES sRGB rendering. Use the reference’s Film white balance and exposure for both positives (`fixed_ok`), set them independently from the pick (`wb_ev_ok`), or first set Gamma Balance independently from its density spans (`gamma_wb_ev_ok`). Limited counts flag clipped manual settings where a picker could abstain. These are control replays, **not** automatic Analyze results.

The CSV averages case statistics within each lamp and group. On Gold-out, averaging the three lamps equally:

| Evidence | Camera median APD error | Scanner median APD error | Scanner wins | Camera → scanner after all three controls |
| --- | ---: | ---: | ---: | ---: |
| Device matrix | 0.1234 | 0.0571 | 79/96 | 3.04 → 0.92 |
| ICC slopes | 0.1238 | 0.0603 | 78/96 | 3.25 → 0.93 |
| None | 0.0944 | 0.0984 | 44/96 | 2.43 → 2.44 |

Swapping the matrix or profile raises APD error to 0.1282 or 0.1323. On Gold-full under FL11, generic loses to camera-sRGB (0.1133 vs 0.0748); on Fuji-SG-full across lamps it improves the average (0.1343 vs 0.1692). The same sensors and films recur across comparisons. Win counts measure consistency on these cases, not independent trials or population frequencies.

Chart and transmission measurements © 2024–2026 Paulo Cunha Martins – Alchemy Color. Film profiles © 2026 Andrea Volpato. The derived tables retain [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). See [credits and modifications](../../NOTICE.md) and the [Academy APD notice](../../assets/spektrafilm/NOTICE-Academy-APD.txt).
