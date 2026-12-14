//! Subtitle files that sit next to a local video: found by name, read only from the video's own folder.
//!
//! Nothing here touches the network. The page asks for the neighbours of the file the user chose to play, then for the text of one of
//! them; a path that is not a subtitle file of that same folder is refused, so the command cannot be used to read arbitrary files.

use std::path::{Path, PathBuf};

use serde::Serialize;

/// Largest subtitle file read (a full ASS file with styles is well under this).
pub const MAX_SUBTITLE_BYTES: u64 = 5 * 1024 * 1024;

const EXTENSIONS: [&str; 4] = ["srt", "ass", "ssa", "vtt"];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocalSubtitle {
    /// File name only (no directory): what the user sees and what `read_local_subtitle` takes back.
    pub name: String,
    /// Two-letter code guessed from the name (`.ja.srt`, `.jpn.srt`, `[JP]`…); empty when the name does not say.
    pub lang: String,
    pub format: String,
    pub size: u64,
}

fn extension(name: &str) -> Option<String> {
    let ext = name.rsplit_once('.')?.1.to_lowercase();
    EXTENSIONS.contains(&ext.as_str()).then_some(ext)
}

/// Language tag found in the part of the name between the video's stem and the extension, or anywhere in the name as a fallback.
pub fn guess_language(name: &str) -> String {
    let lower = name.to_lowercase();
    let stem = lower.rsplit_once('.').map(|x| x.0).unwrap_or(&lower);
    let tokens: Vec<&str> = stem.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).collect();
    for t in tokens.iter().rev() {
        let code = match *t {
            "ja" | "jp" | "jpn" | "japanese" | "japonais" | "日本語" => "ja",
            "en" | "eng" | "english" | "anglais" => "en",
            "fr" | "fre" | "fra" | "french" | "francais" | "français" => "fr",
            "es" | "spa" | "spanish" => "es",
            "de" | "ger" | "deu" | "german" => "de",
            "pt" | "por" => "pt",
            "ru" | "rus" => "ru",
            "it" | "ita" => "it",
            "zh" | "chi" | "zho" | "chs" | "cht" => "zh",
            "ko" | "kor" => "ko",
            _ => continue,
        };
        return code.into();
    }
    String::new()
}

/// Lowercase stem without the extension, with release-group noise removed, so `Show - 03.mkv` matches `Show - 03.ja.srt`.
fn stem_of(name: &str) -> String {
    let base = name.rsplit_once('.').map(|x| x.0).unwrap_or(name);
    base.to_lowercase()
}

/// Subtitle files in the folder of `video` whose name starts with the video's stem (same episode), japanese ones first, then by name.
/// A lone subtitle file in a folder that holds a single video also counts, whatever its name.
pub fn neighbour_subtitles(video: &Path) -> std::io::Result<Vec<LocalSubtitle>> {
    let dir = video.parent().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "chemin sans dossier"))?;
    let stem = stem_of(&video.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let mut videos = 0usize;
    let mut subs: Vec<(String, u64)> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if extension(&name).is_some() {
            if meta.len() <= MAX_SUBTITLE_BYTES {
                subs.push((name, meta.len()));
            }
        } else if immersion_core::library::is_video(&name) {
            videos += 1;
        }
    }
    let mut out: Vec<LocalSubtitle> = subs
        .into_iter()
        .filter(|(name, _)| stem_of(name).starts_with(&stem) || (videos == 1 && !stem.is_empty()))
        .map(|(name, size)| LocalSubtitle { lang: guess_language(&name), format: extension(&name).unwrap_or_default(), name, size })
        .collect();
    out.sort_by(|a, b| (a.lang != "ja", a.lang.is_empty(), &a.name).cmp(&(b.lang != "ja", b.lang.is_empty(), &b.name)));
    Ok(out)
}

