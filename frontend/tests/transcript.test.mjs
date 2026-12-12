import test from 'node:test';
import assert from 'node:assert/strict';
import { clock, cueIndexAt, prevStart, nextStart, replayStart, renderTranscript } from '../transcript.js';

const cues = [
  { start: 2, end: 4, primary: 'ハァ ハァ', secondary: null },
  { start: 9, end: 11, primary: '（足音）', secondary: 'pas' },
  { start: 17, end: 20, primary: '仕事行くか', secondary: null },
  { start: 80, end: 84, primary: 'この間 売った<腎臓>が 120万', secondary: null },
];

test('times read as m:ss or h:mm:ss', () => {
  assert.equal(clock(0), '0:00'); assert.equal(clock(83.4), '1:23'); assert.equal(clock(3725), '1:02:05'); assert.equal(clock(-3), '0:00');
});
test('the current line is the one on screen, else the last that started', () => {
  assert.equal(cueIndexAt(cues, 1), -1);
  assert.equal(cueIndexAt(cues, 2), 0);
  assert.equal(cueIndexAt(cues, 10), 1);
  assert.equal(cueIndexAt(cues, 14), 1, 'between two lines: the last one');
  assert.equal(cueIndexAt(cues, 1000), 3);
  assert.equal(cueIndexAt([], 5), -1);
});
test('previous, replay and next move by line', () => {
  assert.equal(nextStart(cues, 10), 17);
  assert.equal(nextStart(cues, 1), 2);
  assert.equal(nextStart(cues, 80), null, 'nothing after the last line');
  assert.equal(replayStart(cues, 10.5), 9);
  assert.equal(replayStart(cues, 1), null);
  assert.equal(prevStart(cues, 18), 9, 'in the middle of a line: the previous one starts earlier');
  assert.equal(prevStart(cues, 17.3), 9, 'right after a line began, previous goes to the line before it');
  assert.equal(prevStart(cues, 9.9), 2, 'a second press keeps going back');
  assert.equal(prevStart(cues, 14), 9, 'in a gap: the line that just ended');
  assert.equal(prevStart(cues, 2.5), null, 'nothing before the first line');
  assert.equal(prevStart(cues, 1), null);
});
test('the transcript lists every line with its time, escaped, and the filter keeps the index of each line', () => {
  const all = renderTranscript(cues);
  assert.equal((all.match(/class="tline"/g) || []).length, 4);
  assert.ok(all.includes('1:20') && all.includes('&lt;腎臓&gt;') && !all.includes('<腎臓>'));
  assert.ok(all.includes('class="t2">pas'));
  const filtered = renderTranscript(cues, '足音');
  assert.equal((filtered.match(/class="tline"/g) || []).length, 1);
  assert.ok(filtered.includes('data-n="1"') && filtered.includes('data-t="9"'));
  assert.equal((renderTranscript(cues, 'PAS').match(/tline/g) || []).length, 1, 'search ignores case and reads the second language');
  assert.match(renderTranscript(cues, 'zzz'), /ne correspond/);
  assert.match(renderTranscript([]), /Aucune réplique/);
});
