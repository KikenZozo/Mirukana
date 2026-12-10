use std::path::Path;

use immersion_core::library::is_video;
use walkdir::WalkDir;

/// Lists the video files under `root` (no network, no database). Paths are returned as strings for `Library::scan_and_match`.
pub fn scan_videos(root: &Path) -> Vec<String> {
    WalkDir::new(root)
        .follow_links(false)
        .max_depth(8)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .map(|e| e.path().to_string_lossy().to_string())
        .filter(|p| is_video(p))
        .collect()
}
