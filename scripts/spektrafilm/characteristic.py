"""Source evaluation of the colour and black-and-white reference negatives."""

from dataclasses import dataclass
import json
import math
from pathlib import Path

DEFINITION = Path(__file__).resolve().parents[2] / "assets/looks/reference-negative.json"
GRAY = 0.18


@dataclass(frozen=True)
class Characteristic:
    gamma: float
    toe: float
    knee: float

    def density(self, signal):
        if signal <= 0:
            return 0.0
        z = self.toe * (math.log(signal) - math.log(self.knee))
        softplus = max(z, 0.0) + math.log1p(math.exp(-abs(z)))
        return softplus * self.gamma / (self.toe * math.log(10))


def reference(meter_constant, *, gamma, toe, speed_density, speed_exposure):
    # Place the speed point relative to metered grey, then invert the toe there.
    speed_signal = GRAY * speed_exposure / (math.pi / 4 * meter_constant)
    power = math.expm1(math.log(10) * speed_density * toe / gamma)
    return Characteristic(gamma, toe, speed_signal / power ** (1 / toe))


_parameters = json.loads(DEFINITION.read_text())
COLOUR = reference(_parameters["meter_constant"], **_parameters["colour"])
BLACK_AND_WHITE = reference(_parameters["meter_constant"], **_parameters["black_and_white"])
