"""Numeric fitting inputs. Report identities independent of file packing."""

from hashlib import sha256

import numpy as np


APD_SHA256 = "50bfb192b467f41a6903e44c4d4f15bb5413937f8b94b0696330019d37952f1f"


def read_apd(path):
    apd = np.loadtxt(path, delimiter=",", dtype="<f8")
    if apd.shape != (186, 4) or sha256(apd.tobytes()).hexdigest() != APD_SHA256:
        raise ValueError("unexpected APD responsivities")

    return apd


def archive(path):
    data = np.load(path, allow_pickle=False)
    if not isinstance(data, np.lib.npyio.NpzFile):
        raise ValueError(f"{path}: expected NPZ")
    return data


def array(source, name, shape):
    value = np.asarray(source[name])
    if value.shape != shape or value.dtype.kind not in "iuf" or not np.isfinite(value).all():
        raise ValueError(f"{name}: expected finite real array of shape {shape}")
    value = value.astype("<f8", copy=False)
    print(name, sha256(value.tobytes()).hexdigest())
    return value
