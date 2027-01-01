# SPDX-License-Identifier: Apache-2.0
# Assemble authenticated GCC inputs and a guest checksum inventory for safe staged resumption.
"""Reuse the first-stage source selector and host arithmetic recipe without staging a GCC output."""

import json
from pathlib import Path, PurePosixPath
import shutil
import subprocess
import sys
import tempfile

import m18_arithmetic as arithmetic
import m18_gcc_source
from gcc_probe import ROOT, directory, regular


def checkpoint_inputs(dest):
    """Bind guest resume admission to actual source and arithmetic bytes, not just JSON."""
    checksums = {}
    for folder in ("gcc-source", "gcc-math"):
        manifest = dest / folder / "INPUTS.json"
        records = json.loads(regular(manifest))["files"]
        checksums[folder + "/INPUTS.json"] = arithmetic.digest(manifest)
        for name, record in records.items():
            relative = PurePosixPath(name)
            if (not m18_gcc_source.SOURCE_PATH.fullmatch(name) or relative.is_absolute()
                    or ".." in relative.parts or relative.as_posix() != name
                    or name in (".", "INPUTS.json")):
                raise RuntimeError("Invalid GCC checkpoint input: " + name)
            path = dest / folder / name
            sha = arithmetic.digest(path)
            if (sha != record["sha256"] or path.stat().st_size != record["bytes"]):
                raise RuntimeError("Changed GCC checkpoint input: " + str(path))
            checksums[folder + "/" + name] = sha
    target = dest / "gcc-inputs.sha256"
    with target.open("x") as out:
        for name, sha in sorted(checksums.items()):
            out.write(f"{sha}  {name}\n")
    return arithmetic.digest(target)


def prepare(dest):
    """Stage only selected release sources, launcher and consumer sources and host math package."""
    directory(dest)
    port = ROOT / "ports/bootstrap"
    # The original selector restricts its output to a fresh direct child of build/.
    # Move the selected tree intact so generator inputs retain their modes and times.
    with tempfile.TemporaryDirectory(prefix="m18-gcc-inputs-", dir=ROOT / "build") as tmp:
        source = Path(tmp) / "gcc-source"
        m18_gcc_source.prepare(source, "stage1")
        manifest = json.loads(regular(source / "INPUTS.json"))
        source.rename(dest / "gcc-source")

    subprocess.run([sys.executable, port / "m18_arithmetic.py"], check=True)
    package = arithmetic.WORK / "package"
    records = arithmetic.input_records(json.loads(regular(arithmetic.LOCK)))
    arithmetic.check_package(package, records)
    deps = dest / "gcc-math"
    shutil.copytree(package, deps, symlinks=True)
    arithmetic.check_package(deps, records)
    fixture = ROOT / "tests/guest/m18"
    for source in (port / "m18_gcc_driver.c", fixture / "stage1.c", fixture / "stage1.cpp"):
        with (dest / source.name).open("xb") as out:
            out.write(regular(source))

    return {
        "target": arithmetic.TARGET,
        "archive": manifest["archive"],
        "source_inventory_sha256": arithmetic.digest(dest / "gcc-source/INPUTS.json"),
        "checkpoint_inputs_sha256": checkpoint_inputs(dest),
        "source_data": manifest["source_data"],
        "host_arithmetic_sha256": arithmetic.digest(deps / "INPUTS.json"),
        "host_arithmetic": [row[3] for row in records if row[3] != arithmetic.SEED],
        "guest_target": "all-gcc",
        "compiler_inputs": {"stage1": "/tc", "stage2": "stage1", "stage3": "stage2"},
        "inherited": ["make", "as", "ld", "ar", "ranlib", "musl", "CRT", "libgcc", "libstdc++"],
        "binutils_aliases": {"/m18-gcc/tools/as": "/tc/bin/as",
                             "/m18-gcc/tools/real-ld": "/tc/bin/ld"},
        "consumers": {"stage1.c": {"stdout": "stage1-c=42", "exit": 17},
                      "stage1.cpp": {"stdout": "stage1-cpp=42", "exit": 23}},
        "comparison": "Exact stage2/stage3 drivers, frontends, collect2, specs and both consumers",
    }
