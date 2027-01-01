#!/bootstrap/sh
# SPDX-License-Identifier: Apache-2.0
# Build three GCC/G++ toolsets in fresh guest object trees, retain the previous
# stages only after validating their source bytes, then publish after both consumers run.
set -eu
root=/persist/m18
src=$root/gcc-source
math=$root/gcc-math
out=$root/gcc-out
drivers=$out/bin
work=$root/gcc-work
candidate=$out/pending
tools='xgcc xg++ cc1 cc1plus collect2 specs'
products="$tools c.elf cpp.elf"
seed_path=/bootstrap:/tc/bin:/bin:/linux
export PATH=$seed_path LC_ALL=C SOURCE_DATE_EPOCH=1627421400
export TMPDIR=$root/gcc-tmp CONFIG_SITE=/dev/null CONFIG_SHELL=/bootstrap/sh SHELL=/bootstrap/sh
export CFLAGS='-O1 -g0 -pipe -fcf-protection=none'
export CXXFLAGS="$CFLAGS" LDFLAGS='-static -s -Wl,--build-id=none'
unset GCC_EXEC_PREFIX COMPILER_PATH LIBRARY_PATH ANOVA_GCC_STAGE
cd "$root"
mkdir -p "$TMPDIR" "$out"

fail() {
    printf '[M18:GCC:BUILD:FAIL] %s\n' "$*" >&2
    exit 1
}

# Never feed a partially written object to make on a later boot. Preserve the
# old tree and its diagnostics on the copy, as well as on the stopped parent disk.
preserve() {
    if test -e "$1"; then
        saved=$(mktemp -d "$root/gcc-interrupted.XXXXXX")
        mv "$1" "$saved/$2"
        printf '[M18:GCC] retained interrupted %s at %s\n' "$2" "$saved"
    fi
}

publish() {
    test -s "$2" || fail "empty input $2"
    install -m "$1" "$2" "$3.next"
    cmp -s "$2" "$3.next" || fail "copy of $2"
    /bin/m18-guard publish "$3.next" "$3"
}

# Validate the actual staged source and arithmetic files before any sealed stage is reused.
# Hashing INPUTS.json alone does not detect a changed file on a retained guest disk.
sha256sum -c gcc-inputs.sha256 > /dev/null || fail 'source or arithmetic inputs changed'

# A stable CC/CXX path keeps stage-specific paths out of configargs.h. Build the
# launcher with the inherited guest compiler before invoking any release scripts.
if test ! -d "$drivers"; then
    preserve gcc-driver.next launcher
    mkdir gcc-driver.next
    /tc/bin/gcc -std=c11 -O2 -pipe -static -no-pie -fno-pie -fcf-protection=none \
        -Wl,--build-id=none m18_gcc_driver.c -o gcc-driver.elf
    for alias in gcc cc g++; do
        publish 755 gcc-driver.elf "gcc-driver.next/$alias"
    done
    mv gcc-driver.next "$drivers"
fi
for alias in gcc cc g++; do
    test -x "$drivers/$alias" && cmp -s gcc-driver.elf "$drivers/$alias" \
        || fail "incomplete launcher $alias"
done

select_stage() {
    export ANOVA_GCC_STAGE="$1" PATH="$drivers:$seed_path"
    export CC="$drivers/gcc" CXX="$drivers/g++"
    for file in $tools; do
        test -s "$out/$1/$file" || fail "$1 missing $file"
        test "$file" = specs || test -x "$out/$1/$file" || fail "$1 cannot execute $file"
    done
    test "$("$CC" -dumpfullversion)" = 11.2.0 || fail "$1 gcc version"
    test "$("$CXX" -dumpfullversion)" = 11.2.0 || fail "$1 g++ version"
    test "$("$CC" -print-prog-name=cc1)" = "$out/$1/cc1" || fail "$1 cc1"
    test "$("$CXX" -print-prog-name=cc1plus)" = "$out/$1/cc1plus" || fail "$1 cc1plus"
    test "$("$CXX" -print-prog-name=collect2)" = "$out/$1/collect2" || fail "$1 collect2"
    test "$("$CC" -print-prog-name=as)" = /m18-gcc/tools/as || fail "$1 assembler"
    test "$("$CXX" -print-prog-name=real-ld)" = /m18-gcc/tools/real-ld || fail "$1 linker"
}

run_phase() {
    phase=$1
    shift
    if "$@" </dev/null > "$phase.log" 2>&1; then
        status=0
    else
        status=$?
    fi
    printf '%s\n' "$status" > "$phase.exit"
    if test "$status" -ne 0; then
        tail -n 30 "$phase.log" >&2
        fail "$stage $phase exited $status"
    fi
}

# The same M18.1 C and C++ programs run under all three compiler generations.
# Keep verbose invocation records beside the object tree, outside the export.
consumer() {
    run_phase "$1-compile" "$2" -v -O2 -pipe "-std=$3" -c "$root/stage1.$1" -o "$1.o"
    run_phase "$1-link" "$2" -v -s -Wl,-debug "$1.o" -o "$1.elf"
    grep -Fq " $candidate/$4 " "$1-compile.log" || fail "$stage $1 frontend"
    grep -Fq ' /m18-gcc/tools/as ' "$1-compile.log" || fail "$stage $1 assembler"
    grep -Fq " $candidate/collect2 " "$1-link.log" || fail "$stage $1 collect2"
    grep -Fq 'ld_file_name        = /m18-gcc/tools/real-ld' "$1-link.log" \
        || fail "$stage $1 linker"
    publish 755 "$1.elf" "$candidate/$1.elf"
}

