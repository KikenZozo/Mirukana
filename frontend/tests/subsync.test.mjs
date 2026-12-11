import test from 'node:test';
import assert from 'node:assert/strict';
import { formatOffset, stepOffset, syncDelayAt, shiftCues, describeSync, localTracks } from '../subsync.js';

test('offsets read with a sign and a decimal comma', () => {
  assert.equal(formatOffset(0), '0,0 s');
  assert.equal(formatOffset(1.25), '+1,3 s');
  assert.equal(formatOffset(-0.3), '−0,3 s');
  assert.equal(formatOffset(undefined), '0,0 s');
});

test('stepping stays on tenths and inside ±10 minutes', () => {
  let v = 0; for (let i = 0; i < 3; i++) v = stepOffset(v, 0.1);
  assert.equal(v, 0.3);
  assert.equal(stepOffset(599.95, 5), 600);
  assert.equal(stepOffset(-599, -5), -600);
});

test('a constant resynchronisation moves every cue by the same amount', () => {
  const cues = [{ start: 10, end: 12, primary: 'あ' }, { start: 100, end: 103, primary: 'い' }];
  const out = shiftCues(cues, { offset: 2.5, drift: 0, t0: 10, t1: 103 }, 0);
  assert.deepEqual(out.map((c) => [c.start, c.end]), [[12.5, 14.5], [102.5, 105.5]]);
  assert.equal(cues[0].start, 10, 'the original is not modified');
});

test('a drift is interpolated between the first and the last cue, and added to the manual offset', () => {
  const sync = { offset: 1, drift: 2, t0: 0, t1: 100 };
  assert.equal(syncDelayAt(sync, 0), 1);
  assert.equal(syncDelayAt(sync, 50), 2);
  assert.equal(syncDelayAt(sync, 100), 3);
  const [c] = shiftCues([{ start: 50, end: 52 }], sync, -0.5);
  assert.ok(Math.abs(c.start - 51.5) < 1e-9);
  assert.equal(syncDelayAt(null, 5), 0);
});

test('nothing to apply returns the same list', () => {
  const cues = [{ start: 1, end: 2 }];
  assert.equal(shiftCues(cues, null, 0), cues);
});

test('the result is explained in French', () => {
  assert.match(describeSync({ offset: 2.5, drift: 0, score: 0.4 }), /décalés de \+2,5 s \(correspondance nette\)/);
  assert.match(describeSync({ offset: 1, drift: 1.5, score: 0.2 }), /\+1,0 s au début et de \+2,5 s à la fin/);
});

test('neighbour files become tracks: Japanese first, an unlabelled lone file is taken for Japanese', () => {
  const a = localTracks([{ name: 'x.ja.srt', lang: 'ja', format: 'srt' }, { name: 'x.en.srt', lang: 'en', format: 'srt' }], 'C:/v/x.mkv');
  assert.deepEqual(a.map((t) => t.lang), ['ja', 'en']);
  assert.deepEqual(a[0].local, { video: 'C:/v/x.mkv', name: 'x.ja.srt' });
  const b = localTracks([{ name: 'x.srt', lang: '', format: 'srt' }], 'C:/v/x.mkv');
  assert.equal(b[0].lang, 'ja');
  const c = localTracks([{ name: 'x.srt', lang: '', format: 'srt' }, { name: 'x.en.srt', lang: 'en', format: 'srt' }], 'p');
  assert.equal(c[0].lang, '', 'with a labelled sibling, the unlabelled one stays unknown');
  assert.deepEqual(localTracks(undefined, 'p'), []);
});
