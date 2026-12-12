import { call, mediaSrc, inTauri, listenMpv } from './api.js';
import { createMpvPlayer, isJapanese } from './mpv.js';
import { renderSubtitleResults } from './subtitles-online.js';
import { renderTranscript, cueIndexAt, prevStart, nextStart, replayStart } from './transcript.js';
import { pictureMissing, snapshot, missingPictureMessage } from './video-health.js';
import { formatOffset, stepOffset, shiftCues, describeSync, localTracks } from './subsync.js';
import { renderSources } from './sources.js';
import { dictLanguagePicker, langNote, langName } from './langs.js';
import { renderLookup } from './dict-card.js';
import { renderOverlay, shouldAutoTranslate, renderTranslationSettings, consentText } from './translation.js';

const $view = document.getElementById('view');
const esc = (s) => String(s ?? '').replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
const views = { discover, library, flashcards, stats, addons, sync, settings, support };
let currentView = 'discover';
const FEATURE_LABELS = {
  multiple_profiles: 'Profils multiples', immersion_stats: 'Statistiques d’immersion détaillées', anki_export: 'Export / import Anki',
  cloud_sync: 'Synchronisation cloud', grammar_analysis: 'Analyse grammaticale de la phrase (bêta)', immersion_goals: 'Objectifs d’immersion et projection', advanced_stream_filters: 'Filtres de sources avancés', early_access: 'Accès anticipé (fonctions expérimentales)',
};
const DOCS_URL = 'docs/addon-protocol.md'; // livré avec le dépôt

document.getElementById('nav').addEventListener('click', (ev) => {
  const b = ev.target.closest('button[data-view]');
  if (!b) return;
  document.querySelectorAll('nav button').forEach((x) => x.classList.toggle('active', x === b));
  currentView = b.dataset.view;
  releaseStream();
  views[currentView]();
});


// A source opened by the desktop application's local engine only exists while it plays: leaving the player (back button,
// another screen, closing the window) stops it and deletes what it downloaded. Start-up also clears any leftover.
let streamOpen = false;
// The native mpv player (desktop, when libmpv is installed) plays in its own window; it is closed with the player view.
let mpvOpen = false, mpvStatus = null;
async function mpvReady() {
  if (!inTauri) return false;
  mpvStatus ??= await call('mpv_available').catch(() => ({ available: false }));
  return !!mpvStatus.available;
}
function closeMpv() {
  if (!mpvOpen) return;
  mpvOpen = false;
  call('mpv_close').catch(() => {});
}
/** Opens `source` in libmpv **without a window**: the picture comes back to the page as JPEG (`{ ok, frame_url }`), so the page's own
 *  subtitles, dictionary and controls sit over it. Any codec libmpv decodes. Answers the object, an error text, or null when libmpv is absent. */
async function openEmbedded(source, title, size) {
  if (!(await mpvReady())) return null;
  try { const r = await call('mpv_open', { source, title, embedded: size }); mpvOpen = true; return r; }
  catch (e) { return String(e); }
}
/** Size to render at for a picture area of `w × h` CSS pixels: device pixels, within 1600 × 900 (the CPU cost is that of encoding each frame). */
const frameSize = (w, h) => { const k = Math.min(1, 1600 / (w * (devicePixelRatio || 1)), 900 / (h * (devicePixelRatio || 1))), d = (devicePixelRatio || 1) * k; return { width: Math.max(64, Math.round(w * d)), height: Math.max(64, Math.round(h * d)) }; };
/** Opens `source` (an address or an absolute path) in mpv. Answers whether it worked; the caller falls back to the page's player otherwise. */
async function openInMpv(source, title) {
  if (!(await mpvReady())) return null;
  try { await call('mpv_open', { source, title }); mpvOpen = true; return true; }
  catch (e) { return String(e); }
}
function releaseStream() {
  closeMpv();
  if (!streamOpen) return;
  streamOpen = false;
  const v = document.getElementById('v');
  if (v) { v.pause(); v.removeAttribute('src'); v.load(); } // closes the connection before the data is deleted
  call('stop_torrent').catch(() => {});
}
window.addEventListener('pagehide', releaseStream);

// ---------- état verrouillé (Supporter) ----------
const isLocked = (e) => String(e).startsWith('supporter_feature:');
function goSupport() { document.querySelector('nav button[data-view=support]').click(); }
const lockedBox = (what) => `<div class="locked">🔒 ${esc(what)} — <strong>Fonctionnalité Supporter</strong><br>
  <button class="to-support">Voir la page Soutenir</button></div>`;
const wireLocked = () => document.querySelectorAll('.to-support').forEach((b) => (b.onclick = goSupport));

// ---------- sélecteur de profil (barre supérieure) ----------
async function profileBar() {
  const slot = document.getElementById('profile-slot');
  const p = await call('profiles_list').catch(() => null);
  if (!p) return;
  slot.innerHTML = p.locked
    ? `<select id="pf" title="Fonctionnalité Supporter"><option>${esc(p.profiles[0].name)}</option><option value="__locked">🔒 Fonctionnalité Supporter</option></select>`
    : `<select id="pf">${p.profiles.map((x) => `<option value="${x.id}" ${x.id === p.active ? 'selected' : ''}>${esc(x.name)}</option>`).join('')}</select>`;
  document.getElementById('pf').onchange = async (e) => {
    if (e.target.value === '__locked') { e.target.selectedIndex = 0; goSupport(); return; }
    await call('profile_select', { id: +e.target.value }); profileBar(); releaseStream(); views[currentView]();
  };
}

// ---------- Découvrir (AniList) ----------
async function discover() {
  $view.innerHTML = `<h1>Découvrir</h1>
    <div class="row">
      <input id="q" placeholder="Rechercher un titre…" size="28">
      <select id="genre"><option value="">Genre</option>${['Action','Comedy','Drama','Fantasy','Romance','Slice of Life','Sci-Fi'].map((g) => `<option>${g}</option>`).join('')}</select>
      <select id="jlpt"><option value="">JLPT (estimé)</option>${['N5','N4','N3','N2','N1'].map((g) => `<option>${g}</option>`).join('')}</select>
      <input id="year" type="number" placeholder="Année" style="width:90px">
      <button id="go">Chercher</button>
    </div><div id="res"></div>`;
  const run = async () => {
    // No request leaves the machine until the user asks (first launch makes no network call).
    if (!localStorage.getItem('catalogOptIn') && !val('q')) {
      document.getElementById('res').innerHTML = `<div class="empty">Le catalogue vient d’AniList (service tiers).<br>
        <button id="optin">Charger les tendances (contacte AniList)</button></div>`;
      document.getElementById('optin').onclick = () => { localStorage.setItem('catalogOptIn', '1'); run(); };
      return;
    }
    localStorage.setItem('catalogOptIn', '1');
    const res = document.getElementById('res');
    res.innerHTML = '<p class="dim">Chargement…</p>';
    try {
      const page = await call('catalog_search', {
        text: val('q'), genre: val('genre') || null, jlpt: val('jlpt') || null, year: val('year') ? +val('year') : null,
      });
      if (!page.items.length) { res.innerHTML = '<div class="empty">Aucun résultat.</div>'; return; }
      res.innerHTML = (page.stale ? '<p class="dim">Hors ligne — données en cache.</p>' : '') +
        `<div class="grid">${page.items.map((m) => `<div class="card" data-id="${m.id}">
          <img loading="lazy" src="${esc(m.cover_url)}" alt=""><div class="t">${esc(m.title_native || m.title_romaji)}
          <div class="m">${esc(m.title_romaji)} · ${m.year ?? '—'} · JLPT~${esc(m.jlpt.level)}</div></div></div>`).join('')}</div>`;
      res.querySelectorAll('.card').forEach((c) => c.addEventListener('click', () => detail(page.items.find((m) => m.id == c.dataset.id))));
    } catch (e) {
      res.innerHTML = `<div class="empty err">Catalogue indisponible : ${esc(e)}<br><span class="dim">La bibliothèque locale et les addons continuent de fonctionner.</span></div>`;
    }
  };
  document.getElementById('go').onclick = run;
  document.getElementById('q').addEventListener('keydown', (e) => e.key === 'Enter' && run());
  run();
}
const val = (id) => document.getElementById(id).value.trim();

async function detail(m) {
  $view.innerHTML = `<button id="back">← Retour</button>
    <div class="hero" style="--cover:url('${esc(m.cover_url)}')">
      <img src="${esc(m.cover_url)}" alt="">
      <div><h1>${esc(m.title_native || m.title_romaji)}</h1>
      <p class="dim">${esc(m.title_romaji)} · ${m.year ?? '—'} · ${esc(m.format)} · JLPT estimé ${esc(m.jlpt.level)} (heuristique)</p>
      <p>${esc(m.description).replace(/&lt;br&gt;/g, ' ')}</p>
      <div class="row" style="margin:12px 0 0">${episodePicker(m)}<button id="watch">▶ Regarder</button></div></div></div><div id="streams"></div>`;
  document.getElementById('back').onclick = discover;
  document.getElementById('watch').onclick = async () => {
    const box = document.getElementById('streams');
    const episode = chosenEpisode(m);
    if (episode === false) { box.innerHTML = `<p class="err">Numéro d’épisode invalide${m.episodes ? ` (1 à ${m.episodes})` : ''}.</p>`; return; }
    box.innerHTML = '<p class="dim">Interrogation des addons installés…</p>';
    let filter = { min_resolution: null, codec: null, sub_lang: null, direct_only: false, sort: 'quality' };
    let showAll = false;
    const subs = await call('anime_subtitles', { anilistId: m.id, episode }).catch(() => ({ items: [] }));
    const load = async () => {
      try {
        const r = await call('anime_streams', { anilistId: m.id, episode, filter });
        if (r.queried === 0) {
          box.innerHTML = `<div class="panel">Aucun addon n’est installé, donc aucune source à proposer.
            Les addons sont des services tiers que vous choisissez vous-même. Voir l’écran « Addons ».</div>`;
          return;
        }
        const o = r.outcome;
        box.innerHTML = filterPanel(filter, o.locked) + idMappingNote(r.id_mapping) + (r.partial ? `<p class="err">${r.failures.length} addon(s) n’ont pas répondu — résultats partiels.</p>` : '') +
          renderSources(o, { showAll, engine: inTauri });
        wireLocked();
        box.querySelectorAll('[data-f]').forEach((el) => (el.onchange = () => {
          const k = el.dataset.f;
          filter[k] = el.type === 'checkbox' ? el.checked : (el.value === '' ? null : (k === 'min_resolution' ? +el.value : el.value));
          if (k === 'sort') filter.sort = el.value;
          load();
        }));
        const t = document.getElementById('toggle-all'); if (t) t.onclick = () => { showAll = !showAll; load(); };
        box.querySelectorAll('[data-play]').forEach((b) => b.addEventListener('click', () => openSource(o.all[+b.dataset.play], b, subs.items || [], m, episode)));
      } catch (e) { box.innerHTML = `<p class="err">${esc(e)}</p>`; }
    };
    load();
  };
}

