// SPDX-License-Identifier: Apache-2.0
//! Exercise Rust's prescribed stage0 on two fresh disks and inspect the guest-built lexer.
//! Only the lexer, its three library dependencies and the fixtures are built in AnovaOS.
use super::*;
use anova_storage::{ext4::Ext4, filesystem::Filesystem};
use anova_vfs::archive::{FILE, LINUX_EXECUTABLE};
use bootstrap::{checked, hash, hashes};
use serde_json::{Value, json};
use std::collections::BTreeMap;

type Files = BTreeMap<String, Vec<u8>>;
const TIMEOUT: u64 = 900;
const UART_MS: u128 = 5_000;
const LIMITS: [(&str, u64); 5] = [
    ("heap_peak_bytes", 16 * 1024 * 1024),
    ("peak_frame_delta", 524_288),
    ("vfs_node_slots_peak", 2_048),
    ("occupied_slots_peak", 32),
    ("fd_per_process_peak", 32),
];
const LEXER: &str = "target/debug/check-lexer";
const LEXED: &str = "[M18:LEXER] unicode raw-ident emoji raw-string nested unterminated";
const FIXTURES: [&str; 8] = [
    "tests/guest/m18/stage0.sh",
    "tests/guest/m18/lexer/Cargo.toml",
    "tests/guest/m18/lexer/Cargo.lock",
    "tests/guest/m18/lexer/src/main.rs",
    "ports/bootstrap/rust-probe/seed.rs",
    "ports/bootstrap/rust-probe/bad.rs",
    "ports/bootstrap/rust-probe/cargo-dependency/Cargo.toml",
    "ports/bootstrap/rust-probe/cargo-dependency/src/main.rs",
];

fn inputs(root: &Path, work: &Path, archive: &mut Vec<u8>) -> Result<Value> {
    let tree = work.join("inputs");
    let manifest: Value = serde_json::from_slice(&fs::read(tree.join("INPUTS.json"))?)?;
    rust::append_sysroot(root, archive, &tree, work, false)?;
    let mut files = Files::new();
    bootstrap_kernel::collect(&tree.join("source"), "/m18-stage0/", &mut files)?;
    let mut inventory = BTreeMap::new();
    let mut parsed = anova_vfs::archive::Archive::new(archive)
        .map_err(|e| format!("Invalid stage0 image: {e}"))?;
    while let Some(entry) = parsed.entry().map_err(|e| format!("Stage0 entry: {e}"))? {
        if entry.path.starts_with("/rs/") && matches!(entry.kind, FILE | LINUX_EXECUTABLE) {
            inventory.insert(entry.path[1..].to_owned(), hash(entry.data));
        }
    }
    for (path, data) in &files {
        inventory.insert(
            format!("source/{}", &path["/m18-stage0/".len()..]),
            hash(data),
        );
    }
    if json!(inventory) != manifest["files_sha256"] {
        return Err("Packed stage0 files differ from the authenticated inventory".into());
    }
    let mut fixtures = Files::new();
    for path in FIXTURES {
        let guest = path
            .strip_prefix("tests/guest/m18/")
            .or_else(|| path.strip_prefix("ports/bootstrap/rust-probe/"))
            .ok_or("Unexpected stage0 fixture path")?;
        fixtures.insert(format!("/m18-stage0/{guest}"), fs::read(root.join(path))?);
    }
    let fixture_hashes = hashes(&fixtures);
    for (name, data) in fixtures {
        if files.insert(name, data).is_some() {
            return Err("Fixture would replace upstream Rust source".into());
        }
    }
    bootstrap_kernel::append_inputs(archive, &files)?;
    Ok(
        json!({"authenticated": manifest, "fixtures_sha256": fixture_hashes,
        "launcher_sha256": hash(&fs::read(work.join("launcher.elf"))?)}),
    )
}

