// Immersion web UI — vanilla JS, no framework, no build step. Every action goes through `invoke(command, json)` of the WASM
// core (the same commands as the desktop app). Nothing is requested from the network before the user acts (C1).
import init, { init_core, invoke } from './pkg/immersion_web.js';
import { opfsAdapter } from './storage-opfs.js';

const cfg = window.IMMERSION_CONFIG;
const $view = document.getElementById('view');
const $error = document.getElementById('error');
const esc = (s) => String(s ?? '').replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

// ---------------------------------------------------------------- errors: plain language, never a raw console error
function friendly(e) {
  const m = String(e && e.message ? e.message : e);
  if (m.startsWith('supporter_feature:')) return 'Cette fonctionnalité est réservée aux supporters (voir « Soutenir »).';
  if (m.includes('Failed to fetch') || m.includes('NetworkError') || m.includes('network error')) {
    return 'Impossible de joindre ce service. Vérifiez votre connexion ; si c’est un addon, il doit aussi autoriser l’accès depuis un navigateur (CORS), ce que certains addons ne font pas.';
  }
  if (m === 'timeout') return 'Le service n’a pas répondu à temps.';
  if (m.includes('missing argument')) return 'Il manque une information : complétez le champ puis réessayez.';
  return m || 'Une erreur est survenue.';
}
function showError(e) { $error.textContent = friendly(e); $error.hidden = false; }
function clearError() { $error.hidden = true; }

let ready;
async function call(cmd, args = {}) {
  await ready;
  try { return JSON.parse(await invoke(cmd, JSON.stringify(args))); } catch (e) { throw new Error(friendly(e)); }
}
if (cfg.allowOverrides) window.__immersionCall = call; // test hook, only in --dev builds (never in a release build)
async function guarded(fn) { clearError(); try { return await fn(); } catch (e) { showError(e); return undefined; } }

// ---------------------------------------------------------------- start-up: load the core, no network request
function overrides() {
  if (!cfg.allowOverrides) return {};
  const p = new URLSearchParams(location.search);
  return { anilistEndpoint: p.get('anilist') || undefined, dictManifestUrl: p.get('dict') || undefined, idMapEndpoint: p.get('idmap') || undefined };
}
ready = (async () => {
  await init();
  const o = overrides();
  await init_core({
    licensePublicKey: cfg.licensePublicKey,
    storage: opfsAdapter('immersion'),                 // mutable data: addons, flashcards, stats, cache
    dictionaryStorage: opfsAdapter('immersion-dictionary'), // the dictionary: written once at installation
    anilistEndpoint: o.anilistEndpoint || cfg.anilistEndpoint,
    dictManifestUrl: o.dictManifestUrl || cfg.dictManifestUrl,
    idMapEndpoint: o.idMapEndpoint || cfg.idMapEndpoint,
    devKeys: !!cfg.devKeys,
  });
})();

// ---------------------------------------------------------------- navigation
const views = { discover, addons, dictionary, support };
function setActive(name) { document.querySelectorAll('#nav button').forEach((b) => b.classList.toggle('active', b.dataset.view === name)); }
document.getElementById('nav').addEventListener('click', (ev) => {
  const b = ev.target.closest('button[data-view]');
  if (b) go(b.dataset.view);
});
function go(name, ...args) { clearError(); setActive(name); return views[name](...args); }