/** A direct source opens at once. A source that only has a hash is opened by the desktop application's local engine,
 * which answers with the address of a local stream; finding the source can take a while, so the row says so and
 * a failure stays visible on the row (never a click that silently does nothing). */
async function openSource(s, btn, subs, m, episode) {
  let url = s.url;
  if (!url) {
    const label = btn.textContent;
    btn.disabled = true; btn.textContent = 'Connexion…';
    const note = btn.closest('.source').appendChild(document.createElement('div'));
    note.className = 'dim reason'; note.textContent = 'Recherche de la source, cela peut prendre jusqu’à une minute…';
    try { url = (await call('play_torrent', { infoHash: s.infoHash, fileIdx: s.fileIdx ?? null, sources: s.sources ?? [] })).url; }
    catch (e) { note.className = 'err reason'; note.textContent = String(e); return; }
    finally { btn.disabled = false; btn.textContent = label; }
    note.remove();
    streamOpen = true;
  }
  // The video plays inside the application window. mpv (separate window) is only the way out for a format the page cannot decode.
  player(url, subs, m, { episode });
}

/** A film has no episode to pick; a series is asked for one episode (the count is AniList's, absent while airing). */
const isFilm = (m) => m.format === 'MOVIE' || m.episodes === 1;
function episodePicker(m) {
  if (isFilm(m)) return '';
  return `<label>Épisode <input id="ep" type="number" min="1" ${m.episodes ? `max="${m.episodes}"` : ''} value="1" step="1" style="width:5em"></label>${m.episodes ? `<span class="dim">/ ${m.episodes}</span>` : ''}`;
}
/** `null` for a film, the episode number, or `false` when the field holds something unusable. */
function chosenEpisode(m) {
  if (isFilm(m)) return null;
  const raw = document.getElementById('ep').value.trim();
  const n = Number(raw);
  return Number.isInteger(n) && n >= 1 && (!m.episodes || n <= m.episodes) ? n : false;
}
/** The addons are asked with the identifiers they understand. Without a correspondence, some may not answer: say so. */
function idMappingNote(status) {
  if (status === 'unknown') return '<p class="dim">Ce titre n’a pas de correspondance connue pour tous les addons : certains peuvent ne rien proposer.</p>';
  if (typeof status === 'string' && status.startsWith('unavailable')) return '<p class="dim">Le service de correspondance des identifiants ne répond pas : certains addons peuvent ne rien proposer.</p>';
  return '';
}

function filterPanel(f, locked) {
  const opt = (v, cur, label) => `<option value="${v}" ${String(cur ?? '') === String(v) ? 'selected' : ''}>${label}</option>`;
  return `<div class="panel"><strong>Filtres</strong> ${locked ? '<span class="badge">Supporter</span> <span class="dim">— seul le tri par qualité est disponible sans licence</span>' : ''}
    <div class="row" style="margin:8px 0 0">
      <label>Résolution min. <select data-f="min_resolution">${opt('', f.min_resolution, '—')}${[480, 720, 1080, 2160].map((r) => opt(r, f.min_resolution, r === 2160 ? '4K' : r + 'p')).join('')}</select></label>
      <label>Codec <select data-f="codec">${opt('', f.codec, 'peu importe')}${['h264', 'h265', 'av1'].map((c) => opt(c, f.codec, c.toUpperCase())).join('')}</select></label>
      <label>Sous-titres <select data-f="sub_lang">${opt('', f.sub_lang, 'peu importe')}${['ja', 'en', 'fr'].map((c) => opt(c, f.sub_lang, c)).join('')}</select></label>
      <label><input type="checkbox" data-f="direct_only" ${f.direct_only ? 'checked' : ''}> URL directe uniquement</label>
      <label>Tri <select data-f="sort">${opt('quality', f.sort, 'qualité')}${opt('seeders', f.sort, 'seeders')}${opt('size', f.sort, 'taille')}${opt('date', f.sort, 'date')}</select></label>
    </div></div>`;
}

// ---------- Bibliothèque locale ----------
async function library() {
  $view.innerHTML = `<h1>Bibliothèque locale</h1>
    <p class="dim">Vos propres fichiers, lus depuis votre disque. Aucun réseau requis pour les lire.</p>
    <div class="row"><button id="pick">Choisir un dossier…</button><span id="scan" class="dim"></span></div><div id="items"></div>`;
  const render = async () => {
    const items = await call('library_items');
    document.getElementById('items').innerHTML = items.length
      ? items.map((it, i) => `<div class="panel"><button data-i="${i}">▶ Lire</button> ${esc(it.title_guess)}
          ${it.season ? ' S' + it.season : ''}${it.episode ? ' E' + it.episode : ''}
          <div class="dim">${esc(it.path)}</div></div>`).join('')
      : '<div class="empty">Aucun fichier. Choisissez un dossier contenant vos vidéos.</div>';
    document.querySelectorAll('#items button[data-i]').forEach((b) => b.addEventListener('click', async () => {
      const it = items[+b.dataset.i], local = { title: it.title_guess, episode: it.episode };
      // subtitle files next to the video are listed and offered at once (no network: a directory listing)
      const subs = localTracks(await call('local_subtitles', { video: it.path }).catch(() => []), it.path);
      player(mediaSrc(it.path), subs, null, { ...local, path: it.path, anilistId: it.anilist_id });
    }));
  };
  document.getElementById('pick').onclick = async () => {
    try {
      const r = await call('library_choose_folder');
      if (r) document.getElementById('scan').textContent = `${r.files_found} fichier(s) analysé(s)`;
      render();
    } catch (e) { document.getElementById('scan').textContent = e; }
  };
  render();
}

// ---------- Addons ----------
async function addons() {
  $view.innerHTML = `<h1>Addons</h1>
    <p class="dim">Un addon est un service tiers, indépendant de cette application, que <em>vous</em> choisissez d’ajouter.
    Aucun n’est fourni ni recommandé. Spécification : <code>${DOCS_URL}</code></p>
    <div class="row"><input id="url" placeholder="https://adresse-de-l-addon/manifest.json" size="50"><button id="add">Ajouter</button></div>
    <p id="msg"></p><div id="list"></div>`;
  const render = async () => {
    const list = await call('addons_list');
    document.getElementById('list').innerHTML = list.length ? list.map((a) => `<div class="panel">
      <strong>${esc(a.name)}</strong> <span class="pill">v${esc(a.version)}</span>
      <span class="pill">${a.enabled ? 'activé' : 'désactivé'}</span>
      ${a.last_error ? `<span class="err"> · ${esc(a.last_error)}</span>` : a.last_ok ? '<span class="good"> · répond</span>' : ''}
      <div class="dim">${esc(a.description)}</div><div class="dim">${esc(a.base_url)} — ${a.resources.map(esc).join(', ')}</div>
      <div class="row" style="margin:8px 0 0"><button data-t="${esc(a.id)}">${a.enabled ? 'Désactiver' : 'Activer'}</button>
      <button data-r="${esc(a.id)}">Supprimer</button></div></div>`).join('')
      : '<div class="empty">Aucun addon installé.</div>';
    document.querySelectorAll('[data-t]').forEach((b) => b.onclick = async () => { const a = list.find((x) => x.id === b.dataset.t); await call('addon_set_enabled', { id: a.id, enabled: !a.enabled }); render(); });
    document.querySelectorAll('[data-r]').forEach((b) => b.onclick = async () => { await call('addon_remove', { id: b.dataset.r }); render(); });
  };
  document.getElementById('add').onclick = async () => {
    const msg = document.getElementById('msg');
    msg.className = 'dim'; msg.textContent = 'Validation du manifeste…';
    try { const m = await call('addon_install', { url: val('url') }); msg.className = 'good'; msg.textContent = `« ${m.name} » installé.`; render(); }
    catch (e) { msg.className = 'err'; msg.textContent = `Refusé : ${e}`; }
  };
  render();
}

// ---------- Soutenir ----------
async function support() {
  const st = await call('app_status');
  const lic = st.license;
  const label = { none: 'Aucune licence', active: 'Licence Supporter active', expired: 'Licence expirée', invalid: 'Clé invalide' }[lic.state];
  $view.innerHTML = `<h1>Soutenir le projet</h1>
    <div class="notice">${esc(st.support_notice.fr)}</div>
    <p>Le soutien débloque quelques fonctions avancées ; tout ce qui sert à regarder, lire des sous-titres et étudier reste gratuit.</p>
    <div class="panel"><strong>${label}</strong>${lic.plan ? ` — ${esc(lic.plan)}` : ''}${lic.expires_at ? `<div class="dim">Expire le ${new Date(lic.expires_at * 1000).toLocaleDateString('fr-FR')}</div>` : ''}
      ${lic.error ? `<div class="err">${esc(lic.error)}</div>` : ''}
      <div class="row" style="margin-top:10px"><input id="tok" placeholder="Clé de licence (IMS1.…)" size="46"><button id="act">Activer</button>
      ${lic.state !== 'none' ? '<button id="deact">Retirer</button>' : ''}</div><p id="lmsg" class="err"></p>
      <div class="dim">Identifiant de cette installation : ${esc(st.machine_hash)}</div></div>
    <h2>Fonctions avancées (Supporter)</h2><ul>${st.features.map((f) => `<li>${esc(FEATURE_LABELS[f.key] || f.key)} — ${f.enabled ? '<span class="good">actif</span>' : '🔒 inactif'}</li>`).join('')}</ul>
    <h2>Toujours gratuit</h2><ul>${st.core_features.map((f) => `<li>${esc(f)}</li>`).join('')}</ul>
    <div class="panel"><strong>Lecture et ralentissement sous Linux</strong>
      <div class="dim">Sur Linux, le ralentissement sans préservation de la hauteur peut couper le son selon la version de WebKitGTK. Utilisez la préservation de la hauteur pour un ralentissement sans coupure.</div></div>
    <p class="dim">Conditions d’utilisation : <code>docs/CGU.md</code></p>`;
  const again = async (p) => { try { await p; profileBar(); support(); } catch (e) { document.getElementById('lmsg').textContent = e; } };
  document.getElementById('act').onclick = () => again(call('license_activate', { token: val('tok') }));
  const d = document.getElementById('deact'); if (d) d.onclick = () => again(call('license_deactivate'));
}

