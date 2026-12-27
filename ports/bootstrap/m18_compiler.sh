#!/bootstrap/sh
# SPDX-License-Identifier: Apache-2.0
# Build bootstrap, the musl sysroots and two compiler generations from the pinned release.
# The seed runs Cargo throughout. Each compiler builds its own target libraries.
set -eu
work=/persist/m18
target=x86_64-unknown-linux-musl
cd "$work/rust"
export PATH=/bootstrap:/bin:/tc/bin:/linux LC_ALL=C SOURCE_DATE_EPOCH=1758153600
export TMPDIR=$work/tmp CARGO_HOME=$work/cargo-home CARGO_NET_OFFLINE=true
export CC=/tc/bin/gcc CXX=/tc/bin/g++ AR=/tc/bin/ar RANLIB=/tc/bin/ranlib
export CFLAGS='--sysroot=/tc -g0 -pipe -fPIC -fcf-protection=none'
export CXXFLAGS="$CFLAGS"
export CARGO_INCREMENTAL=0 CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_OPT_LEVEL=s
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_PROFILE_RELEASE_LTO=false
unset ANOVA_RUST_STAGE RUSTFLAGS RUSTC_BOOTSTRAP
mkdir -p "$TMPDIR" "$CARGO_HOME" "$work/bin"
/bin/rustc -vV > "$work/seed-rustc.version"
/bin/cargo -V > "$work/seed-cargo.version"
grep -Fx 'release: 1.89.0' "$work/seed-rustc.version"
grep -F 'cargo 1.89.0 ' "$work/seed-cargo.version"

build() {
    label=$1
    command=$2
    shift 2
    log=$work/$label.log
    export CARGO_TARGET_DIR=$work/build-$label
    # Keep sysroot dependency metadata distinct from rustc's copies of the same crates.
    export __CARGO_DEFAULT_LIB_METADATA=$label-1.90.0
    printf '[M18:RUST] building %s\n' "$label"
    printf '\n[M18:RUST] starting %s\n' "$label" >> "$log"
    if /bin/cargo "$command" --offline --frozen --release -j1 --target "$target" \
        --config 'source.crates-io.replace-with="vendored"' \
        --config 'source.vendored.directory="/persist/m18/rust/vendor"' \
        "$@" >> "$log" 2>&1; then
        status=0
    else
        status=$?
    fi
    printf '%s\n' "$status" > "$work/$label.exit"
    if test "$status" -ne 0; then
        tail -n 30 "$log" >&2
        exit "$status"
    fi
}

publish() {
    test -s "$2"
    # Do not invalidate a completed compiler or sysroot on a resumed disk.
    if test -s "$3" && cmp -s "$2" "$3"; then
        if test "$1" = 644 || test -x "$3"; then
            rm -f "$3.next"
            return 0
        fi
    fi
    install -m "$1" "$2" "$3.next"
    cmp "$2" "$3.next"
    /bin/m18-guard publish "$3.next" "$3"
}

bootstrap() {
    export LZMA_API_STATIC=1
    build bootstrap build --manifest-path src/bootstrap/Cargo.toml --bin bootstrap
    unset LZMA_API_STATIC
    program=$CARGO_TARGET_DIR/$target/release/bootstrap
    "$program" --help > "$work/bootstrap.help"
    grep -q 'x.py' "$work/bootstrap.help"
    publish 755 "$program" "$work/bin/bootstrap"
}

# Select the ordinary application interface, with no compiler-private features enabled.
consume() (
    unset RUSTC_BOOTSTRAP RUSTFLAGS
    export ANOVA_RUST_STAGE=$1
    /bin/rustc --print sysroot > "$work/$1.sysroot"
    grep -Fx "$work/$1" "$work/$1.sysroot"
    /bin/rustc --edition=2024 --target "$target" consumer.rs -o "$work/$1-consumer"
    "$work/$1-consumer" > "$work/$1-consumer.txt"
    grep -Fx 'answer=42' "$work/$1-consumer.txt"
    publish 755 "$work/$1-consumer" "$work/$1/consumer"
)

