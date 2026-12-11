import test from 'node:test';
import assert from 'node:assert/strict';
import { renderSubtitleResults } from '../subtitles-online.js';

const items = [
  { lang: 'ja', addon_id: 'jimaku', name: 'E06 <b>.ja.srt', entry: 'Hori-san', format: 'srt', size: 21208, episode: 6 },
  { lang: 'ja', addon_id: 'ajatt', name: 'E06.ass', entry: 'Hori-san to Miyamura-kun 2nd', format: 'ass', size: 100, episode: 6 },
];

test('each file shows its provider, its entry (to spot a wrong season), size and format, and is escaped', () => {
  const html = renderSubtitleResults({ items, notes: [] });
  assert.ok(html.includes('data-use="0"') && html.includes('data-use="1"'));
  assert.ok(html.includes('jimaku') && html.includes('ajatt') && html.includes('Hori-san to Miyamura-kun 2nd'));
  assert.ok(html.includes('21 Ko') && html.includes('SRT') && html.includes('ASS'));
  assert.ok(html.includes('E06 &lt;b&gt;.ja.srt') && !html.includes('<b>.ja'));
});

test('what each provider said is shown: missing key, wrong key, rate limit, failure', () => {
  const n = (status, message = null) => ({ provider: 'jimaku', status, message, count: 0 });
  assert.ok(renderSubtitleResults({ items: [], notes: [n('needs_key')] }).includes('clé API'));
  assert.ok(renderSubtitleResults({ items: [], notes: [n('bad_key')] }).includes('refusé'));
  assert.ok(renderSubtitleResults({ items: [], notes: [n('rate_limited')] }).includes('limite'));
  assert.ok(renderSubtitleResults({ items: [], notes: [{ provider: 'ajatt', status: 'error', message: 'HTTP 503 <x>', count: 0 }] }).includes('HTTP 503 &lt;x&gt;'));
  assert.ok(!renderSubtitleResults({ items: [], notes: [n('ok')] }).includes('undefined'));
});

test('no file is said plainly', () => {
  assert.ok(renderSubtitleResults({ items: [], notes: [] }).includes('Aucun fichier trouvé'));
});
