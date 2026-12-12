import test from 'node:test';
import assert from 'node:assert/strict';
import { renderSources } from '../sources.js';

const P2P = "Source lisible uniquement dans l'application de bureau";
const outcome = {
  all: [{}, {}, {}],
  meta: [{ resolution: 1080, codec: 'h265' }, { resolution: 2160 }, { resolution: 720 }],
  views: [
    { label: '1080p HEVC', addon_id: 'a', playable: true, disabled_reason: null },
    { label: '2160p HEVC', addon_id: 'a', playable: false, engine: true, disabled_reason: P2P },
    { label: '720p', addon_id: 'b', playable: true, disabled_reason: null },
  ],
  shown: [0, 1, 2],
  locked: false,
};

test('without a local engine (web) an infoHash source is listed, disabled, explained and not clickable', () => {
  const html = renderSources(outcome);
  assert.match(html, /source disabled/);
  assert.match(html, /aria-disabled="true"/);
  assert.ok(html.includes(P2P));
  assert.match(html, /<button disabled/);
  assert.ok(!html.includes('data-play="1"'), 'no play handler on the unsupported source');
  assert.ok(html.includes('data-play="0"') && html.includes('data-play="2"'));
});

test('with the local engine (desktop) an infoHash source is playable like the others', () => {
  const html = renderSources(outcome, { engine: true });
  assert.ok(html.includes('data-play="1"'), 'the hash source has a play handler');
  assert.ok(!html.includes('source disabled') && !html.includes(P2P));
  assert.match(html, /class="panel source engine"/);
});

test('a malformed hash stays disabled even with the engine', () => {
  const o = { ...outcome, views: outcome.views.map((v, i) => (i === 1 ? { ...v, engine: false, disabled_reason: 'Source sans adresse lisible' } : v)) };
  const html = renderSources(o, { engine: true });
  assert.ok(!html.includes('data-play="1"') && html.includes('Source sans adresse lisible'));
});

test('an unsupported source is still listed when filters hide others, and show-all restores everything', () => {
  const filtered = { ...outcome, shown: [1] };
  const html = renderSources(filtered);
  assert.ok(html.includes(P2P));
  assert.ok(!html.includes('data-play="0"'));
  assert.match(html, /Voir toutes les sources \(2 masquées\)/);
  const all = renderSources(filtered, { showAll: true });
  assert.ok(all.includes('data-play="0"') && all.includes('data-play="2"'));
});

test('an empty result says so instead of failing silently', () => {
  assert.match(renderSources({ ...outcome, shown: [] }), /Aucune source ne correspond/);
});

test('labels are escaped', () => {
  const o = { ...outcome, views: [{ ...outcome.views[0], label: '<img onerror=x>' }, ...outcome.views.slice(1)] };
  assert.ok(!renderSources(o).includes('<img onerror'));
});

test('the number of seeders and the size are shown on each source', () => {
  const o = { ...outcome, meta: [{ resolution: 1080, seeders: 42, size: 1.4e9 }, { resolution: 2160, seeders: 1 }, { resolution: 720 }] };
  const html = renderSources(o, { engine: true });
  assert.ok(html.includes('42 seeders') && html.includes('1.4 Go'));
  assert.ok(html.includes('1 seeder') && !html.includes('1 seeders'));
  assert.ok(!/undefined|null|NaN/.test(html), 'a missing number is not drawn');
});

test('a source with zero seeders is shown and warned about, not hidden', () => {
  const o = { ...outcome, meta: [{ resolution: 1080, seeders: 0 }, {}, {}] , views: outcome.views.map((v, i) => (i === 0 ? { ...v, playable: false, engine: true } : v)) };
  const html = renderSources(o, { engine: true });
  assert.ok(html.includes('0 seeder') && html.includes('data-play="0"') && html.includes('risque de ne pas démarrer'));
});

test('raw releases are marked as usable for Japanese subtitles, hard-subbed ones are warned about', () => {
  const o = { ...outcome, meta: [{ resolution: 1080, subs: 'raw' }, { resolution: 1080, subs: 'hard' }, { resolution: 1080 }] };
  const html = renderSources(o, { engine: true });
  assert.equal((html.match(/sans sous-titres incrustés/g) || []).length, 1);
  assert.equal((html.match(/>sous-titres incrustés</g) || []).length, 1);
  assert.match(html, /Sous-titres en ligne/);
});