// ---------- Lecteur ----------
// Manual subtitle offset (both layouts) and, for a local file in the page player, the audio resynchronisation.
const SYNC_CONTROLS = (local, mpvMode) => `<div class="row syncrow"><span class="dim">Décalage</span><button id="sdm" title="Sous-titres plus tôt (Z)">−0,1</button><span id="sdv" class="pill">0,0 s</span><button id="sdp" title="Sous-titres plus tard (X)">+0,1</button><button id="sdr" title="Remettre à zéro">0</button>${local.path && !mpvMode ? '<button id="resync" title="Aligne les sous-titres sur la parole de l’audio (ffmpeg requis)">Resynchroniser (audio)</button>' : ''}<span id="syncmsg" class="dim" aria-live="polite"></span></div>`;
let localTitle = null, localEpisode = null;
function player(src, subs, meta, local = {}) {
  localTitle = local.title ?? null; localEpisode = local.episode ?? null;
  const jp = subs.filter((s) => ['ja', 'jpn'].includes(s.lang));
  const other = subs.filter((s) => !['ja', 'jpn'].includes(s.lang));
  const mpvMode = !!local.mpv;
  const embedded = !!local.embedded;   // libmpv draws the picture, the page shows it (`<img>`) and keeps every tool
  const viaMpv = mpvMode || embedded;
  const ctrl = SYNC_CONTROLS(local, mpvMode);
  const heading = meta ? `${meta.title_native || meta.title_romaji}${localEpisode ? ` — épisode ${localEpisode}` : ''}` : (localTitle || 'Lecture');
  const rates = [0.5, 0.75, 0.9, 1, 1.25].map((r) => `<option ${r === 1 ? 'selected' : ''}>${r}</option>`).join('');
  const jsOptions = `<option value="">Sous-titres JP</option>${jp.map((s, i) => `<option value="${i}">${s.local ? esc(s.name) : `${esc(s.addon_id)} #${i + 1}`}</option>`).join('')}`;
  const osOptions = `<option value="">2ᵉ langue</option>${other.map((s, i) => `<option value="${i}">${s.local ? esc(s.name) : `${esc(s.lang)} (${esc(s.addon_id)})`}</option>`).join('')}`;
  if (mpvMode) {
    // mpv draws the picture in its own window; this page keeps the study tools.
    $view.innerHTML = `<button id="back">← Retour</button>
      <div class="stage mpvstage"><div class="panel" id="mpvinfo"><strong>Lecture dans la fenêtre mpv</strong> — tous les codecs, ASS complet, toutes les pistes.
        <span class="dim">Cette page garde les sous-titres cliquables, le dictionnaire, la traduction et la boucle A-B.</span>
        <div class="row" style="margin:8px 0 0"><button id="mpvpp" title="Lecture / pause">⏯</button><button id="mpvm10">−10 s</button><button id="mpvp10">+10 s</button><span id="mpvtime" class="dim"></span><span id="mpverr" class="err"></span></div></div>
        <div id="tr" class="tr" aria-live="polite"></div></div><div id="subs"></div>
      <div class="row" style="margin-top:10px">
        <label>Vitesse <select id="rate">${rates}</select></label>
        <button id="a">A</button><button id="b">B</button><button id="ab">Boucle A-B : off</button>
        <select id="js">${jsOptions}</select><select id="os">${osOptions}</select>
        <button id="file">Sous-titres locaux…</button><input id="localsub" type="file" accept=".srt,.vtt,.ass" hidden>
        ${meta?.id || local.anilistId ? '<button id="subonline">Sous-titres en ligne…</button>' : ''}
        <button id="trt" aria-pressed="false">Traduction : off</button><button id="trs" title="Réglages de la traduction">⚙</button>
      </div>${ctrl}<div id="jphint" class="panel hint" hidden></div><div id="subpanel" class="panel" hidden></div><div id="trset" class="panel" hidden></div><div id="trconsent" class="panel" hidden></div><div id="dict" class="panel" hidden></div>`;
  } else {
    // The picture, the clickable subtitles, the dictionary and the controls are one surface, like a streaming service.
    $view.innerHTML = `<div class="theatre"><div class="stage" id="stage">
        ${embedded ? `<img id="vframe" class="vframe" alt="" src="${esc(local.frameUrl)}">` : `<video id="v" src="${esc(src)}" preload="metadata" playsinline></video>`}
        <div class="topbar"><button id="back">← Retour</button><span class="ptitle">${esc(heading)}</span></div>
        <div id="fallback" class="fallback" hidden></div>
        <div id="subs"></div><div id="tr" class="tr" aria-live="polite"></div>
        <div id="dict" class="dictpop" hidden></div>
        <div id="jphint" class="overlaypanel hint" hidden></div><div id="trset" class="overlaypanel" hidden></div><div id="trconsent" class="overlaypanel" hidden></div>
        <aside id="drawer" class="drawer" hidden>
          <h3>Sous-titres</h3>
          <label>Japonais<select id="js">${jsOptions}</select></label>
          <label>2ᵉ langue<select id="os">${osOptions}</select></label>
          <button id="file">Sous-titres locaux…</button><input id="localsub" type="file" accept=".srt,.vtt,.ass" hidden>
          ${meta?.id || local.anilistId ? '<button id="subonline">Sous-titres en ligne…</button>' : ''}
          ${ctrl}
          <div id="subpanel" class="panel" hidden></div>
        </aside>
        <div class="controls" id="controls"><input id="seek" type="range" min="0" max="1000" value="0" step="1" aria-label="Position">
          <div class="crow">
            <button id="pp" title="Lecture / pause (espace)">▶</button><button id="prevl" title="Réplique précédente (A)">⏮ Préc.</button><button id="repl" title="Répéter la réplique (S)">↺ Répéter</button><button id="nextl" title="Réplique suivante (D)">Suiv. ⏭</button><button id="m10" title="−10 s">⟲ 10</button><button id="p10" title="+10 s">10 ⟳</button>
            <span id="clock" class="clock">0:00 / 0:00</span><span class="spacer"></span>
            <label>Vitesse <select id="rate">${rates}</select></label>
            <button id="a" title="Début de la boucle">A</button><button id="b" title="Fin de la boucle">B</button><button id="ab">Boucle A-B : off</button>
            <button id="trt" aria-pressed="false">Traduction : off</button><button id="trs" title="Réglages de la traduction">⚙</button>
            <button id="tt" title="Transcript (T)" aria-pressed="true">Transcript</button><button id="cc" title="Sous-titres (C)">CC</button>
            <input id="vol" type="range" min="0" max="1" step="0.05" value="1" aria-label="Volume"><button id="fs" title="Plein écran (F)">⛶</button>
          </div></div>
      </div>
      <aside id="transcript" class="transcript"><div class="thead"><strong>Transcript (JP)</strong><span id="tcount" class="dim"></span></div>
        <input id="tsearch" type="search" placeholder="Rechercher dans les répliques…" aria-label="Rechercher dans les répliques"><div id="tlist" class="tlist"></div></aside></div>`;
  }
  const v = viaMpv ? createMpvPlayer({ listen: listenMpv, call: (action, args) => (action === 'close' ? call('mpv_close') : call('mpv_control', { action, args })) }) : document.getElementById('v');
  const box = document.getElementById('subs'), dict = document.getElementById('dict');
  document.getElementById('back').onclick = () => { v.pause(); flush(true); if (viaMpv) v.close(); mpvOpen = false; releaseStream(); (meta ? discover : library)(); };
  let cues = [], rawCues = [], sync = null, manual = 0, A = null, B = null, loop = false;
  let subSource = null;   // where the loaded Japanese subtitles came from, to read their text again for the resynchronisation
  v.preservesPitch = true; v.webkitPreservesPitch = true;     // slowdown keeps the pitch
  call('flags_list').then((fl) => { if (fl.find((f) => f.flag_name === 'experimental_compact_player' && f.enabled)) document.body.classList.add('compact'); else document.body.classList.remove('compact'); }).catch(() => {});
  // statistics events: every 30 s of playback, and on pause / end
  let sentAt = 0, doneSent = false;
  const series = meta ? (meta.title_native || meta.title_romaji) : (localTitle || null);
  const flush = (force) => {
    const played = Math.floor(v.currentTime - sentAt);
    if (played <= 0 || (!force && played < 30)) return;
    sentAt = v.currentTime;
    const done = !doneSent && v.duration > 0 && v.currentTime / v.duration >= 0.9;
    if (done) doneSent = true;
    call('player_progress', { seconds: played, series, episode: localEpisode ?? 1, totalEpisodes: meta?.episodes ?? null, episodeDone: done }).catch(() => {});
  };
  v.addEventListener('pause', () => flush(true)); v.addEventListener('ended', () => flush(true));
  v.addEventListener('seeked', () => { sentAt = v.currentTime; });
  document.getElementById('rate').onchange = (e) => { v.playbackRate = +e.target.value; };
  document.getElementById('a').onclick = () => { A = v.currentTime; refreshLoop(); };
  document.getElementById('b').onclick = () => { B = v.currentTime; refreshLoop(); };
  const refreshLoop = () => { loop = A != null && B != null && B > A; if (viaMpv) v.abLoop(loop ? A : null, loop ? B : null); document.getElementById('ab').textContent = loop ? `Boucle A-B : ${A.toFixed(1)}–${B.toFixed(1)}s` : 'Boucle A-B : off'; };
  document.getElementById('ab').onclick = () => { A = B = null; refreshLoop(); };
  v.addEventListener('timeupdate', () => {
    flush(false);
    if (loop && !viaMpv && v.currentTime >= B) v.currentTime = A;   // mpv loops by itself, to the frame
    const c = mpvMode || (embedded && !cues.length) ? v.line() : cues.find((x) => v.currentTime >= x.start && v.currentTime <= x.end);
    const key = `${c?.primary}|${c?.secondary}|${tr.enabled}`;
    if (key === box._key) { tr.line = c || null; return tr.draw(); }   // same line: do not rebuild what the user may be clicking
    box._key = key;
    box.innerHTML = c ? `<div class="jp">${[...c.primary].map((ch, i) => `<span data-i="${i}">${esc(ch)}</span>`).join('')}</div>${c.secondary && !tr.enabled ? `<div class="sec">${esc(c.secondary)}</div>` : ''}` : '';
    box._text = c?.primary ?? '';
    tr.line = c || null; tr.draw();
  });
  // ---- sentence translation overlay (a second-language track first; machine translation only after an explicit opt-in)
  const trBox = document.getElementById('tr');
  const tr = {
    enabled: false, line: null, shown: '', results: new Map(), quotaStop: false,
    prefs: { overlay: false, machine: false, auto: false, target: 'fr', provider: 'MyMemory' },
    result() { return this.line ? this.results.get(this.line.primary) ?? null : null; },
    state() { return { enabled: this.enabled, line: this.line, prefs: this.prefs, result: this.result() }; },
    draw() {
      const st = this.state();
      if (shouldAutoTranslate(st) && !this.quotaStop) this.ask();
      const html = renderOverlay(this.state());
      if (html !== this.shown) { trBox.innerHTML = html; this.shown = html; }
      if (mpvMode) {   // the translation also goes over the video, in mpv's window
        const st2 = this.state(), t = st2.enabled && st2.line && !st2.line.secondary && st2.result?.text ? st2.result.text : '';
        if (t !== this.mpvText) { this.mpvText = t; call('mpv_control', { action: 'overlay', args: { text: t || null } }).catch(() => {}); }
      }
    },
    async ask() {
      const sentence = this.line?.primary; if (!sentence) return;
      this.results.set(sentence, { loading: true }); this.draw();
      try { this.results.set(sentence, { text: (await call('translate_sentence', { text: sentence })).text }); }
      catch (e) { if (String(e).includes('quota')) this.quotaStop = true; this.results.set(sentence, { error: String(e) }); }
      this.draw();
    },
    async save(p) { this.prefs = { ...this.prefs, ...(await call('translate_prefs_set', p)) }; },
  };
  const trSettings = () => {
    const set = document.getElementById('trset');
    set.innerHTML = renderTranslationSettings(tr.prefs);
    document.getElementById('tr-target').onchange = async (ev) => { await tr.save({ target: ev.target.value }); tr.results.clear(); tr.quotaStop = false; tr.shown = ''; tr.draw(); };
    const auto = document.getElementById('tr-auto'); if (auto) auto.onchange = async (ev) => { await tr.save({ auto: ev.target.checked }); tr.draw(); };
    const rev = document.getElementById('tr-revoke'); if (rev) rev.onclick = async () => { await tr.save({ machine: false }); tr.results.clear(); trSettings(); tr.shown = ''; tr.draw(); };
  };
  const trConsent = () => {
    const c = document.getElementById('trconsent');
    c.hidden = false;
    c.innerHTML = `<strong>Traduction automatique</strong><p>${esc(consentText(tr.prefs.provider))}</p>
      <label><input type="checkbox" id="trc-auto"> Traduire chaque phrase automatiquement (sinon, un clic par phrase)</label>
      <div class="row" style="margin-top:8px"><button id="trc-yes">J’accepte</button><button id="trc-no">Non merci</button></div>`;
    document.getElementById('trc-no').onclick = () => { c.hidden = true; };
    document.getElementById('trc-yes').onclick = async () => {
      await tr.save({ machine: true }); if (document.getElementById('trc-auto').checked) await tr.save({ auto: true });
      c.hidden = true; trSettings(); tr.shown = ''; tr.draw();
    };
  };
  trBox.addEventListener('click', (ev) => {
    const a = ev.target.closest('[data-tr]'); if (!a) return;
    if (a.dataset.tr === 'enable') trConsent();
    else if (a.dataset.tr === 'ask') { tr.quotaStop = false; tr.ask(); }
  });
  const trToggle = document.getElementById('trt');
  const trPaint = () => { trToggle.textContent = `Traduction : ${tr.enabled ? 'on' : 'off'}`; trToggle.setAttribute('aria-pressed', String(tr.enabled)); };
  trToggle.onclick = async () => { tr.enabled = !tr.enabled; trPaint(); tr.shown = ''; tr.draw(); call('translate_prefs_set', { overlay: tr.enabled }).catch(() => {}); };
  document.getElementById('trs').onclick = () => { const set = document.getElementById('trset'); set.hidden = !set.hidden; if (!set.hidden) trSettings(); };
  call('translate_prefs_get').then((p) => { tr.prefs = p; tr.enabled = !!p.overlay; trPaint(); tr.draw(); }).catch(() => {});
  let resumeAfter = false;   // the picture was playing when a word was clicked: it goes on when the card is closed
  const closeCard = () => { dict.hidden = true; box.querySelectorAll('span.hit').forEach((x) => x.classList.remove('hit')); if (resumeAfter) { resumeAfter = false; v.play(); } };
  // The word under the click: the dictionary segments the sentence and answers with the word that contains the clicked
  // character (clicking 幹 of 新幹線 gives 新幹線), its dictionary form when it is inflected, every entry for it and the pitch accent.
  const showWord = async (idx, span) => {
    const sentence = box._text;
    try {
      const lk = await call('dictionary_lookup', { text: sentence, charIdx: idx, ...(span ? { start: span[0], end: span[1] } : {}) });
      box.querySelectorAll('span[data-i]').forEach((x) => x.classList.toggle('hit', !!lk.token && +x.dataset.i >= lk.token.start && +x.dataset.i < lk.token.end));
      dict.hidden = false;
      const dl = lk.installed && !lk.outdated ? await call('dict_langs_get').catch(() => null) : null;
      const chosen = dl?.selected?.[0] || 'eng';
      const used = [...new Set((lk.entries || []).flatMap((e) => e.senses.map((x) => x.lang)))];
      dict.innerHTML = `<button class="x" id="dclose" title="Fermer">✕</button>${renderLookup(lk, { language: lk.entries?.length ? chosen : '', note: lk.entries?.length ? langNote(used, chosen) : '' })}
        ${dl && dl.available.length > 1 ? `<div class="row dlangrow">${dictLanguagePicker(dl.available, dl.selected, { compact: true })}</div>` : ''}<div id="analysis"></div>`;
      document.getElementById('dclose').onclick = closeCard;
      const go = document.getElementById('dgo'); if (go) go.onclick = () => document.querySelector('nav button[data-view=settings]').click();
      const up = document.getElementById('dupdate');
      if (up) up.onclick = async () => {
        const m = document.getElementById('dupmsg'); up.disabled = true;
        try { m.textContent = 'Téléchargement…'; await call('dict_check'); await call('dict_install'); showWord(idx, span); } catch (e) { m.textContent = String(e); up.disabled = false; }
      };
      dict.querySelectorAll('.alt').forEach((b) => (b.onclick = () => showWord(idx, [+b.dataset.start, +b.dataset.end])));
      const dlang = document.getElementById('dlang');
      if (dlang) dlang.onchange = async (ev2) => { await call('dict_langs_set', { langs: [ev2.target.value] }); showWord(idx, span); };   // same word, other language
      const an = document.getElementById('analysis');
      if (lk.installed && !lk.outdated) call('sentence_analysis', { text: sentence, charIdx: idx }).then((a) => {
        an.innerHTML = `<hr><div class="dim">Phrase analysée <span class="badge">Bêta</span></div><div class="sent">${a.tokens.map((t, i) => `<span class="tok ${i === a.clicked_token ? 'hit' : ''}" title="${esc(t.pos)}${t.gloss ? ' — ' + esc(t.gloss) : ''}">${t.reading && t.surface !== t.reading ? `<ruby>${esc(t.surface)}<rt>${esc(t.reading)}</rt></ruby>` : esc(t.surface)}</span>`).join('')}</div>
          ${a.points.length ? `<ul>${a.points.map((p) => `<li><strong>${esc(p.pattern)}</strong> (N${p.jlpt}) — ${esc(p.meaning_fr)}</li>`).join('')}</ul>` : ''}
          ${a.estimated_jlpt ? `<div class="dim">Niveau estimé de la structure : N${a.estimated_jlpt}</div>` : ''}<div class="dim">Analyse approximative — utilise le dictionnaire et des règles, pas un analyseur morphologique complet.</div>`;
      }).catch((er) => { an.innerHTML = isLocked(er) ? `<hr>${lockedBox('Analyse grammaticale de la phrase (bêta)')}` : ''; wireLocked(); });
      dict.querySelectorAll('[data-save]').forEach((sv) => (sv.onclick = async () => {
        const r = lk.entries[+sv.dataset.save], glosses = r.senses.flatMap((x) => x.glosses);
        await call('flashcard_add', { card: { word: r.expression, reading: r.reading, meaning: glosses.slice(0, 3).join('; '), sentence, timestamp_secs: v.currentTime, series: series || '', jlpt: meta?.jlpt?.level ? +String(meta.jlpt.level).replace(/\D/g, '') || null : null } });
        sv.textContent = '✓'; sv.disabled = true; sv.title = 'Mot sauvegardé';
      }));
    } catch (e) { dict.hidden = false; dict.textContent = e; }
  };
  box.addEventListener('click', async (ev) => {
    const s = ev.target.closest('span[data-i]'); if (!s) return;
    if (!v.paused) { resumeAfter = true; v.pause(); }
    showWord(+s.dataset.i, null);
  });
  // The text of a subtitle track, whatever it is: a file of the video's folder, a downloaded address, or text already in hand.
  const textOf = async (it) => it.text != null ? it.text : it.local ? (await call('local_subtitle_read', it.local)).text : (await call('subtitle_text', { url: it.url })).text;
  const paintSync = () => {
    const sv = document.getElementById('sdv'); if (sv) sv.textContent = formatOffset(manual);
    const m = document.getElementById('syncmsg'); if (m && !m.dataset.keep) m.textContent = sync ? describeSync(sync) : '';
  };
  // every new subtitle file starts from its own timing: the offsets of the previous one do not carry over
  let onCues = () => {};   // the transcript redraws itself when the lines change (page player only)
  const setCues = (list, source) => { rawCues = list; sync = null; manual = 0; subSource = source; cues = list; box._key = null; if (viaMpv) v.subDelay(0); paintSync(); onCues(); };
  const reshift = () => { cues = shiftCues(rawCues, sync, manual); box._key = null; onCues(); };
  const nudge = (step) => { manual = step === 0 ? 0 : stepOffset(manual, step); if (step === 0) sync = null; if (viaMpv) v.subDelay(manual); if (!mpvMode) reshift(); const m = document.getElementById('syncmsg'); if (m) delete m.dataset.keep; paintSync(); };
  document.getElementById('sdm').onclick = () => nudge(-0.1); document.getElementById('sdp').onclick = () => nudge(0.1); document.getElementById('sdr').onclick = () => nudge(0);
  const rs = document.getElementById('resync');
  if (rs) rs.onclick = async () => {
    const m = document.getElementById('syncmsg');
    if (!subSource || !rawCues.length) { m.textContent = 'Choisissez d’abord des sous-titres japonais.'; return; }
    rs.disabled = true; m.dataset.keep = '1'; m.textContent = 'Analyse de l’audio… (de quelques secondes à une minute)';
    try {
      const r = await call('subtitle_resync', { video: local.path, text: await textOf(subSource) });
      sync = r; manual = 0; reshift(); delete m.dataset.keep; paintSync();
    } catch (e) { m.textContent = String(e); }   // ffmpeg missing, no match…: said plainly, nothing was moved
    rs.disabled = false;
  };
  const load = async () => {
    // the empty option means "none" (`+''` is 0, which would silently pick the first track)
    const pick = (list, id) => { const v = document.getElementById(id).value; return v === '' ? undefined : list[+v]; };
    const j = pick(jp, 'js'), o = pick(other, 'os');
    if (!j) { setCues([], null); return; }
    try {
      if (j.local || o?.local) {   // files from the video's folder: read by the shell, parsed by the command layer
        const [text, secondaryText] = await Promise.all([textOf(j), o ? textOf(o) : null]);
        setCues(await call('subtitles_parse', { text, ...(secondaryText != null ? { secondaryText } : {}) }), j);
      } else setCues(await call('subtitles_load', { url: j.url, secondaryUrl: o ? o.url : null }), j);
    } catch (e) { box.textContent = e; }
  };
  document.getElementById('js').onchange = load; document.getElementById('os').onchange = load;
  document.getElementById('file').onclick = () => document.getElementById('localsub').click();
  document.getElementById('localsub').onchange = async (e) => {
    const f = e.target.files[0]; if (!f) return;
    const text = await f.text();
    setCues(await call('subtitles_parse', { text }).catch(() => []), { text });
  };
  // a file added from an address or from disk becomes a track of the player, then the selected one
  const mpvAddExternal = async (it, role) => {
    const before = new Set(v.state.tracks.sub.map((t) => t.id)), prev = v.state.sid;
    if (it.local) it = { text: await textOf(it), format: it.format || 'srt', name: it.name };
    await (it.text != null ? call('mpv_control', { action: 'subtitle_add', args: { text: it.text, format: it.format, title: it.name } }) : v.addSubtitle(it.url, it.format || 'srt', it.addon_id || 'sous-titres'));
    const t = await waitFor(() => v.state.tracks.sub.find((x) => !before.has(x.id)), 4000);
    if (role === 'secondary' && t) { await v.setTrack('secondary-sid', t.id); if (prev != null) await v.setTrack('sid', prev); }
  };
  // ---- online subtitle providers: searched only when the button is pressed
  const subBtn = document.getElementById('subonline');
  const addOnline = async (it, role) => {
    if (mpvMode) return mpvAddExternal(it, role);
    // page player: the file joins the Japanese list and is loaded like any other
    jp.push(it);
    if (embedded) { embeddedPick(jp.length - 1); return; }
    const js = document.getElementById('js');
    js.insertAdjacentHTML('beforeend', `<option value="${jp.length - 1}">${esc(it.addon_id)} — ${esc(it.name)}</option>`);
    js.value = String(jp.length - 1); load();
  };
  if (subBtn) subBtn.onclick = async () => {
    const dr = document.getElementById('drawer'); if (dr) dr.hidden = false;
    const panel = document.getElementById('subpanel');
    panel.hidden = false; panel.innerHTML = '<span class="dim">Recherche sur jimaku.cc et subtitles.ajatt.top…</span>';
    try {
      // a library file that was matched with AniList: its titles come from the catalogue, only now that the button was pressed
      const media = meta || await call('catalog_media', { id: local.anilistId });
      if (!media) throw 'Cette vidéo n’est pas associée à un titre du catalogue.';
      const r = await call('subtitle_sources_search', { anilistId: media.id, episode: localEpisode, titles: { romaji: media.title_romaji, english: media.title_english || null, native: media.title_native || null } });
      panel.innerHTML = renderSubtitleResults(r);
      panel.querySelectorAll('[data-use]').forEach((b) => (b.onclick = async () => { b.disabled = true; b.textContent = '…'; try { await addOnline(r.items[+b.dataset.use], 'primary'); b.textContent = 'Ajouté ✓'; } catch (e) { b.disabled = false; b.textContent = 'Utiliser'; panel.insertAdjacentHTML('beforeend', `<p class="err">${esc(e)}</p>`); } }));
    } catch (e) { panel.innerHTML = `<span class="err">${esc(e)}</span>`; }
  };

  // No Japanese subtitles with this video: say so, and offer the way to get some (nothing is searched until the button is pressed).
  const jpHint = () => {
    const h = document.getElementById('jphint'); if (!h) return;
    h.hidden = false;
    h.innerHTML = `<strong>Pas de sous-titres japonais avec cette vidéo.</strong>
      <span class="dim">${meta?.id || local.anilistId ? 'Cherche-les en ligne (Jimaku, miroir ajatt) : ils s’ajoutent à la vidéo, cliquables.' : 'Ajoute un fichier .srt / .ass avec « Sous-titres locaux… ».'}
      Les versions « sans sous-titres incrustés » de la liste des sources s’y prêtent le mieux.</span>
      ${meta?.id || local.anilistId ? '<div class="row" style="margin-top:8px"><button id="jphintgo">Chercher des sous-titres japonais</button></div>' : ''}`;
    const go = document.getElementById('jphintgo'); if (go) go.onclick = () => { h.hidden = true; subBtn.click(); };
  };
  // Embedded player: the selectors offer libmpv's own tracks (inside the file) and the files the page knows (folder, online); a chosen
  // file is drawn by the page (clickable, transcript), a chosen track by libmpv's text of the current line.
  function embeddedTracks() {
    const js = document.getElementById('js'), os = document.getElementById('os');
    const opt = (val, label, sel) => `<option value="${val}"${sel ? ' selected' : ''}>${esc(label)}</option>`;
    let pageJp = '', pageOs = '';   // the page-loaded file currently chosen in each selector ('' = none)
    const fill = () => {
      const t = v.state.tracks.sub, mine = t.filter((x) => isJapanese(x.lang)), rest = t.filter((x) => !isJapanese(x.lang));
      const fileLabel = (x) => (x.local ? `📄 ${x.name}` : `⬇ ${x.addon_id}${x.name ? ' — ' + x.name : ''}`);
      js.innerHTML = '<option value="">Sous-titres JP</option>' + mine.map((x) => opt(`t:${x.id}`, x.label, !pageJp && x.id === v.state.sid)).join('') + jp.map((x, i) => opt(`f:${i}`, fileLabel(x), pageJp === `f:${i}`)).join('');
      os.innerHTML = '<option value="">2ᵉ langue</option>' + rest.map((x) => opt(`t:${x.id}`, x.label, !pageOs && x.id === v.state.sid2)).join('') + other.map((x, i) => opt(`f:${i}`, x.local ? `📄 ${x.name}` : `⬇ ${x.lang} (${x.addon_id})`, pageOs === `f:${i}`)).join('');
    };
    v.addEventListener('tracks', fill); fill();
    // `load()` reads the selectors by file index: this keeps that contract (the page file is chosen by its index) next to the track ids
    const pick = (list, val) => (val.startsWith('f:') ? list[+val.slice(2)] : undefined);
    const choose = (kind, list) => async (ev) => {
      const val = ev.target.value;
      if (kind === 'sid') pageJp = val.startsWith('f:') ? val : ''; else pageOs = val.startsWith('f:') ? val : '';
      try {
        if (val.startsWith('t:')) await v.setTrack(kind, +val.slice(2)); else await v.setTrack(kind, null);
        const j = pick(jp, pageJp), o = pick(other, pageOs);
        if (!j) { setCues([], null); return; }
        if (j.local || o?.local) {
          const [text, secondaryText] = await Promise.all([textOf(j), o ? textOf(o) : null]);
          setCues(await call('subtitles_parse', { text, ...(secondaryText != null ? { secondaryText } : {}) }), j);
        } else setCues(await call('subtitles_load', { url: j.url, secondaryUrl: o ? o.url : null }), j);
      } catch (e) { box.textContent = String(e); }
    };
    js.onchange = choose('sid', jp); os.onchange = choose('secondary-sid', other);
    // `load()` (neighbour files, online results) addresses the selectors by file index: route it through the same code
    embeddedPick = (i) => { pageJp = `f:${i}`; fill(); js.value = pageJp; js.dispatchEvent(new Event('change')); };
  }
  let embeddedPick = null;
  if (mpvMode) {
    // The tracks (embedded and external) are mpv's; the selectors reflect them and send choices back.
    setTimeout(() => { if (mpvOpen && !v.state.tracks.sub.some((x) => isJapanese(x.lang))) jpHint(); }, 4000);
    const js = document.getElementById('js'), os = document.getElementById('os');
    const urlJp = jp, urlOther = other;
    const fill = () => {
      const t = v.state.tracks.sub;
      const mine = t.filter((x) => isJapanese(x.lang)), rest = t.filter((x) => !isJapanese(x.lang));
      const opt = (val, label, sel) => `<option value="${val}"${sel ? ' selected' : ''}>${esc(label)}</option>`;
      js.innerHTML = '<option value="">Sous-titres JP</option>' + mine.map((x) => opt(`t:${x.id}`, x.label, x.id === v.state.sid)).join('') +
        // a Japanese track the page may add, when the file has none of its own
        urlJp.map((x, i) => opt(`u:${i}`, x.local ? `📄 ${x.name}` : `⬇ ${x.addon_id}${x.name ? ' — ' + x.name : ' #' + (i + 1)}`, false)).join('');
      // the current track is Japanese or not: the right selector shows it
      os.innerHTML = '<option value="">2ᵉ langue</option>' + rest.map((x) => opt(`t:${x.id}`, x.label, x.id === v.state.sid2)).join('') +
        urlOther.map((x, i) => opt(`u:${i}`, x.local ? `📄 ${x.name}` : `⬇ ${x.lang} (${x.addon_id})`, false)).join('');
      if (v.state.sid != null && !mine.some((x) => x.id === v.state.sid) && rest.some((x) => x.id === v.state.sid)) js.insertAdjacentHTML('beforeend', opt(`t:${v.state.sid}`, rest.find((x) => x.id === v.state.sid).label, true));
    };
    v.addEventListener('tracks', fill); fill();
    const choose = (kind, list) => async (ev) => {
      const val = ev.target.value;
      try {
        if (val === '') await v.setTrack(kind, null);
        else if (val.startsWith('t:')) await v.setTrack(kind, +val.slice(2));
        else await mpvAddExternal(list[+val.slice(2)], kind === 'sid' ? 'primary' : 'secondary');
      } catch (e) { document.getElementById('mpverr').textContent = String(e); }
    };
    js.onchange = choose('sid', urlJp); os.onchange = choose('secondary-sid', urlOther);
    document.getElementById('localsub').onchange = async (e) => {
      const f = e.target.files[0]; if (!f) return;
      const ext = (f.name.split('.').pop() || 'srt').toLowerCase();
      try { await mpvAddExternal({ text: await f.text(), format: ['srt', 'ass', 'ssa', 'vtt'].includes(ext) ? ext : 'srt', name: f.name }, 'primary'); } catch (er) { document.getElementById('mpverr').textContent = String(er); }
    };
    // small remote: the mpv window has its own controls, these are for the keyboard-less moment
    const pp = document.getElementById('mpvpp'); pp.onclick = () => (v.paused ? v.play() : v.pause());
    document.getElementById('mpvm10').onclick = () => call('mpv_control', { action: 'seek', args: { seconds: -10, absolute: false } });
    document.getElementById('mpvp10').onclick = () => call('mpv_control', { action: 'seek', args: { seconds: 10, absolute: false } });
    const clock = document.getElementById('mpvtime');
    const fmt = (t) => `${Math.floor(t / 60)}:${String(Math.floor(t % 60)).padStart(2, '0')}`;
    v.addEventListener('timeupdate', () => { clock.textContent = `${fmt(v.currentTime)} / ${fmt(v.duration || 0)}`; });
    v.addEventListener('error', (m) => { document.getElementById('mpverr').textContent = String(m); });
    v.addEventListener('closed', () => { mpvOpen = false; document.getElementById('mpverr').textContent = 'Fenêtre mpv fermée.'; });
    return;
  }
  if (embedded) embeddedTracks();
  if (jp.length) { if (embedded) embeddedPick(0); else { document.getElementById('js').value = '0'; load(); } } else jpHint();   // Japanese subtitles on from the start
  pageControls();
  if (!embedded) v.play().catch(() => {});   // libmpv starts playing by itself
  // ---- controls of the in-app player
  function pageControls() {
    const $ = (id) => document.getElementById(id);
    const stage = $('stage'), pp = $('pp'), seek = $('seek'), clock = $('clock'), drawer = $('drawer');
    // ---- transcript beside the picture, and line-by-line navigation
    const tlist = $('tlist'), tsearch = $('tsearch'), panel = $('transcript');
    let activeN = -2;
    const drawTranscript = () => { tlist.innerHTML = renderTranscript(cues, tsearch.value); $('tcount').textContent = cues.length ? `${cues.length} répliques` : ''; activeN = -2; markActive(); };
    const markActive = () => {
      const n = cueIndexAt(cues, v.currentTime);
      if (n === activeN) return; activeN = n;
      tlist.querySelectorAll('.tline.on').forEach((x) => x.classList.remove('on'));
      const row = tlist.querySelector(`.tline[data-n="${n}"]`);
      if (row) { row.classList.add('on'); if (!tsearch.value) row.scrollIntoView({ block: 'nearest' }); }
    };
    onCues = drawTranscript; drawTranscript();
    v.addEventListener('timeupdate', markActive); v.addEventListener('seeked', markActive);
    tsearch.oninput = drawTranscript;
    tlist.addEventListener('click', (ev) => { const r = ev.target.closest('.tline'); if (r) { v.currentTime = +r.dataset.t; v.play().catch(() => {}); } });
    const goTo = (t) => { if (t != null) { v.currentTime = t; v.play().catch(() => {}); } };
    $('prevl').onclick = () => goTo(prevStart(cues, v.currentTime));
    $('repl').onclick = () => goTo(replayStart(cues, v.currentTime));
    $('nextl').onclick = () => goTo(nextStart(cues, v.currentTime));
    $('tt').onclick = () => { panel.hidden = !panel.hidden; $('tt').setAttribute('aria-pressed', String(!panel.hidden)); };
    const fmt = (t) => { t = Math.max(0, Math.floor(t || 0)); const h = Math.floor(t / 3600), m = Math.floor((t % 3600) / 60), sec = t % 60; return `${h ? h + ':' + String(m).padStart(2, '0') : m}:${String(sec).padStart(2, '0')}`; };
    const paintPlay = () => { pp.textContent = v.paused ? '▶' : '⏸'; };
    v.addEventListener('play', paintPlay); v.addEventListener('pause', paintPlay); paintPlay();
    pp.onclick = () => (v.paused ? v.play() : v.pause());
    (embedded ? $('vframe') : v).addEventListener('click', () => pp.click());
    $('m10').onclick = () => { v.currentTime = Math.max(0, v.currentTime - 10); };
    $('p10').onclick = () => { v.currentTime = Math.min(v.duration || Infinity, v.currentTime + 10); };
    const progress = () => {
      const d = v.duration; if (!d || !isFinite(d)) { clock.textContent = `${fmt(v.currentTime)}`; return; }
      const f = v.currentTime / d; seek.value = String(Math.round(f * 1000)); seek.style.setProperty('--p', `${f * 100}%`);
      clock.textContent = `${fmt(v.currentTime)} / ${fmt(d)}`;
    };
    v.addEventListener('timeupdate', progress); v.addEventListener('loadedmetadata', progress); v.addEventListener('durationchange', progress);
    seek.oninput = () => { if (v.duration) { v.currentTime = (seek.value / 1000) * v.duration; progress(); } };
    $('vol').oninput = (e) => { v.volume = +e.target.value; };
    $('fs').onclick = () => (document.fullscreenElement ? document.exitFullscreen() : stage.requestFullscreen && stage.requestFullscreen());
    $('cc').onclick = () => { drawer.hidden = !drawer.hidden; };
    // the interface fades out while the picture plays and nobody touches the mouse
    // the subtitle sits just above the controls, whatever their height (they wrap onto two rows when the stage is narrow)
    const controlsBar = $('controls');
    if (controlsBar && window.ResizeObserver) new ResizeObserver(() => stage.style.setProperty('--controls-h', controlsBar.offsetHeight + 'px')).observe(controlsBar);
    let idle;
    const wake = () => { stage.classList.remove('idle'); clearTimeout(idle); idle = setTimeout(() => { if (!v.paused && drawer.hidden && dict.hidden) stage.classList.add('idle'); }, 2800); };
    stage.addEventListener('mousemove', wake); stage.addEventListener('pointerdown', wake); v.addEventListener('pause', wake); v.addEventListener('play', wake); wake();
    const onKey = (e) => {
      if (!document.body.contains(embedded ? $('vframe') : v)) return document.removeEventListener('keydown', onKey);
      if (['INPUT', 'SELECT', 'TEXTAREA'].includes(e.target.tagName) && e.target.type !== 'range') return;
      const k = e.key;
      if (k === ' ') { e.preventDefault(); pp.click(); }
      else if (k === 'ArrowLeft') v.currentTime = Math.max(0, v.currentTime - (e.shiftKey ? 10 : 5));
      else if (k === 'ArrowRight') v.currentTime += e.shiftKey ? 10 : 5;
      else if (k === 'f' || k === 'F') $('fs').click();
      else if (k === 'c' || k === 'C') $('cc').click();
      else if (k === 'a' || k === 'A') $('prevl').click();
      else if (k === 's' || k === 'S') $('repl').click();
      else if (k === 'd' || k === 'D') $('nextl').click();
      else if (k === 't' || k === 'T') $('tt').click();
      else if (k === 'z' || k === 'Z') $('sdm').click();
      else if (k === 'x' || k === 'X') $('sdp').click();
      else if (k === 'Escape' && !dict.hidden) $('dclose')?.click();
      wake();
    };
    document.addEventListener('keydown', onKey);
    // a format the page cannot decode: say so and offer the way out instead of a black rectangle
    let fallbackShown = false;
    // The webview cannot show this video: libmpv decodes it and the picture comes back into this very page, subtitles and all.
    const switchToEmbedded = async () => {
      const r = $('stage').getBoundingClientRect();
      const res = await openEmbedded(local.path || src, heading, frameSize(r.width, r.height));
      if (res && typeof res === 'object' && res.frame_url) { player(src, subs, meta, { ...local, embedded: true, frameUrl: res.frame_url }); return true; }
      return res;   // null: libmpv is absent; a string: why it failed
    };
    const showFallback = async (title, detail) => {
      if (fallbackShown) return; fallbackShown = true;
      v.pause();   // the soundtrack must not go on under a black rectangle
      const fb = $('fallback');
      if (await mpvReady()) {
        fb.hidden = false;
        fb.innerHTML = `<strong style="font-size:20px">${esc(title)}</strong><span class="dim">${esc(detail)}</span><span class="dim">Bascule vers le lecteur compatible (libmpv)…</span>`;
        const r = await switchToEmbedded();
        if (r === true) return;
        fb.innerHTML = `<strong style="font-size:20px">${esc(title)}</strong><span class="dim">${esc(detail)}</span><span class="err">${esc(r || 'libmpv n’a pas pu ouvrir cette vidéo.')}</span>
          <div class="row" style="justify-content:center;margin:6px 0 0"><button id="fbmpv">Ouvrir dans mpv (fenêtre séparée)</button><button id="fbback">Choisir une autre source</button></div><span id="fberr" class="err"></span>`;
        $('fbback').onclick = () => $('back').click();
        $('fbmpv').onclick = async () => {
          const o = await openInMpv(local.path || src, heading);
          if (o === true) player(src, subs, meta, { ...local, mpv: true }); else $('fberr').textContent = String(o || 'mpv indisponible');
        };
        return;
      }
      fb.hidden = false;
      fb.innerHTML = `<strong style="font-size:20px">${esc(title)}</strong><span class="dim">${esc(detail)}</span>
        <div class="row" style="justify-content:center;margin:6px 0 0"><button id="fbback">Choisir une autre source</button></div>
        <span class="dim">libmpv est introuvable : les versions H.264 / AAC (x264) 8 bits se lisent dans le lecteur intégré ; le HEVC dépend de votre carte graphique et des extensions vidéo de Windows.</span>`;
      $('fbback').onclick = () => $('back').click();
    };
    if (embedded) {
      v.addEventListener('error', (m) => { const fb = $('fallback'); fb.hidden = false; fb.innerHTML = `<strong style="font-size:20px">Cette vidéo n’a pas pu être lue.</strong><span class="err">${esc(String(m))}</span><div class="row" style="justify-content:center"><button id="fbback">Choisir une autre source</button></div>`; $('fbback').onclick = () => $('back').click(); });
      v.addEventListener('closed', () => { mpvOpen = false; });
      // the picture follows the size of its area (window, full screen)
      let resizing;
      new ResizeObserver(() => { clearTimeout(resizing); resizing = setTimeout(() => { const r = $('stage').getBoundingClientRect(), f = frameSize(r.width, r.height); v.resize(f.width, f.height); }, 150); }).observe($('stage'));
      v.addEventListener('ended', () => { /* keep-open: the last picture stays */ });
    } else {
      v.addEventListener('error', () => {
        const code = v.error && v.error.code;
        showFallback('Cette vidéo ne peut pas être lue dans le lecteur intégré.', code === 3 || code === 4 ? 'Son format (codec vidéo ou audio, souvent HEVC ou audio DTS) n’est pas pris en charge ici.' : ((v.error && v.error.message) || 'Erreur de lecture.'));
      });
      // The worse case raises no error at all: the sound plays, the picture stays black (video codec the webview cannot decode).
      const checkPicture = () => { if (pictureMissing(snapshot(v))) showFallback('L’image de cette vidéo ne peut pas être affichée ici.', missingPictureMessage()); };
      v.addEventListener('loadedmetadata', checkPicture);
      v.addEventListener('timeupdate', checkPicture);
    }
    $('back').addEventListener('click', () => { if (document.fullscreenElement) document.exitFullscreen(); });
  }
}

