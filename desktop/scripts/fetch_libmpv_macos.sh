#!/usr/bin/env bash
# Downloads a prebuilt Intel (x86_64) libmpv for macOS into the folder given as $1 (default: libmpv-mac), ready to be bundled in
# Mirukana.app/Contents/Frameworks. Source: media-kit/libmpv-darwin-build (mpv 0.36, FFmpeg 6.0, libass 0.17.1, built without GPL parts).
# "full" = every FFmpeg decoder, demuxer and protocol (the "default" flavour is a small subset), still without GPL code.
# The archive is pinned by version and SHA-256. Must run on macOS (install_name_tool, codesign).
set -euo pipefail
OUT="${1:-libmpv-mac}"
VERSION="v0.7.3"
FLAVOR="macos-amd64-video-full"
SHA256="a80df4079e8a15db2237993bd4787fdd87ecb1e3c36de5dd832f4e4385f77704"
URL="https://github.com/media-kit/libmpv-darwin-build/releases/download/$VERSION/libmpv-libs_${VERSION}_${FLAVOR}.tar.gz"

rm -rf "$OUT"; mkdir -p "$OUT"
TMP="$(mktemp -d)"
curl -fsSL --retry 4 -o "$TMP/libmpv.tar.gz" "$URL"
echo "$SHA256  $TMP/libmpv.tar.gz" | shasum -a 256 -c -
tar -xzf "$TMP/libmpv.tar.gz" -C "$TMP"
cp "$TMP"/libmpv-libs_*/*.dylib "$OUT/"
rm -rf "$TMP"

# The libraries refer to each other as @rpath/…, but their run paths point into the build machine's /nix/store: make them look next to
# themselves, then sign again (ad hoc) because editing a library invalidates its signature.
for f in "$OUT"/*.dylib; do
  install_name_tool -add_rpath @loader_path "$f" 2>/dev/null || true
  codesign --force -s - "$f"
done

cat > "$OUT/LIBMPV-NOTICE.txt" <<NOTICE
libmpv for macOS (Intel) — prebuilt by https://github.com/media-kit/libmpv-darwin-build ($VERSION, flavour $FLAVOR).
mpv 0.36 (LGPL-2.1+ build, no GPL components), FFmpeg 6.0 (LGPL), libass, FreeType, HarfBuzz, FriBidi, dav1d, mbedTLS and others,
each under its own licence. Corresponding sources: the repositories of those projects and the build recipe of the repository above.
NOTICE
ls -la "$OUT"
