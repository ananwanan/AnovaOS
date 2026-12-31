# SPDX-License-Identifier: Apache-2.0
# Configure the pinned LLVM fork with the musl seed and export its X86/LLD graph to ash.
"""CMake probes and configuration run on Linux. TableGen and all target builds run in AnovaOS."""

from collections import Counter
from pathlib import Path, PurePosixPath
import os
import re
import shlex
import subprocess
import tempfile

from m18_stage0 import ROOT, TARGET, digest, directory, regular, select


TC = ROOT / "build/toolchain/stage/tc"
GUEST = "/persist/m18"
BUILD = f"{GUEST}/llvm-out"
# rustc_llvm/build.rs requests these components. Follow the release's generated
# llvm-config table to get the actual library names, X86 group and transitive edges.
COMPONENTS = (
    "ipo", "bitreader", "bitwriter", "linker", "asmparser", "lto", "coverage",
    "instrumentation", "x86",
)
TOOLS = ("llvm-config", "llc", "lld")
GENERATORS = ("llvm-min-tblgen", "llvm-tblgen")
OFF = (
    "APPEND_VC_REV", "BUILD_RUNTIME", "ENABLE_BACKTRACES", "ENABLE_BINDINGS", "ENABLE_CURL",
    "ENABLE_FFI", "ENABLE_HTTPLIB", "ENABLE_LIBEDIT", "ENABLE_LIBPFM", "ENABLE_LIBXML2",
    "ENABLE_PLUGINS", "ENABLE_WARNINGS", "ENABLE_Z3_SOLVER", "ENABLE_ZLIB", "ENABLE_ZSTD",
    "INCLUDE_BENCHMARKS", "INCLUDE_DOCS", "INCLUDE_EXAMPLES", "INCLUDE_RUNTIMES",
    "INCLUDE_TESTS", "INCLUDE_UTILS", "TOOL_LLVM_DRIVER_BUILD",
)


def source(name):
    """Retain CMake inputs and TableGen definitions, including non-X86 target parser tables."""
    if name.startswith(("lld/test/", "lld/unittests/")):
        return None
    # lld is a single multi-flavour executable even when X86 is the only LLVM target.
    # Its Mach-O library includes libunwind's compact-unwind definitions.
    if (name.startswith(("cmake/", "libunwind/include/mach-o/", "lld/", "llvm/cmake/",
                         "llvm/include/", "llvm/lib/", "llvm/projects/", "llvm/tools/llc/",
                         "llvm/tools/llvm-config/", "llvm/utils/TableGen/"))
            or name in ("libunwind/LICENSE.TXT", "llvm/CMakeLists.txt", "llvm/LICENSE.TXT",
                        "llvm/tools/CMakeLists.txt")):
        return name
    return None


def rustc_libraries(build):
    """Resolve only entries reachable from the pinned compiler's selected components."""
    table = regular(build / "tools/llvm-config/LibraryDependencies.inc").decode()
    rows = {}
    pattern = (r'\{\s*"([a-z0-9_-]+)",\s*(?:"(LLVM[A-Za-z0-9_]+)"|nullptr),'
               r'\s*true,\s*\{([^{}]*)\}\s*\},')
    for name, library, edges in re.findall(pattern, table):
        if name in rows:
            raise RuntimeError("Duplicate llvm-config component: " + name)
        deps = [edge.strip() for edge in edges.split(",")] if edges.strip() else []
        if not all(re.fullmatch(r'"[a-z0-9_-]+"', edge) for edge in deps):
            raise RuntimeError("Invalid llvm-config dependencies for " + name)
        rows[name] = library, [edge[1:-1] for edge in deps]
    pending = list(COMPONENTS)
    visited = set()
    libraries = set()
    while pending:
        name = pending.pop()
        if name in visited:
            continue
        if name not in rows:
            raise RuntimeError("Missing llvm-config component: " + name)
        visited.add(name)
        library, deps = rows[name]
        if library:
            libraries.add(library)
        pending.extend(deps)
    if not {"LLVMX86CodeGen", "LLVMX86AsmParser", "LLVMX86Disassembler",
            "LLVMSupport", "LLVMCore", "LLVMipo", "LLVMLTO"} <= libraries:
        raise RuntimeError("Incomplete rustc X86 archive selection")
    return sorted(libraries)


