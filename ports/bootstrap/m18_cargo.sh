#!/bootstrap/sh
# SPDX-License-Identifier: Apache-2.0
# Build the native archives and Cargo offline. Require a separate build with the new executable.

set -eu
work=/persist/m18
target=x86_64-unknown-linux-musl
cd "$work"
export PATH=/bootstrap:/bin:/tc/bin:/linux LC_ALL=C SOURCE_DATE_EPOCH=1758153600
export CARGO_HOME=$work/cargo-home CARGO_TARGET_DIR=$work/t TMPDIR=$work/tmp
export CARGO_NET_OFFLINE=true CARGO_INCREMENTAL=0
# Keep debug sections and the large debug-mode cargo rlib off the bounded work disk.
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_PROFILE_RELEASE_DEBUG=0
export CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_PROFILE_RELEASE_LTO=false
export CFG_RELEASE=1.90.0 CFG_RELEASE_CHANNEL=stable
export RUSTC=/bin/rustc CARGO_BUILD_JOBS=1 CARGO_TERM_COLOR=never
export LD_LIBRARY_PATH=/rs/lib:/lib
case "$1" in
    seed)
        unset ANOVA_RUST_STAGE
        /bin/rustc -vV > cargo-compiler.txt
        grep -Fx 'release: 1.89.0' cargo-compiler.txt
        ;;
    stage2)
        export ANOVA_RUST_STAGE=stage2
        test -x "$work/stage2/bin/rustc" && test -x "$work/stage2/bin/rust-lld" || exit 1
        /bin/rustc -vV > cargo-compiler.txt
        grep -Fx 'release: 1.90.0' cargo-compiler.txt
        ;;
    *) exit 2 ;;
esac
export CC=/tc/bin/gcc CXX=/tc/bin/g++ AR=/tc/bin/ar RANLIB=/tc/bin/ranlib
export CFLAGS='--sysroot=/tc -g0 -pipe -fPIC -fcf-protection=none'
export CXXFLAGS="$CFLAGS"

# Perl has generated C sources and headers. Build both libraries inside AnovaOS.
# Point openssl-sys at these files so it does not invoke Perl again.
export OPENSSL_DIR=$work/openssl OPENSSL_STATIC=1 OPENSSL_NO_VENDOR=1
export LIBZ_SYS_STATIC=1 LIBGIT2_NO_VENDOR=0 LIBSQLITE3_SYS_USE_PKG_CONFIG=0
mkdir -p "$TMPDIR" "$CARGO_HOME" "$CARGO_TARGET_DIR" bin native/lib openssl/lib

openssl_object() {
    object=$1
    shift
    if test -s "$object" && test -s "$object.receipt" &&
        current=$(sha256sum "$object") && test "$current" = "$(cat "$object.receipt")"; then
        return 0
    fi
    printf '%s\n' "$object" >> "$work/openssl-build.log"
    "$CC" --sysroot=/tc "$@" -o "$object.next" >> "$work/openssl-build.log" 2>&1
    /bin/m18-guard publish "$object.next" "$object"
    sha256sum "$object" > "$object.receipt"
}

openssl_archive() {
    # A new archive must contain exactly the recorded objects. Never update a stale copy.
    file=$OPENSSL_DIR/lib/$1
    rm -f "$file.next"
    "$AR" qcD "$file.next" "@$1.rsp" >> "$work/openssl-build.log" 2>&1
    "$RANLIB" -D "$file.next" >> "$work/openssl-build.log" 2>&1
    "$AR" t "$file.next" > "$1.members"
    sed 's!.*/!!' "$1.rsp" > "$1.expected"
    cmp "$1.expected" "$1.members"
    /bin/m18-guard publish "$file.next" "$file"
    printf '[M18:CARGO] built %s\n' "$file"
}

cd "$OPENSSL_DIR/src"
. ./commands.sh
cd "$work"

# Reuse the target directory on resumption and retain all compiler diagnostics.
printf '%s\n' '[M18:CARGO] building cargo@0.91.0 offline'
printf '%s\n' '[M18:CARGO] starting build' >> cargo-build.log
if /bin/cargo build --manifest-path cargo/Cargo.toml --offline --frozen --release -j1 \
    --config 'source.crates-io.replace-with="vendored"' \
    --config 'source.vendored.directory="/persist/m18/vendor"' \
    --target "$target" --features all-static -p cargo@0.91.0 --bin cargo \
    >> cargo-build.log 2>&1; then
    status=0
else
    status=$?
fi
printf '%s\n' "$status" > cargo-build.exit
if test "$status" -ne 0; then
    tail -n 30 cargo-build.log >&2
    exit "$status"
fi

# Retain the actual native archives emitted by each bundled build script.
# More than one match also fails, so stale copies cannot stand in for the current build.
native_archive() {
    output=native/lib/lib$1.a
    files=$(find "$CARGO_TARGET_DIR/$target/release/build" -type f -name "lib$1.a")
    set -- $files
    test "$#" = 1 && test -s "$1" || exit 1
    install -m 644 "$1" "$output.next"
    cmp -s "$1" "$output.next"
    /bin/m18-guard publish "$output.next" "$output"
}
for library in curl git2 nghttp2 sqlite3 ssh2 z; do
    native_archive "$library"
done

# Only publish after this Cargo and the selected rustc have built a separate offline graph.
candidate=bin/.cargo-next
install -m 755 "$CARGO_TARGET_DIR/$target/release/cargo" "$candidate"
cmp -s "$CARGO_TARGET_DIR/$target/release/cargo" "$candidate"
"$candidate" -V > cargo-version.txt
grep -Fx 'cargo 1.90.0 (840b83a10 2025-07-30)' cargo-version.txt
export CARGO_TARGET_DIR=$work/cargo-consumer-target CARGO_PROFILE_DEV_DEBUG=0
"$candidate" build --manifest-path cargo/Cargo.toml --offline --frozen -j1 \
    --config 'source.crates-io.replace-with="vendored"' \
    --config 'source.vendored.directory="/persist/m18/vendor"' \
    --target "$target" --lib -p cargo-platform@0.3.1 >> cargo-consumer.log 2>&1
debug=$CARGO_TARGET_DIR/$target/debug
/bin/rustc --target "$target" --edition=2024 cargo-consumer.rs -L "dependency=$debug/deps" \
    --extern "cargo_platform=$debug/libcargo_platform.rlib" -o cargo-consumer
./cargo-consumer > cargo-consumer.txt
grep -Fx 'cargo subset ok' cargo-consumer.txt
install -m 755 cargo-consumer bin/cargo-consumer.next
cmp -s cargo-consumer bin/cargo-consumer.next
/bin/m18-guard publish bin/cargo-consumer.next bin/cargo-consumer
/bin/m18-guard publish "$candidate" bin/cargo
printf '%s\n' '[M18:CARGO:BUILT] /persist/m18/bin/cargo'
