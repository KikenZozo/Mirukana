// The translation overlay: what to draw for the current subtitle line. Pure (no DOM, no network): testable with `node --test`.
import { esc } from './sources.js';

/** Languages offered as a translation target (two-letter codes, what the translation service understands). */
export const TARGETS = { fr: 'Français', en: 'Anglais', de: 'Allemand', es: 'Espagnol', it: 'Italien', pt: 'Portugais', ru: 'Russe', nl: 'Néerlandais', pl: 'Polonais', tr: 'Turc' };

/** What the user must read and accept before any sentence leaves the application. */
export const consentText = (provider) =>
  `Pour traduire une phrase quand aucune piste de sous-titres dans une autre langue n’est choisie, l’application envoie le texte de cette phrase japonaise au service tiers ${provider} (api.mymemory.translated.net). ` +
  'Seul ce texte est envoyé, jamais la vidéo, votre nom ou votre bibliothèque. Les phrases traduites sont gardées sur votre appareil pour ne pas être renvoyées. ' +
  'Le service est gratuit mais son quota quotidien est limité, et sa traduction automatique peut être approximative. Vous pouvez retirer votre accord à tout moment.';

/**
 * state = {
 *   enabled,                      the overlay switch
 *   line,                         the current cue ({ primary, secondary }) or null between two lines
 *   prefs,                        { machine, auto, provider } from `translate_prefs_get`
 *   result,                       null | { text } | { error } | { loading: true }  for this line's machine translation
 * }
 * A second-language track is always used first: it is offline and written by a person.
 */
export function renderOverlay({ enabled, line, prefs, result }) {
  if (!enabled || !line || !String(line.primary || '').trim()) return '';
  if (line.secondary) return `<span class="tr-text" data-source="track">${esc(line.secondary)}</span>`;
  if (!prefs.machine) {
    return '<span class="tr-hint">Pas de piste dans une 2ᵉ langue. <button class="tr-btn" data-tr="enable">Traduire automatiquement…</button></span>';
  }
  if (result?.text) return `<span class="tr-text" data-source="machine">${esc(result.text)}</span>`;
  if (result?.loading) return '<span class="tr-hint">Traduction…</span>';
  if (result?.error) return `<span class="tr-hint tr-err">${esc(result.error)} <button class="tr-btn" data-tr="ask">Réessayer</button></span>`;
  // consent given, nothing asked yet for this line (automatic mode asks by itself, so this is the manual mode)
  return '<span class="tr-hint"><button class="tr-btn" data-tr="ask">Traduire cette phrase</button></span>';
}

/** True when the line should be translated without the user clicking (automatic mode, consent given, nothing known yet). */
export const shouldAutoTranslate = ({ enabled, line, prefs, result }) =>
  Boolean(enabled && line && !line.secondary && String(line.primary || '').trim() && prefs.machine && prefs.auto && !result);

/** The settings under the overlay switch: target language, automatic mode, withdrawing the consent. */
export function renderTranslationSettings(prefs) {
  const opts = Object.entries(TARGETS).map(([c, n]) => `<option value="${c}"${c === prefs.target ? ' selected' : ''}>${esc(n)}</option>`).join('');
  return `<label>Traduire vers <select id="tr-target">${opts}</select></label>
    ${prefs.machine
      ? `<label><input type="checkbox" id="tr-auto"${prefs.auto ? ' checked' : ''}> Traduire chaque phrase automatiquement</label>
         <button id="tr-revoke">Retirer mon accord</button>`
      : '<span class="dim">Traduction automatique : désactivée (aucune phrase n’est envoyée).</span>'}`;
}