const waitFor = async (f, ms) => { const end = Date.now() + ms; for (;;) { const r = f(); if (r || Date.now() > end) return r; await new Promise((ok) => setTimeout(ok, 100)); } };


// ---------- Flashcards : sauvegarde gratuite + Anki (Supporter) ----------
const download = (name, text, type) => {
  const a = document.createElement('a');
  a.href = URL.createObjectURL(new Blob([text], { type: `${type};charset=utf-8` })); a.download = name; a.click();
};
async function flashcards() {
  const cards = await call('flashcards_list');
  $view.innerHTML = `<h1>Flashcards</h1>
    <div class="panel"><strong>Vos données</strong> <span class="pill">gratuit</span>
      <p class="dim">Sauvegardez et restaurez vos flashcards à tout moment, avec ou sans licence.</p>
      <div class="row"><button id="bcsv">Sauvegarder (CSV)</button><button id="bjson">Sauvegarder (JSON)</button>
        <button id="restore">Restaurer une sauvegarde…</button><input id="restf" type="file" accept=".csv,.json" hidden><span id="bmsg"></span></div></div>
    <div class="panel"><strong>Anki</strong> <span class="badge">Supporter</span>
      <div class="row" style="margin-top:8px"><input id="deck" placeholder="Deck Anki" value="Immersion">
        <button id="exp">Exporter vers Anki (CSV, tags avancés)</button><button id="imp">Importer un CSV Anki…</button><input id="impf" type="file" accept=".csv" hidden>
        <span class="dim">Export APKG avec médias : prévu plus tard.</span></div><div id="alock"></div><span id="amsg"></span></div>
    ${cards.length ? `<table><tr><th>Mot</th><th>Lecture</th><th>Sens</th><th>Série</th></tr>${cards.map((c) => `<tr><td>${esc(c.word)}</td><td>${esc(c.reading)}</td><td>${esc(c.meaning)}</td><td>${esc(c.series)}</td></tr>`).join('')}</table>`
      : '<div class="empty">Aucune carte. Cliquez un mot dans les sous-titres pour le sauvegarder.</div>'}`;
  const say = (id, m) => (document.getElementById(id).textContent = m);
  document.getElementById('bcsv').onclick = async () => { const r = await call('backup_export', { format: 'csv' }); download(r.filename, r.content, 'text/csv'); say('bmsg', `${r.count} carte(s) sauvegardée(s).`); };
  document.getElementById('bjson').onclick = async () => { const r = await call('backup_export', { format: 'json' }); download(r.filename, r.content, 'application/json'); say('bmsg', `${r.count} carte(s) sauvegardée(s).`); };
  document.getElementById('restore').onclick = () => document.getElementById('restf').click();
  document.getElementById('restf').onchange = async (e) => {
    try { const r = await call('backup_import', { text: await e.target.files[0].text() }); say('bmsg', `${r.added} restaurée(s), ${r.skipped} déjà présente(s).`); flashcards(); }
    catch (er) { say('bmsg', er); }
  };
  const fail = (e) => {
    if (isLocked(e)) { document.getElementById('alock').innerHTML = lockedBox('Export / import Anki avancés'); wireLocked(); }
    else say('amsg', e);
  };
  document.getElementById('exp').onclick = async () => {
    try { download('immersion-anki.csv', await call('anki_export', { deck: val('deck') }), 'text/csv'); say('amsg', 'Export prêt.'); } catch (e) { fail(e); }
  };
  document.getElementById('imp').onclick = () => document.getElementById('impf').click();
  document.getElementById('impf').onchange = async (e) => {
    try { const r = await call('anki_import', { text: await e.target.files[0].text() }); say('amsg', `${r.added} ajoutée(s), ${r.duplicates_skipped} doublon(s) ignoré(s).`); flashcards(); }
    catch (er) { fail(er); }
  };
}

