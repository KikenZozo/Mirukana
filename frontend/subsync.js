// Subtitle timing helpers (pure: testable with `node --test`): the manual offset, the result of the audio resynchronisation and
// the way both move the cues of the page player. Cue times are seconds.

/** Seconds → « +1,2 s » / « −0,3 s » / « 0,0 s ». */
export function formatOffset(s) {
  const v = Math.round((Number(s) || 0) * 10) / 10;
  if (v === 0) return '0,0 s';
  return `${v > 0 ? '+' : '−'}${Math.abs(v).toFixed(1).replace('.', ',')} s`;
}

/** Manual offset after a step, kept to a tenth of a second and within ±10 minutes. */
export function stepOffset(current, step) {
  const v = Math.round(((Number(current) || 0) + step) * 10) / 10;
  return Math.max(-600, Math.min(600, v));
}

/** Offset (seconds) the resynchronisation asks for at time `t`: `offset` at `t0`, `offset + drift` at `t1`, linear in between and beyond. */
export function syncDelayAt(sync, t) {
  if (!sync) return 0;
  const span = sync.t1 - sync.t0;
  return sync.offset + (span > 0 && sync.drift ? (sync.drift * (t - sync.t0)) / span : 0);
}

/** New cue list: each cue moved by the resynchronisation (at its own start) plus the manual offset. The originals are left untouched. */
export function shiftCues(cues, sync, manual = 0) {
  if (!sync && !manual) return cues;
  return cues.map((c) => ({ ...c, start: c.start + syncDelayAt(sync, c.start) + manual, end: c.end + syncDelayAt(sync, c.end) + manual }));
}

/** One line telling what the resynchronisation did. */
export function describeSync(r) {
  const off = formatOffset(r.offset);
  const quality = r.score >= 0.3 ? 'correspondance nette' : 'correspondance correcte';
  return Math.abs(r.drift) >= 0.25
    ? `Sous-titres décalés de ${off} au début et de ${formatOffset(r.offset + r.drift)} à la fin (${quality}).`
    : `Sous-titres décalés de ${off} (${quality}).`;
}

/** The neighbour files of a local video as player track entries: Japanese ones feed the main list, the others the second language. */
export function localTracks(files, videoPath) {
  const make = (f) => ({ lang: f.lang || '', addon_id: 'fichier', name: f.name, format: f.format, local: { video: videoPath, name: f.name } });
  const items = (files || []).map(make);
  const isJa = (t) => t.lang === 'ja';
  // an unlabelled file is taken for Japanese only when nothing is labelled: the folder of a Japanese release rarely says so
  const labelled = items.some((t) => t.lang);
  return items.map((t) => (isJa(t) || (!labelled && !t.lang) ? { ...t, lang: 'ja' } : t));
}