// ---------------------------------------------------------------- 1. Découverte
async function discover() {
  $view.innerHTML = `<h1>Découvrir</h1>
    <form class="row" id="search"><input id="q" placeholder="Rechercher un titre…" size="28" aria-label="Rechercher un titre"><button>Chercher</button></form>
    <div id="res"><div class="empty">Le catalogue vient d’AniList (service tiers).<br>
      <button id="trend">Charger les tendances (contacte AniList)</button></div></div>`;
  const load = (text) => guarded(async () => {
    const res = document.getElementById('res');
    res.innerHTML = '<p class="dim">Chargement…</p>';
    const page = await call('catalog_list', { text });
    if (!page.items.length) { res.innerHTML = '<div class="empty">Aucun résultat.</div>'; return; }
    res.innerHTML = (page.stale ? '<p class="dim">Hors ligne — données en cache.</p>' : '') +
      `<div class="grid">${page.items.map((m) => `<button class="card" data-id="${m.id}" aria-label="${esc(m.title_romaji)}">
        <img src="${esc(m.cover_url)}" alt="" loading="lazy"><div class="t">${esc(m.title_native || m.title_romaji)}
        <div class="m">${esc(m.title_romaji)} · ${m.year ?? '—'}</div></div></button>`).join('')}</div>`;
    res.querySelectorAll('.card').forEach((c) => c.addEventListener('click', () => detail(page.items.find((m) => String(m.id) === c.dataset.id))));
  }).then(() => { const g = document.getElementById('res'); if (g && g.querySelector('p.dim') && !g.querySelector('.grid')) g.innerHTML = '<div class="empty">Le catalogue n’a pas pu être chargé.</div>'; });
  document.getElementById('trend').onclick = () => load('');
  document.getElementById('search').onsubmit = (e) => { e.preventDefault(); load(document.getElementById('q').value); };
}

// ---------------------------------------------------------------- 2. Fiche
function detail(m) {
  clearError();
  $view.innerHTML = `<button id="back">← Retour</button>
    <h1>${esc(m.title_native || m.title_romaji)}</h1>
    <p class="dim">${esc(m.title_romaji)} · ${m.year ?? '—'} · ${esc(m.format)} · ${m.episodes ?? '?'} épisodes · JLPT estimé ${esc(m.jlpt.level)} (heuristique)</p>
    <p>${esc(m.description)}</p>
    <div class="row">${m.genres.map((g) => `<span class="pill">${esc(g)}</span>`).join('')}</div>
    <button id="watch">Regarder</button>`;
  document.getElementById('back').onclick = () => go('discover');
  document.getElementById('watch').onclick = () => sources(m);
}

// ---------------------------------------------------------------- 3. Sources
async function sources(m) {
  $view.innerHTML = `<button id="back">← Retour</button><h1>Sources — ${esc(m.title_native || m.title_romaji)}</h1><div id="src"><p class="dim">Interrogation des addons installés…</p></div>`;
  document.getElementById('back').onclick = () => detail(m);
  await guarded(async () => {
    const r = await call('anime_streams', { anilistId: m.id });
    const box = document.getElementById('src');
    if (r.queried === 0) { box.innerHTML = '<div class="panel">Aucun addon n’est installé, donc aucune source à proposer. Les addons sont des services tiers que vous choisissez vous-même : voir « Addons ».</div>'; return; }
    const o = r.outcome;
    box.innerHTML = (r.partial ? `<p class="err">${r.failures.length} addon(s) n’ont pas répondu — résultats partiels.</p>` : '') +
      (o.all.length ? o.all.map((s, i) => {
        const v = o.views[i];
        return v.playable
          ? `<div class="panel source"><button data-play="${i}">▶ Lire</button> ${esc(v.label)} <span class="pill">${esc(v.addon_id)}</span></div>`
          : `<div class="panel source disabled" aria-disabled="true"><button disabled>▶ Lire</button> ${esc(v.label)} <span class="pill">${esc(v.addon_id)}</span><div class="dim reason">${esc(v.disabled_reason)}</div></div>`;
      }).join('') : '<p class="dim">Aucune source.</p>');
    box.querySelectorAll('[data-play]').forEach((b) => b.addEventListener('click', () => player(m, o.all[+b.dataset.play])));
  });
}

