//! Subtitle display languages. Japanese keeps the interactive pipeline (furigana, dictionary,
//! Anki mining); every other language is shown as plain classic subtitles.

use mirukana_mpv::MediaTrackInfo;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SubLang {
    #[default]
    Japanese,
    English,
    French,
    Spanish,
    Portuguese,
    German,
    Italian,
    Russian,
    Chinese,
    Korean,
    Arabic,
    Indonesian,
    Turkish,
}

impl SubLang {
    pub const ALL: [Self; 13] = [
        Self::Japanese,
        Self::English,
        Self::French,
        Self::Spanish,
        Self::Portuguese,
        Self::German,
        Self::Italian,
        Self::Russian,
        Self::Chinese,
        Self::Korean,
        Self::Arabic,
        Self::Indonesian,
        Self::Turkish,
    ];

    pub fn is_japanese(self) -> bool {
        self == Self::Japanese
    }

    /// Name written in the language itself.
    pub fn label(self) -> &'static str {
        match self {
            Self::Japanese => "日本語 (dictionary & Anki)",
            Self::English => "English",
            Self::French => "Français",
            Self::Spanish => "Español",
            Self::Portuguese => "Português",
            Self::German => "Deutsch",
            Self::Italian => "Italiano",
            Self::Russian => "Русский",
            Self::Chinese => "中文",
            Self::Korean => "한국어",
            Self::Arabic => "العربية",
            Self::Indonesian => "Bahasa Indonesia",
            Self::Turkish => "Türkçe",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Self::Japanese => "JP",
            Self::English => "EN",
            Self::French => "FR",
            Self::Spanish => "ES",
            Self::Portuguese => "PT",
            Self::German => "DE",
            Self::Italian => "IT",
            Self::Russian => "RU",
            Self::Chinese => "ZH",
            Self::Korean => "KO",
            Self::Arabic => "AR",
            Self::Indonesian => "ID",
            Self::Turkish => "TR",
        }
    }

    /// Code understood by the translation services.
    pub fn translate_code(self) -> &'static str {
        match self {
            Self::Japanese => "ja",
            Self::English => "en",
            Self::French => "fr",
            Self::Spanish => "es",
            Self::Portuguese => "pt",
            Self::German => "de",
            Self::Italian => "it",
            Self::Russian => "ru",
            Self::Chinese => "zh-CN",
            Self::Korean => "ko",
            Self::Arabic => "ar",
            Self::Indonesian => "id",
            Self::Turkish => "tr",
        }
    }

    /// ISO 639-1/-2 codes found in container track metadata.
    fn track_codes(self) -> &'static [&'static str] {
        match self {
            Self::Japanese => &["jpn", "ja", "jp"],
            Self::English => &["eng", "en"],
            Self::French => &["fre", "fra", "fr"],
            Self::Spanish => &["spa", "es"],
            Self::Portuguese => &["por", "pt"],
            Self::German => &["ger", "deu", "de"],
            Self::Italian => &["ita", "it"],
            Self::Russian => &["rus", "ru"],
            Self::Chinese => &["chi", "zho", "zh", "cmn"],
            Self::Korean => &["kor", "ko"],
            Self::Arabic => &["ara", "ar"],
            Self::Indonesian => &["ind", "id"],
            Self::Turkish => &["tur", "tr"],
        }
    }

    /// Words that appear in track titles / sidecar file names for this language.
    pub fn name_tokens(self) -> &'static [&'static str] {
        match self {
            Self::Japanese => &["japanese", "日本語", ".ja.", ".jp.", ".jpn."],
            Self::English => &["english", ".en.", ".eng.", "[en]", "[eng]", "_en.", "_eng."],
            Self::French => &["french", "français", "francais", "vostfr", ".fr.", ".fre.", ".fra.", "[fr]", "_fr."],
            Self::Spanish => &["spanish", "español", "espanol", "castellano", ".es.", ".spa.", "[es]", "_es.", "latino"],
            Self::Portuguese => &["portuguese", "português", "portugues", ".pt.", ".por.", ".ptbr.", "[pt]", "pt-br", "_pt."],
            Self::German => &["german", "deutsch", ".de.", ".ger.", ".deu.", "[de]", "_de."],
            Self::Italian => &["italian", "italiano", ".it.", ".ita.", "[it]", "_it."],
            Self::Russian => &["russian", "русский", ".ru.", ".rus.", "[ru]", "_ru."],
            Self::Chinese => &["chinese", "中文", "简体", "繁體", ".zh.", ".chi.", ".chs.", ".cht.", "[zh]"],
            Self::Korean => &["korean", "한국어", ".ko.", ".kor.", "[ko]"],
            Self::Arabic => &["arabic", "العربية", ".ar.", ".ara.", "[ar]"],
            Self::Indonesian => &["indonesian", "bahasa", ".id.", ".ind.", "[id]"],
            Self::Turkish => &["turkish", "türkçe", "turkce", ".tr.", ".tur.", "[tr]"],
        }
    }

    pub fn matches_track(self, t: &MediaTrackInfo) -> bool {
        let l = t.lang.to_ascii_lowercase();
        let l = l.split(['-', '_']).next().unwrap_or("").to_string();
        if self.track_codes().contains(&l.as_str()) {
            return true;
        }
        let title = t.title.to_lowercase();
        self.name_tokens().iter().any(|k| title.contains(k.trim_matches(['.', '[', ']', '_'])) && k.len() > 3)
    }

    pub fn matches_file_name(self, name: &str) -> bool {
        let n = name.to_lowercase();
        self.name_tokens().iter().any(|k| n.contains(k))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(lang: &str, title: &str) -> MediaTrackInfo {
        MediaTrackInfo {
            id: 1,
            track_type: "sub".into(),
            lang: lang.into(),
            title: title.into(),
            codec: "ass".into(),
            selected: false,
        }
    }

    #[test]
    fn matches_tracks_by_code_and_title() {
        assert!(SubLang::French.matches_track(&track("fre", "")));
        assert!(SubLang::French.matches_track(&track("fr-FR", "")));
        assert!(SubLang::French.matches_track(&track("", "VOSTFR")));
        assert!(SubLang::English.matches_track(&track("eng", "Full")));
        assert!(!SubLang::English.matches_track(&track("fre", "")));
        assert!(SubLang::Chinese.matches_track(&track("chi", "")));
    }

    #[test]
    fn matches_sidecar_file_names() {
        assert!(SubLang::French.matches_file_name("[Group] Show - 05.fr.srt"));
        assert!(SubLang::English.matches_file_name("Show.S01E05.English.ass"));
        assert!(!SubLang::German.matches_file_name("Show.S01E05.English.ass"));
    }
}
