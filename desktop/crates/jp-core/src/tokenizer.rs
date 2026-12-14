use anyhow::{Context, Result};
use lindera::analysis::tokenizer::Tokenizer;
use lindera::dictionary::load_dictionary;
use lindera::mode::Mode;
use lindera::segmenter::Segmenter;
use serde::{Deserialize, Serialize};

use crate::furigana::{RubySpan, katakana_to_hiragana, split_furigana};

/// Catégorie grammaticale simplifiée pour l'affichage et le filtrage i+1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PartOfSpeech {
    Noun,
    Verb,
    Adjective,
    Adverb,
    Particle,
    Auxiliary,
    Conjunction,
    Interjection,
    Prefix,
    Symbol,
    Other,
}

impl PartOfSpeech {
    pub fn from_ipadic(pos: &str) -> Self {
        match pos {
            "名詞" => Self::Noun,
            "動詞" => Self::Verb,
            "形容詞" | "連体詞" => Self::Adjective,
            "副詞" => Self::Adverb,
            "助詞" => Self::Particle,
            "助動詞" => Self::Auxiliary,
            "接続詞" => Self::Conjunction,
            "感動詞" => Self::Interjection,
            "接頭詞" => Self::Prefix,
            "記号" => Self::Symbol,
            _ => Self::Other,
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::Noun => "Noun",
            Self::Verb => "Verb",
            Self::Adjective => "Adjective",
            Self::Adverb => "Adverb",
            Self::Particle => "Particle",
            Self::Auxiliary => "Auxiliary",
            Self::Conjunction => "Conjunction",
            Self::Interjection => "Interjection",
            Self::Prefix => "Prefix",
            Self::Symbol => "Symbol",
            Self::Other => "Other",
        }
    }

    pub fn label_fr(self) -> &'static str {
        match self {
            Self::Noun => "Nom",
            Self::Verb => "Verbe",
            Self::Adjective => "Adjectif",
            Self::Adverb => "Adverbe",
            Self::Particle => "Particule",
            Self::Auxiliary => "Auxiliaire",
            Self::Conjunction => "Conjonction",
            Self::Interjection => "Interjection",
            Self::Prefix => "Préfixe",
            Self::Symbol => "Ponctuation",
            Self::Other => "Autre",
        }
    }

    /// Indique si le token est un mot porteur de sens pertinent pour le calcul i+1.
    pub fn is_content_word(self) -> bool {
        matches!(
            self,
            Self::Noun | Self::Verb | Self::Adjective | Self::Adverb | Self::Interjection
        )
    }
}

/// Un mot segmenté prêt à être affiché dans les sous-titres interactifs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JpToken {
    /// Texte tel qu'il apparaît dans la phrase (ex: "食べなかった").
    pub surface: String,
    /// Forme du dictionnaire déconjuguée (ex: "食べる").
    pub base_form: String,
    /// Lecture complète de `surface` en hiragana (ex: "たべなかった").
    pub reading_hira: String,
    /// Catégorie grammaticale principale.
    pub pos: PartOfSpeech,
    /// Détail grammatical brut (ex: "動詞・自立").
    pub pos_detail: String,
    /// Découpage Kanji / Furigana pour le rendu au-dessus du mot.
    pub ruby_spans: Vec<RubySpan>,
    /// When this token was fused from several IPADIC pieces by the dictionary pass
    /// (生徒会長 = 生徒 + 会長), the original pieces; empty otherwise.
    #[serde(default)]
    pub parts: Vec<JpToken>,
}

impl JpToken {
    pub fn is_clickable(&self) -> bool {
        self.pos != PartOfSpeech::Symbol && !self.surface.trim().is_empty()
    }
}

/// Analyseur morphologique japonais embarqué (IPADIC via Lindera).
pub struct JpTokenizer {
    inner: Tokenizer,
}

impl JpTokenizer {
    pub fn new() -> Result<Self> {
        let dictionary = load_dictionary("embedded://ipadic")
            .context("Échec du chargement du dictionnaire IPADIC embarqué")?;
        let segmenter = Segmenter::new(Mode::Normal, dictionary, None);
        let inner = Tokenizer::new(segmenter);
        Ok(Self { inner })
    }

