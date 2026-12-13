"""Seed a private, offline ataraxia-tl cache from the Cargo-locked Telegram schema."""
import hashlib
import json
import os
import sys
from importlib.metadata import version
from pathlib import Path

SHA256 = "0cf9e246f0178ffcae4b6c42af6034ecd797091e3ab856c2612a414810c768d7"


def main():
    if sys.prefix == sys.base_prefix or version("ataraxia-tl") != "1.52.0":
        raise SystemExit("use the account venv with ataraxia-tl 1.52.0")
    cargo = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    sources = (cargo / "registry/src").glob("*/grammers-tl-types-0.11.0/tl/api.tl")
    for path in sources:
        data = path.read_bytes()
        if hashlib.sha256(data).hexdigest() == SHA256:
            break
    else:
        raise SystemExit("missing layer 230 schema, run cargo fetch --locked first")
    root = Path(sys.prefix) / "atarustia-tl"
    schema = root / "schema"
    schema.mkdir(parents=True, exist_ok=True)
    (schema / f"{SHA256}.tl").write_bytes(data)
    meta = {"sha256": SHA256, "layer": 230, "source": "grammers-tl-types-0.11.0"}
    (schema / "meta.json").write_text(json.dumps(meta), encoding="utf-8")
    os.environ.update(ATARAXIATL_SCHEMA_DIR=str(root), ATARAXIATL_DYNAMIC_LAYER="0")
    from ataraxiatl.tl import alltlobjects
    if alltlobjects.schema_info()["sha256"] != SHA256:
        raise SystemExit("unexpected schema in the venv")
    print("ataraxia-tl ready, layer", alltlobjects.LAYER)


if __name__ == "__main__":
    main()
