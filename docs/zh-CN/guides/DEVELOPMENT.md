<!-- Translate reproducible host setup, implemented commands, validation and documentation maintenance. -->
# 开发与验收

[English](../../en/guides/DEVELOPMENT.md) | **简体中文**

从 `dev` 或任务分支开发，先读 [STATUS](STATUS.md)、[AGENTS](../../../AGENTS.md)。
M0/M1 建立 Cargo workspace、宿主 xtask、裸机内核和 UEFI ISO；M2 增加 BSP CPU 表、受保护
异常栈、ACPI/LAPIC 校时；M3 增加物理页/页表所有权、guard 栈和可回收 `alloc` 堆。
M4 引入隔离 Rust/C 用户程序，M5 增加 CPU/FPU 保存、用户抢占和进程生命周期，M6 增加 VFS、
init/shell、阻塞管道与轮询串口；M7 增加 PCI/virtio-blk、ext2 数据盘、编辑器与重启持久性。
对应边界见 [M3](../milestones/M3_MEMORY.md)、[M4](../milestones/M4_USERSPACE.md)、
[M5](../milestones/M5_PROCESSES.md)、[M6](../milestones/M6_FILESYSTEM.md)、[M7](../milestones/M7_STORAGE.md)。
外设 IRQ 仍屏蔽，block completion 使用轮询。后续受测配置截至 M15.6，按下文分别使用。

## 宿主配置

受测宿主为 x86_64 Ubuntu 24.04.3；WSL2 可用 TCG，M13 另验证 Ubuntu 24.04 WSL2/QEMU 8.2.2，
见 [M13 证据](../validation/M13.md)。从官方渠道安装 rustup，再安装工具：

```sh
sudo apt-get update
sudo apt-get install --no-install-recommends qemu-system-x86 xorriso curl dpkg-dev gcc g++ binutils make musl-tools qemu-user e2fsprogs openssl python3 binutils
rustup show active-toolchain
cargo xtask fetch
cargo xtask doctor
```

`rust-toolchain.toml` 固定 stable Rust 1.90.0、rustfmt、Clippy 和预编译 `x86_64-unknown-none`。
检查 QEMU 8.2.2，Ubuntu 包后缀可不同；dpkg-deb 来自 dpkg，dpkg-dev 会带入。
fetch 本地提取固定 OVMF，无需系统安装固件。xtask 不运行 sudo 或包安装脚本。

Cargo.lock 固定 registry 版本/校验和；`boot/dependencies.toml` 固定 Limine 9.5.0 二进制提交、
协议引用、OVMF 包与引导文件哈希。HTTPS 下载先校验再提取/使用；缓存损坏明确失败，核查后
仅删除报错的缓存文件再重试。默认固件为 `build/firmware/usr/share/OVMF/`；
`ANOVA_OVMF_CODE`/`ANOVA_OVMF_VARS` 可选现有普通文件，但仍须匹配固定哈希，不能绕过校验。

## 已实现基础命令

均从仓库根目录运行。普通失败返回 1，编译器/测试错误向上传播。

| 命令 | 输出/行为 | 拒绝或失败条件 |
| --- | --- | --- |
| `cargo xtask fetch` | 校验 `build/cache/`、`build/firmware/` | 网络、提取、校验错误 |
| `cargo xtask doctor` | 检查工具、版本、target、引导输入 | 汇总全部问题后失败 |
| `cargo xtask build` | `target/x86_64-unknown-none/debug/anova-kernel` 与 ELF 检查 | 编译/链接/ELF 失败 |
| `cargo xtask apps` | `build/apps/` 原生 Rust/C ELF、initramfs、ABI/SHA-256 清单 | 编译/链接/ELF 失败 |
| `cargo xtask check-apps` | 使用真实用户 target/链接参数做 Clippy | 警告视为错误 |
| `cargo xtask check-files` | DEV-001 文件用途头和清单覆盖 | 缺说明/清单项 |
| `cargo xtask image` | `build/images/anova-normal.iso` | 缺少/损坏输入即停止 |
| `cargo xtask run` | UEFI 工作负载、原生 PID 1、交互串口 shell | 进程错误传播；Ctrl+C 停 QEMU |
| `cargo xtask smoke` | 内存/CPU、11 项隔离、CPU/FPU/进程与 VFS/管道/shell/tmpfs-OOM | 缺隔离/回收证据、内核故障、退出码/期限错误 |
| `cargo xtask smoke --case ioapic-id-mismatch` | 完整启动，解析后的 MADT 编号注入为 128，真实 I/O APIC 寄存器编号为 0 | 缺精确注入/编号差异/屏蔽证据或正常冒烟失败均返回 1 |
| `cargo xtask smoke --case panic` | 受控 panic，QEMU 35 | 故意返回 1 |
| `cargo xtask smoke --case timeout --timeout-secs 8` | 看门狗终止受控挂起 | 故意返回 1 |
| `cargo xtask smoke --case page-fault` | 实际 guard 写入到 IST2，QEMU 37 | 故意返回 1 |
| `cargo xtask smoke --case double-fault` | 栈失败到 IST1 的 #DF，QEMU 37 | 故意返回 1 |
| `cargo xtask smoke --case read-only` | 实际 supervisor 写只读页，QEMU 37 | 故意返回 1 |
| `cargo xtask smoke --case no-execute` | NX RAM 实际取指，QEMU 37 | 故意返回 1 |
| `cargo xtask smoke --case direct-no-execute` | HHDM 别名实际 NX 取指，QEMU 37 | 故意返回 1 |
| `cargo xtask smoke --case stack-guard` | 写普通栈 guard，QEMU 37 | 故意返回 1 |
| `cargo xtask smoke --case unmapped` | unmap/TLB flush 后访问，QEMU 37 | 故意返回 1 |
| `cargo xtask smoke --case oom` | infallible 分配 panic，QEMU 35 | 故意返回 1 |
| `cargo xtask verify` | 正常与 I/O APIC 编号差异两次启动通过，十二种实际失败注入均拒绝 | 缺编号差异证据、向量/error/IST/地址/结果错误或未到注入点 |
| `cargo xtask terminal-test` | 两次启动：UART 编辑/CRLF/EOF、动态 musl、Ctrl+C/EINTR、shell 重启、tmpfs 丢失 | 缺输出、guest 失败、每会话 30 秒超时 |
| `cargo xtask root-image build/disks/NAME.ext2` | 新 16 MiB native-v1 ext2 盘 | 拒绝已有文件和不安全路径 |
| `cargo xtask run --disk build/disks/NAME.ext2` | 复用显式镜像，guest shutdown 关机 | 不格式化缺少/已有镜像 |
| `cargo xtask persistence-test` | 编辑器/源码/二进制跨重启、e2fsck、设备错误 | 缺字节/哈希/mount/错误/真实退出，或每会话 60 秒超时 |
| `cargo xtask test-host` | frame/buddy/页表、VFS/pipe/FD、调度、archive/parser、记录判定 | 测试失败传播 |

