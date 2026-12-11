// IPC wrapper. Inside Tauri it calls the Rust commands (small JSON only). In a plain browser
// (docs screenshots, Playwright) it falls back to a mock so the UI can be inspected.
const tauri = window.__TAURI__;
export const inTauri = !!tauri;
export const mediaSrc = (p) => (tauri ? tauri.core.convertFileSrc(p) : p);

const MOCK_STATE = { addons: [], license: { state: 'none' }, locked: true };
const P2P = "Source lisible uniquement dans l'application de bureau";
const NOTICE = { fr: 'Vous soutenez l’application et son développement. Vous n’achetez pas de contenu.' };
const MOCK_PAGE = { stale: false, items: [{ id: 1, title_romaji: 'Demo anime', title_native: 'デモ', title_english: 'Demo', cover_url: '', description: 'Mock.', year: 2024, format: 'TV', episodes: 12, jlpt: { level: 'N3' }, genres: [], tags: [] }] };
const mock = {
  app_status: () => ({
    license: MOCK_STATE.license, core_features: ['playback', 'subtitles', 'local_library'],
    features: ['multiple_profiles','immersion_stats','anki_export','cloud_sync','advanced_stream_filters','early_access'].map((key) => ({ key, enabled: false })),
    support_notice: NOTICE, machine_hash: 'mock',
  }),
  addons_list: () => MOCK_STATE.addons,
  catalog_trending: () => MOCK_PAGE,
  catalog_search: () => MOCK_PAGE,
  library_items: () => [],
  profiles_list: () => ({ profiles: [{ id: 1, name: 'Default', is_default: true, jlpt_level: null }], active: 1, locked: MOCK_STATE.locked }),
  flashcards_list: () => [{ id: 1, word: '読む', reading: 'よむ', meaning: 'to read', sentence: '本を読む。', series: 'Demo', timestamp_secs: 12, jlpt: 4 }],
  stats_summary: () => ({ locked: true, detailed: null, totals: { seconds_watched: 5400, words_saved: 42, episodes_watched: 6, series_started: 2, series_completed: 1 } }),
  sync_status: () => ({ status: { state: 'not_configured' }, config: { backend_url: '', has_token: false }, locked: true }),
  dictionary_lookup: () => ({ installed: false, entry: null }),
  dict_status: () => ({ installed: null, attribution: 'Données issues de JMdict, © Electronic Dictionary Research and Development Group, licence CC BY-SA 4.0.', manifest_url: '' }),
  dict_langs_get: () => ({ selected: ['eng'], available: ['eng'], max: 5 }),
  translate_prefs_get: () => ({ overlay: false, target: 'fr', machine: false, auto: false, provider: 'MyMemory', max_bytes: 500 }),
  mpv_available: () => ({ available: false, reason: 'aperçu' }),
  jimaku_key_status: () => ({ has_key: false }),
  local_subtitles: () => [],
  subtitle_sources_search: () => ({ items: [], notes: [] }),
  goals_progress: () => ({ locked: true, goals: [] }),
  flags_list: () => [{ flag_name: 'experimental_compact_player', description: 'Lecteur compact', enabled: false, experimental: true }],
  anime_streams: () => ({ queried: 1, failures: [], partial: false, outcome: {
    all: [{}, {}, {}], shown: [0, 1, 2], locked: false,
    meta: [{ resolution: 1080, codec: 'h265' }, { resolution: 720 }, { resolution: 2160 }],
    views: [{ label: '1080p HEVC', addon_id: 'com.example.mock', playable: true }, { label: '720p', addon_id: 'com.example.mock', playable: true },
      { label: '2160p HEVC', addon_id: 'com.example.mock', playable: false, engine: true, disabled_reason: P2P }] } }),
  anime_subtitles: () => ({ items: [] }),
};

// Commands that need a native dialog / file system stay separate Tauri commands; every other command goes through the
// single `invoke(command, json)` of the command layer (`immersion-commands`), which the web build exposes too.
const NATIVE_ONLY = new Set(['library_choose_folder', 'dictionary_import', 'update_check', 'update_install', 'play_torrent', 'stop_torrent', 'local_subtitles', 'local_subtitle_read', 'subtitle_resync', 'mpv_available', 'mpv_open', 'mpv_control', 'mpv_close']);

export async function call(cmd, args = {}) {
  if (globalThis.immersionInvoke && !NATIVE_ONLY.has(cmd)) return JSON.parse(await globalThis.immersionInvoke(cmd, JSON.stringify(args))); // web (WASM)
  if (tauri) {
    const text = NATIVE_ONLY.has(cmd) ? await tauri.core.invoke(cmd, args) : await tauri.core.invoke('invoke', { command: cmd, payload: JSON.stringify(args) });
    return JSON.parse(text);
  }
  if (mock[cmd]) return mock[cmd](args);
  throw 'Non disponible hors de l’application (mode aperçu).';
}

/** Subscribes to the events the shell forwards from the native mpv player. Returns the function that unsubscribes. */
export function listenMpv(cb) {
  if (!tauri?.event) return () => {};
  let off = null, cancelled = false;
  tauri.event.listen('mpv', (e) => cb(e.payload)).then((u) => { if (cancelled) u(); else off = u; });
  return () => { cancelled = true; if (off) off(); };
}
