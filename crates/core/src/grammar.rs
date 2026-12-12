//! Sentence analysis on click. **Fully local** (no network): the imported dictionary plus embedded
//! rules. Supporter feature [`Feature::GrammarAnalysis`]; the single-word lookup stays free.
//!
//! Honest scope: this is *not* a morphological analyser (no vibrato/lindera model is embedded —
//! it would add tens of MB and a licence to track). Segmentation is the dictionary segmenter of
//! [`crate::dictionary`] (best cut of the sentence into dictionary words and deinflected forms, see
//! [`crate::deinflect`]), and grammar structures are found by pattern rules. It will mis-segment some
//! sentences; the UI says so. Replacing the segmenter by a real tokenizer is listed as technical debt.

use licensing::{Feature, FeatureGate};
use regex::Regex;
use serde::Serialize;

use crate::dictionary::{Dictionary, Segment};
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

// ---------------------------------------------------------------- segmentation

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

fn token_of(seg: &Segment) -> Token {
    let (start, end) = (seg.span.start, seg.span.end);
    match &seg.entry {
        Some(e) => {
            let has_kanji = e.expression.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
            Token {
                surface: seg.span.surface.clone(),
                base: (!e.deinflection.is_empty() && e.expression != seg.span.surface).then(|| e.expression.clone()),
                reading: has_kanji.then(|| e.reading.clone()),
                pos: pos_label(&e.senses.first().map(|s| s.pos.join(",")).unwrap_or_default()),
                gloss: e.senses.first().and_then(|s| s.glosses.first().cloned()),
                start,
                end,
            }
        }
        None => {
            let c = seg.span.surface.chars().next().unwrap_or(' ');
            let punct = !c.is_alphanumeric() && !('\u{3040}'..='\u{30ff}').contains(&c) && !('\u{4e00}'..='\u{9fff}').contains(&c);
            Token { surface: seg.span.surface.clone(), base: None, reading: None, pos: if punct { "ponctuation".into() } else { "inconnu".into() }, gloss: None, start, end }
        }
    }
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
pub async fn analyze(gate: &FeatureGate, dict: &Dictionary, sentence: &str, click_idx: usize) -> FeatureResult<Analysis> {
    if !gate.is_enabled(Feature::GrammarAnalysis) {
        return Err(FeatureError::Locked(Feature::GrammarAnalysis.key()));
    }
    let tokens: Vec<Token> = dict.segment(sentence).await?.iter().map(token_of).collect();
    let points = detect_points(sentence);
    let clicked_token = tokens.iter().position(|t| (t.start..t.end).contains(&click_idx));
    let estimated_jlpt = points.iter().map(|p| p.jlpt).min();
    Ok(Analysis { sentence: sentence.to_string(), tokens, points, estimated_jlpt, clicked_token, note: NOTE })
}
