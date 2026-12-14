// Pure rendering of the source list (no DOM access): testable with `node --test`.
export const esc = (s) => String(s ?? '').replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

const meta = (m) => [m.resolution ? `${m.resolution}p` : null, m.codec ? m.codec.toUpperCase() : null,
  m.size ? `${(m.size / 1e9).toFixed(1)} Go` : null,
  Number.isInteger(m.seeders) ? `${m.seeders} seeder${m.seeders > 1 ? 's' : ''}` : null].filter(Boolean).join(' · ');

/** What the release name says about burned-in subtitles. Raw = the Japanese ones (from the subtitle sources) are the only text on screen. */
const subsPill = (m) => m.subs === 'raw'
  ? '<span class="pill good" title="Aucun sous-titre incrusté dans l’image : tu peux ajouter les sous-titres japonais (bouton « Sous-titres en ligne… » dans le lecteur).">sans sous-titres incrustés</span>'
  : m.subs === 'hard'
    ? '<span class="pill warn" title="Des sous-titres sont dessinés dans l’image : on ne peut ni les retirer ni ajouter des sous-titres japonais lisibles.">sous-titres incrustés</span>'
    : '';

/** A source nobody shares cannot start: say so instead of leaving a button that waits a minute for nothing. */
const dead = (m) => m.seeders === 0;

/**
 * `outcome` = { all, meta, views, shown, locked } as returned by `anime_streams`.
 * `engine` = this host can open a source that only has a hash (`view.engine`): true in the desktop application.
 * A source that cannot be played is NEVER dropped and NEVER silent: it is drawn disabled, with
 * its reason, and carries no `data-play` attribute so a click cannot do "nothing".
 */
export function renderSources(outcome, { showAll = false, engine = false } = {}) {
  const idx = showAll ? outcome.all.map((_, i) => i) : outcome.shown;
  const hidden = outcome.all.length - outcome.shown.length;
  const rows = idx.map((i) => {
    const v = outcome.views[i];
    const m = outcome.meta[i] || {};
    const info = meta(m);
    if (!v.playable && !(engine && v.engine)) {
      return `<div class="panel source disabled" aria-disabled="true" data-index="${i}">
        <button disabled title="${esc(v.disabled_reason)}">▶ Lire</button>
        <span class="dim">${esc(v.label)}</span><span class="pill">${esc(v.addon_id)}</span>
        <div class="dim reason">${esc(v.disabled_reason)}</div></div>`;
    }
    return `<div class="panel source${v.playable ? '' : ' engine'}${dead(m) ? ' nobody' : ''}" data-index="${i}"><button data-play="${i}">▶ Lire</button>
      ${esc(v.label)}${info ? ` <span class="dim">(${esc(info)})</span>` : ''}${subsPill(m)}<span class="pill">${esc(v.addon_id)}</span>
      ${dead(m) && !v.playable ? '<div class="dim reason">Aucun seeder annoncé : cette source risque de ne pas démarrer.</div>' : ''}</div>`;
  }).join('');
  const toggle = hidden > 0 || showAll
    ? `<p><button id="toggle-all">${showAll ? 'Appliquer les filtres' : `Voir toutes les sources (${hidden} masquée${hidden > 1 ? 's' : ''})`}</button></p>` : '';
  return (rows || '<p class="dim">Aucune source ne correspond aux filtres.</p>') + toggle;
}
