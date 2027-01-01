// SPDX-License-Identifier: Apache-2.0
//! Prepare offline compiler workspaces and run or resume guest builds on private disk copies.
//! Checkpoint interrupted host attempts only after the runner and QEMU release their shared lease.
//! Only the opt-in build kernel admits large inode tables and compiler argument vectors.
use super::*;
use anova_storage::{ext4::Ext4, filesystem::Filesystem};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufWriter, Write};

#[path = "m18_artifacts.rs"]
mod artifacts;
const NODE_LIMIT: u64 = 32_768;
const HEAP: u64 = 64 * 1024 * 1024;
const RECOVERY_SECONDS: u64 = 3600;

const ISO: &str = "anova-m18-build.iso";
const DISK: &str = "work.ext4";

struct Profile {
    gib: u64,
    inodes: u64,
    hours: u64,
}

impl Profile {
    fn budget(&self) -> Value {
        json!({
            "disk_blocks": self.gib * 262_144, "block_bytes": 4096, "inodes": self.inodes,
            "ram_bytes": 3_221_225_472u64, "jobs": 1, "cpus": 1, "accelerator": "tcg",
            "network": false, "session_seconds": self.hours * 3600,
            "recovery_session_seconds": RECOVERY_SECONDS, "vfs_nodes": NODE_LIMIT,
            "heap_bytes": HEAP, "max_tasks": 32, "fds_per_process": 32,
            "file_bytes": anova_storage::ext4::MAX_FILE,
        })
    }
}

fn profile(name: &str) -> Result<Profile> {
    let (gib, inodes, hours) = match name {
        "bootstrap" | "std" => (2, 32_768, 24),
        "gcc" => (4, 65_536, 168),
        "cargo" => (8, 131_072, 72),
        "backend" => (8, 131_072, 168),
        "rustc" => (32, 262_144, 480),
        "toolchain" => (32, 262_144, 552),
        _ => return Err("Expected gcc, bootstrap, std, cargo, backend, rustc or toolchain".into()),
    };
    Ok(Profile { gib, inodes, hours })
}

