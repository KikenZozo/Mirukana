#!/usr/bin/env node
// End-to-end test of the minimal web UI in a REAL browser (Playwright). Usage: node web/tests/web-e2e.mjs [chromium|firefox]
// Needs `node scripts/build_web.mjs --dev` first. Three local mock servers stand in for AniList, an addon and the dictionary host.
import http from 'node:http';
import crypto from 'node:crypto';
import { readFileSync, existsSync, mkdirSync } from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { execSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const require = createRequire(import.meta.url);
let playwright;
try { playwright = require('playwright'); } catch { playwright = require(path.join(execSync('npm root -g').toString().trim(), 'playwright')); }
const browserName = process.argv[2] || 'chromium';
const shots = process.env.SHOTS_DIR; // when set, screenshots of the four screens are written there
const dist = path.join(root, 'web/dist');
if (!existsSync(path.join(dist, 'index.html'))) { console.error('web/dist missing: run node scripts/build_web.mjs --dev'); process.exit(1); }

let failed = 0;
const check = (name, ok, extra = '') => { console.log(`${ok ? 'ok  ' : 'FAIL'} ${name}${ok ? '' : ' ' + extra}`); if (!ok) failed++; };

const MIME = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json', '.css': 'text/css' };
const listen = (h) => new Promise((r) => { const s = http.createServer(h); s.listen(0, '127.0.0.1', () => r(s)); });
const video = readFileSync(path.join(root, 'web/tests/fixtures/test.webm'));

const W = (i, kanji, kana, gloss) => ({ id: String(i), kanji: kanji ? [{ common: true, text: kanji }] : [], kana: [{ common: true, text: kana }], sense: [{ partOfSpeech: ['n'], gloss: [{ lang: 'eng', text: gloss }] }] });
const makeDict = (extra) => {
  const words = [W(1, '日本語', 'にほんご', 'Japanese (language)'), W(2, '字幕', 'じまく', 'subtitles')];
  for (let i = 0; i < extra; i++) words.push(W(1000 + i, `語${i}`, `ご${i}`, `word number ${i}`));
  return Buffer.from(JSON.stringify({ version: 'mock', languages: ['eng'], words }));
};
const ASS = `[Script Info]\nScriptType: v4.00+\n\n[V4+ Styles]\nFormat: Name, Fontname\nStyle: Default,Arial\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:00.20,0:00:01.50,Default,,0,0,0,,{\\an8}こんにちは\\N世界\n`;

function mockServices(dictBuf) {
  const hits = [];
  const sha = crypto.createHash('sha256').update(dictBuf).digest('hex');
  let base = '';
  const handler = (req, res) => {
    const cors = { 'access-control-allow-origin': '*', 'access-control-allow-headers': '*', 'access-control-allow-methods': 'GET,POST,OPTIONS' };
    const send = (c, b, type = 'application/json', extra = {}) => { res.writeHead(c, { 'content-type': type, ...cors, ...extra }); res.end(b); };
    if (req.method === 'OPTIONS') return send(204, '');
    const u = req.url.split('?')[0];
    hits.push(`${req.method} ${u}`);
    if (req.method === 'POST' && u === '/anilist') {
      req.resume();
      return send(200, JSON.stringify({ data: { Page: { media: [{ id: 7, title: { romaji: 'Mock Anime', english: 'Mock Anime', native: 'モックアニメ' }, coverImage: { large: `${base}/cover.svg` }, description: 'Titre factice pour le test.', genres: ['Drama'], tags: [], seasonYear: 2024, format: 'TV', episodes: 12, averageScore: 80 }] } } }));
    }
    if (u === '/mappings') return send(200, JSON.stringify({ data: [] })); // id mapping service: no counterpart
    if (u === '/cover.svg') return send(200, '<svg xmlns="http://www.w3.org/2000/svg" width="200" height="300"><rect width="200" height="300" fill="#456"/></svg>', 'image/svg+xml');
    if (u === '/addon/manifest.json') return send(200, JSON.stringify({ id: 'com.example.e2e', version: '1.0.0', name: 'Addon E2E', types: ['anime'], resources: ['stream', 'subtitles'] }));
    if (u.startsWith('/addon/stream/')) return send(200, JSON.stringify({ streams: [{ name: 'webm', title: 'fichier de test', url: `${base}/media/test.webm` }, { name: 'torrent', infoHash: '0000000000000000000000000000000000000000' }] }));
    if (u.startsWith('/addon/subtitles/')) return send(200, JSON.stringify({ subtitles: [{ id: 'ja', lang: 'ja', url: `${base}/subs/ja.ass` }, { id: 'en', lang: 'en', url: `${base}/subs/en.srt` }] }));
    if (u === '/subs/ja.ass') return send(200, ASS, 'text/plain; charset=utf-8');
    if (u === '/subs/en.srt') return send(200, '1\n00:00:00,200 --> 00:00:01,500\nHello world\n', 'text/plain');
    if (u === '/media/test.webm') {
      const m = /bytes=(\d+)-(\d*)/.exec(req.headers.range || '');
      if (m) { const a = +m[1], b = m[2] ? +m[2] : video.length - 1; return send(206, video.subarray(a, b + 1), 'video/webm', { 'content-range': `bytes ${a}-${b}/${video.length}`, 'accept-ranges': 'bytes' }); }
      return send(200, video, 'video/webm', { 'accept-ranges': 'bytes' });
    }
    if (u === '/dict/manifest.json') return send(200, JSON.stringify({ version: '2027-01-01', url: `${base}/dict/jmdict.json`, sha256: sha, size_bytes: dictBuf.length, license: 'CC BY-SA 4.0', languages: ['eng'] }));
    if (u === '/dict/jmdict.json') return send(200, dictBuf);
    send(404, '{}');
  };
  return listen(handler).then((s) => { base = `http://127.0.0.1:${s.address().port}`; return { server: s, base, hits }; });
}

const staticServer = () => listen((req, res) => {
  const u = decodeURIComponent(req.url.split('?')[0]);
  const f = path.join(dist, u === '/' ? 'index.html' : u);
  if (!f.startsWith(dist) || !existsSync(f)) { res.writeHead(404); return res.end(); }
  res.writeHead(200, { 'content-type': MIME[path.extname(f)] || 'application/octet-stream' });
  res.end(readFileSync(f));
});

const browser = await playwright[browserName].launch(browserName === 'chromium' ? { args: ['--autoplay-policy=no-user-gesture-required'] } : {});
const text = (page, sel) => page.locator(sel).first().innerText();
const shot = async (page, name) => { if (shots) { mkdirSync(shots, { recursive: true }); await page.screenshot({ path: path.join(shots, `${name}.png`) }); } };
const nav = (page, view) => page.click(`button[data-view="${view}"]`);

// ============================================================ Scenario 1: the eight steps + CA11 (no request before an action)
console.log(`== [${browserName}] scenario: addon, catalogue, sources, video, dictionary, support`);
{
  const mock = await mockServices(makeDict(0));
  const app = await staticServer();
  const appUrl = `http://127.0.0.1:${app.address().port}`;
  const ctx = await browser.newContext({ viewport: { width: 1100, height: 760 } });
  const page = await ctx.newPage();
  const external = [];
  page.on('request', (r) => { if (!r.url().startsWith(appUrl) && !r.url().startsWith('data:') && !r.url().startsWith('blob:')) external.push(r.url()); });
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e)));

  await page.goto(`${appUrl}/?anilist=${encodeURIComponent(mock.base + '/anilist')}&dict=${encodeURIComponent(mock.base + '/dict/manifest.json')}&idmap=${encodeURIComponent(mock.base)}`);
  await page.waitForSelector('#trend');
  await page.waitForTimeout(500);
  check('1. page loads, core ready (Découvrir shown)', (await text(page, 'h1')) === 'Découvrir');
  check('CA11. no network request at load, before any user action', external.length === 0 && mock.hits.length === 0, JSON.stringify({ external, hits: mock.hits }));

  await nav(page, 'addons');
  await page.fill('#url', `${mock.base}/addon/manifest.json`);
  await page.click('#add button');
  await page.waitForSelector('#msg.good');
  check('2. mock addon installed from its URL', (await text(page, '#msg')).includes('Addon E2E'));
  await shot(page, 'addons');

  await nav(page, 'discover');
  await page.click('#trend');
  await page.waitForSelector('.card');
  check('3. AniList catalogue shows the poster grid', (await text(page, '.card')).includes('モックアニメ'));
  await page.waitForTimeout(300);
  await shot(page, 'discover');

  await page.click('.card');
  await page.waitForSelector('#watch');
  check('4. title page shown', (await text(page, 'h1')) === 'モックアニメ');
  await page.click('#watch');
  await page.waitForSelector('.source');
  const rows = await page.locator('.source').count();
  check('5. sources listed; infoHash greyed out like on desktop', rows === 2 && (await page.locator('.source.disabled').count()) === 1 && (await text(page, '.source.disabled .reason')).length > 5);
  await shot(page, 'sources');

  await page.click('[data-play]');
  await page.waitForSelector('video');
  await page.waitForFunction(() => { const v = document.querySelector('video'); return v && v.readyState >= 1 && v.duration > 1; }, null, { timeout: 20000 });
  check('6. video from the URL source loads (metadata, duration > 1 s)', true);
  await page.waitForFunction(() => /ja|en/.test(document.getElementById('subnote').textContent) && !/recherche/.test(document.getElementById('subnote').textContent), null, { timeout: 10000 });
  const note = await text(page, '#subnote');
  check('ASS subtitle converted to WebVTT with an explicit loss notice; SRT passes', /ASS/.test(note) && /perdus/.test(note) && /SRT/.test(note), note);
  check('subtitle tracks attached to <video>', (await page.locator('video track').count()) === 2);
  await shot(page, 'player');

  await nav(page, 'dictionary');
  await page.click('#get');
  await page.waitForSelector('#lookup', { timeout: 30000 });
  await page.fill('#word', '日本語');
  await page.click('#lookup button');
  await page.waitForSelector('#result .panel');
  check('7. dictionary installed and word found', (await text(page, '#result')).includes('Japanese'));
  await shot(page, 'dictionary');

  await nav(page, 'support');
  await page.waitForSelector('#c4');
  check('8. C4 text visible on Soutenir', (await text(page, '#c4')).includes('Vous n’achetez pas de contenu') || (await text(page, '#c4')).includes("Vous n'achetez pas de contenu"), await text(page, '#c4'));
  await page.click('#buy');
  check('simulated purchase says nothing is charged', (await text(page, '#buymsg')).includes('simulé'));
  await shot(page, 'support');
  check('no uncaught page error', errors.length === 0, errors.join(' | '));

  // reload: data persisted in OPFS (addon still installed)
  await page.reload();
  await page.waitForSelector('#trend');
  await nav(page, 'addons');
  await page.waitForSelector('#list .panel');
  check('addon persisted across a reload (OPFS)', (await text(page, '#list')).includes('Addon E2E'));

  await ctx.close(); app.close(); mock.server.close();
}