fn session(root: &Path, iso: &Path, disk_path: &Path, name: &str, build: bool) -> Result<Value> {
    let action = if build { "build" } else { "recover" };
    let mut steps = Vec::new();
    checked(
        &mut steps,
        &format!("/bootstrap/sh /m18-stage0/stage0.sh {action}"),
        0,
    );
    if build {
        steps.insert(1, ("[M18:STAGE0:ACTIVE] rustc".into(), b"ping\n".to_vec()));
        steps.insert(
            2,
            ("[M18:STAGE0:PONG] compiler-live=true".into(), Vec::new()),
        );
    }
    steps.push(("anova> ".into(), b"shutdown\r".to_vec()));
    let exchanges: Vec<_> = steps
        .iter()
        .map(|(m, b)| (m.as_str(), b.as_slice()))
        .collect();
    let start = Instant::now();
    let times = disk::session_observed(
        root, iso, disk_path, name, false, None, &exchanges, true, TIMEOUT, false,
    )?;
    let wall_ms = start.elapsed().as_millis();
    let response = build.then(|| times[2] - times[1]);
    if response.is_some_and(|ms| ms > UART_MS) {
        return Err("Stage0 compiler UART response exceeded budget".into());
    }
    let mut logs = BTreeMap::new();
    for suffix in ["serial.log", "qemu.log", "result.txt"] {
        let path = format!("build/logs/{name}.{suffix}");
        logs.insert(path.clone(), hash(&fs::read(root.join(path))?));
    }
    let serial = fs::read_to_string(root.join(format!("build/logs/{name}.serial.log")))?;
    let expected = if build {
        "[M18:STAGE0:BUILT] std=ok cargo=ok lexer=ok"
    } else {
        "[M18:STAGE0:RECOVERY] syntax=1 dependency=101 relink=ok"
    };
    for marker in [
        "rustc 1.89.0 (29483883e 2025-08-04)",
        "commit-hash: 29483883eed69d5fb4db01964cdf2af4d86e9cb2",
        "host: x86_64-unknown-linux-musl",
        "cargo 1.89.0 (c24e10642 2025-06-23)",
        "[M15:RUST:SEED] std=ok value=42",
        expected,
    ] {
        if !serial.contains(marker) {
            return Err(format!("Missing stage0 evidence: {marker}").into());
        }
    }
    if serial.matches(LEXED).count() != if build { 1 } else { 2 } {
        return Err("Incomplete guest lexer execution evidence".into());
    }
    let resources = bootstrap::resource_summary(&serial)?;
    for (metric, limit) in LIMITS {
        if resources[metric].parse::<u64>()? > limit {
            return Err(format!("Stage0 {metric} exceeded budget").into());
        }
    }
    foundation_journal::check(disk_path)?;
    Ok(
        json!({"logs_sha256": logs, "host_wall_ms_including_boot_and_shutdown": wall_ms,
        "live_compiler_uart_roundtrip_ms": response, "resources": resources,
        "storage": foundation_capacity::storage_summary(disk_path, &serial)?}),
    )
}

fn inspect(path: &Path) -> Result<Files> {
    let mut disk = Ext4::mount(Box::new(disk::Image::open(path)?))
        .map_err(|e| format!("Stage0 disk mount: {e}"))?;
    let mut files = Files::new();
    let mut lookup = |parent, name: &str| -> Result<u32> {
        Ok(disk
            .lookup(parent, name)
            .map_err(|e| format!("Stage0 lookup: {e}"))?
            .ok_or_else(|| format!("Missing stage0 file: {name}"))?
            .inode)
    };
    let base = lookup(2, "stage0")?;
    let target = lookup(base, "target")?;
    let debug = lookup(target, "debug")?;
    let executables = [
        (lookup(base, "seed")?, "seed"),
        (lookup(debug, "check-lexer")?, LEXER),
    ];
    bootstrap_kernel::read_files(&mut disk, base, "", &mut files, 0)?;
    for (inode, name) in executables {
        let bytes = files.get(name).ok_or("Missing guest executable")?;
        anova_elf::parse_linux(bytes).map_err(|e| format!("Stage0 ELF {name}: {e:?}"))?;
        if bytes.get(16..18) != Some(b"\x02\0")
            || anova_elf::interpreter(bytes)
                .map_err(|e| format!("Stage0 interpreter: {e:?}"))?
                .is_some()
            || !disk
                .inode(inode)
                .map_err(|e| format!("Stage0 metadata: {e}"))?
                .executable
        {
            return Err(format!("Expected static executable ET_EXEC: {name}").into());
        }
    }
    disk.shutdown()
        .map_err(|e| format!("Stage0 disk shutdown: {e}"))?;
    if files.get("seed-result.txt").map(Vec::as_slice) != Some(b"seed-rust:42\n") {
        return Err("Missing stage0 std file output".into());
    }
    Ok(files)
}