// ---------- Statistiques ----------
async function stats(days = 7) {
  const s = await call('stats_summary', { days });
  const t = s.totals, h = (sec) => `${Math.floor(sec / 3600)} h ${Math.floor((sec % 3600) / 60)} min`;
  let detail;
  if (s.locked) detail = lockedBox('Graphe temporel et progression par série');
  else {
    const d = s.detailed, max = Math.max(60, ...d.days.map((x) => x.seconds_watched)), w = 600 / d.days.length;
    detail = `<div class="row">${[7, 30, 90].map((n) => `<button data-d="${n}" ${n === days ? 'class="active"' : ''}>${n} jours</button>`).join('')}</div>
      <svg class="chart" viewBox="0 0 600 140" width="100%" role="img" aria-label="Minutes regardées par jour">
      ${d.days.map((x, i) => { const hh = (x.seconds_watched / max) * 110; return `<rect x="${i * w + 1}" y="${120 - hh}" width="${Math.max(1, w - 2)}" height="${hh}"><title>${x.date} : ${Math.round(x.seconds_watched / 60)} min, ${x.words_saved} mots</title></rect>`; }).join('')}
      <text x="0" y="136">${d.days[0].date}</text><text x="540" y="136">${d.days[d.days.length - 1].date}</text></svg>
      <h2>Séries en cours</h2>${d.in_progress.length ? `<ul>${d.in_progress.map((p) => `<li>${esc(p.series)} — ${p.episodes_seen}${p.total_episodes ? ' / ' + p.total_episodes : ''} épisodes</li>`).join('')}</ul>` : '<p class="dim">Aucune.</p>'}`;
  }
  $view.innerHTML = `<h1>Statistiques</h1>
    <div class="grid" style="grid-template-columns:repeat(auto-fill,minmax(180px,1fr))">
      <div class="panel"><div class="dim">Temps regardé</div><strong>${h(t.seconds_watched)}</strong></div>
      <div class="panel"><div class="dim">Mots sauvegardés</div><strong>${t.words_saved}</strong></div>
      <div class="panel"><div class="dim">Épisodes</div><strong>${t.episodes_watched}</strong></div>
      <div class="panel"><div class="dim">Séries commencées / terminées</div><strong>${t.series_started} / ${t.series_completed}</strong></div></div>${detail}`;
  wireLocked();
  document.querySelectorAll('[data-d]').forEach((b) => (b.onclick = () => stats(+b.dataset.d)));
  goalsSection();
}

