# Spektrafilm source conformance

`conformance.json` contains controlled observations from executed upstream spektrafilm at revision `3bb2c2d2801ff68b92019cf1dbcbb133d60832bc`. The [exporter](../../../scripts/spektrafilm/export.py) generates them alongside the [runtime data](../../../assets/spektrafilm/README.md).

For each selectable camera-negative/print-medium pair, eight supplied AP1 inputs exercise neutral, coloured, signed, HDR and zero-light cases. Observations include film exposure, developed density, paper exposure/density and the pre-inverse authoring-reference RGB. The native checks use source exposures for grey placement and supplied dye amounts to test printing and viewed output independently of [S4 formation](../../../assets/spektrafilm/README.md#named-colour-negatives). [Frontier controls](../frontier/README.md) check the shared formation against independent NumPy calculations. The GPU forward reference also compares representative stock/medium bakes with direct S4 evaluation.

`paper-bake.json` covers [positive-input processing](../../../assets/spektrafilm/README.md#positive-input-records) on all ten media. Independent NumPy evaluation supplies each medium’s log exposures and tetrahedral interpolation of the 65³ ACEScct carrier. It rounds inputs to float32, locates each tetrahedron in smooth RGB coordinates, inverts the corners by damped fixed-point iteration and tone bisection, and rounds encoded nodes to float32 before interpolation. For the CIELAB comparison, decode the interpolated carrier to AP1 and use OCIO’s 100-nit Display P3 ACES transform. Reusing the wider paper authoring reference here changes the expected gamut compression, particularly on the signed blue probe.

The final 17 probes mix a muted edge with a saturated red emitter: contrast can reverse along this changing-colour path. A separate [exposure ramp](../../../crates/core/src/colour_treatments/spektrafilm/direct_paper/tests.rs) checks increasing brightness at fixed emitter chromaticity.

`paper-ramps.json` supplies synthetic anchor ratios and luminances. The [GPU test](../../../crates/core/src/colour_treatments/spektrafilm/tests/gpu/direct.rs) samples intermediate colours and exposure offsets to report creative-cube approximation separately from conformance to the baked response.

`supra-original.json` captures a 5³ Supra paper-only numeric asset from main commit `f0749f9d80d9c28b98fb0430f4c253c630bbeb11`. The [project tests](../../../crates/core/tests/look_project.rs) use it as an imported LUT, not as an appearance target for current bakes.

No photographs or scanner-device measurements are included. Spektrafilm data derivatives retain the attribution and CC BY-SA terms in [the source-data notice](../../../assets/spektrafilm/LICENSE-data.txt). The [original Academy notice](../../../assets/spektrafilm/NOTICE-Academy-APD.txt) covers the APD/ADX reference used in the exposure and density transforms.