smoke 支持 boot/ioapic-id-mismatch/panic/timeout/invalid-opcode/general-protection/page-fault/double-fault/
stack-guard/read-only/no-execute/direct-no-execute/unmapped/oom；`--timeout-secs` 为 1..300，
默认 30 秒。verify 每项 30 秒（含故意挂起），较大 M9 镜像仍须真正到达注入点才能分类。
期限限制 QEMU 进程，编译/下载另有自己的失败行为。

## target 和镜像边界

alias 运行宿主 xtask，不配置全局 build.target，default-members 排除内核，避免误作宿主构建。
内核 build.rs 拒绝错误 target 并选择独立链接脚本；裸机为 soft-float/no SIMD、kernel code
model、无 red zone，不链接宿主 libc/系统 allocator/std，M3 提供 buddy allocator。
M4 独立用户 workspace 使用 freestanding x86_64-unknown-linux-gnu core/SSE2 和自己的
startup/linker，不使用 libc/Linux syscall，不能套用内核参数。

链接器保留 delimiter 间可写 Limine requests，在 `0xffffffff80000000` 分离 RX/R/RW。
build 检查 ELF class/endian/machine、ET_EXEC、program-header 边界、segment 范围/权限及入口，
拒绝 PT_INTERP/PT_DYNAMIC、RWX。ISO 仅 UEFI El Torito，不安装 BIOS、不访问真实块设备；
固定产物路径拒绝 symlink/设备文件。QEMU 基础为 q35/TCG、qemu64、256 MiB、单核、无网络与
现代 virtio 数据盘；CODE 只读，VARS 在独立 `build/tmp/` 副本中，正常结束删除。
默认数据盘同样临时，显式持久盘及测试位于 `build/disks/`。看门狗 kill/reap guest；
ext2 无日志与恢复限制见 M7。

## 验证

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

不要对硬件内核直接 `cargo test --workspace`，也不要同时启用多种 fault injection。
内核没有宿主测试 harness。通过要求有序 boot/memory/CPU/timer 标记、8 次以上一致纳秒计时
IRQ、两种 IF 状态 breakpoint 返回、`TEST:PASS`、QEMU 33。
isa-debug-exit 为 `(value << 1) | 1`：0x10→33 成功、0x11→35 panic、0x12→37 exception，
退出 0 不算通过。仅测试 feature 访问该设备，普通启动停在交互 shell，阻塞输入交给可中断
STI/HLT。panic 独立有界输出 phase/源码位置/消息，异常输出寄存器、CR2、错误和实际 IST；
gate 逐项验证预期注入，不能把异常视为成功。IRQ/映射/时间限制见 [M2](../milestones/M2_CPU.md)。
固件/引导记录在 `*.serial.log`，进程消息在 `*.qemu.log`，case/退出/超时/分类在 `*.result.txt`；
单个启动 banner 永远不足以通过。

## CI 与证据