const KIND = { minutes_watched: 'Minutes regardées', episodes_watched: 'Épisodes regardés', words_saved: 'Mots sauvegardés' };
const PERIOD = { daily: 'par jour', weekly: 'par semaine', monthly: 'par mois' };
async function goalsSection() {
  const g = await call('goals_progress');
  const box = document.createElement('div'); box.id = 'goals'; $view.appendChild(box);
  if (g.locked) { box.innerHTML = '<h2>Objectifs</h2>' + lockedBox('Objectifs d’immersion et projection'); wireLocked(); return; }
  const proj = (p) => ({ achieved: 'Objectif atteint.', not_started: 'Pas encore commencé.' }[p.state]
    || (p.state === 'on_track' ? `À ce rythme, vous atteignez l’objectif le ${new Date(p.date).toLocaleDateString('fr-FR')}.` : `En retard de ${p.missing} à ce rythme.`));
  box.innerHTML = `<h2>Objectifs</h2>${g.goals.map((x) => `<div class="panel"><strong>${KIND[x.goal.kind]}</strong> ${PERIOD[x.goal.period]} — ${x.current} / ${x.goal.target} ${esc(x.unit)}
      <div class="bar"><div style="width:${Math.round(x.fraction * 100)}%"></div></div>
      <div class="dim">${esc(proj(x.projection))} Série : ${x.streak} période${x.streak > 1 ? 's' : ''}.</div>
      ${x.notice ? `<div class="notice">${esc(x.notice)}</div>` : ''}
      <button data-clear="${x.goal.kind}">Retirer</button></div>`).join('') || '<p class="dim">Aucun objectif. Fixez-en un ci-dessous.</p>'}
    <div class="row"><select id="gk">${Object.entries(KIND).map(([k, v]) => `<option value="${k}">${v}</option>`).join('')}</select>
      <select id="gp">${Object.entries(PERIOD).map(([k, v]) => `<option value="${k}">${v}</option>`).join('')}</select>
      <input id="gt" type="number" min="1" value="30" style="width:90px"><button id="gset">Fixer l’objectif</button></div><p id="gmsg" class="err"></p>`;
  document.getElementById('gset').onclick = async () => {
    try { await call('goal_set', { kind: val('gk'), period: val('gp'), target: +val('gt') }); stats(); } catch (e) { document.getElementById('gmsg').textContent = e; }
  };
  box.querySelectorAll('[data-clear]').forEach((b) => (b.onclick = async () => { await call('goal_clear', { kind: b.dataset.clear }); stats(); }));
}

