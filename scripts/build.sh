#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
root="$PWD"
(cd crates/web && trunk build --release --dist "$root/dist" --locked)
cd crates/edge
worker-build --release
