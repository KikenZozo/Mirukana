#!/usr/bin/env python3
"""Runtime smoke test of the real Tauri binary (Linux, WebKitGTK) driven through tauri-driver.

usage: smoke_linux.py E   (the end-to-end scenario; run it through scripts/run_e2e_ci.sh) — see docs/runtime-smoke-test.md
env: APP, SMOKE_DIR (data dir parent), TOKENS_DIR (licence tokens), LOG
"""
import base64, json, os, subprocess, sys, time, urllib.request

APP = os.environ["APP"]
OUT = os.environ["SMOKE_DIR"]
LOG = open(os.environ.get("LOG", os.path.join(OUT, "smoke.log")), "a")
RESULTS = []


def say(msg):
    print(msg, flush=True)
    LOG.write(msg + "\n"); LOG.flush()


def req(method, path, body=None):
    r = urllib.request.Request("http://127.0.0.1:4444" + path, method=method,
                               data=json.dumps(body).encode() if body is not None else None,
                               headers={"Content-Type": "application/json"})
    return json.load(urllib.request.urlopen(r, timeout=60))["value"]


class Session:
    def __init__(self):
        v = req("POST", "/session", {"capabilities": {"alwaysMatch": {"tauri:options": {"application": APP}}}})
        self.id = v["sessionId"]

    def js(self, script, *args):
        return req("POST", f"/session/{self.id}/execute/sync", {"script": script, "args": list(args)})

    def invoke(self, cmd, args=None):
        r = req("POST", f"/session/{self.id}/execute/async", {"script": """
            const done = arguments[arguments.length-1];
            // every platform-independent command goes through the single generic `invoke(command, payload)`
            window.__TAURI__.core.invoke('invoke', {command: arguments[0], payload: JSON.stringify(arguments[1])})
              .then(t => done(JSON.parse(t)), e => done({__err: String(e)}));""",
            "args": [cmd, args or {}]})
        return r

    def shot(self, name):
        png = req("GET", f"/session/{self.id}/screenshot")
        open(os.path.join(OUT, name + ".png"), "wb").write(base64.b64decode(png))

    def wait(self, script, timeout=30, what=""):
        end = time.time() + timeout
        while time.time() < end:
            try:
                v = self.js(script)
                if v: return v
            except Exception:
                pass
            time.sleep(0.3)
        raise AssertionError("timeout waiting for " + (what or script))

    def click(self, css):
        self.js("document.querySelector(arguments[0]).click()", css)

    def type(self, css, text):
        self.js("const e=document.querySelector(arguments[0]); e.focus(); e.value=arguments[1]; e.dispatchEvent(new Event('input',{bubbles:true}));", css, text)

    def nav(self, view):
        self.click(f"nav button[data-view={view}]"); time.sleep(0.5)

    def text(self):
        return self.js("return document.getElementById('view').innerText")

    def quit(self):
        try: req("DELETE", f"/session/{self.id}")
        except Exception: pass


def check(name, ok, detail=""):
    RESULTS.append((name, bool(ok)))
    say(f"  [{'PASS' if ok else 'FAIL'}] {name}" + (f" — {detail}" if detail else ""))
    return ok


def token(name):
    return open(os.path.join(os.environ["TOKENS_DIR"], name)).read().strip()


