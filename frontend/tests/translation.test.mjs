import test from 'node:test';
import assert from 'node:assert/strict';
import { renderOverlay, shouldAutoTranslate, renderTranslationSettings, consentText } from '../translation.js';

const line = { primary: '今日はいい天気ですね。', secondary: null };
const off = { machine: false, auto: false, provider: 'MyMemory', target: 'fr' };
const on = { ...off, machine: true };

test('a switched-off overlay or an empty moment draws nothing', () => {
  assert.equal(renderOverlay({ enabled: false, line, prefs: on, result: { text: 'x' } }), '');
  assert.equal(renderOverlay({ enabled: true, line: null, prefs: on }), '');
  assert.equal(renderOverlay({ enabled: true, line: { primary: '  ' }, prefs: on }), '');
});

test('a second-language track is used first, offline, even when machine translation is allowed', () => {
  const html = renderOverlay({ enabled: true, line: { ...line, secondary: 'Beau temps <b>!</b>' }, prefs: on, result: null });
  assert.ok(html.includes('data-source="track"') && html.includes('Beau temps &lt;b&gt;!&lt;/b&gt;'), 'and it is escaped');
  assert.ok(!html.includes('data-tr='));
  assert.equal(shouldAutoTranslate({ enabled: true, line: { ...line, secondary: 'x' }, prefs: { ...on, auto: true }, result: null }), false, 'nothing is sent when a track exists');
});

test('without consent nothing is translated: the overlay offers to enable it and says so', () => {
  const html = renderOverlay({ enabled: true, line, prefs: off, result: null });
  assert.ok(html.includes('data-tr="enable"') && !html.includes('data-tr="ask"'));
  assert.equal(shouldAutoTranslate({ enabled: true, line, prefs: { ...off, auto: true }, result: null }), false);
});

test('with consent, the manual mode waits for a click and the automatic mode asks by itself, once', () => {
  assert.ok(renderOverlay({ enabled: true, line, prefs: on, result: null }).includes('data-tr="ask"'));
  assert.equal(shouldAutoTranslate({ enabled: true, line, prefs: on, result: null }), false, 'manual mode');
  const auto = { ...on, auto: true };
  assert.equal(shouldAutoTranslate({ enabled: true, line, prefs: auto, result: null }), true);
  assert.equal(shouldAutoTranslate({ enabled: true, line, prefs: auto, result: { loading: true } }), false, 'already on its way');
  assert.equal(shouldAutoTranslate({ enabled: true, line, prefs: auto, result: { error: 'x' } }), false, 'a failure is not retried in a loop');
  assert.equal(shouldAutoTranslate({ enabled: false, line, prefs: auto, result: null }), false);
});

test('results, waiting and errors are drawn, escaped, with a retry on errors', () => {
  assert.ok(renderOverlay({ enabled: true, line, prefs: on, result: { text: 'Il fait <i>beau</i>' } }).includes('Il fait &lt;i&gt;beau&lt;/i&gt;'));
  assert.ok(renderOverlay({ enabled: true, line, prefs: on, result: { loading: true } }).includes('Traduction…'));
  const err = renderOverlay({ enabled: true, line, prefs: on, result: { error: 'Quota épuisé' } });
  assert.ok(err.includes('Quota épuisé') && err.includes('data-tr="ask"'));
});

test('the consent text names the service, what is sent and what is not, and the limits', () => {
  const t = consentText('MyMemory');
  for (const part of ['MyMemory', 'api.mymemory.translated.net', 'texte de cette phrase', 'jamais la vidéo', 'quota', 'retirer']) assert.ok(t.includes(part), part);
});

test('the settings show the automatic mode and the withdrawal only once the user has accepted', () => {
  assert.ok(!renderTranslationSettings(off).includes('tr-auto') && !renderTranslationSettings(off).includes('tr-revoke'));
  const h = renderTranslationSettings({ ...on, auto: true, target: 'de' });
  assert.ok(h.includes('id="tr-auto" checked') && h.includes('tr-revoke') && h.includes('<option value="de" selected>'));
});