def configure(tree, build):
    flags = "-Os -DNDEBUG -g0 -pipe -fcf-protection=none"
    link = "-static -no-pie -s -Wl,--build-id=none,--no-keep-memory"
    options = [
        "-G", "Ninja", "-DCMAKE_BUILD_TYPE=Release", f"-DCMAKE_INSTALL_PREFIX={BUILD}",
        "-DCMAKE_FIND_USE_PACKAGE_REGISTRY=OFF", "-DCMAKE_FIND_USE_SYSTEM_PACKAGE_REGISTRY=OFF",
        "-DCMAKE_FIND_ROOT_PATH_MODE_PROGRAM=NEVER", "-DCMAKE_FIND_ROOT_PATH_MODE_LIBRARY=ONLY",
        "-DCMAKE_FIND_ROOT_PATH_MODE_INCLUDE=ONLY", "-DCMAKE_FIND_ROOT_PATH_MODE_PACKAGE=ONLY",
        f"-DCMAKE_SYSROOT={TC}", f"-DCMAKE_C_COMPILER={TC}/bin/gcc",
        f"-DCMAKE_CXX_COMPILER={TC}/bin/g++", f"-DCMAKE_ASM_COMPILER={TC}/bin/gcc",
        f"-DCMAKE_AR={TC}/bin/ar", f"-DCMAKE_RANLIB={TC}/bin/ranlib",
        f"-DCMAKE_LINKER={TC}/bin/ld", "-DLLVM_DISABLE_ASSEMBLY_FILES=ON",
        f"-DCMAKE_C_FLAGS_RELEASE={flags}", f"-DCMAKE_CXX_FLAGS_RELEASE={flags}",
        f"-DCMAKE_EXE_LINKER_FLAGS={link}", "-DCMAKE_SKIP_RPATH=ON",
        "-DLLVM_ENABLE_PROJECTS=lld", "-DLLVM_TARGETS_TO_BUILD=X86", "-DLLVM_TARGET_ARCH=X86",
        f"-DLLVM_HOST_TRIPLE={TARGET}", f"-DLLVM_DEFAULT_TARGET_TRIPLE={TARGET}",
        "-DLLVM_ENABLE_THREADS=ON", "-DLLVM_ENABLE_PIC=ON", "-DBUILD_SHARED_LIBS=OFF",
        "-DLLVM_USE_SYMLINKS=ON", "-DLLD_SYMLINKS_TO_CREATE=ld.lld",
        *(f"-DLLVM_{feature}=OFF" for feature in OFF),
    ]
    # Keep user compiler flags and host package discovery out of this static profile.
    env = {"PATH": os.environ["PATH"], "LC_ALL": "C", "HOME": str(build.parent)}
    subprocess.run(["cmake", "-S", tree / "llvm", "-B", build, *options],
                   check=True, env=env, timeout=900)
    # Generate the two revision headers with the release's own CMake script. No VCS checkout
    # is consulted and no CMake compiler-probe artifacts are included in the guest inputs.
    for project, header in [("LLVM", "include/llvm/Support/VCSRevision.h"),
                            ("LLD", "tools/lld/Common/VCSVersion.inc")]:
        (build / header).parent.mkdir(parents=True, exist_ok=True)
        subprocess.run(["cmake", f"-DNAMES={project}", f"-D{project}_SOURCE_DIR=",
                        f"-DHEADER_FILE={build / header}", "-P",
                        tree / "llvm/cmake/modules/GenerateVersionFromVCS.cmake"],
                       check=True, env=env, timeout=30)
    libraries = rustc_libraries(build)
    commands = subprocess.check_output(["ninja", "-t", "commands", *TOOLS, *libraries],
                                       cwd=build, env=env, text=True, timeout=120)
    versions = {tool: subprocess.check_output([tool, "--version"], text=True, env=env,
                                              timeout=15).splitlines()[0]
                for tool in ("cmake", "ninja")}
    return options, versions, commands, libraries


def generated(build, out, relocate):
    """Admit only configure-time headers, component tables and configured tool drivers."""
    names = []
    for path in sorted(build.rglob("*")):
        name = path.relative_to(build).as_posix()
        if ("CMakeFiles" in path.parts or not name.startswith(("include/", "tools/", "lib/"))
                or not name.endswith((".h", ".def", ".inc", "-driver.cpp"))):
            continue
        target = out / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(relocate(regular(path).decode()))
        names.append(name)
    for name in ("include/llvm/Config/config.h", "include/llvm/Config/llvm-config.h",
                 "include/llvm/Support/VCSRevision.h", "include/llvm/Support/Extension.def",
                 "tools/lld/Common/VCSVersion.inc", "tools/lld/tools/lld/lld-driver.cpp",
                 "tools/lld/include/lld/Common/Version.inc", "tools/llvm-config/BuildVariables.inc",
                 "tools/llvm-config/ExtensionDependencies.inc",
                 "tools/llvm-config/LibraryDependencies.inc"):
        if name not in names:
            raise RuntimeError(f"Missing LLVM configuration output: {name}")
    return names