def licence_flow(s):
    say("== 7/8 licence (offline verification, real binary) ==")
    s.nav("support"); s.shot("lic0_none")
    check("0.0 Linux limitation note (WebKitGTK, pitch preservation) is shown", "WebKitGTK" in s.text() and "préservation de la hauteur" in s.text())
    check("7.0 no licence at first", "Aucune licence" in s.text())
    s.nav("settings"); check("7.0 profiles locked without licence", "Fonctionnalité Supporter" in s.text())
    s.nav("stats"); check("7.0 detailed stats locked", "Fonctionnalité Supporter" in s.text())

    def activate(tok):
        s.nav("support"); s.type("#tok", tok); s.click("#act"); time.sleep(0.8)

    activate(token("lifetime.txt")); s.shot("lic1_active")
    check("7.1 lifetime licence accepted", "Licence Supporter active" in s.text())
    s.nav("settings"); t = s.text()
    check("7.2 profiles unlocked (creation form)", "Ajouter" in t and "Fonctionnalité Supporter" not in t.split("Fonctions expérimentales")[0])
    check("7.2 early-access badge shown", "Expérimental" in t)
    s.shot("lic2_settings_unlocked")
    s.type("#pn", "Alice"); s.click("#pa"); time.sleep(0.6)
    check("7.2 second profile created", "Alice" in s.text())
    s.nav("stats"); check("7.2 detailed stats unlocked", "Séries en cours" in s.text())
    s.nav("sync"); check("7.2 sync configurable", "Enregistrer" in s.text())
    s.nav("flashcards")
    exp = s.js("document.getElementById('exp').click(); return 1"); time.sleep(0.5)
    check("7.2 anki export not locked", "Fonctionnalité Supporter" not in s.text())
    check("7.3 goals unlocked", s.invoke("goals_progress")["locked"] is False)
    an = s.invoke("sentence_analysis", {"text": "日本語を読んでいる", "charIdx": 0})
    check("7.3 grammar analysis unlocked (tokens + structure)", isinstance(an, dict) and len(an.get("tokens", [])) > 0 and any(p["id"] == "te_iru" for p in an.get("points", [])), json.dumps(an, ensure_ascii=False)[:160])
    # delete the extra profile so a later run starts clean
    s.nav("settings"); s.js("document.querySelectorAll('[data-del]').forEach(b=>b.click())"); time.sleep(0.5)

    say("-- 8: monthly licence, expired 2 days ago (inside the 3-day grace period)")
    activate(token("monthly_grace.txt"))
    check("8.1 grace period: still active", "Licence Supporter active" in s.text())
    say("-- 8: monthly licence expired 4 days ago (past the grace period)")
    activate(token("monthly_expired.txt")); s.shot("lic3_expired")
    check("8.2 licence shown as expired", "Licence expirée" in s.text())
    s.nav("settings"); check("8.2 advanced: profiles locked again", "Fonctionnalité Supporter" in s.text())
    s.nav("stats"); check("8.2 advanced: detailed stats locked", "Graphe temporel" in s.text() and "Fonctionnalité Supporter" in s.text())
    s.nav("flashcards"); s.js("document.getElementById('exp').click()"); time.sleep(0.5)
    check("8.2 advanced: anki export locked", "Fonctionnalité Supporter" in s.text())
    s.nav("sync"); check("8.2 advanced: sync locked", "Fonctionnalité Supporter" in s.text())
    check("8.2 advanced: goals locked", s.invoke("goals_progress")["locked"] is True)
    check("8.2 advanced: grammar analysis locked", "supporter_feature:grammar_analysis" in str(s.invoke("sentence_analysis", {"text": "本", "charIdx": 0})))
    bk = s.invoke("backup_export", {"format": "csv"}); bj = s.invoke("backup_export", {"format": "json"})
    check("8.3 core: raw CSV and JSON backup free with an expired licence", bk["content"].startswith("word,reading") and '"immersion-flashcards"' in bj["content"] and bk["count"] >= 0)
    check("8.3 core: restore free with an expired licence", "added" in s.invoke("backup_import", {"text": bk["content"]}))
    # core features intact: the dictionary, flashcards list, library, addons screens all still work
    s.nav("library"); check("8.3 core: local library usable", "Choisir un dossier" in s.text())
    s.nav("flashcards"); check("8.3 core: flashcards list usable", "Mot" in s.text() or "Aucune carte" in s.text())
    st = s.invoke("app_status")
    check("8.3 core features still all listed", len(st["core_features"]) >= 8, str(st["core_features"]))
    s.invoke("license_deactivate")


