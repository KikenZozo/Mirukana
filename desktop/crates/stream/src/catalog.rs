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

/// A browsable category of the catalogue: a home row and, behind its "Voir tout" button, a full paged grid.
#[derive(Debug, Clone, Copy)]
pub struct Category {
    /// GraphQL alias and identifier (letters, digits, underscore only).
    pub key: &'static str,
    pub title: &'static str,
    /// AniList `media(...)` arguments that select the category (filter + sort).
    args: &'static str,
}

/// A loaded category row.
#[derive(Debug, Clone)]
pub struct CategoryRow {
    pub key: &'static str,
    pub title: &'static str,
    pub items: Vec<CatalogAnime>,
}

/// First rows of the home page.
pub const BASE_CATEGORIES: [Category; 4] = [
    Category { key: "trending", title: "Tendances", args: "sort: TRENDING_DESC" },
    Category { key: "airing", title: "En cours de diffusion", args: "status: RELEASING, sort: POPULARITY_DESC" },
    Category { key: "popular", title: "Les plus populaires", args: "sort: POPULARITY_DESC" },
    Category { key: "top", title: "Les mieux notés", args: "format: TV, sort: SCORE_DESC" },
];

/// Demographics (AniList tags), then genres, most popular first.
pub const GENRE_CATEGORIES: [Category; 20] = [
    Category { key: "shounen", title: "Shōnen", args: "tag: \"Shounen\", sort: POPULARITY_DESC" },
    Category { key: "isekai", title: "Isekai", args: "tag: \"Isekai\", sort: POPULARITY_DESC" },
    Category { key: "seinen", title: "Seinen", args: "tag: \"Seinen\", sort: POPULARITY_DESC" },
    Category { key: "shoujo", title: "Shōjo", args: "tag: \"Shoujo\", sort: POPULARITY_DESC" },
    Category { key: "josei", title: "Josei", args: "tag: \"Josei\", sort: POPULARITY_DESC" },
    Category { key: "action", title: "Action", args: "genre: \"Action\", sort: POPULARITY_DESC" },
    Category { key: "adventure", title: "Aventure", args: "genre: \"Adventure\", sort: POPULARITY_DESC" },
    Category { key: "comedy", title: "Comédie", args: "genre: \"Comedy\", sort: POPULARITY_DESC" },
    Category { key: "romance", title: "Romance", args: "genre: \"Romance\", sort: POPULARITY_DESC" },
    Category { key: "fantasy", title: "Fantasy", args: "genre: \"Fantasy\", sort: POPULARITY_DESC" },
    Category { key: "scifi", title: "Science-fiction", args: "genre: \"Sci-Fi\", sort: POPULARITY_DESC" },
    Category { key: "slice_of_life", title: "Tranche de vie", args: "genre: \"Slice of Life\", sort: POPULARITY_DESC" },
    Category { key: "sports", title: "Sport", args: "genre: \"Sports\", sort: POPULARITY_DESC" },
    Category { key: "mecha", title: "Mecha", args: "genre: \"Mecha\", sort: POPULARITY_DESC" },
    Category { key: "supernatural", title: "Surnaturel", args: "genre: \"Supernatural\", sort: POPULARITY_DESC" },
    Category { key: "mystery", title: "Mystère", args: "genre: \"Mystery\", sort: POPULARITY_DESC" },
    Category { key: "psychological", title: "Psychologique", args: "genre: \"Psychological\", sort: POPULARITY_DESC" },
    Category { key: "horror", title: "Horreur", args: "genre: \"Horror\", sort: POPULARITY_DESC" },
    Category { key: "drama", title: "Drame", args: "genre: \"Drama\", sort: POPULARITY_DESC" },
    Category { key: "music", title: "Musique", args: "genre: \"Music\", sort: POPULARITY_DESC" },
];

pub fn category(key: &str) -> Option<Category> {
    BASE_CATEGORIES.iter().chain(GENRE_CATEGORIES.iter()).find(|c| c.key == key).copied()
}

fn media_list(v: &Value) -> Vec<CatalogAnime> {
    v["media"].as_array().map(|a| a.iter().filter_map(parse_media).collect()).unwrap_or_default()
}

/// Several categories' first rows, fetched with a single GraphQL request (one alias per category).
fn rows_of(categories: &[Category]) -> Result<Vec<CategoryRow>> {
    let body: String = categories
        .iter()
        .map(|c| format!("{}: Page(page:1, perPage:20) {{ media(type: ANIME, isAdult: false, {}) {{ {FIELDS} }} }} ", c.key, c.args))
        .collect();
    let v = anilist(&format!("query {{ {body} }}"), json!({}))?;
    Ok(categories
        .iter()
        .filter_map(|c| {
            let items = media_list(&v["data"][c.key]);
            (!items.is_empty()).then_some(CategoryRow { key: c.key, title: c.title, items })
        })
        .collect())
}

/// Netflix-style home rows (trending, airing, popular, top rated).
pub fn home_rows() -> Result<Vec<CategoryRow>> {
    rows_of(&BASE_CATEGORIES)
}

/// The demographic / genre rows shown under the base rows.
pub fn genre_rows() -> Result<Vec<CategoryRow>> {
    rows_of(&GENRE_CATEGORIES)
}

/// One page (30 titles) of a category, for the "Voir tout" grid; the flag tells whether another page exists.
pub fn category_page(key: &str, page_no: u32) -> Result<(Vec<CatalogAnime>, bool)> {
    let c = category(key).with_context(|| format!("unknown category {key}"))?;
    let q = format!(
        "query($page:Int){{ Page(page:$page, perPage:30) {{ pageInfo {{ hasNextPage }} \
         media(type: ANIME, isAdult: false, {}) {{ {FIELDS} }} }} }}",
        c.args
    );
    let v = anilist(&q, json!({ "page": page_no.max(1) }))?;
    let page = &v["data"]["Page"];
    Ok((media_list(page), page["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false)))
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

#[cfg(test)]
mod category_tests {
    use super::*;

    #[test]
    fn keys_are_unique_graphql_names() {
        let all: Vec<_> = BASE_CATEGORIES.iter().chain(GENRE_CATEGORIES.iter()).collect();
        for (i, c) in all.iter().enumerate() {
            assert!(c.key.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_'), "{}", c.key);
            assert!(all[i + 1..].iter().all(|d| d.key != c.key), "duplicate {}", c.key);
            assert!(category(c.key).is_some());
        }
        assert!(category("nope").is_none());
    }

    #[test]
    fn every_category_has_a_sort() {
        for c in BASE_CATEGORIES.iter().chain(GENRE_CATEGORIES.iter()) {
            assert!(c.args.contains("sort:"), "{}", c.key);
        }
    }
}
