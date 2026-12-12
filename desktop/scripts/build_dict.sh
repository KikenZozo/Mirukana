#!/usr/bin/env bash
# Builds mirukana_vocab.sqlite3 (JMdict EN/FR/ES/DE/RU + KANJIDIC2 + Kanjium pitch accents), the same file the Windows
# script setup-jmdict.ps1 + `build_dict` produce. Works on Linux, macOS and Windows (Git Bash). Needs curl, unzip (or 7z), jq.
#   desktop/scripts/build_dict.sh [out-dir]          (run from the desktop/ directory)
set -euo pipefail
OUT="${1:-.}"
DICT=data/dict
mkdir -p "$DICT"
rel=$(curl -fsSL ${GITHUB_TOKEN:+-H "Authorization: Bearer $GITHUB_TOKEN"} https://api.github.com/repos/scriptin/jmdict-simplified/releases/latest)
extract() { # zip dest-dir — unzip where it exists, 7-Zip otherwise (Git Bash on Windows has no unzip)
  if command -v unzip >/dev/null 2>&1; then unzip -q -o "$1" -d "$2"; return; fi
  local z="$1" d="$2"
  if command -v cygpath >/dev/null 2>&1; then z=$(cygpath -w "$1"); d=$(cygpath -w "$2"); fi
  7z x -y "-o$d" "$z" >/dev/null
}
fetch() { # pattern target
  [ -s "$2" ] && return 0
  url=$(echo "$rel" | jq -r --arg p "$1" '[.assets[]|select((.name|test($p)) and (.name|test("\\.json\\.zip$")))][0].browser_download_url')
  [ "$url" != "null" ] || { echo "asset $1 not found" >&2; exit 1; }
  tmp=$(mktemp -d); curl -fsSL -o "$tmp/a.zip" "$url"; extract "$tmp/a.zip" "$tmp/x"
  mv "$(find "$tmp/x" -name '*.json' | head -n1)" "$2"; rm -rf "$tmp"
}
fetch '^jmdict-eng-[0-9]' "$DICT/jmdict-eng.json"
fetch '^jmdict-fre-[0-9]' "$DICT/jmdict-fre.json"
fetch '^jmdict-spa-[0-9]' "$DICT/jmdict-spa.json"
fetch '^jmdict-ger-[0-9]' "$DICT/jmdict-ger.json"
fetch '^jmdict-rus-[0-9]' "$DICT/jmdict-rus.json"
fetch '^kanjidic2-all-[0-9]' "$DICT/kanjidic2-all.json"
[ -s "$DICT/accents.txt" ] || curl -fsSL -o "$DICT/accents.txt" https://raw.githubusercontent.com/mifunetoshiro/kanjium/master/data/source_files/raw/accents.txt
cargo run --release -p mirukana-jp-core --example build_dict
[ "$OUT" = "." ] || mv mirukana_vocab.sqlite3 "$OUT/"