def play_flow(s):
    s.nav("discover"); s.click("#optin")
    s.wait("return document.querySelectorAll('.card').length >= 1", 40, "catalogue")
    s.shot("s3_catalogue")
    s.js("document.querySelector('.card').click()"); time.sleep(0.5)
    s.click("#watch"); s.wait("return document.querySelectorAll('.source').length >= 2", 20, "sources")
    s.shot("s3_sources")
    check("3.0 hash-only source listed, disabled, explained",
          s.js("const d=document.querySelector('.source.disabled'); return !!d && d.innerText.includes('Source P2P — non supportée dans cette version') && !!d.querySelector('button[disabled]')"))
    check("3.0 disabled source has no play handler", s.js("return document.querySelectorAll('.source.disabled [data-play]').length === 0"))
    s.click("[data-play]")
    s.wait("const v=document.getElementById('v'); return v && v.readyState >= 3", 30, "video ready")
    time.sleep(3)
    v = s.js("const v=document.getElementById('v'); return {t:v.currentTime,w:v.videoWidth,h:v.videoHeight,d:v.duration,paused:v.paused,err:v.error&&v.error.message,a:v.webkitAudioDecodedByteCount,vb:v.webkitVideoDecodedByteCount}")
    say("  video state: " + json.dumps(v))
    q = s.js("const q=document.getElementById('v').getVideoPlaybackQuality(); return {total:q.totalVideoFrames, dropped:q.droppedVideoFrames}")
    check("3.1 picture decoded (640x360, frames presented)", v["w"] == 640 and v["h"] == 360 and q["total"] > 20, json.dumps(q))
    check("3.2 playback advances", v["t"] > 1.5 and not v["paused"], f"t={v['t']:.2f}")
    if v["a"] is None:
        say("  NOTE 3.3: WebKitGTK exposes no audio decode counter and the container has no sound device: audio output is NOT verified (video+audio muxed file played without error).")
    else:
        check("3.3 audio decoded", v["a"] > 0, f"bytes={v['a']}")
    s.js("const o=document.getElementById('js'); o.value='0'; o.dispatchEvent(new Event('change'))")
    s.js("const o=document.getElementById('os'); o.value='0'; o.dispatchEvent(new Event('change'))"); time.sleep(1.5)
    s.js("const v=document.getElementById('v'); v.currentTime=2"); time.sleep(1.2)
    sub = s.js("return document.getElementById('subs').innerText")
    s.shot("s3_player_subtitles")
    check("3.4 Japanese subtitle shown", "日本語" in sub, repr(sub))
    check("3.5 second-language subtitle shown (bilingual)", "Japanese subtitle" in sub)

    say("== 4 dictionary click ==")
    s.js("document.getElementById('v').pause()")
    s.js("document.querySelectorAll('#subs .jp span')[3].click()"); time.sleep(1.0)
    d = s.js("return document.getElementById('dict').innerText")
    s.shot("s4_dictionary_popup")
    check("4.1 dictionary popup with entry", "日本語" in d and "Japanese" in d, repr(d))
    s.click("#savew"); time.sleep(0.8)
    cards = s.invoke("flashcards_list")
    check("4.2 word saved as flashcard", any(c["word"] == "日本語" for c in cards), json.dumps(cards, ensure_ascii=False))
    check("4.3 'word saved' statistics event recorded", s.invoke("stats_summary", {"days": 7})["totals"]["words_saved"] >= 1)

    say("== 5 pitch-preserving slowdown ==")
    s.js("const v=document.getElementById('v'); v.currentTime=10; v.play()"); time.sleep(0.5)
    s.js("const o=document.getElementById('rate'); o.value='0.75'; o.dispatchEvent(new Event('change'))")
    t0 = s.js("return document.getElementById('v').currentTime"); time.sleep(4); t1 = s.js("return document.getElementById('v').currentTime")
    st = s.js("const v=document.getElementById('v'); return {r:v.playbackRate,p:v.preservesPitch||v.webkitPreservesPitch}")
    check("5.1 playbackRate 0.75 and preservesPitch=true", st["r"] == 0.75 and st["p"] is True, json.dumps(st))
    check("5.2 media clock runs at ~0.75x", 2.4 <= (t1 - t0) <= 3.6, f"Δ={t1-t0:.2f}s over 4s wall")
    say("  NOTE 5.3: absence of audible distortion cannot be judged by a script in a container with no audio device; only the property is verified.")

    say("== 6 A-B loop ==")
    s.js("const o=document.getElementById('rate'); o.value='1'; o.dispatchEvent(new Event('change'))")
    s.js("const v=document.getElementById('v'); v.currentTime=3"); time.sleep(0.4); s.click("#a")
    s.js("const v=document.getElementById('v'); v.currentTime=6"); time.sleep(0.4); s.click("#b")
    s.js("const v=document.getElementById('v'); v.currentTime=4.5; v.play()")
    samples = []
    for _ in range(40):
        samples.append(s.js("return document.getElementById('v').currentTime")); time.sleep(0.25)
    wraps = sum(1 for a, b in zip(samples, samples[1:]) if b < a - 1.0)
    check("6.1 loop repeats A-B (>=2 wraps in 10 s)", wraps >= 2 and max(samples) < 6.6 and min(samples) > 2.5, f"wraps={wraps} range=[{min(samples):.1f},{max(samples):.1f}]")
    s.js("document.getElementById('v').pause()"); time.sleep(0.5)
    tot = s.invoke("stats_summary", {"days": 7})["totals"]
    check("6.2 watch time reported by the player", tot["seconds_watched"] > 0, str(tot))
    s.shot("s6_ab_loop")


def run_E():
    """CI scenario: no external network needed (AniList is a local mock via IMMERSION_ANILIST_ENDPOINT)."""
    say("=== E2E: first launch -> addon -> play -> dictionary -> licence -> advanced feature ===")
    s = Session()
    try:
        s.wait("return !!document.getElementById('view') && document.getElementById('view').innerText.length > 0", 40, "first paint")
        check("E1 first launch: no catalogue request until asked", "Charger les tendances" in s.text())
        s.nav("library"); check("E1 library empty", "Aucun fichier" in s.text())
        s.nav("addons"); check("E1 no addon", "Aucun addon installé" in s.text())
        s.type("#url", "http://127.0.0.1:7000/manifest.json"); s.click("#add")
        s.wait("return document.getElementById('msg').innerText.includes('installé')", 20, "install message")
        check("E2 addon installed by URL", "Hello world" in s.text())
        say("== E3 dictionary installed in one click (explicit action, from the mock of the project's server) ==")
        s.nav("settings"); check("E3 no dictionary at first", "Aucun dictionnaire installé" in s.text())
        s.click("#dget"); s.wait("return document.getElementById('view').innerText.includes('Installé')", 30, "dictionary install")
        check("E3 dictionary installed, attribution shown", "CC BY-SA 4.0" in s.text() and "Electronic Dictionary Research" in s.text())
        play_flow(s)
        check("E4 sentence analysis is a locked Supporter feature without a licence",
              s.js("return document.getElementById('dict').innerText.includes('Fonctionnalité Supporter')"))
        licence_flow(s)
    finally:
        s.quit()


if __name__ == "__main__":
    {"E": run_E}[sys.argv[1]]()
    bad = [n for n, ok in RESULTS if not ok]
    say(f"SUMMARY {sys.argv[1]}: {len(RESULTS)-len(bad)}/{len(RESULTS)} passed" + (f"; FAILED: {bad}" if bad else ""))
    sys.exit(1 if bad else 0)
