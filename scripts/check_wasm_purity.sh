#!/bin/bash
# Guard rail for the web target: `immersion-core` must stay portable. Fails if a forbidden dependency or API
# comes back — directly (Cargo.toml, source) or anywhere in its normal dependency tree.
set -u
cd "$(dirname "$0")/.."
CORE=crates/core
fail=0
bad() { echo "PURITY FAIL: $*"; fail=1; }

# 1. direct dependencies declared in core/Cargo.toml (everything before [dev-dependencies])
deps=$(sed '/^\[dev-dependencies\]/,$d' $CORE/Cargo.toml | grep -vE '^\s*#')
for crate in rusqlite reqwest tauri tokio walkdir; do
  echo "$deps" | grep -qiE "^\s*$crate\b|\"?$crate\"?\s*=" && bad "core/Cargo.toml depends directly on \`$crate\`"
done

# 2. forbidden APIs in the core sources
for pat in 'tauri::' 'rusqlite' 'reqwest' 'tokio::' 'std::fs' 'std::net' 'std::thread' 'std::process' 'std::time::Instant' 'SystemTime'; do
  hits=$(grep -rn --include='*.rs' -F "$pat" $CORE/src | grep -v '^\S*:\s*[0-9]*:\s*//' | head -3)
  [ -n "$hits" ] && bad "core/src uses \`$pat\`: $hits"
done

# 3. nothing native anywhere in the resolved (normal) dependency tree, transitively
tree=$(cargo tree -p immersion-core --edges normal --prefix none 2>/dev/null | awk '{print $1}' | sort -u)
for crate in rusqlite reqwest tokio tauri mio hyper walkdir libsqlite3-sys; do
  echo "$tree" | grep -qx "$crate" && bad "\`$crate\` is in core's dependency tree"
done

# 3b. the command layer (shared by the desktop shell and the web build) is held to the same rules
for pkg in immersion-commands; do
  t=$(cargo tree -p $pkg --edges normal --prefix none 2>/dev/null | awk '{print $1}' | sort -u)
  for crate in rusqlite reqwest tokio tauri mio hyper walkdir libsqlite3-sys; do
    echo "$t" | grep -qx "$crate" && bad "\`$crate\` is in $pkg's dependency tree"
  done
done

# 4. it really builds for the web target (core, the command layer, and the bindings crate)
for pkg in immersion-core immersion-commands immersion-web; do
  cargo check -q -p $pkg --target wasm32-unknown-unknown 2>&1 || bad "cargo check -p $pkg --target wasm32-unknown-unknown failed"
done

[ $fail -eq 0 ] && echo "OK: immersion-core and immersion-commands are portable (no rusqlite/reqwest/tauri/tokio/walkdir, no std::fs/net/thread; wasm32 builds)"
exit $fail
