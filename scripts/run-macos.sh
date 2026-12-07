#!/usr/bin/env bash
# Build, ad-hoc sign with the hypervisor entitlement, and run on Apple Silicon.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release
codesign --force --sign - --entitlements hvf.entitlements target/release/microvmm
exec target/release/microvmm "$@"