// ---------------------------------------------------------------- 4. Lecteur
async function player(m, stream) {
  $view.innerHTML = `<button id="back">← Retour</button><h1>${esc(m.title_native || m.title_romaji)}</h1>
    <video id="v" controls preload="metadata"></video>
    <p id="subnote" class="dim">Sous-titres : recherche…</p>`;
  document.getElementById('back').onclick = () => sources(m);
  const v = document.getElementById('v');
  v.src = stream.url;
  v.addEventListener('error', () => showError('Cette vidéo ne peut pas être lue par le navigateur (format ou codec non pris en charge, ou accès refusé par le serveur).'));
  await guarded(async () => {
    const subs = (await call('anime_subtitles', { anilistId: m.id })).items;
    const note = document.getElementById('subnote');
    if (!subs.length) { note.textContent = 'Aucun sous-titre proposé par les addons.'; return; }
    const notes = [];
    for (const [i, s] of subs.slice(0, 2).entries()) {
      try {
        const c = await call('subtitles_vtt', { url: s.url });
        const track = document.createElement('track');
        track.kind = 'subtitles'; track.label = s.lang; track.srclang = s.lang.slice(0, 2);
        track.src = URL.createObjectURL(new Blob([c.vtt], { type: 'text/vtt' }));
        if (i === 0) track.default = true;
        v.appendChild(track);
        notes.push(`${s.lang} (${c.format.toUpperCase()}, ${c.cues} lignes${c.lossy ? ' — styles ASS perdus : seuls le texte et le minutage sont conservés' : ''})`);
      } catch (e) { notes.push(`${s.lang} : ${friendly(e)}`); }
    }
    note.textContent = 'Sous-titres : ' + notes.join(' ; ');
  });
}

// ---------------------------------------------------------------- Addons
async function addons() {
  $view.innerHTML = `<h1>Addons</h1>
    <p class="dim">Un addon est un service tiers, indépendant de cette application, que <em>vous</em> choisissez d’ajouter. Aucun n’est fourni ni recommandé.
    Il doit autoriser l’accès depuis un navigateur (CORS).</p>
    <form class="row" id="add"><input id="url" placeholder="https://adresse-de-l-addon/manifest.json" size="50" aria-label="Adresse de l’addon"><button>Ajouter</button></form>
    <p id="msg"></p><div id="list"></div>`;
  const render = () => guarded(async () => {
    const list = await call('addons_list');
    document.getElementById('list').innerHTML = list.length ? list.map((a) => `<div class="panel"><strong>${esc(a.name)}</strong> <span class="pill">v${esc(a.version)}</span>
      <span class="pill">${a.enabled ? 'activé' : 'désactivé'}</span>${a.last_error ? `<span class="err"> · ${esc(a.last_error)}</span>` : ''}
      <div class="dim">${esc(a.description)} ${esc(a.base_url)} — ${a.resources.map(esc).join(', ')}</div>
      <div class="row" style="margin:8px 0 0"><button data-t="${esc(a.id)}">${a.enabled ? 'Désactiver' : 'Activer'}</button><button data-r="${esc(a.id)}">Supprimer</button></div></div>`).join('')
      : '<div class="empty">Aucun addon installé.</div>';
    document.querySelectorAll('[data-t]').forEach((b) => (b.onclick = () => guarded(async () => { const a = list.find((x) => x.id === b.dataset.t); await call('addon_set_enabled', { id: a.id, enabled: !a.enabled }); render(); })));
    document.querySelectorAll('[data-r]').forEach((b) => (b.onclick = () => guarded(async () => { await call('addon_remove', { id: b.dataset.r }); render(); })));
  });
  document.getElementById('add').onsubmit = (e) => {
    e.preventDefault();
    const msg = document.getElementById('msg');
    msg.className = 'dim'; msg.textContent = 'Validation du manifeste…';
    guarded(async () => { const m = await call('addon_install', { url: document.getElementById('url').value.trim() }); msg.className = 'good'; msg.textContent = `« ${m.name} » installé.`; render(); })
      .then(() => { if (!$error.hidden) { msg.className = 'err'; msg.textContent = 'Refusé.'; } });
  };
  render();
}

