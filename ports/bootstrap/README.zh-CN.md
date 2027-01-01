<!-- Translate locked reconstruction recipes, compiler feasibility preparation and host/guest responsibilities. -->
# 有界 bzip2 重建

[English](README.md) | **简体中文**

配方从官方 bzip2 1.0.8 选择未修改的 C 源码、头文件、声明、上游 Makefile/手册及三对
样本/参考数据。`inputs.json` 固定 SHA-256 与 [Sourceware](https://sourceware.org/pub/bzip2/sha512.sum)
公布的 SHA-512。上游 `LICENSE` 保持原 bzip2 许可，不修改源码；自有 `Makefile.anova`
采用 Apache-2.0。

先运行 `python3 ports/bootstrap/prepare.py`，再加 `--verify` 检查完整源码清单。
准备步骤下载至 `build/bootstrap`，先验证两项校验和再读取成员，仅接受精确 archive 根下的
普通文件，从不运行编译器。文件哈希、机器职责、种子工具记录在 `inputs.json`、
`source/INPUTS.json`、`source/SOURCE.sha256`。已变更缓存会失败，不会静默替换。
排除可选大型 PostScript 手册及无关工具，保留 HTML 手册、许可及所有编译单元。

在独立准备的 Linux personality 工作盘中，于 guest 执行：

```sh
cd /persist/bootstrap
make -f Makefile.anova -j1
./bzip2 -1 -c sample1.ref > sample1.guest.bz2
./bzip2 -dc sample1.guest.bz2 > sample1.guest.ref
./bzip2 -t sample1.guest.bz2
./bzip2 -t invalid.bz2
make -f Makefile.anova failure
```

最后两条必须失败。`failure` 对 `rejected.c` 调用真实 guest 编译器，故意的 `#error` 必须保留
先前压缩器。正常目标直接链接八个 guest object，不重建 GCC/libc 或单独 libbz2 archive。
GCC launcher 使用 `/tc` sysroot 和静态非 PIE；`clean` 只删除声明的 object/压缩器产物。
验收在正常关机、重启后独立比较参考字节、压缩字节及保留工具/源码哈希。
本配方不证明任意上游 configure/Makefile 兼容或编译器自举。

## 编译器源码评估

`gcc_probe.py` 审计七份 M11 编译器依赖源码包，发布 [GCC gate](../../docs/zh-CN/milestones/M15_GCC.md)
需要的有界未修改输入。`rust_probe.py` 独立审计锁定官方 Rust 1.90.0 源码发行包的 LLVM fork、
Cargo、vendor；选定内容支持 [Rust/LLVM/Cargo gate](../../docs/zh-CN/milestones/M15_RUST.md)。
二者支持 `--verify` 只读核查生成源码缓存，拒绝变化或重定向输出，保留上游声明；
纯源码准备不运行上游构建脚本，不重建编译器组件。`test_gcc_probe.py`、`test_rust_probe.py`
检查完整性、archive 安全与发布拒绝。

自有 `rust-probe/` 测试继承的 guest Rust/C++ 种子、实际缺工具 exec 错误和隔离离线依赖失败。
成功应用保留并在重启后执行，与源码重建 LLVM/rustc/Cargo 分开。
各 gate 的生成结果记录精确产物身份和宿主参与。

## 系统内内核重建

`kernel_prepare.py` 保存自有内核/本地 crate 源码快照、隔离 Cargo 元数据、验证锁定离线
registry 图并准备继承的官方裸机目标库。`--verify` 为只读，拒绝陈旧/被修改发布；
`test_kernel_prepare.py` 检查 archive 安全、锁漂移、源码完整性和发布边界。

`kernel-build.c` 是宿主编译的配方/诊断程序，实际调用 guest Cargo/rustc/rust-lld，只发布
受检内核 ELF；捕获真实语法失败并保留旧内核。`cargo xtask bootstrap-kernel-test` 将保留
ELF 打包，宿主不重编内核；比较提取 ISO 字节，再验证真实启动身份和恢复。
种子/源码职责及限制见 [M15 内核](../../docs/zh-CN/milestones/M15_KERNEL.md)。

`cargo xtask foundation-capacity-test` 在新建 JBD2 ext4 工作盘上复用内核配方，
分开测量主动耗尽与干净构建，并保留精确内核的启动/失败恢复证据。预算和实际结果见
[M16 容量](../../docs/zh-CN/validation/M16_CAPACITY.md)。

本地 ext4 容量运行已在 `e2db30f` 通过压力恢复、干净内核构建、精确保留 ELF 打包、
真实语法拒绝及两次新内核启动。64 MiB 工作盘存放产物；只读源码与继承编译器仍位于
独立 initramfs 中。这不代表编译器重建或 guest 独立镜像自举。

## M18 GCC 第一阶段

`m18_gcc_source.py` 校验 GCC 归档锁，为全新工作盘准备精确的入口子集，或选定的第一阶段
C/C++ 源码及生成器输入。
`m18_arithmetic.py` 在宿主构建并清点锁定的 GMP/MPFR/MPC Linux-musl 开发文件。
`cargo xtask m18-gcc-test` 将这些输入、单独的宿主构建 BusyBox 引导配置及受检 M11 工具
结合。`--entry` 单独执行构建入口诊断。参阅 [M18](../../docs/zh-CN/milestones/M18_BOOTSTRAP.md)。
本地验收的检查点接续 guest 构建、应用检查及重启保留见 [M18.1 证据](../../docs/zh-CN/validation/M18.1.md)。

`image-build.c` 是在 guest 内运行的受检流式构建器。`m18-image-test REPORT GUEST_ELF`
门禁校验保留内核的来源，随后导出、提取和启动两份匹配的 guest UEFI/Limine 镜像。
独立压力及重启会话保留用户数据与旧 ISO。已验收输入及宿主继续承担的准备和检查见
[M18.3](../../docs/zh-CN/validation/M18.3.md)。

## M18 指定 Rust 引导工具与词法分析器

每次 `cargo xtask m18-stage0-test` 都在新目录调用 `m18_stage0.py`，校验源码锁、上游 stage0
文件、二进制归档及 GCC 展开库输入，并按发行和夹具锁文件校验三个 vendor 库。guest 用离线
Cargo 编译未修改的上游词法库和这些依赖。运行 `python3 ports/bootstrap/test_m18_stage0.py`
验证本地拒绝场景。参阅 [M18 配置](../../docs/zh-CN/milestones/M18_BOOTSTRAP.md)。

`python3 ports/bootstrap/m18_cargo_tree.py` 在有 musl 的 Linux x86_64 宿主分别解析 Cargo 默认
和 `all-static` 的普通及构建依赖图，校验所选 vendor 目录，写入 `build/m18-stage0/cargo-tree.json`。
该宿主包清单不代表 guest 已重建 Cargo。

`python3 ports/bootstrap/m18_cargo_tree.py --build-subset` 使用指定的 musl stage0 和原始 Cargo 工作区锁文件，结果写入 `build/m18-stage0/cargo-subset.json`。

## M18 实验性构建

`cargo xtask m18-platform` 单独构建 Cargo 平台库和 serde。大型配置先通过
`cargo xtask toolchain-build` 准备 M11，再运行 `cargo xtask m18-build prepare PROFILE`，
其中配置为 `gcc`、`bootstrap`、`std`、`cargo`、`backend`、`rustc` 或 `toolchain`。
使用输出的目录名执行 `cargo xtask m18-build run run-N [attempt-M]`。
请一并保留初始盘、源码清单、构建记录、日志和导出产物。

`m18_build.py` 准备所选源码及配方。`m18_gcc`、`m18_cargo`、`m18_backend` 和
`m18_compiler` 四个 Python 模块为各自的 guest shell 脚本提供输入。`m18_recover.sh`
在独立副本上触发失败并复用工具。预算、继承项和尚未执行的 `repeat`、`compare`、
`recover` 命令见[构建约定](../../docs/zh-CN/milestones/M18_BOOTSTRAP.md)。

新尝试在启动前持久化身份。宿主中断运行停止后，
`cargo xtask m18-build checkpoint RUN ATTEMPT` 创建供续建使用的独立受检盘副本，不会将构建
标为验收通过。请保留原盘、启动/进度记录、锁文件和日志。新建 GCC 工作区生成
`gcc-inputs.sha256`，在阶段复用前检查真实 guest 输入；旧工作区需重新准备以启用该检查。
`python3 ports/bootstrap/test_m18_gcc.py` 和 `python3 ports/bootstrap/test_m18_llvm.py`
验证输入变更、全新/缓存准备及源码准备发布失败时的保留行为。
