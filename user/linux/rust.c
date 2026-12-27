// SPDX-License-Identifier: Apache-2.0
// Launch Rust/Cargo with isolated sysroots. Only the M18 source image admits staged compilers.
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#ifdef ANOVA_COMPILER_WORKSPACE
struct rust_tools {
    char *compiler;
    char *sysroot;
    char *linker;
};

static const struct rust_tools seed = {
    "/rs/bin/rustc", "--sysroot=/rs", "-Clinker=/rs/bin/rust-lld",
};
static const struct rust_tools stages[] = {
    {"/rs/bin/rustc", "--sysroot=/persist/m18/stage0", "-Clinker=/rs/bin/rust-lld"},
    {"/persist/m18/stage1/bin/rustc", "--sysroot=/persist/m18/stage1",
     "-Clinker=/persist/m18/stage1/bin/rust-lld"},
    {"/persist/m18/stage2/bin/rustc", "--sysroot=/persist/m18/stage2",
     "-Clinker=/persist/m18/stage2/bin/rust-lld"},
};
#endif

int main(int argc, char **argv) {
    const char *name = strrchr(argv[0], '/');
    name = name ? name + 1 : argv[0];
    int online = strcmp(name, "cargo-online") == 0;
    int cargo = online || strcmp(name, "cargo") == 0;
    int types = 0, macro_type = 0, library_type = 0;
    for (int k = 1; k < argc; ++k) {
        const char *kind = NULL;
        if (!strcmp(argv[k], "--crate-type") && k + 1 < argc) kind = argv[k+1];
        else if (!strncmp(argv[k], "--crate-type=", 13)) kind = argv[k]+13;
        if (kind) {
            ++types;
            macro_type |= !strcmp(kind, "proc-macro");
            library_type |= !strcmp(kind, "lib") || !strcmp(kind, "rlib");
        }
    }
    const int dynamic_macro = types == 1 && macro_type;
#ifdef ANOVA_COMPILER_WORKSPACE
    // While a sysroot is being built, its host-side build scripts need a complete seed.
    // Once a sysroot is published, even host proc macros must use its matching compiler.
    const struct rust_tools *tools = &seed;
    const char *stage = getenv("ANOVA_RUST_STAGE");
    int rebuilding = 0, compiler = 0;
    if (stage && *stage) {
        int target = 0;
        for (int k = 1; k < argc; ++k) {
            if (!strcmp(argv[k], "--target") || !strncmp(argv[k], "--target=", 9))
                target = 1;
        }
        if (strncmp(stage, "stage", 5) || stage[5] < '0' || stage[5] > '2') {
            fputs("rust: unknown compiler stage\n", stderr);
            return 2;
        }
        int index = stage[5] - '0';
        const char *action = stage + 6;
        compiler = !strcmp(action, "-rustc") && index < 2;
        int sysroot = !strcmp(action, "-std");
        rebuilding = compiler || sysroot;
        if (*action && !rebuilding) {
            fputs("rust: unknown stage action\n", stderr);
            return 2;
        }
        // Cargo also queries the target compiler with -vV before starting
        // the build. Report its own version even when build scripts still need the seed.
        int query = argc == 2 && (!strcmp(argv[1], "-vV") || !strcmp(argv[1], "-V"));
        if (target || query || !(sysroot || (compiler && index == 0)))
            tools = &stages[index];
    }
    char *args[512];
#else
    char *args[96];
#endif
    int n = 0;
    // Reserve all injected options and the terminator; the locked kernel graph uses 71 arguments.
    if (argc > (int)(sizeof args / sizeof args[0]) - 16) {
        fputs("rust: too many arguments\n", stderr);
        return 2;
    }
#ifdef ANOVA_COMPILER_WORKSPACE
    setenv("PATH", "/bootstrap:/bin:/tc/bin:/linux", 1);
#else
    setenv("PATH", "/bin:/tc/bin:/linux", 1);
#endif
    setenv("TMPDIR", "/tmp", 0);
    setenv("LC_ALL", "C", 1);
    setenv("LD_LIBRARY_PATH", "/rs/lib:/lib", 1);
    setenv("RUSTC", "/bin/rustc", 1);
    setenv("CARGO_HOME", online ? "/persist/cargo-home" : "/tmp/cargo-home", 0);
    setenv("CARGO_BUILD_JOBS", "1", 1);
    setenv("CARGO_INCREMENTAL", "0", 1);
    setenv("CARGO_TERM_COLOR", "never", 1);
    setenv("CARGO_TERM_PROGRESS_WHEN", "never", 1);
    setenv("CARGO_NET_OFFLINE", online ? "false" : "true", 0);
    setenv("SSL_CERT_FILE", "/rs/certs/ca-certificates.crt", 0);
    setenv("RUST_BACKTRACE", "0", 1);
    args[n++] = cargo ? "/rs/bin/cargo" : "/rs/bin/rustc";
    if (!cargo) {
#ifdef ANOVA_COMPILER_WORKSPACE
        args[0] = tools->compiler;
        args[n++] = tools->sysroot;
        args[n++] = tools->linker;
        if (rebuilding) {
            if (tools == &seed || tools == &stages[0]) args[n++] = "--cfg=bootstrap";
            args[n++] = "--check-cfg=cfg(bootstrap)";
            args[n++] = "-Zforce-unstable-if-unmarked";
        }
        // Put the dynamic musl import ahead of the M11 static archives in LLVM's flags.
        if (compiler && !dynamic_macro) args[n++] = "-Lnative=/rs/lib";
#else
        args[n++] = "--sysroot=/rs";
        args[n++] = "-Clinker=/rs/bin/rust-lld";
#endif
        args[n++] = "-Clinker-flavor=ld.lld";
        args[n++] = "-Clink-arg=--threads=1";
        args[n++] = "-Clink-arg=--no-mmap-output-file";
#ifndef ANOVA_COMPILER_WORKSPACE
        args[n++] = "-Ccodegen-units=1";
#endif
        args[n++] = "-Cdebuginfo=0";
        args[n++] = "-Cstrip=symbols";
        // Cargo also links host dependency rlibs into the macro shared object.
        args[n++] = (dynamic_macro || library_type)
            ? "-Crelocation-model=pic" : "-Crelocation-model=static";
        if (dynamic_macro) {
            args[n++] = "-Ctarget-feature=-crt-static";
            args[n++] = "-Lnative=/rs/lib";
        }
    }
    for (int k = 1; k < argc; ++k) args[n++] = argv[k];
    args[n] = NULL;
    execv(args[0], args);
    fprintf(stderr, "rust: exec %s: %s\n", args[0], strerror(errno));
    return 127;
}
