"""Numeric fitting inputs. Report identities independent of file packing."""

from hashlib import sha256

import numpy as np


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
