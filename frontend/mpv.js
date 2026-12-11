// The native mpv player seen from the page: an object that looks like the parts of <video> the player view uses
// (currentTime, duration, paused, playbackRate, play/pause, events) plus the subtitle line and the track list mpv reports.
// No DOM and no Tauri import: the host passes `listen` (subscribe to the `mpv` events) and `call` (the commands), so it runs under `node --test`.

const JA = new Set(['ja', 'jpn', 'jp']);
export const isJapanese = (lang) => JA.has(String(lang || '').toLowerCase());

/** `track-list` as mpv reports it (JSON) → { sub: [...], audio: [...] }, each track { id, lang, title, external, selected, codec, label }. */
export function parseTracks(json) {
  let list = [];
  try { list = JSON.parse(json || '[]'); } catch { list = []; }
  const pick = (type) => list.filter((t) => t.type === type).map((t) => ({
    id: t.id, lang: t.lang || '', title: t.title || '', external: !!t.external, selected: !!t.selected, codec: t.codec || '',
    label: trackLabel(t),
  }));
  return { sub: pick('sub'), audio: pick('audio') };
}

/** « Japonais · ASS · Fansub » style label; embedded and external tracks read the same way. */
export function trackLabel(t) {
  const parts = [t.lang ? t.lang.toUpperCase() : 'sans langue'];
  if (t.title) parts.push(t.title);
  if (t.codec) parts.push({ subrip: 'SRT', ass: 'ASS', ssa: 'SSA', webvtt: 'VTT', mov_text: 'TX3G' }[t.codec] || String(t.codec).toUpperCase());
  if (t.external) parts.push('externe');
  return parts.join(' · ');
}

const num = (v) => { const n = Number(v); return Number.isFinite(n) ? n : null; };

/**
 * `listen(cb)` subscribes to the events the shell forwards ({ event: 'property'|'loaded'|'end'|'closed', ... }) and returns an unsubscribe.
 * `call(action, args)` drives the player (`mpv_control`).
 */
export function createMpvPlayer({ listen, call }) {
  const handlers = {};
  const fire = (type, detail) => (handlers[type] || []).forEach((h) => h(detail));
  const st = { time: 0, duration: 0, paused: true, speed: 1, volume: 1, text: '', text2: '', tracks: { sub: [], audio: [] }, sid: null, sid2: null, ended: false, closed: false };
  const ctl = (action, args) => call(action, args).catch((e) => fire('error', String(e)));

  const onProp = (name, value) => {
    switch (name) {
      case 'time-pos': { const t = num(value); if (t != null) { const jump = Math.abs(t - st.time) > 1.5; st.time = t; if (jump) fire('seeked'); fire('timeupdate'); } break; }
      case 'duration': st.duration = num(value) ?? 0; fire('loadedmetadata'); fire('durationchange'); break;
      case 'pause': { const p = value === 'yes'; if (p !== st.paused) { st.paused = p; if (p) fire('pause'); else fire('play'); } break; }
      case 'speed': st.speed = num(value) ?? 1; break;
      case 'sub-text': st.text = value || ''; fire('subtitle'); fire('timeupdate'); break;   // a line change must redraw even while paused
      case 'secondary-sub-text': st.text2 = value || ''; fire('subtitle'); fire('timeupdate'); break;
      case 'track-list': st.tracks = parseTracks(value); fire('tracks'); break;
      case 'sid': st.sid = num(value); fire('tracks'); break;
      case 'secondary-sid': st.sid2 = num(value); fire('tracks'); break;
      case 'eof-reached': if (value === 'yes' && !st.ended) { st.ended = true; fire('ended'); } else if (value !== 'yes') st.ended = false; break;
      default: break;
    }
  };
  const off = listen((m) => {
    if (m.event === 'property') onProp(m.name, m.value);
    else if (m.event === 'end' && m.error) fire('error', m.error);
    else if (m.event === 'closed') { st.closed = true; fire('closed'); }
  });

  return {
    kind: 'mpv',
    state: st,
    get currentTime() { return st.time; },
    set currentTime(t) { st.time = t; ctl('seek', { seconds: t, absolute: true }); },
    get duration() { return st.duration; },
    get paused() { return st.paused; },
    set playbackRate(r) { st.speed = r; ctl('speed', { value: r }); },
    get playbackRate() { return st.speed; },
    set volume(x) { st.volume = x; ctl('volume', { value: Math.round(Math.max(0, Math.min(1, x)) * 100) }); },
    get volume() { return st.volume; },
    /** The picture area changed (embedded player): render at this size. */
    resize(width, height) { return ctl('resize', { width, height }); },
    // mpv keeps the pitch while slowing down (`audio-pitch-correction`), so these are accepted and ignored like on a <video>
    preservesPitch: true, webkitPreservesPitch: true,
    pause() { st.paused = true; return ctl('pause', { value: true }); },
    play() { st.paused = false; return ctl('pause', { value: false }); },
    addEventListener(type, cb) { (handlers[type] ||= []).push(cb); },
    /** The subtitle line being shown, or null between two lines. */
    line() { return st.text.trim() ? { primary: st.text.replace(/\n+/g, ' ').trim(), secondary: st.text2.trim() ? st.text2.replace(/\n+/g, ' ').trim() : null } : null; },
    setTrack(kind, id) { return ctl('track', { kind, id }); },
    abLoop(a, b) { return ctl('ab_loop', { a, b }); },
    subDelay(seconds) { return ctl('subtitle_delay', { seconds }); },
    addSubtitle(url, format, title) { return call('subtitle_add', { url, format, title }); },
    close() { off(); return call('close').catch(() => {}); },
  };
}
