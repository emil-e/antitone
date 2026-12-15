#!/usr/bin/env python3
"""Export the frozen Dust local CNN and verifier graphs to a staging directory."""

import argparse
from pathlib import Path
import tempfile

import onnx
from onnx import TensorProto
from onnxsim import simplify
import torch

SOURCES = Path(__file__).resolve().parents[1] / "model/export"
BATCH_SIZE = 24


def export(directory):
    directory.mkdir(parents=True, exist_ok=True)
    models = {
        "local": {"patches": torch.zeros((BATCH_SIZE, 3, 96, 96), dtype=torch.uint8)},
        "verify": {
            "local": torch.zeros((BATCH_SIZE, 154)),
            "detail": torch.zeros((BATCH_SIZE, 2, 384)),
            "context": torch.zeros((BATCH_SIZE, 2, 384)),
        },
    }

    with torch.no_grad(), tempfile.TemporaryDirectory() as temporary:
        for name, inputs in models.items():
            axes = {key: {0: "batch"} for key in (*inputs, "output")}
            source = SOURCES / f"{name}.pt"
            model = torch.jit.load(str(source), map_location="cpu").eval()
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
                    batch.dim_value = BATCH_SIZE
            if name == "local":
                # Dust supplies byte values as exact f32; simplification can drop the cast.
                patch = graph.graph.input[0]
                consumers = [node for node in graph.graph.node if patch.name in node.input]
                assert patch.type.tensor_type.elem_type == TensorProto.UINT8
                assert len(consumers) == 1 and consumers[0].op_type == "Cast"
                assert consumers[0].attribute[0].i == TensorProto.FLOAT
                patch.type.tensor_type.elem_type = TensorProto.FLOAT

            graph, checked = simplify(graph)
            assert checked
            onnx.checker.check_model(graph)
            onnx.save(graph, directory / f"{name}.onnx")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    export(parser.parse_args().output)