execute() {
    status=0
    result=$("$1/$2.elf") || status=$?
    test "$status" = "$3" && test "$result" = "stage1-$2=42" \
        || fail "$stage $2 consumer exited $status with '$result'"
    printf '[M18:GCC] %s %s exit=%s output=%s\n' "$stage" "$2" "$status" "$result"
}

inputs() {
    printf 'stage=%s\ncompiler=%s\nCC=%s\nCXX=%s\n' "$stage" "$previous" "$CC" "$CXX"
    sha256sum gcc-inputs.sha256 gcc-source/INPUTS.json gcc-math/INPUTS.json \
        m18_gcc.sh m18_gcc_driver.c \
        stage1.c stage1.cpp gcc-out/bin/gcc gcc-out/bin/g++
    if test "$previous" = seed; then
        sha256sum /tc/bin/gcc /tc/bin/g++
    else
        sha256sum "gcc-out/$previous/SHA256SUMS"
    fi
}

object_manifest() (
    cd "$1/gcc"
    sha256sum $tools
)

stage_manifest() (
    cd "$1"
    sha256sum inputs.txt $products
)

build_stage() {
    stage=$1
    previous=$2
    objects=$root/gcc-objects-$stage
    if test "$previous" = seed; then
        export CC=/tc/bin/gcc CXX=/tc/bin/g++ PATH=$seed_path
        unset ANOVA_GCC_STAGE
    else
        select_stage "$previous"
    fi
    export CC_FOR_BUILD=$CC CXX_FOR_BUILD=$CXX
    inputs > "$TMPDIR/inputs"
    if test -d "$out/$stage"; then
        # Bind retained tools to the preceding generation, both source inventories
        # and this recipe. A directory name alone is never a checkpoint.
        cmp -s "$TMPDIR/inputs" "$out/$stage/inputs.txt" || fail "$stage input change"
        stage_manifest "$out/$stage" > "$TMPDIR/checksum"
        cmp -s "$TMPDIR/checksum" "$out/$stage/SHA256SUMS" || fail "$stage changed"
        select_stage "$stage"
        execute "$out/$stage" c 17
        execute "$out/$stage" cpp 23
        printf '[M18:GCC] retaining %s\n' "$stage"
        return
    fi
    if test ! -d "$objects"; then
        # Keep the build path identical for stage2 and stage3 without reusing any
        # other stage's objects. A sealed successful make can survive an interruption
        # between writing its manifest and renaming the tree.
        if test ! -f "$work/outputs.sha256"; then
            preserve "$work" "$stage"
            mkdir "$work"
            cd "$work"
            printf '[M18:GCC] building %s with %s\n' "$stage" "$previous"
            publish 644 "$TMPDIR/inputs" input
            run_phase configure /bootstrap/sh "$src/configure" \
                --srcdir="$src" --cache-file=/dev/null \
                --build=x86_64-linux-musl --host=x86_64-linux-musl --target=x86_64-linux-musl \
                --prefix="$root/gcc-local" --with-sysroot=/tc \
                --with-gmp="$math" --with-mpfr="$math" --with-mpc="$math" \
                --enable-languages=c,c++ --disable-bootstrap --disable-multilib \
                --disable-nls --disable-shared --disable-lto --without-isl
            run_phase make /tc/bin/make -j1 SHELL=/bootstrap/sh all-gcc
            object_manifest "$work" > outputs.next
            /bin/m18-guard publish outputs.next outputs.sha256
            cd "$root"
        fi
        mv "$work" "$objects"
    fi
    cmp -s "$TMPDIR/inputs" "$objects/input" || fail "$stage object input change"
    test "$(cat "$objects/configure.exit")" = 0 && test "$(cat "$objects/make.exit")" = 0 \
        || fail "$stage incomplete object tree"
    object_manifest "$objects" > "$TMPDIR/checksum"
    cmp -s "$TMPDIR/checksum" "$objects/outputs.sha256" || fail "$stage object change"

    preserve "$candidate" "$stage-publish"
    mkdir "$candidate"
    publish 644 "$objects/input" "$candidate/inputs.txt"
    for file in $tools; do
        mode=755
        if test "$file" = specs; then mode=644; fi
        publish "$mode" "$objects/gcc/$file" "$candidate/$file"
    done
    select_stage pending
    preserve "$objects/consumer" "$stage-consumer"
    mkdir "$objects/consumer"
    cd "$objects/consumer"
    consumer c "$CC" c11 cc1
    consumer cpp "$CXX" c++17 cc1plus
    execute "$candidate" c 17
    execute "$candidate" cpp 23
    cd "$root"
    stage_manifest "$candidate" > "$candidate/manifest.next"
    /bin/m18-guard publish "$candidate/manifest.next" "$candidate/SHA256SUMS"
    mv "$candidate" "$out/$stage"
    select_stage "$stage"
    printf '[M18:GCC] published %s\n' "$stage"
}

build_stage stage1 seed
build_stage stage2 stage1
build_stage stage3 stage2

# Report all differences and both hashes, including mismatches that prevent
# the host from treating this attempt as a successful, repeatable bootstrap.
different=0
for file in $products; do
    sha256sum "$out/stage2/$file" "$out/stage3/$file"
    if cmp -s "$out/stage2/$file" "$out/stage3/$file"; then
        printf '%s identical\n' "$file"
    else
        result=$?
        test "$result" -eq 1 || fail "cannot compare $file"
        printf '%s different\n' "$file"
        different=1
    fi
done > "$root/gcc-comparison.next"
/bin/m18-guard publish "$root/gcc-comparison.next" "$out/comparison.txt"
cat "$out/comparison.txt"
test "$different" -eq 0 || fail 'stage2 and stage3 outputs differ'
printf '[M18:GCC:BUILT] stage1 stage2 stage3\n'