    /// Découpe une phrase japonaise en tokens interactifs en regroupant les suffixes
    /// de conjugaison attachés aux verbes et adjectifs.
    pub fn tokenize(&self, text: &str) -> Result<Vec<JpToken>> {
        if text.trim().is_empty() {
            return Ok(Vec::new());
        }

        let mut raw_tokens = self
            .inner
            .tokenize(text)
            .context("Erreur lors de la tokenisation japonaise")?;

        let mut merged: Vec<JpToken> = Vec::with_capacity(raw_tokens.len());

        for tok in raw_tokens.iter_mut() {
            let surface = tok.surface.to_string();
            let details = tok.details();

            let pos_raw = details.first().copied().unwrap_or("*");
            let pos_sub1 = details.get(1).copied().unwrap_or("*");
            let base_raw = details.get(6).copied().unwrap_or("*");
            let reading_raw = details.get(7).copied().unwrap_or("*");

            let pos = PartOfSpeech::from_ipadic(pos_raw);
            let base_form = if base_raw != "*" && !base_raw.is_empty() {
                base_raw.to_string()
            } else {
                surface.clone()
            };

            let reading_hira = if reading_raw != "*" && !reading_raw.is_empty() {
                katakana_to_hiragana(reading_raw)
            } else {
                katakana_to_hiragana(&surface)
            };

            let spans = split_furigana(&surface, &reading_hira);

            // Doit-on fusionner ce suffixe grammatical avec le verbe/adjectif/mot précédent ?
            let is_inflection_suffix = matches!(pos, PartOfSpeech::Auxiliary)
                || (pos_raw == "助詞"
                    && pos_sub1 == "接続助詞"
                    && matches!(
                        surface.as_str(),
                        "て" | "で" | "ちゃ" | "じゃ" | "ば" | "たら" | "だら"
                    ))
                || (matches!(pos_raw, "動詞" | "形容詞") && pos_sub1 == "接尾")
                || (pos_raw == "動詞"
                    && pos_sub1 == "非自立"
                    && (matches!(
                        base_form.as_str(),
                        "いる"
                            | "る"
                            | "てる"
                            | "でる"
                            | "とる"
                            | "どる"
                            | "ちゃう"
                            | "じゃう"
                            | "ちまう"
                            | "じまう"
                            | "おく"
                            | "とく"
                            | "どく"
                            | "しまう"
                            | "いく"
                            | "く"
                    ) || matches!(
                        surface.as_str(),
                        "いる"
                            | "る"
                            | "てる"
                            | "でる"
                            | "とる"
                            | "どる"
                            | "ちゃう"
                            | "じゃう"
                            | "ちまう"
                            | "じまう"
                            | "おく"
                            | "とく"
                            | "どく"
                            | "しまう"
                            | "いく"
                            | "く"
                    )));

            let is_expressive_tail = matches!(surface.as_str(), "ー" | "〜" | "～" | "っ" | "ッ");

            if is_inflection_suffix
                && let Some(prev) = merged.last_mut()
                && matches!(prev.pos, PartOfSpeech::Verb | PartOfSpeech::Adjective)
            {
                prev.surface.push_str(&surface);
                prev.reading_hira.push_str(&reading_hira);
                prev.ruby_spans.extend(spans);
                continue;
            }

            if is_expressive_tail
                && let Some(prev) = merged.last_mut()
                && matches!(
                    prev.pos,
                    PartOfSpeech::Verb
                        | PartOfSpeech::Adjective
                        | PartOfSpeech::Adverb
                        | PartOfSpeech::Interjection
                        | PartOfSpeech::Noun
                )
            {
                prev.surface.push_str(&surface);
                prev.reading_hira.push_str(&reading_hira);
                prev.ruby_spans.extend(spans);
                continue;
            }

            let pos_detail = if pos_sub1 != "*" {
                format!("{pos_raw}・{pos_sub1}")
            } else {
                pos_raw.to_string()
            };

            merged.push(JpToken {
                surface,
                base_form,
                reading_hira,
                pos,
                pos_detail,
                ruby_spans: spans,
                parts: Vec::new(),
            });
        }

        Ok(merged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tokenize_and_deconjugate() {
        let tokenizer = JpTokenizer::new().expect("tokenizer init");
        let tokens = tokenizer.tokenize("昨日、寿司を食べなかった。").expect("tokenize");

        let verb = tokens
            .iter()
            .find(|t| t.base_form == "食べる")
            .expect("should find verb 食べる");
        assert_eq!(verb.surface, "食べなかった");
        assert_eq!(verb.reading_hira, "たべなかった");
    }
}
