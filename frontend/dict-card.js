// The dictionary card shown over the picture when a word is clicked: headword with its reading above it, pitch curves,
// the senses grouped by part of speech and numbered, the other forms, and what was undone to get from the sentence's
// inflected form to the dictionary form. Pure rendering (a string from the answer of `dictionary_lookup`): `node --test`.
import { esc } from './sources.js';
import { pitchBlock } from './pitch.js';
import { langName } from './langs.js';

const POS_FR = {
  n: 'nom', 'n-adv': 'nom adverbial', 'n-t': 'nom temporel', 'n-suf': 'nom suffixe', 'n-pref': 'nom préfixe', 'n-pr': 'nom propre',
  pref: 'préfixe', suf: 'suffixe', 'adj-i': 'adjectif en い', 'adj-ix': 'adjectif en い (いい)', 'adj-na': 'adjectif en な', 'adj-no': 'adjectif en の',
  'adj-pn': 'prénominal', 'adj-t': 'adjectif en たる', 'adj-f': 'adjectif (avant un nom)', adv: 'adverbe', 'adv-to': 'adverbe en と',
  aux: 'auxiliaire', 'aux-v': 'verbe auxiliaire', 'aux-adj': 'adjectif auxiliaire', conj: 'conjonction', cop: 'copule', ctr: 'compteur',
  exp: 'expression', int: 'interjection', num: 'numéral', pn: 'pronom', prt: 'particule', unc: 'non classé', v1: 'verbe ichidan',
  'v1-s': 'verbe ichidan (irrégulier)', vk: 'verbe 来る', 'vs-i': 'verbe する', 'vs-s': 'verbe en する', 'vs-c': 'verbe en す', vs: 'nom + する',
  vz: 'verbe en ずる', vt: 'transitif', vi: 'intransitif', 'v-unspec': 'verbe', 'v5k-s': 'verbe godan (行く)', 'v5u-s': 'verbe godan (特殊 う)',
  v5aru: 'verbe godan (ある)', 'v5r-i': 'verbe godan (irrégulier)', 'v5': 'verbe godan', 'v2': 'verbe nidan (classique)', v4: 'verbe yodan (classique)',
  vn: 'verbe en ぬ (irrégulier)', vr: 'verbe en る (irrégulier)',
};
const GODAN = { u: 'う', k: 'く', g: 'ぐ', s: 'す', t: 'つ', n: 'ぬ', b: 'ぶ', m: 'む', r: 'る' };
export function posLabel(p) {
  if (POS_FR[p]) return POS_FR[p];
  const g = /^v5([ukgstnbmr])$/.exec(p);
  if (g) return `verbe godan en ${GODAN[g[1]]}`;
  if (/^v2/.test(p) || /^v4/.test(p)) return 'verbe (classique)';
  return p;
}

const MISC_FR = {
  uk: 'généralement en kana', col: 'familier', sl: 'argot', 'm-sl': 'argot de manga', arch: 'archaïque', abbr: 'abréviation', hon: 'honorifique',
  hum: 'humble', pol: 'poli', fam: 'familier', derog: 'péjoratif', obs: 'obsolète', obsc: 'obscur', rare: 'rare', id: 'idiomatique', yoji: 'yojijukugo',
  'on-mim': 'onomatopée', vulg: 'vulgaire', male: 'langage masculin', fem: 'langage féminin', joc: 'humoristique', poet: 'poétique', proverb: 'proverbe',
  chn: 'langage enfantin', dated: 'vieilli', euph: 'euphémisme', gikun: 'gikun', hist: 'terme historique', idg: 'sens figuré rare', net: 'argot internet',
  'net-sl': 'argot internet', 'creat': 'création', 'X': 'grossier', ksb: 'Kansai', 'osb': 'Osaka', tsb: 'Tosa', thb: 'Tohoku', hob: 'Hokkaidō', kyb: 'Kyoto',
  'sens': 'sens', 'sk': 'kana de recherche', ev: 'sens étendu', 'company': 'nom d’entreprise', 'char': 'personnage', 'fict': 'fiction', 'surname': 'nom de famille',
  'given': 'prénom', 'place': 'lieu', 'person': 'personne', 'work': 'œuvre', 'station': 'gare', 'unclass': 'nom propre',
};
const FIELD_FR = {
  comp: 'informatique', med: 'médecine', math: 'mathématiques', ling: 'linguistique', food: 'cuisine', music: 'musique', sports: 'sport', mil: 'militaire',
  law: 'droit', finc: 'finance', phys: 'physique', chem: 'chimie', biol: 'biologie', geol: 'géologie', astron: 'astronomie', bus: 'affaires', econ: 'économie',
  engr: 'ingénierie', Buddh: 'bouddhisme', Shinto: 'shintō', MA: 'arts martiaux', sumo: 'sumo', baseb: 'baseball', anat: 'anatomie', archit: 'architecture',
  geom: 'géométrie', bot: 'botanique', zool: 'zoologie', art: 'art', film: 'cinéma', gram: 'grammaire', mahj: 'mahjong', shogi: 'shōgi', go: 'go', golf: 'golf',
  hanaf: 'hanafuda', Christn: 'christianisme', electr: 'électricité', print: 'imprimerie', stat: 'statistiques', tv: 'télévision', ecol: 'écologie', cloth: 'vêtements',
  geogr: 'géographie', logic: 'logique', mech: 'mécanique', pharm: 'pharmacie', psych: 'psychologie', vet: 'vétérinaire', agric: 'agriculture', fish: 'pêche',
  noun: 'nom', Hindu: 'hindouisme', paleo: 'paléontologie', physiol: 'physiologie', rail: 'chemin de fer', telec: 'télécommunications', audvid: 'audiovisuel',
  aviat: 'aviation', ornith: 'ornithologie', embryo: 'embryologie', genet: 'génétique', ent: 'entomologie', mining: 'mines', jpmyth: 'mythologie japonaise',
  gardn: 'jardinage', cryst: 'cristallographie', met: 'météorologie', mmech: 'mécanique', 'MA ': 'arts martiaux', manga: 'manga', writing: 'écriture',
};
const FORM_FR = {
  rK: 'kanji rare', oK: 'kanji désuet', iK: 'kanji irrégulier', sK: 'kanji de recherche', ateji: 'ateji', rk: 'kana rare', ok: 'kana désuet',
  ik: 'kana irrégulier', sk: 'kana de recherche', gikun: 'gikun', io: 'okurigana irrégulier', uK: 'kanji inhabituel', ek: 'kana d’exception',
};

