# SPDX-License-Identifier: Apache-2.0
# Prepare an isolated M18 compiler disk and record both host inputs and guest recipes.
"""Only release sources and explicitly identified seeds enter the offline workspace."""

import json
from pathlib import Path
import re
import sys
import tempfile

import m18_backend
import m18_cargo
import m18_compiler
import m18_gcc
from m18_stage0 import (
    ROOT, RUST_WORK, TARGET, WORK, cached_archive, digest, directory, inventory, prepare_binaries,
    prepare_unwinder, prescribed, regular, select,
)


PORT = ROOT / "ports/bootstrap"
PROFILES = {"gcc", "bootstrap", "std", "cargo", "backend", "rustc", "toolchain"}


def compiler_sysroot(tree):
    """Supplement the small M11 package from its already authenticated installed stage."""
    work = ROOT / "build/toolchain"
    stage = work / "stage/tc"
    package = work / "package/tc"
    directory(stage)
    directory(package)
    # CMake runs against the whole installed stage. Native crates may also require musl
    # subdirectories outside M11's CLI subset. Never stage host headers or replace inputs.
    additions = tree / "extra"
    additions.mkdir()
    for path in sorted((stage / "include").rglob("*.h")):
        relative = path.relative_to(stage)
        if (package / relative).exists():
            continue
        dest = additions / "tc" / relative
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(regular(path))
    for name in ("libutil.a", "libresolv.a", "libcrypt.a", "libxnet.a",
                 "gcc/x86_64-linux-musl/11.2.0/libgcc_eh.a"):
        path = stage / "lib" / name
        if path.exists() and not (package / "lib" / name).exists():
            dest = additions / "tc/lib" / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(regular(path))
    (tree / "toolchain.sha256").write_bytes(regular(work / "package.sha256"))
    return {"stage_sha256": digest(work / "stage.sha256"),
            "extra": sorted(inventory(additions))}


def guest_script(dest, name):
    filename = "m18_" + name + ".sh"
    with (dest / filename).open("xb") as out:
        out.write(regular(PORT / filename))
    return "/bootstrap/sh /persist/m18/" + filename


def disk_tree(disk, inodes):
    """Reject unsupported file types and paths before passing a source directory to mke2fs."""
    count = 11  # Reserved inodes and lost+found.
    for path in disk.rglob("*"):
        name = "/persist/" + path.relative_to(disk).as_posix()
        if (path.is_symlink() or not (path.is_file() or path.is_dir())
                or len(name.encode()) > 512 or len(path.name.encode()) > 255
                or path.stat().st_size > 256 * 1024 * 1024):
            raise RuntimeError("Unsupported compiler disk entry: " + name)
        count += 1
    if count >= inodes:
        raise RuntimeError(f"No room for build outputs: {count} of {inodes} inodes used")
    return count


def rust_inputs(profile, dest, rs, meta):
    """The combined profile builds Cargo with the guest's second compiler and sysroot."""
    for path in (RUST_WORK, WORK):
        directory(path, create=True)
    lock = json.loads(regular(PORT / "rust-inputs.json"))
    if lock["version"] != "1.90.0" or lock["target"] != TARGET:
        raise RuntimeError("Unexpected Rust source release")
    source, = lock["sources"]
    archive = cached_archive(source, False)
    meta.update(target=TARGET, release=source)
    base = source["root"]
    select(archive, base, dest,
           lambda p: p if p in {"LICENSE-APACHE", "LICENSE-MIT", "src/stage0"} else None,
           1024 * 1024)
    if profile != "backend":
        meta["stage0"] = prescribed(regular(dest / "src/stage0"))
        prepare_binaries(meta["stage0"], rs)
        meta["unwinder"] = prepare_unwinder(rs)
    commands = []
    if profile in {"backend", "rustc", "toolchain"}:
        meta["backend"] = m18_backend.prepare(archive, base, dest)
        commands.append(guest_script(dest, "backend"))
    if profile in {"bootstrap", "std", "rustc", "toolchain"}:
        component = "rustc" if profile == "toolchain" else profile
        meta["compiler"] = m18_compiler.prepare(archive, base, dest, rs, component)
        commands.append(guest_script(dest, "compiler") + " " + component)
    if profile in {"cargo", "toolchain"}:
        stage = "stage2" if profile == "toolchain" else "seed"
        meta["cargo"] = m18_cargo.prepare(archive, base, dest)
        meta["cargo"]["compiler"] = stage
        commands.append(guest_script(dest, "cargo") + " " + stage)
    return commands


