//! Sentence analysis on click. **Fully local** (no network): the imported dictionary plus embedded
//! rules. Supporter feature [`Feature::GrammarAnalysis`]; the single-word lookup stays free.
//!
//! Honest scope: this is *not* a morphological analyser (no vibrato/lindera model is embedded —
//! it would add tens of MB and a licence to track). Segmentation is a longest-match over the
//! dictionary with a small deconjugator (verbs, i-adjectives), and grammar structures are found by
//! pattern rules. It will mis-segment some sentences; the UI says so. Replacing the segmenter by a
//! real tokenizer is listed as technical debt.

use licensing::{Feature, FeatureGate};
use regex::Regex;
use serde::Serialize;

use crate::lexicon::{DictEntry, Lexicon, LexiconError};
use crate::error::{FeatureError, FeatureResult};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Token {
    pub surface: String,
    /// Dictionary form when the surface is inflected.
    pub base: Option<String>,
    /// Reading of the dictionary form (furigana source); `None` for kana-only or unknown tokens.
    pub reading: Option<String>,
    pub pos: String,
    pub gloss: Option<String>,
    /// Character offsets (end exclusive).
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GrammarPoint {
    pub id: &'static str,
    pub pattern: &'static str,
    pub meaning_fr: &'static str,
    /// 1 = N1 … 5 = N5.
    pub jlpt: u8,
    pub matched: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Analysis {
    pub sentence: String,
    pub tokens: Vec<Token>,
    pub points: Vec<GrammarPoint>,
    /// Hardest structure found (smallest N number), if any.
    pub estimated_jlpt: Option<u8>,
    pub clicked_token: Option<usize>,
    pub note: &'static str,
}

const NOTE: &str = "Analyse approximative (segmentation par dictionnaire, règles embarquées) : elle peut se tromper.";

// ---------------------------------------------------------------- deconjugation

fn row(c: char, from: &[(char, char)]) -> Option<char> {
    from.iter().find(|(a, _)| *a == c).map(|(_, b)| *b)
}
const I_ROW: &[(char, char)] = &[('い', 'う'), ('き', 'く'), ('ぎ', 'ぐ'), ('し', 'す'), ('ち', 'つ'), ('に', 'ぬ'), ('び', 'ぶ'), ('み', 'む'), ('り', 'る')];
const A_ROW: &[(char, char)] = &[('わ', 'う'), ('か', 'く'), ('が', 'ぐ'), ('さ', 'す'), ('た', 'つ'), ('な', 'ぬ'), ('ば', 'ぶ'), ('ま', 'む'), ('ら', 'る')];
const E_ROW: &[(char, char)] = &[('え', 'う'), ('け', 'く'), ('げ', 'ぐ'), ('せ', 'す'), ('て', 'つ'), ('ね', 'ぬ'), ('べ', 'ぶ'), ('め', 'む'), ('れ', 'る')];
const O_ROW: &[(char, char)] = &[('お', 'う'), ('こ', 'く'), ('ご', 'ぐ'), ('そ', 'す'), ('と', 'つ'), ('の', 'ぬ'), ('ぼ', 'ぶ'), ('も', 'む'), ('ろ', 'る')];

type Row = &'static [(char, char)];
/// (inflection suffix, kana row of the stem's last character, also try ichidan stem + る)
type DeconjRule = (&'static str, Row, bool);

/// Candidate dictionary forms of an inflected `span` (verbs and i-adjectives).
pub fn deconjugate(span: &str) -> Vec<String> {
    let mut out = Vec::new();
    // progressive / state: …ている, …ていた, …ています, …でいる
    for aux in ["いません", "いました", "います", "いない", "いた", "いる"] {
        if let Some(head) = span.strip_suffix(aux) {
            if head.ends_with('て') || head.ends_with('で') {
                out.extend(deconjugate(head));
            }
        }
    }
    let rules: &[DeconjRule] = &[
        ("ませんでした", I_ROW, true), ("ました", I_ROW, true), ("ません", I_ROW, true), ("ます", I_ROW, true),
        ("たかった", I_ROW, true), ("たくない", I_ROW, true), ("たい", I_ROW, true),
        ("なかった", A_ROW, true), ("ない", A_ROW, true),
        ("れば", E_ROW, false), ("ば", E_ROW, false),
        ("よう", O_ROW, true), ("おう", O_ROW, false),
    ];
    // (suffix, row, ichidan: also try stem + る)
    for (suffix, r, ichidan) in rules {
        let Some(stem) = span.strip_suffix(suffix) else { continue };
        if stem.is_empty() {
            continue;
        }
        let mut chars: Vec<char> = stem.chars().collect();
        if let Some(c) = chars.pop() {
            if let Some(u) = row(c, r) {
                chars.push(u);
                out.push(chars.iter().collect());
            }
        }
        if *ichidan || *suffix == "れば" {
            out.push(format!("{stem}る"));
        }
    }
    // irregular verbs: する / 来る
    for suffix in ["ませんでした", "ました", "ません", "ます", "たかった", "たくない", "たい", "なかった", "ない", "れば", "よう", "て", "た"] {
        match span.strip_suffix(suffix) {
            Some("し") | Some("さ") if suffix != "れば" => out.push("する".into()),
            Some("き") | Some("こ") => out.push("くる".into()),
            Some("来") | Some("来て") => out.push("来る".into()),
            _ => {}
        }
    }
    // te / ta forms
    for suffix in ["て", "で", "た", "だ"] {
        let Some(stem) = span.strip_suffix(suffix) else { continue };
        if stem.is_empty() {
            continue;
        }
        let last = stem.chars().last().unwrap_or(' ');
        let head: String = stem.chars().take(stem.chars().count() - 1).collect();
        match (last, suffix) {
            ('っ', "て" | "た") => out.extend(["う", "つ", "る"].map(|e| format!("{head}{e}"))),
            ('ん', "で" | "だ") => out.extend(["ぬ", "ぶ", "む"].map(|e| format!("{head}{e}"))),
            ('い', "て" | "た") => out.push(format!("{head}く")),
            ('い', "で" | "だ") => out.push(format!("{head}ぐ")),
            ('し', "て" | "た") => out.push(format!("{head}す")),
            _ => {}
        }
        if matches!(suffix, "て" | "た") {
            out.push(format!("{stem}る"));
        }
    }
    // i-adjectives
    for suffix in ["くなかった", "くない", "かった", "くて", "ければ"] {
        if let Some(stem) = span.strip_suffix(suffix) {
            if !stem.is_empty() {
                out.push(format!("{stem}い"));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn pos_label(pos: &str) -> String {
    let p = pos.split(',').next().unwrap_or("");
    match p {
        "" => "—",
        x if x.starts_with("v") => "verbe",
        x if x.starts_with("adj-i") => "adjectif en い",
        x if x.starts_with("adj") => "adjectif",
        "prt" => "particule",
        "n" | "n-adv" | "n-t" | "n-suf" | "n-pref" => "nom",
        x if x.starts_with("adv") => "adverbe",
        "aux" | "aux-v" | "aux-adj" => "auxiliaire",
        "conj" => "conjonction",
        "pn" => "pronom",
        "int" => "interjection",
        "exp" => "expression",
        "ctr" => "compteur",
        _ => "autre",
    }
    .to_string()
}

fn is_verb_or_adj(pos: &str) -> bool {
    pos.split(',').any(|p| p.starts_with('v') || p.starts_with("adj"))
}

fn token_from(e: &DictEntry, surface: String, base: Option<String>, start: usize, end: usize) -> Token {
    let has_kanji = e.expression.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
    Token {
        surface,
        base,
        reading: has_kanji.then(|| e.reading.clone()),
        pos: pos_label(&e.pos),
        gloss: e.glosses.first().cloned(),
        start,
        end,
    }
}

async fn segment(dict: &dyn Lexicon, chars: &[char]) -> Result<Vec<Token>, LexiconError> {
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            i += 1;
            continue;
        }
        let max = (chars.len() - i).min(12);
        let mut found = None;
        'outer: for len in (1..=max).rev() {
            let span: String = chars[i..i + len].iter().collect();
            if let Some(e) = dict.lookup_exact(&span).await? {
                found = Some(token_from(&e, span, None, i, i + len));
                break;
            }
            if len >= 2 {
                for cand in deconjugate(&span) {
                    if let Some(e) = dict.lookup_exact(&cand).await? {
                        if is_verb_or_adj(&e.pos) {
                            found = Some(token_from(&e, span.clone(), Some(cand), i, i + len));
                            break 'outer;
                        }
                    }
                }
            }
        }
        match found {
            Some(t) => {
                i = t.end;
                tokens.push(t);
            }
            None => {
                let c = chars[i];
                let punct = !c.is_alphanumeric() && !('\u{3040}'..='\u{30ff}').contains(&c) && !('\u{4e00}'..='\u{9fff}').contains(&c);
                tokens.push(Token { surface: c.to_string(), base: None, reading: None, pos: if punct { "ponctuation".into() } else { "inconnu".into() }, gloss: None, start: i, end: i + 1 });
                i += 1;
            }
        }
    }
    Ok(tokens)
}

// ---------------------------------------------------------------- grammar structures

const STEM_END: &str = "いきぎしちにびみりえけげせてねべめれ";

struct Rule {
    id: &'static str,
    pattern: &'static str,
    meaning_fr: &'static str,
    jlpt: u8,
    regex: String,
}

fn rules() -> Vec<Rule> {
    let s = STEM_END;
    let r = |id, pattern, meaning_fr, jlpt, regex: String| Rule { id, pattern, meaning_fr, jlpt, regex };
    vec![
        r("te_iru", "〜ている", "action en cours ou état résultant", 5, "[てで]い(る|ます|ません|た|ました|ない|て)".into()),
        r("tai", "〜たい", "désir de faire", 5, format!("[{s}]た(い|かった|くない|くて)")),
        r("te_kara", "〜てから", "après avoir fait", 5, "[てで]から".into()),
        r("nakereba", "〜なければならない", "obligation (« il faut »)", 4, "なければ(ならない|いけない|なりません|いけません)?|なくてはいけない|なきゃ".into()),
        r("te_wa_ikenai", "〜てはいけない", "interdiction", 4, "[てで]は(いけ|なら)(ない|ません)".into()),
        r("temo_ii", "〜てもいい", "permission", 4, "[てで]も(いい|よい|かまわない)".into()),
        r("koto_ga_aru", "〜たことがある", "expérience passée", 4, "たこと(が)?(ある|ない|あります|ありません)".into()),
        r("you_to_omou", "〜ようと思う", "intention (forme volitive + と思う)", 4, "(よう|おう)と(思|おも)".into()),
        r("kamoshirenai", "〜かもしれない", "possibilité (« peut-être »)", 4, "かもしれ".into()),
        r("te_shimau", "〜てしまう", "achèvement ou regret", 4, "[てで]しま(う|った|います|いました)|ちゃった|じゃった".into()),
        r("nagara", "〜ながら", "simultanéité", 4, format!("[{s}]ながら")),
        r("sou", "〜そうだ", "apparence (« a l'air de »)", 4, format!("[{s}]そう(だ|です|な|に)")),
        r("rareru", "〜られる", "passif ou potentiel", 4, "られ(る|た|ない|ます|て)".into()),
        r("te_morau", "〜てもらう/あげる/くれる", "faire une action pour/par quelqu'un", 4, "[てで](もらう|もらった|あげる|あげた|くれる|くれた)".into()),
        r("nikui_yasui", "〜にくい/やすい", "difficile / facile à faire", 4, format!("[{s}](にくい|やすい)")),
        r("tsumori", "〜つもり", "intention", 4, "つもり".into()),
        r("node", "〜ので", "cause (« car, comme »)", 4, "ので".into()),
        r("noni", "〜のに", "contraste (« alors que »)", 4, "のに".into()),
        r("hazu", "〜はず", "attente, certitude", 3, "はず(だ|です|が|の)".into()),
        r("you_ni_naru", "〜ようになる", "changement progressif", 3, "ように(なる|なった|なります|なりました)".into()),
        r("koto_ni_suru", "〜ことにする", "décision personnelle", 3, "ことに(する|した|します|しました)".into()),
        r("saseru", "〜させる", "causatif", 3, "させ(る|た|ない|られ|ます)".into()),
        r("you_da", "〜ようだ", "apparence, comparaison", 3, "よう(だ|です|な)".into()),
        r("rashii", "〜らしい", "ouï-dire, apparence", 3, "らしい".into()),
        r("tame_ni", "〜ために", "but ou cause", 3, "ために".into()),
        r("beki", "〜べき", "devoir moral", 2, "べき".into()),
        r("wake_dewa_nai", "〜わけではない", "« ce n'est pas que… »", 2, "わけ(では|じゃ)ない".into()),
        r("zaru_wo_enai", "〜ざるを得ない", "ne pas pouvoir s'empêcher de", 1, "ざるを得な".into()),
    ]
}

fn char_offset(text: &str, byte: usize) -> usize {
    text[..byte].chars().count()
}

pub fn detect_points(text: &str) -> Vec<GrammarPoint> {
    let mut out = Vec::new();
    for rule in rules() {
        let Ok(re) = Regex::new(&rule.regex) else { continue };
        for m in re.find_iter(text) {
            out.push(GrammarPoint {
                id: rule.id,
                pattern: rule.pattern,
                meaning_fr: rule.meaning_fr,
                jlpt: rule.jlpt,
                matched: m.as_str().to_string(),
                start: char_offset(text, m.start()),
                end: char_offset(text, m.end()),
            });
        }
    }
    out.sort_by_key(|p| (p.start, p.end));
    out
}

/// Analyses the whole `sentence`; `click_idx` is the clicked character (highlighted token).
/// Locked without a Supporter licence.
pub async fn analyze(gate: &FeatureGate, dict: &dyn Lexicon, sentence: &str, click_idx: usize) -> FeatureResult<Analysis> {
    if !gate.is_enabled(Feature::GrammarAnalysis) {
        return Err(FeatureError::Locked(Feature::GrammarAnalysis.key()));
    }
    let chars: Vec<char> = sentence.chars().collect();
    let tokens = segment(dict, &chars).await?;
    let points = detect_points(sentence);
    let clicked_token = tokens.iter().position(|t| (t.start..t.end).contains(&click_idx));
    let estimated_jlpt = points.iter().map(|p| p.jlpt).min();
    Ok(Analysis { sentence: sentence.to_string(), tokens, points, estimated_jlpt, clicked_token, note: NOTE })
}
