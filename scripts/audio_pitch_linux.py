#!/usr/bin/env python3
"""Objective audio/pitch measurement of the webview engine (WebKitGTK) used by the application.

A 440 Hz tone (and a harmonic "voice-like" 120 Hz signal) encoded in Opus (WebM) and AAC (MP4) is played
by a <video> element inside the real Tauri binary; the sound goes to a PulseAudio null sink that is
recorded; the dominant frequency is measured with an FFT. This checks that `preservesPitch` really keeps
the pitch (true) and that the pitch really drops when it is off (false). It does NOT judge how a human
voice sounds — see docs/audio-pitch-test.md for the manual part.

env: APP, OUT, MEDIA_DIR (served on 127.0.0.1:7001), PULSE_SERVER pointing to a server with a sink named `cap`.
"""
import json, os, subprocess, sys, time, urllib.request, wave
import numpy as np

sys.path.insert(0, os.path.dirname(__file__))
APP, OUT = os.environ["APP"], os.environ["OUT"]


def req(method, path, body=None):
    r = urllib.request.Request("http://127.0.0.1:4444" + path, method=method,
                               data=json.dumps(body).encode() if body is not None else None,
                               headers={"Content-Type": "application/json"})
    return json.load(urllib.request.urlopen(r, timeout=60))["value"]


def measure(wav_path, f_expected):
    w = wave.open(wav_path)
    x = np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16).astype(float)
    ch = w.getnchannels(); x = x.reshape(-1, ch).mean(axis=1); sr = w.getframerate()
    n = len(x); win = int(sr * 2.0)
    if n < win:
        return None
    # the loudest 2-second window (playback start-up latency varies)
    step = int(sr * 0.25); starts = range(0, n - win + 1, step)
    best = max(starts, key=lambda i: float(np.abs(x[i:i + win]).mean()))
    seg = x[best:best + win]
    if np.max(np.abs(seg)) < 200:
        return {"peak_hz": None, "energy_in_peak_band": None, "rms": round(float(np.sqrt((x ** 2).mean())), 1), "silent": True}
    seg = seg * np.hanning(len(seg))
    spec = np.abs(np.fft.rfft(seg, 8 * len(seg))); freqs = np.fft.rfftfreq(8 * len(seg), 1 / sr)
    band = (freqs > 60) & (freqs < 2000)
    # fundamental = strongest peak (voice-like signal: the lowest strong peak)
    peak = freqs[band][np.argmax(spec[band])]
    near = (np.abs(freqs - peak) < 25)
    purity = float(spec[near].sum() ** 2 / (spec[band] ** 2).sum()) ** 0.5 if (spec[band] ** 2).sum() else 0
    # fraction of spectral energy in the peak neighbourhood (1.0 = pure tone, lower = sidebands/artifacts)
    frac = float((spec[near] ** 2).sum() / (spec[band] ** 2).sum())
    return {"peak_hz": round(float(peak), 1), "energy_in_peak_band": round(frac, 3), "rms": round(float(np.sqrt((seg ** 2).mean())), 1)}


def one(js, label, src, f0, rate, pp):
    js("const v=document.getElementById('v'); v.pause(); v.src=arguments[0]; v.load();", src)
    for _ in range(40):
        if js("return document.getElementById('v').readyState") >= 3: break
        time.sleep(0.25)
    js("const v=document.getElementById('v'); v.preservesPitch=arguments[1]; v.webkitPreservesPitch=arguments[1]; v.playbackRate=arguments[0]; v.currentTime=0; v.volume=1; v.muted=false; v.play();", rate, pp)
    wavf = os.path.join(OUT, "rec.wav")
    for _ in range(30):                       # wait until the media clock really runs
        if js("return document.getElementById('v').currentTime") > 0.3: break
        time.sleep(0.2)
    p = subprocess.Popen(["parecord", "-d", "cap.monitor", "--file-format=wav", wavf], stderr=subprocess.DEVNULL)
    time.sleep(5.0); p.terminate(); p.wait()
    st = js("const v=document.getElementById('v'); return {pp:v.preservesPitch, r:v.playbackRate, t:v.currentTime, err: v.error && v.error.message, muted: v.muted}")
    expected = f0 if pp else f0 * rate
    return {"stream": label, "rate": rate, "preservesPitch": pp, "expected_hz": round(expected, 1), "measured": measure(wavf, f0),
            "property_preservesPitch": st["pp"], "media_time_advanced_s": round(st["t"], 2), "error": st["err"]}


def run():
    res = []
    sid = req("POST", "/session", {"capabilities": {"alwaysMatch": {"tauri:options": {"application": APP}}}})["sessionId"]
    js = lambda s, *a: req("POST", f"/session/{sid}/execute/sync", {"script": s, "args": list(a)})
    try:
        time.sleep(3)
        req("POST", f"/session/{sid}/url", {"url": "http://127.0.0.1:7001/page.html"}); time.sleep(1.5)
        for label, src, f0 in [("Opus/WebM tone 440 Hz", "tone_opus.webm", 440), ("AAC/MP4 tone 440 Hz", "tone_aac.mp4", 440),
                               ("Opus/WebM voice-like 120 Hz + harmonics", "voice_opus.webm", 120), ("AAC/MP4 voice-like 120 Hz + harmonics", "voice_aac.mp4", 120)]:
            for rate, pp in [(1.0, True), (0.75, True), (0.5, True), (0.75, False), (0.5, False)]:
                row = None
                for attempt in (1, 2):            # the first play after a source change is sometimes silent: retry once
                    try:
                        row = one(js, label, src, f0, rate, pp)
                    except Exception as e:           # a hung WebDriver call must not abort the whole run
                        row = {"stream": label, "rate": rate, "preservesPitch": pp, "expected_hz": round(f0 if pp else f0 * rate, 1), "measured": None, "error": f"driver: {e}"}
                    if row["measured"] and not row["measured"].get("silent"):
                        break
                row["attempts"] = attempt
                res.append(row); print(json.dumps(row, ensure_ascii=False), flush=True)
        js("document.getElementById('v').pause()")
    finally:
        try: req("DELETE", f"/session/{sid}")
        except Exception: pass
    json.dump(res, open(os.path.join(OUT, "audio_results.json"), "w"), ensure_ascii=False, indent=1)


run()
