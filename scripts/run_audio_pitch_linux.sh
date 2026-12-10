#!/bin/bash
# Needs: pulseaudio (system mode, null sink "cap"), xvfb, tauri-driver, ffmpeg, numpy. See docs/audio-pitch-test.md.
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd); W=${OUT:-/tmp/immersion-audio}; rm -rf $W; mkdir -p $W/media $W/home
export OUT=$W APP=${APP:-$ROOT/target/debug/app-tauri} PULSE_SERVER=${PULSE_SERVER:-unix:/tmp/pa.sock}
export HOME=$W/home XDG_DATA_HOME=$W/home/data XDG_CONFIG_HOME=$W/home/cfg XDG_CACHE_HOME=$W/home/cache DISPLAY=:78
export WEBKIT_DISABLE_COMPOSITING_MODE=1 WEBKIT_DISABLE_DMABUF_RENDERER=1 LIBGL_ALWAYS_SOFTWARE=1
cd $W/media
# 440 Hz tone, and a voice-like signal: 120 Hz fundamental + 8 harmonics with a gentle vibrato-free formant-ish roll-off
SYN="aevalsrc='sum(1/k*sin(2*PI*120*k*t),k=1,8)*0.25':d=14:s=48000"
ffmpeg -y -loglevel error -f lavfi -i "sine=frequency=440:duration=14:sample_rate=48000" -f lavfi -i color=c=black:s=160x90:r=10:d=14 -c:v libvpx -b:v 50k -c:a libopus -b:a 96k tone_opus.webm
ffmpeg -y -loglevel error -f lavfi -i "sine=frequency=440:duration=14:sample_rate=48000" -f lavfi -i color=c=black:s=160x90:r=10:d=14 -c:v libx264 -pix_fmt yuv420p -c:a aac -b:a 96k tone_aac.mp4
python3 - <<PY
import numpy as np, wave
sr=48000; t=np.arange(14*sr)/sr
x=sum(np.sin(2*np.pi*120*k*t)/k for k in range(1,9)); x=(x/np.abs(x).max()*0.6*32767).astype(np.int16)
w=wave.open("voice.wav","wb"); w.setnchannels(1); w.setsampwidth(2); w.setframerate(sr); w.writeframes(x.tobytes()); w.close()
PY
ffmpeg -y -loglevel error -i voice.wav -f lavfi -i color=c=black:s=160x90:r=10:d=14 -c:v libvpx -b:v 50k -c:a libopus -b:a 96k -shortest voice_opus.webm
ffmpeg -y -loglevel error -i voice.wav -f lavfi -i color=c=black:s=160x90:r=10:d=14 -c:v libx264 -pix_fmt yuv420p -c:a aac -b:a 96k -shortest voice_aac.mp4
echo '<!doctype html><meta charset=utf-8><video id=v controls width=320></video>' > page.html
python3 -m http.server 7001 --bind 127.0.0.1 >/dev/null 2>&1 & HS=$!
Xvfb :78 -screen 0 1024x768x24 >/dev/null 2>&1 & XV=$!; sleep 2
tauri-driver > $W/driver.log 2>&1 & TD=$!; sleep 2
python3 $ROOT/scripts/audio_pitch_linux.py | tee $W/audio.log
kill $TD $HS $XV 2>/dev/null; pkill WebKitWebDriver; true
