#!/bootstrap/sh
# SPDX-License-Identifier: Apache-2.0
# Build Cargo's platform library offline and relink its consumer on the retained work disk.
set -u
PATH=/bootstrap:/bin:/linux
src=/m18-stage0
work=/persist/stage0
TMPDIR=$work/tmp
CARGO_TARGET_DIR=$work/target
export PATH TMPDIR CARGO_TARGET_DIR
export CARGO_NET_OFFLINE=true CARGO_PROFILE_DEV_DEBUG=0 LC_ALL=C

fail() {
    printf '[M18:STAGE0:FAIL] cargo-platform %s\n' "$1" >&2
    exit 1
}

/bin/rustc -vV && /bin/cargo -V || fail 'seed versions'
case "$1" in
    build)
        mkdir "$work" && cd "$work" && mkdir tmp && mkdir .cargo || fail 'fresh workspace'
        printf '%s\n' '[source.crates-io]' 'replace-with = "offline"' '[source.offline]' \
            'directory = "/m18-stage0/vendor"' > .cargo/config.toml || fail 'offline config'
        /bin/cargo build --offline --frozen -j1 --lib -p cargo-platform@0.3.1 \
            --manifest-path "$src/platform/Cargo.toml" || fail 'offline platform build'
        /bin/rustc --edition=2024 "$src/cargo_subset.rs" -L dependency=target/debug/deps \
            --extern cargo_platform=target/debug/libcargo_platform.rlib -o probe &
        compiler=$!
        printf '[M18:STAGE0:ACTIVE] rustc\n'
        if ! IFS= read -r request || test "$request" != ping \
            || ! kill -0 "$compiler" || test -s probe; then
            wait "$compiler"
            fail 'live rustc UART request'
        fi
        printf '[M18:STAGE0:PONG] compiler-live=true\n'
        wait "$compiler" && ./probe || fail 'platform consumer'
        printf '[M18:PLATFORM:BUILT] serde=ok platform=ok\n'
        ;;
    recover)
        cd "$work" || fail 'missing work directory'
        /bin/rustc --edition=2024 "$src/cargo_subset.rs" -L dependency=target/debug/deps \
            --extern cargo_platform=target/debug/libcargo_platform.rlib -o relinked \
            || fail 'persisted platform relink'
        ./probe && ./relinked || fail 'retained platform consumer'
        printf '[M18:PLATFORM:RECOVERY] relink=ok\n'
        ;;
    *) fail 'expected build or recover' ;;
esac
