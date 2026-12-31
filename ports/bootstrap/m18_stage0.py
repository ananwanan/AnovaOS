# SPDX-License-Identifier: Apache-2.0
# Prepare Rust's prescribed musl stage0 and an isolated lexer or Cargo platform source graph.
"""Authenticate archives and select regular members sequentially with bounded metadata history."""

import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib

from rust_probe import ROOT, WORK as RUST_WORK, cached_archive, digest, directory, regular

sys.path.insert(0, str(ROOT / "ports/gcc"))
from fetch import fetch

WORK = ROOT / "build/m18-stage0"
TARGET = "x86_64-unknown-linux-musl"
VERSION = "1.89.0"
COMPONENTS = ("rustc", "rust-std", "cargo")
DEPENDENCIES = {"memchr", "unicode-properties", "unicode-xid"}
STAGE0_SHA = "05f9bc20d622ffeedf9c56b73fd4fb0b0a27d67b8d0c09460d01209cc2d41604"
FIXTURE = ROOT / "tests/guest/m18/lexer"
PLATFORM = "cargo-platform"
# Cargo resolves serde's disabled cfg(any()) edge when generating the lock as well.
PLATFORM_REGISTRY = ("serde-1.0.219", "serde_derive-1.0.219", "proc-macro2-1.0.95",
                     "quote-1.0.40", "syn-2.0.104", "unicode-ident-1.0.18")


def prescribed(data):
    if hashlib.sha256(data).hexdigest() != STAGE0_SHA:
        raise RuntimeError("Unexpected Rust src/stage0")
    fields = dict(line.split("=", 1) for line in data.decode().splitlines()
                  if line and not line.startswith("#"))
    if (fields["compiler_version"] != VERSION or fields["compiler_date"] != "2025-08-07"
            or fields["dist_server"] != "https://static.rust-lang.org"):
        raise RuntimeError("Unexpected stage0 compiler identity")
    packages = {}
    for component in COMPONENTS:
        name = f"{component}-{VERSION}-{TARGET}.tar.xz"
        member = f"dist/{fields['compiler_date']}/{name}"
        packages[component] = {"name": name, "sha256": fields[member],
                               "url": fields["dist_server"] + "/" + member}
    return packages


def select(archive, base, destination, choose, limit):
    """The callback maps authenticated members to relative paths, never follow tar links."""
    with tarfile.open(archive, "r:*") as tar:
        while (member := tar.next()) is not None:
            # Python 3.12 retains every scanned TarInfo. This
            # one-pass selector extracts only the current regular member, never
            # resolves links or looks up earlier names, so no history is needed.
            # Use next() directly: TarFile's iterator indexes the retained list.
            tar.members.clear()
            if member.isdir() or not member.name.startswith(base + "/"):
                continue
            name = member.name[len(base) + 1:]
            relative = choose(name)
            if relative is None:
                continue
            for path in (name, relative):
                parts = PurePosixPath(path).parts
                if (not parts or path.startswith("/") or "\\" in path or ".." in parts
                        or "/".join(parts) != path):
                    raise RuntimeError("Invalid selected member path: " + path)
            if not member.isfile() or not 0 <= member.size <= limit:
                raise RuntimeError("Invalid selected member: " + member.name)
            output = destination / relative
            output.parent.mkdir(parents=True, exist_ok=True)
            with tar.extractfile(member) as source, output.open("xb") as stream:
                shutil.copyfileobj(source, stream, 256 * 1024)
                if stream.tell() != member.size:
                    raise RuntimeError("Short archive read: " + name)


def registry(lock):
    entries = [entry for entry in tomllib.loads(lock.decode())["package"]
               if entry.get("source") == "registry+https://github.com/rust-lang/crates.io-index"
               and entry["name"] in DEPENDENCIES]
    if len(entries) != len(DEPENDENCIES) or {p["name"] for p in entries} != DEPENDENCIES:
        raise RuntimeError("Incomplete or ambiguous lexer dependency lock")
    return {p["name"] + "-" + p["version"]: p["checksum"] for p in entries}


def verify_vendor(path, checksum):
    metadata = json.loads(regular(path / ".cargo-checksum.json"))
    if metadata["package"] != checksum:
        raise RuntimeError("Vendor package does not match the Rust lock: " + path.name)
    files = inventory(path)
    del files[".cargo-checksum.json"]
    if files != metadata["files"]:
        raise RuntimeError("Vendor file inventory mismatch: " + path.name)


def inventory(path):
    return {p.relative_to(path).as_posix(): digest(p) for p in sorted(path.rglob("*"))
            if not p.is_dir() or p.is_symlink()}