[boot.yml](../../../.github/workflows/boot.yml) 在 Ubuntu 24.04 运行基础检查、14 项 QEMU、
双启动串口及持久/设备错误回归，失败仍上传日志；Actions 固定提交。
配置 CI 不等于远端执行通过。最新历史证据截至 M15.6，见[验收索引](../index.md#验收记录)；
[M7](../validation/M7.md)、[M6](../validation/M6.md)、[M5](../validation/M5.md)、
[M4](../validation/M4.md)、[M3](../validation/M3.md)、[M2](../validation/M2.md)、
[M0/M1](../validation/M0-M1.md) 保留早期验收。
引导变更记录基线、宿主/工具版本、输入/产物哈希和实际命令结果；debug 路径、ISO 时间戳仍会
影响产物。同步双语 README 与状态。

## M8 静态 Linux 工具

先读 [M8](../milestones/M8_LINUX.md)。apps 还需 musl-gcc/make，首次获取固定 BusyBox 修订需
Git/网络；日志/配置/源码包留在 `build/`。`cargo xtask trace-compat` 使用 Linux 上的
`qemu-x86_64 -strace` 记录真实调用，`cargo xtask test-compat` 执行包含 Linux 证据的完整启动
回归，UART 测试也运行 musl/ash。其他 applet 未验收；M9 单独增加有界信号/终端能力。

## M9 runtime

[M9](../milestones/M9_RUNTIME.md)定义 musl 1.2.4 哈希、`ANOVA_MUSL_LIBC`、资源和 flags。
apps 构建 static/PIE/dynamic 线程/信号/TTY 探针、故意缺解释器 ELF、两个 TLS DSO 和实际
解释器，initramfs 打包至 `/bin`/`/lib`。trace-compat 分别记录三种 M9 配置及 M8；同架构 exec
子进程可能离开 QEMU-user，记录说明该边界。`M9_HOST` 标识 Linux 比较中允许 W+X 的策略。
QEMU-user 8.2.2 在故意 malformed sigreturn 样本中 abort，仅该宿主模拟用例标记不可用；
原生 Linux/系统 QEMU 独立执行，guest gate 始终要求正确 signal 结果。
verify/test-compat 要求三种 runtime 成功、精确 frame/heap/task/FD 清理、真实耗尽回滚和
缺库/解释器错误；terminal-test 通过 UART 运行动态 musl 并给可中断 read 发送真实 Ctrl+C。
持久化仍保留原受控保存/关机/重启及设备错误要求，见 [M9 证据](../validation/M9.md)。
多镜像命令仅构建一次用户态，保存 SHA-256 快照，每次复用前重验 app/runtime/archive；
改变/缺失立即失败，独立调用仍正常重建，避免反复 BusyBox 构建又接受陈旧产物。

## M10 受控网络和软件包

额外需要 OpenSSL、Python 3 标准库、readelf；apps 获取精确 Mbed TLS 2.28.10 提交，
Cargo.lock 固定 smoltcp。须安装 static/shared musl 输入，缺共享 libc 会在错误 TLS DSO
打包前失败，见 [M9](../milestones/M9_RUNTIME.md)。

```sh
cargo xtask network-test
cargo xtask package-test
cargo xtask run --network --disk build/disks/work.ext2
```

network-test 使用宿主 loopback 18080–18082；package-test 的 Python HTTPS peer 使用
18083/18085，18084/18086 留作未绑定负例。冲突明确失败，不修改宿主网络。
依据 watchdog、syscall、真实 X.509 flags 和 clean e2fsck 判定；日志为 `build/logs` 下
`network.*`/`packages-*.serial.log`。CA 私钥只留在忽略的 `build/compat`，
联网前读 [M10](../milestones/M10_NETWORK_PACKAGES.md)。

## M11 离线系统内 C/C++

`cargo xtask toolchain-build` 从锁定源码构建 GCC/G++、binutils、make、musl/CRT/C++ sysroot，
额外需 Python 3.12+、GCC/G++、make、m4、bison、flex、texinfo。
`ANOVA_BUILD_JOBS=1..8` 控制并行，默认 6；`toolchain-image` 独立验证/打包，`toolchain-test`
执行真实 UART 编辑/构建/运行/重启。

```sh
cargo xtask root-image --linux build/disks/devel.ext2
cargo xtask run --toolchain --disk build/disks/devel.ext2
```

正常关机保留源码/ELF。配置为 1 GiB、单 CPU、只读 `/tc` 与 Linux personality 数据盘；
普通 run 仍为小镜像。编辑命令/能力/哈希/排除范围见 [M11](../milestones/M11_TOOLCHAIN.md)。

## M12 离线系统内 Rust/Cargo

`rust-build` 验证 M11 并准备锁定官方 musl Rust 1.90.0 二进制、配套 std/rust-lld、itoa vendor。
`rust-image` 独立验证打包 `build/images/anova-rust.iso`；`run --rust` 用 3 GiB。
`--rust`/`--toolchain` 互斥，保留工作使用显式 Linux 盘并 guest shutdown：

```sh
cargo xtask root-image --linux build/disks/rust-devel.ext2
cargo xtask run --rust --disk build/disks/rust-devel.ext2
cargo xtask rust-cross-test
cargo xtask rust-runtime-test
cargo xtask rust-test
```

三 gate 分离宿主交叉构建、真实编译器启动、UART 编辑/guest 编译/运行/重启。
完整 gate 检查 std、过程宏 `.so`、frozen vendor Cargo、build.rs、C FFI、freshness/修改、真实
parser 失败、持久源码/ELF 哈希、e2fsck；保留全部 M9/M10/M11 回归。
来源和边界见 [M12 Rust](../milestones/M12_RUST.md)、[M12 证据](../validation/M12.md)。

## M12 可选在线 Cargo

普通 cargo 默认离线，cargo-online 使用同一官方二进制和持久 Cargo home：

```sh
cargo xtask rust-image
cargo xtask root-image --linux build/disks/rust-online.ext2
cargo xtask run --rust --network --disk build/disks/rust-online.ext2
```

在 `/persist` 项目执行 `cargo-online build`、`cargo-online build --locked`；无 NIC 的独立
重启可用 `cargo-online build --offline --frozen --target-dir rebuilt` 从缓存重编译，须正常关机。
`rust-online-test` 提供确定性 HTTPS sparse registry/Git smart-HTTP，检查严格证书/传输失败、
guest 编译、FS 完整性和全新离线重编译；需 Python/OpenSSL/Git 及既有工具。
`rust-public-test` 独立下载固定 crates.io/GitHub，不替换来源；可选 `ANOVA_CARGO_TEST_PROXY`/
`ANOVA_CARGO_TEST_CA` 只描述可达 HTTP 代理/公开 PEM，凭证私钥不能打包。
CI 保留确定性 gate，公网 gate 依赖外部可用性；配置见 [M12 网络](../milestones/M12_NETWORK.md)，
实际结果见 [M12 证据](../validation/M12.md)。

## M13 应用与诊断

[M13](../milestones/M13_SDK.md)提供 create/build/pack/boot/install/upgrade、native/Linux 盘策略、
稳定错误和符号化。已实现 `sdk`、`app-new`、`app-build`、`app-pack`、`app-image`、`app-run`、
`symbolize`、`sdk-test`、`app-test`、`package-v2-test`、`diagnostics-test`。
需 GCC/G++、binutils 的 readelf/strip/addr2line；源码模板保留 debug，紧凑包 payload 哈希独立。
内核资源日志为全局计数，不是进程计量；四项新 gate 与 M0–M12 回归共同保留，CI 单独记录。

## M14.1–M14.2 软件显示与输入

```sh
cargo xtask graphics-image
cargo xtask graphics-test
cargo xtask input-test
cargo xtask run --graphics
```

graphics feature 在 `build/images/anova-graphics.iso` 绘制 CPU 图案，普通串口/编译器镜像保持
独立。交互需 GTK，COM1 仍连接标准输入输出；该 graphics 配置仅用于普通恢复镜像。
headless graphics-test 用 standard VGA/QMP screendump 对比全部像素，无 VGA 仍须串口恢复。
此 M14.1 镜像不提供后续 M14.4 的文字/图形终端，见 [M14 设计](../milestones/M14_GUI.md)、
[M14.1 证据](../validation/M14.1.md)。

同一配置初始化 QEMU i8042 scan-code set 1 键盘/ID-0 三键鼠标。scheduler 每轮最多 64 字节/
64 队列事件，IRQ 仍屏蔽。物理输入只到诊断消费者，不自动成为 shell 文本。
游标固定 7×9 保存/恢复、四边裁剪，无堆分配；首次 pointer 事件才出现，以保持启动参考图。
input-test 构建 `build/images/anova-input.iso`（graphics,input-test），每项 watchdog 60 秒，
覆盖 standard VGA、`-vga none`、`-machine i8042=off`。QMP 注入有序键/重复/扩展/修饰键、
指针及三按钮；比较中心/四角全部 480,000 像素与恢复背景，检查溢出、畸形输入、消费者
断开/重连、独立 PM-timer 半序列超时、真实端口禁用/重初始化。每次启动要求 COM1 恢复和
ACPI 正常关机。`build/input/` 保存 serial/QMP/QEMU/result/PPM/SHA-256，三启动本地通过，
见 [M14.2](../validation/M14.2.md)。CI 保留该目录，但远端执行独立；不证明物理热插拔、USB、
IRQ、实机或此配置中的 GUI 路由。保留 graphics/input/kernel feature 和旧 gate。

## M14.3 原生窗口合成

```sh
cargo xtask gui-image
cargo xtask gui-test
cargo xtask run --gui
```

gui-image 为 `build/images/anova-gui.iso`（graphics,gui）。COM1 输入 `gui-test` 启动独立
合成器/两个 native client；点击焦点、标题拖移、右下角缩放，红窗口 X 故障，F12 故障/重启
合成器，重启后 F11 结束返回 shell。交互 GTK 与 headless gate 分开。
gui-test 生成 `build/images/anova-gui-test.iso`
（graphics,gui,gui-test）；三次启动覆盖 standard VGA/i8042、无 VGA、无 i8042。
仅测试镜像真实耗尽堆并验证连接回滚/复用；QMP 驱动窗口和两类隔离故障，八张截图全像素
对照独立宿主参考，每次要求串口恢复/关机。结果/哈希/serial/QMP/画面位于 `build/gui/`，
CI 归档与远端通过分开。私有复制像素、每客户端一个有界窗口/信箱，不导出设备映射；
内部 syscall transport 与 native v1、M14.4 C ABI 分离。见 [合成器](../milestones/M14_COMPOSITOR.md)、
[M14.3](../validation/M14.3.md)，M14.4/M14.5 各有独立验收。

## M14.4 GUI runtime 与三语言 SDK

独立 `anova.gui.v1` C ABI 由 Rust runtime 实现文字、布局、按钮、文本框、poll 和私有剪贴板；
生成 C、move-only C++ RAII、安全 Rust 共用语义，沿用 M14.3 隔离。
不增加 Linux GUI/native std，见 [runtime](../milestones/M14_RUNTIME.md)、[SDK](../../../sdk/gui/README.zh-CN.md)。

```sh
cargo xtask gui-sdk
cargo xtask gui-sdk-image
cargo xtask gui-sdk-test
cargo xtask gui-sdk-replay # Recheck retained outputs after a successful build gate
cargo xtask root-image build/disks/gui-dev.ext2
cargo xtask run --gui-sdk --disk build/disks/gui-dev.ext2
```

源码发行位于 `build/sdk/anova-gui-sdk-1.0.0`，独立构建前先复制，避免 Cargo 输出污染不可变
release。镜像需 M11/M12，3 GiB/单 BSP/VGA/轮询 PS/2；交互 GTK、headless QMP 分开。
使用 `.anova-abi` 为 `anova.native.v1` 的 native 盘，编译器仍显式为 Linux personality。
在 guest：

```sh
cd /persist
cp /gui/templates/main.c main.c
gui-build c
gui-run /persist/gui-c
```

物理 `a`、按钮、`q` 完成 demo，F11 停合成器返回串口。C++/Rust 复制 main.cpp/main.rs，
运行 `gui-build cpp`/`gui-build rust`，执行 `/persist/gui-cpp`/`/persist/gui-rust`。
`gui-build note`/`gui-build terminal` 接受 note.rs/terminal.rs。图形终端经 GUI 前 helper 和
真实管道执行 `echo TEXT`/`pwd`，Enter 提交、空框 q 结束回收；没有 PTY/ANSI。
GCC/G++ 生成独立 freestanding object，guest rustc 构建 runtime rlib 并链接 native
startup/intrinsics/panic；输出 ABI 遵守 native 盘，无 runtime libc/C++ 异常/动态 std/宿主
预制客户端，编译失败保留旧 ELF。
replay 验证原成功 gate 的 ISO/源码/ELF 哈希，无重编译执行物理输入/scanout 并另记结果，
不能替代初次编译。完整 gate 用真实串口编辑器保存源码、guest 编译、物理输入/画面、真实
page fault、两项 wait 状态和跨关机/重启哈希。**镜像 gate 顺序运行**，并发写会使 build/apps
受检快照失效。宿主/QEMU/未测实机边界见 [M14.4](../validation/M14.4.md)。

## M14.5 有界硬件清屏/读回

```sh
cargo xtask gpu-test
cargo xtask gpu-fallback-test
cargo clippy --locked -p anova-kernel --target x86_64-unknown-none --features gpu -- -D warnings
cargo clippy --locked -p anova-kernel --target x86_64-unknown-none --features gpu-test -- -D warnings
```

两命令构建 `build/images/anova-gpu.iso`（graphics,gui,gpu-test）。完整 gate 需 GTK/OpenGL 和
实际认可硬件 renderer，保留 VGA 恢复，附第二块 virtio-gpu-gl-pci；真实 COM1 启动合成器，
比较离屏像素、注入丢门铃、CPU fallback 和 GPU 复用。fallback gate 无需 GUI/GL，覆盖
2D-only/无 GPU，相同用户接口。在具备环境的 WSLg 宿主，QEMU 子进程选 Gallium d3d12、
Wayland GTK；显式 GALLIUM_DRIVER/GDK_BACKEND 保留，`ANOVA_GPU_DISPLAY` 可选如 Linux 有
DRM render node 的 egl-headless。读取实际设备 capset renderer，拒绝软件/未知；外部 GL
探针或 `/dev/dxg` 存在不算硬件验收。
`build/gpu/` 保存启动结果、命令、ELF/ISO 哈希、宿主图形包版本、serial/QMP 和完整 800×600
PPM 比较。完整/无界面结果分开；gate 顺序运行。普通 CI 只运行 fallback/feature 检查，
硬件需支持宿主显式运行。所有权/延迟/GPU 绘制与 CPU 显示边界见
[M14 GPU](../milestones/M14_GPU.md)、[M14.5](../validation/M14.5.md)。

## M15 受控源码重建

准备 M11 后，`cargo xtask bootstrap-prepare` 创建纯 bzip2 1.0.8 源码盘与测量 ISO，
`bootstrap-test` 自建新盘验证容量、guest 编译、重启/拒绝恢复。保留输出的盘并正常关机。
`build/bootstrap/prepared.json`、`build/logs/bootstrap.result.json` 保留输入/种子/源码/输出哈希
和采样，逐启动日志前缀为 bootstrap-。前置/测量限制见 [M15 配置](../milestones/M15_BOOTSTRAP.md)，
执行范围见 [M15.1/M15.2](../validation/M15.1-M15.2.md)。

### GCC 重建可行性

toolchain-build 后运行 `cargo xtask bootstrap-gcc-test`，验证七份源码缓存，独立工作盘，
C++11 种子、实际缺依赖、选定 configure 入口拒绝、容量恢复和重启。
`python3 ports/bootstrap/test_gcc_probe.py` 测拒绝，`python3 ports/bootstrap/gcc_probe.py --verify`
只读核查准备库存。成功评估可报告阻塞，不产生 GCC；结果在
`build/logs/bootstrap-gcc.result.json`，日志前缀 bootstrap-gcc-，嵌入源码/种子/镜像身份。
见 [M15 GCC](../milestones/M15_GCC.md)、[M15.3](../validation/M15.3.md)。

### Rust/LLVM/Cargo 重建可行性

toolchain-build、rust-build 后运行 `cargo xtask bootstrap-rust-test`。独立清点锁定官方源码
各组件，两次 q35/TCG 启动验证 Rust std/C++17 种子、缺工具 exec、隔离离线依赖拒绝和重启
哈希；不重建编译器/Cargo。`python3 ports/bootstrap/test_rust_probe.py` 检查 archive/cache 拒绝，
`python3 ports/bootstrap/rust_probe.py --verify` 只读核查发布。
结果在 `build/logs/bootstrap-rust.result.json`，嵌入 `build/bootstrap-rust/prepared.json`、
源码审计、精确种子/镜像和 bootstrap-rust- 日志；继承 M12 与上游规定 stage0 的区别见
[M15 Rust](../milestones/M15_RUST.md)、[M15.4](../validation/M15.4.md)。

### 系统内内核重建

锁定 M12 后运行：

```sh
python3 ports/bootstrap/test_kernel_prepare.py
cargo xtask bootstrap-kernel-test
```

准备精确内核源码、离线 registry 和继承裸机库，执行实际 guest Cargo/rustc/rust-lld，
保留 ELF；宿主打包而不重编内核，提取 ISO 比较字节，验证启动、编译失败保留和恢复重启。
结果 `build/logs/bootstrap-kernel.result.json`，每会话日志前缀 bootstrap-kernel-，清单位于
`build/bootstrap-kernel/inputs.json`、`prepared.json`。顺序运行，见
[M15 内核](../milestones/M15_KERNEL.md)：持久文件 4 MiB、tmpfs/cache 1 MiB，完整 guest
镜像生成仍独立。

### 重复干净构建

`cargo xtask bootstrap-repeat-test` 顺序运行 bzip2/内核各两次独立新盘 gate，验证初始空/
纯源码目录，逐轮保存至独立 `build/bootstrap-repeat/` 目录，对比输入/种子/配方身份及完整
输出字节；每轮均包含功能、编译拒绝、重启、FS 检查。
聚合 `build/logs/bootstrap-repeat.result.json`，不匹配保留 comparison.json 并失败。
独占运行镜像 gate；产物/元数据差异/自举边界见 [M15 重复](../milestones/M15_REPEAT.md)、
[M15.6](../validation/M15.6.md)。

## 文档维护

接口、命令、限制、状态或下一步变化时，同批更新双语 README 和对应 docs/en、docs/zh-CN。
历史证据保留原日期/范围；本地、远端 CI、实机结果分开记录。
执行 `python3 scripts/check_docs.py`、`cargo xtask check-files`、`git diff --check`。
脚本验证页面对应、语言导航、本地文件/标题链接，语义一致性仍需人工审查。

## M16 文件系统基础

`cargo xtask foundation-test` 构建普通原生镜像，在 `build/foundation/` 下新建受控 ext4
测试盘。四次真实 TCG 启动验证可写/只读设备上的只读访问、10,001 项目录、20 MiB 普通
文件、200 MiB 稀疏文件、盘上原生执行、正常重启、未知特性/需重放镜像拒绝及串口恢复。
每次正向启动限时 120 秒，负向启动沿用 60 秒门禁。保留准确 ISO/initramfs、原始/拒绝盘、
哈希/result JSON 和 `build/logs/foundation-*.serial.log`；正常停止盘必须通过 `e2fsck -fn`。
`test-host` 包含独立 ext4 镜像与 VFS 缓存压力测试，CI 还执行
`python3 ports/gcc/test_fetch.py`，见 [M16 证据](../validation/M16.md)。

编译器输入在 musl.cc 传输失败后回退到锁定的官方 more.musl.cc 归档，两者使用原有摘要。
可选 `ANOVA_SOURCE_CACHE=/absolute/directory` 按锁定本地文件名供应归档（包括
`bootstrap.tgz`）；坏缓存或符号链接直接失败，不绕过检查。CI 仅缓存受检源码归档，
不缓存生成的编译器产物。旧 ext2 镜像仍为默认可写路线；本只读门禁未验收 ext4 写入、
JBD2 恢复或迁移/构建期间的前台响应。


## M16.4 显式启用 ext4 可写

```sh
cargo xtask ext4-image --linux build/disks/work.ext4
cargo xtask run --ext4-write --toolchain --disk build/disks/work.ext4
cargo xtask foundation-write-test
```

新建的 8 MiB 镜像使用锁定的无日志 extent 配置；原生程序省略 `--linux` 与 `--toolchain`。
可写启动必须明确指定磁盘；普通启动仍将 ext4 挂为只读，默认 ext2 恢复路线保留。
独立六次启动的写入门禁验证文件/目录语义、真实 guest GCC/make、原生 OOM、ENOSPC、
重启、宿主 e2fsck/哈希及真实 virtio 读/写/flush 错误；完整契约和保留证据见
[M16.4](../validation/M16.4.md)。此历史门禁覆盖无日志 write-v1；以下独立命令验收 JBD2 与可选迁移。

## M16.5/M16.6 日志与新工作盘

```sh
cargo xtask ext4-journal-image --linux build/disks/new-work.ext4
cargo xtask run --ext4-write --toolchain --disk build/disks/new-work.ext4
cargo xtask ext4-migrate build/disks/old.ext2 build/disks/migrated.ext4
cargo xtask foundation-journal-test
cargo xtask foundation-migrate-test
```

64 MiB/8 MiB 日志的新配置保持显式启用；两个创建/迁移命令都要求新目标。迁移只读打开已停止/
干净的 ext2 源盘，在新盘旁保存准确清单。JBD2 使用单一同步 checksum-v3 数据/元数据事务、
审计后重放及持久孤儿回收。新门禁保留 write/flush/tear 故障、独立 e2fsck 重放、真实 guest
bzip2、中断/重启保留和宿主测量的前台 UART 预算。见 [M16.5](../validation/M16.5.md)、
[M16.6](../validation/M16.6.md)。默认 ext2、现有软件限额、更广 M16/远端 CI 和 M17/M18 分别处理。

## M16 内核容量结项

`cargo xtask foundation-capacity-test` 使用新建 64 MiB JBD2 盘与继承 Rust 种子，
将真实堆/VFS/FD/任务/磁盘耗尽与干净 guest 内核构建分开，并验证精确保留 ELF 的
启动/拒绝/恢复。预算、采样和证据契约见 [M16 容量](../validation/M16_CAPACITY.md)。
按所有者要求，Actions 暂时仅由 `main` 推送触发；关闭 PR、手动及其他分支入口。

本地 `e2db30f` 执行的四次会话均通过。正常构建实测峰值为 9,494,480 堆字节、
1,564 个 VFS 槽、14 个任务、每进程 16 个 FD 和 6,072 个磁盘块；此前独立压力
会话真实达到上限并验证复用。将这些数字用于其他配方前，应阅读容量记录中的
物理页采样限制、精确输入闭包与完整保留日志。

## M17.1 已验收桌面配置

`cargo xtask desktop-build` 构建原生监督器及宿主构建的既有 C/C++/Rust 客户端，并显式准入一个小型 Linux personality 边界探针，不下载编译器种子。`cargo xtask desktop-image` 生成 `build/images/anova-desktop.iso`，`cargo xtask run --desktop [--disk build/disks/work.ext4]` 启动桌面及独立 COM1 shell。先聚焦启动器，使用 `1`/`2`/`3` 启动或停止、`r` 替换会话、`q` 退出。

普通桌面在键盘和鼠标均不可用时仍显示窗口。可在 COM1 执行 `cat /boot.log` 查看启动记录。在可写 virtio 工作盘上执行一次 `mkdir /persist/logs`，从下次启动起即可保留副本。 无盘或只读启动时，快照保留在内存。桌面内核保存从入口到 init 尝试挂载工作盘期间最后 32 KiB 的常规内核消息。日志目录不存在时跳过写盘。每次成功保存占用 `boot-1.log` 至 `boot-4.log` 的首个空位；移出或删除旧文件后即可复用。写入中断遗留的 `boot.tmp` 会阻止发布新日志，可检查后移走或删除。致命异常及此后的 GUI 日志仍输出到 COM1。USB 专用桌面镜像现可在无输入时自动显示 USB 启动详情。

`cargo xtask desktop-test` 通过仅回环 TCP QMP 执行六次无窗口 QEMU 启动，验证实际物理输入/故障/重启、任务/FD 压力、精确保存内容、普通 ext4 重启、ext2 及缺设备回退。证据位于 `build/desktop-test/`，`desktop-test.result.txt` 报告整体结果，失败不会被掩盖。显式 `desktop test` 会话（专用测试 ISO 自动选择）启用启动器 `f`/`b` 原始客户端探针和 F12 合成器 UD2，不属于普通桌面快捷键。选定的 5 秒操作/UART 预算及原资源限额已本地通过。实测边界和保留记录见 [M17.1](../validation/M17.1.md)。此项保留 M17.1 配置；另行验收的 M17.2 终端见下文。

## M17.2 真实 PTY 终端

桌面归档现在还构建并准入原生终端及单独固定版本、启用前台作业控制的 ash。分发时保留生成的 `busybox-terminal-1.36.1-source.tar.gz` 源码包。聚焦启动器按 `t`；F4 关闭，F5 重开 shell，Shift-PgUp/PgDn 查看历史。终端替换第三个 GUI 客户端，保持四窗口。`run --desktop` 提供 shell；`terminal-image --toolchain` 或 `run --desktop --toolchain --disk build/disks/pty-work.ext4` 加入已验证的 M11 工具。用 `ext4-journal-image --linux` 显式创建该工作盘；不可变 personality 标记继续决定可执行准入。

`cargo xtask desktop-pty-test` 需要完成源码构建的 M11 安装树，执行实际图形 C 编译及 PTY 故障/重启检查；`--without-toolchain` 仅运行较小终端/运行时门禁，不能代替编译器验收。结果、UART/TCP-QMP、真实 PPM 和停盘精确转储位于 `build/desktop-pty-test/`。原 `terminal-test` 仍为独立 UART 门禁。详见 [PTY 契约](../milestones/M17_PTY.md)及 [M17.2 证据](../validation/M17.2.md)。M17.3 有界文件/编辑器及真实 GUI 存储故障已本地验收；M17.5 仍需完整三语言图形开发流程和编译负载响应验收。

## 最小图形源码编辑

显式桌面镜像包含 Files；聚焦启动器按 `f`，浏览或打开 `/persist` 路径，编辑后
按 F5/Ctrl+S 保存。图形 PTY（`t`）从同一个挂载 VFS 读取完全相同的路径。
需要执行编译产物时，创建全新 Linux personality 工作盘。边界、未保存/覆盖
确认及恢复副本操作见 [M17 文件](../milestones/M17_FILES.md)。

```sh
cargo xtask desktop-image
cargo xtask ext4-journal-image --linux build/disks/editor-work.ext4
cargo xtask run --desktop --disk build/disks/editor-work.ext4
cargo xtask desktop-files-test
cargo xtask desktop-files-fault-test
# 单独复现一个故障用例。
cargo xtask desktop-files-fault-test --case postpublish-fsync
```

`cargo xtask test-host` 包含无分配编辑器故障矩阵。仅 main 推送的 workflow 保留
现有桌面/PTY 门禁，再运行新文件/编辑器门禁，没有新增功能分支或手动触发。
实际本地检查及有界真实 GUI 存储故障验收见 [M17.3](../validation/M17.3.md)。

`desktop-files-fault-test` 是独立的端到端存储入口，在 `build/disks/` 准备独立
普通镜像，真实分配 ext4 inode/块以形成压力，并在挂载后通过 QMP 配置 blkdebug
写入/flush 故障。客体仍使用普通图形编辑器、VFS、ext4/JBD2 及 virtio-blk 路径。
`build/desktop-files-fault-test/latest.txt` 指向按时间戳保留的运行目录，各用例保留
夹具脚本/计数、UART/QMP、真实截图、原始失败磁盘、恢复策略及精确文件转储/哈希。
失败尝试保留为 `result=Err`；只有实际运行成功的结果才代表验收。用例列表和
实际结果见 [M17.3 验证](../validation/M17.3.md)。

## 受控构建诊断

使用 M11 工具配置与 Linux 工作盘，聚焦启动器按 `b`，再按 `g`，通过固定受控
GCC 配方编译已保存的 `/persist/build.c`。界面显示命令、准确任务身份、生命周期、
合并 stdout/stderr、真实退出 reason/code 和发布错误。`[`/`]` 选择四条 8 KiB
记录之一，PgUp/PgDn 滚动，Esc 返回。成功产物为 `/persist/build-app`，正常关机前
另行同步。已有临时文件必须检查，不会直接截断。缺少编译器或资源限额均显示为
启动失败；释放对应容量后重试。

`cargo xtask desktop-build-test` 执行真实 Files/GCC/PTY 修复闭环及独立准入 Linux
故障输出镜像，保持 5 秒交互、35 秒构建和 500 ms 编译观察界限。带时间戳证据位于
`build/desktop-build-test/`；`latest.txt` 指向本轮，`result.txt` 保留成功或失败。
断言包括真实显示、旧产物精确字节、重启保留、真实 SIGILL、长输出截断、共享
PTY/任务/FD 耗尽、用户复制保留、进程族清理和旧身份拒绝。见 [M17.4 契约](../milestones/M17_BUILD.md)
及[验证](../validation/M17.4.md)。仅 main 推送触发的工具链任务加入本门禁；CI 配置
不等于已执行的远端验收。保留所有原有桌面、PTY、文件和存储故障门禁。

## 桌面监控和固定编译配方

在启动器按 `m` 打开资源、任务和服务页。`cargo xtask desktop-monitor-test`
在 JBD2 与 ext2 上检查任务身份、实际资源计数及 Files 和 PTY 恢复。
执行 `cargo xtask rust-build` 后，`cargo xtask run --desktop --rust --disk build/disks/development.ext4`
加入 GCC 和 Rust 工具。桌面流程门禁保存每轮 UART、TCP-QMP、精确产物和实际画面。
详见[工作流程](../milestones/M17_WORKFLOW.md)与[验收](../validation/M17.5.md)。

## M18 GCC 第一阶段检查

使用 `cargo xtask toolchain-build` 准备受检 M11 工具，再从仓库根目录运行
`cargo xtask m18-gcc-test`。镜像/工作盘门禁共享构建输出，应顺序执行。门禁准备 BusyBox 和
锁定的算术开发输入，在新建 ext4 盘上放入选定的 C/C++ 发行源码，运行原始上游 configure 和
`all-gcc`。`--entry` 单独执行缺源和递归入口诊断。每轮的源码清单、日志和工作盘保留在
`build/m18-gcc-*`。预算和解释见 [M18](../milestones/M18_BOOTSTRAP.md)。
M15 的 `bootstrap-gcc-test`、`bootstrap-rust-test`、`bootstrap-kernel-test`
及 `bootstrap-repeat-test` 继续遵守原契约。

## M18 指定 Rust 引导工具

完成基础 fetch 和 doctor 检查后，在仓库根目录依次运行 `python3 ports/bootstrap/test_m18_stage0.py`
和 `cargo xtask m18-stage0-test`。各镜像测试串行执行。首次获取 Rust 发行源码、指定的三个 musl
归档、M11 展开库输入与 GCC 许可证源码。复用缓存前重新校验。测试独立准备 sysroot，无需先完整
构建 M11 或 M12。一起保留 `build/m18-stage0/run-*/` 和对应的 `build/logs/m18-stage0-*`。
离线依赖与限制见 [M18 配置](../milestones/M18_BOOTSTRAP.md)。

另可在安装 musl 的 Linux x86_64 宿主运行 `python3 ports/bootstrap/m18_cargo_tree.py`。
在归档缓存之外预留约 3 GiB 临时空间。脚本使用 stage0 `cargo tree` 离线解析默认和 `all-static`
配置的普通依赖及构建依赖。`build/m18-stage0/cargo-tree.json` 记录所选包、合并的特性和完整
registry 包目录大小。此命令不编译 Cargo。

`python3 ports/bootstrap/m18_cargo_tree.py --build-subset` 使用指定的 musl stage0 和原始 Cargo 工作区锁文件，结果写入 `build/m18-stage0/cargo-subset.json`。

## M18.2 guest 开发命令

以下配方均为实验性实现，尚未运行。各镜像任务按顺序执行，保留每次运行目录。
各组件范围见[构建约定](../milestones/M18_BOOTSTRAP.md)。

### Cargo 平台库

在安装 musl 的 Linux x86_64 宿主完成与 stage0 配置相同的基础准备后，运行
`cargo xtask m18-platform`。宿主使用指定 Cargo 离线生成缩小的锁文件。guest 运行
serde 构建脚本，构建 `cargo-platform`，链接并执行调用程序。第二次启动后，guest
复用保留的库重新链接调用程序。此配置使用一块全新 64 MiB JBD2 ext4 盘、3 GiB 内存、
单 CPU 和一个构建作业，每次启动限时 1,800 秒，首次链接调用程序时 COM1 响应上限为 5 秒。

保留 `build/m18-stage0/run-N/` 和对应的 `build/logs/m18-stage0-N-platform-*` 日志。
运行目录存放准备好的镜像、工作盘和输入说明。重新链接后，配方导出两个库、`probe`、
`relinked` 和 `result.json`。

### 组件源码构建

先运行一次 `cargo xtask toolchain-build` 准备 M11 的 `/tc`。每次准备选择一个组件。
宿主需安装锁定的镜像工具、e2fsprogs 1.47.0、Python、musl-gcc 和 GNU coreutils。
LLVM 配置还需要 CMake 和 Ninja，准备 OpenSSL 需要 Perl 和 GNU make。
先按[配置表](../milestones/M18_BOOTSTRAP.md)选择磁盘容量和会话时限。

| `cargo xtask m18-build prepare` 的参数 | 构建目标 |
| --- | --- |
| `gcc` | GCC/G++ stage1 到 stage3，含 C/C++ 示例 |
| `bootstrap` | Rust 引导程序 |
| `std` | 使用指定编译器构建 Linux-musl 标准库 |
| `backend` | X86 LLVM 库、TableGen、`llc`、`llvm-config` 和 LLD |
| `rustc` | 后端、引导程序、stage0 标准库和两代编译器及配套标准库 |
| `cargo` | 使用 1.89.0 种子及原生库构建 Cargo |
| `toolchain` | 完成 rustc 构建后再用 stage2 构建 Cargo |

例如，`cargo xtask m18-build prepare bootstrap` 在 `build/m18-build/run-N/` 生成输入、
`work.ext4`、`anova-m18-build.iso` 和 `prepared.json`。用实际目录名替换运行和构建编号。

- `cargo xtask m18-build run run-N` 从初始盘独立副本开始构建。
- `cargo xtask m18-build run run-N attempt-M` 复制已停机的构建盘并接续原工作，保留先前的盘及日志。
- `cargo xtask m18-build repeat run-N` 分别启动两轮干净构建，并比较发布文件。
  `cargo xtask m18-build compare run-N attempt-A attempt-B` 比较两轮已有的干净构建，
  将所有差异保存到 `compare-N.json`。
- `cargo xtask m18-build recover run-N attempt-M` 复制成功盘，中断发布并保留
  `work.interrupted.ext4` 及其 SHA-256。第二次启动使用 `work.ext4` 接续复制并运行保留的工具。

保留 `attempt-M/attempt.json`、工作盘、成功时的 `outputs/artifacts.json` 及对应的
`build/logs/` 文件。为每份副本及导出产物预留空间。仅该镜像使用 64 MiB 内核堆、
32,768 个 VFS 槽、4,096 个归档条目和最多 262,144 个 inode 的日志型 ext4 审计。
Linux exec 每个向量限制为 64 KiB、512 项，启动块限制为 144 KiB。
guest 产物路径和宿主准备范围见[工具链](TOOLCHAINS.md)。

源码选择器顺序读取已校验的压缩归档，并释放已处理成员的元数据；仍拒绝被选中的链接、
不安全路径、重复输出和超过声明大小的文件。公共磁盘会话监控仅扫描新增 UART 字节及可能
被分片截断的标记尾部，仍要求完整状态行并保留完整诊断日志。见[宿主回归与测量](../validation/M18.4.md#宿主工具优化2027-01-01)。

普通续建要求已停止的尝试具有完整 `attempt.json`，且工作盘摘要匹配。新尝试还会在启动前
保存不可变的 `attempt.start.json`，并逐会话保存 `attempt.progress.json`。请将这些文件和
`attempt.lock` 与工作盘一并保留。宿主运行器和 QEMU 共用操作系统文件锁，直到该尝试结束且 QEMU 退出。

宿主在最终记录发布前终止时，运行：

```sh
cargo xtask m18-build checkpoint run-N attempt-M
cargo xtask m18-build run run-N attempt-NEW
```

第二条命令使用 `checkpoint` 输出的新尝试编号。检查点命令拒绝仍活跃的尝试、变化的工作区身份、
已完成的尝试，以及没有启动记录的旧尝试。它复制原盘，仅在独立副本上重放 ext4 日志，并要求
只读文件系统检查通过。原盘和日志保持原样。新记录保留前后摘要及文件系统诊断；就绪检查点可
续建，但仍是中断且未验收的结果，不能作为成功比较或恢复测试的基线。失败检查点保留且不能续建。
复制或文件系统检查中途再次中断的检查点也不能接续，应对最初的中断构建重新运行 `checkpoint`。
该流程针对宿主进程中断，不代表任意宿主存储故障或 guest 编译器恢复均已验收。

新建 GCC 工作区还生成 `gcc-inputs.sha256`。guest 在复用阶段前一次性检查全部选中源码和
算术库输入，包括两个 JSON 清单，并将校验列表身份纳入每阶段输入。文件缺失或变化时拒绝尝试，
保留先前产物。需重新 prepare 才启用此检查；已有准备镜像保留原脚本和身份。

### 组件发布恢复

`cargo xtask m18-llvm-test`、`cargo xtask m18-stage0-test` 和 `cargo xtask m18-platform`
可追加 `--recovery`，各用两块独立工作盘，每盘启动三次。保留 `work.built.ext4`、
`work.interrupted.ext4`、`work.interrupt.json` 及最终盘。新增的一次启动在原有重新链接前
中断发布并检查失败处理。不带参数时保留各自原有的启动次数。

## M18 独立 LLVM 库和 guest 光盘镜像

`cargo xtask m18-llvm-test` 使用 M11 工具及校验锁定的 Rust 发行源码，准备独立
`LLVMDemangle` 源码并检查 guest 构建的归档及链接后可执行文件。精确依赖与产物范围见
[M18.2](../validation/M18.2.md)。

`cargo xtask m18-image-test REPORT GUEST_ELF` 使用保留的 M16 容量报告和对应受检 guest
内核。新的本地容量运行写出 `build/logs/foundation-capacity.result.json` 和对应的
`build/foundation/capacity-*/guest-kernel.elf`，应保留相互匹配的报告及 ELF。
镜像门禁导出 guest 生成的 ISO，并验证提取字节、真实启动和恢复，最终打包在 guest 中完成。
已验收的源码/种子身份及保留路径见 [M18.3](../validation/M18.3.md)。

## USB 键鼠

可选 USB 驱动通过现有桌面提供 Boot/Report 键盘和相对鼠标输入。USB.6 已实现协作式根端口／Hub 插拔、按住状态释放、停止端点后的槽位／DMA 回收、有界端点恢复和一次控制器重启。USB2 Hub 使用经检查的路由／TT 记录；总量仍限制为八个设备（含 Hub）。验证记录分别列明实际执行的 QEMU 门禁、仅宿主 TT 检查和待完成的实机覆盖。native/GUI 公共 ABI 保持冻结。SuperSpeed Hub、任意控制器故障及实机仍需独立验收。

使用 `cargo xtask run --desktop --usb [--toolchain | --rust] [--disk build/disks/work.ext4]` 启动可选 QEMU 会话，连接 xHCI 键鼠并保留 PS/2。`cargo xtask usb-image` 构建生产 USB 桌面 ISO；这些命令只写入仓库构建文件。

使用 `cargo xtask xhci-test` 检查带设备／空／无控制器、实际提交的 EP0 超时和真实 STALL；使用 `cargo xtask usb-input-test --boot`、`cargo xtask usb-input-test` 分别验证 USB-only、共存、全速 USB、PS/2-only 和无输入的独立会话。UART、QMP、scanout、精确 PTY 字节／状态和结果保存在 `build/usb-boot-test/`、`build/usb-input-test/` 及 `build/usb-input/`；重跑会保留旧尝试。桌面会话看门狗为 180 秒，按键／echo scanout 上限为五秒；控制器会话保留 90 秒。物理输入不转换为 COM1 文本。

[USB 里程碑](../milestones/USB_INPUT.md) · [验证与限制](../validation/USB_INPUT.md)

`cargo xtask xhci-packet-test` 使用未绑定的模型独立验证全速 EP0 `8 → 64` Evaluate Context，包含输出上下文回读及完整设备／配置描述符传输；该命令不接纳 USB 网络驱动。

`cargo xtask usb-hotplug-test` 新增空控制器启动后插入、每种拓扑十轮按住键拔除／重连、鼠标释放、
嵌套且可控供电的 USB2 Hub，以及正常关机后的精确 PTY 字节检查。`cargo xtask usb-recovery-test`
验证真实 EP0 STALL、复位、dequeue 更新和描述符重试，以及真实控制器 halt 后的一次重启，
并独立检查 UART 和恢复后的输入。结果与旧尝试保存在 `build/usb-hotplug-test/` 和
`build/usb-recovery-test/`。保留原有 USB Boot/Report、xHCI、PS/2 和桌面门禁。
两个新门禁仍使用 180 秒会话与五秒交互预算。QEMU 默认八端口 Hub 的供电位图描述符偏短；
有效拓扑使用 `usb-hub,ports=4,port-power=on`，解析器继续严格校验长度。

### 没有 COM1 或 PS/2 的 USB 测试机

运行 `cargo xtask usb-diagnostics-test`，构建并验证 `build/images/anova-usb-diagnostics.iso`。沿用原有测试介质写入这张新镜像，开机前将有线键鼠直接连接；若仍无输入，拍摄底部 `USB BOOT DIAGNOSTICS V1` 面板，并记录电脑型号和物理端口组。当前驱动只选择第一个 xHCI 控制器，不支持其他 USB 主控制器类型。每次只更换一组端口，并保持设备连接后重启。屏幕是启动快照，运行时故障仍需单独证据。错误标记和边界见 [USB 验证](../validation/USB_INPUT.md)。

遇到 `phase=pci reason=register-range`，请重建含能力映射修复的诊断镜像。首次对比保留相同
端口和固件设置。新面板记录 `USB:PCI` 厂商／设备 ID、`USB:REGS` 的字节单位 `ecp=`，以及
执行到相应阶段时的 `USB:HANDOFF` 和 `USB:APERTURE`。`USB:REG_RANGE` 标明拒绝的区间及
上限。失败照片应包括这些行和最终拒绝原因。此路径不需要 COM1 或 PS/2 输入。

Scratchpad 后续：控制器缓冲区上限由 32 提高至 512。独立持有的 4 KiB DMA 指针表避免与命令／事件环重叠；数量为零时不分配地址表。分配失败时通过所有权释放未发布缓冲区，已发布 DMA 继续遵循原有停止确认／隔离规则。启动日志记录实际数量、上限和原始 HCSPARAMS2。仅 QEMU 测试配置构建 0／33／512 个缓冲区，检查每个指针并拒绝 513；这验证分配与布局，不证明实机控制器消费正常。仍需实机复测，要求超过 512 个缓冲区的控制器仍不支持。
## 显式 USB 协议速度表（2026-11-25）

Intel 8086:A12F 实机后续已加入 USB2 低速／全速／高速及对称 SuperSpeed 5 Gb/s 的显式 PSI 表解析。八组共享映射及字节端口索引限制异步栈占用；Slot Context 使用控制器 ID，数据包／TT 逻辑使用 USB 速度类别。未支持速度按端口跳过；SuperSpeedPlus、非对称传输及非零 Slot Type 仍不支持。重建诊断 ISO 后进行实机复测，保留 USB:PROTOCOL／USB:PORT_SKIP 及最后的错误；详细范围与本地证据见 USB 验证记录。

2026-11-26，用户在此前照片中的 Intel 8086:a12f 机器测试速度表修复镜像（SHA-256 07b34f7cb0b7713e198bbe32e65bb5d329d6c6cefcf7017b844f570ab7a22cc7）后，反馈 USB 键盘／鼠标已正常。本配置的无输入阻塞据此关闭。这是用户报告的实机证据；其他控制器、实机 Hub／插拔／恢复压力、SuperSpeedPlus 及无限制 HID 仍需独立验证。CI 仍仅由 main 推送触发，不宣称远端 CI 通过。
