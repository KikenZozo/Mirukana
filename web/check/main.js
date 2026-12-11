// Minimal browser exercise of the WASM core (same commands as scripts/wasm-smoke-test.mjs). No UI.
// Results go to the page and to `window.__results` / the console (the headless test reads them).
import init, { init_core, invoke } from '../../crates/web/pkg/immersion_web.js';
import { opfsAdapter } from '../storage-opfs.js';

const results = { pass: 0, fail: 0, items: [], done: false };
window.__results = results;
const log = document.getElementById('log');
const check = (name, ok, detail = '') => {
  results[ok ? 'pass' : 'fail']++;
  results.items.push({ name, ok: !!ok, detail });
  const li = document.createElement('li');
  li.className = ok ? 'pass' : 'fail';
  li.textContent = name + (detail ? ' — ' + detail : '');
  log.appendChild(li);
  console[ok ? 'log' : 'error'](`[${ok ? 'PASS' : 'FAIL'}] ${name}${detail ? ' — ' + detail : ''}`);
};
const j = async (cmd, args = {}) => JSON.parse(await invoke(cmd, JSON.stringify(args)));
const fails = async (cmd, args = {}) => { try { await invoke(cmd, JSON.stringify(args)); return null; } catch (e) { return String(e); } };

async function main() {
  const params = new URLSearchParams(location.search);
  const phase = params.get('phase') || 'first';           // "first" then "reload" (after a page reload: persistence)
  await init();
  const storage = opfsAdapter('immersion-test');
  if (phase === 'first') await storage.clear();
  // With scripts/wasm-browser-test.mjs the page also has mock addons and licence tokens; served by a plain static server
  // (python -m http.server) it runs the checks that need neither (the public key below is the labelled DEV key).
  const probe = await fetch('/token/public').catch(() => null);
  const full = !!probe && probe.ok;
  const pub = full ? await probe.text() : 'zDCUZMSBjaTfFmEwVtiSMmdnEoPwl2XlVCUCn0flNZU=';
  if (!full) document.getElementById('status').textContent = 'Serveur de test absent : seules les vérifications autonomes sont exécutées.';
  const events = [];
  await init_core({ licensePublicKey: pub.trim(), storage, onEvent: (n, p) => events.push([n, p]), devKeys: true, idMapEndpoint: location.origin });

  if (phase === 'first') {
    const st = await j('app_status');
    check('first run: no licence, 12 free features, nothing enabled', st.license.state === 'none' && st.core_features.length === 12 && st.features.every((f) => !f.enabled));
    check('first run: empty (no addon, no dictionary)', (await j('addons_list')).length === 0 && (await j('dict_status')).installed === null);

    if (full) {
    const m = await j('install_addon', { url: location.origin + '/addon' });
    check('addon installed from the same origin (no CORS involved)', m.id === 'com.example.browser-smoke');
    const s = await j('anime_streams', { anilistId: 42 });
    check('sources: 2, the hash one is not playable', s.outcome.all.length === 2 && s.outcome.views.filter((v) => !v.playable).length === 1);
    const subs = await j('anime_subtitles', { anilistId: 42 });
    const cues = await j('subtitles_load', { url: subs.items[0].url, secondaryUrl: subs.items[1].url });
    check('bilingual subtitles', cues[0].primary === 'こんにちは世界' && cues[0].secondary === 'Hello world');

    // a different origin WITHOUT Access-Control-Allow-Origin: the documented CORS limitation
    const other = await fetch('/other-origin').then((r) => r.text());
    const cors = await fails('install_addon', { url: other.trim() });
    check('CORS: an addon on another origin without CORS headers is refused with an error', cors !== null, cors);
    const ok = await j('install_addon', { url: (await fetch('/other-origin-cors').then((r) => r.text())).trim() });
    check('CORS: the same addon WITH Access-Control-Allow-Origin works', ok.id === 'com.example.cors-addon');
    }

    const dict = JSON.stringify({ words: [{ id: 1, kanji: [{ common: true, text: '日本語' }], kana: [{ text: 'にほんご' }], sense: [{ partOfSpeech: ['n'], gloss: [{ lang: 'eng', text: 'Japanese (language)' }] }] }] });
    await j('load_dictionary', { json: dict, version: 'browser' });
    const hit = await j('dictionary_lookup', { text: 'これは日本語', charIdx: 3 });
    check('dictionary lookup', hit.entry && hit.entry.expression === '日本語');

    if (full) {
    check('licence: lifetime token verified offline in the browser', (await j('check_license', { token: await (await fetch('/token/lifetime')).text() })).state === 'active');
    check('licence: expired monthly token', (await j('check_license', { token: await (await fetch('/token/expired')).text() })).state === 'expired');
    await j('license_activate', { token: await (await fetch('/token/lifetime')).text() });
    }
    check('an invalid licence is refused offline', (await j('check_license', { token: 'IMS1.x.y' })).state === 'invalid');
    await j('flashcard_add', { card: { word: '日本語', reading: 'にほんご', meaning: 'Japanese', sentence: '日本語。', series: 'S' } });
    check('word-saved event reaches the page', events.some(([n]) => n === 'word-saved'));
  } else {
    // after a full page reload: everything comes back from OPFS
    if (full) {
    check('after reload: the addons are still installed (OPFS)', (await j('addons_list')).length === 2);
    check('after reload: the licence is still active', (await j('app_status')).license.state === 'active');
    }
    check('after reload: the dictionary is still installed', (await j('dict_status')).installed.entries === 1);
    check('after reload: the flashcard is still there', (await j('flashcards_list'))[0].word === '日本語');
    const files = [];
    for await (const [name] of await (await navigator.storage.getDirectory()).getDirectoryHandle('immersion-test')) files.push(name);
    check('OPFS holds one JSON file per collection', files.includes('dict_terms.json') && files.includes('flashcards.json'), files.sort().join(', '));
  }
  results.done = true;
  document.getElementById('status').textContent = `${results.pass} réussi(s), ${results.fail} échec(s)`;
}

main().catch((e) => { check('page crashed', false, String(e && e.stack || e)); results.done = true; });
