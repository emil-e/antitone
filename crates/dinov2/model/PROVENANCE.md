# DINOv2 encoder provenance

The [manifest](inference.sha256) pins the shared Meta DINOv2 ViT-S/14 graph and two position tables. The [Apache 2.0 license](../DINOv2-LICENSE) accompanies the encoder.

| Frozen input | SHA-256 | Derived artifacts |
| --- | --- | --- |
| Released Dust encoder, `a548b4220a101ea0d6b2924195f02e3ef3f69187:assets/models/dino.onnx` | `e51b1a60fb28071b206a3d1849f3e9c793b1677ccdf1bf49c1d7e6917713cc15` | `backbone.onnx` and `position-210.f32` |
| Centred RGB WB trial snapshot, `roll-wb-expected.onnx` (untracked export from a checkout based on `d0503631ff802ca2e5002a095aa202d3c4a0dd92`) | `9c1344c544706b67f21214f9170e3cf48432935ac1a13db84463be9ed44fa438` | `position-336.f32` |

The graph returns all normalized tokens, with dynamic batch and sequence reshapes and separately supplied positions. Each little-endian table starts with the positioned class token followed by row-major patch offsets.
