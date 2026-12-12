// Pitch accent: from a reading and the mora after which the pitch falls to the high/low pattern and its drawing.
// Pure functions (no DOM): tested with `node --test`.
import { esc } from './sources.js';

const SMALL = new Set([...'ゃゅょぁぃぅぇぉゎャュョァィゥェォヮ']);

/** The moras of a kana string: each kana is one, except the small ones, which join the one before (きょ), while っ ー ん count. */
export function moras(kana) {
  const out = [];
  for (const ch of [...String(kana || '')]) {
    if (SMALL.has(ch) && out.length) out[out.length - 1] += ch;
    else out.push(ch);
  }
  return out;
}

export const TYPES = {
  heiban: { ja: '平板', fr: 'Plat (平板) : la voix monte après la première more et ne redescend pas' },
  atamadaka: { ja: '頭高', fr: 'Tête haute (頭高) : haut sur la première more, puis chute' },
  nakadaka: { ja: '中高', fr: 'Milieu haut (中高) : la voix monte, puis chute avant la fin du mot' },
  odaka: { ja: '尾高', fr: 'Queue haute (尾高) : haut jusqu’à la fin du mot, la chute est sur la particule' },
};

/** Pattern of a word of `n` moras that falls after mora `down` (0: it does not). One more value than moras: the particle that follows. */
export function pattern(n, down) {
  if (!(n >= 1)) return { high: [], type: 'heiban' };
  const d = Math.max(0, Math.min(Number(down) || 0, n));
  const high = [];
  for (let i = 1; i <= n + 1; i++) {
    if (d === 0) high.push(i > 1);              // flat: low, then high all the way, particle included
    else if (d === 1) high.push(i === 1);        // head: only the first mora
    else high.push(i > 1 && i <= d);             // low, high up to the fall, low after it
  }
  const type = d === 0 ? 'heiban' : d === 1 ? 'atamadaka' : d === n ? 'odaka' : 'nakadaka';
  // a one-mora word that falls after its first mora is both head and tail: it is a head-high word
  return { high, type: n === 1 && d === 1 ? 'atamadaka' : type };
}

/** The drawing: a dot per mora (and a hollow one for the particle), joined by a line, the kana under it. */
export function pitchSvg(reading, down, { cell = 24 } = {}) {
  const m = moras(reading);
  if (!m.length) return '';
  const p = pattern(m.length, down);
  const top = 8, bottom = 26, h = 54;
  const x = (i) => cell / 2 + i * cell, y = (i) => (p.high[i] ? top : bottom);
  const w = cell * (m.length + 1);
  const pts = p.high.map((_, i) => `${x(i)},${y(i)}`).join(' ');
  const dots = p.high.map((_, i) => (i < m.length
    ? `<circle cx="${x(i)}" cy="${y(i)}" r="3.2" class="pd"/>`
    : `<circle cx="${x(i)}" cy="${y(i)}" r="3" class="pd particle"/>`)).join('');
  const text = m.map((c, i) => `<text x="${x(i)}" y="${h - 8}" text-anchor="middle" class="pk">${esc(c)}</text>`).join('');
  const label = `${reading} [${Number(down) || 0}] ${TYPES[p.type].ja}`;
  return `<svg class="pitchsvg ${p.type}" viewBox="0 0 ${w} ${h}" width="${w}" height="${h}" role="img" aria-label="${esc(label)}"><title>${esc(TYPES[p.type].fr)}</title><polyline points="${pts}" class="pl"/>${dots}${text}</svg>`;
}

/** The accents of one reading: a graph per pattern (a word often has two) and the number in brackets, as dictionaries print it. */
export function pitchBlock(reading, downsteps) {
  const list = [...new Set((downsteps || []).filter((n) => Number.isInteger(n)))];
  if (!reading || !list.length) return '';
  return `<div class="pitch">${list.map((d) => `<span class="pat ${pattern(moras(reading).length, d).type}" title="${esc(TYPES[pattern(moras(reading).length, d).type].fr)}">${pitchSvg(reading, d)}<span class="pn">[${d}]</span></span>`).join('')}</div>`;
}
