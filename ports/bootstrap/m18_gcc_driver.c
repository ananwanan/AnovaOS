// SPDX-License-Identifier: Apache-2.0
// Launch a selected guest-built GCC or G++ with the inherited M11 runtime and binutils.
// Keep CC/CXX as single executable paths for Autoconf, recursive make and direct execv.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define BINUTILS "/m18-gcc/tools/"
#define STAGE "/persist/m18/gcc-out/"
#define GCC_LIB "/tc/lib/gcc/x86_64-linux-musl/11.2.0/"
#define CPP_INCLUDE "/tc/include/c++/11.2.0"

int main(int argc, char **argv) {
    const char *stage = getenv("ANOVA_GCC_STAGE");
    if (!stage)
        stage = "stage3";
    if (argc < 1 || (strcmp(stage, "stage1") && strcmp(stage, "stage2") &&
                     strcmp(stage, "stage3") && strcmp(stage, "pending"))) {
        fputs("gcc: invalid compiler stage\n", stderr);
        return 2;
    }
    const char *name = strrchr(argv[0], '/');
    name = name ? name + 1 : argv[0];
    int cpp = !strcmp(name, "g++");
    if (!cpp && strcmp(name, "gcc") && strcmp(name, "cc")) {
        fputs("gcc: unexpected launcher name\n", stderr);
        return 2;
    }
    // "pending" is the longest allowed selector. Only the builder uses it, before
    // promoting the complete directory to its final stage name.
    char tool[sizeof(STAGE "pending/xgcc")];
    char prefix[sizeof("-B" STAGE "pending/")];
    snprintf(tool, sizeof tool, STAGE "%s/%s", stage, cpp ? "xg++" : "xgcc");
    snprintf(prefix, sizeof prefix, "-B" STAGE "%s/", stage);
    // The published tree excludes GCC's shell-only as and collect-ld wrappers.
    // Both cc1 variants and collect2 must resolve in it before searching /tc.
    char *args[512];
    int n = 0;
    args[n++] = tool;
    // The immutable as and real-ld aliases point to M11 ELF executables. GCC's
    // generated as and collect-ld shell wrappers cannot be executed by musl execv.
    args[n++] = "-B" BINUTILS;
    args[n++] = prefix;
    args[n++] = "-B/tc/bin/";
    args[n++] = "-B" GCC_LIB;
    args[n++] = "-B/tc/lib/";
    args[n++] = "--sysroot=/tc";
    args[n++] = "-static";
    args[n++] = "-no-pie";
    args[n++] = "-fno-pie";
    args[n++] = "-fcf-protection=none";
    args[n++] = "-fno-use-linker-plugin";
    args[n++] = "-Wl,--build-id=none";
    if (cpp) {
        args[n++] = "-isystem";
        args[n++] = CPP_INCLUDE;
        args[n++] = "-isystem";
        args[n++] = CPP_INCLUDE "/x86_64-linux-musl";
        args[n++] = "-isystem";
        args[n++] = CPP_INCLUDE "/backward";
    }
    if (argc > (int)(sizeof args / sizeof args[0]) - n) {
        fputs("gcc: preceding stage argument vector too large\n", stderr);
        return 2;
    }
    for (int i = 1; i < argc; ++i)
        args[n++] = argv[i];
    args[n] = NULL;
    execv(tool, args);
    perror(tool);
    return 127;
}
