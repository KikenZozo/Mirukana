use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;

use anyhow::{Context, Result, bail};
use eframe::egui;
use mirukana_mpv::extract_audio_wav_standalone;
use serde_json::Value;
use zip::ZipArchive;

use crate::paths::WhisperModelChoice;

pub enum TranscribeEvent {
    Status(String),
    Progress { pct: u8, out_srt: PathBuf },
    Finished(Result<PathBuf, String>),
}

/// Exécute le pipeline Whisper 100 % autonome (zéro Python / zéro FFmpeg requis) :
/// 1) Télécharge `whisper-cli.exe` si absent dans `%APPDATA%\Mirukana\whisper`
/// 2) Télécharge le modèle GGML choisi si absent
/// 3) Extrait la piste audio japonaise en WAV 16kHz mono via `libmpv`
/// 4) Exécute `whisper-cli.exe` et diffuse les sous-titres en temps réel vers Mirukana
pub fn run_standalone_whisper(
    video_path: &Path,
    out_srt: PathBuf,
    whisper_dir: &Path,
    model_choice: WhisperModelChoice,
    duration_sec: f64,
    audio_track_id: Option<i64>,
    tx: &Sender<TranscribeEvent>,
    egui_ctx: &egui::Context,
) -> Result<PathBuf> {
    fs::create_dir_all(whisper_dir)?;

    let exe_path = ensure_whisper_binary(whisper_dir, tx, egui_ctx)?;
    let model_path = ensure_whisper_model(whisper_dir, model_choice, tx, egui_ctx)?;

    if let Some(parent) = out_srt.parent() {
        fs::create_dir_all(parent)?;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let tmp_wav = std::env::temp_dir().join(format!("mirukana_whisper_{stamp}.wav"));

    let _ = tx.send(TranscribeEvent::Status(
        "Extraction de l'audio japonais…".to_string(),
    ));
    egui_ctx.request_repaint();

    let extract_res =
        extract_audio_wav_standalone(video_path, &tmp_wav, None, 16_000, audio_track_id);
    if let Err(e) = extract_res {
        let _ = fs::remove_file(&tmp_wav);
        return Err(e);
    }

    let _ = tx.send(TranscribeEvent::Status(
        "Transcription de l'audio japonais (Whisper)…".to_string(),
    ));
    egui_ctx.request_repaint();

    let threads = std::thread::available_parallelism()
        .map(|n| n.get().saturating_sub(2).clamp(2, 12))
        .unwrap_or(4);

    let mut cmd = Command::new(&exe_path);
    cmd.args([
        "-m",
        &model_path.to_string_lossy(),
        "-f",
        &tmp_wav.to_string_lossy(),
        "-l",
        "ja",
        "-t",
        &threads.to_string(),
    ])
    .current_dir(whisper_dir)
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }

    let mut child = cmd.spawn().context("Failed to launch whisper-cli")?;
    let mut cues: Vec<(usize, String, String, String)> = Vec::new();
    let total_dur = duration_sec.max(10.0);

    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            if let Some((start_srt, end_srt, end_sec, text)) = parse_whisper_stdout_line(&line) {
                let idx = cues.len() + 1;
                cues.push((idx, start_srt, end_srt, text));

                if cues.len() == 1 || cues.len().is_multiple_of(2) {
                    let _ = write_srt_atomic(&out_srt, &cues);
                }

                let pct = ((end_sec / total_dur) * 100.0).clamp(1.0, 99.0) as u8;
                let _ = tx.send(TranscribeEvent::Progress {
                    pct,
                    out_srt: out_srt.clone(),
                });
                egui_ctx.request_repaint();
            }
        }
    }

    let status = child.wait()?;
    let _ = fs::remove_file(&tmp_wav);

    if !status.success() && cues.is_empty() {
        let mut err_buf = String::new();
        if let Some(mut se) = child.stderr.take() {
            let _ = se.read_to_string(&mut err_buf);
        }
        bail!("whisper-cli failed: {err_buf}");
    }

    write_srt_atomic(&out_srt, &cues)?;
    let _ = tx.send(TranscribeEvent::Progress {
        pct: 100,
        out_srt: out_srt.clone(),
    });
    Ok(out_srt)
}

