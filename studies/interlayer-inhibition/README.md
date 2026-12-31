# How much should one film layer inhibit another?

**Keep S4 as a shared approximation.** On measured chart spectra, it reduces pooled camera-density error and better predicts differences between channels. Which model wins depends on the stock and light. The evidence for an interaction is stronger than the evidence for the particular coefficient 4.

## What changes

The neutral curves already include development with the other layers present. **Off** uses those curves independently. [S4](../../scripts/film/README.md#directional-training-observations) compares how much dye the donor forms at its own exposure with how much it would form at the receiver’s exposure. Surplus donor suppresses the receiver; a deficit releases it. Equal exposures leave the curves unchanged. Shifting exposure before development makes the effect weaker near a flat toe or shoulder.

S2, S3 and S4 change only the multiplier on donor load for red and green receivers. Larger numbers **weaken** the interaction. Green acting on blue keeps a linear response to deficits and limits only surplus. This aims to preserve separation on mixed exposures while limiting suppression by strong donors.

## Evidence and tradeoffs

[Baseline](baseline.csv): 21 equally weighted negatives. Lower RMS optical density (OD) error is better. Gain measures separation along the observed direction; 1 matches its amplitude.

| Model | RMS OD | Separation RMS OD | Median gain | RMS OD, grey refitted |
| --- | ---: | ---: | ---: | ---: |
| Off | .03901 | .02303 | .847 | .03901 |
| S2 | .03856 | .01942 | .991 | .03892 |
| S3 | .03760 | .01870 | .976 | .03803 |
| S4 | .03705 | .01834 | .965 | .03747 |

S2 comes closest in gain but misses more of the patch differences. S4 improves total error over off in both Portra series and both LED Gold series. Off wins on outdoor Gold and both UltraMax series. Omit Portra and even the pooled ordering reverses: .03808 off versus .03821 S4. Gold supplies 13 frames; exposure brackets, charts and readout are repeated, not independent trials.

**Selection evidence, not a holdout.** Earlier screening on these charts compared full and reduced coupling, directional laws and several ways to limit their response. Half coupling beat full, but the best uniform reduction depended on the exposure model and metric. Other directional variants reduced pooled error further. S4 traded some of that improvement for agreement with historical separation and mixed-exposure wedges on other coatings, especially the drop in blue density with added green exposure. Those proxies and a five-frame ColorPlus bracket informed tuning. The benchmark uses current profiles; it does not replay those controls.

## Reproduce the comparison

Use Python 3.12 with the [film dependencies](../../scripts/film/requirements.txt) and an external copy of [Athanor 2027 at 826272ba](https://github.com/alchemy-color/athanor/tree/826272ba372b018f3051003bfff7f5e53a2feefe). The [benchmark](../../scripts/film/benchmarks/inhibition.py) and [reader](../../scripts/film/benchmarks/athanor.py) pin the files under `data/{charts,illuminants,camera,film_patches}` by SHA-256. The baseline uses [negative materials](../../assets/materials/negative/) at Antitone `4ea6326895f9`.

```sh
mkdir -p .cache
python -m scripts.film.benchmarks.inhibition /path/to/athanor > .cache/inhibition.csv
diff -u studies/interlayer-inhibition/baseline.csv .cache/inhibition.csv
```

- Join patches by name. Keep the frames that passed the original registration screen (mean channel correlation ≥ .9 against a direct prediction), using `gold_led_sg07` for Gold LED 0 EV. Score D50 `LAB_C` ≥ 4 (868 HR-1, 81 SG). With inhibition off, fit one exposure offset per frame by least squares on the other HR-1 patches or the six SG Classic greys. Lock it across models; the last table column repeats the fit per model.
- Interpolate the 10 nm measurements linearly. Beyond 730 nm hold reflectances and GE power constant; decay LED power exponentially with a 25 nm scale. Integrate reflectances under the Yujiled LED, GE tungsten or assumed outdoor D55 against bare sensitivities at 380:5:780 nm. Match the stock calibration at 18% under D55. This bypasses [RGB reconstruction](../spectral-reconstruction/). Read developed transmission through the LED and Sony A7 IV sensitivities relative to film base. Compare camera OD, not Status M or perceived colour.
- For separation, subtract each channel’s mean over coloured patches, then each patch’s mean over channels. Gain is the dot product of these predicted and measured differences divided by the squared length of the measured differences. Density errors also depend on sensitivity, registration, dye spectra and readout; they cannot identify the chemistry alone.

Chart, lamp and patch measurements © 2024–2026 Paulo Cunha Martins - Alchemy Color (Athanor 2027), [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). The baseline reports aggregate comparisons after interpolation and selection under the same terms. Camera sensitivities: Wētā Digital, [PhysLight](https://github.com/wetadigital/physlight), [Apache 2.0](https://www.apache.org/licenses/LICENSE-2.0). See [film credits and modifications](../../assets/spektrafilm/README.md).
