"""On-disk colour material records, shared by authoring and compilation."""

from hashlib import sha256
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[2]
LIBRARY = ROOT / "assets/materials"


def unique_fields(fields):
    result = {}
    for key, value in fields:
        if key in result:
            raise ValueError(f"duplicate material field: {key}")
        result[key] = value
    return result


def read(path):
    return json.loads(path.read_bytes(), object_pairs_hook=unique_fields)


def producer_hashes(*names):
    """Record the tools used to author a candidate, independent of later edits."""
    return {name: sha256(Path(__file__).with_name(name).read_bytes()).hexdigest() for name in names}


def write_material(path, record):
    """Keep spectral samples and curve knots on individual lines for editing."""

    def rows(value, indent):
        if isinstance(value, dict):
            parts = [
                json.dumps(key) + ": " + rows(item, indent + "  ") for key, item in value.items()
            ]
            left, right = "{", "}"
        elif isinstance(value, list) and (
            len(value) > 10 or (value and isinstance(value[0], list))
        ):
            parts = [json.dumps(item, allow_nan=False) for item in value]
            left, right = "[", "]"
        else:
            return json.dumps(value, ensure_ascii=False, allow_nan=False)
        newline = "\n" + indent + "  "
        return left + newline + ("," + newline).join(parts) + "\n" + indent + right

    path.write_text(rows(record, "") + "\n", encoding="utf-8", newline="\n")


def material_ids(catalogue, family):
    ids = catalogue[family]
    if len(set(ids)) != len(ids) or not all(re.fullmatch("[a-z0-9_]{1,128}", k) for k in ids):
        raise ValueError(f"duplicate or invalid {family} IDs")
    return ids
