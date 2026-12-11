use std::collections::{HashSet, VecDeque};

use crate::furigana::{contains_kanji, katakana_to_hiragana};

const MAX_DEPTH: usize = 5;
const MAX_CANDIDATES: usize = 72;

/// Generates deconjugated and normalized dictionary-form candidates for a Japanese word or phrase.
/// Handles standard verb/adjective inflections as well as colloquial anime slang and spoken contractions
/// (e.g. `すげぇ` -> `すごい`, `わかんない` -> `わかる`, `食べちゃった` -> `食べる`, `見れない` -> `見る`).
pub fn deconjugate_candidates(input: &str) -> Vec<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let mut out: Vec<String> = Vec::new();
    let mut visited: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();

    // 1. Orthographic & expressive normalization seeds
    enqueue_cand(&mut out, &mut visited, &mut queue, trimmed.to_string(), 0);

    let stripped = strip_expressive_tail(trimmed);
    if stripped != trimmed {
        enqueue_cand(&mut out, &mut visited, &mut queue, stripped.clone(), 0);
    }

    for lv in restore_o_row_long_vowel(trimmed) {
        enqueue_cand(&mut out, &mut visited, &mut queue, lv, 0);
    }

    let hira = katakana_to_hiragana(trimmed);
    if hira != trimmed {
        enqueue_cand(&mut out, &mut visited, &mut queue, hira.clone(), 0);
        let hira_stripped = strip_expressive_tail(&hira);
        if hira_stripped != hira {
            enqueue_cand(&mut out, &mut visited, &mut queue, hira_stripped, 0);
        }
        for lv in restore_o_row_long_vowel(&hira) {
            enqueue_cand(&mut out, &mut visited, &mut queue, lv, 0);
        }
    }

    // 2. Recursive BFS transitions
    while let Some((cur, depth)) = queue.pop_front() {
        if out.len() >= MAX_CANDIDATES {
            break;
        }
        let next_depth = depth + 1;
        let nexts = expand_single_step(&cur);
        for cand in nexts {
            enqueue_cand(&mut out, &mut visited, &mut queue, cand, next_depth);
            if out.len() >= MAX_CANDIDATES {
                break;
            }
        }
    }

    out
}

fn enqueue_cand(
    out: &mut Vec<String>,
    visited: &mut HashSet<String>,
    queue: &mut VecDeque<(String, usize)>,
    s: String,
    depth: usize,
) {
    let s = s.trim();
    if s.is_empty() || out.len() >= MAX_CANDIDATES {
        return;
    }
    let owned = s.to_string();
    if visited.insert(owned.clone()) {
        out.push(owned.clone());
        if depth < MAX_DEPTH {
            queue.push_back((owned, depth));
        }
    }
}

fn strip_expressive_tail(s: &str) -> String {
    let mut cur = s.trim().to_string();
    loop {
        let next = cur
            .trim_end_matches(['ー', '〜', '～', 'っ', 'ッ', '!', '！', '?', '？', '。', '、'])
            .to_string();
        if next.len() == cur.len() {
            break;
        }
        cur = next;
    }
    cur
}

fn restore_o_row_long_vowel(s: &str) -> Vec<String> {
    let cleaned = s.trim_end_matches(['!', '！', '?', '？', 'っ', 'ッ']);
    let Some(stem) = cleaned.strip_suffix('ー') else {
        return Vec::new();
    };
    let hira_stem = katakana_to_hiragana(stem);
    let mut out = Vec::new();
    for base in [stem.to_string(), hira_stem] {
        if let Some(last) = base.chars().last()
            && is_o_row_kana(last)
        {
            let mut restored = base.clone();
            restored.push('う');
            out.push(restored);
        }
    }
    out
}

fn is_o_row_kana(c: char) -> bool {
    matches!(
        c,
        'お' | 'こ' | 'ご' | 'そ' | 'ぞ' | 'と' | 'ど' | 'の' | 'ほ' | 'ぼ' | 'ぽ' | 'も' | 'よ' | 'ろ' | 'を'
    )
}

