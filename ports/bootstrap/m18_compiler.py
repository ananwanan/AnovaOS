# SPDX-License-Identifier: Apache-2.0
# Select Rust's bootstrap, sysroot and compiler sources and freeze the guest's offline resolution.
"""Record the exact release inputs and the musl-specific compiler projection separately."""

import json
import os
from pathlib import Path
import subprocess
import tempfile
import tomllib

from m18_stage0 import TARGET, digest, regular, select, verify_vendor


REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
EDITOR_INPUTS = {
    "src/etc/rust_analyzer_eglot.el", "src/etc/rust_analyzer_helix.toml",
    "src/etc/rust_analyzer_settings.json", "src/etc/rust_analyzer_zed.json",
}


def registry(path):
    entries = tomllib.loads(regular(path).decode())["package"]
    result = {}
    for package in entries:
        if "source" not in package:
            continue
        key = package["name"] + "-" + package["version"]
        if package["source"] != REGISTRY or key in result:
            raise RuntimeError("Unrecognized compiler dependency: " + key)
        result[key] = package["checksum"]
    return result


def adapt(path, before, after):
    """Apply just one release-specific edit and retain the unmodified bytes."""
    data = regular(path).decode()
    if data.count(before) != 1:
        raise RuntimeError("Unexpected Rust build input: " + str(path))
    path.rename(path.with_name(path.name + ".upstream"))
    path.write_text(data.replace(before, after))


def compiler_workspace(tree):
    # Drop tools outside the compiler's path closure. Cargo will prune the upstream
    # lock offline. Retain the original lock, driver manifest and LLVM link recipe.
    for name in ("Cargo.toml", "Cargo.lock"):
        path = tree / name
        path.with_name(name + ".upstream").write_bytes(regular(path))
    (tree / "Cargo.toml").write_text(
        '# Build only the rustc-main graph from this Rust distribution.\n'
        '[workspace]\nresolver = "2"\nmembers = ["compiler/rustc"]\n'
        'exclude = ["library", "src/bootstrap", "src/build_helper"]\n'
        '[profile.release.package.rustc_thread_pool]\noverflow-checks = false\n')
    # Keep the driver and LLVM static but let musl load proc macros dynamically.
    # Defer LLVM archives until the final link instead of copying them into rustc_llvm.rlib.
    adapt(tree / "compiler/rustc_driver/Cargo.toml",
          'crate-type = ["dylib"]', 'crate-type = ["rlib"]')
    adapt(tree / "compiler/rustc_llvm/build.rs", '("static", "--link-static")',
          '("static:-bundle", "--link-static")')


def resolve(tree, lock, rs, vendor, home, *, prune=False):
    """Resolve with the prescribed Cargo. Never compile or run dependency build scripts."""
    cargo, rustc = rs / "bin/cargo", rs / "bin/rustc"
    for tool in (cargo, rustc):
        tool.chmod(0o755)
    env = {"PATH": os.environ["PATH"], "LD_LIBRARY_PATH": f"{rs}/lib:/lib",
           "RUSTC": str(rustc), "CARGO_HOME": str(home), "RUSTC_BOOTSTRAP": "1",
           "CARGO_NET_OFFLINE": "true", "CARGO_TARGET_DIR": str(home / "metadata"),
           "LC_ALL": "C"}
    features = {"Cargo.lock": "rustc-main/llvm", "library/Cargo.lock": "sysroot/backtrace"}
    args = [cargo, "metadata", "--offline", "--format-version=1", "--filter-platform", TARGET,
            "--manifest-path", (tree / lock).with_suffix(".toml"),
            "--config", 'source.crates-io.replace-with="vendored"',
            "--config", f'source.vendored.directory={json.dumps(str(vendor))}']
    if lock in features:
        args.extend(["--features", features[lock]])
    if not prune:
        args.append("--frozen")
    graph = json.loads(subprocess.check_output(args, cwd=tree, env=env, timeout=300))
    if prune:
        old = registry(tree / "Cargo.lock.upstream")
        for key, checksum in registry(tree / lock).items():
            if old.get(key) != checksum:
                raise RuntimeError("Compiler projection changed a dependency: " + key)

    # The guest has no host registry, git checkout, or source tree outside the prepared disk.
    # Record the actual input manifests without leaking per-run temporary directory paths.
    manifests = []
    for package in graph["packages"]:
        key = package["name"] + "-" + package["version"]
        manifest = Path(package["manifest_path"])
        if package["source"] is None:
            manifests.append(manifest.relative_to(tree).as_posix())
        elif package["source"] == REGISTRY and manifest == vendor / key / "Cargo.toml":
            manifests.append("vendor/" + key + "/Cargo.toml")
        else:
            raise RuntimeError("Unexpected Cargo source for " + key)
    return sorted(manifests)


