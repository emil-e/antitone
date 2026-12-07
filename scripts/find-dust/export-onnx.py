#!/usr/bin/env python3
"""Convert the frozen inference graphs; no training material is used."""

import argparse
from pathlib import Path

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
    with torch.no_grad():
        for name, (inputs, dynamic) in models.items():
            axes = {key: {0: "batch"} for key in (*inputs, "output")} if dynamic else None
            model = torch.jit.load(str(ASSETS / f"{name}.pt"), map_location="cpu").eval()
            torch.onnx.export(
                model,
                tuple(inputs.values()),
                str(directory / f"{name}.onnx"),
                opset_version=18,
                dynamo=False,
                input_names=list(inputs),
                output_names=["output"],
                dynamic_axes=axes,
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    export(parser.parse_args().output)
