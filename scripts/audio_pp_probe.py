#!/usr/bin/env python3
"""T11 probe: why is there no sound with preservesPitch=false in WebKitGTK? Varies element type, codec and call order."""
import json, os, subprocess, sys, time, urllib.request, wave
import numpy as np
APP, OUT = os.environ["APP"], os.environ["OUT"]
def req(m, p, b=None):
    r = urllib.request.Request("http://127.0.0.1:4444" + p, method=m, data=json.dumps(b).encode() if b is not None else None, headers={"Content-Type": "application/json"})
    return json.load(urllib.request.urlopen(r, timeout=30))["value"]
def rms_peak(path):
    w = wave.open(path); x = np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16).astype(float); sr = w.getframerate()
    x = x.reshape(-1, w.getnchannels()).mean(axis=1)
    if len(x) < sr * 2: return (0, None)
    win = x[len(x) // 4: len(x) // 4 + sr * 2]
    r = float(np.sqrt((win ** 2).mean()))
    if r < 50: return (round(r, 1), None)
    s = np.abs(np.fft.rfft(win * np.hanning(len(win)), 8 * len(win))); f = np.fft.rfftfreq(8 * len(win), 1 / sr)
    return (round(r, 1), round(float(f[(f > 60) & (f < 2000)][np.argmax(s[(f > 60) & (f < 2000)])]), 1))
sid = req("POST", "/session", {"capabilities": {"alwaysMatch": {"tauri:options": {"application": APP}}}})["sessionId"]
js = lambda s, *a: req("POST", f"/session/{sid}/execute/sync", {"script": s, "args": list(a)})
out = []
try:
    time.sleep(3); req("POST", f"/session/{sid}/url", {"url": "http://127.0.0.1:7001/probe.html"}); time.sleep(1.5)
    cases = []
    for src in ["tone.ogg", "tone.mp3", "tone_opus.webm", "tone_aac.mp4"]:
        for tag in ["audio", "video"]:
            for order in ["pp_then_rate_then_play", "play_then_pp_false", "rate_then_pp_then_play"]:
                cases.append((src, tag, order))
    for src, tag, order in cases:
        js("document.body.innerHTML=''; const e=document.createElement(arguments[0]); e.id='m'; document.body.appendChild(e); e.src=arguments[1]; e.load();", tag, src)
        time.sleep(1.5)
        if order == "pp_then_rate_then_play": js("const e=document.getElementById('m'); e.preservesPitch=false; e.playbackRate=0.75; e.play();")
        elif order == "rate_then_pp_then_play": js("const e=document.getElementById('m'); e.playbackRate=0.75; e.preservesPitch=false; e.play();")
        else: js("const e=document.getElementById('m'); e.play();"); time.sleep(1); js("const e=document.getElementById('m'); e.playbackRate=0.75; e.preservesPitch=false;")
        time.sleep(0.8)
        wav = os.path.join(OUT, "p.wav"); p = subprocess.Popen(["parecord", "-d", "cap.monitor", "--file-format=wav", wav], stderr=subprocess.DEVNULL); time.sleep(4.5); p.terminate(); p.wait()
        st = js("const e=document.getElementById('m'); return {t:e.currentTime, pp:e.preservesPitch, r:e.playbackRate, err:e.error&&e.error.message}")
        rms, peak = rms_peak(wav)
        row = {"src": src, "element": tag, "order": order, "rms": rms, "peak_hz": peak, "expected_if_pitch_follows_rate_hz": 330, "media_t": round(st["t"], 2), "pp_property": st["pp"], "err": st["err"]}
        out.append(row); print(json.dumps(row), flush=True)
finally:
    try: req("DELETE", f"/session/{sid}")
    except Exception: pass
json.dump(out, open(os.path.join(OUT, "probe.json"), "w"), indent=1)
