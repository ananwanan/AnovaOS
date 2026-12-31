// SPDX-License-Identifier: Apache-2.0
//! Build independent lexer and Cargo platform components with the prescribed Rust stage0.
//! Keep the original lexer and platform gates independent. Optional recovery interrupts
//! a publication on each of two clean disks before relinking with the retained libraries.
use super::*;
use anova_storage::{ext4::Ext4, filesystem::Filesystem};
use anova_vfs::archive::{FILE, LINUX_EXECUTABLE};
use bootstrap::{checked, hash, hashes};
use serde_json::{Value, json};
use std::collections::BTreeMap;

type Files = BTreeMap<String, Vec<u8>>;
const UART_MS: u128 = 5_000;
const LIMITS: [(&str, u64); 5] = [
    ("heap_peak_bytes", 16 * 1024 * 1024),
    ("peak_frame_delta", 524_288),
    ("vfs_node_slots_peak", 2_048),
    ("occupied_slots_peak", 32),
    ("fd_per_process_peak", 32),
];
const LEXER: &str = "target/debug/check-lexer";
struct Profile {
    component: &'static str,
    description: &'static str,
    script: &'static str,
    fixtures: &'static [&'static str],
    timeout: u64,
    built: &'static str,
    recovered: &'static str,
    consumer: &'static str,
    executables: &'static [&'static str],
    publication: &'static str,
}

impl Profile {
    fn guard(&self) -> m18_component::Publication {
        m18_component::Publication {
            artifact: self.publication,
            seconds: self.timeout,
            limits: &LIMITS,
            // Withhold the required --extern argument while targeting the real prior
            // consumer. Inspect its original bytes before the next boot relinks it.
            rejection: (self.component == "cargo-platform").then_some((
                "/bin/rustc --edition=2024 --color=never /m18-stage0/cargo_subset.rs -o stage0/probe",
                "unresolved import `cargo_platform`",
            )),
        }
    }
}

const LEXER_PROFILE: Profile = Profile {
    component: "lexer",
    description: "Rust 1.89.0 musl stage0 and Rust 1.90.0 rustc_lexer",
    script: "stage0.sh",
    fixtures: &[
        "tests/guest/m18/stage0.sh",
        "tests/guest/m18/lexer/Cargo.toml",
        "tests/guest/m18/lexer/Cargo.lock",
        "tests/guest/m18/lexer/src/main.rs",
        "ports/bootstrap/rust-probe/seed.rs",
        "ports/bootstrap/rust-probe/bad.rs",
        "ports/bootstrap/rust-probe/cargo-dependency/Cargo.toml",
        "ports/bootstrap/rust-probe/cargo-dependency/src/main.rs",
    ],
    timeout: 900,
    built: "[M18:STAGE0:BUILT] std=ok cargo=ok lexer=ok",
    recovered: "[M18:STAGE0:RECOVERY] syntax=1 dependency=101 relink=ok",
    consumer: "[M18:LEXER] unicode raw-ident emoji raw-string nested unterminated",
    executables: &["seed", LEXER],
    publication: "stage0/target/debug/check-lexer",
};

const PLATFORM: Profile = Profile {
    component: "cargo-platform",
    description: "Rust 1.89.0 musl stage0 with cargo-platform 0.3.1 and serde 1.0.219",
    script: "platform.sh",
    fixtures: &[
        "tests/guest/m18/platform.sh",
        "tests/guest/m18/cargo_subset.rs",
    ],
    timeout: 1_800,
    built: "[M18:PLATFORM:BUILT] serde=ok platform=ok",
    recovered: "[M18:PLATFORM:RECOVERY] relink=ok",
    consumer: "cargo subset ok",
    executables: &["probe"],
    publication: "stage0/target/debug/libcargo_platform.rlib",
};

