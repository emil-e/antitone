# From a negative to a photograph

A bright sky exposes the film more than a shaded hillside. On the developed negative the sky is denser, so the scanning camera sees *less* light there. To recover the positive, Antitone estimates how much exposure produced each density. Simply reversing the brightness of the scan would ignore how the film responded to light.

## Camera light

Start with the light measured by the scanning camera, before white balance or a display curve. This is where lens corrections apply. A flat field, made by photographing the bare light without film, corrects remaining unevenness in the scanning setup. Otherwise a dim corner of the light source would look like denser film and become a bright corner in the positive.

### Ordered RGB source measurements

With all three LEDs on at once, each camera channel sees a mixture of the lights. With three separate exposures, Antitone sums the camera channels at the same position in each exposure. The resulting red, green and blue values identify the **lights**, not the camera’s sensor primaries. Keep the negative still: combining the exposures doesn’t align them.

For a single capture the [scan light](../guide/conversion.md#scan-light) and camera matrix select the colour response. An ordered RGB source uses the summed response automatically. Its viewing transform is for inspection and Digital, not negative inversion. [Analyze](roll-analysis.md) still estimates one calibration for the roll, so use one scanning setup per roll.

## Film base and nominal exposure

Clear, developed film gives us a reference, **Dmin**. It includes the colour of the base and any orange mask. A patch that passes half as much light as the clear film has a net optical density of about 0.30. A quarter as much gives 0.60. Each halving adds the same amount of density.

For B&W we compare the total light in all three channels. For colour the challenge is separating the contributions of the dyes: the camera’s red channel, for example, responds to more than one dye. The [scanner model](../studies/scanner-characterization/) accounts for the camera and scan light. The [film model](../studies/film-basis/) separates the film’s colour records so we can estimate the exposure of each one.

### Metered grey and the reference negative

On the straight part of the film’s characteristic curve, each extra stop adds about 0.30 times **Gamma** to the density. At a gamma of 0.6, that’s 0.18 per stop. The toe and shoulder describe the bends in the shadows and highlights. Changing the curve keeps the film’s speed point fixed, so middle grey can move.

Antitone’s default curve places metered grey at 0.18 in linear working RGB. The nominal B&W reference places grey about four stops above the speed point at 0.10 density above base. For colour it’s about 2.8 stops above the 0.15 point. [Analyze](roll-analysis.md) meters the actual pictures separately.

## Curve balance is not white balance

Suppose a grey wall looks neutral in the sun but blue in the shade. A white balance adjustment moves both colours together. **Gamma Balance** changes how the channels respond to density, so it can correct a cast that varies with exposure. **Hold midtone colour** compensates with white balance to keep one reference grey steady while the shadows and highlights change.

## Output

Inversion gives us a positive in linear working RGB. Digital RAWs start on this side of the process. The Photo adjustments come before the shared Project grade, then film texture, a creative LUT and Reproduction. With no simulated negative selected, [colour printing](../assets/spektrafilm/README.md#positive-input-records) and [Frontier](../assets/frontier/README.md#positive-input) use the default curve to estimate the densities of a reference negative from the graded positive.

Those choices belong to the photograph, even in a scene-linear EXR. For display or a JPEG or TIFF, the [ACES output transform](../assets/ocio/README.md) also renders the photograph for the chosen gamut and brightness. The operating system handles the final conversion to the monitor.
