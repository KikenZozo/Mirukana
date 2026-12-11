#!/bin/bash
# End-to-end scenario for CI (Linux): needs xvfb, strace, webkit2gtk-driver, tauri-driver, ffmpeg and a build:
#   cargo build -p app-tauri --features custom-protocol,dev-keys
# No external network is used: AniList and the dictionary server are local mocks.
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
W=${SMOKE_DIR:-/tmp/immersion-e2e}; rm -rf "$W"; mkdir -p "$W/home" "$W/addon/media" "$W/tokens"
export SMOKE_DIR=$W APP=${APP:-$ROOT/target/debug/app-tauri} TOKENS_DIR=$W/tokens
export HOME=$W/home XDG_DATA_HOME=$W/home/data XDG_CONFIG_HOME=$W/home/cfg XDG_CACHE_HOME=$W/home/cache
export IMMERSION_DISABLE_MPV=1   # this scenario tests the webview's own <video> player; mpv has its own scenario below
export WEBKIT_DISABLE_COMPOSITING_MODE=1 WEBKIT_DISABLE_DMABUF_RENDERER=1 LIBGL_ALWAYS_SOFTWARE=1 DISPLAY=:77
export IMMERSION_ANILIST_ENDPOINT=http://127.0.0.1:7002/ IMMERSION_DICT_MANIFEST_URL=http://127.0.0.1:7002/dict/manifest.json IMMERSION_ID_MAP_ENDPOINT=http://127.0.0.1:7002
L="$ROOT/target/debug/licensectl"; K=$ROOT/crates/app-tauri/dev-keys/DEV_license_secret.key
"$L" issue $K lifetime > $W/tokens/lifetime.txt; "$L" issue $K monthly -2 > $W/tokens/monthly_grace.txt; "$L" issue $K monthly -4 > $W/tokens/monthly_expired.txt
ffmpeg -y -loglevel error -f lavfi -i testsrc=duration=30:size=640x360:rate=24 -f lavfi -i "sine=frequency=440:duration=30" -c:v libvpx -b:v 400k -c:a libopus $W/addon/media/test.webm
printf '1\n00:00:01,000 --> 00:00:08,000\nこれは日本語の字幕です。\n' > $W/addon/media/test.ja.srt
printf '1\n00:00:01,000 --> 00:00:08,000\nThis is a Japanese subtitle.\n' > $W/addon/media/test.en.srt
Xvfb :77 -screen 0 1280x800x24 >/dev/null 2>&1 & XV=$!; sleep 2
python3 $ROOT/scripts/mock_services.py & MS=$!
(cd $W/addon && $ROOT/target/debug/examples/hello_world > $W/addon.log 2>&1 &)
sleep 1
strace -f -tt -e trace=connect -o $W/net.strace tauri-driver > $W/driver.log 2>&1 & sleep 2
python3 $ROOT/scripts/smoke_linux.py E; RC=$?
pkill tauri-driver; pkill WebKitWebDriver; pkill hello_world; kill $MS $XV 2>/dev/null
# C1 audit: only loopback may have been contacted
BAD=$(grep -E "connect\(" $W/net.strace | grep -E "AF_INET6?" | grep -vE '127\.0\.0\.1|::1' | head -3)
if [ -n "$BAD" ]; then echo "NON-LOOPBACK CONNECT: $BAD"; RC=1; fi
exit $RC
