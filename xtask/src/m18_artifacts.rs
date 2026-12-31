// SPDX-License-Identifier: Apache-2.0
//! Stream published tools from stopped M18 disks and compare path, modes, sizes and SHA-256.
//! Host inspection never executes artifacts or trusts a guest-supplied output path.
use super::*;
pub(super) type Files = BTreeMap<String, Value>;

/// Export only published tools and libraries. Intermediate objects stay on the work disk.
/// Treat on-disk names as untrusted and never give an exported guest ELF host execute bits.
pub(super) fn export(attempt: &Path, profile: &str, copy: bool) -> Result<Files> {
    let mut disk = Ext4::inspect_compiler_disk(Box::new(disk::Image::open(&attempt.join(DISK))?))
        .map_err(|e| format!("Open stopped compiler disk: {e}"))?;
    let roots: &[&str] = match profile {
        "gcc" => &["gcc-out"],
        "bootstrap" => &["bin"],
        "cargo" => &["bin", "openssl/lib", "native/lib"],
        "std" => &["stage0"],
        "backend" => &["llvm-out/bin", "llvm-out/lib"],
        "rustc" => &[
            "bin",
            "stage0",
            "stage1",
            "stage2",
            "llvm-out/bin",
            "llvm-out/lib",
        ],
        "toolchain" => &[
            "bin",
            "openssl/lib",
            "native/lib",
            "stage0",
            "stage1",
            "stage2",
            "llvm-out/bin",
            "llvm-out/lib",
        ],
        _ => return Err("Unknown compiler output profile".into()),
    };
    let mut pending = Vec::new();
    for root in roots {
        let base = disk.capabilities().root;
        let parent = resolve(&mut disk, base, &format!("m18/{root}"))?;
        pending.push((parent, root.to_string()));
    }
    let staging = attempt.join("outputs.partial");
    if copy {
        fs::create_dir(&staging)?;
    }
    let mut files = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut buffer = [0; 64 * 1024];
    while let Some((parent, prefix)) = pending.pop() {
        if !seen.insert(parent) || seen.len() > 64 || prefix.len() > 512 {
            return Err("Invalid compiler output directory tree".into());
        }
        if copy {
            fs::create_dir_all(staging.join(&prefix))?;
        }
        let mut cursor = 0;
        while let Some((entry, next)) = disk
            .next_entry(parent, cursor)
            .map_err(|e| format!("Read {prefix}: {e}"))?
        {
            let name = std::str::from_utf8(&entry.name[..entry.length])?;
            if next <= cursor
                || matches!(name, "" | "." | "..")
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
            {
                return Err("Invalid guest output path".into());
            }
            cursor = next;
            if name.ends_with(".next") || name.ends_with("-next") {
                return Err(format!("Unpublished candidate in {prefix}: {name}").into());
            }
            if matches!(prefix.as_str(), "llvm-out/lib" | "openssl/lib") && !name.ends_with(".a") {
                continue;
            }
            let path = format!("{prefix}/{name}");
            let info = disk
                .inode(entry.inode)
                .map_err(|e| format!("Read {path}: {e}"))?;
            if info.directory {
                pending.push((entry.inode, path));
                continue;
            }
            let mut file = if copy {
                Some(File::create_new(staging.join(&path))?)
            } else {
                None
            };
            let mut signature = [0; 8];
            let mut sha = Sha256::new();
            for offset in (0..info.size).step_by(buffer.len()) {
                let count = (info.size - offset).min(buffer.len());
                let bytes = &mut buffer[..count];
                if disk
                    .read(entry.inode, offset, bytes)
                    .map_err(|e| format!("Export {path}: {e}"))?
                    != count
                {
                    return Err(format!("Short read of {path}").into());
                }
                sha.update(&*bytes);
                if offset == 0 && count >= 8 {
                    signature.copy_from_slice(&bytes[..8]);
                }
                if let Some(file) = &mut file {
                    file.write_all(bytes)?;
                }
            }
            if files.len() >= 4096 || files.contains_key(&path) {
                return Err(format!("Duplicate or excessive compiler output: {path}").into());
            }
            if (path.ends_with(".a") || path.ends_with(".rlib")) && &signature != b"!<arch>\n" {
                return Err(format!("Invalid archive: {path}").into());
            }
            if info.executable && !path.ends_with(".so") {
                let mut interp = [0; anova_elf::INTERPRETER_BYTES];
                anova_elf::read_linux(
                    info.size,
                    |offset, bytes| {
                        if disk.read(entry.inode, offset, bytes)? != bytes.len() {
                            return Err(anova_abi::IO_ERROR);
                        }
                        Ok(())
                    },
                    &mut interp,
                )
                .map_err(|e| format!("Invalid guest ELF {path}: {e:?}"))?;
            }
            files.insert(
                path,
                json!({"bytes":info.size,"guest_executable":info.executable,
                                      "sha256":format!("{:x}",sha.finalize())}),
            );
        }
    }
    disk.shutdown()
        .map_err(|e| format!("Close compiler disk: {e}"))?;
    validate(profile, &files)?;
    if copy {
        fs::write(
            staging.join("artifacts.json"),
            serde_json::to_vec_pretty(&files)?,
        )?;
        fs::rename(staging, attempt.join("outputs"))?;
    }
    Ok(files)
}