def clauses(line):
    """Separate the explicit command chain emitted by CMake's Ninja generator."""
    part = []
    for arg in shlex.split(line):
        if arg == "&&":
            if part:
                yield part
            part = []
        else:
            part.append(arg)
    if part:
        yield part


def relative(path):
    name = path.removeprefix(BUILD + "/")
    if (not re.fullmatch(r"[a-zA-Z0-9._+/-]+", name) or name.startswith("/")
            or name == "." or ".." in PurePosixPath(name).parts
            or PurePosixPath(name).as_posix() != name):
        raise RuntimeError(f"Invalid LLVM output or archive member: {path}")
    return name


def require_inputs(args, out, outputs):
    """Catch missing archive members, link inputs and unrelocated host sources early."""
    for arg in args:
        if arg.startswith("@"):
            raise RuntimeError("Unexpanded host response file: " + arg)
        if arg.startswith("-"):
            continue
        if not arg.endswith((".o", ".a", ".td", ".cpp", ".c", ".S")):
            continue
        path = os.path.normpath(arg)
        if path.startswith(GUEST + "/llvm-src/"):
            source_file = out.parent / relative(path.removeprefix(GUEST + "/"))
            if source_file.is_file() and not source_file.is_symlink():
                continue
        else:
            name = relative(path)
            if name in outputs or (name.endswith("-driver.cpp") and (out / name).is_file()):
                continue
        raise RuntimeError("LLVM action has an unavailable input: " + arg)


def action(args, out, outputs):
    """Translate compiler, archive and TableGen actions. Unknown build tools are errors."""
    tool = args[0]
    if tool == "/tc/bin/ar":
        mode, output, *objects = args[1:]
        output = relative(output)
        if (mode not in ("qc", "rcs", "cr") or not output.endswith(".a") or not objects
                or any(not obj.endswith(".o") for obj in objects)):
            raise RuntimeError(f"Unexpected LLVM archive recipe: {output}")
        require_inputs(objects, out, outputs)
        # Use binutils response files even when an archive's object list exceeds exec limits.
        response = output + ".rsp"
        (out / response).parent.mkdir(parents=True, exist_ok=True)
        (out / response).write_text("".join(relative(obj) + "\n" for obj in objects))
        # Keep distinct objects with identical basenames. The guest removes any stale candidate.
        return output, [tool, "qcsD", output + ".next", "@" + response]
    if tool in ("/tc/bin/gcc", "/tc/bin/g++"):
        # The direct build has no Ninja dependency database.
        for option in ("-MF", "-MT"):
            if option in args:
                pos = args.index(option)
                del args[pos:pos + 2]
        args = [arg for arg in args if arg != "-MD"]
    elif tool.removeprefix(BUILD + "/") in {f"bin/{name}" for name in GENERATORS}:
        if relative(tool) not in outputs:
            raise RuntimeError("TableGen scheduled before its executable: " + tool)
        if "-d" in args:
            pos = args.index("-d")
            del args[pos:pos + 2]
        args = [arg for arg in args if arg != "--write-if-changed"]
    else:
        raise RuntimeError(f"Unmapped LLVM build action: {shlex.join(args)[:256]}")
    pos = args.index("-o") + 1
    output = relative(args[pos])
    require_inputs(args[1:pos] + args[pos + 1:], out, outputs)
    args[pos] = output + ".next"
    if tool in ("/tc/bin/gcc", "/tc/bin/g++"):
        if "-c" in args:
            if not output.endswith(".o"):
                raise RuntimeError("Expected LLVM object file: " + output)
            # A fixed, distinct seed per translation unit keeps GCC symbols independent
            # of host timestamps and of how many commands a resumed build replays.
            args.append("-frandom-seed=" + output)
        elif not output.startswith("bin/") or "-static" not in args:
            raise RuntimeError("Expected statically linked LLVM tool: " + output)
    elif not output.endswith((".inc", ".h", ".def")):
        raise RuntimeError("Unexpected TableGen output: " + output)
    lengths = [len(arg.encode()) for arg in args]
    if len(args) > 512 or max(lengths) > 12287 or sum(lengths) + len(lengths) > 65536:
        raise RuntimeError(f"LLVM command exceeds the Linux exec limits: {output}")
    return output, args


