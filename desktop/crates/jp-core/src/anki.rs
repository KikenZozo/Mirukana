use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::furigana::contains_japanese;

pub const MIRUKANA_MODEL_NAME: &str = "Mirukana Immersion";

fn default_true() -> bool {
    true
}

/// Configuration de minage vers Anki via AnkiConnect.
/// Par défaut, `auto_model = true` crée automatiquement le type de note clé-en-main
/// `Mirukana Immersion` pour qu'un utilisateur lambda n'ait aucun champ à configurer !
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnkiConfig {
    pub addr: String,
    pub deck_name: String,
    pub auto_model: bool,
    pub include_screenshot: bool,
    #[serde(default = "default_true")]
    pub include_audio: bool,
    // Champs utilisés uniquement si l'utilisateur passe en mode personnalisé (`auto_model = false`)
    pub custom_model_name: String,
    pub word_field: String,
    pub reading_field: String,
    pub meaning_field: String,
    pub sentence_field: String,
    pub picture_field: String,
    #[serde(default)]
    pub audio_field: String,
}

impl Default for AnkiConfig {
    fn default() -> Self {
        Self {
            addr: "127.0.0.1:8765".to_string(),
            deck_name: "Mirukana".to_string(),
            auto_model: true,
            include_screenshot: true,
            include_audio: true,
            custom_model_name: String::new(),
            word_field: String::new(),
            reading_field: String::new(),
            meaning_field: String::new(),
            sentence_field: String::new(),
            picture_field: String::new(),
            audio_field: String::new(),
        }
    }
}

/// Données complètes d'une carte minée en 1 clic depuis une scène d'anime.
#[derive(Debug, Clone)]
pub struct MinedCard {
    /// Forme du dictionnaire (ex: "苦手" ou "食べる").
    pub word: String,
    /// Forme exacte apparue dans la réplique (ex: "食べなかった") pour surligner dans la phrase.
    pub surface_in_sentence: String,
    /// Lecture kana (ex: "にがて").
    pub reading: String,
    /// Nature grammaticale (ex: "Adj-na · Nom").
    pub pos: String,
    /// Schéma de pitch accent (ex: "0" ou "2, 0").
    pub pitch_summary: String,
    /// Définitions formatées en HTML ou texte.
    pub meaning_html: String,
    /// Phrase japonaise complète de la scène.
    pub sentence_jp: String,
    /// Résumé optionnel des Kanji du mot.
    pub kanji_summary: String,
    /// Nom de l'épisode + timestamp (ex: "ep01 • 03:42").
    pub source_label: String,
    /// Tag Anki propre.
    pub episode_tag: Option<String>,
    /// Octets JPEG de la capture d'écran de la scène vidéo.
    pub screenshot_jpg: Option<Vec<u8>>,
    /// Octets WAV de l'extrait audio de la réplique.
    pub audio_wav: Option<Vec<u8>>,
}

/// Client JSON-RPC pour AnkiConnect (127.0.0.1:8765).
pub struct AnkiClient {
    addr: String,
    timeout: Duration,
}

#[derive(Deserialize)]
struct AnkiResponse<T> {
    result: Option<T>,
    error: Option<String>,
}

impl AnkiClient {
    pub fn new(addr: impl Into<String>) -> Self {
        Self {
            addr: addr.into(),
            timeout: Duration::from_millis(2500),
        }
    }

