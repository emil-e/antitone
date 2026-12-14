# Photo head provenance

The [manifest](inference.sha256) pins both photo heads. They consume normalized tokens from the shared [DINOv2 encoder](../../../dinov2/model/PROVENANCE.md).

| Frozen input | SHA-256 | Derived artifact |
| --- | --- | --- |
| Centred RGB WB trial snapshot, `roll-wb-expected.onnx` (untracked export from a checkout based on `d0503631ff802ca2e5002a095aa202d3c4a0dd92`) | `9c1344c544706b67f21214f9170e3cf48432935ac1a13db84463be9ed44fa438` | `expected-colour.onnx` |
| Tuned photo-orientation ridge checkpoint, `frozen-linear-controls.json` (untracked research snapshot) | `7bf2f260b0bed7ece7f41cf55ac8e43efb8b28f086c18ba104f77d41fcd3257f` | `clockwise-turn.f64` |

The ONNX graph retains the trial's expected-colour readout. The quarter-turn file packs little-endian ridge weights for row-major 3 × 3 pooled features, then the bias; columns are clockwise turns 0 through 3.
