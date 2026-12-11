#!/usr/bin/env python3
"""Builds the dictionary release asset published by the project.

usage: build_dictionary_release.py <jmdict-simplified.json> <version e.g. 2026-11-30> <base_url> <out_dir> [<kanjium accents.txt>]

Input 1: a file in the `jmdict-simplified` JSON layout (https://github.com/scriptin/jmdict-simplified, derived from JMdict,
CC BY-SA 4.0). Use the **multi-language** file (`jmdict-all`, not `jmdict-eng`): the application keeps the glosses of every
language and lets the user choose which one is displayed; the languages present are listed in `manifest.json`.

Input 2 (optional but expected): `accents.txt` of the Kanjium project (https://github.com/mifunetoshiro/kanjium, CC BY-SA 4.0,
pitch accents compiled from the NHK accent dictionary and other sources), lines `expression<TAB>reading<TAB>accents` where the
accents are numbers separated by commas: the mora after which the pitch falls (0: flat). They are attached to the readings of
each word (`kana[].pitch`) so that the application can draw the pitch curve. Without this file the asset has no pitch and the
manifest says so (`"pitch": false`): the application then offers the dictionary again once an asset with pitch exists.

The application needs ids, written forms, readings (with pitch), senses (parts of speech, fields, misc tags, notes,
restrictions, glosses) and the tags of the forms; everything else is dropped, then the JSON is gzip-compressed.
Output: out_dir/jmdict.json.gz, out_dir/manifest.json (sha256 OF THE DOWNLOADED FILE, size, version, licence, compression,
languages, pitch) and out_dir/ATTRIBUTION.txt. Upload them to the release `dictionary` of this repository.
Keep the attribution: JMdict © Electronic Dictionary Research and Development Group, CC BY-SA 4.0; Kanjium CC BY-SA 4.0."""
import gzip, hashlib, json, os, re, sys

MIN_PITCH_PAIRS = 50_000      # a real Kanjium file has ~125 000 lines
MIN_PITCH_COVERAGE = 0.30     # share of the common words that must get a pitch, or the join is broken


def parse_accents(text):
    """accents.txt -> {(expression, reading): [downsteps]}"""
    out = {}
    for line in text.splitlines():
        parts = line.rstrip("\n").split("\t")
        if len(parts) < 3:
            continue
        expression, reading, accents = parts[0].strip(), parts[1].strip(), parts[2]
        nums = []
        for n in re.findall(r"\d+", accents):
            n = int(n)
            if n <= 40 and n not in nums:
                nums.append(n)
        if not expression or not nums:
            continue
        for key in {(expression, reading or expression)}:
            cur = out.setdefault(key, [])
            cur.extend(n for n in nums if n not in cur)
    return out


def pitch_of(word, accents):
    """Pitch patterns per kana text of `word`: by (written form, reading), else by the reading alone for words written in kana."""
    kanji = [k["text"] for k in word.get("kanji", [])]
    kana_only = not kanji or any("uk" in s.get("misc", []) for s in word.get("sense", []))
    res = {}
    for r in word.get("kana", []):
        applies = r.get("appliesToKanji", ["*"])
        forms = [k for k in kanji if "*" in applies or k in applies]
        found = []
        for k in forms:
            found.extend(n for n in accents.get((k, r["text"]), []) if n not in found)
        if not found and kana_only:
            found.extend(n for n in accents.get((r["text"], r["text"]), []) if n not in found)
        if found:
            res[r["text"]] = found
    return res