// ============================================================ Scenario 2: T1 — the 219,330-entry dictionary is written once
console.log(`== [${browserName}] dictionary file is immutable: 219,330 entries, then 10 flashcards`);
{
  const mock = await mockServices(makeDict(219_330 - 2));
  const app = await staticServer();
  const appUrl = `http://127.0.0.1:${app.address().port}`;
  const ctx = await browser.newContext();
  const page = await ctx.newPage();
  await page.goto(`${appUrl}/?anilist=${encodeURIComponent(mock.base + '/anilist')}&dict=${encodeURIComponent(mock.base + '/dict/manifest.json')}&idmap=${encodeURIComponent(mock.base)}`);
  await page.waitForSelector('#trend');
  await nav(page, 'dictionary');
  await page.click('#get');
  await page.waitForSelector('#lookup', { timeout: 120000 });
  const stat = () => page.evaluate(async () => {
    const root = await navigator.storage.getDirectory();
    const out = {};
    for (const dir of ['immersion-dictionary', 'immersion']) {
      const d = await root.getDirectoryHandle(dir, { create: true });
      for await (const [name, h] of d.entries()) { const f = await h.getFile(); out[`${dir}/${name}`] = { size: f.size, modified: f.lastModified }; }
    }
    return out;
  });
  const before = await stat();
  const dictFile = before['immersion-dictionary/dict_terms.json'];
  check('dictionary collection written to its own OPFS directory', !!dictFile && dictFile.size > 10_000_000, JSON.stringify(Object.keys(before)));
  await page.waitForTimeout(1200); // lastModified granularity
  for (let i = 0; i < 10; i++) {
    await page.evaluate((i) => window.__immersionCall('flashcard_add', { card: { word: `語${i}`, reading: `ご${i}`, meaning: `word number ${i}`, sentence: '', timestamp_secs: 1, series: 'e2e' } }), i);
  }
  const cards = await page.evaluate(() => window.__immersionCall('flashcards_list'));
  const after = await stat();
  check('10 flashcards added', cards.length === 10, String(cards.length));
  const same = after['immersion-dictionary/dict_terms.json'];
  check('dictionary file unchanged (same size and timestamp) after 10 flashcards', same && same.size === dictFile.size && same.modified === dictFile.modified, JSON.stringify({ dictFile, same }));
  check('mutable data went to the other directory', !!after['immersion/flashcards.json']);
  await page.fill('#word', '語12345');
  await page.click('#lookup button');
  await page.waitForSelector('#result .panel', { timeout: 20000 });
  check('a word from the big dictionary is found', (await text(page, '#result')).includes('word number 12345'));
  await ctx.close(); app.close(); mock.server.close();
}

await browser.close();
console.log(failed ? `\n${failed} check(s) FAILED` : '\nall web e2e checks passed');
process.exit(failed ? 1 : 0);