/** What each inflection is called (ids of `core::deinflect`). */
export const INFLECTION_FR = {
  polite: 'forme polie (ます)', neg: 'négation', past: 'passé', te: 'forme en て', tara: 'conditionnel (たら)', tari: 'énumération (たり)',
  cond: 'conditionnel (ば)', vol: 'volitif', imp: 'impératif', pot: 'potentiel', pass: 'passif', caus: 'causatif', tai: 'désir (たい)',
  prog: 'progressif / état (ている)', shimau: 'accompli ou regret (てしまう)', oku: 'préparation (ておく)', miru: 'essai (てみる)', iku: 'ていく',
  kuru: 'てくる', ageru: 'faire pour autrui (てあげる)', kureru: 'autrui fait pour soi (てくれる)', morau: 'recevoir (てもらう)', aru: 'état (てある)',
  hoshii: 'souhait (てほしい)', sou: 'apparence (そう)', sugiru: 'excès (すぎる)', yasui: 'facile à (やすい)', nikui: 'difficile à (にくい)', zurai: 'pénible à (づらい)',
  nagara: 'simultané (ながら)', tagaru: 'désir d’un tiers (たがる)', hajimeru: 'commencer à', tsuzukeru: 'continuer à', owaru: 'finir de', dasu: 'se mettre à (出す)',
  kiru: 'aller jusqu’au bout (きる)', naosu: 'refaire (直す)', adv: 'forme adverbiale (く)', noun: 'forme nominale (さ)', stem: 'base (連用形)',
};
const AUX_AFTER_TE = new Set(['prog', 'shimau', 'oku', 'miru', 'iku', 'kuru', 'ageru', 'kureru', 'morau', 'aru', 'hoshii']);

/** Labels in the order the word is built (dictionary form first); the て that only carries an auxiliary is not worth a chip of its own. */
export function inflectionChips(ids) {
  const out = [];
  (ids || []).forEach((id, i) => { if (id === 'te' && AUX_AFTER_TE.has(ids[i + 1])) return; out.push(INFLECTION_FR[id] || id); });
  return out;
}

const isKana = (c) => /[ぁ-ゖァ-ヺー]/.test(c);
const toHira = (s) => s.replace(/[ァ-ヶ]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0x60));

/** `<ruby>` over the kanji part of a word only: 食べる / たべる → 食[た]べる. Whole-word ruby when the split is not clear. */
export function furigana(expression, reading) {
  const e = [...String(expression || '')], r = [...toHira(String(reading || ''))];
  if (!e.some((c) => !isKana(c)) || !r.length) return esc(expression);
  const eh = [...toHira(e.join(''))];
  let pre = 0; while (pre < eh.length - 1 && pre < r.length - 1 && isKana(e[pre]) && eh[pre] === r[pre]) pre++;
  let suf = 0; while (suf < eh.length - pre - 1 && suf < r.length - pre - 1 && isKana(e[e.length - 1 - suf]) && eh[eh.length - 1 - suf] === r[r.length - 1 - suf]) suf++;
  const base = e.slice(pre, e.length - suf).join(''), rt = r.slice(pre, r.length - suf).join('');
  if (!base || !rt) return esc(expression);
  return `${esc(e.slice(0, pre).join(''))}<ruby>${esc(base)}<rt>${esc(rt)}</rt></ruby>${esc(e.slice(e.length - suf).join(''))}`;
}

const chip = (cls, text, title) => `<span class="${cls}"${title ? ` title="${esc(title)}"` : ''}>${esc(text)}</span>`;