// ---------- Dictionnaire (installation en un clic, gratuit) ----------
async function dictionaryPanel(target) {
  const d = await call('dict_status');
  target.innerHTML = `<h2>Dictionnaire japonais</h2>
    ${d.installed ? `<div class="panel">Installé — version ${esc(d.installed.version)} (${d.installed.entries || '?'} entrées${(d.installed.format || 1) >= 2 ? (d.installed.pitch ? ', avec accents de hauteur' : ', sans accents de hauteur') : ''}). Fonctionne hors ligne.
        ${(d.installed.format || 1) < 2 ? '<div class="hint"><strong>Ancienne version du dictionnaire.</strong> Elle n’a qu’une définition par mot, ni courbes de hauteur, ni détection des mots composés. Cliquez sur « Vérifier les mises à jour » puis « Mettre à jour » : le téléchargement ne se fait que sur votre clic.</div>' : ''}
        <div class="row" style="margin-top:8px" id="dlangbox"></div>
        <div class="row" style="margin-top:8px"><button id="dcheck">Vérifier les mises à jour</button><span id="dmsg" class="dim"></span></div></div>`
      : `<div class="panel">Aucun dictionnaire installé. Dictionnaire japonais multilingue (anglais, français, allemand, russe, espagnol…) basé sur JMdict (licence CC BY-SA).
        Téléchargement unique, depuis le serveur du projet, uniquement si vous cliquez.
        <div class="row" style="margin-top:8px"><button id="dget">Télécharger</button><button id="dcustom">Importer un dictionnaire personnalisé…</button><span id="dmsg" class="dim"></span></div></div>`}
    <p class="dim">${esc(d.attribution)}</p>`;
  const msg = (t, cls = 'dim') => { const m = document.getElementById('dmsg'); m.className = cls; m.textContent = t; };
  const lbox = document.getElementById('dlangbox');
  if (lbox) call('dict_langs_get').then((l) => {
    lbox.innerHTML = dictLanguagePicker(l.available, l.selected);
    document.getElementById('dlang').onchange = async (ev) => { await call('dict_langs_set', { langs: [ev.target.value] }); };
  }).catch(() => {});
  const get = document.getElementById('dget');
  if (get) get.onclick = async () => {
    try {
      msg('Interrogation du serveur…');
      const c = await call('dict_check');
      msg(`Téléchargement de ${(c.manifest.size_bytes / 1e6).toFixed(0)} Mo…`);
      await call('dict_install'); dictionaryPanel(target);
    } catch (e) { msg(String(e), 'err'); }
  };
  const cust = document.getElementById('dcustom'); if (cust) cust.onclick = async () => { try { if (await call('dictionary_import')) dictionaryPanel(target); } catch (e) { msg(e, 'err'); } };
  const chk = document.getElementById('dcheck');
  if (chk) chk.onclick = async () => {
    try {
      const c = await call('dict_check');
      if (c.update_available) { msg(`Nouvelle version ${c.manifest.version} disponible. `); const b = document.createElement('button'); b.textContent = 'Mettre à jour'; b.onclick = async () => { await call('dict_install'); dictionaryPanel(target); }; document.getElementById('dmsg').appendChild(b); }
      else msg('À jour.');
    } catch (e) { msg(String(e), 'err'); }
  };
}

