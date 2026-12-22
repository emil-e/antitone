# Antitone licensing and acknowledgments

Copyright © Emil Sahlén.

Antitone's original code is licensed under the MIT license; see `LICENSE`. You may use, modify and redistribute it under that license. It comes without warranty. Independently licensed third-party source and assets retain their own terms and notices; the top-level license does not relicense them.

## Included components

- Adobe DNG SDK 1.7.1 build 2768 and its bundled XMP/codec dependencies: see `vendor/dng-sdk/PROVENANCE.md`, the original Adobe license and component notices.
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
- spektrafilm by Andrea Volpato, https://github.com/andreavolpato/spektrafilm, revision `3bb2c2d2801ff68b92019cf1dbcbb133d60832bc`: native algorithm ports are GPLv3; evaluated upstream colour-profile/LUT derivatives are CC BY-SA 4.0. Retained licenses, attribution and modifications are in `assets/spektrafilm/`. The top-level MIT license does not relicense these components.
- Academy APD/ADX reference, S-2008-002 v1.1 (2010): printing-density reference for [scanner characterization](assets/scan/README.md) and the adjusted exposure and density transforms for colour paper and Frontier. Original notices and modifications are recorded in `assets/spektrafilm/NOTICE-Academy-APD.txt`, copied into packages under `Licenses/spektrafilm/`.
- Frontier: the [derived responses](assets/frontier/provenance.json) use Fujifilm 350/370 rendering and correction data, spectral measurements from Fuji Photo Film (Europe) GmbH / LOGO’s Frontier Print PD V1.0 profile (2002), the CIE 1931 2° observer ([CIE, 2019](https://doi.org/10.25039/CIE.DS.xvudnb9b)) and [CIE F8](https://files.cie.co.at/Publications-datasets/CIE_illum_FLs.csv). The proprietary inputs are not included. Rights to redistribute the derived data publicly need separate review.
- Independently reconstructed colour materials: Antitone uses numeric readings from Kodak H-1-5245t and E-4002 and Fujifilm AF3-0172U6, together with ANSI/ISO 5-3 spectral products. These are Antitone reconstructions using Spektrafilm’s model, not manufacturer profiles; the publication and process records are in `assets/spektrafilm/sources/`.
- Independently sourced B&W materials: following Spektrafilm’s approach to manufacturer datasheets, Antitone publishes numeric readings and reconstructed profiles, not the original ILFORD, FOMA or Kodak publications. The accompanying `papers/` and `negatives/` source records identify the publications, process conditions and reconstruction choices. The profiles are Antitone’s reconstructions, not official manufacturer profiles. Negative reconstruction reuses the separately licensed Hanatos spectrum family.
- Rust dependencies: the selected production dependency graph's declared licenses and supplied license/notice files are inventoried in the packaged `Licenses/` directory (`Contents/Resources/Licenses/` on Mac).

## Local packages versus public releases

The maintained package command currently produces local test artifacts, not a declaration of release clearance. The generated license inventory is evidence for review, not a legal compatibility decision. Native bundled components, Cargo dependencies and asset provenance all matter; Spektrafilm-derived code and assets retain the separate terms documented in `assets/spektrafilm/README.md`.

RawSpeed is statically linked and the LGPL DHT shader is embedded. Before public binary distribution, supply the corresponding source/relinking materials their LGPL terms require and make the corresponding source of MPL-covered code such as `buildid` available. Bundled license text alone is insufficient.

Before publishing binaries publicly, review the dependency and asset license inventory again: match each bundled component's own terms, keep its notices, and re-check the Adobe SDK commercial-distribution clause. Release also involves Developer ID signing/notarization if chosen, clean-machine execution and broader platform acceptance. Do not infer release clearance from a green build or a valid ad-hoc signature.