#!/usr/bin/env node
// Headless end-to-end test of the WebAssembly build of the core, in Node.js (NOT a browser — see web/ for the browser page).
//   wasm-pack build crates/web --target web --release --out-dir pkg   &&   node scripts/wasm-smoke-test.mjs
// Exercises: WasmClock, WasmEventSink, WasmHttpClient (fetch against a local server), WasmStorageBackend (in memory and
// through a JS persistence adapter standing in for OPFS), and the command layer: install an addon, query sources and
// subtitles, load a dictionary, verify licences (offline, Ed25519), free backup with an expired licence.
import { readFileSync } from 'node:fs';
import http from 'node:http';
import crypto from 'node:crypto';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const pkg = process.env.WASM_PKG || path.join(root, 'crates/web/pkg');
const lib = await import(pathToFileURL(path.join(pkg, 'immersion_web.js')).href);
await lib.default({ module_or_path: readFileSync(path.join(pkg, 'immersion_web_bg.wasm')) });

let passed = 0, failed = 0;
const check = (name, ok, detail = '') => { (ok ? passed++ : failed++); console.log(`  [${ok ? 'PASS' : 'FAIL'}] ${name}${detail ? ' — ' + detail : ''}`); };
const j = async (cmd, args = {}) => JSON.parse(await lib.invoke(cmd, JSON.stringify(args)));
const fails = async (cmd, args = {}) => { try { await lib.invoke(cmd, JSON.stringify(args)); return null; } catch (e) { return String(e); } };

// ---------------------------------------------------------------- licence helpers (same format as licensing::issue)
const devDir = path.join(root, 'crates/app-tauri/dev-keys');
const pub = readFileSync(path.join(devDir, 'DEV_license_public.key'), 'utf8').trim();
const seed = Buffer.from(readFileSync(path.join(devDir, 'DEV_license_secret.key'), 'utf8').trim(), 'base64');
const privKey = crypto.createPrivateKey({ key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), seed]), format: 'der', type: 'pkcs8' });
const b64u = (b) => Buffer.from(b).toString('base64url');
const issue = (plan, expiresAt) => {
  const payload = Buffer.from(JSON.stringify({ v: 1, license_id: 'L-smoke', plan, issued_at: 1_700_000_000, expires_at: expiresAt, machine_ids: [] }));
  return `IMS1.${b64u(payload)}.${b64u(crypto.sign(null, payload, privKey))}`;
};
const now = Math.floor(Date.now() / 1000);

// ---------------------------------------------------------------- a local server standing for an addon, a video host and a slow host
const hits = [];
const server = http.createServer((req, res) => {
  hits.push(req.url);
  const send = (code, body, type = 'application/json') => { res.writeHead(code, { 'content-type': type, 'access-control-allow-origin': '*' }); res.end(body); };
  const base = `http://127.0.0.1:${server.address().port}`;
  if (req.url.startsWith('/mappings')) return send(200, JSON.stringify({ data: [] })); // id mapping service: no counterpart
  if (req.url === '/addon/manifest.json') return send(200, JSON.stringify({ id: 'com.example.web-smoke', version: '1.0.0', name: 'Web smoke addon', types: ['anime'], resources: ['stream', 'subtitles'] }));
  if (req.url.startsWith('/addon/stream/')) return send(200, JSON.stringify({ streams: [{ name: '480p test', title: 'local test file', url: `${base}/media/test.mp4` }, { name: '1080p hash', infoHash: '0000000000000000000000000000000000000000' }] }));
  if (req.url.startsWith('/addon/subtitles/')) return send(200, JSON.stringify({ subtitles: [{ id: 'ja', lang: 'ja', url: `${base}/subs/ja.srt` }, { id: 'en', lang: 'en', url: `${base}/subs/en.srt` }] }));
  if (req.url === '/subs/ja.srt') return send(200, '1\n00:00:01,000 --> 00:00:03,000\nこんにちは世界\n', 'text/plain; charset=utf-8');
  if (req.url === '/subs/en.srt') return send(200, '1\n00:00:01,000 --> 00:00:03,000\nHello world\n', 'text/plain');
  if (req.url === '/media/test.mp4') return send(200, Buffer.alloc(2048, 7), 'video/mp4');
  if (req.url === '/big') return send(200, Buffer.alloc(100_000, 1), 'application/octet-stream');
  if (req.url === '/slow') return setTimeout(() => send(200, 'late'), 1500);
  send(404, '{}');
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));
const base = `http://127.0.0.1:${server.address().port}`;

