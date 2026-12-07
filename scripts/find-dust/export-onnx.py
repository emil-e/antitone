#!/usr/bin/env python3
"""Convert the frozen inference graphs; no training material is used."""

import argparse
from pathlib import Path
import tempfile

import onnx
from onnx import TensorProto
from onnxsim import simplify
import torch

ASSETS = Path(__file__).resolve().parents[2] / "assets/models"


def export(directory):
    directory.mkdir(parents=True, exist_ok=True)
    models = {
        "local": ({"patches": torch.zeros((24, 3, 96, 96), dtype=torch.uint8)}, True),
        "dino": ({"patches": torch.zeros((24, 3, 210, 210))}, False),
        "verify": (
            {
                "local": torch.zeros((24, 154)),
                "detail": torch.zeros((24, 2, 384)),
                "context": torch.zeros((24, 2, 384)),
            },
            True,
        ),
    }
    with torch.no_grad(), tempfile.TemporaryDirectory() as temporary:
        for name, (inputs, dynamic) in models.items():
            axes = {key: {0: "batch"} for key in (*inputs, "output")} if dynamic else None
            model = torch.jit.load(str(ASSETS / f"{name}.pt"), map_location="cpu").eval()
            raw = Path(temporary) / f"{name}.onnx"
            torch.onnx.export(
                model,
                tuple(inputs.values()),
                str(raw),
                opset_version=18,
                dynamo=False,
                input_names=list(inputs),
                output_names=["output"],
                dynamic_axes=axes,
            )
            graph = onnx.load(raw)
            for value in [*graph.graph.input, *graph.graph.output]:
                batch = value.type.tensor_type.shape.dim[0]
                if batch.dim_param == "batch":
                    batch.dim_value = 24
            if name == "local":
                # Bytes enter as exact f32 values, so the first cast is redundant.
                patch = graph.graph.input[0]
                consumers = [node for node in graph.graph.node if patch.name in node.input]
                assert patch.type.tensor_type.elem_type == TensorProto.UINT8
                assert len(consumers) == 1 and consumers[0].op_type == "Cast"
                assert consumers[0].attribute[0].i == TensorProto.FLOAT
                patch.type.tensor_type.elem_type = TensorProto.FLOAT
            if dynamic:
                graph, checked = simplify(graph)
                assert checked
            onnx.checker.check_model(graph)
            onnx.save(graph, directory / f"{name}.onnx")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    export(parser.parse_args().output)