fn godan_i_to_u(c: char) -> Option<char> {
    Some(match c {
        'い' => 'う',
        'き' => 'く',
        'ぎ' => 'ぐ',
        'し' => 'す',
        'ち' => 'つ',
        'に' => 'ぬ',
        'び' => 'ぶ',
        'み' => 'む',
        'り' => 'る',
        _ => return None,
    })
}

fn godan_a_to_u(c: char) -> Option<char> {
    Some(match c {
        'わ' => 'う',
        'か' => 'く',
        'が' => 'ぐ',
        'さ' => 'す',
        'た' => 'つ',
        'な' => 'ぬ',
        'ば' => 'ぶ',
        'ま' => 'む',
        'ら' => 'る',
        _ => return None,
    })
}

fn godan_e_to_u(c: char) -> Option<char> {
    Some(match c {
        'え' => 'う',
        'け' => 'く',
        'げ' => 'ぐ',
        'せ' => 'す',
        'て' => 'つ',
        'ね' => 'ぬ',
        'べ' => 'ぶ',
        'め' => 'む',
        'れ' => 'る',
        _ => return None,
    })
}

fn godan_o_to_u(c: char) -> Option<char> {
    Some(match c {
        'お' => 'う',
        'こ' => 'く',
        'ご' => 'ぐ',
        'そ' => 'す',
        'と' => 'つ',
        'の' => 'ぬ',
        'ぼ' => 'ぶ',
        'も' => 'む',
        'ろ' => 'る',
        _ => return None,
    })
}

fn replace_last_char_with(s: &str, f: fn(char) -> Option<char>) -> Option<String> {
    let mut chars: Vec<char> = s.chars().collect();
    let last = *chars.last()?;
    let repl = f(last)?;
    chars.pop();
    chars.push(repl);
    Some(chars.into_iter().collect())
}

fn strip_last_char(s: &str) -> Option<(&str, char)> {
    let mut iter = s.char_indices();
    let (idx, ch) = iter.next_back()?;
    Some((&s[..idx], ch))
}