console.log(`WASM package: ${pkg}  (core ${lib.core_version()}, ${(readFileSync(path.join(pkg, 'immersion_web_bg.wasm')).length / 1024).toFixed(0)} KiB)`);

console.log('== T4 WasmClock');
const t = lib.clock_now_ms();
check('Date.now() through the clock', Math.abs(t - Date.now()) < 2000, `${Math.round(t - Date.now())} ms apart`);
const slept = await lib.clock_sleep(60);
check('sleep() waits (setTimeout)', slept >= 50 && slept < 1000, `${slept} ms`);

console.log('== T5 WasmEventSink');
const received = [];
lib.emit_test_events((name, payload) => received.push([name, JSON.parse(payload).n]), 3);
check('three events reach the JS callback, in order', JSON.stringify(received) === JSON.stringify([['test-event', 0], ['test-event', 1], ['test-event', 2]]), JSON.stringify(received));

console.log('== T6 WasmHttpClient (fetch; no CORS in Node.js)');
let r = JSON.parse(await lib.http_get_for_test(`${base}/subs/en.srt`, 2000, 1e6));
check('200 + body parsed', r.status === 200 && r.body.includes('Hello world'));
r = JSON.parse(await lib.http_get_for_test(`${base}/nothing`, 2000, 1e6));
check('HTTP status is returned, not thrown', r.status === 404);
check('timeout → "timeout"', (await lib.http_get_for_test(`${base}/slow`, 300, 1e6).catch((e) => String(e))) === 'timeout');
check('size limit → TooLarge', String(await lib.http_get_for_test(`${base}/big`, 2000, 1000).catch((e) => e)).includes('too large'));
check('network error is reported', String(await lib.http_get_for_test('http://127.0.0.1:1/', 2000, 1e6).catch((e) => e)).includes('network error'));

console.log('== init_core: first run, no network (C1)');
const store = new Map();            // stands for OPFS: collection -> JSON text
const adapter = { load: async (c) => store.get(c) ?? null, save: async (c, json) => { store.set(c, json); } };
const events = [];
const before = hits.length;
await lib.invoke('app_status', '{}').catch(() => {});
check('invoke before init_core is a clear error', String(await fails('app_status')).includes('init_core'));
const config = { licensePublicKey: pub, storage: adapter, onEvent: (n, p) => events.push([n, p]), dictManifestUrl: `${base}/dict/manifest.json`, idMapEndpoint: base, devKeys: true };
check('a bad public key is refused', (await lib.init_core({ licensePublicKey: 'abc' }).then(() => null, (e) => String(e))) !== null);
await lib.init_core(config);
let st = await j('app_status');
check('licence: none; 12 free features; no Supporter feature enabled', st.license.state === 'none' && st.core_features.length === 12 && st.features.every((f) => !f.enabled));
check('C4 text present', st.support_notice.fr === "Vous soutenez l'application et son développement. Vous n'achetez pas de contenu.");
check('empty first run: no addon, no library, no dictionary', (await j('addons_list')).length === 0 && (await j('library_items')).length === 0 && (await j('dict_status')).installed === null);
check('init made no network request', hits.length === before);

console.log('== addon: install, sources, subtitles, local video via the mock');
const m = await j('install_addon', { url: `${base}/addon` });
check('manifest validated and installed', m.id === 'com.example.web-smoke');
check('bad URL refused', (await fails('install_addon', { url: 'ftp://x/y' })) !== null);
const s = await j('anime_streams', { anilistId: 42 });
check('1 addon queried, 2 sources, the hash source is not playable', s.queried === 1 && s.outcome.all.length === 2 && s.outcome.views.filter((v) => !v.playable).length === 1);
const playable = s.outcome.all.find((x) => x.url);
const video = await fetch(playable.url);
check('the playable URL serves the (mock) video bytes', video.status === 200 && (await video.arrayBuffer()).byteLength === 2048);
const subs = await j('anime_subtitles', { anilistId: 42 });
check('two subtitle tracks', subs.items.length === 2);
const cues = await j('subtitles_load', { url: subs.items[0].url, secondaryUrl: subs.items[1].url });
check('bilingual cue: JP + EN', cues[0].primary === 'こんにちは世界' && cues[0].secondary === 'Hello world');

console.log('== dictionary (free) + persistence through the storage adapter');
const dict = JSON.stringify({ words: [
  { id: 1, kanji: [{ common: true, text: '日本語' }], kana: [{ text: 'にほんご' }], sense: [{ partOfSpeech: ['n'], gloss: [{ lang: 'eng', text: 'Japanese (language)' }] }] },
  { id: 2, kanji: [{ common: true, text: '食べる' }], kana: [{ text: 'たべる' }], sense: [{ partOfSpeech: ['v1'], gloss: [{ lang: 'eng', text: 'to eat' }] }] }] });
