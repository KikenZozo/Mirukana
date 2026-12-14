import test from 'node:test';
import assert from 'node:assert/strict';
import { moras, pattern, pitchSvg, pitchBlock } from '../pitch.js';

test('moras: small kana join the one before, っ ー ん count', () => {
  assert.deepEqual(moras('きょう'), ['きょ', 'う']);
  assert.deepEqual(moras('がっこう'), ['が', 'っ', 'こ', 'う']);
  assert.deepEqual(moras('ラーメン'), ['ラ', 'ー', 'メ', 'ン']);
  assert.deepEqual(moras('シュート'), ['シュ', 'ー', 'ト']);
  assert.deepEqual(moras('ちゃんと'), ['ちゃ', 'ん', 'と']);
  assert.deepEqual(moras(''), []);
  assert.deepEqual(moras('ゃ'), ['ゃ'], 'a lone small kana does not crash');
});

test('flat word: low, then high all the way, the particle too', () => {
  const p = pattern(4, 0);                  // にほんご [0]
  assert.deepEqual(p.high, [false, true, true, true, true]);
  assert.equal(p.type, 'heiban');
});

test('head-high: only the first mora', () => {
  const p = pattern(3, 1);                  // ねこ / いのち [1]
  assert.deepEqual(p.high, [true, false, false, false]);
  assert.equal(p.type, 'atamadaka');
  assert.equal(pattern(1, 1).type, 'atamadaka');
});

test('middle-high and tail-high', () => {
  assert.deepEqual(pattern(4, 3).high, [false, true, true, false, false]);   // たべさせる style [3]
  assert.equal(pattern(4, 3).type, 'nakadaka');
  assert.deepEqual(pattern(2, 2).high, [false, true, false]);                // はな [2]: the fall is on the particle
  assert.equal(pattern(2, 2).type, 'odaka');
  assert.deepEqual(pattern(3, 2).high, [false, true, false, false]);         // たべる [2]
  assert.equal(pattern(3, 2).type, 'nakadaka');
});

test('a downstep beyond the word is clamped, not an error', () => {
  assert.deepEqual(pattern(2, 9).high, pattern(2, 2).high);
  assert.deepEqual(pattern(0, 1).high, []);
});

test('the drawing has a dot per mora plus the particle, and a label for screen readers', () => {
  const svg = pitchSvg('きょう', 1);
  assert.equal((svg.match(/<circle/g) || []).length, 3);
  assert.ok(svg.includes('class="pd particle"'));
  assert.ok(svg.includes('aria-label="きょう [1] 頭高"'));
  assert.ok(svg.includes('>きょ</text>') && svg.includes('>う</text>'));
  assert.equal(pitchSvg('', 0), '');
});

test('the block shows every pattern with its number, nothing without data', () => {
  const html = pitchBlock('たべる', [2, 0]);
  assert.equal((html.match(/class="pat /g) || []).length, 2);
  assert.ok(html.includes('[2]') && html.includes('[0]'));
  assert.equal(pitchBlock('たべる', []), '');
  assert.equal(pitchBlock('', [1]), '');
});

test('text from the dictionary is escaped', () => {
  assert.ok(!pitchSvg('<b>', 0).includes('<b>'));
});