    fn request<T: for<'de> Deserialize<'de>>(&self, action: &str, params: Value) -> Result<T> {
        let payload = if params.is_null() {
            json!({ "action": action, "version": 6 })
        } else {
            json!({ "action": action, "version": 6, "params": params })
        };
        let body = serde_json::to_vec(&payload)?;

        let sock_addr: SocketAddr = self
            .addr
            .parse()
            .with_context(|| format!("Invalid AnkiConnect address: {}", self.addr))?;

        let mut stream = TcpStream::connect_timeout(&sock_addr, self.timeout).context(
            "Anki not detected! Open Anki with the AnkiConnect add-on installed (code: 2055492159).",
        )?;
        stream.set_read_timeout(Some(self.timeout))?;
        stream.set_write_timeout(Some(self.timeout))?;

        let http_req = format!(
            "POST / HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.addr,
            body.len()
        );
        stream.write_all(http_req.as_bytes())?;
        stream.write_all(&body)?;
        stream.flush()?;

        let mut raw_resp = Vec::new();
        stream.read_to_end(&mut raw_resp)?;
        let resp_str = String::from_utf8_lossy(&raw_resp);

        let (_, json_body) = resp_str
            .split_once("\r\n\r\n")
            .ok_or_else(|| anyhow!("Malformed AnkiConnect HTTP response"))?;

        let parsed: AnkiResponse<T> =
            serde_json::from_str(json_body.trim()).context("Invalid AnkiConnect JSON")?;

        if let Some(err) = parsed.error {
            bail!("Anki: {err}");
        }
        parsed
            .result
            .ok_or_else(|| anyhow!("Empty result returned by AnkiConnect"))
    }

    /// Vérifie qu'AnkiConnect répond et retourne sa version (ex: 6).
    pub fn ping(&self) -> Result<u64> {
        self.request("version", Value::Null)
    }

    pub fn deck_names(&self) -> Result<Vec<String>> {
        self.request("deckNames", Value::Null)
    }

    pub fn model_names(&self) -> Result<Vec<String>> {
        self.request("modelNames", Value::Null)
    }

    pub fn model_field_names(&self, model_name: &str) -> Result<Vec<String>> {
        self.request("modelFieldNames", json!({ "modelName": model_name }))
    }

    pub fn create_deck(&self, deck: &str) -> Result<u64> {
        self.request("createDeck", json!({ "deck": deck }))
    }

    /// Envoie un fichier image JPEG dans le dossier `collection.media` d'Anki.
    pub fn store_media_bytes(&self, filename: &str, bytes: &[u8]) -> Result<String> {
        let b64 = encode_base64(bytes);
        self.request(
            "storeMediaFile",
            json!({
                "filename": filename,
                "data": b64
            }),
        )
    }

