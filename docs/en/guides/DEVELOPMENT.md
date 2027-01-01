<!-- Describe reproducible host setup, implemented commands, target boundaries and validation workflows. -->
# Development and validation

**English** | [简体中文](../../zh-CN/guides/DEVELOPMENT.md)

M0/M1 provide the Cargo workspace, host xtask, bare-metal kernel and UEFI ISO.
The M2 BSP baseline adds CPU tables, guarded exception stacks, ACPI discovery
and a calibrated periodic LAPIC IRQ. M3 adds checked frames, a fully owned table
hierarchy, a guarded normal stack and a reclaiming `alloc` heap. Start from dev
or its task branch; read [STATUS.md](STATUS.md), [M3_MEMORY.md](../milestones/M3_MEMORY.md)
and [AGENTS.md](../../../AGENTS.md). M4 adds isolated native Rust/C applications; read
[M4_USERSPACE.md](../milestones/M4_USERSPACE.md) for the ABI/SDK and lifetime boundaries.
M5 adds saved CPU/FPU contexts, user preemption, blocking and process lifecycle;
read [M5_PROCESSES.md](../milestones/M5_PROCESSES.md). M6 adds VFS, init, an interactive shell,
blocking pipes and polled canonical serial input; read [M6_FILESYSTEM.md](../milestones/M6_FILESYSTEM.md).
M7 adds PCI/modern virtio-blk, a supported ext2 data image, a serial editor and
verified shutdown/reboot persistence; read [M7_STORAGE.md](../milestones/M7_STORAGE.md).
External device IRQ delivery remains pending; block completion is polled.

## Host setup

The tested host is x86_64 Ubuntu 24.04.3. Ubuntu 24.04 under WSL2 can use TCG;
M13 additionally validates Ubuntu 24.04 under WSL2 with QEMU 8.2.2 TCG;
see [M13 evidence](../validation/M13.md). Install rustup
from its official distribution, then install host utilities:

```sh
sudo apt-get update
sudo apt-get install --no-install-recommends qemu-system-x86 xorriso curl dpkg-dev gcc g++ binutils make musl-tools qemu-user e2fsprogs openssl python3 binutils
rustup show active-toolchain
cargo xtask fetch
cargo xtask doctor
```

Rustup loads rust-toolchain.toml: stable Rust 1.90.0, rustfmt, Clippy and the
precompiled x86_64-unknown-none target. QEMU 8.2.2 is checked; Ubuntu package
suffixes may differ. dpkg-deb comes from dpkg (also installed with dpkg-dev).
fetch extracts a fixed OVMF package locally, so system OVMF is unnecessary.
No xtask command uses sudo or runs package installation scripts.

Cargo.lock pins registry packages and checksums. boot/dependencies.toml pins
Limine 9.5.0 binary commit, protocol reference, OVMF package and boot-file hashes.
Downloads use HTTPS and are verified before extraction/use. A corrupt cached
file causes an error; inspect and remove that named cache file before retrying.

Firmware defaults to build/firmware/usr/share/OVMF/. ANOVA_OVMF_CODE and
ANOVA_OVMF_VARS can select existing regular files; their contents must still
match the locked CODE/VARS hashes. Explicit paths do not disable verification.

## Implemented commands

Run from the repository root:

| Command | Output/behavior | Failure behavior |
| --- | --- | --- |
| `cargo xtask fetch` | Verified build/cache/ and build/firmware/ | Network, extraction or checksum error returns 1 |
| `cargo xtask doctor` | Checks tools, versions, target and boot inputs | Reports all discovered problems; returns 1 |
| `cargo xtask build` | target/x86_64-unknown-none/debug/anova-kernel and ELF checks | Build/link/ELF failure returns 1 |
| `cargo xtask apps` | build/apps/: eight Rust/C ELFs, checked initramfs and ABI/SHA-256 manifest | Compiler/linker/ELF failure returns 1 |
| `cargo xtask check-apps` | Rust user workspace Clippy with actual user target/linker flags | Warnings are errors |
| `cargo xtask check-files` | Header and per-file inventory coverage required by DEV-001 | Missing explanation/inventory entry returns 1 |
| `cargo xtask image` | build/images/anova-normal.iso | Missing/corrupt inputs stop image generation |
| `cargo xtask run` | UEFI boot workloads, native PID 1 and interactive serial shell | Process errors propagate; stop QEMU with Ctrl+C |
| `cargo xtask smoke` | Memory/CPU and 11 isolation cases, then CPU/FPU/process lifecycle plus VFS/pipe/shell/tmpfs-OOM suite | Missing isolation/reclamation evidence, fatal kernel fault, wrong exit or deadline returns 1 |
| `cargo xtask smoke --case ioapic-id-mismatch` | Same full boot with parsed MADT ID injected as 128 and real I/O APIC register ID 0 | Missing exact injection/mismatch/masking evidence or any normal smoke failure returns 1 |
| `cargo xtask smoke --case panic` | Controlled panic and QEMU 35 | Intentionally returns 1 |
| `cargo xtask smoke --case timeout --timeout-secs 8` | Controlled hang, killed by watchdog | Intentionally returns 1 |
| `cargo xtask smoke --case page-fault` | Real guard write faults on IST2, QEMU 37 | Intentionally returns 1 |
| `cargo xtask smoke --case double-fault` | Real stack failure reaches #DF on IST1, QEMU 37 | Intentionally returns 1 |
| `cargo xtask smoke --case read-only` | Real supervisor write to RO RAM, QEMU 37 | Intentionally returns 1 |
| `cargo xtask smoke --case no-execute` | Real instruction fetch from NX RAM, QEMU 37 | Intentionally returns 1 |
| `cargo xtask smoke --case direct-no-execute` | Real NX fetch through the HHDM alias, QEMU 37 | Intentionally returns 1 |
| `cargo xtask smoke --case stack-guard` | Write to the owned normal-stack guard, QEMU 37 | Intentionally returns 1 |
| `cargo xtask smoke --case unmapped` | Access after unmap and TLB flush, QEMU 37 | Intentionally returns 1 |
| `cargo xtask smoke --case oom` | Infallible allocation panic, QEMU 35 | Intentionally returns 1 |
| `cargo xtask verify` | Normal and I/O APIC ID mismatch boots pass; twelve reached failure injections are rejected | Missing mismatch evidence, wrong vector/error/IST/address, unexpected outcome or unreached injection fails |
| `cargo xtask terminal-test` | Two normal boots: UART editing/CRLF/EOF, dynamic musl, Ctrl+C/EINTR, shell restart and volatile file loss | Missing actual output, guest failure or 30-second/session watchdog returns 1 |
| `cargo xtask root-image build/disks/NAME.ext2` | New 16 MiB native-v1 ext2 data image | Existing files and unsafe paths are refused |
| `cargo xtask run --disk build/disks/NAME.ext2` | Reuse an explicitly selected image; guest shutdown cleanly powers off | Does not format missing/existing images |
| `cargo xtask persistence-test` | Editor/source/binary checks across shutdown/reboot, e2fsck and device error scenarios | Missing bytes/hash/mount/error/actual exit or 60-second/session watchdog fails |
| `cargo xtask test-host` | Frame/buddy/table, VFS/pipe/FD, scheduler, archive/parser and transcript tests | Test failures propagate |

