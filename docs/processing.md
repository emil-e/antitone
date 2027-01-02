# From a negative to a photograph

A bright sky exposes the film more than a shaded hillside. On the developed negative the sky is denser, so the scanning camera sees *less* light there. To recover the positive, Antitone estimates how much exposure produced each density. Simply reversing the brightness of the scan would ignore how the film responded to light.

## Camera light

Start with the light measured by the scanning camera, before white balance or a display curve. This is where lens corrections apply. A flat field, made by photographing the bare light without film, corrects remaining unevenness in the scanning setup. Otherwise a dim corner of the light source would look like denser film and become a bright corner in the positive.

### Ordered RGB source measurements

With all three LEDs on at once, each camera channel sees a mixture of the lights. With three separate exposures, Antitone sums the camera channels at the same position in each exposure. The resulting red, green and blue values identify the **lights**, not the camera’s sensor primaries. Keep the negative still: combining the exposures doesn’t align them.

An ordered RGB source uses the summed response automatically. Its viewing transform is for inspection and Digital, not negative inversion.

### Single captures

[Capture Setup](../guide/conversion.md#capture-setup) describes the device and light for the roll. A camera uses its colour matrix and either the selected white-light temperature or the simultaneous RGB response. An RGB scanner uses a provisional separated-band model: each channel sees its own light, not the sum of three camera channels.

For a white-light scanner, the [response](../assets/scan/README.md#broadband-scanners) depends on what the file tells us about the device. A scanner DNG can contain a standard sRGB matrix even when its channels are device measurements. Treating that as a calibration would give different scanners the same supposed sensor response. Instead, use a device matrix when supported, otherwise a linked scanner profile, otherwise a fit that assumes neither.

These observations belong to the capture. Switching setups reinterprets the same samples without rereading metadata or changing the measured film base. [Analyze](roll-analysis.md), manual calibration and rendering use the same response for each source. Analyze still estimates one calibration for the roll, so use one scanning setup per roll.

## Film base and nominal exposure

Clear, developed film gives us a reference, **Dmin**. It includes the colour of the base and any orange mask. A patch that passes half as much light as the clear film has a net optical density of about 0.30. A quarter as much gives 0.60. Each halving adds the same amount of density.

For B&W we compare the total light in all three channels. For colour the challenge is separating the contributions of the dyes: the camera’s red channel, for example, responds to more than one dye. The [scanner model](../studies/scanner-characterization/) accounts for the device and scan light. The [film model](../studies/film-basis/) separates the film’s colour records so we can estimate the exposure of each one.

### Metered grey and the reference negative

On the straight part of the film’s characteristic curve, each extra stop adds about 0.30 times **Gamma** to the density. At a gamma of 0.6, that’s 0.18 per stop. The toe and shoulder describe the bends in the shadows and highlights. Changing the curve keeps the film’s speed point fixed, so middle grey can move.

Antitone’s default curve places metered grey at 0.18 in linear working RGB. The nominal B&W reference places grey about four stops above the speed point at 0.10 density above base. For colour it’s about 2.8 stops above the 0.15 point. [Analyze](roll-analysis.md) meters the actual pictures separately.

## Curve balance is not white balance

Suppose a grey wall looks neutral in the sun but blue in the shade. A white balance adjustment moves both colours together. **Gamma Balance** changes how the channels respond to density, so it can correct a cast that varies with exposure. **Hold midtone colour** compensates with white balance to keep one reference grey steady while the shadows and highlights change.

## Grading the positive

Inversion gives us a positive in linear working RGB. Digital RAWs start on this side of the process. The [Photo layers](../guide/grading.md#adjustment-layers) apply first, then the shared Project grade.

Within a layer, **Dynamic Range** sees the picture after Exposure and White balance but before Contrast. It compares neighbourhoods at several scales so it can darken a bright sky without flattening the texture in the clouds. A mask limits where the correction applies, not which neighbours inform it. Neither a crop nor an export tile defines a new edge of the photograph.

**Toe** and **Shoulder** in the Tone panel work on individual pixels after Contrast. Unlike the bends in the film curve, they shape the positive around middle grey without changing the model used to invert the negative.

## Output

Film texture, a creative LUT and Reproduction follow the grade. With no simulated negative selected, [colour printing](../assets/spektrafilm/README.md#positive-input-records) and [Frontier](../assets/frontier/README.md#positive-input) use the default curve to estimate the densities of a reference negative from the graded positive.

Those choices belong to the photograph, even in a scene-linear EXR. For display or a JPEG or TIFF, the [ACES output transform](../assets/ocio/README.md) also renders the photograph for the chosen gamut and brightness. The operating system handles the final conversion to the monitor.

## Requesting pixels

Describe the image on the grid where you need it, then request the whole image or a region with [`Demand`](../crates/evaluation/src/evaluation/context.rs). Give the evaluator related requests together, such as a viewport and its Fit underlay. The evaluator chooses how to divide the work. For example, two adjacent export blocks may need many of the same neighbours. The evaluator can compute a shared input once while still delivering bounded blocks in complete row bands.

Choose delivery according to what the consumer can use. Measurements can reduce blocks as they arrive. A codec needs ordered scanlines and has a limit on the rows it can assemble at once. The viewer needs GPU images. It awaits the requested view, but polls a refresh of the previous view only once: if that batch would have to wait, it can be dropped without starting production or submitting a partial frame.
