import test from 'node:test';
import assert from 'node:assert/strict';
import { furigana, inflectionChips, groupSenses, posLabel, renderEntry, renderLookup } from '../dict-card.js';

const entry = (o = {}) => ({
  id: 1, expression: '食べる', headword: '食べる', reading: 'たべる', common: true, tags: [], deinflection: [],
  readings: [{ text: 'たべる', common: true, downsteps: [2] }], pitch: [{ reading: 'たべる', downsteps: [2] }],
  senses: [{ pos: ['v1', 'vt'], field: [], misc: [], info: [], glosses: ['to eat'], lang: 'eng' }, { pos: ['v1', 'vt'], field: [], misc: ['uk'], info: [], glosses: ['to live on', 'to make a living'], lang: 'eng' },
    { pos: ['n'], field: ['food'], misc: [], info: ['rare'], glosses: ['food'], lang: 'eng' }],
  forms: [{ text: 'たべる', kind: 'kana', common: false, tags: [] }], ...o,
});

test('furigana only over the kanji, okurigana left alone', () => {
  assert.equal(furigana('食べる', 'たべる'), '<ruby>食<rt>た</rt></ruby>べる');
  assert.equal(furigana('新幹線', 'しんかんせん'), '<ruby>新幹線<rt>しんかんせん</rt></ruby>');
  assert.equal(furigana('お願い', 'おねがい'), 'お<ruby>願<rt>ねが</rt></ruby>い');
  assert.equal(furigana('ありがとう', 'ありがとう'), 'ありがとう');
  assert.equal(furigana('飲み込む', 'のみこむ'), '<ruby>飲み込<rt>のみこ</rt></ruby>む', 'a middle kana is not guessed: the stem keeps one ruby');
  assert.equal(furigana('<b>', ''), '&lt;b&gt;');
});

test('inflections read from the dictionary form outwards, the て that only carries an auxiliary is dropped', () => {
  assert.deepEqual(inflectionChips(['caus', 'pass', 'tai', 'neg', 'past']), ['causatif', 'passif', 'désir (たい)', 'négation', 'passé']);
  assert.deepEqual(inflectionChips(['te', 'prog', 'polite', 'neg', 'past']), ['progressif / état (ている)', 'forme polie (ます)', 'négation', 'passé']);
  assert.deepEqual(inflectionChips(['te']), ['forme en て']);
  assert.deepEqual(inflectionChips(['inconnu']), ['inconnu']);
  assert.deepEqual(inflectionChips([]), []);
});

test('senses are grouped by consecutive part of speech and numbered through the groups', () => {
  const g = groupSenses(entry().senses);
  assert.equal(g.length, 2);
  assert.equal(g[0].senses.length, 2);
  const html = renderEntry(entry());
  assert.ok(html.includes('start="1"') && html.includes('start="3"'), 'numbering continues in the second group');
  assert.ok(html.includes('verbe ichidan') && html.includes('transitif') && html.includes('nom'));
  assert.ok(html.includes('to live on; to make a living'), 'the glosses of one sense are on one line');
  assert.ok(html.includes('généralement en kana') && html.includes('cuisine') && html.includes('(rare)'));
});

test('an entry shows the headword with furigana, the pitch curve, the other forms and the save button', () => {
  const html = renderEntry(entry());
  assert.ok(html.includes('<ruby>食<rt>た</rt></ruby>べる'));
  assert.ok(html.includes('class="pitchsvg') && html.includes('[2]'));
  assert.ok(html.includes('Autres formes'));
  assert.ok(html.includes('data-save="0"'));
  assert.ok(html.includes('courant'));
  assert.ok(!html.includes('Forme dans la phrase'), 'nothing is said about inflection when there is none');
});

test('an inflected word says what was undone', () => {
  const html = renderEntry(entry({ deinflection: ['caus', 'pass'] }));
  assert.ok(html.includes('Forme dans la phrase') && html.includes('causatif') && html.includes('passif'));
});

test('several readings are listed, each with its own curve', () => {
  const html = renderEntry(entry({ expression: '今日', reading: 'きょう', readings: [{ text: 'きょう', common: true, downsteps: [1] }, { text: 'こんにち', common: false, downsteps: [0] }], forms: [] }));
  assert.equal((html.match(/class="pitchsvg/g) || []).length, 2);
  assert.ok(html.includes('Lectures'));
});

test('a word without pitch data has no empty pitch block', () => {
  const html = renderEntry(entry({ readings: [{ text: 'たべる', common: true, downsteps: [] }] }));
  assert.ok(!html.includes('dpitch'));
});

test('the card: alternatives, unknown words, not installed, outdated', () => {
  const tok = { start: 0, end: 3, surface: '新幹線' };
  const html = renderLookup({ installed: true, token: tok, entries: [entry({ expression: '新幹線', reading: 'しんかんせん' })], alternatives: [{ start: 1, end: 3, surface: '幹線' }, { start: 2, end: 3, surface: '線' }] }, { language: 'fre', note: '' });
  assert.ok(html.includes('data-start="1" data-end="3"'));
  assert.ok(html.includes('class="alt on" data-start="0" data-end="3"'), 'the word shown is marked');
  assert.ok(html.includes('Français'));
  assert.ok(renderLookup({ installed: true, token: tok, entries: [], alternatives: [] }).includes('absent du dictionnaire'));
  assert.ok(renderLookup({ installed: false }).includes('id="dgo"'));
  assert.ok(renderLookup({ installed: true, outdated: true }).includes('id="dupdate"'));
  assert.ok(renderLookup({ installed: true, token: null, entries: [] }).includes('Rien à chercher'));
});

test('text from the dictionary is escaped everywhere', () => {
  const html = renderEntry(entry({ expression: '<i>', reading: '<i>', senses: [{ pos: ['<x>'], field: ['<f>'], misc: ['<m>'], info: ['<n>'], glosses: ['<script>alert(1)</script>'], lang: 'eng' }], forms: [{ text: '<y>', kind: 'kana', common: false, tags: ['<t>'] }], readings: [{ text: '<i>', common: false, downsteps: [1] }] }));
  assert.ok(!/<(script|i|x|f|m|n|y|t)>/.test(html), html);
});

test('part-of-speech names', () => {
  assert.equal(posLabel('v5m'), 'verbe godan en む');
  assert.equal(posLabel('adj-i'), 'adjectif en い');
  assert.equal(posLabel('zzz'), 'zzz');
});
