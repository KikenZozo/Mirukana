use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// One anime entry of the AniList catalog (what Stremio calls a "meta").
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogAnime {
    pub id: u32,
    pub title_romaji: String,
    pub title_native: String,
    pub title_english: String,
    pub cover_url: String,
    pub episodes: Option<u32>,
    /// Number of the next episode to air (so `next - 1` episodes are available) while airing.
    pub next_airing_episode: Option<u32>,
    pub average_score: Option<u32>,
    pub year: Option<u32>,
    pub description: String,
    pub synonyms: Vec<String>,
    #[serde(default)]
    pub banner_url: String,
    #[serde(default)]
    pub genres: Vec<String>,
}

impl CatalogAnime {
    /// The title shown everywhere: French when AniList lists one among the synonyms, else English, else the romanised
    /// title. The Japanese title is only a last resort (an entry with no Latin title at all).
    pub fn display_title(&self) -> &str {
        if let Some(fr) = self.french_title() {
            fr
        } else if !self.title_english.is_empty() {
            &self.title_english
        } else if !self.title_romaji.is_empty() {
            &self.title_romaji
        } else {
            &self.title_native
        }
    }

    /// AniList has no French field: a French title, when it exists, is one of the synonyms. Only a synonym that
    /// clearly is French is taken (see [`looks_french`]), so a wrong guess falls back to the English title.
    pub fn french_title(&self) -> Option<&str> {
        self.synonyms.iter().map(String::as_str).find(|t| looks_french(t))
    }

    /// Number of episodes that can be watched right now.
    pub fn available_episodes(&self) -> u32 {
        match (self.next_airing_episode, self.episodes) {
            (Some(next), _) => next.saturating_sub(1),
            (None, Some(n)) => n,
            (None, None) => 12,
        }
    }
}

const FIELDS: &str = "id title { romaji english native } coverImage { extraLarge large } \
    episodes averageScore seasonYear description(asHtml: false) synonyms \
    nextAiringEpisode { episode } bannerImage genres";

fn anilist(query: &str, vars: Value) -> Result<Value> {
    let mut resp = ureq::post("https://graphql.anilist.co")
        .header("User-Agent", "Mirukana/2.0")
        .send_json(json!({ "query": query, "variables": vars }))
        .context("AniList request failed")?;
    let v: Value = resp.body_mut().read_json()?;
    if let Some(err) = v.get("errors") {
        bail!("AniList error: {err}");
    }
    Ok(v)
}

fn parse_media(m: &Value) -> Option<CatalogAnime> {
    let s = |p: &Value| p.as_str().unwrap_or("").to_string();
    let t = &m["title"];
    Some(CatalogAnime {
        id: m["id"].as_u64()? as u32,
        title_romaji: s(&t["romaji"]),
        title_english: s(&t["english"]),
        title_native: s(&t["native"]),
        cover_url: {
            let x = s(&m["coverImage"]["extraLarge"]);
            if x.is_empty() { s(&m["coverImage"]["large"]) } else { x }
        },
        episodes: m["episodes"].as_u64().map(|n| n as u32),
        next_airing_episode: m["nextAiringEpisode"]["episode"].as_u64().map(|n| n as u32),
        average_score: m["averageScore"].as_u64().map(|n| n as u32),
        year: m["seasonYear"].as_u64().map(|n| n as u32),
        description: strip_html(&s(&m["description"])),
        synonyms: m["synonyms"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
            .unwrap_or_default(),
        banner_url: s(&m["bannerImage"]),
        genres: m["genres"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).take(4).collect())
            .unwrap_or_default(),
    })
}

fn strip_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&quot;", "\"").replace("&amp;", "&").trim().to_string()
}

fn page(query_body: &str, vars: Value) -> Result<Vec<CatalogAnime>> {
    let q = format!("query($page:Int,$search:String){{ Page(page:$page, perPage:30) {{ media({query_body}) {{ {FIELDS} }} }} }}");
    let v = anilist(&q, vars)?;
    Ok(v["data"]["Page"]["media"]
        .as_array()
        .map(|a| a.iter().filter_map(parse_media).collect())
        .unwrap_or_default())
}

/// Currently popular / airing anime (home page of the catalog).
pub fn trending_anime(page_no: u32) -> Result<Vec<CatalogAnime>> {
    page(
        "type: ANIME, sort: TRENDING_DESC, isAdult: false",
        json!({ "page": page_no.max(1) }),
    )
}

pub fn search_anime(text: &str) -> Result<Vec<CatalogAnime>> {
    page(
        "type: ANIME, search: $search, sort: SEARCH_MATCH, isAdult: false",
        json!({ "page": 1, "search": text }),
    )
}

