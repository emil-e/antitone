# Antitone licensing and acknowledgments

Copyright © Emil Sahlén.

Antitone's original code is licensed under GPL-3.0-only; see `LICENSE`. Earlier versions were released under MIT, and that grant remains available for those versions in the [historical LICENSE](https://github.com/emil-e/antitone/blob/09f5773e5c746a95243fece2bf83caaba6635aec/LICENSE). Components and assets with independent terms retain their own licenses and notices; this license does not replace them.

## Included components

- Adobe DNG SDK 1.7.1 build 2768 and bundled XMP/codec dependencies: see the [SDK provenance and licensing](vendor/dng-sdk/PROVENANCE.md). Antitone follows digiKam's interpretation of GPL compatibility and retains Adobe's terms, including the commercial-product indemnity.
- This software is based in part on the work of the Independent JPEG Group.
- XMP includes the RSA Data Security, Inc. MD5 Message-Digest Algorithm and UUID support with their retained notices.
- LibRaw 0.22.3: dual LGPL/CDDL licensing. Original copyright and license files accompany packages.
- GPU DHT shader: derived from Anton Petrusevich's DHT, copyright 2013, with LGPL 2.1 selected. Source, modifications and license are retained in [`dht.wgsl`](crates/raw/src/raw/demosaic/dht.wgsl) and [its provenance and license](crates/raw/native/dht/README.md); packages include these materials.
- RawSpeed, revision [`804ae3bcc70c`](https://github.com/darktable-org/rawspeed/tree/804ae3bcc70c9362518dab8a039310d26516af1d): LGPL; original license and credits accompany packages. The embedded camera database is retained unmodified under CC BY-SA 3.0, with attribution to RawSpeed contributors and its original license declaration.
- pugixml 1.15: MIT, copyright Arseny Kapoulkine; the original license accompanies packages.
- LLVM OpenMP 22.1.8: the original LLVM OpenMP license accompanies the bundled runtime.
- Burn and CubeCL: production Rust license files and declarations are included in the dependency inventory.
- DINOv2: Find dust, Analyze and photo orientation share Meta’s pretrained ViT-S/14 backbone. Its [Apache 2.0 license](crates/dinov2/DINOv2-LICENSE) accompanies the embedded Burn model under `Licenses/DINOv2/`.
- IBM Plex fonts: SIL Open Font License 1.1, retained in `assets/fonts/OFL.txt`.
- OpenColorIO-derived rendering algorithms: retained notice in `assets/ocio/LICENSE-OpenColorIO.txt`. The production executable does not dynamically link the OCIO reference library.
- spektrafilm by Andrea Volpato, https://github.com/andreavolpato/spektrafilm, revision `3bb2c2d2801ff68b92019cf1dbcbb133d60832bc`: Antitone’s [colour film and print model](assets/spektrafilm/README.md) is substantially derived from Spektrafilm’s material profiles and algorithms. Native algorithm ports are GPLv3; [material data](assets/materials/catalogue.json) derived from the profiles and LUTs retain the upstream notice: Copyright (c) 2026 Andrea Volpato. Licensed under CC BY-SA 4.0. Retained licenses, attribution and modifications are in `assets/spektrafilm/`.
- Paulo Cunha Martins - Alchemy Color (Athanor 2027), copyright © 2024–2026. Antitone adapts the [reflectance table](https://github.com/alchemy-color/athanor/tree/826272ba372b018f3051003bfff7f5e53a2feefe) by matching material and illuminant spectra to mapped colours, blending them and projecting onto film sensitivities. The [compressed original](assets/materials/illumination/provenance.json) and [derived tables](assets/formation/provenance.json) retain the [CC BY-SA 4.0 licence](https://creativecommons.org/licenses/by-sa/4.0/).
- Academy APD/ADX reference, S-2008-002 v1.1 (2010): printing-density reference for [scanner characterization](assets/scan/README.md) and the adjusted exposure and density transforms for colour paper and Frontier. Original notices and modifications are recorded in `assets/spektrafilm/NOTICE-Academy-APD.txt`, copied into packages under `Licenses/spektrafilm/`.
- Frontier: the [derived responses](assets/frontier/provenance.json) use Fujifilm 350/370 rendering and correction data, spectral measurements from Fuji Photo Film (Europe) GmbH / LOGO’s Frontier Print PD V1.0 profile (2002), the CIE 1931 2° observer ([CIE, 2019](https://doi.org/10.25039/CIE.DS.xvudnb9b)) and [CIE F8](https://files.cie.co.at/Publications-datasets/CIE_illum_FLs.csv). The proprietary inputs are not included. This provenance record identifies the source material and does not establish permission to redistribute the derived data.
- Antitone’s colour material readings: [Kodak H-1-5245t, E-4002 and Fujifilm AF3-0172U6](assets/spektrafilm/sources/) inform the EXR, Pro Image II and Fujiflex profiles. [Kodak E-7022, H-1-5203t, E-4050 and H-1-2393t](assets/materials/measurements/) inform Gold 200, Portra 400 and the Vision Premier 2393 wedge. Portra 400 uses Spektrafilm’s effective dye estimates. Density fits use ANSI/ISO 5-3 spectral products. These are not manufacturer profiles.
- Independently sourced B&W materials: following Spektrafilm’s approach to manufacturer datasheets, Antitone publishes numeric readings and reconstructed profiles, not the original ILFORD, FOMA or Kodak publications. The accompanying `papers/` and `negatives/` source records identify the publications, process conditions and reconstruction choices. The profiles are Antitone’s reconstructions, not official manufacturer profiles. Negative reconstruction reuses the separately licensed Hanatos spectrum family.
- Rust dependencies: the selected production dependency graph's declared licenses and supplied license/notice files are inventoried in the packaged `Licenses/` directory (`Contents/Resources/Licenses/` on Mac).

## Local packages versus public releases

LibRaw and RawSpeed are statically linked, and the LGPL DHT shader is embedded. The notices in local packages identify the components and their licenses; for binary redistribution, see the [release source materials](docs/build-and-delivery.md#releasing-a-tag) and [instructions for rebuilding with modified RAW libraries](docs/build-and-run.md#rebuild-with-modified-raw-libraries).