/// Check the exact paths reported by Cargo for the external path dependency and consumer.
fn check_sources(record: &[u8]) -> Result<()> {
    let paths = std::str::from_utf8(record)?
        .trim()
        .strip_prefix("/persist/stage0/target/debug/check-lexer: ")
        .ok_or("Unexpected lexer dependency record")?;
    let mut inputs: Vec<_> = paths.split_ascii_whitespace().collect();
    inputs.sort_unstable();
    if inputs
        != [
            "/m18-stage0/compiler/rustc_lexer/src/cursor.rs",
            "/m18-stage0/compiler/rustc_lexer/src/lib.rs",
            "/m18-stage0/lexer/src/main.rs",
        ]
    {
        return Err("Unexpected lexer source closure".into());
    }
    Ok(())
}

fn artifacts(files: &Files) -> Result<Files> {
    check_sources(
        files
            .get("target/debug/check-lexer.d")
            .ok_or("Missing lexer dependencies")?,
    )?;
    let mut output = Files::new();
    for name in ["seed", LEXER] {
        output.insert(
            name.into(),
            files.get(name).ok_or("Missing stage0 application")?.clone(),
        );
    }
    for library in ["rustc_lexer", "memchr", "unicode_properties", "unicode_xid"] {
        let prefix = format!("target/debug/deps/lib{library}-");
        let mut matches = files
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix) && k.ends_with(".rlib"));
        let (name, bytes) = matches
            .next()
            .ok_or_else(|| format!("Missing rlib: {library}"))?;
        if matches.next().is_some() || !bytes.starts_with(b"!<arch>\n") {
            return Err(format!("Invalid or ambiguous rlib: {library}").into());
        }
        output.insert(name.clone(), bytes.clone());
    }
    Ok(output)
}

fn recovery(first: &Files, mut after: Files) -> Result<(Files, Vec<u8>)> {
    let mut evidence = Files::new();
    for (name, diagnostic) in [
        ("syntax.log", "expected expression"),
        ("dependency.log", "no matching package named `curl` found"),
    ] {
        let data = after.remove(name).ok_or("Missing stage0 failure log")?;
        let text = std::str::from_utf8(&data)?;
        if !text.contains(diagnostic)
            || (name == "dependency.log" && !text.contains("/m18-stage0/vendor"))
        {
            return Err(format!("Unexpected stage0 diagnostic: {text}").into());
        }
        evidence.insert(name.into(), data);
    }
    let relinked = after
        .remove("relinked")
        .ok_or("Missing relinked lexer fixture")?;
    anova_elf::parse_linux(&relinked).map_err(|e| format!("Relinked ELF: {e:?}"))?;
    if *first != after {
        return Err("Stage0 work files changed across failure and reboot".into());
    }
    Ok((evidence, relinked))
}

