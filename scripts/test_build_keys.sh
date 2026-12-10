#!/bin/bash
# CA: a build without the injected public keys MUST fail with a clear message; --features dev-keys must succeed.
set -u
cd "$(dirname "$0")/.."
unset IMMERSION_LICENSE_PUBLIC_KEY IMMERSION_UPDATER_PUBLIC_KEY
out=$(cargo check -p app-tauri 2>&1); rc=$?
[ $rc -ne 0 ] && echo "$out" | grep -q "IMMERSION_LICENSE_PUBLIC_KEY is not set" || { echo "FAIL: build without keys did not fail as expected"; exit 1; }
out=$(IMMERSION_LICENSE_PUBLIC_KEY=$(cat crates/app-tauri/dev-keys/DEV_license_public.key) cargo check -p app-tauri 2>&1); rc=$?
[ $rc -ne 0 ] && echo "$out" | grep -q "IMMERSION_UPDATER_PUBLIC_KEY is not set" || { echo "FAIL: build without the updater key did not fail as expected"; exit 1; }
cargo check -p app-tauri --features dev-keys >/dev/null 2>&1 || { echo "FAIL: --features dev-keys does not build"; exit 1; }
echo "OK: build fails without keys (licence and updater), succeeds with dev-keys"
