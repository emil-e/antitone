# Dust model provenance

The [manifest](inference.sha256) pins the local CNN and context verifier ONNX graphs. The frozen [TorchScript export inputs](export/) are the published snapshots at `a548b4220a101ea0d6b2924195f02e3ef3f69187:assets/models/`. See the [Dust training guide](../../../scripts/find-dust/README.md#learning-to-recognize-strands) for the export command and replacement checks.

The verifier uses detail and context tokens from the shared [DINOv2 encoder](../../dinov2/model/PROVENANCE.md).
