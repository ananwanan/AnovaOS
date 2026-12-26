# SPDX-License-Identifier: Apache-2.0
# Measure Cargo's locked musl dependency graph on the host without building or running its sources.
"""Use the prescribed stage0 to resolve default and all-static normal/build edges offline."""

import json
import os
from pathlib import Path
import subprocess
import tempfile
import tomllib

from m18_stage0 import (
    ROOT, RUST_WORK, TARGET, WORK, cached_archive, digest, directory, prepare_binaries,
    prepare_unwinder, prescribed, regular, select, verify_vendor,
)


def select_metadata(name):
    if name == "src/stage0" or name.startswith("vendor/"):
        return name
    # Keep target discovery and manifests. Exclude links in Cargo's test data and license aliases.
    if name.startswith("src/tools/cargo/") and name.endswith(("/Cargo.toml", "/Cargo.lock", ".rs")):
        return name
    return None


def summarize(lines, lock, vendor, sizes):
    """Unify repeated nodes by locked identity, including simultaneous versions of a crate."""
    nodes = {}
    for line in lines.splitlines():
        identity, flags = line.split("|")
        name, version, *_ = identity.split()
        key = (name, version.removeprefix("v"))
        selected = nodes.setdefault(key, set())
        selected.update(filter(None, flags.removesuffix(" (*)").split(",")))
    if ("cargo", "0.91.0") not in nodes:
        raise RuntimeError("Cargo package missing from resolved graph")
    local = []
    registry = []
    files = total = 0
    features = {}
    for key, flags in sorted(nodes.items()):
        entry, = (p for p in lock if (p["name"], p["version"]) == key)
        name = "-".join(key)
        features[name] = sorted(flags)
        if "source" not in entry:
            local.append(name)
            continue
        if entry["source"] != "registry+https://github.com/rust-lang/crates.io-index":
            raise RuntimeError("Unexpected non-registry input: " + name)
        if name not in sizes:
            package = vendor / name
            verify_vendor(package, entry["checksum"])
            lengths = [p.stat().st_size for p in package.rglob("*") if p.is_file()]
            sizes[name] = (len(lengths), sum(lengths))
        count, size = sizes[name]
        files += count
        total += size
        registry.append(name)
    return {"packages": len(nodes), "local": local, "registry": len(registry),
            "full_registry_directory_files": files, "full_registry_directory_bytes": total,
            "registry_packages": registry, "features": features}


def resolve(tree, rs, report):
    cargo = rs / "bin/cargo"
    rustc = rs / "bin/rustc"
    for tool in (cargo, rustc):
        tool.chmod(0o755)
    env = {"PATH": os.environ["PATH"], "LD_LIBRARY_PATH": f"{rs}/lib:/lib",
           "RUSTC": str(rustc), "CARGO_HOME": str(tree / "cargo-home"),
           "CARGO_NET_OFFLINE": "true", "LC_ALL": "C"}
    manifest = "src/tools/cargo/Cargo.toml"
    path = tree / manifest
    lock = path.with_name("Cargo.lock")
    packages = tomllib.loads(regular(lock).decode())["package"]
    report.update({"cargo_lock_sha256": digest(lock), "cargo_toml_sha256": digest(path),
                   "cargo_sha256": digest(cargo), "rustc_sha256": digest(rustc)})
    for tool in (cargo, rustc):
        report[tool.name + "_version"] = subprocess.check_output(
            [tool, "-vV"], cwd=tree, env=env, text=True, timeout=30).splitlines()[0]
    command = ["tree", "--locked", "--offline", "--manifest-path", manifest,
               "--config", 'source.crates-io.replace-with="vendored"',
               "--config", f'source.vendored.directory={json.dumps(str(tree / "vendor"))}',
               "--target", TARGET, "-p", "cargo@0.91.0", "--edges", "normal,build",
               "--prefix", "none", "--format", "{p}|{f}"]
    sizes = {}
    for profile, args in [("default", []), ("all-static", ["--features", "all-static"])]:
        output = subprocess.check_output([cargo, *command, *args], cwd=tree, env=env,
                                         text=True, timeout=120)
        result = summarize(output, packages, tree / "vendor", sizes)
        result["arguments"] = [arg.replace(str(tree), "<release>") for arg in command + args]
        report[profile] = result
        print(profile, "packages", result["packages"], "registry", result["registry"],
              "full registry files", result["full_registry_directory_files"],
              "bytes", result["full_registry_directory_bytes"])


def main():
    for path in (ROOT / "build", RUST_WORK, WORK):
        directory(path, create=True)
    lock = json.loads(regular(ROOT / "ports/bootstrap/rust-inputs.json"))
    record, = lock["sources"]
    if lock["version"] != "1.90.0" or lock["target"] != TARGET:
        raise RuntimeError("Unexpected Rust source release")
    archive = cached_archive(record, False)
    report = {"purpose": "Host Cargo package and feature resolution only. Full package sizes "
              "include unused files and exclude local sources, generated outputs and system libraries.",
              "source": record, "target": TARGET, "script_sha256": digest(Path(__file__))}
    with tempfile.TemporaryDirectory(prefix="resolve-", dir=WORK) as temporary:
        tree = Path(temporary) / "release"
        rs = Path(temporary) / "rs"
        select(archive, record["root"], tree, select_metadata, 256 * 1024 * 1024)
        report["stage0"] = prescribed(regular(tree / "src/stage0"))
        prepare_binaries(report["stage0"], rs)
        report["unwinder"] = prepare_unwinder(rs)
        resolve(tree, rs, report)
        result = Path(temporary) / "cargo-tree.json"
        result.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
        result.replace(WORK / "cargo-tree.json")


if __name__ == "__main__":
    main()