fn inputs(root: &Path, work: &Path, archive: &mut Vec<u8>, profile: &Profile) -> Result<Value> {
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
    for &path in profile.fixtures {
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

fn session(
    root: &Path,
    iso: &Path,
    disk_path: &Path,
    name: &str,
    profile: &Profile,
    build: bool,
    resume: Option<&str>,
) -> Result<Value> {
    let action = if build { "build" } else { "recover" };
    let mut steps = Vec::new();
    m18_component::resume(&mut steps, resume);
    checked(
        &mut steps,
        &format!("/bootstrap/sh /m18-stage0/{} {action}", profile.script),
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
        root,
        iso,
        disk_path,
        name,
        false,
        None,
        &exchanges,
        true,
        profile.timeout,
        false,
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
        profile.built
    } else {
        profile.recovered
    };
    for marker in [
        "rustc 1.89.0 (29483883e 2025-08-04)",
        "commit-hash: 29483883eed69d5fb4db01964cdf2af4d86e9cb2",
        "host: x86_64-unknown-linux-musl",
        "cargo 1.89.0 (c24e10642 2025-06-23)",
        expected,
    ] {
        if !serial.contains(marker) {
            return Err(format!("Missing stage0 evidence: {marker}").into());
        }
    }
    if profile.component == "lexer" && !serial.contains("[M15:RUST:SEED] std=ok value=42") {
        return Err("Missing stage0 std execution evidence".into());
    }
    if serial.matches(profile.consumer).count() != if build { 1 } else { 2 } {
        return Err("Incomplete guest stage0 consumer execution".into());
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

fn inspect(path: &Path, profile: &Profile) -> Result<Files> {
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
    let mut executables = Vec::new();
    for &name in profile.executables {
        let mut inode = base;
        for part in name.split('/') {
            inode = lookup(inode, part)?;
        }
        executables.push((inode, name));
    }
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
    if profile.component == "lexer"
        && files.get("seed-result.txt").map(Vec::as_slice) != Some(b"seed-rust:42\n")
    {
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
    collect_libraries(
        files,
        &mut output,
        &["rustc_lexer", "memchr", "unicode_properties", "unicode_xid"],
    )?;
    Ok(output)
}

fn collect_libraries(files: &Files, output: &mut Files, libraries: &[&str]) -> Result<()> {
    for library in libraries {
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
    Ok(())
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

fn reboot(
    root: &Path,
    iso: &Path,
    path: &Path,
    name: &str,
    profile: &Profile,
    guarded: bool,
) -> Result<Value> {
    let guard = profile.guard();
    m18_component::reboot(root, iso, path, name, guarded.then_some(&guard), |source| {
        session(
            root,
            iso,
            path,
            &format!("{name}-reboot"),
            profile,
            false,
            source,
        )
    })
}

fn lexer_round(
    root: &Path,
    work: &Path,
    iso: &Path,
    name: &str,
    guarded: bool,
) -> Result<(Value, Files)> {
    let path = work.join("work.ext4");
    foundation_journal::create(root, &path, true)?;
    let build = session(
        root,
        iso,
        &path,
        &format!("{name}-build"),
        &LEXER_PROFILE,
        true,
        None,
    )?;
    let first = inspect(&path, &LEXER_PROFILE)?;
    let mut outputs = artifacts(&first)?;
    let reboot = reboot(root, iso, &path, name, &LEXER_PROFILE, guarded)?;
    let (diagnostics, relinked) = recovery(&first, inspect(&path, &LEXER_PROFILE)?)?;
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
        "e2fsck": if guarded { "clean after all three boots" } else { "clean after both boots" },
    });
    Ok((report, outputs))
}

fn prepare(
    root: &Path,
    stamp: u128,
    profile: &Profile,
    guarded: bool,
) -> Result<(PathBuf, PathBuf, Value)> {
    let run = format!("run-{stamp}");
    let work = directory(root, "m18-stage0")?.join(&run);
    fs::create_dir(&work)?;
    command(
        Command::new("python3")
            .arg(root.join("ports/bootstrap/m18_stage0.py"))
            .arg(&run)
            .arg(profile.component),
    )?;
    apps::build(root, false)?;
    let mut archive = fs::read(root.join("build/apps/initramfs.anovafs"))?;
    let busybox = linux::append_bootstrap(root, &mut archive)?;
    let manifest = inputs(root, &work, &mut archive, profile)?;
    let publication = guarded
        .then(|| profile.guard().prepare(root, &work, &mut archive))
        .transpose()?;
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
    let mut prepared = json!({
        "profile":profile.description,
        "inputs":manifest, "busybox":busybox, "implementation_sha256":hashes(&identity),
        "commit":version("git",&["rev-parse","HEAD"])?,
        "branch":version("git",&["branch","--show-current"])?,
        "worktree":version("git",&["status","--porcelain"])?,
        "initramfs_sha256":archive_sha, "entries":entries, "iso_sha256":hash(&fs::read(&iso)?),
        "host":"Verify and stage upstream sources and binary seeds, build launcher and ISO, drive QEMU, inspect disks.",
        "budgets":{"disk_bytes":67108864, "disk_blocks":16384, "disk_inodes":4096,
            "journal_bytes":8388608,"ram_bytes":3221225472u64,"cpus":1,"jobs":1,"network":false,
            "accelerator":"tcg","session_seconds":profile.timeout,"uart_response_ms":UART_MS,
            "sampled_limits":BTreeMap::from(LIMITS)}
    });
    if let Some(publication) = publication {
        prepared["publication_recovery"] = publication;
    }
    fs::write(
        work.join("prepared.json"),
        serde_json::to_vec_pretty(&prepared)?,
    )?;
    Ok((work, iso, prepared))
}

pub fn verify(root: &Path) -> Result<()> {
    repeat(root, &LEXER_PROFILE, false)
}

pub fn recover(root: &Path) -> Result<()> {
    repeat(root, &LEXER_PROFILE, true)
}

pub fn recover_platform(root: &Path) -> Result<()> {
    repeat(root, &PLATFORM, true)
}

fn repeat(root: &Path, profile: &Profile, guarded: bool) -> Result<()> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let (work, iso, prepared) = prepare(root, stamp, profile, guarded)?;
    let run = |label: &str| -> Result<(Value, Files)> {
        let path = work.join(label);
        fs::create_dir(&path)?;
        let name = format!("m18-stage0-{stamp}-{label}");
        let (report, outputs) = if profile.component == "lexer" {
            lexer_round(root, &path, &iso, &name, guarded)?
        } else {
            platform_round(root, &path, &iso, &name, guarded)?
        };
        fs::write(
            path.join("result.json"),
            serde_json::to_vec_pretty(&report)?,
        )?;
        Ok((report, outputs))
    };
    let (a, left) = run("a")?;
    let (b, right) = run("b")?;
    let exact = left == right;
    let differences = m18_component::differences(&a, &b, "work_files_sha256")?;
    let mut report = json!({
        "prepared": prepared,
        "rounds": [a, b],
        "identical_artifacts": exact,
        "work_file_differences": differences,
        "scope": if profile.component == "lexer" {
            "Stage0 execution and lexer reconstruction only. Full rustc, Cargo, std and linker builds remain open."
        } else {
            "Two independent cargo-platform and serde builds with binary stage0 Cargo."
        },
    });
    if guarded {
        report["artifact_differences"] =
            json!(m18_component::differences(&a, &b, "artifacts_sha256")?);
    }
    fs::write(
        work.join("result.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    if !exact {
        return Err(format!("Stage0 repeat outputs differ: {}", work.display()).into());
    }
    println!(
        "Verified stage0 {} build, repeat and recovery: {}",
        profile.component,
        work.display()
    );
    Ok(())
}

/// Construct just Cargo's platform parser and its production dependency. The first
/// boot runs serde's original build script. The next links only the retained libraries.
pub fn platform(root: &Path) -> Result<()> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let (work, iso, prepared) = prepare(root, stamp, &PLATFORM, false)?;
    let name = format!("m18-stage0-{stamp}-platform");
    let (mut report, _) = platform_round(root, &work, &iso, &name, false)?;
    report["prepared"] = prepared;
    fs::write(
        work.join("result.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    println!("Guest Cargo platform artifacts: {}", work.display());
    Ok(())
}

fn platform_round(
    root: &Path,
    work: &Path,
    iso: &Path,
    name: &str,
    guarded: bool,
) -> Result<(Value, Files)> {
    let path = work.join("work.ext4");
    foundation_journal::create(root, &path, true)?;
    let build = session(
        root,
        iso,
        &path,
        &format!("{name}-build"),
        &PLATFORM,
        true,
        None,
    )?;
    let first = inspect(&path, &PLATFORM)?;
    let mut outputs = Files::new();
    collect_libraries(&first, &mut outputs, &["cargo_platform", "serde"])?;
    let archive = first
        .get("target/debug/libcargo_platform.rlib")
        .ok_or("Missing platform library")?;
    if !outputs.iter().any(|(name, data)| {
        name.starts_with("target/debug/deps/libcargo_platform-") && data == archive
    }) {
        return Err("Published Cargo platform library differs from its dependency artifact".into());
    }
    let mut scripts = first.iter().filter(|(key, _)| {
        key.starts_with("target/debug/build/serde-") && key.ends_with("/output")
    });
    let (script_path, script_bytes) = scripts.next().ok_or("Missing serde build script output")?;
    let script = std::str::from_utf8(script_bytes)?;
    if scripts.next().is_some()
        || !script
            .lines()
            .any(|line| line == "cargo:rerun-if-changed=build.rs")
        || !script
            .lines()
            .any(|line| line == "cargo:rustc-check-cfg=cfg(no_core_cstr)")
    {
        return Err("Incomplete serde build script output or rustc version discovery".into());
    }
    outputs.insert("probe".into(), first["probe"].clone());
    let reboot = reboot(root, iso, &path, name, &PLATFORM, guarded)?;
    let mut after = inspect(&path, &PLATFORM)?;
    let relinked = after
        .remove("relinked")
        .ok_or("Missing relinked platform consumer")?;
    anova_elf::parse_linux(&relinked).map_err(|e| format!("Relinked platform ELF: {e:?}"))?;
    if after != first {
        return Err("Retained platform workspace changed while relinking".into());
    }
    outputs.insert("relinked".into(), relinked);
    for (file, bytes) in &outputs {
        fs::write(
            work.join(
                Path::new(file)
                    .file_name()
                    .ok_or("Missing platform artifact name")?,
            ),
            bytes,
        )?;
    }
    let report = json!({
        "build": build,
        "reboot": reboot,
        "disk": path,
        "serde_build_script": {"path": script_path, "output": script},
        "work_files_sha256": hashes(&first),
        "work_bytes": first.values().map(Vec::len).sum::<usize>(),
        "artifacts_sha256": hashes(&outputs),
        "exact_retention": true,
        "scope": "One disk, cargo-platform and serde only. Cargo itself is the binary stage0 seed.",
    });
    Ok((report, outputs))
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
