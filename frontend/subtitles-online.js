// Rendering of the online subtitle search results (pure: testable with `node --test`).
import { esc } from './sources.js';

/** Results of `subtitle_sources_search`: one line per file with its provider, entry (so a wrong season is visible) and size, and what each provider said. */
export function renderSubtitleResults(r) {
  const note = (n) => ({
    needs_key: 'Jimaku : ajoutez votre clé API dans <em>Réglages → Sous-titres en ligne</em> pour chercher sur jimaku.cc.',
    bad_key: 'Jimaku a refusé la clé API : vérifiez-la dans les Réglages.',
    rate_limited: 'Jimaku : limite de requêtes atteinte, réessayez dans un instant.',
    error: `${esc(n.provider)} : ${esc(n.message || 'indisponible')}`,
  }[n.status] || '');
  const notes = r.notes.map((n) => note(n)).filter(Boolean).map((t) => `<div class="dim">${t}</div>`).join('');
  const rows = r.items.map((it, i) => `<div class="row" style="margin:4px 0"><button data-use="${i}">Utiliser</button>
      <span class="pill">${esc(it.addon_id)}</span><strong>${esc(it.name)}</strong> <span class="dim">${esc(it.entry)}${it.size ? ' · ' + Math.max(1, Math.round(it.size / 1024)) + ' Ko' : ''} · ${esc(String(it.format).toUpperCase())}</span></div>`).join('');
  return `<strong>Sous-titres en ligne</strong> ${rows || '<p class="dim">Aucun fichier trouvé pour cet épisode.</p>'}${notes}`;
}