def slim_word(w, accents):
    pitch = pitch_of(w, accents) if accents else {}

    def kana(k):
        o = {"common": k.get("common", False), "text": k["text"]}
        if k.get("tags"):
            o["tags"] = k["tags"]
        if k.get("appliesToKanji") and k["appliesToKanji"] != ["*"]:
            o["appliesToKanji"] = k["appliesToKanji"]
        if k["text"] in pitch:
            o["pitch"] = pitch[k["text"]]
        return o

    def kanji(k):
        o = {"common": k.get("common", False), "text": k["text"]}
        if k.get("tags"):
            o["tags"] = k["tags"]
        return o

    def sense(s):
        o = {"partOfSpeech": s.get("partOfSpeech", [])}
        for src, dst in (("field", "field"), ("misc", "misc"), ("dialect", "dialect"), ("info", "info")):
            if s.get(src):
                o[dst] = s[src]
        for k in ("appliesToKanji", "appliesToKana"):
            if s.get(k) and s[k] != ["*"]:
                o[k] = s[k]
        o["gloss"] = [{"lang": g.get("lang", "eng"), "text": g["text"]} for g in s.get("gloss", [])]
        return o

    return {"id": w["id"], "kanji": [kanji(k) for k in w.get("kanji", [])], "kana": [kana(k) for k in w.get("kana", [])],
            "sense": [sense(s) for s in w.get("sense", [])]}


def build(src, version, base, out, accents_path=None):
    os.makedirs(out, exist_ok=True)
    data = json.load(open(src, encoding="utf-8"))
    assert isinstance(data.get("words"), list) and data["words"], "not a jmdict-simplified file"
    accents = {}
    accents_sha = None
    if accents_path:
        raw = open(accents_path, "rb").read()
        accents_sha = hashlib.sha256(raw).hexdigest()
        accents = parse_accents(raw.decode("utf-8"))
        assert len(accents) >= MIN_PITCH_PAIRS, f"accents.txt looks wrong: only {len(accents)} (expression, reading) pairs"
    words = [slim_word(w, accents) for w in data["words"]]
    with_pitch = sum(1 for w in words if any("pitch" in k for k in w["kana"]))
    common = [w for w in words if any(k.get("common") for k in w["kanji"] + w["kana"])]
    common_pitch = sum(1 for w in common if any("pitch" in k for k in w["kana"]))
    if accents:
        cov = common_pitch / max(1, len(common))
        assert cov >= MIN_PITCH_COVERAGE, f"only {cov:.0%} of the common words got a pitch accent: the join with Kanjium is broken"
    slim = {"version": data.get("version"), "languages": data.get("languages"), "dictDate": data.get("dictDate"), "words": words}
    dest = os.path.join(out, "jmdict.json.gz")
    with gzip.GzipFile(dest, "wb", compresslevel=9, mtime=0) as f:
        f.write(json.dumps(slim, ensure_ascii=False, separators=(",", ":")).encode("utf-8"))
    raw = open(dest, "rb").read()
    manifest = {"version": version, "url": base.rstrip("/") + "/jmdict.json.gz", "sha256": hashlib.sha256(raw).hexdigest(),
                "size_bytes": len(raw), "license": "CC BY-SA 4.0", "compression": "gzip", "pitch": bool(accents),
                "languages": sorted({g["lang"] for w in words for s in w["sense"] for g in s["gloss"]})}
    json.dump(manifest, open(os.path.join(out, "manifest.json"), "w"), indent=1)
    note = ("JMdict © Electronic Dictionary Research and Development Group, licence CC BY-SA 4.0 "
            "(https://www.edrdg.org/edrdg/licence.html). Converted with jmdict-simplified (https://github.com/scriptin/jmdict-simplified); "
            f"reduced to ids, forms, readings, senses and glosses; dictionary date {data.get('dictDate')}.\n")
    if accents:
        note += ("Pitch accents: Kanjium (https://github.com/mifunetoshiro/kanjium), licence CC BY-SA 4.0, compiled from the NHK "
                 f"accent dictionary and other sources (accents.txt sha256 {accents_sha}).\n")
    open(os.path.join(out, "ATTRIBUTION.txt"), "w", encoding="utf-8").write(note)
    stats = {"entries": len(words), "with_pitch": with_pitch, "common": len(common), "common_with_pitch": common_pitch}
    print(json.dumps(manifest, indent=1), json.dumps(stats))
    return manifest, stats


if __name__ == "__main__":
    if len(sys.argv) not in (5, 6):
        sys.exit(__doc__)
    build(*sys.argv[1:5], sys.argv[5] if len(sys.argv) == 6 else None)