def prepare(archive, base, dest, rs, profile):
    tree = dest / "rust"
    members = {"src/stage0", "src/version", "src/ci/channel", "git-commit-hash",
               "git-commit-info", "LICENSE-APACHE", "LICENSE-MIT"}
    if profile not in {"bootstrap", "std", "rustc"}:
        raise RuntimeError("Unknown compiler profile")
    prefixes = ()
    locks = []
    if profile in {"bootstrap", "rustc"}:
        members.update(EDITOR_INPUTS)
        prefixes += ("src/bootstrap/", "src/build_helper/")
        locks.append("src/bootstrap/Cargo.lock")
    if profile in {"std", "rustc"}:
        prefixes += ("library/",)
        locks.append("library/Cargo.lock")
        if profile == "rustc":
            members.update({"Cargo.toml", "Cargo.lock"})
            prefixes += ("compiler/",)
            locks.append("Cargo.lock")

    def source(name):
        if name.startswith(("compiler/rustc_codegen_gcc/", "compiler/rustc_codegen_cranelift/")):
            return None
        return name if name in members or name.startswith(prefixes) else None

    select(archive, base, tree, source, 256 * 1024 * 1024)
    for name in members:
        regular(tree / name)
    commit, short, date = regular(tree / "git-commit-info").decode().splitlines()
    if (regular(tree / "src/version").strip() != b"1.90.0"
            or regular(tree / "src/ci/channel").strip() != b"stable"
            or regular(tree / "git-commit-hash").decode().strip() != commit
            or short != commit[:9] or date != "2025-09-14"):
        raise RuntimeError("Unexpected Rust release identity")
    if profile != "bootstrap":
        # A musl sysroot needs rlibs. Never request an unsupported static-CRT dylib.
        adapt(tree / "library/std/Cargo.toml",
              'crate-type = ["dylib", "rlib"]', 'crate-type = ["rlib"]')
        (tree / "consumer.rs").write_text(
            '// SPDX-License-Identifier: Apache-2.0\n'
            '//! Consume heap allocation and a worker thread from the selected sysroot.\n'
            'fn main() {\n'
            '    let values = vec![17_u32, 25];\n'
            '    let job = std::thread::spawn(move || values.into_iter().sum::<u32>());\n'
            '    println!("answer={}", job.join().unwrap());\n'
            '}\n')
    original = {name: digest(tree / name) for name in locks}
    allowed = {}
    for name in locks:
        for key, checksum in registry(tree / name).items():
            if allowed.setdefault(key, checksum) != checksum:
                raise RuntimeError("Inconsistent release checksums for " + key)

    def dependency(name):
        parts = name.split("/", 2)
        if len(parts) == 3 and parts[0] == "vendor" and parts[1] in allowed:
            return name
        return None

    with tempfile.TemporaryDirectory(prefix="compiler-", dir=dest.parent) as tmp:
        staging = Path(tmp)
        vendor = staging / "vendor"
        select(archive, base, staging, dependency, 256 * 1024 * 1024)
        # Cargo enumerates the entire directory source even while pruning the root lock.
        # Verify the release checksums before allowing the host resolver to read these files.
        for key, checksum in sorted(allowed.items()):
            verify_vendor(vendor / key, checksum)
        if profile == "rustc":
            compiler_workspace(tree)
            resolve(tree, "Cargo.lock", rs, vendor, staging / "cargo-home", prune=True)
        selected = {}
        for name in locks:
            selected.update(registry(tree / name))
        (tree / "vendor").mkdir()
        for key in sorted(selected):
            (vendor / key).rename(tree / "vendor" / key)
        manifests = {lock: resolve(tree, lock, rs, tree / "vendor", staging / "frozen-home")
                     for lock in locks}
    return {"profile": profile, "release_locks": original, "registry": selected,
            "offline_manifests": manifests, "rust_commit": commit, "rust_date": date,
            "guest_locks": {name: digest(tree / name) for name in locks},
            "compiler_projection": profile == "rustc",
            "driver": "guest Cargo 1.89.0 and the M18 launcher",
            "inherited": ["musl", "CRT", "libunwind", "stage0 linker", "M11 C/C++ tools"],
            "stages": {"bootstrap": ["bootstrap"], "std": ["stage0-std"],
                       "rustc": ["bootstrap", "stage0-std", "stage1-rustc", "stage1-std",
                                 "stage2-rustc", "stage2-std"]}[profile]}