def platform_member(name):
    cargo = "src/tools/cargo/"
    package = "crates/cargo-platform/"
    if name in {"src/stage0", "LICENSE-APACHE", "LICENSE-MIT"}:
        return name
    if name.startswith("vendor/") and name.split("/", 2)[1] in PLATFORM_REGISTRY:
        return name
    if not name.startswith(cargo):
        return None
    path = name.removeprefix(cargo)
    if path in {"Cargo.toml", "Cargo.lock"}:
        return "upstream/" + path
    if path in {"LICENSE-APACHE", "LICENSE-MIT", "LICENSE-THIRD-PARTY",
                package + "Cargo.toml", package + "README.md"} or path.startswith(package + "src/"):
        return "platform/" + path
    return None


def platform_registry(path, *, projected):
    """Require the release identities, including both inactive and active dependencies."""
    entries = tomllib.loads(regular(path).decode())["package"]
    local, = (p for p in entries if p["name"] == PLATFORM and "source" not in p)
    if local["version"] != "0.3.1" or local["dependencies"] != ["serde"]:
        raise RuntimeError("Unexpected cargo-platform release")
    packages = {}
    for entry in entries:
        key = entry["name"] + "-" + entry["version"]
        if key not in PLATFORM_REGISTRY:
            if projected and entry is not local:
                raise RuntimeError("Unexpected platform lock entry: " + key)
            continue
        if (key in packages or entry.get("source") !=
                "registry+https://github.com/rust-lang/crates.io-index"):
            raise RuntimeError("Unexpected platform source: " + key)
        packages[key] = entry["checksum"]
    if set(packages) != set(PLATFORM_REGISTRY):
        raise RuntimeError("Incomplete cargo-platform lock")
    return packages


def platform_workspace(dest, rs, packages):
    """Keep the upstream crate unchanged and narrow its enclosing virtual workspace."""
    upstream = regular(dest / "upstream/Cargo.toml").decode()
    workspace = tomllib.loads(upstream)["workspace"]
    project = dest / "platform"
    manifest = project / "Cargo.toml"
    package = upstream[upstream.index("[workspace.package]"):upstream.index("[workspace.dependencies]")]
    lints = upstream[upstream.index("[workspace.lints."):upstream.index("[package]")]
    manifest.write_text(
        '# Project Cargo workspace inheritance for just the original platform library.\n'
        '[workspace]\nmembers = ["crates/cargo-platform"]\n'
        f'resolver = {json.dumps(workspace["resolver"])}\n\n'
        f'{package}[workspace.dependencies]\n'
        f'serde = {json.dumps(workspace["dependencies"]["serde"])}\n\n{lints}')
    inherited = tomllib.loads(regular(manifest).decode())["workspace"]
    if any(inherited[k] != workspace[k] for k in ("package", "lints")):
        raise RuntimeError("Cargo workspace inheritance changed")

    # Use the prescribed Cargo to write the bounded lock, with no host build or network.
    cargo, rustc = rs / "bin/cargo", rs / "bin/rustc"
    for tool in (cargo, rustc):
        tool.chmod(0o755)
    env = {"PATH": os.environ["PATH"], "LD_LIBRARY_PATH": f"{rs}/lib:/lib",
           "RUSTC": str(rustc), "CARGO_HOME": str(dest.parent.parent / "cargo-home"),
           "CARGO_NET_OFFLINE": "true", "LC_ALL": "C"}
    subprocess.run([cargo, "generate-lockfile", "--offline",
                    "--config", 'source.crates-io.replace-with="vendored"',
                    "--config", f'source.vendored.directory={json.dumps(str(dest / "vendor"))}'],
                   cwd=project, env=env, timeout=120, check=True)
    if platform_registry(project / "Cargo.lock", projected=True) != packages:
        raise RuntimeError("Projected lock diverges from Cargo's release lock")


def prepare_source(dest, profile="lexer"):
    lock = json.loads(regular(ROOT / "ports/bootstrap/rust-inputs.json"))
    if lock["version"] != "1.90.0" or lock["target"] != TARGET:
        raise RuntimeError("Unexpected Rust source release")
    record, = lock["sources"]
    directory(RUST_WORK, create=True)
    archive = cached_archive(record, False)
    if profile == PLATFORM:
        select(archive, record["root"], dest, platform_member, 1024 * 1024)
        for path in ("LICENSE-APACHE", "LICENSE-MIT", "LICENSE-THIRD-PARTY",
                     "crates/cargo-platform/Cargo.toml", "crates/cargo-platform/src/lib.rs"):
            regular(dest / "platform" / path)
        dependencies = platform_registry(dest / "upstream/Cargo.lock", projected=False)
        for name, checksum in dependencies.items():
            verify_vendor(dest / "vendor" / name, checksum)
        return {"source": record, "stage0_sha256": STAGE0_SHA,
                "packages": prescribed(regular(dest / "src/stage0")), "registry": dependencies,
                "workspace": "Cargo platform library only, projected with upstream inheritance"}
    if profile != "lexer":
        raise RuntimeError("Unexpected stage0 component")
    dependencies = registry(regular(FIXTURE / "Cargo.lock"))
    prefixes = ("compiler/rustc_lexer/", *(f"vendor/{p}/" for p in dependencies))
    metadata = {"src/stage0", "Cargo.lock", "LICENSE-APACHE", "LICENSE-MIT"}
    select(archive, record["root"], dest,
           lambda name: name if name in metadata or name.startswith(prefixes) else None,
           1024 * 1024)
    for name in metadata | {"compiler/rustc_lexer/Cargo.toml", "compiler/rustc_lexer/src/lib.rs",
                             "compiler/rustc_lexer/src/cursor.rs"}:
        regular(dest / name)
    if registry(regular(dest / "Cargo.lock")) != dependencies:
        raise RuntimeError("Guest lock differs from Rust's lexer dependencies")
    for name, checksum in dependencies.items():
        verify_vendor(dest / "vendor" / name, checksum)
    return {"source": record, "stage0_sha256": STAGE0_SHA,
            "packages": prescribed(regular(dest / "src/stage0")), "registry": dependencies}