// ---------- Sous-titres en ligne (action explicite uniquement) ----------
async function subtitleSourcesPanel(box) {
  const st = await call('jimaku_key_status').catch(() => ({ has_key: false }));
  box.innerHTML = `<h2>Sous-titres en ligne</h2><div class="panel">
    Dans le lecteur, « Sous-titres en ligne… » cherche les sous-titres japonais de l’épisode sur <strong>jimaku.cc</strong> et sur le miroir
    <strong>subtitles.ajatt.top</strong>. Rien n’est envoyé avant que vous appuyiez sur ce bouton ; seuls le titre de l’animé et le numéro d’épisode sont transmis.
    <p class="dim">jimaku.cc demande une clé d’API personnelle (compte gratuit, page « Compte » du site). Elle reste sur cet appareil et n’est envoyée qu’à jimaku.cc.
    Sans clé, seul le miroir ajatt est interrogé.</p>
    <div class="row"><input id="jkey" type="password" autocomplete="off" placeholder="${st.has_key ? '•••••••• (clé enregistrée)' : 'Clé API Jimaku'}" size="40">
    <button id="jsave">Enregistrer</button>${st.has_key ? '<button id="jdel">Retirer la clé</button>' : ''}<span id="jmsg" class="dim"></span></div></div>`;
  const msg = (t, c = 'dim') => { const m = document.getElementById('jmsg'); m.className = c; m.textContent = t; };
  document.getElementById('jsave').onclick = async () => {
    const key = document.getElementById('jkey').value.trim();
    if (!key) return msg('Saisissez une clé.', 'err');
    try { await call('jimaku_key_set', { key }); subtitleSourcesPanel(box); } catch (e) { msg(String(e), 'err'); }
  };
  const d = document.getElementById('jdel'); if (d) d.onclick = async () => { await call('jimaku_key_set', { key: '' }); subtitleSourcesPanel(box); };
}

// ---------- Mises à jour (action explicite uniquement) ----------
function updatePanel(box) {
  box.innerHTML = `<h2>Mises à jour</h2><div class="panel">Aucune vérification n’est faite automatiquement.
    <div class="row" style="margin-top:8px"><button id="ucheck">Rechercher une mise à jour</button><span id="umsg" class="dim"></span></div></div>`;
  const msg = (t, c = 'dim') => { const m = document.getElementById('umsg'); m.className = c; m.textContent = t; };
  document.getElementById('ucheck').onclick = async () => {
    try {
      msg('Recherche…');
      const r = await call('update_check');
      if (!r.available) return msg(`Version ${r.current} : à jour.`);
      msg(`Version ${r.available.version} disponible (actuelle : ${r.current}). `);
      const b = document.createElement('button'); b.textContent = 'Installer (signature vérifiée)';
      b.onclick = async () => { try { msg('Téléchargement et vérification…'); const i = await call('update_install'); msg(i.installed ? 'Installée : redémarrez l’application.' : 'Rien à installer.', 'good'); } catch (e) { msg(`Échec, version actuelle conservée : ${e}`, 'err'); } };
      document.getElementById('umsg').appendChild(b);
    } catch (e) { msg(`Impossible de vérifier : ${e}`, 'err'); }
  };
}

// ---------- Synchronisation (interface seulement) ----------
async function sync() {
  const st = await call('sync_status');
  const label = { not_configured: 'non configurée', pending: 'en attente', synced: 'synchronisée', error: 'erreur' }[st.status.state];
  $view.innerHTML = `<h1>Synchronisation</h1>
    <p class="dim">Interface prête pour un futur service ; aucun serveur n’est fourni dans cette version.</p>
    <div class="panel"><strong>État : <span id="sstate">${label}</span></strong>${st.status.detail && typeof st.status.detail === 'string' ? ` — ${esc(st.status.detail)}` : ''}</div>
    ${st.locked ? lockedBox('Synchronisation cloud') + '<div class="row" style="margin-top:12px"><button id="conf">Configurer</button></div>' : `
    <div class="panel"><div class="row"><input id="surl" placeholder="https://…" size="40" value="${esc(st.config.backend_url)}">
      <input id="stok" type="password" placeholder="${st.config.has_token ? '•••• (enregistré)' : 'Jeton'}" size="24"><button id="conf">Enregistrer</button></div><p id="smsg" class="err"></p></div>`}`;
  wireLocked();
  document.getElementById('conf').onclick = async () => {
    if (st.locked) return goSupport();            // locked: « Configurer » opens the Support page
    try { await call('sync_configure', { url: val('surl'), token: val('stok') }); sync(); } catch (e) { document.getElementById('smsg').textContent = e; }
  };
}

// ---------- Réglages : profils, indicateurs ----------
async function settings() {
  const p = await call('profiles_list'), flags = await call('flags_list');
  $view.innerHTML = `<h1>Réglages</h1><h2>Profils</h2>
    ${p.locked ? lockedBox('Profils multiples') : ''}
    <table>${p.profiles.map((x) => `<tr><td>${esc(x.name)}${x.is_default ? ' <span class="pill">par défaut</span>' : ''}${x.id === p.active ? ' <span class="pill">actif</span>' : ''}</td>
      <td>${x.jlpt_level ? 'N' + x.jlpt_level : ''}</td><td>${x.is_default ? '' : `<button data-del="${x.id}">Supprimer</button>`}</td></tr>`).join('')}</table>
    ${p.locked ? '' : `<div class="row" style="margin-top:10px"><input id="pn" placeholder="Nom du profil"><select id="pj"><option value="">JLPT</option>${[5, 4, 3, 2, 1].map((n) => `<option value="${n}">N${n}</option>`).join('')}</select><button id="pa">Ajouter</button></div><p id="pmsg" class="err"></p>`}
    <div id="dictbox"></div>
    <div id="subsbox"></div>
    <div id="updbox"></div>
    <h2>Analyse grammaticale <span class="badge">Bêta</span></h2>
    <p class="dim">Analyse la phrase entière au clic (segmentation, furigana, structures). Approximative : elle utilise le dictionnaire et des règles, pas un analyseur morphologique complet. Fonction Supporter.</p>
    <h2>Fonctions expérimentales</h2>
    ${flags.map((f) => `<div class="panel">${esc(f.description)}${f.experimental ? '<span class="badge">Expérimental</span>' : ''}
      <span class="pill">${f.enabled ? 'actif' : 'inactif'}</span></div>`).join('')}
    ${flags.some((f) => f.experimental && !f.enabled) ? '<p class="dim">Les fonctions expérimentales « Supporter » sont réservées aux supporters (accès anticipé).</p>' : ''}`;
  wireLocked();
  dictionaryPanel(document.getElementById('dictbox'));
  subtitleSourcesPanel(document.getElementById('subsbox'));
  updatePanel(document.getElementById('updbox'));
  document.querySelectorAll('[data-del]').forEach((b) => (b.onclick = async () => { await call('profile_delete', { id: +b.dataset.del }); profileBar(); settings(); }));
  const pa = document.getElementById('pa');
  if (pa) pa.onclick = async () => {
    try { await call('profile_create', { name: val('pn'), jlptLevel: val('pj') ? +val('pj') : null }); profileBar(); settings(); }
    catch (e) { document.getElementById('pmsg').textContent = e; }
  };
}

profileBar();
discover();
(async () => {
  const st = await call('app_status').catch(() => null);
  if (st && st.dev_keys) { const b = document.createElement('div'); b.className = 'notice'; b.style.borderColor = '#d84b4b'; b.textContent = 'BUILD DE DÉVELOPPEMENT — clés de développement intégrées (licences et mises à jour forgeables). Ne pas distribuer.'; document.body.insertBefore(b, document.getElementById('view')); }
  const d = await call('dict_status').catch(() => null);
  if (d && !d.installed && !localStorage.getItem('dictBannerDismissed')) {
    const b = document.createElement('div'); b.className = 'notice'; b.id = 'dictbanner';
    b.innerHTML = 'Installez le dictionnaire japonais (JMdict, gratuit) pour traduire au clic. <button id="dbgo">Installer</button> <button id="dbno">Plus tard</button>';
    document.body.insertBefore(b, document.getElementById('view'));
    document.getElementById('dbgo').onclick = () => { b.remove(); document.querySelector('nav button[data-view=settings]').click(); };
    document.getElementById('dbno').onclick = () => { localStorage.setItem('dictBannerDismissed', '1'); b.remove(); };
  }
  const g = await call('goals_progress').catch(() => null);
  const n = g && g.goals.find((x) => x.notice);
  if (n) { const t = document.createElement('div'); t.className = 'notice'; t.textContent = n.notice; document.body.insertBefore(t, document.getElementById('view')); setTimeout(() => t.remove(), 8000); }
})();
