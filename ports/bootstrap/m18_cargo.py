# SPDX-License-Identifier: Apache-2.0
# Stage the locked Cargo workspace and turn OpenSSL's generated make rules into guest actions.
"""Run Perl generators on the host. Leave all static library compilation to the guest."""

import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import tempfile
import tomllib

from m18_arithmetic import CACHE, LOCK, SEED, extract
from m18_stage0 import (
    ROOT, TARGET, digest, directory, fetch, inventory, regular, select, verify_vendor,
)


WORKSPACE = "src/tools/cargo/"
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
OPENSSL = "openssl-src-300.5.0+3.5.0"
PREFIX = "/persist/m18/openssl"
MAX_FILE = 256 * 1024 * 1024
NATIVE = {
    "curl-sys": "curl", "libgit2-sys": "git2", "libnghttp2-sys": "nghttp2",
    "libsqlite3-sys": "sqlite3", "libssh2-sys": "ssh2", "libz-sys": "z",
}
ARCHIVES = ("libcrypto.a", "libssl.a")


def workspace_member(name):
    if not name.startswith(WORKSPACE):
        return None
    relative = name.removeprefix(WORKSPACE)
    # Upstream test fixtures and member licence aliases contain symlinks. Preserve the
    # original root notices and all local members needed for locked workspace resolution.
    if relative.startswith("tests/") or relative.endswith(("/LICENSE-APACHE", "/LICENSE-MIT")):
        return None
    return "cargo/" + relative


def registry_inputs(workspace):
    manifest = tomllib.loads(regular(workspace / "Cargo.toml").decode())
    package = manifest["package"]
    if (package["name"], package["version"]) != ("cargo", "0.91.0"):
        raise RuntimeError("Unexpected Cargo workspace version")
    for name in ("build.rs", "src/cargo/lib.rs", "src/bin/cargo/main.rs", "git-commit-info",
                 "LICENSE-APACHE", "LICENSE-MIT", "LICENSE-THIRD-PARTY",
                 "src/etc/man/cargo.1", "src/doc/man/generated_txt/cargo.txt"):
        regular(workspace / name)
    packages = tomllib.loads(regular(workspace / "Cargo.lock").decode())["package"]
    registry = {}
    for item in packages:
        if "source" not in item:
            continue
        key = item["name"] + "-" + item["version"]
        if item["source"] != REGISTRY or key in registry:
            raise RuntimeError("Unexpected or duplicate Cargo dependency: " + key)
        registry[key] = item["checksum"]
    if OPENSSL not in registry:
        raise RuntimeError("Cargo lock lacks the prescribed OpenSSL source")
    return registry


def openssl_graph(cwd, area, env, destination):
    """Run the selected Perl rules, recording make's expanded tool arguments without linking."""
    recorders = area / "recorders"
    recorders.mkdir()
    # Preserve the configured tool names (including the build information in the C headers).
    # Only the source generators run on the host. Record argv after make and shell expansion.
    for tool in ("gcc", "ar", "ranlib"):
        script = recorders / tool
        script.write_text("#!/bin/sh\nset -eu\n"
                          f"printf '%s\\000' {tool} \"$@\" '' >> \"$M18_ACTIONS\"\n")
        script.chmod(0o755)
    actions = area / "actions"
    env = dict(env, M18_ACTIONS=str(actions), PATH=f"{recorders}:{env['PATH']}")
    for targets in (["build_generated"], list(ARCHIVES)):
        subprocess.run(["make", "-j1", *targets], cwd=cwd, env=env, check=True, timeout=900)
    if any(p.suffix in {".a", ".o", ".so"} for p in cwd.rglob("*")):
        raise RuntimeError("Unexpected host binary in OpenSSL source tree")

    tree = destination / "src"
    tree.mkdir()
    # Makefile and Perl configuration are host-specific. Only C inputs enter the work disk.
    for path in cwd.rglob("*"):
        if path.suffix in {".c", ".h", ".inc", ".def"} and path.is_file():
            copy = tree / path.relative_to(cwd)
            copy.parent.mkdir(exist_ok=True, parents=True)
            copy.write_bytes(regular(path))

    objects = set()
    members = {name: [] for name in ARCHIVES}
    indexed = set()
    data = regular(actions)
    if not data.endswith(b"\0\0"):
        raise RuntimeError("Truncated OpenSSL build graph")
    with (tree / "commands.sh").open("x") as script:
        script.write("# Compile the generated static OpenSSL graph with the guest M11 seed.\n")
        for record in data[:-2].split(b"\0\0"):
            tool, *args = record.decode().split("\0")
            if tool == "gcc" and args[-4:-2] == ["-c", "-o"]:
                output, source = args[-2:]
                for path, extension in ((output, ".o"), (source, ".c")):
                    if (path.startswith("/") or ".." in Path(path).parts
                            or not re.fullmatch(r"[A-Za-z0-9_.+/~-]+", path)
                            or not path.endswith(extension)):
                        raise RuntimeError("Invalid OpenSSL path: " + path)
                regular(tree / source)
                (tree / output).parent.mkdir(parents=True, exist_ok=True)
                if output in objects or (tree / output).exists():
                    raise RuntimeError("Duplicate OpenSSL object: " + output)
                objects.add(output)
                script.write(shlex.join(["openssl_object", output, *args[:-4], "-c", source]) + "\n")
            elif (tool == "ar" and len(args) >= 3 and args[0] == "qc"
                  and args[1] in members):
                _, name, *group = args
                if name in indexed or not set(group) <= objects:
                    raise RuntimeError("Invalid OpenSSL archive group: " + name)
                members[name].extend(group)
            elif tool == "ranlib" and len(args) == 1 and args[0] in members:
                indexed.add(args[0])
            else:
                raise RuntimeError("Unexpected OpenSSL action: " + shlex.join([tool, *args])[:200])
        if indexed != set(ARCHIVES) or objects != set().union(*members.values()):
            raise RuntimeError("Incomplete OpenSSL archive graph")
        for name, group in members.items():
            if not group or len(set(group)) != len(group):
                raise RuntimeError("Missing or duplicate OpenSSL archive members: " + name)
            (tree / (name + ".rsp")).write_text("".join(obj + "\n" for obj in group))
            script.write(f"openssl_archive {name}\n")
    return {name: len(group) for name, group in members.items()}


