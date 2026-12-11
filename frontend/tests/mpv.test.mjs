import test from 'node:test';
import assert from 'node:assert/strict';
import { createMpvPlayer, parseTracks, isJapanese } from '../mpv.js';

function harness() {
  let cb; const calls = [];
  const p = createMpvPlayer({ listen: (f) => { cb = f; return () => { cb = null; }; }, call: async (a, args) => { calls.push([a, args]); return true; } });
  return { p, calls, send: (m) => cb && cb(m), prop: (name, value) => cb({ event: 'property', name, value }) };
}

test('tracks are parsed from mpv\'s JSON and labelled', () => {
  const t = parseTracks(JSON.stringify([
    { id: 1, type: 'video' },
    { id: 1, type: 'sub', lang: 'jpn', codec: 'ass', selected: true },
    { id: 2, type: 'sub', lang: 'eng', codec: 'subrip', title: 'Dialogue' },
    { id: 3, type: 'sub', external: true, title: 'jimaku', codec: 'subrip' },
    { id: 1, type: 'audio', lang: 'jpn' }]));
  assert.equal(t.sub.length, 3);
  assert.equal(t.audio.length, 1);
  assert.deepEqual(t.sub.map((s) => s.id), [1, 2, 3]);
  assert.ok(t.sub[0].selected && t.sub[0].label.includes('JPN') && t.sub[0].label.includes('ASS'));
  assert.ok(t.sub[1].label.includes('SRT') && t.sub[1].label.includes('Dialogue'));
  assert.ok(t.sub[2].label.includes('externe') && t.sub[2].label.includes('sans langue'));
  assert.deepEqual(parseTracks('not json'), { sub: [], audio: [] });
  assert.deepEqual(parseTracks(null), { sub: [], audio: [] });
});

test('Japanese is recognised by its codes', () => {
  assert.ok(isJapanese('jpn') && isJapanese('JA') && isJapanese('jp'));
  assert.ok(!isJapanese('eng') && !isJapanese('') && !isJapanese(undefined));
});

test('playback state follows the events and behaves like a video element', () => {
  const { p, prop } = harness();
  const seen = [];
  for (const e of ['timeupdate', 'pause', 'play', 'seeked', 'ended']) p.addEventListener(e, () => seen.push(e));
  prop('duration', '1440.5'); prop('time-pos', '12.25'); prop('pause', 'no');
  assert.equal(p.duration, 1440.5); assert.equal(p.currentTime, 12.25); assert.equal(p.paused, false);
  prop('pause', 'yes'); assert.ok(p.paused && seen.includes('pause'));
  prop('time-pos', '300'); assert.ok(seen.includes('seeked'), 'a jump is a seek');
  prop('eof-reached', 'yes'); prop('eof-reached', 'yes');
  assert.equal(seen.filter((e) => e === 'ended').length, 1, 'ended fires once');
  prop('time-pos', 'garbage'); assert.equal(p.currentTime, 300, 'an unusable value changes nothing');
});

test('the subtitle line comes from mpv, joined on one line, with the second track when there is one', () => {
  const { p, prop } = harness();
  let redraws = 0; p.addEventListener('timeupdate', () => redraws++);
  assert.equal(p.line(), null);
  prop('sub-text', '猫が好きです。\n二行目');
  assert.deepEqual(p.line(), { primary: '猫が好きです。 二行目', secondary: null });
  prop('secondary-sub-text', 'I like cats.');
  assert.equal(p.line().secondary, 'I like cats.');
  assert.ok(redraws >= 2, 'a new line redraws even while paused');
  prop('sub-text', null); assert.equal(p.line(), null, 'no text, no line');
});

test('commands go to the shell with checked shapes', async () => {
  const { p, calls } = harness();
  p.currentTime = 42; p.playbackRate = 0.75; p.pause(); p.play(); p.setTrack('sid', 2); p.setTrack('secondary-sid', null); p.abLoop(1, 2);
  await p.addSubtitle('https://x/y.srt', 'srt', 'jimaku'); await p.close();
  assert.deepEqual(calls.map((c) => c[0]), ['seek', 'speed', 'pause', 'pause', 'track', 'track', 'ab_loop', 'subtitle_add', 'close']);
  assert.deepEqual(calls[0][1], { seconds: 42, absolute: true });
  assert.deepEqual(calls[4][1], { kind: 'sid', id: 2 });
  assert.deepEqual(calls[5][1], { kind: 'secondary-sid', id: null });
});

test('errors from the player or the shell are events, not exceptions; closing is reported', async () => {
  let cb; const errors = []; let closed = false;
  const p = createMpvPlayer({ listen: (f) => { cb = f; return () => {}; }, call: async () => { throw 'refusé'; } });
  p.addEventListener('error', (e) => errors.push(e)); p.addEventListener('closed', () => { closed = true; });
  p.pause(); await new Promise((r) => setTimeout(r, 5));
  cb({ event: 'end', eof: false, error: 'loading failed' }); cb({ event: 'closed' });
  assert.deepEqual(errors, ['refusé', 'loading failed']); assert.ok(closed);
});
