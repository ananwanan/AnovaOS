// SPDX-License-Identifier: Apache-2.0
//! Add an opt-in publication interruption between the original M18 component build and reboot.
//! Preserve both stopped disks and inspect the original files, partial copy and final publication.
use super::*;
use anova_storage::{ext4::Ext4, filesystem::Filesystem};
use bootstrap::{checked, hash};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const INTERRUPTED: &str = "[M18:GUARD] publisher=SIGKILL quota=ENOSPC rename=EISDIR";
const PARTIAL: &str = "recovered.next";
const FINAL: &str = "recovered";
const PREFIX: usize = 4096;

pub(super) struct Publication {
    /// Fixed guest path relative to /persist. Never interpolate names from disk into the shell.
    pub artifact: &'static str,
    pub seconds: u64,
    pub limits: &'static [(&'static str, u64)],
    /// Optional failing command and required diagnostic for profiles without a negative gate.
    pub rejection: Option<(&'static str, &'static str)>,
}

impl Publication {
    pub(super) fn prepare(&self, root: &Path, work: &Path, archive: &mut Vec<u8>) -> Result<Value> {
        m18_build::append_guard(root, work, archive)?;
        Ok(json!({
            "artifact": self.artifact, "boots_per_disk": 3,
            "publisher": "/bin/m18-guard", "publisher_sha256": hash(&fs::read(work.join("guard.elf"))?),
            "publisher_source_sha256": hash(&fs::read(root.join("user/linux/m18_guard.c"))?),
            "host_recipe_sha256": hash(&fs::read(root.join("xtask/src/m18_component.rs"))?),
            "publisher_build_sha256": hash(&fs::read(root.join("xtask/src/m18_build.rs"))?),
            "prefix_bytes": PREFIX, "per_file_quota_bytes": anova_storage::ext4::MAX_FILE,
            "failure": INTERRUPTED, "additional_compiler_rejection": self.rejection,
        }))
    }

    fn interrupt(&self, root: &Path, iso: &Path, disk: &Path, name: &str) -> Result<Value> {
        let mut steps = Vec::new();
        checked(&mut steps, "cd /persist", 0);
        if let Some((command, _)) = self.rejection {
            checked(&mut steps, command, 1);
        }
        checked(
            &mut steps,
            &format!("/bin/m18-guard interrupt {}", self.artifact),
            0,
        );
        steps.push(("anova> ".into(), b"shutdown\r".to_vec()));
        let exchanges: Vec<_> = steps
            .iter()
            .map(|(m, b)| (m.as_str(), b.as_slice()))
            .collect();
        let start = Instant::now();
        disk::session_observed(
            root,
            iso,
            disk,
            name,
            false,
            None,
            &exchanges,
            true,
            self.seconds,
            false,
        )?;
        let wall_ms = start.elapsed().as_millis();
        let serial = fs::read_to_string(root.join(format!("build/logs/{name}.serial.log")))?;
        if serial.matches(INTERRUPTED).count() != 1
            || self
                .rejection
                .is_some_and(|(_, diagnostic)| !serial.contains(diagnostic))
        {
            return Err(format!("Missing component failure evidence in {name}").into());
        }
        let mut logs = BTreeMap::new();
        for suffix in ["serial.log", "qemu.log", "result.txt"] {
            let path = format!("build/logs/{name}.{suffix}");
            logs.insert(path.clone(), hash(&fs::read(root.join(path))?));
        }
        let resources = bootstrap::resource_summary(&serial)?;
        for &(metric, limit) in self.limits {
            if resources[metric].parse::<u64>()? > limit {
                return Err(format!("Component interruption exceeded {metric} budget").into());
            }
        }
        foundation_journal::check(disk)?;
        Ok(json!({
            "logs_sha256": logs, "host_wall_ms_including_boot_and_shutdown": wall_ms,
            "resources": resources, "storage": foundation_capacity::storage_summary(disk, &serial)?,
            "guest_evidence": INTERRUPTED, "additional_compiler_rejection": self.rejection,
        }))
    }
}

pub(super) fn resume(steps: &mut Vec<(String, Vec<u8>)>, source: Option<&str>) {
    if let Some(source) = source {
        checked(steps, "cd /persist", 0);
        checked(steps, &format!("/bin/m18-guard resume {source}"), 0);
        checked(steps, "cd /", 0);
    }
}