check('lookup before install: installed=false', (await j('dictionary_lookup', { text: '日本語', charIdx: 0 })).installed === false);
check('load_dictionary → 2 entries', (await j('load_dictionary', { json: dict, version: 'smoke' })).entries === 2);
let hit = await j('dictionary_lookup', { text: 'これは日本語です', charIdx: 3 });
check('click lookup finds 日本語 (にほんご)', hit.entry.expression === '日本語' && hit.entry.reading === 'にほんご');
hit = await j('dictionary_lookup', { text: '食べたい', charIdx: 0 });
check('inflected verb resolves to its dictionary form (free)', hit.entry.expression === '食べる');
check('grammar analysis is a locked Supporter feature', (await fails('sentence_analysis', { text: '日本語', charIdx: 0 })) === 'supporter_feature:grammar_analysis');
check('data reached the persistence adapter (OPFS stand-in)', store.has('dict_terms') && store.has('dict_meta') && store.has('addons'));
await lib.init_core(config);   // "reload the page": same adapter, empty memory
check('after a reload the addon and the dictionary are still there', (await j('addons_list')).length === 1 && (await j('dict_status')).installed.entries === 2);

console.log('== licence: offline Ed25519 verification, gating, free data export');
const lifetime = issue('supporter_lifetime', null);
check('lifetime licence → active', (await j('check_license', { token: lifetime })).state === 'active');
check('monthly licence expired 4 days ago → expired', (await j('check_license', { token: issue('supporter_monthly', now - 4 * 86400) })).state === 'expired');
check('monthly licence expired 2 days ago → still active (3-day grace)', (await j('check_license', { token: issue('supporter_monthly', now - 2 * 86400) })).state === 'active');
check('tampered token → invalid', (await j('check_license', { token: lifetime.slice(0, -4) + 'AAAA' })).state === 'invalid');
check('Supporter command locked without a licence', (await fails('profile_create', { name: 'A' })) === 'supporter_feature:multiple_profiles');
await j('license_activate', { token: lifetime });
check('after activation the same command works', (await j('profile_create', { name: 'A', jlptLevel: 3 })).name === 'A');
const an = await j('sentence_analysis', { text: '日本語を食べている', charIdx: 0 });
check('grammar analysis unlocked (tokens + structure)', an.tokens.length > 0 && an.points.some((p) => p.id === 'te_iru'));
await lib.init_core(config);
check('the licence survives a reload', (await j('app_status')).license.state === 'active');
await j('license_deactivate');
await j('license_activate', { token: issue('supporter_monthly', now - 10 * 86400) });
st = await j('app_status');
check('expired licence: advanced features off', st.license.state === 'expired' && st.features.every((f) => !f.enabled));
const card = { word: '日本語', reading: 'にほんご', meaning: 'Japanese', sentence: '日本語を話す。', timestamp_secs: 3.5, series: 'S', jlpt: 3 };
await j('flashcard_add', { card });
check('word-saved event emitted to the host', events.some(([n]) => n === 'word-saved'));
const csv = await j('backup_export', { format: 'csv' }), json = await j('backup_export', { format: 'json' });
check('expired licence: raw CSV + JSON export still free (C3)', csv.count === 1 && csv.content.startsWith('word,reading') && json.content.includes('immersion-flashcards'));
await j('flashcard_delete', { id: 1 });
check('expired licence: raw import still free (C3)', (await j('backup_import', { text: csv.content })).added === 1);
check('Anki-formatted export is locked', (await fails('anki_export', { deck: 'd' })) === 'supporter_feature:anki_export');
check('bilingual subtitles and the dictionary still work (C3)', (await j('subtitles_load', { url: subs.items[0].url, secondaryUrl: subs.items[1].url }))[0].secondary === 'Hello world' && (await j('dictionary_lookup', { text: '日本語', charIdx: 0 })).entry !== null);
check('unknown command → plain error', (await fails('nope')).includes('unknown command'));

server.close();
console.log(`\nSUMMARY: ${passed}/${passed + failed} passed` + (failed ? ` — ${failed} FAILED` : ''));
console.log('Environment: Node.js ' + process.version + ' (not a browser; OPFS is replaced by an in-memory adapter).');
process.exit(failed ? 1 : 0);