    /// Crée automatiquement le type de note `Mirukana Immersion` dans Anki s'il n'existe pas encore,
    /// ou le met à niveau avec les champs `Audio` et `Pitch` s'il provient d'une version antérieure.
    pub fn ensure_mirukana_model(&self) -> Result<()> {
        let front_html = r#"
{{#Screenshot}}<div class="mk-shot">{{Screenshot}}</div>{{/Screenshot}}
<div class="mk-word">{{Word}}</div>
<div class="mk-sentence">{{Sentence}}</div>
"#;

        let back_html = r#"
{{FrontSide}}
<hr id="answer" style="border:0;border-top:1px solid #2b324d;margin:14px 0;">
<div>
  <span class="mk-reading">【{{Reading}}】</span>
  {{#Pos}}<span class="mk-pos">{{Pos}}</span>{{/Pos}}
  {{#Pitch}}<span class="mk-pos">Pitch [{{Pitch}}]</span>{{/Pitch}}
</div>
{{#Audio}}<div style="margin-top:8px">{{Audio}}</div>{{/Audio}}
<div class="mk-meaning">{{Meaning}}</div>
{{#Kanji}}<div class="mk-kanji">{{Kanji}}</div>{{/Kanji}}
{{#Source}}<div class="mk-source">{{Source}}</div>{{/Source}}
"#;

        let existing = self.model_names()?;
        if existing.iter().any(|m| m == MIRUKANA_MODEL_NAME) {
            let fields = self.model_field_names(MIRUKANA_MODEL_NAME).unwrap_or_default();
            let mut updated = false;
            for req_field in ["Audio", "Pitch"] {
                if !fields.iter().any(|f| f == req_field) {
                    let _: Value = self.request(
                        "modelFieldAdd",
                        json!({
                            "modelName": MIRUKANA_MODEL_NAME,
                            "fieldName": req_field
                        }),
                    )?;
                    updated = true;
                }
            }
            if updated {
                let _: Value = self.request(
                    "updateModelTemplates",
                    json!({
                        "model": {
                            "name": MIRUKANA_MODEL_NAME,
                            "templates": {
                                "Mirukana Card": {
                                    "Front": front_html,
                                    "Back": back_html
                                }
                            }
                        }
                    }),
                )?;
            }
            return Ok(());
        }

        let css = r#"
.card {
  font-family: "Yu Gothic UI", "Meiryo", "Noto Sans JP", sans-serif;
  text-align: center;
  color: #e6eaf5;
  background-color: #141724;
  padding: 18px;
}
.mk-word {
  font-size: 38px;
  font-weight: 700;
  color: #ffffff;
  margin-bottom: 8px;
}
.mk-sentence {
  font-size: 21px;
  line-height: 1.55;
  color: #cfd8f0;
  margin: 12px auto;
  max-width: 640px;
}
.mk-hl {
  color: #ffcf70;
  font-weight: 700;
  border-bottom: 2px solid #ffcf70;
}
.mk-shot img {
  max-width: 100%;
  max-height: 290px;
  border-radius: 10px;
  box-shadow: 0 6px 20px rgba(0, 0, 0, 0.45);
  margin: 10px auto;
}
.mk-reading {
  font-size: 23px;
  color: #7aa2f7;
  font-weight: 600;
}
.mk-pos {
  display: inline-block;
  font-size: 12px;
  color: #f7768e;
  background: rgba(247, 118, 142, 0.14);
  padding: 2px 8px;
  border-radius: 6px;
  margin-left: 8px;
  vertical-align: middle;
}
.mk-meaning {
  font-size: 18px;
  line-height: 1.5;
  color: #eef2ff;
  text-align: left;
  display: inline-block;
  max-width: 560px;
  margin-top: 10px;
}
.mk-kanji {
  font-size: 14px;
  color: #9ece6a;
  margin-top: 12px;
}
.mk-source {
  font-size: 12px;
  color: #7882a4;
  margin-top: 14px;
}
"#;

        let _: Value = self.request(
            "createModel",
            json!({
                "modelName": MIRUKANA_MODEL_NAME,
                "inOrderFields": [
                    "Word",
                    "Reading",
                    "Sentence",
                    "Meaning",
                    "Pos",
                    "Screenshot",
                    "Audio",
                    "Pitch",
                    "Kanji",
                    "Source"
                ],
                "css": css,
                "isCloze": false,
                "cardTemplates": [
                    {
                        "Name": "Mirukana Card",
                        "Front": front_html,
                        "Back": back_html
                    }
                ]
            }),
        )?;
        Ok(())
    }

    /// Ajoute une carte complète dans Anki (capture d'écran + extrait audio + phrase surlignée + définitions).
    pub fn add_card(&self, cfg: &AnkiConfig, card: &MinedCard) -> Result<u64> {
        let deck = if cfg.deck_name.trim().is_empty() {
            "Mirukana"
        } else {
            cfg.deck_name.trim()
        };
        let _ = self.create_deck(deck);

        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);

        // 1. Uploader la capture d'écran JPEG dans Anki si disponible et activée
        let mut img_tag = String::new();
        if cfg.include_screenshot
            && let Some(jpg_bytes) = &card.screenshot_jpg
            && !jpg_bytes.is_empty()
        {
            // the capture is a JPEG, or a PNG when the video library has no JPEG encoder: name the file after its content
            let ext = if jpg_bytes.starts_with(&[0x89, b'P', b'N', b'G']) { "png" } else { "jpg" };
            let filename = format!("mirukana_{ts}.{ext}");
            let stored_name = self.store_media_bytes(&filename, jpg_bytes)?;
            img_tag = format!("<img src=\"{stored_name}\">");
        }

        // 2. Uploader l'extrait audio WAV dans Anki si disponible et activé
        let mut audio_tag = String::new();
        if cfg.include_audio
            && let Some(wav_bytes) = &card.audio_wav
            && !wav_bytes.is_empty()
        {
            let filename = format!("mirukana_audio_{ts}.wav");
            let stored_name = self.store_media_bytes(&filename, wav_bytes)?;
            audio_tag = format!("[sound:{stored_name}]");
        }

        let highlighted_sentence =
            highlight_word_in_sentence(&card.sentence_jp, &card.surface_in_sentence, &card.word);

        // 3. Construire les champs selon le mode (Clé-en-main automatique vs Modèle personnalisé)
        let (model_name, fields) = if cfg.auto_model || cfg.custom_model_name.trim().is_empty() {
            self.ensure_mirukana_model()?;
            let mut f = HashMap::new();
            f.insert("Word".to_string(), html_escape(&card.word));
            f.insert("Reading".to_string(), html_escape(&card.reading));
            f.insert("Sentence".to_string(), highlighted_sentence);
            f.insert("Meaning".to_string(), card.meaning_html.clone());
            f.insert("Pos".to_string(), html_escape(&card.pos));
            f.insert("Screenshot".to_string(), img_tag);
            f.insert("Audio".to_string(), audio_tag);
            f.insert("Pitch".to_string(), html_escape(&card.pitch_summary));
            f.insert("Kanji".to_string(), html_escape(&card.kanji_summary));
            f.insert("Source".to_string(), html_escape(&card.source_label));
            (MIRUKANA_MODEL_NAME.to_string(), f)
        } else {
            let mut f: HashMap<String, String> = HashMap::new();
            if !cfg.word_field.is_empty() {
                let val = if cfg.sentence_field.is_empty() {
                    format!(
                        "<div style='font-size:28px;font-weight:bold'>{}</div><div style='margin-top:8px'>{}</div>",
                        html_escape(&card.word),
                        highlighted_sentence
                    )
                } else {
                    html_escape(&card.word)
                };
                f.insert(cfg.word_field.clone(), val);
            }
            if !cfg.reading_field.is_empty() {
                f.insert(cfg.reading_field.clone(), html_escape(&card.reading));
            }
            if !cfg.sentence_field.is_empty() {
                f.insert(cfg.sentence_field.clone(), highlighted_sentence);
            }
            if !cfg.picture_field.is_empty() && !img_tag.is_empty() {
                f.insert(cfg.picture_field.clone(), img_tag.clone());
            }
            if !cfg.audio_field.is_empty() && !audio_tag.is_empty() {
                f.insert(cfg.audio_field.clone(), audio_tag.clone());
            }
            if !cfg.meaning_field.is_empty() {
                let mut back = card.meaning_html.clone();
                if cfg.picture_field.is_empty() && !img_tag.is_empty() {
                    back = format!("<div style='margin-bottom:10px'>{img_tag}</div>{back}");
                }
                if cfg.audio_field.is_empty() && !audio_tag.is_empty() {
                    back = format!("{back}<div style='margin-top:8px'>{audio_tag}</div>");
                }
                f.insert(cfg.meaning_field.clone(), back);
            }
            (cfg.custom_model_name.clone(), f)
        };

        let mut tags = vec!["mirukana".to_string()];
        if let Some(ep) = &card.episode_tag {
            let clean_tag: String = ep
                .chars()
                .map(|c| if c.is_whitespace() { '_' } else { c })
                .collect();
            if !clean_tag.is_empty() {
                tags.push(clean_tag);
            }
        }

        self.request(
            "addNote",
            json!({
                "note": {
                    "deckName": deck,
                    "modelName": model_name,
                    "fields": fields,
                    "options": { "allowDuplicate": true },
                    "tags": tags
                }
            }),
        )
    }

    /// Récupère depuis Anki les mots déjà connus (intervalle >= 21 jours) et en apprentissage (< 21 jours)
    /// pour initialiser automatiquement la couverture et les phrases i+1 de Mirukana.
    pub fn fetch_known_words_from_anki(&self) -> Result<(Vec<String>, Vec<String>)> {
        let known_ids: Vec<u64> = self.request(
            "findNotes",
            json!({ "query": "-is:suspended -is:new prop:ivl>=21" }),
        )?;
        let learning_ids: Vec<u64> = self.request(
            "findNotes",
            json!({ "query": "-is:suspended -is:new prop:ivl<21" }),
        )?;

        let known_words = self.extract_jp_terms_for_notes(&known_ids)?;
        let learning_words = self.extract_jp_terms_for_notes(&learning_ids)?;
        Ok((known_words, learning_words))
    }

    fn extract_jp_terms_for_notes(&self, note_ids: &[u64]) -> Result<Vec<String>> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();

        for chunk in note_ids.chunks(500) {
            let notes: Vec<Value> =
                self.request("notesInfo", json!({ "notes": chunk }))?;

            for note in notes {
                let Some(fields_obj) = note.get("fields").and_then(|v| v.as_object()) else {
                    continue;
                };

                // Trier par ordre d'apparition (`order`) afin de prendre en priorité le champ Word / Expression
                let mut ordered: Vec<(i64, &str)> = fields_obj
                    .values()
                    .filter_map(|fv| {
                        let val = fv.get("value")?.as_str()?;
                        let order = fv.get("order").and_then(|o| o.as_i64()).unwrap_or(99);
                        Some((order, val))
                    })
                    .collect();
                ordered.sort_by_key(|(ord, _)| *ord);

                for (_, raw_val) in ordered {
                    if let Some(term) = clean_anki_jp_term(raw_val) {
                        if seen.insert(term.clone()) {
                            out.push(term);
                        }
                        break;
                    }
                }
            }
        }
        Ok(out)
    }
}

/// Nettoie la valeur HTML d'un champ Anki et retourne un mot japonais exploitable (1..=16 chars).
pub fn clean_anki_jp_term(raw: &str) -> Option<String> {
    let mut no_tags = String::with_capacity(raw.len());
    let mut in_angle = false;
    let mut in_bracket = false;
    let mut in_paren = false;

    for ch in raw.chars() {
        match ch {
            '<' => in_angle = true,
            '>' if in_angle => {
                in_angle = false;
                no_tags.push(' ');
            }
            '[' => in_bracket = true,
            ']' if in_bracket => in_bracket = false,
            '(' => in_paren = true,
            ')' if in_paren => in_paren = false,
            _ if !in_angle && !in_bracket && !in_paren => no_tags.push(ch),
            _ => {}
        }
    }

    let cleaned = no_tags
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .trim()
        .to_string();

    // Prendre la première ligne ou premier segment avant un séparateur
    let first_tok = cleaned
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && contains_japanese(l))?
        .split([' ', '\t', '・', '、', ',', ';', '/'])
        .map(str::trim)
        .find(|p| !p.is_empty() && contains_japanese(p))?;

    let char_len = first_tok.chars().count();
    if (1..=16).contains(&char_len) {
        Some(first_tok.to_string())
    } else {
        None
    }
}

/// Échappe le HTML et met en valeur l'occurrence du mot ciblé dans la phrase de contexte.
pub fn highlight_word_in_sentence(sentence: &str, surface: &str, base_word: &str) -> String {
    let target = if !surface.is_empty() && sentence.contains(surface) {
        surface
    } else if !base_word.is_empty() && sentence.contains(base_word) {
        base_word
    } else {
        return html_escape(sentence).replace('\n', "<br>");
    };

    let mut out = String::new();
    let mut rest = sentence;
    let mut highlighted_once = false;

    while let Some(pos) = rest.find(target) {
        out.push_str(&html_escape(&rest[..pos]));
        if !highlighted_once {
            out.push_str("<span class=\"mk-hl\">");
            out.push_str(&html_escape(target));
            out.push_str("</span>");
            highlighted_once = true;
        } else {
            out.push_str(&html_escape(target));
        }
        rest = &rest[pos + target.len()..];
    }
    out.push_str(&html_escape(rest));
    out.replace('\n', "<br>")
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Encodeur Base64 standard (RFC 4648) sans dépendance externe.
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);

    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encode_base64() {
        assert_eq!(encode_base64(b"Mirukana"), "TWlydWthbmE=");
        assert_eq!(encode_base64(b"abc"), "YWJj");
    }

    #[test]
    fn test_highlight_word_in_sentence() {
        let res = highlight_word_in_sentence("あたし、苦手だから・・・", "苦手", "苦手");
        assert_eq!(
            res,
            "あたし、<span class=\"mk-hl\">苦手</span>だから・・・"
        );
    }

    #[test]
    fn test_clean_anki_jp_term() {
        assert_eq!(
            clean_anki_jp_term("<span class='x'>魔法</span>[まほう][sound:x.mp3]"),
            Some("魔法".to_string())
        );
        assert_eq!(clean_anki_jp_term("Only English"), None);
    }
}
