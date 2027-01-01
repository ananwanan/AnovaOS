<!-- Translate the independent M18 compiler, image-generation and repeat/recovery profiles. -->
# M18：编译器与启动镜像重建

[English](../../en/milestones/M18_BOOTSTRAP.md) | **简体中文**

从 `dev` 建立 `feat/m18-bootstrap` 开发分支，Pull Request 目标为 `dev`。M16 远端收尾
仍暂缓，GitHub Actions 仍仅由 `main` 推送触发。[路线图](../ROADMAP.md#m18有条件的自举)
分别跟踪各路线的退出条件。

## GCC 第一阶段

GCC 11.2.0 阶段在 AnovaOS x86_64 下使用显式 Linux-musl personality。上游 build、host、
target 参数均为 `x86_64-linux-musl`。C/C++ 阶段使用配套的 `/tc` musl 和 C++ sysroot，关闭
bootstrap 和 multilib，以单个 make 作业构建。新驱动和前端保存在独立工作区，实际编译、
链接并运行两种语言的程序后，才评估 stage2/stage3。
[原 M15 GCC 配置](M15_GCC.md)继续保留原工具及前置条件缺失的检查。

`cargo xtask m18-gcc-test` 执行第一阶段。`--entry` 诊断保留原有 12 文件配置子集和缺源边界。
两种配置均由宿主用原固定源码提交构建静态
BusyBox 1.36.1，准入 `/bootstrap`，保留单独的解析后配置、二进制摘要、许可证及对应源码
归档。夹具检查 `sed`、`awk`、`grep`、`expr`、`tr`、`sort` 和 `cmp` 的实际输出和状态，
以及 `mv` 替换后旧打开描述符仍能读取。ash 的内建 `printf` 处理 13,312 字节夹具操作数，
`install` 保留执行权限和精确字节，BusyBox `kill -0` 用于 COM1 响应检查中的活跃 configure
进程观测。Guest 经 ash 内联管道路径比较 heredoc 精确的 2,049 字节。夹具核验归档内的链接能解析，并通过 `ln` 记录源文件
缺失及运行时硬链接/符号链接创建不受支持。上游 configure 提供复制回退时，配置可采用此回退。

GMP 6.2.1、MPFR 4.1.0 和 MPC 1.2.1 使用[原源码锁](../../../ports/gcc/inputs.json)。
宿主准备 Linux-musl 静态库、头文件和许可证说明；guest 内实际编译并链接测试应用，以验证
输入可被使用。若在 AnovaOS 内重建依赖，须另行提供证据。GCC/G++、binutils、make 和
sysroot 继续继承 M11 种子。每轮保留版本、配方和清单。

源码准备先校验上游归档摘要，再保留逐文件清单。Stage1 将选定的 C/C++ 源码、x86 生成器和
宿主支持库放到新建 ext4 盘上。保留原始 `configure` 脚本、`Makefile.in`、发行输入时间及
执行权限。Guest 用选定的 ash、种子 GCC/G++ 和准备好的算术输入运行原始顶层 `configure`。
配方用 `/dev/null` 禁用 site 和探测缓存，设置 `--prefix=/persist/m18/gcc-stage1`、
`--with-sysroot=/tc` 和 `--disable-nls --disable-shared --disable-lto --without-isl`，并沿
原有 `/tc/bin/make -j1 SHELL=/bootstrap/sh all-gcc` 目标图执行。日志、退出状态和停机工作盘
用来核对实际到达的目标。make 成功后，门禁要求 `xgcc`、`xg++` 选中 guest 构建的 `cc1`、
`cc1plus`，用种子 binutils 和 sysroot 汇编链接，运行两种语言程序，拒绝非法 C 源码及未定义
C++ 符号，并在重新启动后核对保留产物。夹具将不可变的 ELF `as`、`real-ld` 别名置于驱动搜索路径
首位并检查实际选中的工具。两个别名均指向现有 `/tc/bin` 工具。实测见 [M18.1](../validation/M18.1.md)。

本地首阶段验收在保留的 ext4 工作盘上接续原始 guest 构建目标图，再通过独立 KVM 应用与重启验证。
独立干净 TCG 门禁有单独的实测 watchdog 记录。Stage2 和 stage3 各自需要编译器阶段证据。

声明的 TCG 配置均为单 BSP、1 GiB guest RAM、无网卡、采样物理帧增量上限 196,608 页、COM1
探测上限 3 秒。Stage1 使用新建 512 MiB JBD2 ext4 工作盘，其中有 131,072 个 4 KiB 块和
16,384 个 inode，构建时限为 14,400 秒。入口诊断使用新建 64 MiB 工作盘，其中有 16,384 块
和 4,096 个 inode，时限为 900 秒。首次 [300 秒失败](../validation/M18.1.md) 单独记录。
现有约束包括 16 MiB 内核堆、32 个任务槽、每进程 32 个用户 FD、
2,048 个 VFS 节点、受控 ext4 文件 256 MiB、ext2 文件 4 MiB、tmpfs 文件及只读共享文件缓存
1 MiB。门禁保留正常关机/重启，并独立检查工作盘内容。工作盘峰值覆盖成功的分配更新。调度边界
物理帧采样反映观测压力，无法确定精确 RSS 峰值。

## 独立的 Rust 组件

锁定的 Rust 1.90.0 源码中，`src/stage0` 要求 Rust 1.89.0。M12 的 Rust 1.90.0 musl
二进制工具可编译应用，仍为继承种子。保留[M15 Rust 可行性评估](M15_RUST.md)，分别记录
LLVM、rustc、Cargo、标准库和链接器身份。完整 LLVM 构建需要可用的 CMake、C++ 和实际构建，
以及选定源码和实测预算。rustc 阶段需要发行指定的 stage0、匹配的 host 库和受检离线源码/
依赖闭包。Cargo 也需要自己的锁定离线闭包及构建/测试证据。单个组件通过无法证明其他组件或
多阶段 bootstrap 已完成。

`cargo xtask m18-llvm-test` 仅从锁定 Rust 发行版的 LLVM fork 选取原始、独立的
`LLVMDemangle` 库。继承的 guest G++ 和 binutils 编译六个翻译单元并归档，再编译、链接
及运行独立测试程序。门禁将编译器实际记录的非系统依赖与源码选集对比，并逐个比较归档成员
与对象文件。使用独立 64 MiB JBD2 ext4 工作盘、单 BSP、3 GiB RAM、每会话 900 秒及
5 秒内活跃负载 COM1 检查。实测结果和剩余 Rust 组件见 [M18.2 证据](../validation/M18.2.md)。
两轮构建的归档和夹具精确匹配，真实语法/链接失败及全新启动重链接后保留旧字节。宿主实测的
最大汇编中间产物超过 1 MiB tmpfs 文件上限，编译采用 `-pipe`。

### 指定的 stage0 和 Rust 词法分析器

`cargo xtask m18-stage0-test` 校验 Rust 1.90.0 完整源码归档及 `src/stage0`，从中读取三个
musl 包的 URL 和摘要。在单独的 `/rs` 放入官方 1.89.0 rustc、Cargo、std、CRT 和 rust-lld。
宿主剥离驱动库和链接器的非必要符号，加入 M11 锁定的展开库，在 `/rs/licenses` 保留发行声明。
继续遵守 [M11 再分发限制](../third-party/m11.md)。宿主提供既有启动器和静态 BusyBox。
guest 无网卡，不引入 M12 工具树或预编译词法库。只读输入包含未修改的 `compiler/rustc_lexer`、
Rust 许可证、发行锁文件，以及 `memchr` 2.7.5、`unicode-properties` 0.1.3 和 `unicode-xid` 0.2.6
的完整 vendor 目录。校验包和各文件的摘要。仅构建库依赖图，不包含上游开发测试和 `expect-test`。

使用两块独立的 64 MiB JBD2 ext4 工作盘，每盘有 16,384 个块、4,096 个 inode 和 8 MiB 日志。
每次 q35/TCG 启动使用单 BSP、3 GiB 内存、单任务编译，限时 900 秒。rustc 存活时检查 COM1
能否在 5 秒内响应。限制额外采样页帧为 524,288、堆 16 MiB、VFS 2,048 槽、任务 32 槽、每进程
32 个 FD。采样不代表精确峰值 RSS。将成功分配峰值和停机用量与超级块交叉核对，执行只读 e2fsck。

guest 先运行多线程 std 夹具，再由 Cargo 以 `--offline --frozen` 构建词法库和调用程序。重启后
验证错误 Rust 源码和缺失离线依赖均被拒绝，直接用保留的词法库重新链接并执行两个调用程序。
检查诊断、退出码和此前全部工作文件的字节。跨盘比较四个 rlib、std 夹具及两个词法程序。
实测见 [M18.2](../validation/M18.2.md)。工具、链接器和标准库仍使用继承的二进制文件。
完整编译器阶段还需要 bootstrap 程序及其依赖图。

### 实验性组件构建

`cargo xtask m18-platform` 单独取出 Cargo 平台解析库和 serde。guest 离线构建两个库并链接
调用程序，第二次启动时复用工作盘重新链接。此前的宿主探测与指定种子的词法库证据各自保留。

`cargo xtask m18-build prepare PROFILE` 在 `build/m18-build/run-N/` 下准备锁定的发行源码、
显式 Linux-musl 盘标记和所选脚本。宿主在 `inputs/INPUTS.json` 中记录源码和工具摘要，在
`prepared.json` 中记录镜像身份和资源预算。所有配置继承 M11 和 BusyBox。Rust 构建使用
发行版指定的 1.89.0 musl 种子。每个 QEMU 会话使用单 BSP、3 GiB 内存、TCG、无网络、
单个构建任务。工作盘使用 4 KiB 块及 8 MiB 内部日志。下表是初始预算，尚无实测数据。

| 配置 | 工作盘 | inode | 会话时限 | guest 构建目标 |
| --- | ---: | ---: | ---: | --- |
| `gcc` | 4 GiB | 65,536 | 168 小时 | 三代 GCC/G++ 及 stage2/stage3 比较 |
| `bootstrap` | 2 GiB | 32,768 | 24 小时 | 使用独立锁文件的 Rust 引导程序 |
| `std` | 2 GiB | 32,768 | 24 小时 | 从 1.90.0 标准库工作区构建 Linux-musl sysroot |
| `cargo` | 8 GiB | 131,072 | 72 小时 | 启用 `all-static` 的 Cargo 0.91.0 和原生库 |
| `backend` | 8 GiB | 131,072 | 168 小时 | X86 库、TableGen、llvm-config、llc 和 lld |
| `rustc` | 32 GiB | 262,144 | 480 小时 | 后端、引导程序、stage0 标准库、stage1 和 stage2 编译器及标准库 |
| `toolchain` | 32 GiB | 262,144 | 552 小时 | `rustc` 全部内容以及用 stage2 编译的 Cargo |

GCC 路线保留 M11 运行库和宿主准备的算术库，在同一个构建路径用三套全新对象目录执行
`all-gcc`。guest 构建的启动器按 `ANOVA_GCC_STAGE` 选择上一代编译器。每代使用自己的
C、C++ 前端和 collect2，使用只读的 M11 汇编器及链接器别名，分别构建并运行两个示例。
末两代的驱动、前端、collect2、specs 和两个应用须逐项一致。未封存的对象目录保留后重建，
只有已封存且输入和产物校验值匹配的阶段可以复用。复用任何阶段前，guest 按准备阶段生成的
校验列表检查每个选中的 GCC 源文件和算术库文件，包括两个清单本身；列表身份纳入各阶段记录。
输入变化或缺失时拒绝续建，不替换已有产物。目标运行库仍为继承输入。

宿主 CMake 和 Ninja 配置 LLVM 并排列命令顺序。guest 使用 TableGen 和工具链生成 X86
归档及 LLD。每次续建都按相同的源码和命令清单检查之前依次完成的产物。编译器工作区
保留 `rustc-main`，将 `rustc_driver` 构建为 rlib，在最终链接时引入 LLVM 静态库，
并保留原始发行文件供对照。1.89.0 种子 Cargo 直接驱动构建，不执行上游 `x.py`。两代
编译器分别构建自己的标准库。CRT、musl 和展开库仍为继承输入。Cargo 配置使用宿主
Perl 和 make 准备 OpenSSL 输入，在 guest 内构建静态库。详见[工具链](../guides/TOOLCHAINS.md)。

`cargo xtask m18-build run run-N` 将初始盘复制到新的 `attempt-M/`。末尾可加已有
`attempt-M`，改从该次停机工作盘复制。每轮绑定对应的镜像及输入清单。`attempt.json`
记录来源盘和停机盘的 SHA-256、每次启动的状态、可取得的资源与存储计数、日志路径及摘要。
成功时将工具和库导出到 `outputs/`，在 `artifacts.json` 记录执行权限、大小和摘要。
宿主将可执行文件当作数据读取。失败时保留原盘和日志。

`repeat` 从初始盘分别启动两轮全新构建。`compare` 只接受同一运行目录中两轮不同且成功的
干净构建。两者都逐路径保存差异，包含缺失文件。`recover` 在成功盘的独立副本上触发
各组件的错误，在发布进程同步 4 KiB 后将其中断，再检查单文件上限和目标目录冲突。
第二次启动时接续复制并使用保留的工具。每次恢复启动限时一小时，宿主将两次停机清单
分别与原始产物比较。上述配置均待执行。

宿主中断尝试使用独立的 `checkpoint RUN ATTEMPT` 入口。启动前持久化的元数据标识准备工作区，
QEMU 继承的锁防止复制仍在写入的工作盘。宿主保留原盘，只在私有副本上重放日志，记录供后续
`run` 使用的失败且未验收检查点。该检查点不能视为干净比较或成功的编译器结果。
详见[命令说明](../guides/DEVELOPMENT.md)。

## 在 guest 内构建启动镜像

M18.3 首批配置使用独立检查过的保留 guest 基础内核，以及现有 UEFI/Limine 光盘引导路线。
guest 镜像构建器读取受检普通文件，包括精确的内核 ELF、initramfs、原生应用模块、Limine
配置、EFI 可执行文件及光盘启动映像。构建器写出规范固定的 ECMA-119 ISO，含 Rock Ridge
名称和 El Torito UEFI 引导目录。宿主仍明确承担输入及运行用 ISO 准备、导出 guest
产物、独立镜像检查及运行 QEMU。最终 ISO 必须由 guest 构建器生成。独立提取内核，对比
逐字节内容与 SHA-256，使用 QEMU 实际启动产物，检查嵌入身份及相关回归标记。保留内核的
[M15](M15_KERNEL.md)/[M16](../validation/M16_CAPACITY.md) 检查继续单独运行。带 GUI 的
内核构建另设配置。

`cargo xtask m18-image-test REPORT GUEST_ELF` 接受保留的无 GUI 内核配置（`release`、
`opt-level=z`、`ext4-write,bootstrap-metrics`），校验 M16 容量报告，或匹配的保留重放回执、
UART 和停机工作盘。宿主准备锁定 Limine 文件并编译自有构建器。guest 用受检输入运行构建器并
发布最终镜像。构建器每次流式处理 4 KiB，单个输入上限 16 MiB，输出上限 32 MiB。候选同步后
重命名，支持显式清理旧候选。门禁声明 64 MiB JBD2 ext4 工作盘、单 BSP、256 MiB RAM、
构建会话 600 秒/启动态会话 90 秒、COM1 取消响应上限 5 秒。见 [M18.3 证据](../validation/M18.3.md)。

## 重复构建和恢复

每轮重复使用独立干净盘，按路径和 SHA-256 比较精确输入输出；保留实际状态、内核/串口日志
及观察到的差异。记录失败后可见的状态以及全新启动能恢复的内容。保留旧工具和内核路径及
独立 ext2/COM1 恢复路线。重复预检或 ISO 构建的证据只覆盖实际执行的组件。编译失败、取消、
资源耗尽及发布失败要分别提供对应组件的证明后，才能宣布 M18.4 完成。
