#!/usr/bin/env bash
# Run cargo on a memory-constrained machine (e.g. a 12 GB SBC sharing RAM with other tools).
# GPUI pulls in very large crates (ash, wgpu, ...) whose compilation can exhaust RAM.
# - at most 2 parallel jobs (override with JOBS=n)
# - the build is the OOM killer's first choice, so it dies instead of your editor/shell
# usage: scripts/lowmem-cargo.sh build -p opendeckos
echo 1000 > /proc/self/oom_score_adj 2>/dev/null || true
export CARGO_BUILD_JOBS="${JOBS:-2}"
exec nice -n 10 cargo "$@"