/// Text of the subtitle `name` that sits in the folder of `video` (decoded: UTF-8, UTF-16 BOM, else Shift-JIS).
pub fn read_local_subtitle(video: &Path, name: &str) -> Result<String, String> {
    let dir = video.parent().ok_or("chemin sans dossier")?;
    if name.contains(['/', '\\']) || name.contains("..") || extension(name).is_none() {
        return Err("Ce n’est pas un fichier de sous-titres du dossier de la vidéo.".into());
    }
    let path: PathBuf = dir.join(name);
    let meta = std::fs::metadata(&path).map_err(|_| "Fichier de sous-titres introuvable.".to_string())?;
    if !meta.is_file() || meta.len() > MAX_SUBTITLE_BYTES {
        return Err("Ce fichier de sous-titres est introuvable ou trop volumineux.".into());
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("Lecture impossible : {e}"))?;
    Ok(immersion_core::study::decode_bytes(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(dir: &Path, name: &str, body: &[u8]) {
        std::fs::write(dir.join(name), body).unwrap();
    }

    #[test]
    fn neighbours_of_the_episode_are_found_japanese_first() {
        let d = tempfile::tempdir().unwrap();
        touch(d.path(), "Frieren - 03.mkv", b"x");
        touch(d.path(), "Frieren - 04.mkv", b"x");
        touch(d.path(), "Frieren - 03.en.srt", b"1");
        touch(d.path(), "Frieren - 03.ja.ass", b"1");
        touch(d.path(), "Frieren - 03.srt", b"1");
        touch(d.path(), "Frieren - 04.ja.srt", b"1");
        touch(d.path(), "notes.txt", b"1");
        let found = neighbour_subtitles(&d.path().join("Frieren - 03.mkv")).unwrap();
        let names: Vec<&str> = found.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Frieren - 03.ja.ass", "Frieren - 03.en.srt", "Frieren - 03.srt"], "the other episode and the text file are not listed");
        assert_eq!(found[0].lang, "ja");
        assert_eq!(found[0].format, "ass");
        assert_eq!(found[1].lang, "en");
        assert_eq!(found[2].lang, "");
    }

    #[test]
    fn a_single_video_takes_the_lone_subtitle_whatever_its_name() {
        let d = tempfile::tempdir().unwrap();
        touch(d.path(), "episode.mp4", b"x");
        touch(d.path(), "japanese_subs.srt", b"1");
        let found = neighbour_subtitles(&d.path().join("episode.mp4")).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].lang, "ja");
    }

    #[test]
    fn language_is_read_from_the_name() {
        assert_eq!(guess_language("Show - 01.jpn.srt"), "ja");
        assert_eq!(guess_language("Show - 01 [JP].ass"), "ja");
        assert_eq!(guess_language("Show.01.fre.srt"), "fr");
        assert_eq!(guess_language("Show - 01.srt"), "");
    }

    #[test]
    fn only_subtitle_files_of_the_same_folder_can_be_read() {
        let d = tempfile::tempdir().unwrap();
        let video = d.path().join("a.mkv");
        touch(d.path(), "a.ja.srt", "1\n00:00:01,000 --> 00:00:02,000\nこんにちは\n".as_bytes());
        touch(d.path(), "secret.txt", b"nope");
        assert!(read_local_subtitle(&video, "a.ja.srt").unwrap().contains("こんにちは"));
        for bad in ["../a.ja.srt", "sub/a.ja.srt", "secret.txt", "/etc/passwd", "..\\a.srt", "missing.srt"] {
            assert!(read_local_subtitle(&video, bad).is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn shift_jis_files_are_decoded() {
        let d = tempfile::tempdir().unwrap();
        let (bytes, _, _) = encoding_rs::SHIFT_JIS.encode("1\n00:00:01,000 --> 00:00:02,000\nありがとう\n");
        touch(d.path(), "a.srt", &bytes);
        assert!(read_local_subtitle(&d.path().join("a.mkv"), "a.srt").unwrap().contains("ありがとう"));
    }

    #[test]
    fn a_huge_file_is_refused() {
        let d = tempfile::tempdir().unwrap();
        touch(d.path(), "a.srt", &vec![b'x'; (MAX_SUBTITLE_BYTES + 1) as usize]);
        assert!(read_local_subtitle(&d.path().join("a.mkv"), "a.srt").is_err());
    }
}
