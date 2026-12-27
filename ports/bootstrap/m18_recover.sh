#!/bootstrap/sh
# SPDX-License-Identifier: Apache-2.0
# Reject a bad input with the selected tools, interrupt publication, and use the
# retained binaries and libraries after a second boot of an independent disk copy.
set -eu
work=/persist/m18
profile=$( /bootstrap/cat "$work/profile" )
target=x86_64-unknown-linux-musl
export PATH=/bootstrap:/bin:/tc/bin:/linux LC_ALL=C TMPDIR=$work/recovery/tmp
export RUSTC=/bin/rustc LD_LIBRARY_PATH=/rs/lib:/lib CARGO_HOME=$work/recovery/cargo-home
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 CARGO_TERM_COLOR=never
export CARGO_TARGET_DIR=$work/recovery/target
llvm=$work/llvm-out/bin
gcc=$work/gcc-out/bin
cargo=$work/bin/cargo
case "$profile" in
    gcc) artifact=$work/gcc-out/stage3/cc1plus ;;
    backend) artifact=$llvm/llc ;;
    bootstrap) artifact=$work/bin/bootstrap ;;
    std)
        export ANOVA_RUST_STAGE=stage0
        for file in "$work/stage0/lib/rustlib/$target/lib/"libstd-*.rlib; do
            test -z "${artifact:-}" || exit 1
            artifact=$file
        done ;;
    rustc) export ANOVA_RUST_STAGE=stage2; artifact=$work/stage2/bin/rustc ;;
    toolchain) export ANOVA_RUST_STAGE=stage2; artifact=$cargo ;;
    cargo) artifact=$cargo ;;
    *) exit 2 ;;
esac
test -s "$artifact"
if test "$1" = interrupt; then
    mkdir "$work/recovery"
    mkdir "$TMPDIR" "$CARGO_HOME"
fi
cd "$work/recovery"

reject() {
    label=$1
    expected=$2
    marker=$3
    shift 3
    code=0
    "$@" > "$label.log" 2>&1 || code=$?
    printf '%s\n' "$code" > "$label.exit"
    test "$code" = "$expected"
    grep -q "$marker" "$label.log"
    printf '[M18:REJECT] %s exit=%s\n' "$label" "$code"
}

if test "$1" = interrupt; then
    case "$profile" in
        gcc)
            printf '#error m18_bad_c\n' > bad.c
            reject syntax 1 m18_bad_c "$gcc/gcc" -c bad.c -o bad.o
            printf 'extern "C" int m18_missing(); int main(){return m18_missing();}\n' > bad.cpp
            reject link 1 m18_missing "$gcc/g++" -pipe bad.cpp -o bad
            ;;
        backend)
            printf 'define invalid @broken() {}\n' > bad.ll
            reject ir 1 'error:' "$llvm/llc" -filetype=obj bad.ll -o bad.o
            reject link 1 m18_missing "$llvm/ld.lld" m18_missing.o -o bad
            ;;
        bootstrap) reject option 2 m18-invalid "$artifact" --m18-invalid ;;
        std|rustc|toolchain)
            printf 'compile_error!("m18_bad_rust"); fn main() {}\n' > bad.rs
            reject syntax 1 m18_bad_rust /bin/rustc --target "$target" bad.rs -o bad
            ;;
    esac
    case "$profile" in
        cargo|toolchain)
            mkdir bad-project
            printf '%s\n' '[package]' 'name = "missing-input"' 'version = "0.1.0"' \
                '[lib]' 'path = "lib.rs"' '[dependencies]' \
                'm18-unavailable = "=1.0.0"' > bad-project/Cargo.toml
            printf 'pub const VALUE: u8 = 42;\n' > bad-project/lib.rs
            reject offline 101 m18-unavailable "$cargo" build --offline \
                --manifest-path bad-project/Cargo.toml
            ;;
    esac
    test ! -e bad && test ! -e bad.o || exit 1
    /bin/m18-guard interrupt "$artifact"
    printf '[M18:INTERRUPTED] %s\n' "$profile"
    exit 0
fi

test "$1" = reuse
/bin/m18-guard resume "$artifact"
cmp -s "$artifact" recovered
case "$profile" in
    gcc)
        printf 'int answer(void) { return 42; }\n' > answer.c
        printf '%s\n' '#include <vector>' 'extern "C" int answer(void);' \
            'int main(){return std::vector<int>{answer()}[0] != 42;}' > main.cpp
        "$gcc/gcc" -pipe -c answer.c -o answer.o
        "$gcc/g++" -pipe -std=c++17 main.cpp answer.o -o consumer
        ./consumer ;;
    backend)
        "$llvm/llvm-config" --version
        printf 'define i32 @main() { ret i32 0 }\n' > good.ll
        "$llvm/llc" -filetype=obj good.ll -o main.o
        "$llvm/ld.lld" -r --threads=1 --no-mmap-output-file main.o -o combined.o
        /bin/gcc combined.o -o consumer
        ./consumer ;;
    bootstrap)
        "$artifact" --help > usage.txt
        grep -q 'x.py' usage.txt ;;
    std|rustc|toolchain)
        printf '%s\n' 'fn main() { assert_eq!(vec![20, 22].iter().sum::<i32>(), 42); }' > std.rs
        /bin/rustc --edition=2024 --target "$target" std.rs -o consumer
        ./consumer ;;
esac
case "$profile" in
    cargo|toolchain)
        mkdir src
        printf '%s\n' '[package]' 'name = "m18-consumer"' 'version = "0.1.0"' \
            'edition = "2024"' > Cargo.toml
        printf '%s\n' 'fn main(){ println!("cargo:rustc-env=ANSWER=42"); }' > build.rs
        printf '%s\n' 'fn main(){ assert_eq!(env!("ANSWER"), "42"); }' > src/main.rs
        "$cargo" generate-lockfile --offline
        "$cargo" build --frozen --offline -j1 --target "$target"
        "./target/$target/debug/m18-consumer" ;;
esac
printf '[M18:REUSED] %s\n' "$profile"