// ---------------------------------------------------------------- Dictionnaire
async function dictionary() {
  $view.innerHTML = '<h1>Dictionnaire</h1><div id="dict"></div>';
  const render = () => guarded(async () => {
    const d = await call('dict_status');
    const box = document.getElementById('dict');
    box.innerHTML = (d.installed
      ? `<div class="panel">Installé — version ${esc(d.installed.version)} (${d.installed.entries} entrées). Fonctionne hors ligne.
         <form class="row" id="lookup" style="margin:10px 0 0"><input id="word" placeholder="Rechercher un mot (日本語, 食べたい…)" size="30" aria-label="Rechercher un mot"><button>Chercher</button></form><div id="result"></div></div>`
      : `<div class="panel">Aucun dictionnaire installé. Dictionnaire japonais-anglais basé sur JMdict (licence CC BY-SA). Téléchargement unique (~9 Mo), depuis le serveur du projet, uniquement si vous cliquez.
         <div class="row" style="margin-top:8px"><button id="get">Télécharger</button><span id="dmsg" class="dim"></span></div></div>`) +
      `<p class="dim">${esc(d.attribution)}</p>`;
    const get = document.getElementById('get');
    if (get) get.onclick = () => {
      const msg = document.getElementById('dmsg'); msg.textContent = 'Téléchargement et installation…';
      guarded(async () => { await call('dict_install'); render(); }).then(() => { if (!$error.hidden) msg.textContent = ''; });
    };
    const f = document.getElementById('lookup');
    if (f) f.onsubmit = (e) => {
      e.preventDefault();
      guarded(async () => {
        const r = await call('dictionary_lookup', { text: document.getElementById('word').value.trim(), charIdx: 0 });
        document.getElementById('result').innerHTML = r.entry
          ? `<div class="panel"><strong>${esc(r.entry.expression)}</strong> 【${esc(r.entry.reading)}】<ul>${r.entry.glosses.map((g) => `<li>${esc(g)}</li>`).join('')}</ul></div>`
          : '<p class="dim">Aucune entrée pour ce mot.</p>';
      });
    };
  });
  render();
}

// ---------------------------------------------------------------- Soutenir
const LABELS = { multiple_profiles: 'Profils multiples', immersion_stats: 'Statistiques d’immersion détaillées', anki_export: 'Export / import Anki avancés',
  cloud_sync: 'Synchronisation cloud (non disponible sur le web)', advanced_stream_filters: 'Filtres de sources avancés', early_access: 'Accès anticipé',
  grammar_analysis: 'Analyse grammaticale (bêta)', immersion_goals: 'Objectifs d’immersion' };
async function support() {
  $view.innerHTML = '<h1>Soutenir le projet</h1><div id="sup"></div>';
  const render = () => guarded(async () => {
    const st = await call('app_status');
    const lic = st.license;
    document.getElementById('sup').innerHTML = `<div class="notice" id="c4">${esc(st.support_notice.fr)}</div>
      <p>Le soutien débloque quelques fonctions avancées ; tout ce qui sert à regarder, lire des sous-titres, chercher un mot et sauvegarder vos données reste gratuit.</p>
      <div class="panel"><strong>${{ none: 'Aucune licence', active: 'Licence Supporter active', expired: 'Licence expirée', invalid: 'Clé invalide' }[lic.state]}</strong>
        <div class="row" style="margin-top:10px"><button id="buy">Soutenir (achat simulé)</button><span id="buymsg" class="dim"></span></div>
        <form class="row" id="act"><input id="tok" placeholder="Clé de licence (IMS1.…)" size="40" aria-label="Clé de licence"><button>Activer</button></form></div>
      <h2>Fonctions Supporter</h2><ul class="plain">${st.features.map((f) => `<li>${f.enabled ? '✔' : '🔒'} ${esc(LABELS[f.key] || f.key)}</li>`).join('')}</ul>
      <h2>Toujours gratuit</h2><p class="dim">Lecture, sous-titres (y compris bilingues), dictionnaire, ralentissement, sauvegarde et restauration de vos données.</p>`;
    document.getElementById('buy').onclick = () => { document.getElementById('buymsg').textContent = 'Achat simulé : aucune transaction n’a lieu dans cette version.'; };
    document.getElementById('act').onsubmit = (e) => { e.preventDefault(); guarded(async () => { await call('license_activate', { token: document.getElementById('tok').value.trim() }); render(); }); };
  });
  render();
}

// ---------------------------------------------------------------- go
if (cfg.devKeys) { const b = document.getElementById('banner'); b.hidden = false; b.textContent = 'BUILD DE DÉVELOPPEMENT — clés de développement (ne pas distribuer).'; }
ready.then(() => go('discover'), (e) => showError(e));