/// A successful shell status is insufficient if the graph left only partial products.
fn validate(profile: &str, files: &Files) -> Result<()> {
    let require = |path: &str, executable: bool| -> Result<()> {
        let file = files
            .get(path)
            .ok_or_else(|| format!("Missing output: {path}"))?;
        if file["bytes"].as_u64().unwrap_or(0) == 0
            || (executable && file["guest_executable"] != true)
        {
            return Err(format!("Incomplete guest output: {path}").into());
        }
        Ok(())
    };
    if profile == "gcc" {
        for driver in ["gcc", "cc", "g++"] {
            require(&format!("gcc-out/bin/{driver}"), true)?;
        }
        require("gcc-out/comparison.txt", false)?;
        for stage in 1..=3 {
            for name in ["SHA256SUMS", "inputs.txt"] {
                require(&format!("gcc-out/stage{stage}/{name}"), false)?;
            }
        }
        for name in [
            "xgcc", "xg++", "cc1", "cc1plus", "collect2", "specs", "c.elf", "cpp.elf",
        ] {
            for stage in 1..=3 {
                require(&format!("gcc-out/stage{stage}/{name}"), name != "specs")?;
            }
            if files[&format!("gcc-out/stage2/{name}")] != files[&format!("gcc-out/stage3/{name}")]
            {
                return Err(format!("GCC stage2/stage3 mismatch: {name}").into());
            }
        }
    }
    if matches!(profile, "bootstrap" | "rustc" | "toolchain") {
        require("bin/bootstrap", true)?;
    }
    if matches!(profile, "cargo" | "toolchain") {
        require("bin/cargo", true)?;
        require("bin/cargo-consumer", true)?;
        require("openssl/lib/libssl.a", false)?;
        require("openssl/lib/libcrypto.a", false)?;
        for name in ["curl", "git2", "nghttp2", "ssh2", "sqlite3", "z"] {
            require(&format!("native/lib/lib{name}.a"), false)?;
        }
    }
    if matches!(profile, "backend" | "rustc" | "toolchain") {
        for tool in [
            "llvm-min-tblgen",
            "llvm-tblgen",
            "llvm-config",
            "llc",
            "lld",
            "ld.lld",
        ] {
            require(&format!("llvm-out/bin/{tool}"), true)?;
        }
        for lib in ["LLVMX86CodeGen", "LLVMSupport", "lldELF"] {
            require(&format!("llvm-out/lib/lib{lib}.a"), false)?;
        }
        if files["llvm-out/bin/lld"] != files["llvm-out/bin/ld.lld"] {
            return Err("LLD alias does not match the guest linker".into());
        }
    }
    if matches!(profile, "std" | "rustc" | "toolchain") {
        let last = if profile == "std" { 0 } else { 2 };
        for stage in 0..=last {
            require(&format!("stage{stage}/consumer"), true)?;
            if stage != 0 {
                require(&format!("stage{stage}/bin/rustc"), true)?;
                let linker = format!("stage{stage}/bin/rust-lld");
                require(&linker, true)?;
                if files[&linker] != files["llvm-out/bin/lld"] {
                    return Err(format!("Unrecognized stage{stage} linker").into());
                }
            }
            let base = format!("stage{stage}/lib/rustlib/x86_64-unknown-linux-musl/lib");
            require(&format!("{base}/self-contained/libc.a"), false)?;
            for lib in [
                "std",
                "core",
                "alloc",
                "compiler_builtins",
                "proc_macro",
                "panic_abort",
                "panic_unwind",
                "test",
            ] {
                let prefix = format!("{base}/lib{lib}-");
                let count = files
                    .keys()
                    .filter(|p| p.starts_with(&prefix) && p.ends_with(".rlib"))
                    .count();
                if count != 1 {
                    return Err(format!(
                        "Expected one {lib} archive for stage{stage}, found {count}"
                    )
                    .into());
                }
            }
        }
    }
    Ok(())
}