fn snapshot(path: &Path, suffix: &str) -> Result<Value> {
    let copy = path.with_extension(suffix);
    std::io::copy(&mut File::open(path)?, &mut File::create_new(&copy)?)?;
    let digest = hash(&fs::read(&copy)?);
    if digest != hash(&fs::read(path)?) {
        return Err("Stopped component disk changed during copy".into());
    }
    Ok(json!({"disk":copy,"sha256":digest}))
}

enum Phase {
    Built,
    Interrupted,
    Resumed,
}

/// In addition to comparing all regular files, reject a directory in place of a missing file.
fn inspect(path: &Path, phase: Phase) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut disk = Ext4::mount(Box::new(disk::Image::open(path)?))
        .map_err(|e| format!("Open component disk: {e}"))?;
    let root = disk.capabilities().root;
    for (name, present) in [
        (PARTIAL, matches!(phase, Phase::Interrupted)),
        (FINAL, matches!(phase, Phase::Resumed)),
        ("denied", !matches!(phase, Phase::Built)),
    ] {
        let entry = disk
            .lookup(root, name)
            .map_err(|e| format!("Lookup {name}: {e}"))?;
        if entry.is_some() != present {
            return Err(format!("Unexpected component publication state for {name}").into());
        }
        if let Some(entry) = entry {
            let info = disk
                .inode(entry.inode)
                .map_err(|e| format!("Stat {name}: {e}"))?;
            if info.directory != (name == "denied") {
                return Err(format!("Unexpected component publication type for {name}").into());
            }
        }
    }
    let mut files = BTreeMap::new();
    bootstrap_kernel::read_files(&mut disk, root, "", &mut files, 0)?;
    disk.shutdown()
        .map_err(|e| format!("Close component disk: {e}"))?;
    Ok(files)
}

/// Keep the original recovery boot and its compilation, rejection and execution checks.
/// The additional boot must leave exactly one new regular file with the expected prefix.
pub(super) fn reboot(
    root: &Path,
    iso: &Path,
    disk: &Path,
    name: &str,
    publication: Option<&Publication>,
    original: impl FnOnce(Option<&str>) -> Result<Value>,
) -> Result<Value> {
    let Some(guard) = publication else {
        return original(None);
    };
    let before = inspect(disk, Phase::Built)?;
    let source = before
        .get(guard.artifact)
        .filter(|data| data.len() > PREFIX)
        .ok_or("Missing or short component publication source")?;
    let built = snapshot(disk, "built.ext4")?;
    let interrupt = guard.interrupt(root, iso, disk, &format!("{name}-interrupt"))?;
    let mut stopped = inspect(disk, Phase::Interrupted)?;
    if stopped.remove(PARTIAL).as_deref() != Some(&source[..PREFIX]) || stopped != before {
        return Err("Component cancellation changed the prefix or retained files".into());
    }
    let evidence = json!({
        "artifact": guard.artifact, "artifact_sha256": hash(source),
        "artifact_bytes": source.len(), "partial_sha256": hash(&source[..PREFIX]),
        "partial_bytes": PREFIX, "previous_files_retained": before.len(),
        "build_checkpoint":built, "interrupt":interrupt,
        "interrupted_checkpoint":snapshot(disk, "interrupted.ext4")?,
    });
    fs::write(
        disk.with_extension("interrupt.json"),
        serde_json::to_vec_pretty(&evidence)?,
    )?;
    let mut report = original(Some(guard.artifact))?;
    let resumed = inspect(disk, Phase::Resumed)?;
    if resumed.get(FINAL) != Some(source)
        || before
            .iter()
            .any(|(name, data)| resumed.get(name) != Some(data))
    {
        return Err("Component resume changed a retained file or published different bytes".into());
    }
    report["publication"] = evidence;
    report["publication"]["verified_published_sha256"] = json!(hash(&resumed[FINAL]));
    Ok(report)
}

/// Include paths only present in one round, independently of insertion order.
pub(super) fn differences(left: &Value, right: &Value, key: &str) -> Result<BTreeSet<String>> {
    let a = left[key]
        .as_object()
        .ok_or("Missing first component inventory")?;
    let b = right[key]
        .as_object()
        .ok_or("Missing second component inventory")?;
    Ok(a.keys()
        .chain(b.keys())
        .filter(|name| a.get(*name) != b.get(*name))
        .cloned()
        .collect())
}