fn round(root: &Path, work: &Path, iso: &Path, name: &str) -> Result<(Value, Files)> {
    fs::create_dir(work)?;
    let path = work.join("work.ext4");
    foundation_journal::create(root, &path, true)?;
    let build = session(root, iso, &path, &format!("{name}-build"), true)?;
    let first = inspect(&path)?;
    let mut outputs = artifacts(&first)?;
    let reboot = session(root, iso, &path, &format!("{name}-reboot"), false)?;
    let (diagnostics, relinked) = recovery(&first, inspect(&path)?)?;
    outputs.insert("relinked".into(), relinked);
    for (file, bytes) in outputs.iter().chain(&diagnostics) {
        fs::write(
            work.join(Path::new(file).file_name().ok_or("Missing artifact name")?),
            bytes,
        )?;
    }
    let report = json!({
        "build": build,
        "reboot": reboot,
        "disk": path,
        "lexer_dependencies": std::str::from_utf8(&first["target/debug/check-lexer.d"])?,
        "work_files_sha256": hashes(&first),
        "work_bytes": first.values().map(Vec::len).sum::<usize>(),
        "artifacts_sha256": hashes(&outputs),
        "diagnostics_sha256": hashes(&diagnostics),
        "exact_retention": true,
        "e2fsck": "clean after both boots",
    });
    fs::write(
        work.join("result.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    Ok((report, outputs))
}

pub fn verify(root: &Path) -> Result<()> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let run = format!("run-{stamp}");
    let work = directory(root, "m18-stage0")?.join(&run);
    fs::create_dir(&work)?;
    command(
        Command::new("python3")
            .arg(root.join("ports/bootstrap/m18_stage0.py"))
            .arg(&run),
    )?;
    apps::build(root, false)?;
    let mut archive = fs::read(root.join("build/apps/initramfs.anovafs"))?;
    let busybox = linux::append_bootstrap(root, &mut archive)?;
    let manifest = inputs(root, &work, &mut archive)?;
    let initramfs = work.join("initramfs.anovafs");
    fs::write(&initramfs, &archive)?;
    let archive_sha = hash(&archive);
    let entries = u32::from_le_bytes(archive[8..12].try_into()?);
    drop(archive);
    let iso = work.join("anova-m18-stage0.iso");
    fs::copy(
        image_archive(root, Mode::Foundation, Some(&initramfs))?,
        &iso,
    )?;
    let identity: Files = [
        "xtask/src/m18_stage0.rs",
        "xtask/src/main.rs",
        "xtask/src/rust.rs",
        "xtask/src/disk.rs",
        "xtask/src/linux.rs",
        "ports/bootstrap/m18_stage0.py",
        "ports/bootstrap/rust_probe.py",
        "ports/bootstrap/rust-inputs.json",
        "ports/gcc/fetch.py",
        "ports/gcc/inputs.json",
        "user/linux/rust.c",
        "user/linux/busybox-bootstrap.config",
    ]
    .into_iter()
    .map(|name| Ok((name.into(), fs::read(root.join(name))?)))
    .collect::<Result<_>>()?;
    let prepared = json!({
        "profile":"Rust 1.89.0 musl stage0 and Rust 1.90.0 rustc_lexer",
        "inputs":manifest, "busybox":busybox, "implementation_sha256":hashes(&identity),
        "commit":version("git",&["rev-parse","HEAD"])?,
        "branch":version("git",&["branch","--show-current"])?,
        "worktree":version("git",&["status","--porcelain"])?,
        "initramfs_sha256":archive_sha, "entries":entries, "iso_sha256":hash(&fs::read(&iso)?),
        "host":"Verify and stage upstream sources and binary seeds, build launcher and ISO, drive QEMU, inspect disks.",
        "budgets":{"disk_bytes":67108864, "disk_blocks":16384, "disk_inodes":4096,
            "journal_bytes":8388608,"ram_bytes":3221225472u64,"cpus":1,"jobs":1,"network":false,
            "accelerator":"tcg","session_seconds":TIMEOUT,"uart_response_ms":UART_MS,
            "sampled_limits":BTreeMap::from(LIMITS)}
    });
    fs::write(
        work.join("prepared.json"),
        serde_json::to_vec_pretty(&prepared)?,
    )?;
    let (a, left) = round(
        root,
        &work.join("a"),
        &iso,
        &format!("m18-stage0-{stamp}-a"),
    )?;
    let (b, right) = round(
        root,
        &work.join("b"),
        &iso,
        &format!("m18-stage0-{stamp}-b"),
    )?;
    let exact = left == right;
    let files_a = a["work_files_sha256"]
        .as_object()
        .ok_or("Missing round A inventory")?;
    let files_b = b["work_files_sha256"]
        .as_object()
        .ok_or("Missing round B inventory")?;
    let differences: std::collections::BTreeSet<_> = files_a
        .keys()
        .chain(files_b.keys())
        .filter(|name| files_a.get(*name) != files_b.get(*name))
        .collect();
    let report = json!({
        "prepared": prepared,
        "rounds": [a, b],
        "identical_artifacts": exact,
        "work_file_differences": differences,
        "scope": "Stage0 execution and lexer reconstruction only. Full rustc, Cargo, std and linker builds remain open.",
    });
    fs::write(
        work.join("result.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    if !exact {
        return Err(format!("Stage0 repeat outputs differ: {}", work.display()).into());
    }
    println!(
        "Verified stage0 lexer build, repeat and recovery: {}",
        work.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexer_requires_the_two_upstream_modules_and_consumer() {
        let record = "/persist/stage0/target/debug/check-lexer: /m18-stage0/lexer/src/main.rs \
            /m18-stage0/compiler/rustc_lexer/src/lib.rs /m18-stage0/compiler/rustc_lexer/src/cursor.rs";
        check_sources(record.as_bytes()).unwrap();
        for altered in [
            record.replace("cursor.rs", "lib.rs"),
            record.replace("/m18-stage0/", "/tmp/"),
            format!("{record} /other.rs"),
            record.replace("check-lexer:", "other:"),
        ] {
            assert!(check_sources(altered.as_bytes()).is_err());
        }
    }
}