/// Include names found on only one side. Ordering is independent of inode allocation.
pub(super) fn difference(before: &Files, after: &Files) -> BTreeMap<String, Value> {
    before
        .keys()
        .chain(after.keys())
        .filter_map(|path| {
            let (a, b) = (before.get(path), after.get(path));
            (a != b).then(|| (path.clone(), json!({"before":a, "after":b})))
        })
        .collect()
}

fn lookup(disk: &mut Ext4, parent: u32, name: &str) -> Result<Option<u32>> {
    Ok(disk
        .lookup(parent, name)
        .map_err(|e| format!("Lookup {name}: {e}"))?
        .map(|e| e.inode))
}

fn resolve(disk: &mut Ext4, mut parent: u32, path: &str) -> Result<u32> {
    for component in path.split('/') {
        parent = lookup(disk, parent, component)?
            .ok_or_else(|| format!("Missing compiler file: {path}"))?;
    }
    Ok(parent)
}

/// Check visibility and bytes independently of the guest's publication messages.
/// The interrupted prefix must belong to this profile's exact retained product.
pub(super) fn recovery(
    attempt: &Path,
    profile: &str,
    baseline: &Files,
    resumed: bool,
) -> Result<Value> {
    let source: &str = match profile {
        "gcc" => "gcc-out/stage3/cc1plus",
        "backend" => "llvm-out/bin/llc",
        "bootstrap" => "bin/bootstrap",
        "cargo" | "toolchain" => "bin/cargo",
        "rustc" => "stage2/bin/rustc",
        "std" => baseline
            .keys()
            .find(|path| {
                path.starts_with("stage0/") && path.contains("/libstd-") && path.ends_with(".rlib")
            })
            .ok_or("Missing stage0 std archive")?,
        _ => return Err("Unexpected recovery profile".into()),
    };
    let mut disk = Ext4::inspect_compiler_disk(Box::new(disk::Image::open(&attempt.join(DISK))?))
        .map_err(|e| format!("Open recovery disk: {e}"))?;
    let root = disk.capabilities().root;
    let work = resolve(&mut disk, root, "m18")?;
    let product = resolve(&mut disk, work, source)?;
    let directory = resolve(&mut disk, work, "recovery")?;
    let denied = resolve(&mut disk, directory, "denied")?;
    let conflict = disk
        .inode(denied)
        .map_err(|e| format!("Read publication conflict: {e}"))?;
    if !conflict.directory {
        return Err("Publication replaced the conflicting directory".into());
    }
    let (present, absent) = if resumed {
        ("recovered", "recovered.next")
    } else {
        ("recovered.next", "recovered")
    };
    let copy = resolve(&mut disk, directory, present)?;
    if lookup(&mut disk, directory, absent)?.is_some() || copy == product {
        return Err("Invalid publication state on stopped recovery disk".into());
    }
    let info = disk
        .inode(copy)
        .map_err(|e| format!("Read recovery metadata: {e}"))?;
    let full = baseline[source]["bytes"]
        .as_u64()
        .ok_or("Missing recovery input length")?;
    if info.directory || full <= 4096 || info.size as u64 != if resumed { full } else { 4096 } {
        return Err("Unexpected recovered file length".into());
    }
    let mut buffer = [0; 64 * 1024];
    let mut sha = Sha256::new();
    for at in (0..info.size).step_by(buffer.len()) {
        let count = buffer.len().min(info.size - at);
        let bytes = &mut buffer[..count];
        if disk
            .read(copy, at, bytes)
            .map_err(|e| format!("Read {present}: {e}"))?
            != count
        {
            return Err("Short read during publication recovery".into());
        }
        if !resumed {
            let mut prefix = [0; 4096];
            if disk
                .read(product, 0, &mut prefix)
                .map_err(|e| format!("Read {source}: {e}"))?
                != prefix.len()
                || prefix.as_slice() != &*bytes
            {
                return Err("Interrupted file differs from retained input".into());
            }
        }
        sha.update(bytes);
    }
    disk.shutdown()
        .map_err(|e| format!("Close recovery disk: {e}"))?;
    let hash = format!("{:x}", sha.finalize());
    if resumed && baseline[source]["sha256"] != hash {
        return Err("Resumed copy differs from the original published file".into());
    }
    Ok(json!({"source":source, "visible":present, "bytes":info.size, "sha256":hash}))
}
