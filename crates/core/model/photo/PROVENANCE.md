# Photo head provenance

The [manifest](inference.sha256) pins both photo heads. They consume normalized tokens from the shared [DINOv2 encoder](../../../dinov2/model/PROVENANCE.md).

| Frozen input | SHA-256 | Derived artifact |
| --- | --- | --- |
| Centred RGB WB trial snapshot, `roll-wb-expected.onnx` (untracked export from a checkout based on `d0503631ff802ca2e5002a095aa202d3c4a0dd92`) | `9c1344c544706b67f21214f9170e3cf48432935ac1a13db84463be9ed44fa438` | `expected-colour.onnx` |
| Tuned photo-orientation ridge checkpoint, `frozen-linear-controls.json` (untracked research snapshot) | `7bf2f260b0bed7ece7f41cf55ac8e43efb8b28f086c18ba104f77d41fcd3257f` | `clockwise-turn.f64` |

## White-balance head

The ONNX graph retains the trial's two-head expected-colour ensemble (seeds 27103 and 27330). The heads were fit on 486 digital photographs: 320 private Sony RAWs with recorded camera auto WB as the reference and 166 [Cube++](https://doi.org/10.5281/zenodo.4153431) Canon RAWs with agreed-face chart illuminants (CC BY 4.0). Cube++ camera WB and split-face chart labels were excluded from supervision. The encoder was frozen; each head used 360 AdamW updates with capture-date weighting. The Centred RGB fit protocol has SHA-256 `1c04a89406d1b7616229f06829669b3b00ba77f4805a24d9044f849625256daf`.

Held Sony, Cube++ and INTEL-TAU references check agreement with camera policy or charts, not preferred film colour. Film replay and blind review evaluate the resulting grade; film scans did not train either head. The [low-chroma fallback](../../../../docs/roll-analysis.md#4-set-shared-photographic-wb) is a roll statistic, not a trained classifier.

## Orientation head

The ridge fit used 606 private digital originals, with all four exact quarter-turn views of each original kept in the same split. The digital development and test sets contained 174 and 192 originals, respectively, separated from fitting by capture month with date guards. The ridge penalty (0.002) was selected on digital development; film was used only to evaluate transfer. The quarter-turn file packs little-endian ridge weights for row-major 3 × 3 pooled features, then the bias; columns are clockwise turns 0 through 3.

Exact private rosters, fitted checkpoints and evaluation receipts belong in the local research archive, not in the repository. The embedded artifacts and checksums support inference builds without those inputs.