def binary_path(component, name):
    if name in {"LICENSE-APACHE", "LICENSE-MIT", "LICENSE-THIRD-PARTY", "COPYRIGHT",
                "git-commit-hash", "version"}:
        return f"licenses/{component}/{name}"
    if component == "rust-std":
        prefix = f"rust-std-{TARGET}/lib/rustlib/{TARGET}/lib/"
        if name.startswith(prefix):
            return name.split("/", 1)[1]
    elif component == "cargo" and name == "cargo/bin/cargo":
        return "bin/cargo"
    elif component == "rustc":
        if name == f"rustc/lib/rustlib/{TARGET}/bin/rust-lld":
            return "bin/rust-lld"
        if name == "rustc/bin/rustc" or re.fullmatch(r"rustc/lib/librustc_driver-[0-9a-f]+\.so", name):
            return name.removeprefix("rustc/")
    return None


def prepare_binaries(packages, rs):
    cache = WORK / "cache"
    directory(cache, create=True)
    for component, record in packages.items():
        archive = cache / record["name"]
        fetch(archive, [record["url"]], record["sha256"])
        select(archive, archive.name.removesuffix(".tar.xz"), rs,
               lambda name: binary_path(component, name), 320 * 1024 * 1024)
        notices = rs / "licenses" / component
        for name in ("LICENSE-APACHE", "LICENSE-MIT", "git-commit-hash", "version",
                     "LICENSE-THIRD-PARTY" if component == "cargo" else "COPYRIGHT"):
            regular(notices / name)
    driver, = (rs / "lib").glob("librustc_driver-*.so")
    for path in (driver, rs / "bin/rust-lld"):
        subprocess.run(["strip", "--strip-unneeded", str(path)], check=True)
    for name in ("cargo", "rustc", "rust-lld"):
        digest(rs / "bin" / name)
    libs = rs / "lib/rustlib" / TARGET / "lib"
    if not list(libs.glob("libstd-*.rlib")) or not (libs / "self-contained/libc.a").is_file():
        raise RuntimeError("Missing stage0 std or musl startup inputs")


def prepare_unwinder(rs):
    lock = json.loads(regular(ROOT / "ports/gcc/inputs.json"))
    cache = ROOT / "build/toolchain"
    directory(cache, create=True)
    inputs = {}
    for name, url, checksum, base in lock["sources"]:
        if name not in {"bootstrap.tgz", "gcc-11.2.0.tar.xz"}:
            continue
        path = cache / name
        fetch(path, [url, *lock["mirrors"].get(name, [])], checksum)
        names = ({"lib/libgcc_s.so.1": "lib/libgcc_s.so.1"} if name == "bootstrap.tgz" else
                 {n: "licenses/unwinder/" + n for n in ("COPYING3", "COPYING.RUNTIME")})
        select(path, base, rs, names.get, 1024 * 1024)
        inputs[name] = checksum
    for name in ("lib/libgcc_s.so.1", "licenses/unwinder/COPYING3", "licenses/unwinder/COPYING.RUNTIME"):
        regular(rs / name)
    return inputs


def prepare(run, profile="lexer"):
    if not re.fullmatch(r"run-[0-9]+", run):
        raise RuntimeError("Expected an existing stage0 run name")
    for path in (ROOT / "build", WORK, WORK / run):
        directory(path)
    with tempfile.TemporaryDirectory(prefix="stage-", dir=WORK / run) as temp:
        tree = Path(temp) / "inputs"
        rs = tree / "rs"
        source = tree / "source"
        manifest = prepare_source(source, profile)
        prepare_binaries(manifest["packages"], rs)
        manifest["unwinder"] = prepare_unwinder(rs)
        if profile == PLATFORM:
            platform_workspace(source, rs, manifest["registry"])
        manifest["files_sha256"] = inventory(tree)
        (tree / "INPUTS.json").write_text(json.dumps(manifest, indent=2) + "\n")
        tree.rename(WORK / run / "inputs")


if __name__ == "__main__":
    prepare(*sys.argv[1:])
