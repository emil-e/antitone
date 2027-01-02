#!/usr/bin/env python3
"""Frame the Hasselblad guide captures for inspection, not direct publication."""

import argparse
import shutil
from pathlib import Path

from PIL import Image


def beside(*images, gap=8):
    width = sum(image.width for image in images) + (len(images) - 1) * gap
    strip = Image.new("RGBA", (width, images[0].height))
    x = 0
    for image in images:
        strip.paste(image, (x, 0))
        x += image.width + gap
    return strip


def frame(source):
    output = source / "framed"
    output.mkdir()

    def crop(name, box):
        with Image.open(source / f"{name}.png") as window:
            if window.size != (1440, 900):
                raise ValueError(f"Recheck framing for {name}: window is {window.size}")
            return window.crop(box).convert("RGB")

    def save(name, image):
        image.save(output / f"{name}.png", optimize=True)

    for name in ("readme-hero", "window-overview", "getting-started-filmstrip", "grading-photo"):
        shutil.copy(source / f"{name}.png", output)

    for name in ("analyze-review", "auto-crop"):
        save(name, crop(name, (320, 115, 760, 605)))
    for scope in ("display", "scene", "balance", "waveform"):
        name = f"scope-{scope}"
        save(name, crop(name, (1075, 40, 1428, 285)))

    # Pair the handles or selected speck with their controls at native size.
    for name, canvas, drawer in (
        ("sky-mask", (315, 48, 765, 352), (1076, 297, 1428, 601)),
        ("find-dust", (466, 286, 843, 652), (1076, 298, 1428, 664)),
    ):
        save(name, beside(crop(name, canvas), crop(name, drawer)))

    def speck(name):
        return crop(name, (536, 309, 692, 429)).resize((312, 240), Image.Resampling.NEAREST)

    save("repair", beside(speck("find-dust"), speck("repair")))

    frame = (226, 50, 854, 678)
    valley = crop("grading-photo", frame)
    save("valley", valley.resize((245, 245), Image.Resampling.LANCZOS))
    save(
        "reproduction",
        beside(crop("rendering-none", frame), valley, crop("rendering-frontier", frame), gap=12),
    )
    shutil.copy(source / "SOURCES.txt", output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("captures", type=Path, help="fresh ANTITONE_UI_CAPTURE directory")
    frame(parser.parse_args().captures)