smoke accepts --case boot/ioapic-id-mismatch/panic/timeout/invalid-opcode/general-protection/page-fault/
double-fault/stack-guard/read-only/no-execute/direct-no-execute/unmapped/oom
and --timeout-secs 1..300; its default is 30 seconds. verify uses
30 seconds per case, including the deliberately hung image. Larger M9 runtime
images must reach their actual injection point before the watchdog classification. Deadlines bound the QEMU process;
compilation and downloads have their own failure behavior.

## Target and image boundaries

The alias runs host xtask. No global build.target is configured; default-members
excludes the kernel from accidental host builds. Kernel build.rs rejects the
wrong target and selects its own linker script. The bare-metal target defaults
to soft-float/no SIMD, kernel code model and no red zone; no host libc, system
allocator or std is linked. M3 supplies its own global buddy allocator. M4's
separate user workspace uses freestanding x86_64-unknown-linux-gnu core/SSE2,
its own startup/linker and no libc/Linux syscalls; kernel flags do not apply.

The linker retains writable Limine requests between delimiters and separates
RX/R/RW segments at 0xffffffff80000000. build checks ELF class/endian/machine,
ET_EXEC, program header bounds, segment ranges/permissions and executable entry;
PT_INTERP/PT_DYNAMIC and RWX are rejected.

The image is a UEFI-only El Torito ISO. There is no BIOS installation or physical
block-device access. Fixed output paths reject symlinks and device files. QEMU
uses q35/TCG, qemu64, 256 MiB, one vCPU, no network and a modern virtio data disk. CODE is read-only;
VARS is copied into a unique build/tmp/ directory and removed on normal process
completion. Default runs create a disposable ext2 data image in that same
temporary directory; explicit images and persistence-test use build/disks/.
The watchdog kills and reaps its guest. See M7_STORAGE for clean shutdown and
non-journaled ext2 recovery limits.

## Validation

```sh
cargo fmt --all -- --check
cargo fmt --manifest-path user/Cargo.toml --all -- --check
cargo xtask check-files
python3 scripts/check_docs.py
cargo clippy --locked -p xtask -p anova-platform -p anova-memory -p anova-abi -p anova-elf -p anova-sched -p anova-vfs -p anova-storage --all-targets -- -D warnings
cargo xtask check-apps
cargo xtask apps
cargo clippy --locked -p anova-kernel --target x86_64-unknown-none --features qemu-test -- -D warnings
cargo clippy --locked -p anova-kernel --target x86_64-unknown-none --features test-double-fault -- -D warnings
cargo clippy --locked -p anova-kernel --target x86_64-unknown-none --features test-no-execute -- -D warnings
cargo xtask test-host
cargo xtask build
cargo xtask fetch
cargo xtask doctor
cargo xtask verify
cargo xtask terminal-test
cargo xtask persistence-test
```

Do not use cargo test --workspace for the hardware kernel or enable multiple fault
injection features together. The kernel has no host test harness.

Success requires ordered boot/memory/CPU/timer markers, 8+ IRQs with consistent
nanoseconds, both returning breakpoint IF states, TEST:PASS and QEMU 33.
isa-debug-exit maps guest values as (value << 1) | 1: success 0x10 becomes 33,
panic 0x11 becomes 35, and exception 0x12 becomes 37. Exit 0 is rejected.
Only test features access this device; normal startup stays in the interactive
shell, with blocked input yielding to interruptible scheduler STI/HLT. Panic reports phase, source location and message through independent
bounded output. Exceptions report registers, CR2, errors and actual IST.
The gate treats exceptions as failures and separately validates each expected
injection. See [M2_CPU.md](../milestones/M2_CPU.md) for IRQ, mapping and time limitations.

Complete firmware/bootloader transcripts remain in *.serial.log, process
messages in *.qemu.log, and case/exit/timeout/classification in *.result.txt.
A banner alone never passes.

## CI and evidence

