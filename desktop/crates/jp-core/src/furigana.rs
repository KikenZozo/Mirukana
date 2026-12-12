use serde::{Deserialize, Serialize};

/// Un segment d'affichage d'un mot japonais (avec furigana uniquement au-dessus des kanji).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RubySpan {
    /// Le texte affiché sur la ligne principale (kanji ou okurigana).
    pub text: String,
    /// La lecture en hiragana au-dessus (uniquement si `text` contient des kanji).
    pub ruby: Option<String>,
}

/// Indique si un caractère est un Kanji (idéogramme CJK ou marque de répétition 々).
pub fn is_kanji(c: char) -> bool {
    matches!(
        c,
        '\u{4E00}'..='\u{9FFF}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{F900}'..='\u{FAFF}'
        | '々' | '〆' | 'ヵ' | 'ヶ'
    )
}

pub fn contains_kanji(s: &str) -> bool {
    s.chars().any(is_kanji)
}

/// Indique si un caractère est japonais (Hiragana, Katakana ou Kanji).
pub fn is_japanese_char(c: char) -> bool {
    is_kanji(c) || matches!(c, '\u{3040}'..='\u{309F}' | '\u{30A0}'..='\u{30FF}')
}

/// Vérifie qu'une réplique contient réellement du japonais (et non de l'anglais/français).
pub fn contains_japanese(s: &str) -> bool {
    s.chars().any(is_japanese_char)
}

/// Convertit une chaîne contenant des katakana (ex: lecture IPADIC) en hiragana.
pub fn katakana_to_hiragana(input: &str) -> String {
    input
        .chars()
        .map(|c| match c {
            '\u{30A1}'..='\u{30F6}' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// Découpe intelligemment un mot (`surface`) et sa lecture (`reading_hira`) pour ne placer
/// les furigana qu'au-dessus des blocs de kanji (en isolant les okurigana de début/fin).
///
/// Exemple : `食べる` + `たべる` -> `[RubySpan("食", Some("た")), RubySpan("べる", None)]`
/// Exemple : `お水` + `おみず`   -> `[RubySpan("お", None), RubySpan("水", Some("みず"))]`
pub fn split_furigana(surface: &str, reading_hira: &str) -> Vec<RubySpan> {
    if surface.is_empty() {
        return Vec::new();
    }

    if !contains_kanji(surface) || reading_hira.is_empty() || surface == reading_hira {
        return vec![RubySpan {
            text: surface.to_string(),
            ruby: None,
        }];
    }

    let surf_chars: Vec<char> = surface.chars().collect();
    let read_chars: Vec<char> = katakana_to_hiragana(reading_hira).chars().collect();

    // 1. Retirer le préfixe kana commun (ex: お dans お水)
    let mut prefix_len = 0usize;
    while prefix_len < surf_chars.len()
        && prefix_len < read_chars.len()
        && !is_kanji(surf_chars[prefix_len])
        && katakana_to_hiragana(&surf_chars[prefix_len].to_string())
            == read_chars[prefix_len].to_string()
    {
        prefix_len += 1;
    }

    // 2. Retirer le suffixe okurigana commun (ex: べる dans 食べる)
    let mut suffix_len = 0usize;
    while suffix_len < (surf_chars.len() - prefix_len)
        && suffix_len < (read_chars.len() - prefix_len)
        && !is_kanji(surf_chars[surf_chars.len() - 1 - suffix_len])
        && katakana_to_hiragana(&surf_chars[surf_chars.len() - 1 - suffix_len].to_string())
            == read_chars[read_chars.len() - 1 - suffix_len].to_string()
    {
        suffix_len += 1;
    }

    let mut spans = Vec::new();

    if prefix_len > 0 {
        spans.push(RubySpan {
            text: surf_chars[..prefix_len].iter().collect(),
            ruby: None,
        });
    }

    let core_surf: String = surf_chars[prefix_len..surf_chars.len() - suffix_len]
        .iter()
        .collect();
    let core_read: String = read_chars[prefix_len..read_chars.len() - suffix_len]
        .iter()
        .collect();

    if !core_surf.is_empty() {
        let ruby = if contains_kanji(&core_surf) && !core_read.is_empty() && core_surf != core_read
        {
            Some(core_read)
        } else {
            None
        };
        spans.push(RubySpan {
            text: core_surf,
            ruby,
        });
    }

    if suffix_len > 0 {
        spans.push(RubySpan {
            text: surf_chars[surf_chars.len() - suffix_len..].iter().collect(),
            ruby: None,
        });
    }

    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_katakana_to_hiragana() {
        assert_eq!(katakana_to_hiragana("タベル"), "たべる");
        assert_eq!(katakana_to_hiragana("アニメ"), "あにめ");
    }

    #[test]
    fn test_split_furigana_okurigana() {
        let spans = split_furigana("食べる", "タベル");
        assert_eq!(
            spans,
            vec![
                RubySpan {
                    text: "食".into(),
                    ruby: Some("た".into())
                },
                RubySpan {
                    text: "べる".into(),
                    ruby: None
                },
            ]
        );
    }

    #[test]
    fn test_split_furigana_prefix() {
        let spans = split_furigana("お水", "オミズ");
        assert_eq!(
            spans,
            vec![
                RubySpan {
                    text: "お".into(),
                    ruby: None
                },
                RubySpan {
                    text: "水".into(),
                    ruby: Some("みず".into())
                },
            ]
        );
    }
}
