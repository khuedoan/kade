#!/usr/bin/env bash
set -euo pipefail

host=$(rustc --print host-tuple)
tools="${KADE_COVERAGE_TOOLCHAIN:?Use just coverage}/lib/rustlib/$host/bin"
if [[ ${1:-} == run-test ]]; then
    shift
    # Empty test binaries have no counters for LLVM to relocate in continuous mode.
    sections=$("$tools/llvm-objdump" --section-headers "$1")
    if [[ $sections != *"__llvm_prf_cnts"* ]]; then
        export LLVM_PROFILE_FILE=${LLVM_PROFILE_FILE//%c/}
    fi
    exec "$@"
fi

root=$PWD/target/coverage
export CARGO_TARGET_DIR="$root/build"
export CARGO_INCREMENTAL=0
mkdir -p "$root"
out=$(mktemp -d "$root/run.XXXXXXXX")
echo "Coverage files in $out"
mkdir "$out/workspace" "$out/desktop" "$out/network"
bin="$CARGO_TARGET_DIR/debug"
export KADE_TEST_BIN_DIR="$bin"

# Continuous mode preserves counters when a test terminates a host or desktop.
export LLVM_PROFILE_FILE="$out/workspace/%c%m-%p.profraw"
cargo test --locked --workspace --tests \
    --config "target.$host.runner=['./tests/coverage.sh', 'run-test']" -- --test-threads=3
# A different Cargo feature set can replace a binary and lose its counters.
sha256sum "$bin/kade-desktop" "$bin/kade" > "$out/binaries.sha256"
for suite in desktop network; do
    export LLVM_PROFILE_FILE="$out/$suite/%c%m-%p.profraw"
    cargo exact "$suite"
    sha256sum --check "$out/binaries.sha256"
done

report() {
    local name=$1
    shift
    local profile="$out/$name.profdata"
    find "$@" -name '*.profraw' -type f -size +0c > "$out/$name.list"
    "$tools/llvm-profdata" merge -sparse -f "$out/$name.list" -o "$profile"
    "$tools/llvm-cov" report "$bin/kade-desktop" \
        --object="$bin/kade" \
        --instr-profile="$profile" \
        --ignore-filename-regex='(/tests/|/simulation[./]|/tests?\.rs|/build\.rs)' \
        "$PWD/crates" | tee "$out/$name.txt"
}
report desktop "$out/desktop"
report network "$out/network"
report combined "$out/workspace" "$out/desktop" "$out/network"
