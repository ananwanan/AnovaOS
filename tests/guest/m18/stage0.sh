#!/bootstrap/sh
# SPDX-License-Identifier: Apache-2.0
# Use the prescribed offline Rust seed, then reuse the persisted lexer after two real errors.
set -u
PATH=/bootstrap:/bin:/linux
src=/m18-stage0
work=/persist/stage0
TMPDIR=$work/tmp
CARGO_TARGET_DIR=$work/target
export PATH TMPDIR CARGO_TARGET_DIR
export CARGO_NET_OFFLINE=true LC_ALL=C

fail() {
    printf '[M18:STAGE0:FAIL] %s\n' "$1" >&2
    exit 1
}

/bin/rustc -vV && /bin/cargo -V || fail 'seed versions'
case "$1" in
    build)
        mkdir "$work" && cd "$work" && mkdir tmp && mkdir .cargo || fail 'fresh workspace'
        printf '%s\n' '[source.crates-io]' 'replace-with = "offline"' '[source.offline]' \
            'directory = "/m18-stage0/vendor"' > .cargo/config.toml || fail 'offline config'
        /bin/rustc --edition=2024 "$src/seed.rs" -o seed &
        compiler=$!
        printf '[M18:STAGE0:ACTIVE] rustc\n'
        if ! IFS= read -r request || test "$request" != ping \
            || ! kill -0 "$compiler" || test -s seed; then
            wait "$compiler"
            fail 'live rustc UART request'
        fi
        printf '[M18:STAGE0:PONG] compiler-live=true\n'
        wait "$compiler" && ./seed || fail 'rustc std application'
        /bin/cargo build --offline --frozen --manifest-path "$src/lexer/Cargo.toml" \
            || fail 'offline lexer build'
        ./target/debug/check-lexer || fail 'lexer execution'
        printf '[M18:STAGE0:BUILT] std=ok cargo=ok lexer=ok\n'
        ;;
    recover)
        cd "$work" || fail 'missing work directory'
        /bin/rustc "$src/bad.rs" -o seed > syntax.log 2>&1
        test "$?" = 1 || fail 'invalid Rust source status'
        /bin/cargo build --offline --manifest-path "$src/cargo-dependency/Cargo.toml" \
            > dependency.log 2>&1
        test "$?" = 101 || fail 'unavailable Cargo dependency status'
        set -- target/debug/deps/librustc_lexer-*.rlib
        test "$#" = 1 && test -s "$1" || fail 'ambiguous lexer library'
        /bin/rustc --edition=2024 "$src/lexer/src/main.rs" --extern "rustc_lexer=$1" \
            -L dependency=target/debug/deps -o relinked || fail 'persisted lexer relink'
        ./target/debug/check-lexer && ./relinked || fail 'recovery execution'
        # The std fixture writes its result in its cwd. Leave the original disk bytes untouched.
        (cd /tmp && "$work/seed") || fail 'retained std execution'
        cmp -s seed-result.txt /tmp/seed-result.txt || fail 'retained std data'
        printf '[M18:STAGE0:RECOVERY] syntax=1 dependency=101 relink=ok\n'
        ;;
    *) fail 'expected build or recover' ;;
esac
