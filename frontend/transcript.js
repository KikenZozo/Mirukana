// The list of lines next to the picture (pure: testable with `node --test`) and the line-by-line navigation (previous / replay / next).
import { esc } from './sources.js';

/** 83.4 → « 1:23 », 3725 → « 1:02:05 ». */
export function clock(t) {
  const s = Math.max(0, Math.floor(t)), h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), r = s % 60;
  return h ? `${h}:${String(m).padStart(2, '0')}:${String(r).padStart(2, '0')}` : `${m}:${String(r).padStart(2, '0')}`;
}

/** Index of the line shown at `t`, else of the last line that started before it (-1 before the first one). */
export function cueIndexAt(cues, t) {
  let lo = 0, hi = cues.length - 1, found = -1;
  while (lo <= hi) { const mid = (lo + hi) >> 1; if (cues[mid].start <= t) { found = mid; lo = mid + 1; } else hi = mid - 1; }
  return found;
}

/** Where « previous line » goes: the line before the one on screen; in a gap between two lines, the line that just ended. */
export function prevStart(cues, t) {
  const i = cueIndexAt(cues, t);
  if (i < 0) return null;
  if (t > cues[i].end + 0.05) return cues[i].start;
  return i > 0 ? cues[i - 1].start : null;
}
/** The start of the next line, or null after the last one. */
export function nextStart(cues, t) {
  const i = cueIndexAt(cues, t + 0.05);
  return cues[i + 1] ? cues[i + 1].start : null;
}
/** « Replay »: the start of the line on screen, or of the last one that was. */
export function replayStart(cues, t) {
  const i = cueIndexAt(cues, t);
  return i >= 0 ? cues[i].start : null;
}

/**
 * HTML of the transcript. Lines are numbered by their index in `cues` (`data-n`) so that a filter does not change what a click means.
 * `query` keeps the lines that contain it (either language). Text is escaped.
 */
export function renderTranscript(cues, query = '') {
  const q = String(query || '').trim().toLowerCase();
  const rows = [];
  cues.forEach((c, n) => {
    if (q && !`${c.primary} ${c.secondary || ''}`.toLowerCase().includes(q)) return;
    rows.push(`<button class="tline" data-n="${n}" data-t="${c.start}"><span class="tt">${clock(c.start)}</span><span class="tx">${esc(c.primary)}${c.secondary ? `<span class="t2">${esc(c.secondary)}</span>` : ''}</span></button>`);
  });
  if (!cues.length) return '<p class="dim tempty">Aucune réplique : choisissez des sous-titres japonais.</p>';
  return rows.length ? rows.join('') : '<p class="dim tempty">Aucune réplique ne correspond.</p>';
}
