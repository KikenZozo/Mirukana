#!/usr/bin/env python3
"""Tests of build_dictionary_release.py on a tiny fixture: python3 scripts/test_build_dictionary_release.py"""
import gzip, json, os, sys, tempfile, unittest

sys.path.insert(0, os.path.dirname(__file__))
import build_dictionary_release as b  # noqa: E402

ACCENTS = "今日\tきょう\t1\n今日\tこんにち\t0\n猫\tねこ\t1\nありがとう\tありがとう\t3\n橋\tはし\t2\n箸\tはし\t1\n食べる\tたべる\t2,0\n"
WORDS = {"version": "3.6.1", "languages": ["eng", "fre"], "dictDate": "2026-12-07", "words": [
    {"id": "1", "kanji": [{"common": True, "text": "今日", "tags": []}],
     "kana": [{"common": True, "text": "きょう", "appliesToKanji": ["*"], "tags": []}, {"common": False, "text": "こんにち", "appliesToKanji": ["今日"], "tags": []}],
     "sense": [{"partOfSpeech": ["n-adv"], "appliesToKanji": ["*"], "appliesToKana": ["*"], "related": [], "antonym": [], "field": [], "dialect": [], "misc": [], "info": [], "languageSource": [],
                "gloss": [{"lang": "eng", "text": "today"}, {"lang": "fre", "text": "aujourd'hui"}]}]},
    {"id": "2", "kanji": [{"common": False, "text": "有難う", "tags": ["rK"]}], "kana": [{"common": True, "text": "ありがとう", "appliesToKanji": ["*"], "tags": []}],
     "sense": [{"partOfSpeech": ["int"], "misc": ["uk"], "gloss": [{"lang": "eng", "text": "thank you"}]}]},
    {"id": "3", "kanji": [{"common": True, "text": "橋"}], "kana": [{"common": True, "text": "はし"}], "sense": [{"partOfSpeech": ["n"], "gloss": [{"lang": "eng", "text": "bridge"}]}]},
    {"id": "4", "kanji": [{"common": True, "text": "食べる"}], "kana": [{"common": True, "text": "たべる"}], "sense": [{"partOfSpeech": ["v1"], "gloss": [{"lang": "eng", "text": "to eat"}]}]},
    {"id": "5", "kanji": [], "kana": [{"common": False, "text": "ぬぬぬ"}], "sense": [{"partOfSpeech": ["n"], "gloss": [{"lang": "eng", "text": "nothing"}]}]},
]}


class Build(unittest.TestCase):
    def test_accents_parse_numbers_and_ignore_junk(self):
        a = b.parse_accents(ACCENTS + "bad line\n\t\t\nfoo\tbar\tnone\n")
        self.assertEqual(a[("食べる", "たべる")], [2, 0])
        self.assertEqual(a[("今日", "こんにち")], [0])
        self.assertNotIn(("foo", "bar"), a)

    def test_pitch_goes_to_the_right_reading(self):
        a = b.parse_accents(ACCENTS)
        self.assertEqual(b.pitch_of(WORDS["words"][0], a), {"きょう": [1], "こんにち": [0]})
        # a word usually written in kana is found by the reading alone
        self.assertEqual(b.pitch_of(WORDS["words"][1], a), {"ありがとう": [3]})
        # homophones keep their own accent through their written form
        self.assertEqual(b.pitch_of(WORDS["words"][2], a), {"はし": [2]})
        self.assertEqual(b.pitch_of(WORDS["words"][3], a), {"たべる": [2, 0]})
        self.assertEqual(b.pitch_of(WORDS["words"][4], a), {})

    def test_a_word_with_kanji_is_not_given_the_pitch_of_an_unrelated_homophone(self):
        a = b.parse_accents("はし\tはし\t1\n")  # a kana-only key
        self.assertEqual(b.pitch_of(WORDS["words"][2], a), {}, "橋 is not usually written in kana: the reading alone proves nothing")

    def test_slim_keeps_what_the_application_reads(self):
        s = b.slim_word(WORDS["words"][0], b.parse_accents(ACCENTS))
        self.assertEqual(s["kana"][0], {"common": True, "text": "きょう", "pitch": [1]})
        self.assertEqual(s["kana"][1]["appliesToKanji"], ["今日"])
        self.assertNotIn("related", s["sense"][0])
        self.assertEqual(s["sense"][0]["gloss"][1], {"lang": "fre", "text": "aujourd'hui"})
        self.assertEqual(b.slim_word(WORDS["words"][1], {})["kanji"][0]["tags"], ["rK"])

    def test_end_to_end(self):
        b.MIN_PITCH_PAIRS, b.MIN_PITCH_COVERAGE = 1, 0.5
        with tempfile.TemporaryDirectory() as d:
            src, acc, out = os.path.join(d, "j.json"), os.path.join(d, "accents.txt"), os.path.join(d, "out")
            json.dump(WORDS, open(src, "w", encoding="utf-8"), ensure_ascii=False)
            open(acc, "w", encoding="utf-8").write(ACCENTS)
            m, stats = b.build(src, "2026-12-07", "https://example.test/dictionary", out, acc)
            self.assertTrue(m["pitch"])
            self.assertEqual(m["languages"], ["eng", "fre"])
            self.assertEqual(m["url"], "https://example.test/dictionary/jmdict.json.gz")
            self.assertEqual(stats["with_pitch"], 4)
            data = json.loads(gzip.open(os.path.join(out, "jmdict.json.gz")).read())
            self.assertEqual(len(data["words"]), 5)
            self.assertIn("Kanjium", open(os.path.join(out, "ATTRIBUTION.txt"), encoding="utf-8").read())
            # without accents: still a valid asset, and it says it has no pitch
            m2, _ = b.build(src, "2026-12-07", "https://example.test/dictionary", out)
            self.assertFalse(m2["pitch"])

    def test_a_broken_join_fails_loudly(self):
        b.MIN_PITCH_PAIRS, b.MIN_PITCH_COVERAGE = 1, 0.9
        with tempfile.TemporaryDirectory() as d:
            src, acc = os.path.join(d, "j.json"), os.path.join(d, "accents.txt")
            json.dump(WORDS, open(src, "w", encoding="utf-8"), ensure_ascii=False)
            open(acc, "w", encoding="utf-8").write("関係ない\tかんけいない\t0\n")
            with self.assertRaises(AssertionError):
                b.build(src, "v", "https://x.test", os.path.join(d, "o"), acc)


if __name__ == "__main__":
    unittest.main()
