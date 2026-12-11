// Detects the video that "plays" without a picture: the webview decodes the soundtrack but not the video codec (typically HEVC/H.265 or
// 10-bit H.264 without the system codec). The element then raises no `error` event: it just shows black while the sound goes on.
// Pure functions over a snapshot of the element, so they can be tested with `node --test`.

/** Snapshot of what the page can read from a <video>. */
export function snapshot(v) {
  const q = typeof v.getVideoPlaybackQuality === 'function' ? v.getVideoPlaybackQuality() : null;
  return { readyState: v.readyState, videoWidth: v.videoWidth, paused: v.paused, currentTime: v.currentTime, decodedFrames: q ? q.totalVideoFrames : null };
}

/**
 * Is the picture missing?
 * - `metadata`: the container is read (readyState ≥ 1) and has no decodable video track (videoWidth stays 0);
 * - `frames`: it has been playing for a while and not one video frame was decoded.
 * Returns the reason, or null while nothing is wrong (or while it is too early to tell).
 */
export function pictureMissing(s) {
  if (s.readyState >= 1 && s.videoWidth === 0) return 'metadata';
  if (!s.paused && s.currentTime > 1.5 && s.decodedFrames === 0) return 'frames';
  return null;
}

/** The sentence shown to the user (the codec itself cannot be read from the page, so it says what is likely, not what is certain). */
export function missingPictureMessage() {
  return 'Le son est lu mais l’image ne peut pas être décodée par le lecteur intégré : le codec vidéo n’est pas pris en charge ici (souvent HEVC / H.265 ou un encodage 10 bits).';
}