fn expand_single_step(w: &str) -> Vec<String> {
    let mut out = Vec::new();

    let stripped = strip_expressive_tail(w);
    if stripped != w && !stripped.is_empty() {
        out.push(stripped.clone());
    }
    for lv in restore_o_row_long_vowel(w) {
        out.push(lv);
    }

    // --- 1. Direct anime slang irregulars ---
    match w {
        "すげぇ" | "すげえ" | "すげー" | "スゲー" | "スゲェ" => out.push("すごい".into()),
        "ちげぇ" | "ちげえ" | "ちげー" | "チゲー" => {
            out.push("違う".into());
            out.push("ちがう".into());
        }
        "ねぇ" | "ねえ" | "ねー" => {
            out.push("ない".into());
            out.push("無い".into());
        }
        "ほんと" | "ほんとー" | "ホント" | "ホントー" => {
            out.push("本当".into());
            out.push("ほんとう".into());
        }
        "いい" | "ええ" | "えぇ" => out.push("よい".into()),
        "よい" => out.push("いい".into()),
        "こい" => out.push("くる".into()),
        "来い" => out.push("来る".into()),
        "しろ" | "せよ" => out.push("する".into()),
        _ => {}
    }

    // --- 2. Colloquial vowel-coalesced i-adjectives (-ぇ / -え / -ー / -ぃ) ---
    let base_slang = w.trim_end_matches(['!', '！', '?', '？', '〜', '～', 'っ', 'ッ']);
    for (suf, repls) in [
        ("べぇ", &["ばい"][..]),
        ("べえ", &["ばい"][..]),
        ("べー", &["ばい"][..]),
        ("めぇ", &["まい"][..]),
        ("めえ", &["まい"][..]),
        ("めー", &["まい"][..]),
        ("せぇ", &["さい"][..]),
        ("せえ", &["さい"][..]),
        ("せー", &["さい"][..]),
        ("てぇ", &["たい"][..]),
        ("てえ", &["たい"][..]),
        ("てー", &["たい"][..]),
        ("けぇ", &["かい"][..]),
        ("けえ", &["かい"][..]),
        ("けー", &["かい"][..]),
        ("げぇ", &["がい", "ごい"][..]),
        ("げえ", &["がい", "ごい"][..]),
        ("げー", &["がい", "ごい"][..]),
        ("れぇ", &["らい"][..]),
        ("れえ", &["らい"][..]),
        ("れー", &["らい"][..]),
        ("ねぇ", &["ない"][..]),
        ("ねえ", &["ない"][..]),
        ("ねー", &["ない"][..]),
        ("えぇ", &["よい", "わい", "あい", "おい", "うい"][..]),
        ("ええ", &["よい", "わい", "あい", "おい", "うい"][..]),
        ("えー", &["よい", "わい", "あい", "おい", "うい"][..]),
        ("みぃ", &["むい"][..]),
        ("りぃ", &["るい"][..]),
        ("ちぃ", &["つい"][..]),
    ] {
        if let Some(stem) = base_slang.strip_suffix(suf)
            && !stem.is_empty()
        {
            for r in repls {
                out.push(format!("{stem}{r}"));
            }
        }
    }
    if let Some((stem, ch)) = strip_last_char(base_slang)
        && matches!(ch, 'ぇ' | 'え' | 'ぃ' | 'ー')
        && !stem.is_empty()
        && stem.chars().last().is_some_and(|c| c as u32 >= 0x4E00)
        && contains_kanji(stem)
    {
        out.push(format!("{stem}い"));
    }

    // --- 3. Spoken verb/auxiliary contractions ---
    for (suf, repl) in [
        ("ねー", "ない"),
        ("ねぇ", "ない"),
        ("ねえ", "ない"),
    ] {
        if let Some(s) = w.strip_suffix(suf)
            && !s.is_empty()
        {
            out.push(format!("{s}{repl}"));
        }
    }
    if let Some(s) = w.strip_suffix("んない")
        && !s.is_empty()
    {
        for r in ["らない", "れない", "りない", "ない"] {
            out.push(format!("{s}{r}"));
        }
    }

    // -ちゃう / -ちまう / -っちまう / -じゃう / -じまう
    for (suf, bridge_forms) in [
        ("っちゃった", &["てしまった", "て"][..]),
        ("っちゃって", &["てしまって", "て"][..]),
        ("っちまった", &["てしまった", "て"][..]),
        ("っちまって", &["てしまって", "て"][..]),
        ("っちまう", &["てしまう", "て"][..]),
        ("ちゃった", &["てしまった", "て"][..]),
        ("ちゃって", &["てしまって", "て"][..]),
        ("ちゃったら", &["てしまったら", "て"][..]),
        ("ちゃったり", &["てしまったり", "て"][..]),
        ("ちまった", &["てしまった", "て"][..]),
        ("ちまって", &["てしまって", "て"][..]),
        ("ちゃう", &["てしまう", "て"][..]),
        ("ちまう", &["てしまう", "て"][..]),
        ("ちゃっ", &["てしまっ", "て"][..]),
        ("ちまっ", &["てしまっ", "て"][..]),
        ("ちゃい", &["てしまい", "て"][..]),
        ("ちゃえ", &["てしまえ", "て"][..]),
        ("ちゃえば", &["てしまえば", "て"][..]),
        ("ちゃお", &["てしまお", "て"][..]),
        ("じゃった", &["でしまった", "で"][..]),
        ("じゃって", &["でしまって", "で"][..]),
        ("じゃったら", &["でしまったら", "で"][..]),
        ("じまった", &["でしまった", "で"][..]),
        ("じまって", &["でしまって", "で"][..]),
        ("じゃう", &["でしまう", "で"][..]),
        ("じまう", &["でしまう", "で"][..]),
        ("じゃっ", &["でしまっ", "で"][..]),
        ("じまっ", &["でしまっ", "で"][..]),
        ("じゃい", &["でしまい", "で"][..]),
        ("じゃえ", &["でしまえ", "で"][..]),
        ("じゃお", &["でしまお", "で"][..]),
        // -てる / -でる / -とる / -どる
        ("てる", &["ている", "て"][..]),
        ("てた", &["ていた", "て"][..]),
        ("てて", &["ていて", "て"][..]),
        ("てない", &["ていない", "て"][..]),
        ("てなかった", &["ていなかった", "て"][..]),
        ("てます", &["ています", "て"][..]),
        ("てました", &["ていました", "て"][..]),
        ("てません", &["ていません", "て"][..]),
        ("てろ", &["ていろ", "て"][..]),
        ("でる", &["でいる", "で"][..]),
        ("でた", &["でいた", "で"][..]),
        ("でて", &["でいて", "で"][..]),
        ("でない", &["でいない", "で"][..]),
        ("でなかった", &["でいなかった", "で"][..]),
        ("でます", &["でいます", "で"][..]),
        ("でました", &["でいました", "で"][..]),
        ("でろ", &["でいろ", "で"][..]),
        ("とる", &["ている", "て"][..]),
        ("とった", &["ていた", "て"][..]),
        ("どる", &["でいる", "で"][..]),
        ("どった", &["でいた", "で"][..]),
        // -とく / -どく
        ("といた", &["ておいた", "て"][..]),
        ("といて", &["ておいて", "て"][..]),
        ("とく", &["ておく", "て"][..]),
        ("とい", &["ておい", "て"][..]),
        ("とけ", &["ておけ", "て"][..]),
        ("どいた", &["でおいた", "で"][..]),
        ("どいて", &["でおいて", "で"][..]),
        ("どく", &["でおく", "で"][..]),
        ("どい", &["でおい", "で"][..]),
        ("どけ", &["でおけ", "で"][..]),
        // -てく / -でく
        ("てった", &["ていった", "て"][..]),
        ("てって", &["ていって", "て"][..]),
        ("てく", &["ていく", "て"][..]),
        ("てっ", &["ていっ", "て"][..]),
        ("でった", &["でいった", "で"][..]),
        ("でって", &["でいって", "で"][..]),
        ("でく", &["でいく", "で"][..]),
        // -なきゃ / -なくちゃ
        ("なきゃ", &["なければ"][..]),
        ("なくちゃ", &["なければ"][..]),
        // Standard compound auxiliaries (-てしまう / -ている / -ておく / -ていく)
        ("てしまった", &["て"][..]),
        ("てしまう", &["て"][..]),
        ("でしまった", &["で"][..]),
        ("でしまう", &["で"][..]),
        ("ている", &["て"][..]),
        ("ていた", &["て"][..]),
        ("ていない", &["て"][..]),
        ("でいる", &["で"][..]),
        ("でいた", &["で"][..]),
        ("ておく", &["て"][..]),
        ("ておいた", &["て"][..]),
        ("ておいて", &["て"][..]),
        ("でおく", &["で"][..]),
        ("ていく", &["て"][..]),
        ("ていった", &["て"][..]),
        ("でいく", &["で"][..]),
    ] {
        if let Some(s) = w.strip_suffix(suf)
            && !s.is_empty()
        {
            for b in bridge_forms {
                out.push(format!("{s}{b}"));
            }
        }
    }

    // --- 4. i-Adjectives ---
    for suf in [
        "くなかった",
        "くなければ",
        "かったら",
        "かった",
        "くない",
        "くなくて",
        "ければ",
        "くて",
        "く",
        "さ",
        "すぎる",
        "すぎた",
        "そう",
        "がる",
        "がった",
    ] {
        if let Some(stem) = w.strip_suffix(suf)
            && !stem.is_empty()
        {
            out.push(format!("{stem}い"));
            if let Some(prefix) = stem.strip_suffix('よ') {
                out.push(format!("{prefix}いい"));
            }
        }
    }

    // --- 5. Polite & Ren'yōkei Verb Suffixes ---
    for suf in [
        "ませんでした",
        "ましょう",
        "まして",
        "ました",
        "ません",
        "ます",
        "たかった",
        "たくない",
        "たい",
        "たがる",
        "たがった",
        "すぎる",
        "すぎた",
        "やすい",
        "にくい",
        "ながら",
        "そう",
    ] {
        if let Some(stem) = w.strip_suffix(suf)
            && !stem.is_empty()
        {
            out.push(format!("{stem}る"));
            if let Some(u_form) = replace_last_char_with(stem, godan_i_to_u) {
                out.push(u_form);
            }
            if stem == "し" {
                out.push("する".into());
            } else if let Some(noun) = stem.strip_suffix('し')
                && noun.chars().count() >= 2
            {
                out.push(format!("{noun}する"));
                out.push(noun.to_string());
            } else if stem == "き" {
                out.push("くる".into());
            } else if stem == "来" {
                out.push("来る".into());
            }
        }
    }

    // --- 6. Te / Ta / Tara / Tari Verb Forms ---
    for suf in ["たら", "たり", "て", "た"] {
        if let Some(s) = w.strip_suffix(suf)
            && !s.is_empty()
        {
            if let Some(r) = s.strip_suffix('っ')
                && !r.is_empty()
            {
                out.push(format!("{r}る"));
                out.push(format!("{r}う"));
                out.push(format!("{r}つ"));
                out.push(format!("{r}く")); // 行く / いく
            }
            if let Some(r) = s.strip_suffix('い')
                && !r.is_empty()
            {
                out.push(format!("{r}く"));
            }
            if let Some(r) = s.strip_suffix('し') {
                if r.is_empty() {
                    out.push("する".into());
                } else {
                    out.push(format!("{r}す"));
                    out.push(format!("{r}する"));
                    out.push(r.to_string());
                }
            }
            out.push(format!("{s}る"));
            if s == "き" {
                out.push("くる".into());
            } else if s == "来" {
                out.push("来る".into());
            }
        }
    }

    for suf in ["だら", "だり", "で", "だ"] {
        if let Some(s) = w.strip_suffix(suf)
            && !s.is_empty()
        {
            if let Some(r) = s.strip_suffix('ん')
                && !r.is_empty()
            {
                out.push(format!("{r}む"));
                out.push(format!("{r}ぶ"));
                out.push(format!("{r}ぬ"));
            }
            if let Some(r) = s.strip_suffix('い')
                && !r.is_empty()
            {
                out.push(format!("{r}ぐ"));
            }
        }
    }

    // --- 7. Negative / Mizenkei / Passive / Potential / Causative ---
    for suf in [
        "なかった",
        "なければ",
        "なくて",
        "ないで",
        "ない",
        "なく",
        "ず",
        "ぬ",
        "ん",
    ] {
        if let Some(s) = w.strip_suffix(suf)
            && !s.is_empty()
        {
            out.push(format!("{s}る"));
            if let Some(u_form) = replace_last_char_with(s, godan_a_to_u) {
                out.push(u_form);
            }
            if s == "し" || s == "せ" {
                out.push("する".into());
            } else if let Some(noun) = s.strip_suffix('し')
                && noun.chars().count() >= 2
            {
                out.push(format!("{noun}する"));
                out.push(noun.to_string());
            } else if s == "こ" {
                out.push("くる".into());
            } else if s == "来" {
                out.push("来る".into());
            }
        }
    }

    for suf in ["させられる", "られる", "させる"] {
        if let Some(s) = w.strip_suffix(suf)
            && !s.is_empty()
        {
            out.push(format!("{s}る"));
            if s == "こ" {
                out.push("くる".into());
            } else if s == "来" {
                out.push("来る".into());
            }
        }
    }

    if let Some(s) = w.strip_suffix("される") {
        if s.is_empty() {
            out.push("する".into());
        } else {
            out.push(format!("{s}する"));
            out.push(s.to_string());
            out.push(format!("{s}す"));
        }
    }

    for suf in ["れる", "せる"] {
        if let Some(s) = w.strip_suffix(suf)
            && !s.is_empty()
        {
            if suf == "れる" {
                // Ichidan ra-nuki (見れる -> 見る, 食べれる -> 食べる)
                out.push(format!("{s}る"));
                if let Some(u_form) = replace_last_char_with(s, godan_e_to_u) {
                    out.push(u_form);
                }
            }
            if let Some(u_form) = replace_last_char_with(s, godan_a_to_u) {
                out.push(u_form);
            }
        }
    }

    // Godan potential (e-row + る): 買える → 買う, 書ける → 書く, 話せる → 話す, 読める → 読む
    if let Some(s) = w.strip_suffix('る')
        && s.chars().count() >= 2
        && let Some(u_form) = replace_last_char_with(s, godan_e_to_u)
    {
        out.push(u_form);
    }

    // --- 8. Volitional, Imperative & Ba-Conditional ---
    if let Some(s) = w.strip_suffix("よう")
        && !s.is_empty()
    {
        out.push(format!("{s}る"));
        if s == "こ" {
            out.push("くる".into());
        } else if s == "来" {
            out.push("来る".into());
        } else if s == "し" {
            out.push("する".into());
        }
    }

    if let Some(s) = w.strip_suffix('う')
        && let Some(u_form) = replace_last_char_with(s, godan_o_to_u)
    {
        out.push(u_form);
    }

    if let Some(s) = w.strip_suffix('ば')
        && !s.is_empty()
    {
        if let Some(r) = s.strip_suffix('れ')
            && !r.is_empty()
        {
            out.push(format!("{r}る"));
        }
        if let Some(u_form) = replace_last_char_with(s, godan_e_to_u) {
            out.push(u_form);
        }
    }

    if let Some(s) = w.strip_suffix('ろ')
        && !s.is_empty()
    {
        out.push(format!("{s}る"));
    }

    if w.chars().count() >= 2
        && let Some(u_form) = replace_last_char_with(w, godan_e_to_u)
    {
        out.push(u_form);
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_godan_potential() {
        for (conj, base) in [
            ("買える", "買う"),
            ("書ける", "書く"),
            ("話せる", "話す"),
            ("読める", "読む"),
            ("泳げる", "泳ぐ"),
            ("行けない", "行く"),
            ("買えなかった", "買う"),
        ] {
            assert!(deconjugate_candidates(conj).contains(&base.to_string()), "{conj} -> {base}");
        }
    }

    #[test]
    fn test_deconjugate_slang_and_contractions() {
        assert!(deconjugate_candidates("すげぇ").contains(&"すごい".to_string()));
        assert!(deconjugate_candidates("やべー").contains(&"やばい".to_string()));
        assert!(deconjugate_candidates("わかんない").contains(&"わかる".to_string()));
        assert!(deconjugate_candidates("食べちゃった").contains(&"食べる".to_string()));
        assert!(deconjugate_candidates("死んじゃった").contains(&"死ぬ".to_string()));
        assert!(deconjugate_candidates("見れない").contains(&"見る".to_string()));
        assert!(deconjugate_candidates("置いといて").contains(&"置く".to_string()));
        assert!(deconjugate_candidates("よかった").contains(&"いい".to_string()));
        assert!(deconjugate_candidates("よかった").contains(&"よい".to_string()));
        assert!(deconjugate_candidates("ありがとー").contains(&"ありがとう".to_string()));
        assert!(deconjugate_candidates("痛ぇ").contains(&"痛い".to_string()));
    }
}