/** Senses grouped by consecutive identical parts of speech: the chips are shown once, the senses numbered under them. */
export function groupSenses(senses) {
  const groups = [];
  for (const s of senses || []) {
    const key = (s.pos || []).join(',');
    const last = groups[groups.length - 1];
    if (last && last.key === key) last.senses.push(s); else groups.push({ key, pos: s.pos || [], senses: [s] });
  }
  return groups;
}

function renderSenses(entry) {
  let n = 0;
  return groupSenses(entry.senses).map((g) => `<div class="dgroup">
      ${g.pos.length ? `<div class="dpos">${g.pos.map((p) => chip('chip pos', posLabel(p), p)).join('')}</div>` : ''}
      <ol class="dsenses" start="${n + 1}">${g.senses.map((s) => { n++; return `<li>${[...(s.field || []).map((f) => chip('chip field', FIELD_FR[f] || f, f)), ...(s.misc || []).map((m) => chip('chip misc', MISC_FR[m] || m, m))].join('')}${esc((s.glosses || []).join('; '))}${(s.info || []).length ? ` <span class="dinfo">(${esc(s.info.join('; '))})</span>` : ''}</li>`; }).join('')}</ol>
    </div>`).join('');
}

/** One entry of the answer as a card. `i` is its index in the answer (the save button carries it). */
export function renderEntry(e, i = 0) {
  const kanji = [...e.expression].some((c) => !isKana(c));
  const readings = (e.readings && e.readings.length ? e.readings : [{ text: e.reading, downsteps: [] }]);
  const pitch = readings.map((r) => pitchBlock(r.text, r.downsteps)).filter(Boolean);
  const chips = [e.common ? chip('chip common', 'courant') : '', ...(e.tags || []).map((t) => chip('chip tag', FORM_FR[t] || t, t))].join('');
  const infl = inflectionChips(e.deinflection);
  const forms = (e.forms || []).length
    ? `<div class="dforms"><span class="dim">Autres formes</span> ${e.forms.map((f) => `<span class="form${f.common ? ' common' : ''}" title="${esc((f.tags || []).map((t) => FORM_FR[t] || t).join(', '))}">${esc(f.text)}</span>`).join('')}</div>` : '';
  const otherReadings = readings.length > 1 ? `<div class="dreadings"><span class="dim">Lectures</span> ${readings.map((r) => `<span class="form${r.common ? ' common' : ''}">${esc(r.text)}</span>`).join('')}</div>` : '';
  return `<article class="dentry" data-entry="${i}">
    <header class="dhead"><div class="dword${kanji ? '' : ' kana'}">${kanji ? furigana(e.expression, e.reading) : esc(e.expression)}</div>${chips ? `<div class="dchips">${chips}</div>` : ''}
      <button class="dsave" data-save="${i}" title="Ajouter ce mot à vos flashcards">＋</button></header>
    ${pitch.length ? `<div class="dpitch">${pitch.join('')}</div>` : ''}
    ${infl.length ? `<div class="dinfl"><span class="dim">Forme dans la phrase :</span> ${infl.map((c) => chip('chip infl', c)).join('<span class="arrow">›</span>')}</div>` : ''}
    ${renderSenses(e)}
    ${otherReadings}${forms}
  </article>`;
}

/** The whole card for an answer of `dictionary_lookup`. */
export function renderLookup(lk, { language = '', note = '' } = {}) {
  if (lk && lk.outdated) {
    return `<div class="dnone"><strong>Dictionnaire à mettre à jour</strong><p class="dim">Le dictionnaire installé vient d’une ancienne version : il n’a qu’une définition par mot, ni courbes de hauteur, ni catégories.
      Téléchargez-le de nouveau (une fois, sur clic) pour obtenir toutes les définitions, les courbes de pitch et la détection des mots composés.</p>
      <button id="dupdate">Mettre à jour le dictionnaire</button> <span id="dupmsg" class="dim"></span></div>`;
  }
  if (!lk || !lk.installed) return '<div class="dnone"><span class="dim">Aucun dictionnaire installé.</span> <button id="dgo">Installer le dictionnaire…</button></div>';
  if (!lk.token) return '<div class="dnone dim">Rien à chercher ici.</div>';
  const alts = (lk.alternatives || []).length
    ? `<div class="dalts"><span class="dim">Autres découpages</span> ${[lk.token, ...lk.alternatives].sort((a, b) => a.start - b.start || b.end - a.end).map((a) => `<button class="alt${a.start === lk.token.start && a.end === lk.token.end ? ' on' : ''}" data-start="${a.start}" data-end="${a.end}">${esc(a.surface)}</button>`).join('')}</div>` : '';
  const none = !(lk.entries || []).length;
  return `${alts}${none ? `<div class="dnone"><strong>${esc(lk.token.surface)}</strong> <span class="dim">— absent du dictionnaire (nom propre, mot rare ou forme non reconnue).</span></div>` : lk.entries.map((e, i) => renderEntry(e, i)).join('')}
    ${language ? `<div class="dfoot dim">Définitions : ${esc(langName(language))}${note ? ` — ${esc(note)}` : ''}</div>` : ''}`;
}