sysroot() {
    prefix=$work/$1
    libs=$prefix/lib/rustlib/$target/lib
    mkdir -p "$libs/self-contained"
    # The CRT, musl libc and unwind archive remain inherited at every stage.
    for file in /rs/lib/rustlib/$target/lib/self-contained/*; do
        publish 644 "$file" "$libs/self-contained/$(basename "$file")"
    done
    export ANOVA_RUST_STAGE=$1-std
    export RUSTFLAGS="-Zunstable-options -Zinline-mir -Lnative=$libs/self-contained"
    RUSTFLAGS="$RUSTFLAGS --check-cfg=cfg(feature,values(any()))"
    if test "$1" != stage0; then
        RUSTFLAGS="$RUSTFLAGS -Cembed-bitcode=yes"
    fi
    build "$1-std" build --manifest-path library/Cargo.toml -p sysroot \
        --features sysroot/backtrace
    unset RUSTFLAGS
    for file in "$CARGO_TARGET_DIR/$target/release/deps/"*.rlib; do
        case "$file" in
            */libsysroot-*) continue ;;
        esac
        publish 644 "$file" "$libs/$(basename "$file")"
    done
    for name in core alloc std compiler_builtins proc_macro panic_abort panic_unwind test; do
        # An ambiguous wildcard also fails, preventing duplicate sysroot crates on resume.
        test -s "$libs/lib$name-"*.rlib
    done
    consume "$1"
    printf '[M18:RUST] published %s standard library\n' "$1"
}

compiler() {
    # The static driver and LLVM archives need a dynamic musl process to load proc macros.
    # Only rustc-main receives these final-link options. Host build scripts stay static.
    export ANOVA_RUST_STAGE=$1-rustc
    export RUSTFLAGS="-Zunstable-options -Zon-broken-pipe=kill -Csymbol-mangling-version=v0"
    build "$2-rustc" rustc --manifest-path Cargo.toml -p rustc-main --bin rustc-main \
        --features rustc-main/llvm -- -Ctarget-feature=-crt-static -Clink-self-contained=yes \
        -Clink-arg=-no-pie -Clink-arg=--icf=safe \
        -Clink-arg=--dynamic-linker=/lib/ld-musl-x86_64.so.1 -Clink-arg=--rpath=/rs/lib
    unset RUSTFLAGS
    mkdir -p "$work/$2/bin"
    publish 755 "$work/llvm-out/bin/lld" "$work/$2/bin/rust-lld"
    candidate=$CARGO_TARGET_DIR/$target/release/rustc-main
    LD_LIBRARY_PATH=/rs/lib:/lib "$candidate" --sysroot="$work/$2" -vV > "$work/$2-rustc.version"
    grep -Fx "commit-hash: $CFG_VER_HASH" "$work/$2-rustc.version"
    grep -Fx "host: $target" "$work/$2-rustc.version"
    grep -Fx "release: $CFG_RELEASE" "$work/$2-rustc.version"
    llvm_version=$("$LLVM_CONFIG" --version)
    grep -Fx "LLVM version: $llvm_version" "$work/$2-rustc.version"
    publish 755 "$candidate" "$work/$2/bin/rustc"
}

case "$1" in
    bootstrap) bootstrap ;;
    std|rustc)
        if test "$1" = rustc; then
            bootstrap
        fi
        export RUSTC_BOOTSTRAP=1 CFG_DISABLE_UNSTABLE_FEATURES=1
        export CFG_COMPILER_HOST_TRIPLE=$target CFG_LIBDIR_RELATIVE=lib
        export RUSTC_INSTALL_BINDIR=bin CFG_DEFAULT_CODEGEN_BACKEND=llvm
        CFG_RELEASE=$(cat src/version)
        CFG_RELEASE_CHANNEL=$(cat src/ci/channel)
        CFG_VER_HASH=$(sed -n '1p' git-commit-info)
        short=$(sed -n '2p' git-commit-info)
        CFG_VER_DATE=$(sed -n '3p' git-commit-info)
        export CFG_RELEASE CFG_RELEASE_CHANNEL CFG_VER_HASH CFG_VER_DATE
        export CFG_VERSION="$CFG_RELEASE ($short $CFG_VER_DATE)"
        sysroot stage0
        if test "$1" = rustc; then
            export LLVM_CONFIG=$work/llvm-out/bin/llvm-config LLVM_RUSTLLVM=1
            export REAL_LIBRARY_PATH_VAR=LD_LIBRARY_PATH LLVM_STATIC_STDCPP=/tc/lib/libstdc++.a
            export LLVM_LINKER_FLAGS='-L/tc/lib -L/tc/lib/gcc/x86_64-linux-musl/11.2.0'
            compiler stage0 stage1
            sysroot stage1
            compiler stage1 stage2
            sysroot stage2
        fi
        ;;
    *) printf 'Expected bootstrap, std or rustc\n' >&2; exit 2 ;;
esac
printf '[M18:RUST:BUILT] %s\n' "$1"
