#!/bootstrap/sh
# SPDX-License-Identifier: Apache-2.0
# Execute the selected LLVM graph on the guest disk. Reuse only a verified output prefix.
set -efu
PATH=/bootstrap:/tc/bin:/linux
LC_ALL=C
SOURCE_DATE_EPOCH=1758153600
build=/persist/m18/llvm-out
TMPDIR=$build/tmp
export PATH LC_ALL SOURCE_DATE_EPOCH TMPDIR
cd "$build"

fail() {
    printf '[M18:BACKEND:FAIL] %s\n' "$1" >&2
    exit 1
}

publish() {
    /bin/m18-guard publish "$1.next" "$1" || fail "cannot publish $1"
}

# Only the host's immutable run and its own stopped disk copies may be resumed.
# Bind the ordered recipe to all staged sources, generated headers and response files.
# Each later line binds one output path and its bytes to a step. A torn trailing line
# never counts as a completed step.
read -r total expected < plan || fail 'missing build plan'
identity=$(sha256sum inputs.sha256) || fail 'cannot read input inventory'
test "${identity%% *}" = "$expected" || fail 'build plan changed'
sha256sum -cs inputs.sha256 || fail 'LLVM inputs changed'
printf '%s\n' "$identity" > checkpoint.next
replaying=0
if test -f checkpoint; then
    exec 3< checkpoint
    if IFS= read -r old <&3 && test "$old" = "$identity"; then
        replaying=1
    else
        exec 3<&-
    fi
fi
if test "$replaying" -eq 0; then
    publish checkpoint
fi

valid_output() {
    test -f "$1" && test -s "$1" || return 1
    case "$1" in
        bin/*) test -x "$1" || return 1 ;;
    esac
    return 0
}

index=0
step() {
    index=$((index + 1))
    output=$1
    shift
    if test "$replaying" -eq 1; then
        if IFS= read -r saved <&3 && valid_output "$output" \
            && current=$(sha256sum "$output") && test "$current" = "$saved"; then
            printf '%s\n' "$current" >> checkpoint.next
            return 0
        fi
        # Replace the old journal with the verified prefix before any rebuild.
        # An interrupted repair must never trust stale dependants on the next boot.
        exec 3<&-
        publish checkpoint
        replaying=0
    fi
    printf '[M18:BACKEND] %s/%s %s\n' "$index" "$total" "$output"
    if test -e "$output.next"; then
        rm -f "$output.next"
    fi
    printf '[M18:BACKEND] %s %s\n' "$index" "$output" >> backend.log
    if "$@" >> backend.log 2>&1; then
        status=0
    else
        status=$?
    fi
    printf '%s %s %s\n' "$index" "$status" "$output" >> backend.exit
    if test "$status" -ne 0; then
        tail -n 30 backend.log >&2
        fail "$output"
    fi
    valid_output "$output.next" || fail "invalid output $output"
    publish "$output"
    sha256sum "$output" >> checkpoint || fail "cannot record $output"
}

. ./commands.sh
test "$index" -eq "$total" || fail 'incomplete LLVM build graph'
if test "$replaying" -eq 1; then
    exec 3<&-
    publish checkpoint
fi

# Ask the guest's own llvm-config for the compiler interface. It must locate both
# include trees and exactly the static closure inferred from the release's CMake table.
config=$build/bin/llvm-config
test "$("$config" --version)" = 20.1.8 || fail 'unexpected LLVM version'
test "$("$config" --host-target)" = x86_64-unknown-linux-musl || fail 'LLVM target mismatch'
test "$("$config" --targets-built)" = X86 || fail 'incorrect LLVM target selection'
test "$("$config" --libdir)" = "$build/lib" || fail 'LLVM library path mismatch'
cxxflags=$("$config" --cxxflags)
case " $cxxflags " in
    *" -I/persist/m18/llvm-src/llvm/include -I$build/include "*) ;;
    *) fail 'LLVM headers outside the guest development tree' ;;
esac
# The generated component list contains only the names requested by rustc_llvm.
read -r selected < components
set -- $selected
archives=$("$config" --link-static --libfiles "$@")
printf '%s\n' $archives > archive-paths
sort archive-paths > sorted-paths
cmp rustc-libs sorted-paths || fail 'LLVM static archive selection changed'
"$config" --version --host-target --targets-built --cxxflags --ldflags > interface.next
"$config" --link-static --libs --system-libs "$@" >> interface.next
"$build/bin/llc" --version >> interface.next
"$build/bin/ld.lld" --version >> interface.next
publish interface
printf '[M18:BACKEND:BUILT] commands=%s\n' "$index"