fn digest(path: &Path) -> Result<String> {
    checked_file(path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut File::open(path)?, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// mke2fs copies host ownership. Numeric inode selectors keep arbitrary UTF-8 vendor
/// filenames (including whitespace and quotes) out of the debugfs command language.
fn normalize_owners(
    path: &Path,
    limit: u64,
    inventory: &mut BTreeMap<String, String>,
) -> Result<()> {
    let commands = path.with_extension("owners");
    let mut script = BufWriter::new(File::create_new(&commands)?);
    let mut disk = Ext4::inspect_compiler_disk(Box::new(disk::Image::open(path)?))
        .map_err(|e| format!("Cannot enumerate seeded workspace: {e}"))?;
    let root = disk.capabilities().root;
    let mut pending = vec![(root, String::from("disk"))];
    let mut buffer = [0; 64 * 1024];
    let mut seen = BTreeSet::from([root]);
    while let Some((parent, prefix)) = pending.pop() {
        let mut cursor = 0;
        while let Some((entry, next)) = disk
            .next_entry(parent, cursor)
            .map_err(|e| format!("Read source directory: {e}"))?
        {
            let inode = entry.inode;
            if next <= cursor || u64::from(inode) > limit || !seen.insert(inode) {
                return Err("Invalid directory or aliased source inode".into());
            }
            cursor = next;
            writeln!(script, "set_inode_field <{inode}> uid 0")?;
            writeln!(script, "set_inode_field <{inode}> gid 0")?;
            let name = std::str::from_utf8(&entry.name[..entry.length])?;
            let key = format!("{prefix}/{name}");
            let info = disk
                .inode(inode)
                .map_err(|e| format!("Seed inode {inode}: {e}"))?;
            if info.directory {
                if key.len() > 512 {
                    return Err("Compiler directory name exceeds the guest path budget".into());
                }
                pending.push((inode, key));
            } else {
                let mut sha = Sha256::new();
                for offset in (0..info.size).step_by(buffer.len()) {
                    let length = buffer.len().min(info.size - offset);
                    let bytes = &mut buffer[..length];
                    if disk
                        .read(inode, offset, bytes)
                        .map_err(|e| format!("Read {key}: {e}"))?
                        != length
                    {
                        return Err(format!("Short read of compiler input: {key}").into());
                    }
                    sha.update(bytes);
                }
                if inventory.remove(&key) != Some(format!("{:x}", sha.finalize())) {
                    return Err(format!("Unexpected or modified disk input: {key}").into());
                }
            }
        }
    }
    if let Some(missing) = inventory.keys().next() {
        return Err(format!("Missing compiler input: {missing}").into());
    }
    disk.shutdown()
        .map_err(|e| format!("Close seed disk: {e}"))?;
    drop(disk);
    script.flush()?;
    drop(script);
    command(
        Command::new("debugfs")
            .arg("-w")
            .arg("-f")
            .arg(commands)
            .arg(path)
            .stdout(File::create_new(path.with_extension("owners.log"))?)
            .stderr(File::create_new(path.with_extension("owners.stderr"))?),
    )?;
    // debugfs may report a command error with a successful process status.
    let stderr = fs::read_to_string(path.with_extension("owners.stderr"))?;
    if stderr
        .lines()
        .any(|line| !line.is_empty() && !line.starts_with("debugfs "))
    {
        return Err(format!("Failed to normalize compiler seed ownership: {stderr}").into());
    }
    foundation_journal::check(path)
}

/// Keep recovery tooling out of the historical component images unless requested.
pub(super) fn append_guard(root: &Path, work: &Path, archive: &mut Vec<u8>) -> Result<()> {
    let guard = work.join("guard.elf");
    command(
        Command::new("musl-gcc")
            .args([
                "-O2",
                "-static",
                "-no-pie",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-fcf-protection=none",
                "-Wl,--build-id=none",
            ])
            .arg(root.join("user/linux/m18_guard.c"))
            .arg("-o")
            .arg(&guard),
    )?;
    let bytes = fs::read(guard)?;
    anova_elf::parse_linux(&bytes).map_err(|e| format!("Compiler publisher: {e:?}"))?;
    toolchain::append(archive, 5, "/bin/m18-guard", &bytes);
    Ok(())
}

fn prepare(root: &Path, name: &str) -> Result<()> {
    let limits = profile(name)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let run = format!("run-{stamp}");
    let work = directory(root, "m18-build")?.join(&run);
    fs::create_dir(&work)?;
    apps::build(root, false)?;
    let mut archive = fs::read(toolchain::pack(root)?)?;
    let busybox = linux::append_bootstrap(root, &mut archive)?;
    toolchain::append(&mut archive, 3, "/bin/sh", b"/bootstrap/sh");
    if name == "gcc" {
        toolchain::append(&mut archive, 2, "/m18-gcc", &[]);
        toolchain::append(&mut archive, 2, "/m18-gcc/tools", &[]);
        for (path, target) in m18_gcc::BINUTILS_ALIASES {
            toolchain::append(&mut archive, 3, path, target.as_bytes());
        }
    }
    command(
        Command::new("python3")
            .arg(root.join("ports/bootstrap/m18_build.py"))
            .arg(name)
            .arg(&run)
            .arg(limits.inodes.to_string()),
    )?;
    let inputs = work.join("inputs");
    let mut extras = BTreeMap::new();
    bootstrap_kernel::collect(&inputs.join("extra"), "/", &mut extras)?;
    bootstrap_kernel::append_compiler_inputs(&mut archive, &extras)?;
    append_guard(root, &work, &mut archive)?;
    if !matches!(name, "backend" | "gcc") {
        rust::append_compiler_tools(root, &mut archive, &inputs, &work)?;
    }
    let mut archive_reader = anova_vfs::archive::Archive::new_compiler(&archive)
        .map_err(|e| format!("M18 compiler archive: {e}"))?;
    let mut inventory: BTreeMap<String, String> =
        serde_json::from_value(record(&inputs.join("INPUTS.json"))?["files_sha256"].take())?;
    let package = inputs.join("toolchain.sha256");
    if inventory.remove("toolchain.sha256") != Some(digest(&package)?) {
        return Err("The toolchain package changed during preparation".into());
    }
    let mut tools = BTreeMap::new();
    for line in fs::read_to_string(package)?.lines() {
        let (hash, path) = line.split_once("  ").ok_or("Malformed M11 file record")?;
        if tools.insert(path.to_owned(), hash.to_owned()).is_some() {
            return Err(format!("Duplicate M11 input: {path}").into());
        }
    }
    let mut paths = BTreeSet::new();
    while let Some(entry) = archive_reader
        .entry()
        .map_err(|e| format!("Compiler input: {e}"))?
    {
        if matches!(
            entry.kind,
            anova_vfs::archive::FILE | anova_vfs::archive::LINUX_EXECUTABLE
        ) && (entry.path.starts_with("/rs/") || entry.path.starts_with("/tc/"))
        {
            let expected = if entry.path.starts_with("/rs/") {
                inventory.remove(&entry.path[1..])
            } else {
                tools
                    .remove(entry.path)
                    .or_else(|| inventory.remove(&format!("extra{}", entry.path)))
            };
            if expected != Some(bootstrap::hash(entry.data)) {
                return Err(
                    format!("Seed archive differs from the inventory: {}", entry.path).into(),
                );
            }
        }
        if !paths.insert(entry.path) {
            return Err(format!("Duplicate compiler image path: {}", entry.path).into());
        }
    }
    if !tools.is_empty() {
        return Err("Missing M11 seed archive entries".into());
    }
    drop(paths);
    let initramfs = work.join("initramfs.anovafs");
    fs::write(&initramfs, &archive)?;
    let entries = u32::from_le_bytes(archive[8..12].try_into()?);
    let initramfs_sha256 = bootstrap::hash(&archive);
    drop(archive);
    let iso = work.join(ISO);
    fs::copy(
        image_archive(root, Mode::CompilerWorkspace, Some(&initramfs))?,
        &iso,
    )?;
    let path = work.join(DISK);
    let blocks = limits.gib * 262_144;
    foundation_journal::format_image(&path, &inputs.join("disk"), blocks, limits.inodes)?;
    normalize_owners(&path, limits.inodes, &mut inventory)?;
    let manifest = json!({
        "profile":name, "run":run, "commit":version("git",&["rev-parse","HEAD"])?,
        "worktree":version("git",&["status","--porcelain"])?,
        "inputs_sha256":digest(&inputs.join("INPUTS.json"))?,
        "busybox":busybox, "entries":entries, "initramfs_sha256":initramfs_sha256,
        "iso_sha256":digest(&iso)?, "seed_sha256":digest(&path)?,
        "limits": limits.budget(),
    });
    fs::write(
        work.join("prepared.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    println!(
        "Prepared {}. Start with cargo xtask m18-build run {run}",
        work.display()
    );
    Ok(())
}

fn existing(parent: &Path, prefix: &str, name: &str) -> Result<PathBuf> {
    if !name
        .strip_prefix(prefix)
        .is_some_and(|s| !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(format!("Expected {prefix} followed by a timestamp").into());
    }
    let path = parent.join(name);
    if !fs::symlink_metadata(&path)?.is_dir() {
        return Err(format!("Expected a real directory: {}", path.display()).into());
    }
    Ok(path)
}

fn record(path: &Path) -> Result<Value> {
    checked_file(path)?;
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

/// Identify exactly the recipe, runner ISO and seed used for every descendant disk.
struct Workspace {
    path: PathBuf,
    run: String,
    name: String,
    prepared: String,
    seed: String,
    limits: Profile,
}

impl Workspace {
    fn load(root: &Path, run: &str) -> Result<Self> {
        let path = existing(&directory(root, "m18-build")?, "run-", run)?;
        let manifest = record(&path.join("prepared.json"))?;
        let name = manifest["profile"]
            .as_str()
            .ok_or("Missing compiler profile")?;
        let limits = profile(name)?;
        if manifest["run"] != run
            || manifest["iso_sha256"] != digest(&path.join(ISO))?
            || manifest["inputs_sha256"] != digest(&path.join("inputs/INPUTS.json"))?
            || manifest["limits"] != limits.budget()
        {
            return Err("Compiler inputs or budgets do not match the prepared workspace".into());
        }
        Ok(Self {
            prepared: digest(&path.join("prepared.json"))?,
            seed: manifest["seed_sha256"]
                .as_str()
                .ok_or("Missing seed identity")?
                .into(),
            path,
            run: run.into(),
            name: name.into(),
            limits,
        })
    }

    fn identity(&self, receipt: &Value, id: &str) -> Result<()> {
        if receipt["run"] != self.run
            || receipt["attempt"] != id
            || receipt["profile"] != self.name
            || receipt["prepared_sha256"] != self.prepared
            || receipt["phase"] != "build"
        {
            return Err("Checkpoint does not belong to this prepared build".into());
        }
        Ok(())
    }

    fn receipt(&self, id: &str) -> Result<(PathBuf, Value, m18_attempt::Lease)> {
        let attempt = existing(&self.path, "attempt-", id)?;
        let receipt = record(&attempt.join("attempt.json"))?;
        self.identity(&receipt, id)?;
        // Completed receipts predate leases. Admit them through the original identity
        // and disk checks, but never invent a start record for a legacy interrupted run.
        let lock = attempt.join("attempt.lock");
        let lease = if lock.try_exists()? {
            m18_attempt::Lease::acquire(&lock)?
        } else {
            m18_attempt::Lease::create(&lock)?
        };
        if receipt.get("checkpoint").is_some() && receipt["checkpoint"]["ready"] != true {
            return Err("Interrupted checkpoint failed validation and cannot be resumed".into());
        }
        Ok((attempt, receipt, lease))
    }

    /// Use the stopped disk as the authority, even if exported host files were edited.
    fn previous_outputs(&self, id: &str, clean: bool) -> Result<artifacts::Files> {
        let (path, receipt, _lease) = self.receipt(id)?;
        if receipt["exit_code"] != 0
            || !receipt["error"].is_null()
            || (clean
                && (receipt["previous"] != Value::Null || receipt["source_sha256"] != self.seed))
            || receipt["disk_sha256"] != digest(&path.join(DISK))?
        {
            return Err(format!(
                "Attempt {id} is incomplete, modified or unsuitable for comparison"
            )
            .into());
        }
        let files = artifacts::export(&path, &self.name, false)?;
        if receipt["artifacts_sha256"] != inventory_digest(&files)? {
            return Err(format!("Published outputs differ from the receipt for {id}").into());
        }
        Ok(files)
    }

    fn copy_stopped_disk(&self, source: &Path, disk: &Path, expected: &str) -> Result<()> {
        checked_file(source)?;
        command(
            Command::new("cp")
                .args(["--reflink=auto", "--sparse=always", "--"])
                .arg(source)
                .arg(disk),
        )?;
        if fs::metadata(disk)?.len() != self.limits.gib << 30 || expected != digest(disk)? {
            return Err("The private copy differs from its selected checkpoint".into());
        }
        Ok(())
    }

    fn copy_disk(&self, previous: Option<&str>, phase: &str) -> Result<Attempt> {
        if let Some(id) = previous {
            let (prior, receipt, _lease) = self.receipt(id)?;
            self.copy_attempt(
                &prior.join(DISK),
                receipt["disk_sha256"]
                    .as_str()
                    .ok_or("Missing disk digest")?,
                previous,
                phase,
            )
        } else {
            self.copy_attempt(&self.path.join(DISK), &self.seed, None, phase)
        }
    }

    fn copy_attempt(
        &self,
        source: &Path,
        expected: &str,
        previous: Option<&str>,
        phase: &str,
    ) -> Result<Attempt> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let id = format!("attempt-{stamp}");
        let path = self.path.join(&id);
        fs::create_dir(&path)?;
        let lease = m18_attempt::Lease::create(&path.join("attempt.lock"))?;
        self.copy_stopped_disk(source, &path.join(DISK), expected)?;
        File::open(path.join(DISK))?.sync_all()?;
        let receipt = json!({
            "run":self.run, "attempt":id, "profile":self.name, "previous":previous,
            "phase":phase, "source_sha256":expected, "prepared_sha256":self.prepared,
            "sessions":[], "error":null,
        });
        m18_attempt::publish(&path.join("attempt.start.json"), &receipt)?;
        Ok(Attempt {
            path,
            id,
            receipt,
            lease,
        })
    }

    /// Seal a resumable failed checkpoint without modifying or claiming success for the
    /// interrupted source. Its lease is held across hashing, copying and journal checks.
    fn checkpoint(&self, id: &str) -> Result<String> {
        let source = existing(&self.path, "attempt-", id)?;
        let _lease = m18_attempt::Lease::acquire(&source.join("attempt.lock"))?;
        if source.join("attempt.json").try_exists()? {
            return Err(
                "Attempt already has a final receipt; use m18-build run RUN ATTEMPT".into(),
            );
        }
        let start = record(&source.join("attempt.start.json"))?;
        self.identity(&start, id)?;
        if !start["sessions"].as_array().is_some_and(Vec::is_empty)
            || !start["error"].is_null()
            || start["source_sha256"].as_str().is_none()
        {
            return Err("Invalid interrupted-attempt start record".into());
        }
        let original = digest(&source.join(DISK))?;
        let mut attempt =
            self.copy_attempt(&source.join(DISK), &original, Some(id), "checkpointing")?;
        attempt.receipt["checkpoint"] = json!({
            "ready": false, "interrupted_attempt": id,
            "start_sha256": digest(&source.join("attempt.start.json"))?,
            "original_disk_sha256": original,
        });
        let result = (|| -> Result<()> {
            attempt.receipt["checkpoint"]["checks"] = m18_attempt::replay(&attempt.path)?;
            attempt.receipt["checkpoint"]["replayed_disk_sha256"] =
                json!(digest(&attempt.path.join(DISK))?);
            if digest(&source.join(DISK))? != original {
                return Err("Interrupted source changed during checkpoint creation".into());
            }
            attempt.receipt["phase"] = json!("build");
            attempt.receipt["checkpoint"]["ready"] = json!(true);
            attempt.receipt["error"] =
                json!("Host attempt interrupted; guest build has not been validated");
            attempt.receipt["exit_code"] = Value::Null;
            Ok(())
        })();
        attempt.finish(result)?;
        println!(
            "Checkpointed interrupted attempt {id}. Resume with cargo xtask m18-build run {} {}",
            self.run, attempt.id
        );
        Ok(attempt.id)
    }

    fn build(&self, root: &Path, previous: Option<&str>) -> Result<String> {
        let mut attempt = self.copy_disk(previous, "build")?;
        println!("Building {} in {}", self.name, attempt.path.display());
        let result = attempt.session(root, self, "build").and_then(|_| {
            let files = artifacts::export(&attempt.path, &self.name, true)?;
            attempt.receipt["artifacts_sha256"] = json!(inventory_digest(&files)?);
            Ok(())
        });
        attempt.finish(result)?;
        println!(
            "Guest {} outputs: {}",
            self.name,
            attempt.path.join("outputs").display()
        );
        Ok(attempt.id)
    }

    fn compare(&self, first: &str, second: &str) -> Result<()> {
        if first == second {
            return Err("Comparison requires two distinct, clean build attempts".into());
        }
        let a = self.previous_outputs(first, true)?;
        let b = self.previous_outputs(second, true)?;
        let differences = artifacts::difference(&a, &b);
        let report = json!({
            "run":self.run, "profile":self.name, "prepared_sha256":self.prepared,
            "seed_sha256":self.seed, "first":first, "second":second,
            "first_artifacts_sha256":inventory_digest(&a)?, "second_artifacts_sha256":inventory_digest(&b)?,
            "identical":differences.is_empty(), "differences":differences,
        });
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = self.path.join(format!("compare-{stamp}.json"));
        File::create_new(&path)?.write_all(&serde_json::to_vec_pretty(&report)?)?;
        println!("Compared {first} and {second}: {}", path.display());
        if !differences.is_empty() {
            return Err(format!("{} output paths differ", differences.len()).into());
        }
        Ok(())
    }

    fn recover(&self, root: &Path, previous: &str) -> Result<()> {
        let baseline = self.previous_outputs(previous, false)?;
        let mut attempt = self.copy_disk(Some(previous), "recover")?;
        println!("Recovering {} in {}", self.name, attempt.path.display());
        let result = (|| -> Result<()> {
            for action in ["interrupt", "reuse"] {
                attempt.session(root, self, action)?;
                // Preserve the exact stopped state even if validation or the next boot fails.
                if action == "interrupt" {
                    let disk = attempt.path.join(DISK);
                    let hash = digest(&disk)?;
                    self.copy_stopped_disk(
                        &disk,
                        &attempt.path.join("work.interrupted.ext4"),
                        &hash,
                    )?;
                    attempt.receipt["interrupted_disk_sha256"] = json!(hash);
                }
                let retained = artifacts::export(&attempt.path, &self.name, false)?;
                let differences = artifacts::difference(&baseline, &retained);
                attempt.receipt[action] = json!({
                    "artifacts_sha256":inventory_digest(&retained)?,
                    "differences":differences,
                });
                attempt.receipt[action]["publication"] =
                    artifacts::recovery(&attempt.path, &self.name, &baseline, action == "reuse")?;
                if !differences.is_empty() {
                    return Err(format!("Published tools changed after {action}").into());
                }
            }
            Ok(())
        })();
        attempt.finish(result)
    }
}

fn inventory_digest(files: &artifacts::Files) -> Result<String> {
    Ok(bootstrap::hash(&serde_json::to_vec_pretty(files)?))
}

struct Attempt {
    path: PathBuf,
    id: String,
    receipt: Value,
    lease: m18_attempt::Lease,
}

impl Attempt {
    /// Always ask the shell to power off, including when the build command failed.
    /// The status belongs to the guest command, independently of QEMU's exit status.
    fn session(&mut self, root: &Path, workspace: &Workspace, action: &str) -> Result<()> {
        let (script, seconds, completion) = match action {
            "build" => ("build.sh", workspace.limits.hours * 3600, "BUILD:COMPLETE"),
            "interrupt" => ("m18_recover.sh interrupt", RECOVERY_SECONDS, "INTERRUPTED"),
            "reuse" => ("m18_recover.sh reuse", RECOVERY_SECONDS, "REUSED"),
            _ => return Err("Unknown compiler session".into()),
        };
        let name = format!("m18-{}-{}-{action}", workspace.name, self.id);
        let command = format!("/bootstrap/sh /persist/m18/{script}\r");
        let exchanges: &[(&str, &[u8])] = &[
            ("anova> ", command.as_bytes()),
            ("anova> ", b"status\r"),
            ("[SHELL:STATUS] code=", b""),
            ("anova> ", b"shutdown\r"),
        ];
        let disk = self.path.join(DISK);
        self.receipt["active_session"] = json!(action);
        m18_attempt::publish(&self.path.join("attempt.progress.json"), &self.receipt)?;
        let start = Instant::now();
        let result = disk::session_observed_leased(
            root,
            &workspace.path.join(ISO),
            &disk,
            &name,
            false,
            None,
            exchanges,
            true,
            seconds,
            false,
            Some(&self.lease),
        );
        let mut session = json!({
            "action": action, "seconds_limit": seconds,
            "host_wall_ms": start.elapsed().as_millis(),
            "log_prefix": format!("build/logs/{name}"),
            "logs_sha256": {}, "exit_code": null,
        });
        let outcome = (|| -> Result<()> {
            let logs = root.join("build/logs");
            for suffix in ["serial.log", "qemu.log", "result.txt"] {
                let file = logs.join(format!("{name}.{suffix}"));
                if file.try_exists()? {
                    session["logs_sha256"][suffix] = json!(digest(&file)?);
                }
            }
            session["exchange_ms"] = json!(result?);
            let bytes = fs::read(logs.join(format!("{name}.serial.log")))?;
            let serial = String::from_utf8_lossy(&bytes);
            let mut statuses = serial
                .lines()
                .filter_map(|line| line.strip_prefix("[SHELL:STATUS] code="));
            let status = statuses
                .next()
                .ok_or("Missing compiler command status")?
                .parse::<u32>()?;
            if statuses.next().is_some() {
                return Err("Ambiguous compiler command status".into());
            }
            session["exit_code"] = json!(status);
            session["resources"] =
                json!(bootstrap::resource_summary_with_nodes(&serial, NODE_LIMIT)?);
            session["storage"] = foundation_capacity::storage_summary_with_geometry(
                &disk,
                &serial,
                workspace.limits.gib * 262_144,
                workspace.limits.inodes,
            )?;
            foundation_journal::check(&disk)?;
            session["e2fsck"] = json!("clean");
            if status != 0 {
                return Err(format!(
                    "Guest {action} exited {status}. See build/logs/{name}.serial.log"
                )
                .into());
            }
            let marker = format!("[M18:{completion}] {}", workspace.name);
            if serial.lines().filter(|line| *line == marker).count() != 1 {
                return Err(format!("Missing or duplicate completion record: {marker}").into());
            }
            let required = session_markers(action, &workspace.name);
            for marker in &required {
                if !serial.lines().any(|line| line.starts_with(*marker)) {
                    return Err(format!("Missing {action} evidence: {marker}").into());
                }
            }
            session["markers"] = json!(required);
            if session["resources"]["heap_peak_bytes"]
                .as_str()
                .ok_or("Missing heap usage")?
                .parse::<u64>()?
                > HEAP
            {
                return Err("Compiler heap exceeded its declared budget".into());
            }
            Ok(())
        })();
        if let Err(error) = &outcome {
            session["error"] = json!(error.to_string());
        }
        self.receipt["exit_code"] = session["exit_code"].clone();
        self.receipt["sessions"]
            .as_array_mut()
            .ok_or("Invalid session inventory")?
            .push(session);
        self.receipt["active_session"] = Value::Null;
        m18_attempt::publish(&self.path.join("attempt.progress.json"), &self.receipt)?;
        outcome
    }

    /// A stopped failed build can be resumed, but can never be a comparison baseline.
    fn finish(&mut self, result: Result<()>) -> Result<()> {
        if let Err(error) = &result {
            self.receipt["error"] = json!(error.to_string());
        }
        let disk = digest(&self.path.join(DISK));
        match &disk {
            Ok(hash) => self.receipt["disk_sha256"] = json!(hash),
            Err(error) => self.receipt["disk_error"] = json!(error.to_string()),
        }
        m18_attempt::publish(&self.path.join("attempt.json"), &self.receipt)?;
        println!("Stopped compiler attempt: {}", self.path.display());
        result?;
        disk.map(|_| ())
    }
}

fn session_markers(action: &str, profile: &str) -> Vec<&'static str> {
    if action == "reuse" {
        return Vec::new();
    }
    if action == "interrupt" {
        let mut required = vec!["[M18:GUARD] publisher=SIGKILL quota=ENOSPC rename=EISDIR"];
        match profile {
            "gcc" => required.extend(["[M18:REJECT] syntax exit=1", "[M18:REJECT] link exit=1"]),
            "backend" => required.extend(["[M18:REJECT] ir exit=1", "[M18:REJECT] link exit=1"]),
            "bootstrap" => required.push("[M18:REJECT] option exit=2"),
            "std" | "rustc" | "toolchain" => required.push("[M18:REJECT] syntax exit=1"),
            _ => {}
        }
        if matches!(profile, "cargo" | "toolchain") {
            required.push("[M18:REJECT] offline exit=101");
        }
        return required;
    }
    let mut required = Vec::new();
    if profile == "gcc" {
        required.push("[M18:GCC:BUILT] stage1 stage2 stage3");
    }
    if matches!(profile, "backend" | "rustc" | "toolchain") {
        required.push("[M18:BACKEND:BUILT]");
    }
    match profile {
        "bootstrap" => required.push("[M18:RUST:BUILT] bootstrap"),
        "std" => required.push("[M18:RUST:BUILT] std"),
        "rustc" | "toolchain" => required.push("[M18:RUST:BUILT] rustc"),
        _ => {}
    }
    if matches!(profile, "cargo" | "toolchain") {
        required.push("[M18:CARGO:BUILT]");
    }
    required
}

pub(super) fn execute(root: &Path, args: &[String]) -> Result<()> {
    match args {
        [action, name] if action == "prepare" => prepare(root, name),
        [action, run] if action == "run" => Workspace::load(root, run)?.build(root, None).map(drop),
        [action, run, id] if action == "run" => Workspace::load(root, run)?.build(root, Some(id)).map(drop),
        [action, run] if action == "repeat" => {
            let workspace = Workspace::load(root, run)?;
            let first = workspace.build(root, None)?;
            let second = workspace.build(root, None)?;
            workspace.compare(&first, &second)
        }
        [action, run, first, second] if action == "compare" => {
            Workspace::load(root, run)?.compare(first, second)
        }
        [action, run, id] if action == "recover" => {
            Workspace::load(root, run)?.recover(root, id)
        }
        [action, run, id] if action == "checkpoint" => Workspace::load(root, run)?.checkpoint(id).map(drop),
        _ => Err("Expected m18-build prepare PROFILE, run RUN [ATTEMPT], repeat RUN, compare RUN FIRST SECOND, recover RUN ATTEMPT or checkpoint RUN ATTEMPT".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anova_storage::{BlockDevice, SECTOR};
    use std::{cell::Cell, rc::Rc};

    fn fixture() -> (Temporary, Workspace) {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = env::temp_dir().join(format!("anova-checkpoint-{}-{stamp}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let workspace = Workspace {
            path: path.clone(),
            run: "run-1".into(),
            name: "bootstrap".into(),
            prepared: "prepared-identity".into(),
            seed: "seed-identity".into(),
            limits: Profile {
                gib: 1,
                inodes: 4096,
                hours: 1,
            },
        };
        (Temporary(path), workspace)
    }

    fn interrupted(workspace: &Workspace, id: &str) -> (PathBuf, Value) {
        let path = workspace.path.join(id);
        fs::create_dir(&path).unwrap();
        drop(m18_attempt::Lease::create(&path.join("attempt.lock")).unwrap());
        let start = json!({
            "run":workspace.run, "attempt":id, "profile":workspace.name,
            "prepared_sha256":workspace.prepared, "phase":"build", "previous":null,
            "source_sha256":workspace.seed, "sessions":[], "error":null,
        });
        (path, start)
    }

    #[test]
    fn checkpoint_rejects_active_final_legacy_and_wrong_identity() {
        let (_temp, workspace) = fixture();
        let (path, start) = interrupted(&workspace, "attempt-1");
        m18_attempt::publish(&path.join("attempt.start.json"), &start).unwrap();
        let lease = m18_attempt::Lease::acquire(&path.join("attempt.lock")).unwrap();
        assert!(
            workspace
                .checkpoint("attempt-1")
                .unwrap_err()
                .to_string()
                .contains("active")
        );
        drop(lease);
        fs::write(path.join("attempt.json"), b"{}").unwrap();
        assert!(
            workspace
                .checkpoint("attempt-1")
                .unwrap_err()
                .to_string()
                .contains("final receipt")
        );
        fs::remove_file(path.join("attempt.json")).unwrap();
        fs::remove_file(path.join("attempt.start.json")).unwrap();
        assert!(workspace.checkpoint("attempt-1").is_err());
        for field in ["run", "attempt", "profile", "prepared_sha256", "phase"] {
            let mut bad = start.clone();
            bad[field] = json!("unrelated");
            m18_attempt::publish(&path.join("attempt.start.json"), &bad).unwrap();
            assert!(
                workspace
                    .checkpoint("attempt-1")
                    .unwrap_err()
                    .to_string()
                    .contains("does not belong"),
                "{field}"
            );
        }
        let mut copying = start.clone();
        copying["phase"] = json!("checkpointing");
        m18_attempt::publish(&path.join("attempt.start.json"), &copying).unwrap();
        assert!(
            workspace
                .checkpoint("attempt-1")
                .unwrap_err()
                .to_string()
                .contains("does not belong")
        );
        for (field, value) in [
            ("sessions", json!([{}])),
            ("error", json!("failed")),
            ("source_sha256", Value::Null),
        ] {
            let mut bad = start.clone();
            bad[field] = value;
            m18_attempt::publish(&path.join("attempt.start.json"), &bad).unwrap();
            assert!(
                workspace
                    .checkpoint("attempt-1")
                    .unwrap_err()
                    .to_string()
                    .contains("Invalid interrupted")
            );
        }
        assert!(workspace.checkpoint("../attempt-1").is_err());
    }

    #[test]
    fn failed_completed_receipts_remain_resumable_but_not_baselines() {
        let (_temp, workspace) = fixture();
        let (path, mut receipt) = interrupted(&workspace, "attempt-1");
        receipt["error"] = json!("guest build failed");
        receipt["exit_code"] = json!(1);
        m18_attempt::publish(&path.join("attempt.json"), &receipt).unwrap();
        fs::remove_file(path.join("attempt.lock")).unwrap();
        assert!(workspace.receipt("attempt-1").is_ok());
        assert!(path.join("attempt.lock").is_file());
        assert!(workspace.previous_outputs("attempt-1", false).is_err());
        assert!(workspace.previous_outputs("attempt-1", true).is_err());
        receipt["checkpoint"] = json!({"ready":false});
        m18_attempt::publish(&path.join("attempt.json"), &receipt).unwrap();
        assert!(
            workspace
                .receipt("attempt-1")
                .unwrap_err()
                .to_string()
                .contains("failed validation")
        );
    }

    /// Persist the journal commit, then fail before its first home-address write.
    /// The output is a real interrupted JBD2 transaction, not a manually edited marker.
    struct CommitCut {
        image: disk::Image,
        flushes: Rc<Cell<Option<usize>>>,
    }
    impl BlockDevice for CommitCut {
        fn sectors(&self) -> u64 {
            self.image.sectors()
        }
        fn read_sector(
            &mut self,
            sector: u64,
            bytes: &mut [u8; SECTOR],
        ) -> std::result::Result<(), i64> {
            self.image.read_sector(sector, bytes)
        }
        fn write_sector(
            &mut self,
            sector: u64,
            bytes: &[u8; SECTOR],
        ) -> std::result::Result<(), i64> {
            if self.flushes.get().is_some_and(|n| n >= 4) {
                return Err(anova_abi::IO_ERROR);
            }
            self.image.write_sector(sector, bytes)
        }
        fn flush(&mut self) -> std::result::Result<(), i64> {
            self.image.flush()?;
            if let Some(n) = self.flushes.get() {
                self.flushes.set(Some(n + 1));
            }
            Ok(())
        }
    }

    #[test]
    #[ignore = "requires supported e2fsprogs; retains a synthetic interrupted filesystem fixture"]
    fn checkpoint_replays_committed_journal_and_preserves_source() {
        let (_temp, mut workspace) = fixture();
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../build/m18-checkpoint-host");
        fs::create_dir_all(&base).unwrap();
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        workspace.path = base.join(format!("run-{stamp}"));
        fs::create_dir(&workspace.path).unwrap();
        let (source, start) = interrupted(&workspace, "attempt-1");
        let seed = workspace.path.join("seed");
        fs::create_dir(&seed).unwrap();
        fs::write(seed.join("retained"), b"original user bytes\n").unwrap();
        foundation_journal::format_image(&source.join(DISK), &seed, 262_144, 4096).unwrap();
        foundation_write::root_owned_fixture(&source.join(DISK), &["/retained"]).unwrap();
        let flushes = Rc::new(Cell::new(None));
        let mut filesystem = Ext4::mount_writable(Box::new(CommitCut {
            image: disk::Image::open(&source.join(DISK)).unwrap(),
            flushes: flushes.clone(),
        }))
        .unwrap();
        flushes.set(Some(0));
        assert!(filesystem.create(2, "committed", false).is_err());
        assert_eq!(flushes.get(), Some(4));
        drop(filesystem);
        let original = digest(&source.join(DISK)).unwrap();
        fs::write(source.join("serial.log"), b"interrupted host transcript\n").unwrap();
        m18_attempt::publish(&source.join("attempt.start.json"), &start).unwrap();
        assert!(
            Ext4::inspect_compiler_disk(Box::new(disk::Image::open(&source.join(DISK)).unwrap()))
                .is_err()
        );
        let checkpoint = workspace.checkpoint("attempt-1").unwrap();
        assert_eq!(digest(&source.join(DISK)).unwrap(), original);
        assert_eq!(
            fs::read(source.join("serial.log")).unwrap(),
            b"interrupted host transcript\n"
        );
        assert!(!source.join("attempt.json").exists());
        let (path, receipt, lease) = workspace.receipt(&checkpoint).unwrap();
        assert_eq!(receipt["checkpoint"]["ready"], true);
        assert_eq!(receipt["checkpoint"]["original_disk_sha256"], original);
        assert_ne!(receipt["disk_sha256"], original);
        assert!(receipt["exit_code"].is_null());
        assert!(
            receipt["error"]
                .as_str()
                .unwrap()
                .contains("has not been validated")
        );
        let mut disk =
            Ext4::inspect_compiler_disk(Box::new(disk::Image::open(&path.join(DISK)).unwrap()))
                .unwrap();
        assert!(disk.lookup(2, "committed").unwrap().is_some());
        let retained = disk.lookup(2, "retained").unwrap().unwrap();
        let mut bytes = [0; 20];
        let size = disk.read(retained.inode, 0, &mut bytes).unwrap();
        assert_eq!(&bytes[..size], b"original user bytes\n");
        disk.shutdown().unwrap();
        drop(disk);
        drop(lease);
        assert!(workspace.previous_outputs(&checkpoint, false).is_err());
        assert!(workspace.previous_outputs(&checkpoint, true).is_err());
        let next = workspace.copy_disk(Some(&checkpoint), "build").unwrap();
        assert_eq!(next.receipt["source_sha256"], receipt["disk_sha256"]);
        assert_eq!(next.receipt["previous"], checkpoint);
        println!(
            "Retained checkpoint replay fixture: {}",
            workspace.path.display()
        );
    }

    #[test]
    #[ignore = "requires supported e2fsprogs; retains a rejected synthetic disk fixture"]
    fn checkpoint_rejects_corrupt_disk_without_repairing_original() {
        let (_temp, mut workspace) = fixture();
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../build/m18-checkpoint-host");
        fs::create_dir_all(&base).unwrap();
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        workspace.path = base.join(format!("run-{stamp}"));
        fs::create_dir(&workspace.path).unwrap();
        let (source, start) = interrupted(&workspace, "attempt-1");
        File::create_new(source.join(DISK))
            .unwrap()
            .set_len(1 << 30)
            .unwrap();
        m18_attempt::publish(&source.join("attempt.start.json"), &start).unwrap();
        let original = digest(&source.join(DISK)).unwrap();
        assert!(
            workspace
                .checkpoint("attempt-1")
                .unwrap_err()
                .to_string()
                .contains("Private checkpoint journal failed")
        );
        assert_eq!(digest(&source.join(DISK)).unwrap(), original);
        let failed = fs::read_dir(&workspace.path)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.file_name().unwrap() != "attempt-1" && p.join("attempt.json").exists())
            .unwrap();
        let receipt = record(&failed.join("attempt.json")).unwrap();
        assert_eq!(receipt["checkpoint"]["ready"], false);
        assert!(
            receipt["error"]
                .as_str()
                .unwrap()
                .contains("journal failed")
        );
        assert!(
            workspace
                .receipt(failed.file_name().unwrap().to_str().unwrap())
                .is_err()
        );
        assert!(failed.join("checkpoint-journal.stderr.log").exists());
        println!(
            "Retained rejected checkpoint fixture: {}",
            workspace.path.display()
        );
    }
}