def openssl_input(source, destination):
    """Use the M11 musl seed for Perl configuration without editing vendored sources."""
    lock = json.loads(regular(LOCK))
    seed, = (entry for entry in lock["sources"] if entry[3] == SEED)
    name, url, sha256, _ = seed
    directory(CACHE, create=True)
    fetch(CACHE / name, [url, *lock["mirrors"].get(name, [])], sha256,
          os.environ.get("ANOVA_SOURCE_CACHE"))
    # Select portable C to avoid build-time assembler generation and CPU-specific assumptions.
    configure = [
        "perl", "./Configure", "linux-x86_64", f"--prefix={PREFIX}",
        f"--openssldir={PREFIX}/ssl", "--libdir=lib", "no-shared", "no-module",
        "no-engine", "no-async", "no-tests", "no-ssl3", "no-comp", "no-zlib",
        "no-zlib-dynamic", "no-md2", "no-rc5", "no-weak-ssl-ciphers", "no-camellia",
        "no-idea", "no-seed", "no-asm", "no-makedepend",
    ]
    with tempfile.TemporaryDirectory(prefix="openssl-", dir=destination.parent) as temporary:
        area = Path(temporary)
        extract(CACHE / name, SEED, area)
        tools = area / SEED / "bin"
        cwd = area / "source"
        shutil.copytree(source, cwd)
        env = {
            "PATH": f"{tools}:{os.defpath}", "LC_ALL": "C", "SOURCE_DATE_EPOCH": "1758153600",
            "CC": "gcc", "AR": "ar", "RANLIB": "ranlib",
            "CFLAGS": "-Os -g0 -pipe -fPIC -fcf-protection=none",
        }
        machine = subprocess.check_output(
            [tools / "gcc", "-dumpmachine"], cwd=cwd, env=env, text=True, timeout=15).strip()
        if machine != "x86_64-linux-musl":
            raise RuntimeError("Unexpected OpenSSL build target: " + machine)
        subprocess.run(configure, cwd=cwd, env=env, check=True, timeout=300)
        destination.mkdir()
        members = openssl_graph(cwd, area, env, destination)
        headers = destination / "include/openssl"
        headers.mkdir(parents=True)
        for path in (cwd / "include/openssl").glob("*.h"):
            (headers / path.name).write_bytes(regular(path))
        for name in ("ssl.h", "opensslv.h", "configuration.h"):
            regular(headers / name)
        (destination / "LICENSE.txt").write_bytes(regular(source / "LICENSE.txt"))
    return {"source": OPENSSL, "seed_sha256": sha256, "machine": machine,
            "host_generation": ["build_generated", *ARCHIVES], "guest_archive_members": members,
            "configure": configure, "cflags": env["CFLAGS"],
            "source_date_epoch": env["SOURCE_DATE_EPOCH"], "files_sha256": inventory(destination)}


def prepare(archive, base, dest):
    """Populate a fresh /persist/m18 tree from the caller's authenticated Rust archive."""
    fixture = regular(ROOT / "tests/guest/m18/cargo_subset.rs")
    (dest / "cargo-consumer.rs").write_bytes(fixture)
    workspace = dest / "cargo"
    select(archive, base, dest, workspace_member, MAX_FILE)
    registry = registry_inputs(workspace)

    def locked_vendor(name):
        parts = name.split("/", 2)
        if len(parts) == 3 and parts[0] == "vendor" and parts[1] in registry:
            return name
        return None

    # Cargo must resolve the entire workspace lock, including inactive target and dev
    # dependencies. The smaller normal/build graph alone cannot supply that metadata.
    select(archive, base, dest, locked_vendor, MAX_FILE)
    vendor = dest / "vendor"
    for name, checksum in registry.items():
        verify_vendor(vendor / name, checksum)
    packages = {}
    for crate, link in NATIVE.items():
        key, = (key for key in registry if key.startswith(crate + "-"))
        manifest = tomllib.loads(regular(vendor / key / "Cargo.toml").decode())
        if manifest["package"]["links"] != link:
            raise RuntimeError("Unexpected Cargo native linkage: " + key)
        packages[key] = f"native/lib/lib{link}.a"
    commit, short, date = regular(workspace / "git-commit-info").decode().splitlines()
    if (regular(workspace / "git-commit-hash").decode().strip() != commit
            or short != commit[:9] or short != "840b83a10" or date != "2025-07-30"):
        raise RuntimeError("Unexpected Cargo release identity")
    native = openssl_input(vendor / OPENSSL / "openssl", dest / "openssl")
    return {"package": "cargo@0.91.0", "target": TARGET, "features": ["default", "all-static"],
            "workspace_commit": commit, "native_archives": packages,
            "manifest_sha256": digest(workspace / "Cargo.toml"),
            "lock_sha256": digest(workspace / "Cargo.lock"), "registry": registry,
            "openssl": native, "output": "/persist/m18/bin/cargo",
            "consumer": "/persist/m18/bin/cargo-consumer"}
