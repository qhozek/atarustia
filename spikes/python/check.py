"""Run with the target venv Python. Does not install packages or contact Telegram."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def main():
    if sys.prefix == sys.base_prefix:
        raise SystemExit("run check.py with the isolated venv interpreter")
    root = Path(__file__).resolve().parent
    env = dict(os.environ, PYO3_PYTHON=sys.executable)
    if os.name == "nt":
        env["PATH"] = sys.base_prefix + os.pathsep + env["PATH"]
    build = subprocess.run(
        ["cargo", "build", "--release", "--locked", "--message-format=json-render-diagnostics"],
        cwd=root, env=env, check=True, stdout=subprocess.PIPE, timeout=600,
    )
    binaries = [
        item["executable"] for item in map(json.loads, build.stdout.splitlines())
        if item.get("executable") and item["target"]["name"] == "atarustia-python-probe"
    ]
    binary, = binaries
    with tempfile.TemporaryDirectory() as tmp:
        # Flag accidental import from cwd or PYTHONPATH, even when both are writable.
        Path(tmp, "meval.py").write_text("raise RuntimeError('ambient import')\n")
        env["PYTHONPATH"] = tmp
        for iteration in range(1, 4):
            print(f"run={iteration}", flush=True)
            try:
                subprocess.run([binary], cwd=tmp, env=env, check=True, timeout=45)
            except subprocess.TimeoutExpired as exc:
                raise SystemExit("probe stalled during startup, GIL acquisition or shutdown") from exc


if __name__ == "__main__":
    main()