[boot.yml](../../../.github/workflows/boot.yml) runs the above checks on Ubuntu 24.04,
including all 14 QEMU cases, the two-boot terminal scenario and persistence/error scenarios, and uploads logs even on failure. Actions are
pinned to commits. Configured CI and remote CI execution are separate facts.
Current local evidence through M15.6 is listed in the
[documentation index](../index.md#validation).
[validation/M7.md](../validation/M7.md),
[validation/M6.md](../validation/M6.md),
[validation/M5.md](../validation/M5.md),
[validation/M4.md](../validation/M4.md),
[validation/M3.md](../validation/M3.md),
[validation/M2.md](../validation/M2.md) and
[validation/M0-M1.md](../validation/M0-M1.md) record the historical gates.

Record source baseline, host/tool versions, input hashes, commands, results and
artifact hashes for boot changes. Debug paths and ISO timestamps still affect
artifact bytes. Synchronize both READMEs and current status.

## M8 static Linux tools

Read [M8_LINUX.md](../milestones/M8_LINUX.md) before extending the compatibility boundary.
`cargo xtask apps` now also requires musl-gcc and GNU make and builds a pinned
BusyBox source revision. Initial source acquisition requires Git/network access;
build logs/config/source bundle stay in build/. `cargo xtask trace-compat` uses
qemu-x86_64 -strace on Linux and records actual host calls. `cargo xtask test-compat`
runs the full boot regression with required Linux evidence. The ordinary UART
test also launches musl and ash. Other BusyBox applets remain unverified; the separately accepted M9 runtime
adds the bounded signal/terminal behavior described below.

## M9 runtime verification

[M9_RUNTIME.md](../milestones/M9_RUNTIME.md) defines the pinned musl 1.2.4 runtime hash,
ANOVA_MUSL_LIBC override, resource bounds and supported flags. apps now builds
static/PIE/dynamic thread/signal/TTY probes, a deliberately missing-interpreter
ELF, two TLS shared objects and the verified actual interpreter. Initramfs packs
these under /bin and /lib. File purposes cover every new source and fixture.

trace-compat records all three M9 profiles with QEMU-user on Linux, alongside
M8 traces. Same-architecture exec children can leave QEMU-user; the transcript
states this boundary. M9_HOST identifies Linux's permissive W+X policy in this
comparison. QEMU-user 8.2.2 aborts on the deliberately malformed sigreturn case;
only that host-emulator case is marked unavailable. Native Linux and system-QEMU
exercise the case independently; the guest gate always requires its signal result.

verify/test-compat now require three independent runtime successes and exact
frame/heap/task/descriptor cleanup, real heap-exhaustion rollback, missing-library
and missing-interpreter errors. terminal-test launches dynamic musl over UART and
sends an actual Ctrl+C byte to an interruptible read. Persistence tests retain
the original controlled save/shutdown/reboot and real disk error requirements.
See [validation/M9.md](../validation/M9.md) for measured results and hashes.

Multi-image commands build user space once, retain its SHA-256 snapshot and
rehash all generated app/runtime/archive outputs before every image reuse.
Changed/missing outputs fail the command. Separate invocations rebuild normally;
this avoids repeated BusyBox builds without accepting stale user artifacts.

## M10 controlled peers and package verification

OpenSSL, Python 3 (standard library only) and readelf are required in addition to
the existing host tools. `cargo xtask apps` fetches the exact Mbed TLS 2.28.10
commit and builds guest clients; Cargo.lock pins smoltcp. Static/shared musl linker
inputs must both be installed. Missing shared libc now fails explicitly before
packaging incorrect TLS DSOs. See [M9 runtime](../milestones/M9_RUNTIME.md).

```sh
cargo xtask network-test
cargo xtask package-test
cargo xtask run --network --disk build/disks/work.ext2
```

network-test binds loopback ports 18080–18082. package-test binds 18083 and 18085
for standard-library Python HTTPS peers, with 18084/18086 reserved as negative
unbound peers. A collision fails clearly; no host network settings are changed.
Guest transcript watchdogs, syscall results, actual X.509 error flags and clean
e2fsck checks determine acceptance. Logs use network.* and packages-*.serial.log
under build/logs. Test CA private keys remain only in ignored build/compat.
Read [M10_NETWORK_PACKAGES](../milestones/M10_NETWORK_PACKAGES.md) before using online features.

## Offline guest C/C++ development (M11)

`cargo xtask toolchain-build` constructs locked GCC/G++, binutils, make and the
matching musl/CRT/C++ sysroot from source. It needs Python 3.12+, GCC/G++, make,
m4, bison, flex and texinfo in addition to the base prerequisites.
`ANOVA_BUILD_JOBS=1..8` controls build parallelism (default 6).
`cargo xtask toolchain-image` packs the separately verified development ISO;
`cargo xtask toolchain-test` runs the real UART edit/build/run/reboot acceptance.

```sh
cargo xtask root-image --linux build/disks/devel.ext2
cargo xtask run --toolchain --disk build/disks/devel.ext2
```

Use a clean guest shutdown to retain sources and binaries. Development runs
use 1 GiB RAM, one CPU, a read-only `/tc` and a Linux-personality data disk;
plain `run` keeps the smaller base image. See [M11_TOOLCHAIN](../milestones/M11_TOOLCHAIN.md)
for editor commands, tested features, input hashes and unsupported operations.


## Offline guest Rust/Cargo development (M12)

`cargo xtask rust-build` verifies M11 construction and prepares the checksum-locked
upstream musl Rust 1.90.0 binary distributions, matching std/rust-lld and itoa
vendor. `cargo xtask rust-image` independently verifies and packs
`build/images/anova-rust.iso`; `cargo xtask run --rust` selects it with 3 GiB RAM.
`--rust` and `--toolchain` are mutually exclusive. Use an explicit Linux-profile
data image for retained sources and guest `shutdown` for a clean filesystem:

```sh
cargo xtask root-image --linux build/disks/rust-devel.ext2
cargo xtask run --rust --disk build/disks/rust-devel.ext2
cargo xtask rust-cross-test
cargo xtask rust-runtime-test
cargo xtask rust-test
```

The three gates separate preliminary host cross compilation, actual compiler
startup and UART edit/guest compile/run/clean reboot. The full gate checks
std, a procedural macro shared object, frozen offline Cargo/vendor, build.rs,
C FFI, freshness/source edits, a real parser failure and persisted source/ELF
hashes with e2fsck. Keep all M9/M10/M11 gates. See [M12_RUST](../milestones/M12_RUST.md) and
[validation/M12](../validation/M12.md) for provenance, exact bounds and exclusions.

## Opt-in online Cargo development (M12)

The ordinary `cargo` launcher keeps its offline default. `cargo-online` uses the
same official Cargo binary with online transport and a persistent Cargo home.
Start the development image with an explicit Linux disk and virtio-net:

```sh
cargo xtask rust-image
cargo xtask root-image --linux build/disks/rust-online.ext2
cargo xtask run --rust --network --disk build/disks/rust-online.ext2
```

In a guest project under `/persist`, use `cargo-online build` followed by
`cargo-online build --locked`. An independent boot without a NIC can use
`cargo-online build --offline --frozen --target-dir rebuilt` to recompile from
the saved cache. Guest `shutdown` is required for retained data.

`cargo xtask rust-online-test` serves a deterministic HTTPS sparse registry and
Git smart-HTTP repository, tests strict certificate checks and transfer failures,
and checks guest compilation, filesystem integrity and a fresh offline rebuild.
It requires Python 3, OpenSSL, Git and the existing compiler/QEMU utilities.
`cargo xtask rust-public-test` separately downloads pinned crates.io/GitHub
sources without source replacement. Its optional `ANOVA_CARGO_TEST_PROXY` and
`ANOVA_CARGO_TEST_CA` inputs describe the test host's reachable HTTP proxy and
public PEM trust roots; credentials and private keys must never be packed.
See [M12_NETWORK](../milestones/M12_NETWORK.md) for transport limits and configuration, and
[validation/M12](../validation/M12.md) for actual acceptance status. CI retains the
deterministic online gate; the public gate depends on external availability.

## M13 application workflow and diagnostics

Follow [M13_SDK](../milestones/M13_SDK.md) for runnable create/build/pack/boot/install/upgrade
steps, separate native/Linux disk policy, stable errors and crash symbols.
Commands `sdk`, `app-new`, `app-build`, `app-pack`, `app-image`, `app-run`,
`symbolize`, `sdk-test`, `app-test`, `package-v2-test` and `diagnostics-test`
are implemented. GCC/G++ and binutils (`readelf`, `strip`, `addr2line`) are
required for the three native templates and host symbolization. M13 source
SDK templates retain debug symbols; compact package payloads have separate
hashes. Kernel resource logs describe global counters, not process accounting.
Preserve all M0–M12 gates alongside the four new SDK/workflow/package/diagnostic
gates. Remote CI results remain separate from local evidence.

## M14.1–M14.2 software display and input

```sh
cargo xtask graphics-image
cargo xtask graphics-test
cargo xtask input-test
cargo xtask run --graphics
```

The optional `graphics` kernel feature draws a CPU test pattern; ordinary serial
and compiler images retain their existing profile. `graphics-image` produces
`build/images/anova-graphics.iso`. Interactive `run --graphics` needs a working
GTK display and retains the COM1 shell on standard input/output. Graphics are
currently limited to the normal recovery image, independently of compiler images.

`graphics-test` runs headlessly with QEMU standard VGA, captures an actual QMP
screendump and compares every visible pixel with the CPU reference. A separate
boot without VGA must retain serial recovery. The shell remains the text
diagnostic fallback; graphical text/runtime and terminal support belong to the
separately accepted M14.4 profile, not this M14.1 test image.
See [M14 GUI](../milestones/M14_GUI.md) for format, memory, cache and stage boundaries and
[M14.1 validation](../validation/M14.1.md) for actual local results.

The same opt-in graphics profile also initializes the QEMU i8042 keyboard in
native scan-code set 1 and its standard ID-0 three-button mouse. Input delivery
is temporary scheduler polling, bounded to 64 bytes and a 64-event queue per
pass. External device IRQs remain masked. Physical input goes to one diagnostic
consumer and never becomes shell text; keep COM1 available for all commands.
The cursor saves/restores a fixed 7×9 footprint and clips at all four edges;
input/cursor storage allocates no heap. It first appears on a pointer event,
leaving the original boot screenshot intact for `graphics-test`.

`input-test` builds `build/images/anova-input.iso` with `graphics,input-test`.
Its three 60-second-watchdog scenarios use standard VGA, `-vga none` and
`-machine i8042=off`. QMP injects ordered key/repeat/extended/modifier, pointer
and three-button sequences. The display scenario saves center/four-corner PPMs
and compares all 480,000 pixels, including restored background. The test image
also checks bounded queue overflow, malformed input, diagnostic consumer detach/
reconnect, independent PM-timer partial-sequence expiry and real controller-port
disable/reinitialization before readiness.
Every boot must retain COM1 command recovery and clean ACPI shutdown.

Artifacts are under `build/input/`, including per-scenario serial,
QMP/QEMU logs, result files, PPM images and SHA-256 evidence. The local
three-boot gate passed; see [M14.2 validation](../validation/M14.2.md).
CI retains `build/input/`; remote execution remains separate from local evidence.
These cases establish neither physical hotplug nor USB, external IRQ, real
hardware or user-space GUI routing. Preserve `graphics-test`, `input-test`,
their kernel feature checks and all earlier gates.

## M14.3 native window composition

```sh
cargo xtask gui-image
cargo xtask gui-test
cargo xtask run --gui
```

`gui-image` builds `build/images/anova-gui.iso` with `graphics,gui`.
The COM1 shell remains the entry point: type `gui-test` to spawn the independent
user compositor and two native clients. Click for focus, title-drag for movement,
and bottom-right drag for resize. The supervised demonstration uses X in the
red window to fault that client, F12 to fault/restart the compositor and F11
in the restarted session to close it and return to the shell. Interactive GTK
availability is separate from the accepted headless gate.

`gui-test` builds `build/images/anova-gui-test.iso` with
`graphics,gui,gui-test`. Three boots cover standard VGA/i8042, no VGA, and
no i8042. The kernel test profile exhausts the actual heap and checks connection
rollback/reuse; ordinary interactive images omit that pressure injection.
Actual QMP input drives window focus, movement, resize and both isolated user
faults. Eight screenshots compare all pixels against a separate host reference;
every boot requires COM1 recovery and clean ACPI shutdown. Results, hashes and
serial/QMP/scanout artifacts stay in `build/gui/`. The CI gate retains that
folder; local results do not claim a remote CI run.

Preserve all previous gates alongside `gui-test`. The internal syscall transport
is separate from native v1 and the M14.4 GUI C ABI. Each client owns copied
private pixels, one bounded window and a bounded mailbox; no device mappings
are exported. See [M14_COMPOSITOR](../milestones/M14_COMPOSITOR.md) for exact ownership,
backpressure and restart semantics and [M14.3 validation](../validation/M14.3.md)
for actual verification and exclusions. M14.4 GUI runtime/SDKs and the bounded M14.5 GPU
profile have their own local acceptance, described below.

## M14.4 GUI runtime and independent language SDKs

The GUI source SDK has its own `anova.gui.v1` C library ABI. The Rust runtime
implements text, layout, buttons, text fields, event polling and private
clipboard storage. Generated C declarations, move-only C++ RAII and safe Rust
wrappers share those semantics. The compositor and kernel isolation from
M14.3 remain in use; no Linux GUI framework or native `std` port is added.
See [runtime contract](../milestones/M14_RUNTIME.md) and [GUI SDK](../../../sdk/gui/README.md).

```sh
cargo xtask gui-sdk
cargo xtask gui-sdk-image
cargo xtask gui-sdk-test
cargo xtask gui-sdk-replay # Recheck retained outputs after a successful build gate
cargo xtask root-image build/disks/gui-dev.ext2
cargo xtask run --gui-sdk --disk build/disks/gui-dev.ext2
```

`gui-sdk` exports a checksummed source distribution to
`build/sdk/anova-gui-sdk-1.0.0`. Copy it before independently building its
`crates/gui-runtime/Cargo.toml`, so generated Cargo outputs do not enter the
immutable release. The GUI image requires the prepared M11/M12 compiler
profiles and uses 3 GiB guest memory, one BSP, standard VGA and polled PS/2.
The interactive command opens QEMU GTK; headless acceptance uses QMP.
Use a native data disk, whose immutable marker is `anova.native.v1`.
Compiler executables remain explicitly Linux-personality initramfs entries.

Inside that GUI development image:

```sh
cd /persist
cp /gui/templates/main.c main.c
gui-build c
gui-run /persist/gui-c
```

Type physical `a`, click the button, then type `q` to close the demo. Press F11
to stop its compositor and return to the serial shell. For C++ or Rust, copy
`main.cpp` or `main.rs` and select `gui-build cpp` or `gui-build rust`; run the
corresponding `/persist/gui-cpp` or `/persist/gui-rust`. `gui-build note` and
`gui-build terminal` accept `note.rs` and `terminal.rs`. The Rust graphical
terminal executes `echo TEXT` and `pwd` through a pre-GUI helper and real pipes;
Enter submits the field and `q` in an empty field closes/reaps it. This bounded
terminal does not implement a PTY or ANSI escape sequences.

GCC/G++ compile independent freestanding objects; guest rustc compiles the
runtime rlib and links the objects with native startup/intrinsics/panic code.
The generated application ABI follows the native disk policy. No runtime libc,
C++ exceptions, dynamic Rust standard library or host-prebuilt GUI client is
used. A failed compilation retains the preceding runnable executable.

`gui-sdk-replay` rechecks the successful build gate's exact retained ISO, source
and native executable hashes, then runs another physical-input/scanout boot
without recompilation. It requires successful build evidence and records a
separate replay result. It cannot replace the original compilation gate.

The gate saves each source through the actual serial editor, compiles it in
guest, verifies physical input and literal scanout samples, checks a real client
page fault and both child wait statuses, then compares exact source/ELF hashes
across clean shutdown/reboot. Run image-building tests sequentially: their
verified `build/apps` snapshots are intentionally invalidated by concurrent
writers. [M14.4 validation](../validation/M14.4.md) records actual results and the
boundary between host checks, QEMU verification and untested physical hardware.

## M14.5 bounded hardware clear/readback

```sh
cargo xtask gpu-test
cargo xtask gpu-fallback-test
cargo clippy --locked -p anova-kernel --target x86_64-unknown-none --features gpu -- -D warnings
cargo clippy --locked -p anova-kernel --target x86_64-unknown-none --features gpu-test -- -D warnings
```

Both commands build `build/images/anova-gpu.iso` with `graphics,gui,gpu-test`.
The full gate requires a working GTK/OpenGL environment and a recognized actual
hardware renderer. It keeps standard VGA for recovery and attaches a secondary
`virtio-gpu-gl-pci`. The compositor is launched from the real COM1 shell to
render and compare offscreen pixels, inject a lost doorbell and demonstrate
CPU fallback and subsequent GPU reuse. `gpu-fallback-test` requires no GUI/GL
environment: it covers a 2D-only GPU and no GPU with the same user interface.

On this WSLg host the full gate selects Gallium `d3d12` and a Wayland GTK backend
for the QEMU child when the corresponding environment is available. Explicit
`GALLIUM_DRIVER`/`GDK_BACKEND` settings are preserved. `ANOVA_GPU_DISPLAY` may
select another QEMU GL display, for example `egl-headless` on a Linux host with
a suitable DRM render node. The full gate reads the exact device's capset
renderer and rejects software/unknown renderers; a successful external GL probe
or mere presence of `/dev/dxg` does not establish hardware acceptance.

The result directory `build/gpu/` contains per-boot results, exact commands,
source ELF/ISO hashes, host graphics package versions, serial/QMP logs and full
800×600 PPM comparisons. The full gate's successful output remains separate
from the headless fallback result. Run image-building gates sequentially.
Only headless fallback and kernel feature checks are added to ordinary CI;
the hardware gate must be run explicitly on a supported host. See
[M14 GPU](../milestones/M14_GPU.md) and [M14.5 validation](../validation/M14.5.md) for ownership,
latency measurements and the boundary between GPU drawing and CPU presentation.

## Controlled source reconstruction

After preparing the M11 compiler/sysroot, run `cargo xtask bootstrap-prepare`
to create a new source-only bzip2 1.0.8 workspace disk and instrumented ISO.
`cargo xtask bootstrap-test` creates its own fresh disk and verifies resource
limits, actual guest compilation and reboot/compiler-rejection recovery.
Keep the printed work disk and shut down cleanly. Inputs, seed identities,
source/output hashes and sampled resource observations are retained in
`build/bootstrap/prepared.json` and `build/logs/bootstrap.result.json`; complete
per-boot serial/QEMU evidence uses the `bootstrap-` log prefix. See
[M15 bootstrap](../milestones/M15_BOOTSTRAP.md) for prerequisites and measured-profile limits,
and [local acceptance](../validation/M15.1-M15.2.md) for exact executed scope.


## GCC reconstruction feasibility

After `cargo xtask toolchain-build`, run `cargo xtask bootstrap-gcc-test`.
The command authenticates seven cached source archives, prepares a separate
work disk and verifies the inherited C++11 seed, actual missing dependencies,
selected upstream configure startup rejection, limit recovery and reboot.
`python3 ports/bootstrap/test_gcc_probe.py` covers source/cache rejection;
`python3 ports/bootstrap/gcc_probe.py --verify` independently checks the prepared
source inventory without writes. The successful assessment reports current
blockers; it does not produce a rebuilt GCC. See [M15 GCC](../milestones/M15_GCC.md) and
[local validation](../validation/M15.3.md). The final report is
`build/logs/bootstrap-gcc.result.json`, with per-boot `bootstrap-gcc-` logs and
embedded source/seed/image identities.

## Rust, LLVM and Cargo reconstruction feasibility

After `cargo xtask toolchain-build` and `cargo xtask rust-build`, run
`cargo xtask bootstrap-rust-test`. The command audits the locked official Rust
source distribution and its separate LLVM/rustc/Cargo components, then uses two
q35/TCG boots to verify Rust std/C++17 seed applications, actual missing-tool
exec failures, an isolated offline dependency rejection and retained application
hashes after reboot. It does not reconstruct a compiler or Cargo.
`python3 ports/bootstrap/test_rust_probe.py` checks archive/cache rejection;
`python3 ports/bootstrap/rust_probe.py --verify` checks existing publication
without rewriting it. The final report is `build/logs/bootstrap-rust.result.json`,
with embedded `build/bootstrap-rust/prepared.json`, source audit, exact seed/image
identities and per-boot `bootstrap-rust-` logs. See [M15 Rust](../milestones/M15_RUST.md) and
[local validation](../validation/M15.4.md) for the independent component conclusions
and the difference between the inherited M12 seed and upstream's stage0.

## Guest kernel reconstruction

After preparing the locked M12 Rust runtime, run:

```sh
python3 ports/bootstrap/test_kernel_prepare.py
cargo xtask bootstrap-kernel-test
```

The gate prepares exact kernel sources, locked offline registry packages and
inherited bare-metal target libraries, then runs guest Cargo/rustc/rust-lld.
It retains the resulting ELF, packages it without rebuilding a host kernel,
extracts and compares the ISO's kernel bytes, then verifies actual boot,
compiler-failure retention and another recovery boot. The final report is
`build/logs/bootstrap-kernel.result.json`, with per-session `bootstrap-kernel-`
logs and inventories in `build/bootstrap-kernel/inputs.json` and `prepared.json`.
Run image-building gates sequentially. See [M15 kernel](../milestones/M15_KERNEL.md) for
source/seed provenance, 4 MiB persistent versus 1 MiB tmpfs/cache bounds,
measurement limits and the separate guest-only image-generation scope.

## Repeated clean reconstruction

`cargo xtask bootstrap-repeat-test` runs both bzip2 and kernel gates twice
sequentially on fresh work disks. It checks empty/source-only initial workspaces,
retains each round under a unique `build/bootstrap-repeat/` run directory, and
compares exact input/seed/recipe identities and full output bytes. Existing
functional, compiler-rejection, reboot and filesystem checks run in each round.
The successful aggregate is `build/logs/bootstrap-repeat.result.json`; mismatches
retain `comparison.json` and fail. Run image-building gates exclusively. See
[M15 repeat](../milestones/M15_REPEAT.md) and [validation/M15.6](../validation/M15.6.md) for
retained artifacts, metadata differences and bootstrap limitations.

## Documentation maintenance

Update both READMEs and matching `docs/en/`/`docs/zh-CN/` pages in the same
development batch as changes to interfaces, commands, limits, status or next steps.
Keep historical validation dates and scope; record local, remote CI and hardware
results separately. Run `python3 scripts/check_docs.py`, `cargo xtask check-files`
and `git diff --check`. The Python check validates page parity, language links,
local files and heading fragments; reviewers still verify translation meaning.

## M16 filesystem foundation

`cargo xtask foundation-test` builds a normal native image and creates fresh controlled ext4
fixtures below `build/foundation/`. Four real TCG boots check readonly access on writable and
readonly devices, 10,001 directory entries, 20 MiB initialized bytes, a 200 MiB sparse file,
native disk execution, clean reboot, unknown-feature/replay rejection and serial recovery.
Each boot has a 120-second deadline (negative boots use the existing 60-second gate).
The gate retains the exact ISO/initramfs, original and rejected disks, hashes/result JSON
and `build/logs/foundation-*.serial.log`. Stopped valid disks must pass `e2fsck -fn`.
`test-host` includes independent ext4 fixtures and VFS cache-pressure tests; CI also runs
`python3 ports/gcc/test_fetch.py`. See [M16 evidence](../validation/M16.md).

Compiler inputs now fall back from musl.cc to the locked official more.musl.cc archive.
Both require the original digest. `ANOVA_SOURCE_CACHE=/absolute/directory` optionally
supplies archives by their locked local names (including `bootstrap.tgz`); cache corruption
or symlinks fail instead of bypassing verification. CI caches only checked source archives,
not generated compiler outputs. Existing ext2 images remain writable/default. Ext4 writes,
JBD2 recovery and migration/build responsiveness have no acceptance in this readonly gate.


## M16.4 opt-in writable ext4

```sh
cargo xtask ext4-image --linux build/disks/work.ext4
cargo xtask run --ext4-write --toolchain --disk build/disks/work.ext4
cargo xtask foundation-write-test
```

The new 8 MiB image uses the pinned non-journal extent profile. Omit `--linux` and
`--toolchain` for native applications. A writable run requires an explicit disk;
ordinary runs still mount ext4 readonly and retain the default ext2 recovery path.
The separate six-boot write gate verifies file/directory semantics, real guest
GCC/make, native OOM, ENOSPC, reboot, host e2fsck/hashes and actual virtio read/write/
flush failures. Its complete contract and retained evidence are in
[M16.4](../validation/M16.4.md). This historical gate covers non-journal write-v1; the separate commands below accept JBD2 and opt-in migration.

## M16.5/M16.6 journal and new work disks

```sh
cargo xtask ext4-journal-image --linux build/disks/new-work.ext4
cargo xtask run --ext4-write --toolchain --disk build/disks/new-work.ext4
cargo xtask ext4-migrate build/disks/old.ext2 build/disks/migrated.ext4
cargo xtask foundation-journal-test
cargo xtask foundation-migrate-test
```

The new 64 MiB/8 MiB-journal profile remains opt-in; both image commands require
new destinations. Migration reads a stopped/clean ext2 source readonly and saves
an exact inventory alongside the new image. JBD2 uses one synchronous checksum-v3
data/metadata transaction, audited replay and persistent orphan recovery. The new
gates retain write/flush/tear faults, independent e2fsck replay, real guest bzip2,
interruption/reboot retention and host-measured foreground UART budgets. See
[M16.5](../validation/M16.5.md) and [M16.6](../validation/M16.6.md). Default ext2,
existing software quotas, broader M16/remote CI and M17/M18 remain separate.

## M16 kernel capacity closeout

`cargo xtask foundation-capacity-test` uses a fresh 64 MiB JBD2 disk with inherited Rust seeds,
separates real heap/VFS/fd/task/disk exhaustion from clean guest kernel construction,
and verifies exact retained-ELF boot/rejection/recovery. Budget, sampling and evidence
contracts are in [M16 capacity](../validation/M16_CAPACITY.md). Actions temporarily run only on pushes to `main`; PR, manual and other-branch
triggers are disabled by owner request.

The local `e2db30f` execution passed all four sessions. Its measured normal build
used 9,494,480 heap bytes, 1,564 VFS slots, 14 tasks, 16 FDs/process and 6,072 disk
blocks at peak; the earlier pressure session separately reached real limits and
verified reuse. Read the capacity record for frame sampling limits, exact input
closure and complete retained logs before applying these figures to another recipe.

## Accepted M17.1 desktop profile

`cargo xtask desktop-build` builds the native supervisor and existing host-built C/C++/Rust clients, plus a tiny explicitly Linux-personality boundary fixture, without compiler seed downloads. `cargo xtask desktop-image` creates `build/images/anova-desktop.iso`; `cargo xtask run --desktop [--disk build/disks/work.ext4]` boots it with an independent COM1 shell. Launcher keys: `1`/`2`/`3` launch or stop, `r` replaces the session, `q` exits. Focus the launcher first.

A normal desktop keeps its windows visible when both input devices are unavailable. Read the boot snapshot with `cat /boot.log` on COM1. To enable copies on a writable virtio work disk, run `mkdir /persist/logs` once before the next boot. On a diskless or read-only boot the snapshot remains in RAM. The desktop kernel captures the last 32 KiB of normal kernel messages from entry through the init mount attempt. A missing log directory leaves disk logging disabled. A successful save occupies the first free file from `boot-1.log` through `boot-4.log`. Archive or remove a slot to reuse it. An existing `boot.tmp` from an interrupted save blocks publication until inspected and moved or removed. Fatal diagnostics and later GUI messages still use COM1. The USB desktop image now shows USB boot details automatically when input is unavailable.

`cargo xtask desktop-test` runs six headless QEMU boots with loopback-only TCP QMP, genuine physical input/fault/restart scenarios, task/FD pressure, exact saved bytes, ordinary ext4 reboot, ext2 and missing-device fallback. Evidence is under `build/desktop-test/`; `desktop-test.result.txt` reports the overall result and failures remain failures. The explicit `desktop test` session (selected automatically by the dedicated test ISO) enables launcher `f`/`b` raw-client probes and F12 compositor UD2; these are not ordinary desktop shortcuts. The selected 5-second gesture/UART budgets and unchanged resource limits passed locally. See [M17.1](../validation/M17.1.md) for measured scope and preserved records. This retains the M17.1 profile; the separately accepted M17.2 terminal is described below.

## M17.2 real PTY terminal

Desktop archives now also build/admit the native terminal and a separate pinned ash with foreground job control. Keep its generated `busybox-terminal-1.36.1-source.tar.gz` redistribution bundle. Focus the launcher and press `t`; F4 closes, F5 starts a new shell, Shift-PgUp/PgDn browses history. A terminal replaces the third GUI client, keeping four windows. `run --desktop` includes shell-only support; `terminal-image --toolchain` or `run --desktop --toolchain --disk build/disks/pty-work.ext4` adds the verified existing M11 tools. Create that work disk explicitly with `ext4-journal-image --linux`; immutable personality markers still govern executable admission.

`cargo xtask desktop-pty-test` requires the completed source-built M11 stage and runs the actual graphical C compilation plus all PTY failure/reboot checks. `--without-toolchain` selects a smaller terminal/runtime-only gate and cannot establish compiler acceptance. Results, UART/TCP-QMP transcripts, real PPM captures and exact stopped-disk dumps are under `build/desktop-pty-test/`. `terminal-test` remains the independent UART gate. See [PTY contract](../milestones/M17_PTY.md) and [M17.2 evidence](../validation/M17.2.md). M17.3 bounded files/editing and real GUI storage faults are locally accepted; M17.5 retains full three-language graphical workflow and compiler-load latency acceptance.

## Minimal graphical source editing

The opt-in desktop includes Files. Focus the launcher and press `f`; browse or
open `/persist` paths, edit and save with F5/Ctrl+S. The graphical PTY (`t`) reads
those exact paths from the same mounted VFS. Create a fresh Linux-personality
work disk when compiler outputs will be executed. See [M17 files](../milestones/M17_FILES.md)
for bounds, unsaved/overwrite prompts and recovery-copy handling.

```sh
cargo xtask desktop-image
cargo xtask ext4-journal-image --linux build/disks/editor-work.ext4
cargo xtask run --desktop --disk build/disks/editor-work.ext4
cargo xtask desktop-files-test
cargo xtask desktop-files-fault-test
# Reproduce one fault case independently.
cargo xtask desktop-files-fault-test --case postpublish-fsync
```

`cargo xtask test-host` includes the allocation-free editor fault matrix. The
main-push-only workflow preserves existing desktop/PTY gates and then runs the
new file/editor gate; no feature-branch or manual trigger is added. Actual local
checks and bounded real GUI storage-fault acceptance are recorded in [M17.3](../validation/M17.3.md).

`desktop-files-fault-test` is the separate end-to-end storage entry. It prepares
independent regular images under `build/disks/`, allocates real ext4 inode/block
pressure, and configures QMP blkdebug write/flush failures after mount. The guest
still uses the ordinary graphical editor, VFS, ext4/JBD2 and virtio-blk paths.
`build/desktop-files-fault-test/latest.txt` identifies the timestamped run directory;
per-case records retain fixture scripts/counters, UART/QMP transcripts, actual
scanouts, original failed disks, recovery policy and exact file dumps/hashes.
A failed attempt remains recorded as `result=Err`; only an executed successful
result establishes acceptance. The case list and actual run results are in
[M17.3 validation](../validation/M17.3.md).

## Controlled build diagnostics

With the M11 profile and Linux work disk, focus the launcher, press `b`, then `g`
to compile saved `/persist/build.c` through the fixed controlled GCC recipe. The
view displays the command, exact task identity, lifecycle, merged stdout/stderr,
real exit reason/code and publication errors. `[`/`]` selects one of four 8 KiB
records, PgUp/PgDn scrolls, Esc returns. Successful output is `/persist/build-app`;
synchronize separately before normal shutdown. Existing staging files require
explicit inspection instead of truncation. Missing compiler/resource limits are
visible start failures; release the indicated capacity and retry.

`cargo xtask desktop-build-test` runs the real Files/GCC/PTY repair loop and a
separate admitted Linux fault-producer ISO, with 5 s interaction, 35 s build and
500 ms compiler-observer bounds. Timestamped evidence is under
`build/desktop-build-test/`; `latest.txt` selects the run and `result.txt` preserves
success or failure. It asserts genuine scanout, exact prior artifact bytes,
reboot retention, actual SIGILL, long-output truncation, shared PTY/task/FD
exhaustion, usercopy retention, family cleanup and stale identity rejection.
See [M17.4 contract](../milestones/M17_BUILD.md) and [validation](../validation/M17.4.md).
The main-push-only toolchain job includes this gate; configured CI is not executed
remote acceptance. Preserve all original desktop/PTY/files/storage-fault gates.

## Desktop monitor and fixed compiler recipes

In the launcher, `m` opens Resources, Tasks and Services. `cargo xtask desktop-monitor-test`
checks exact task identity, live counters and Files/PTY recovery on JBD2 and ext2.
`cargo xtask run --desktop --rust --disk build/disks/development.ext4` includes the
GCC and Rust tools after `cargo xtask rust-build`. The desktop workflow gate keeps
per-run UART, TCP-QMP, exact artifact dumps and verified framebuffer samples.
See the [workflow](../milestones/M17_WORKFLOW.md) and [acceptance](../validation/M17.5.md).

## M18 GCC first-stage check

Prepare the verified M11 tools with `cargo xtask toolchain-build`, then run
`cargo xtask m18-gcc-test` from the repository root. Run the image/work-disk gates
sequentially as they share build outputs. The gate prepares the BusyBox profile and
locked arithmetic inputs, seeds the selected C/C++ release sources on fresh ext4,
and runs the unmodified upstream configure and `all-gcc`. `--entry` runs the separate
missing-source and recursive entry diagnostic. Each attempt retains its source
inventory, logs and work disk under `build/m18-gcc-*`.
See [M18](../milestones/M18_BOOTSTRAP.md) for budgets and interpretation. The M15
`bootstrap-gcc-test`, `bootstrap-rust-test`, `bootstrap-kernel-test` and
`bootstrap-repeat-test` commands retain their original contracts.

## M18 prescribed Rust seed

Run `python3 ports/bootstrap/test_m18_stage0.py` and `cargo xtask m18-stage0-test`
from the repository root after the base fetch and doctor checks. Run image gates
sequentially. The first run fetches the Rust release source, its three prescribed musl
archives, the M11 unwinder input and GCC license source. Cached archives are rechecked.
The gate prepares its own sysroot without requiring a full M11 or M12 build.
Keep `build/m18-stage0/run-*/` with the matching `build/logs/m18-stage0-*` files.
[The profile](../milestones/M18_BOOTSTRAP.md) describes the offline graph and limits.

For the independent host-only Cargo inventory, run `python3 ports/bootstrap/m18_cargo_tree.py`
on Linux x86_64 with musl. Allow about 3 GiB of temporary space beyond the archive cache.
The script runs stage0 `cargo tree` offline with normal and build edges for the default
and `all-static` features. See `build/m18-stage0/cargo-tree.json` for the selected
packages, unified features and full registry directory sizes. It does not compile Cargo.

`python3 ports/bootstrap/m18_cargo_tree.py --build-subset` uses the prescribed musl stage0 and original Cargo workspace lock. Results go to `build/m18-stage0/cargo-subset.json`.

## M18.2 guest development commands

The following recipes are experimental and have not been run. Keep the image jobs
serial and retain each run directory. See the [build contract](../milestones/M18_BOOTSTRAP.md)
for the scope of each component.

### Cargo platform library

On a Linux x86_64 host with musl, run `cargo xtask m18-platform` after the same base
preparation as the stage0 profile. The host uses the prescribed Cargo to generate
a smaller lock offline. The guest builds `cargo-platform` with serde's build script,
links the consumer and executes it. On a second boot the guest relinks the consumer
using the same libraries. This profile uses one fresh 64 MiB JBD2 ext4 disk, 3 GiB
RAM, a single CPU and one build job. It allows 1,800 seconds per boot and a five-second
COM1 response during the first consumer link.

Keep `build/m18-stage0/run-N/` and the corresponding `build/logs/m18-stage0-N-platform-*`
logs. The run directory holds the prepared image, disk and input description. The
recipe exports both libraries, `probe`, `relinked` and `result.json` after the relink.

### Component source builds

Prepare M11's `/tc` with `cargo xtask toolchain-build`. The host needs the pinned
image tools, e2fsprogs 1.47.0, Python, musl-gcc and GNU coreutils. The LLVM recipes
also require CMake and Ninja. Cargo's OpenSSL preparation requires Perl and GNU make.
Use the [profile table](../milestones/M18_BOOTSTRAP.md) to choose disk capacity
and session duration before starting a build.

| Argument to `cargo xtask m18-build prepare` | Requested build |
| --- | --- |
| `gcc` | GCC/G++ stage1 through stage3 with C/C++ consumers |
| `bootstrap` | Rust bootstrap executable |
| `std` | Linux-musl standard library using the prescribed compiler |
| `backend` | X86 LLVM libraries, TableGen, `llc`, `llvm-config` and LLD |
| `rustc` | Backend, bootstrap, stage0 std and two new compilers with matching std |
| `cargo` | Cargo using the 1.89.0 seed and native libraries |
| `toolchain` | The rustc graph followed by Cargo using stage2 |

For example, `cargo xtask m18-build prepare bootstrap` creates
`build/m18-build/run-N/` with the inputs, `work.ext4`, `anova-m18-build.iso` and
`prepared.json`. Substitute actual directory names for the run and attempt IDs.

- `cargo xtask m18-build run run-N` starts from a private copy of the seed.
- `cargo xtask m18-build run run-N attempt-M` copies a stopped build and reuses
  its work. The previous attempt and its logs are retained.
- `cargo xtask m18-build repeat run-N` starts two independent clean builds and
  compares their published files. `cargo xtask m18-build compare run-N attempt-A attempt-B`
  compares two existing clean builds and saves every difference to `compare-N.json`.
- `cargo xtask m18-build recover run-N attempt-M` copies a successful build,
  interrupts publication and saves `work.interrupted.ext4` with its SHA-256.
  A second boot resumes the copy and exercises the tools on `work.ext4`.

Keep `attempt-M/attempt.json`, the disk, `outputs/artifacts.json` when available
and the corresponding `build/logs/` files. Allow space for every copy and export.
Only this image uses the compiler kernel's 64 MiB heap, 32,768 VFS slots,
4,096 archive entries and journaled ext4 audit of up to 262,144 inodes.
Linux exec allows 64 KiB per vector, 512 entries and a 144 KiB startup block.
See [toolchains](TOOLCHAINS.md) for guest paths and host contributions.

Source selection reads each authenticated compressed archive sequentially and releases
already-consumed member metadata. It still rejects selected links, unsafe paths, duplicate
outputs and files beyond the declared size. The shared disk-session runner scans only new
UART bytes plus a possible split-marker suffix; complete status lines and full diagnostic
logs remain required. See [host regression and measurements](../validation/M18.4.md#host-tooling-optimization-2027-01-01).

Ordinary resumption requires a stopped attempt with a completed `attempt.json` and matching
disk digest. New attempts also save an immutable `attempt.start.json` before boot and a
per-session `attempt.progress.json`. Keep these files and `attempt.lock` with the disk.
The runner and QEMU share an OS file lock until the attempt ends and QEMU exits.

If the host terminates before publishing the final receipt, run:

```sh
cargo xtask m18-build checkpoint run-N attempt-M
cargo xtask m18-build run run-N attempt-NEW
```

Use the new attempt ID printed by `checkpoint`. It rejects active attempts, changed workspace
identity, completed attempts and old attempts without a start record. It copies the original
disk, replays only its ext4 journal on the private copy and requires a read-only filesystem
check. The source disk and logs remain untouched. The new receipt retains the before/after
hashes and filesystem diagnostics. A ready checkpoint can resume a build, but remains an
interrupted, unvalidated result and cannot become a successful comparison/recovery baseline.
Failed checkpoints are retained and cannot resume. A checkpoint interrupted during copying or
filesystem checks is also ineligible; rerun `checkpoint` from the original interrupted build.
This handles host process interruption;
it does not establish arbitrary host-storage or guest compiler recovery.

Fresh GCC preparation also emits `gcc-inputs.sha256`. The guest verifies every selected source
and arithmetic input, including both JSON inventories, once before any stage reuse. The checksum
list identity is included in each stage's inputs. Missing or changed files reject the attempt
without replacing prior outputs. Prepare a new run to obtain this check; existing prepared
images retain their original scripts and identities.

### Component publication recovery

Add `--recovery` to `cargo xtask m18-llvm-test`, `cargo xtask m18-stage0-test`
or `cargo xtask m18-platform` for two independent disks with three boots each.
Keep `work.built.ext4`, `work.interrupted.ext4`, `work.interrupt.json` and
the final disk. The extra boot interrupts publication and checks rejection paths
before the original relink boot. The defaults keep their previous boot counts.

## M18 standalone LLVM library and guest optical image

`cargo xtask m18-llvm-test` uses the M11 tools and checksum-locked Rust release source.
It stages the standalone `LLVMDemangle` sources and checks the guest-built archive and
linked executable. The exact dependencies and artifact scope are in [M18.2](../validation/M18.2.md).

Use a retained M16 capacity report and its verified guest-built kernel for
`cargo xtask m18-image-test REPORT GUEST_ELF`. A new local capacity run writes
`build/logs/foundation-capacity.result.json` and the corresponding
`build/foundation/capacity-*/guest-kernel.elf`. Keep the matching report/ELF pair.
The image gate exports the guest-produced ISO and verifies extracted bytes, actual boots
and recovery without a host final-packaging step. Read [M18.3](../validation/M18.3.md)
for the accepted source/seed identity and retained output locations.

## USB keyboard and mouse

The opt-in USB driver delivers Boot/Report keyboards and relative mice through the existing desktop. USB.6 now implements cooperative root/hub attachment, held-input release, stopped-slot/DMA reclamation, bounded endpoint recovery and one controller restart. USB2 hubs have checked route/TT records; the total remains eight devices, including hubs. The validation record separates executed QEMU gates, host-only TT checks and pending physical coverage. Native/GUI public ABIs stay frozen. SuperSpeed hubs, arbitrary controller faults and physical hardware remain separate.

Use `cargo xtask run --desktop --usb [--toolchain | --rust] [--disk build/disks/work.ext4]` for an opt-in QEMU session with xHCI keyboard/mouse and PS/2 retained. `cargo xtask usb-image` builds the production USB desktop ISO. These commands write only repository build files.

Run `cargo xtask xhci-test` for attached/empty/absent controllers plus submitted EP0 timeout and real STALL. Run `cargo xtask usb-input-test --boot` and `cargo xtask usb-input-test` for independent USB-only, coexistence, full-speed USB, PS/2-only and no-input sessions. UART, QMP, scanout, exact PTY bytes/status and result files are retained under `build/usb-boot-test/`, `build/usb-input-test/` and `build/usb-input/`; reruns preserve prior attempts. Desktop sessions have 180-second watchdogs and five-second input/echo scanout guards; controller sessions retain 90 seconds. Physical input never becomes COM1 text.

[USB milestone](../milestones/USB_INPUT.md) · [validation and limits](../validation/USB_INPUT.md)

`cargo xtask xhci-packet-test` independently exercises full-speed EP0 `8 → 64` Evaluate Context using an unbound model, with output-context readback and full descriptor/configuration transfers. The command does not admit a USB network driver.

`cargo xtask usb-hotplug-test` adds empty-controller attachment, ten held-key removal/reconnect
cycles per topology, mouse release, nested powered USB2 hubs and exact PTY bytes after clean
shutdown. `cargo xtask usb-recovery-test` checks actual EP0 STALL/reset/dequeue/descriptor retry
and one real controller halt/restart with independent UART and resumed input. Results and prior
attempts are retained in `build/usb-hotplug-test/` and `build/usb-recovery-test/`. Keep the original
USB Boot/Report, xHCI, PS/2 and desktop gates. Both new gates retain the 180-second session and
five-second interaction budgets. QEMU's default eight-port hub has a short power-mask descriptor;
the valid topology uses `usb-hub,ports=4,port-power=on` and the parser keeps strict length checks.

### USB test machines without COM1 or PS/2

Run `cargo xtask usb-diagnostics-test` to build and verify `build/images/anova-usb-diagnostics.iso`. Use this new image on the existing test medium, connect a wired keyboard/mouse directly before boot, and photograph the bottom `USB BOOT DIAGNOSTICS V1` panel if input remains unavailable. Record the machine model and physical port group. The current driver selects only the first xHCI controller; other USB host-controller families are not supported. Change one port group at a time and reboot with devices attached. The screen is the boot snapshot; runtime faults still require separate evidence. Read [USB validation](../validation/USB_INPUT.md) for the error markers and remaining bounds.

For `phase=pci reason=register-range`, rebuild the diagnostic image with the capability-mapping
fix. Keep the same ports and firmware settings for the first comparison. The new panel records
`USB:PCI` vendor/device IDs, `USB:REGS` with `ecp=` in bytes, `USB:HANDOFF` and `USB:APERTURE`
when reached. `USB:REG_RANGE` identifies a rejected span and its bound. A failing photo should
include these lines and the final rejection. No COM1 or PS/2 input is required for this path.

Scratchpad follow-up: the controller buffer limit is now 512 instead of 32. A separate owned 4 KiB DMA pointer array prevents overlap with command/event rings; zero buffers allocate no array. Allocation errors release unpublished buffers through ownership, while existing controller halt/quarantine rules retain published DMA. The boot log reports requested count, limit and raw HCSPARAMS2. QEMU-only checks construct 0/33/512 buffers, inspect every pointer and reject 513. This checks allocation/layout, not physical controller consumption. Hardware retest remains pending; controllers requiring more than 512 buffers remain unsupported.
## Explicit USB protocol speed tables (2026-11-25)

The Intel 8086:A12F physical follow-up now parses explicit PSI tables for USB2 low/full/high speed and symmetric SuperSpeed 5 Gb/s. Eight shared maps and byte port indices keep asynchronous stack use bounded. Slot Context retains controller IDs while packet/TT logic uses USB speed classes. Unsupported speeds are skipped per port; SuperSpeedPlus, asymmetric transport and nonzero Slot Type remain unsupported. Rebuild the diagnostic ISO and retain USB:PROTOCOL/USB:PORT_SKIP plus the final error from the physical retest. Detailed boundaries and local evidence are in the USB validation record.

On 2026-11-26 the owner reported normal USB keyboard/mouse operation after testing the speed-table fix image (SHA-256 07b34f7cb0b7713e198bbe32e65bb5d329d6c6cefcf7017b844f570ab7a22cc7) on the previously photographed Intel 8086:a12f machine. This closes the reported no-input blocker for that setup. This is owner-reported physical evidence; other controllers, physical hub/hotplug/recovery stress, SuperSpeedPlus and unrestricted HID remain independently unverified. Main-push-only CI remains unchanged; no remote CI pass is claimed.
