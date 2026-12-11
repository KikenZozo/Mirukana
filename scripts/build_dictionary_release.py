#!/usr/bin/env python3
"""Builds the dictionary release asset published by the project.

usage: build_dictionary_release.py <jmdict-simplified.json> <version e.g. 2026-11-30> <base_url> <out_dir>

Input: a file in the `jmdict-simplified` JSON layout (https://github.com/scriptin/jmdict-simplified, derived from
JMdict, CC BY-SA 4.0). Use the **multi-language** file (`jmdict-all`, not `jmdict-eng`): the application keeps the glosses
of every language and lets the user choose which one is displayed; the languages present are listed in `manifest.json`. The application only needs ids, kanji/kana forms, part of speech and glosses, so everything else
is dropped, then the JSON is gzip-compressed (the download is ~1/10 of the original).
Output: out_dir/jmdict.json.gz, out_dir/manifest.json (sha256 OF THE DOWNLOADED FILE, size, version, licence, compression)
and out_dir/ATTRIBUTION.txt. Upload them to the release `dictionary` of this repository.
Keep the attribution: JMdict © Electronic Dictionary Research and Development Group, CC BY-SA 4.0."""
import gzip, hashlib, json, os, sys

src, version, base, out = sys.argv[1:5]
os.makedirs(out, exist_ok=True)
data = json.load(open(src, encoding="utf-8"))
assert isinstance(data.get("words"), list) and data["words"], "not a jmdict-simplified file"
slim = {"version": data.get("version"), "languages": data.get("languages"), "dictDate": data.get("dictDate"), "words": [
    {"id": w["id"],
     "kanji": [{"common": k.get("common", False), "text": k["text"]} for k in w.get("kanji", [])],
     "kana": [{"common": k.get("common", False), "text": k["text"]} for k in w.get("kana", [])],
     "sense": [{"partOfSpeech": s.get("partOfSpeech", []), "gloss": [{"lang": g.get("lang", "eng"), "text": g["text"]} for g in s.get("gloss", [])]} for s in w.get("sense", [])]}
    for w in data["words"]]}
dest = os.path.join(out, "jmdict.json.gz")
with gzip.GzipFile(dest, "wb", compresslevel=9, mtime=0) as f:
    f.write(json.dumps(slim, ensure_ascii=False, separators=(",", ":")).encode("utf-8"))
raw = open(dest, "rb").read()
manifest = {"version": version, "url": base.rstrip("/") + "/jmdict.json.gz", "sha256": hashlib.sha256(raw).hexdigest(),
            "size_bytes": len(raw), "license": "CC BY-SA 4.0", "compression": "gzip",
            "languages": sorted({g["lang"] for w in slim["words"] for s in w["sense"] for g in s["gloss"]})}
json.dump(manifest, open(os.path.join(out, "manifest.json"), "w"), indent=1)
open(os.path.join(out, "ATTRIBUTION.txt"), "w", encoding="utf-8").write(
    "JMdict © Electronic Dictionary Research and Development Group, licence CC BY-SA 4.0 "
    "(https://www.edrdg.org/edrdg/licence.html). Converted with jmdict-simplified (https://github.com/scriptin/jmdict-simplified); "
    f"reduced to ids, forms, parts of speech and glosses; dictionary date {data.get('dictDate')}.\n")
print(json.dumps(manifest, indent=1), "entries:", len(slim["words"]))