def plan(commands, out, libraries):
    outputs = set()
    counts = Counter()
    with (out / "commands.sh").open("x") as script:
        script.write("# Sequential guest build actions from the configured LLVM Ninja graph.\n")
        for line in commands.splitlines():
            cwd = BUILD
            for args in clauses(line):
                if args == [":"]:
                    continue
                if (len(args) == 2 and args[0] == "cd"
                        and PurePosixPath(args[1]).is_relative_to(BUILD)
                        and ".." not in PurePosixPath(args[1]).parts):
                    cwd = os.path.normpath(args[1])
                    continue
                if Path(args[0]).name == "cmake":
                    # ar qcsD replaces CMake's rm/ar/ranlib sequence. VCS headers are staged.
                    # Discard Ninja depfile transforms. Publish ld.lld as a regular file
                    # after the link because the guest ext4 profile has no symlinks.
                    if (args[1:3] in (["-E", "rm"], ["-E", "cmake_transform_depfile"])
                            or args[-1].endswith("/GenerateVersionFromVCS.cmake")
                            or (args[1:3] == ["-E", "create_symlink"]
                                and Path(args[-1]).name == "ld.lld")):
                        continue
                if args[0] == "/tc/bin/ranlib" and relative(args[1]) in outputs:
                    continue
                if cwd != BUILD:
                    raise RuntimeError("Unexpected Ninja action directory: " + cwd)
                output, argv = action(args, out, outputs)
                if output in outputs or (out / output).exists():
                    raise RuntimeError(f"Multiple LLVM producers: {output}")
                outputs.add(output)
                counts[argv[0]] += 1
                (out / output).parent.mkdir(parents=True, exist_ok=True)
                script.write(shlex.join(["step", output, *argv]) + "\n")
        script.write("step bin/ld.lld /bootstrap/install -m 755 bin/lld bin/ld.lld.next\n")
        counts["/bootstrap/install"] += 1
    required = {f"bin/{tool}" for tool in (*GENERATORS, *TOOLS)}
    required.add("lib/liblldELF.a")
    required.update(f"lib/lib{library}.a" for library in libraries)
    if required - outputs:
        raise RuntimeError(f"Missing LLVM actions: {sorted(required - outputs)}")
    return dict(counts)


def write_plan(tree, out, counts, libraries):
    """Bind source, configured headers, response files and commands to one replay identity."""
    (out / "components").write_text(" ".join(COMPONENTS) + "\n")
    expected = sorted(f"{BUILD}/lib/lib{name}.a\n" for name in libraries)
    (out / "rustc-libs").write_text("".join(expected))
    files = {}
    for folder in (tree, out):
        for path in sorted(folder.rglob("*")):
            if path.is_file():
                name = relative(path.relative_to(tree.parent).as_posix())
                files[f"{GUEST}/{name}"] = digest(path)
    files[f"{GUEST}/m18_backend.sh"] = digest(Path(__file__).with_suffix(".sh"))
    with (out / "inputs.sha256").open("x") as manifest:
        for name, sha in sorted(files.items()):
            manifest.write(f"{sha}  {name}\n")
    identity = digest(out / "inputs.sha256")
    (out / "plan").write_text(f"{sum(counts.values())} {identity}\n")
    return identity


def prepare(archive, base, dest):
    """Stage an authenticated release in the caller's new /persist/m18 seed directory."""
    directory(dest)
    tree = dest / "llvm-src"
    out = dest / "llvm-out"
    tree.mkdir()
    out.mkdir()
    (out / "tmp").mkdir()
    select(archive, base + "/src/llvm-project", tree, source, 32 * 1024 * 1024)
    for name in ("llvm/LICENSE.TXT", "lld/LICENSE.TXT", "libunwind/LICENSE.TXT",
                 "libunwind/include/mach-o/compact_unwind_encoding.h"):
        regular(tree / name)
    with tempfile.TemporaryDirectory(prefix="llvm-configure-", dir=dest.parent) as tmp:
        build = Path(tmp) / "out"

        def relocate(text):
            return (text.replace(str(tree), GUEST + "/llvm-src").replace(str(build), BUILD)
                    .replace(str(TC), "/tc"))

        options, versions, commands, libraries = configure(tree, build)
        headers = generated(build, out, relocate)
        counts = plan(relocate(commands), out, libraries)
        identity = write_plan(tree, out, counts, libraries)
        options = [relocate(option) for option in options]
    return {
        "target": TARGET, "targets": [*TOOLS, *libraries], "host": versions,
        "rustc_components": list(COMPONENTS), "rustc_libraries": libraries,
        "linker_alias": "regular copy bin/ld.lld",
        "host_configuration": options,
        "host_generated": headers, "guest_commands": counts,
        "commands_sha256": digest(out / "commands.sh"), "checkpoint_inputs_sha256": identity,
        "scope": "Host CMake configuration, compiler probes and Ninja scheduling. "
                 "Guest TableGen, X86 LLVM libraries, llvm-config, llc and lld.",
    }