def prepare(profile, run, inode_limit):
    if profile not in PROFILES or not re.fullmatch(r"run-[0-9]+", run):
        raise RuntimeError("Invalid compiler build profile or run directory")
    parent = ROOT / "build/m18-build"
    for path in (ROOT / "build", parent, parent / run):
        directory(path)
    with tempfile.TemporaryDirectory(prefix="staging-", dir=parent / run) as tmp:
        tree = Path(tmp) / "inputs"
        rs = tree / "rs"
        disk = tree / "disk"
        dest = disk / "m18"
        dest.mkdir(parents=True)
        (disk / ".anova-abi").write_bytes(b"linux.x86_64.v1\n")
        meta = {"profile": profile, "sysroot": compiler_sysroot(tree)}
        if profile == "gcc":
            meta["target"] = "x86_64-linux-musl"
            meta["gcc"] = m18_gcc.prepare(dest)
            commands = [guest_script(dest, "gcc")]
        else:
            commands = rust_inputs(profile, dest, rs, meta)
        guest_script(dest, "recover")
        (dest / "profile").write_text(profile + "\n")
        (dest / "build.sh").write_text(
            "# Run only the selected offline M18 build steps.\nset -eu\n"
            + "\n".join(commands) + "\n"
            + f"printf '%s\\n' '[M18:BUILD:COMPLETE] {profile}'\n")
        meta["commands"] = commands
        meta["preparation_sha256"] = {
            name: digest(ROOT / name) for name in (
                "ports/bootstrap/m18_build.py", "ports/bootstrap/m18_stage0.py",
                "ports/bootstrap/m18_backend.py", "ports/bootstrap/m18_compiler.py",
                "ports/bootstrap/m18_cargo.py", "ports/bootstrap/m18_arithmetic.py",
                "ports/bootstrap/rust-inputs.json", "ports/bootstrap/rust_probe.py",
                "ports/gcc/inputs.json", "ports/gcc/fetch.py", "ports/gcc/package.py",
                "xtask/src/m18_build.rs", "xtask/src/rust.rs", "xtask/src/foundation_journal.rs",
                "ports/bootstrap/m18_gcc.py", "ports/bootstrap/m18_gcc_source.py",
                "ports/bootstrap/gcc_probe.py", "ports/bootstrap/m18_gcc_driver.c",
                "user/linux/rust.c", "user/linux/m18_guard.c", "xtask/src/m18_artifacts.rs",
                "xtask/src/main.rs", "kernel/src/task/linux.rs", "kernel/src/task/loader.rs",
                "crates/storage/src/ext4.rs", "crates/storage/src/ext4/audit.rs",
                "crates/storage/src/ext4/write.rs", "crates/elf/src/stack.rs",
                "crates/abi/src/linux/strings.rs", "crates/vfs/src/archive.rs",
                "crates/vfs/src/lib.rs", "kernel/src/mm/mod.rs", "kernel/src/task/linux/memory.rs",
                "kernel/Cargo.toml", "xtask/src/m18_gcc.rs", "xtask/src/toolchain.rs",
                "xtask/src/disk.rs", "xtask/src/linux.rs", "xtask/src/bootstrap.rs",
                "user/linux/busybox-bootstrap.config", "user/linux/busybox.config",
                "tests/guest/m18/stage1.c", "tests/guest/m18/stage1.cpp",
                "tests/guest/m18/cargo_subset.rs", "xtask/src/bootstrap_kernel.rs",
                "xtask/src/foundation_capacity.rs", "crates/vfs/Cargo.toml",
                "crates/elf/Cargo.toml", "crates/storage/Cargo.toml",
                "ports/bootstrap/m18_gcc.sh", "ports/bootstrap/m18_recover.sh",
                "ports/bootstrap/m18_backend.sh", "ports/bootstrap/m18_compiler.sh",
                "ports/bootstrap/m18_cargo.sh",
            )
        }
        meta["initial_inodes"] = disk_tree(disk, int(inode_limit))
        meta["files_sha256"] = inventory(tree)
        (tree / "INPUTS.json").write_text(json.dumps(meta, indent=2, sort_keys=True) + "\n")
        tree.rename(parent / run / "inputs")


if __name__ == "__main__":
    prepare(*sys.argv[1:])
