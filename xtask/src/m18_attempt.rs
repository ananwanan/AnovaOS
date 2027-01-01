// SPDX-License-Identifier: Apache-2.0
//! Persist compiler-attempt identities and hold an exclusive lease through runner and QEMU life.
//! Interrupted disks are inspected only after the shared open-file-description lock is free.
use super::*;
use serde_json::{Value, json};
use std::io::Write;

#[derive(Debug)]
pub(super) struct Lease(File);

impl Lease {
    pub(super) fn create(path: &Path) -> Result<Self> {
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)?;
        file.try_lock()
            .map_err(|e| format!("Cannot lock new compiler attempt: {e}"))?;
        file.sync_all()?;
        Ok(Self(file))
    }

    pub(super) fn acquire(path: &Path) -> Result<Self> {
        checked_file(path)?;
        let file = fs::OpenOptions::new().read(true).write(true).open(path)?;
        file.try_lock()
            .map_err(|e| format!("Compiler attempt is active or unavailable: {e}"))?;
        Ok(Self(file))
    }

    /// The parent must retain this lease until the child has stopped. Dropping the parent
    /// descriptor must not unlock the same open file description retained by a live QEMU.
    #[cfg(target_os = "linux")]
    pub(super) fn inherit(&self, command: &mut Command) -> Result<()> {
        use std::os::{fd::AsRawFd, unix::process::CommandExt};
        let fd = self.0.as_raw_fd();
        command.args([
            "-add-fd",
            &format!("fd={fd},set=73,opaque=anova-attempt-lease"),
        ]);
        unsafe extern "C" {
            fn fcntl(fd: i32, command: i32, ...) -> i32;
        }
        // SAFETY: pre_exec performs only the async-signal-safe fcntl syscall and constructs
        // an OS error on failure. The borrowed lease stays open across spawn; clearing
        // FD_CLOEXEC in the child does not affect the parent's descriptor flags. QEMU owns
        // its inherited descriptor through fdset 73 until its process exits.
        unsafe {
            command.pre_exec(move || {
                if fcntl(fd, 2, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn inherit(&self, _command: &mut Command) -> Result<()> {
        Err("Compiler attempt leases require the supported Linux host tools".into())
    }
}

/// Publish a complete record, including its directory entry, before starting a guest.
/// A crash may leave the exclusive partial file; interrupted attempts are never rewritten.
pub(super) fn publish(path: &Path, value: &Value) -> Result<()> {
    let temporary = path.with_extension("json.partial");
    let mut file = File::create_new(&temporary)?;
    file.write_all(&serde_json::to_vec_pretty(value)?)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)?;
    File::open(path.parent().ok_or("Missing receipt parent")?)?.sync_all()?;
    Ok(())
}

/// Replay only the journal on the private copy; never permit general filesystem repair.
/// A separate read-only full check must pass before the checkpoint can be resumed.
pub(super) fn replay(path: &Path) -> Result<Value> {
    let disk = path.join("work.ext4");
    checked_file(&disk)?;
    let mut evidence = json!({});
    for (phase, args) in [
        ("journal", vec!["-p", "-E", "journal_only"]),
        ("check", vec!["-f", "-n"]),
    ] {
        let output = Command::new("e2fsck").args(args).arg(&disk).output()?;
        for (suffix, bytes) in [("stdout", &output.stdout), ("stderr", &output.stderr)] {
            let name = format!("checkpoint-{phase}.{suffix}.log");
            let mut log = File::create_new(path.join(&name))?;
            log.write_all(bytes)?;
            log.sync_all()?;
            evidence[phase][suffix] = json!({"path":name,"sha256":bootstrap::hash(bytes)});
        }
        evidence[phase]["exit_code"] = json!(output.status.code());
        publish(&path.join("checkpoint-checks.json"), &evidence)?;
        if !(output.status.success() || (phase == "journal" && output.status.code() == Some(1))) {
            return Err(format!("Private checkpoint {phase} failed: {}", output.status).into());
        }
    }
    File::open(disk)?.sync_all()?;
    Ok(evidence)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory() -> Temporary {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = env::temp_dir().join(format!("anova-attempt-{}-{stamp}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Temporary(path)
    }

    #[test]
    fn lease_refuses_second_owner_and_releases_on_close() {
        let dir = directory();
        let path = dir.0.join("attempt.lock");
        let lease = Lease::create(&path).unwrap();
        assert!(Lease::acquire(&path).is_err());
        drop(lease);
        assert!(Lease::acquire(&path).is_ok());
    }

    #[test]
    #[cfg(unix)]
    fn lease_rejects_symlink_and_non_file() {
        let dir = directory();
        assert!(Lease::acquire(&dir.0).is_err());
        let target = dir.0.join("attempt.lock");
        drop(Lease::create(&target).unwrap());
        let link = dir.0.join("alias");
        std::os::unix::fs::symlink(target, &link).unwrap();
        assert!(Lease::acquire(&link).is_err());
    }

    #[test]
    fn records_publish_whole_json_and_preserve_incomplete_write() {
        let dir = directory();
        let path = dir.0.join("record.json");
        publish(&path, &json!({"state":"ready"})).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap()["state"],
            "ready"
        );
        fs::write(path.with_extension("json.partial"), b"interrupted").unwrap();
        assert!(publish(&path, &json!({"state":"running"})).is_err());
        assert_eq!(
            fs::read(path.with_extension("json.partial")).unwrap(),
            b"interrupted"
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap()["state"],
            "ready"
        );
    }

    /// The integration parent invokes only this exact test in a separate process.
    #[test]
    #[ignore = "subprocess helper for killed-host QEMU lease regression"]
    fn qemu_lease_runner() {
        let Some(path) = env::var_os("ANOVA_ATTEMPT_LEASE_TEST") else {
            return;
        };
        let path = PathBuf::from(path);
        let lease = Lease::create(&path.join("attempt.lock")).unwrap();
        let mut command = Command::new("qemu-system-x86_64");
        command.args([
            "-machine",
            "q35",
            "-display",
            "none",
            "-nodefaults",
            "-S",
            "-monitor",
            "none",
            "-serial",
            "none",
        ]);
        lease.inherit(&mut command).unwrap();
        let mut vm = command
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        publish(&path.join("vm.json"), &json!({"pid":vm.id()})).unwrap();
        let _ = vm.wait();
    }

    #[test]
    #[ignore = "requires the supported Linux QEMU host environment"]
    fn killed_host_keeps_live_qemu_lease() {
        let dir = directory();
        let mut runner = Guest(
            Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "m18_attempt::tests::qemu_lease_runner",
                    "--ignored",
                    "--nocapture",
                ])
                .env("ANOVA_ATTEMPT_LEASE_TEST", &dir.0)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !dir.0.join("vm.json").exists() {
            assert!(
                Instant::now() < deadline,
                "Runner did not publish VM identity"
            );
            assert!(
                runner.0.try_wait().unwrap().is_none(),
                "Runner exited early"
            );
            thread::sleep(Duration::from_millis(20));
        }
        let value: Value =
            serde_json::from_slice(&fs::read(dir.0.join("vm.json")).unwrap()).unwrap();
        let pid = value["pid"].as_u64().unwrap().to_string();
        // Let QEMU finish startup so this proves fdset retention, not only exec inheritance.
        thread::sleep(Duration::from_millis(250));
        runner.0.kill().unwrap();
        runner.0.wait().unwrap();
        let busy = Lease::acquire(&dir.0.join("attempt.lock")).is_err();
        let stop = Command::new("kill").args(["-TERM", &pid]).status().unwrap();
        assert!(busy, "A live orphan QEMU must keep the attempt leased");
        assert!(stop.success(), "QEMU exited before the runner was killed");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if Lease::acquire(&dir.0.join("attempt.lock")).is_ok() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "QEMU lease did not release after exit"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
}
