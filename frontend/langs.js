// Dictionary languages (JMdict codes) and the pure rendering of their picker: testable with `node --test`.
import { esc } from './sources.js';

export const LANG_NAMES = {
  eng: 'Anglais', fre: 'Français', ger: 'Allemand', rus: 'Russe', spa: 'Espagnol', dut: 'Néerlandais', hun: 'Hongrois',
  slv: 'Slovène', swe: 'Suédois', ita: 'Italien', por: 'Portugais', pol: 'Polonais', tha: 'Thaï', vie: 'Vietnamien',
  chi: 'Chinois', kor: 'Coréen', ara: 'Arabe', heb: 'Hébreu', tur: 'Turc', ukr: 'Ukrainien', cze: 'Tchèque', nor: 'Norvégien',
};
export const langName = (code) => LANG_NAMES[code] || code;

/** Primary language first, English as the built-in fallback (a sense without a gloss in the chosen language shows English). */
export function dictLanguagePicker(available, selected, { compact = false } = {}) {
  const current = selected[0] || 'eng';
  const opts = [...new Set(['eng', ...available])].sort((a, b) => (a === 'eng' ? -1 : b === 'eng' ? 1 : langName(a).localeCompare(langName(b), 'fr')));
  return `<label>Langue du dictionnaire <select id="dlang">${opts.map((c) => `<option value="${esc(c)}"${c === current ? ' selected' : ''}${available.includes(c) ? '' : ' disabled'}>${esc(langName(c))}</option>`).join('')}</select></label>
    ${compact ? '' : `<span class="dim">${available.length > 1 ? 'L’anglais complète les sens qui n’existent pas dans votre langue.' : 'Cette installation ne contient que l’anglais : réinstallez le dictionnaire pour obtenir les autres langues.'}</span>`}`;
}

/** Which languages an entry really came in, as a short note under the definition (empty when it is just the chosen one). */
export function langNote(entryLangs, chosen) {
  const used = entryLangs || [];
  if (!used.length || (used.length === 1 && used[0] === chosen)) return '';
  const others = used.filter((l) => l !== chosen);
  return others.length ? `${used.includes(chosen) ? 'Certains sens' : 'Ce mot'} : ${others.map(langName).join(', ')} (pas de traduction dans la langue choisie).` : '';
}