pub fn fetch_anime_by_id(id: u32) -> Result<CatalogAnime> {
    let q = format!("query($id:Int){{ Media(id:$id, type: ANIME) {{ {FIELDS} }} }}");
    let v = anilist(&q, json!({ "id": id }))?;
    parse_media(&v["data"]["Media"]).context("Anime not found on AniList")
}

/// Netflix-style home rows, fetched with a single GraphQL request.
pub fn home_rows() -> Result<Vec<(String, Vec<CatalogAnime>)>> {
    let row = |alias: &str, args: &str| {
        format!("{alias}: Page(page:1, perPage:20) {{ media(type: ANIME, isAdult: false, {args}) {{ {FIELDS} }} }}")
    };
    let q = format!(
        "query {{ {} {} {} {} }}",
        row("trending", "sort: TRENDING_DESC"),
        row("airing", "status: RELEASING, sort: POPULARITY_DESC"),
        row("popular", "sort: POPULARITY_DESC"),
        row("top", "format: TV, sort: SCORE_DESC"),
    );
    let v = anilist(&q, json!({}))?;
    let mut out = Vec::new();
    for (key, title) in [
        ("trending", "Tendances"),
        ("airing", "En cours de diffusion"),
        ("popular", "Les plus populaires"),
        ("top", "Les mieux notés"),
    ] {
        let items: Vec<CatalogAnime> = v["data"][key]["media"]
            .as_array()
            .map(|a| a.iter().filter_map(parse_media).collect())
            .unwrap_or_default();
        if !items.is_empty() {
            out.push((title.to_string(), items));
        }
    }
    Ok(out)
}

/// Latin-script text that is clearly French: a French accent, or a word that exists in French and not in
/// English/Spanish/Portuguese/Italian (`les`, `des`, `une`, `dans`…). Conservative on purpose.
pub fn looks_french(t: &str) -> bool {
    let t = t.trim();
    if t.is_empty() || t.chars().any(|c| (c as u32) > 0x24F && !c.is_whitespace() && !"’“”«»–—…".contains(c)) {
        return false; // kana, kanji, cyrillic…
    }
    // Accents alone prove nothing (Czech, Portuguese, Vietnamese…): only words that exist in French and in none of the
    // neighbouring languages count.
    const FRENCH_WORDS: [&str; 11] = ["les", "des", "une", "dans", "pour", "avec", "aux", "qui", "mes", "saison", "épisode"];
    let lower = t.to_lowercase();
    lower.split(|c: char| !c.is_alphabetic()).any(|w| FRENCH_WORDS.contains(&w))
}

#[cfg(test)]
mod title_tests {
    use super::*;

    fn anime(en: &str, ro: &str, nat: &str, syn: &[&str]) -> CatalogAnime {
        CatalogAnime {
            id: 1,
            title_romaji: ro.into(),
            title_native: nat.into(),
            title_english: en.into(),
            cover_url: String::new(),
            episodes: None,
            next_airing_episode: None,
            average_score: None,
            year: None,
            description: String::new(),
            synonyms: syn.iter().map(|s| s.to_string()).collect(),
            banner_url: String::new(),
            genres: vec![],
        }
    }

    #[test]
    fn english_then_romaji_never_japanese_when_a_latin_title_exists() {
        assert_eq!(anime("Attack on Titan", "Shingeki no Kyojin", "進撃の巨人", &[]).display_title(), "Attack on Titan");
        assert_eq!(anime("", "Shingeki no Kyojin", "進撃の巨人", &[]).display_title(), "Shingeki no Kyojin");
        assert_eq!(anime("", "", "進撃の巨人", &[]).display_title(), "進撃の巨人");
    }

    #[test]
    fn a_french_synonym_wins() {
        let a = anime("Attack on Titan", "Shingeki no Kyojin", "進撃の巨人", &["AoT", "L'Attaque des Titans", "Ataque a los Titanes"]);
        assert_eq!(a.display_title(), "L'Attaque des Titans");
        let b = anime("Demon Slayer", "Kimetsu no Yaiba", "鬼滅の刃", &["Les Rôdeurs de la nuit"]);
        assert_eq!(b.display_title(), "Les Rôdeurs de la nuit");
    }

    #[test]
    fn other_languages_and_abbreviations_are_not_french() {
        for t in ["SNK", "Ataque a los Titanes", "O Ataque dos Titãs", "進撃の巨人", "Shingeki no Kyojin", "Атака титанов", "The Rising of the Shield Hero", "Zabiják démonů", "Frieren e a Jornada para o Além", "Il Giardino delle Parole"] {
            assert!(!looks_french(t), "{t}");
        }
        assert!(looks_french("Les Rôdeurs de la nuit"));
        assert!(looks_french("L'Attaque des Titans"));
        assert!(looks_french("Les Chevaliers du Zodiaque"));
    }
}