fn find_local_whisper_exe(whisper_dir: &Path) -> Option<PathBuf> {
    let mut dirs_to_check = vec![whisper_dir.to_path_buf(), PathBuf::from("bin/whisper")];
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        dirs_to_check.push(parent.join("whisper"));
    }

    for dir in dirs_to_check {
        for name in ["whisper-cli.exe", "main.exe", "whisper-cli"] {
            let candidate = dir.join(name);
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

fn ensure_whisper_binary(
    whisper_dir: &Path,
    tx: &Sender<TranscribeEvent>,
    egui_ctx: &egui::Context,
) -> Result<PathBuf> {
    if let Some(existing) = find_local_whisper_exe(whisper_dir) {
        return Ok(existing);
    }

    let _ = tx.send(TranscribeEvent::Status(
        "Téléchargement du moteur whisper.cpp…".to_string(),
    ));
    egui_ctx.request_repaint();

    let releases: Vec<Value> = ureq::get("https://api.github.com/repos/ggml-org/whisper.cpp/releases")
        .header("User-Agent", "Mirukana/1.0")
        .call()
        .context("Unable to reach GitHub for whisper.cpp")?
        .body_mut()
        .read_json()?;

    let mut chosen_url: Option<String> = None;
    let mut chosen_name: Option<String> = None;

    'outer: for rel in releases.iter().take(10) {
        let Some(assets) = rel.get("assets").and_then(|v| v.as_array()) else {
            continue;
        };
        for preferred in ["whisper-blas-bin-x64.zip", "whisper-bin-x64.zip"] {
            if let Some(asset) = assets.iter().find(|a| {
                a.get("name").and_then(|n| n.as_str()) == Some(preferred)
            }) && let Some(url) = asset.get("browser_download_url").and_then(|u| u.as_str())
            {
                chosen_url = Some(url.to_string());
                chosen_name = Some(preferred.to_string());
                break 'outer;
            }
        }
    }

    let dl_url = chosen_url.ok_or_else(|| {
        anyhow::anyhow!("No Windows whisper-bin-x64 release archive found on GitHub")
    })?;
    let label = chosen_name.unwrap_or_else(|| "whisper.zip".to_string());

    let _ = tx.send(TranscribeEvent::Status(format!(
        "Téléchargement de {label}…"
    )));
    egui_ctx.request_repaint();

    let resp = ureq::get(&dl_url)
        .header("User-Agent", "Mirukana/1.0")
        .call()?;
    let mut zip_bytes = Vec::new();
    resp.into_body().into_reader().read_to_end(&mut zip_bytes)?;

    let mut archive = ZipArchive::new(Cursor::new(zip_bytes)).context("Invalid whisper ZIP archive")?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let Some(fname) = entry
            .enclosed_name()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        else {
            continue;
        };
        let lower = fname.to_ascii_lowercase();
        if lower.ends_with(".exe") || lower.ends_with(".dll") {
            let dest = whisper_dir.join(&fname);
            let mut out = File::create(&dest)?;
            std::io::copy(&mut entry, &mut out)?;
        }
    }

    find_local_whisper_exe(whisper_dir).ok_or_else(|| {
        anyhow::anyhow!("whisper-cli.exe not found after extracting into {:?}", whisper_dir)
    })
}

fn ensure_whisper_model(
    whisper_dir: &Path,
    choice: WhisperModelChoice,
    tx: &Sender<TranscribeEvent>,
    egui_ctx: &egui::Context,
) -> Result<PathBuf> {
    let model_path = whisper_dir.join(choice.filename());
    if model_path.exists() && fs::metadata(&model_path).map(|m| m.len() > 50_000_000).unwrap_or(false)
    {
        return Ok(model_path);
    }

    let _ = tx.send(TranscribeEvent::Status(format!(
        "Téléchargement du modèle Whisper ({})…",
        choice.label()
    )));
    egui_ctx.request_repaint();

    let resp = ureq::get(choice.download_url())
        .header("User-Agent", "Mirukana/1.0")
        .call()
        .context("Failed to download Whisper model from HuggingFace")?;

    let total_bytes: u64 = resp
        .headers()
        .get("Content-Length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    let tmp_path = whisper_dir.join(format!("{}.part", choice.filename()));
    let mut reader = resp.into_body().into_reader();
    let mut out_file = BufWriter::new(File::create(&tmp_path)?);

    let mut buf = vec![0u8; 256 * 1024];
    let mut downloaded = 0u64;
    let mut last_mb_reported = 0u64;

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out_file.write_all(&buf[..n])?;
        downloaded += n as u64;

        let dl_mb = downloaded / (1024 * 1024);
        if dl_mb >= last_mb_reported + 8 {
            last_mb_reported = dl_mb;
            let msg = if total_bytes > 0 {
                let tot_mb = total_bytes / (1024 * 1024);
                format!("Téléchargement du modèle Whisper : {dl_mb} / {tot_mb} Mo…")
            } else {
                format!("Téléchargement du modèle Whisper : {dl_mb} Mo…")
            };
            let _ = tx.send(TranscribeEvent::Status(msg));
            egui_ctx.request_repaint();
        }
    }
    out_file.flush()?;
    drop(out_file);

    fs::rename(&tmp_path, &model_path)?;
    Ok(model_path)
}

/// Parse une ligne standard de `whisper-cli` :
/// `[00:00:01.200 --> 00:00:04.560]   こんなところにいなくてもいいの`
fn parse_whisper_stdout_line(line: &str) -> Option<(String, String, f64, String)> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix('[')?;
    let (ts_part, text_part) = rest.split_once(']')?;
    let (start_raw, end_raw) = ts_part.split_once("-->")?;
    let text = text_part.trim();
    if text.is_empty() {
        return None;
    }

    let start_srt = start_raw.trim().replace('.', ",");
    let end_srt = end_raw.trim().replace('.', ",");
    let end_sec = parse_ts_secs(end_raw.trim())?;
    Some((start_srt, end_srt, end_sec, text.to_string()))
}

fn parse_ts_secs(ts: &str) -> Option<f64> {
    let norm = ts.replace(',', ".");
    let mut parts = norm.split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + s)
}

fn write_srt_atomic(path: &Path, cues: &[(usize, String, String, String)]) -> Result<()> {
    let tmp = path.with_extension("ja.srt.tmp");
    {
        let mut w = BufWriter::new(File::create(&tmp)?);
        for (idx, start, end, text) in cues {
            writeln!(w, "{idx}")?;
            writeln!(w, "{start} --> {end}")?;
            writeln!(w, "{text}")?;
            writeln!(w)?;
        }
        w.flush()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}
