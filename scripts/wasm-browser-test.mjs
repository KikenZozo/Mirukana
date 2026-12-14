#!/usr/bin/env node
// Runs web/check/index.html in a REAL browser (headless Chromium through Playwright) against local mock servers, twice: a first
// visit, then a full page reload to prove persistence through OPFS. Also demonstrates the CORS limitation.
//   wasm-pack build crates/web --target web --release --out-dir pkg && node scripts/wasm-browser-test.mjs
// Needs Playwright with a Chromium (`npx playwright install chromium`).
import { readFileSync, existsSync, statSync } from 'node:fs';
import http from 'node:http';
import crypto from 'node:crypto';
import path from 'node:path';
import { createRequire } from 'node:module';
import { execSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const require = createRequire(import.meta.url);
let playwright;
try { playwright = require('playwright'); } catch { playwright = require(path.join(execSync('npm root -g').toString().trim(), 'playwright')); }

const devDir = path.join(root, 'crates/app-tauri/dev-keys');
const pub = readFileSync(path.join(devDir, 'DEV_license_public.key'), 'utf8').trim();
const seed = Buffer.from(readFileSync(path.join(devDir, 'DEV_license_secret.key'), 'utf8').trim(), 'base64');
const privKey = crypto.createPrivateKey({ key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), seed]), format: 'der', type: 'pkcs8' });
const b64u = (b) => Buffer.from(b).toString('base64url');
const now = Math.floor(Date.now() / 1000);
const issue = (plan, expiresAt) => {
  const payload = Buffer.from(JSON.stringify({ v: 1, license_id: 'L-browser', plan, issued_at: 1_700_000_000, expires_at: expiresAt, machine_ids: [] }));
  return `IMS1.${b64u(payload)}.${b64u(crypto.sign(null, payload, privKey))}`;
};

const MIME = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json', '.css': 'text/css' };
const listen = (handler) => new Promise((resolve) => { const s = http.createServer(handler); s.listen(0, '127.0.0.1', () => resolve(s)); });
const addonRoutes = (id, base, cors) => (req, res) => {
  const h = { 'content-type': 'application/json', ...(cors ? { 'access-control-allow-origin': '*' } : {}) };
  const send = (c, b, type) => { res.writeHead(c, type ? { ...h, 'content-type': type } : h); res.end(b); };
  if (req.url === '/manifest.json') return send(200, JSON.stringify({ id, version: '1.0.0', name: id, types: ['anime'], resources: ['stream', 'subtitles'] }));
  if (req.url.startsWith('/stream/')) return send(200, JSON.stringify({ streams: [{ name: '480p', url: `${base()}/media/test.mp4` }, { name: 'hash', infoHash: '0000000000000000000000000000000000000000' }] }));
  if (req.url.startsWith('/subtitles/')) return send(200, JSON.stringify({ subtitles: [{ id: 'ja', lang: 'ja', url: `${base()}/subs/ja.srt` }, { id: 'en', lang: 'en', url: `${base()}/subs/en.srt` }] }));
  if (req.url === '/subs/ja.srt') return send(200, '1\n00:00:01,000 --> 00:00:03,000\nこんにちは世界\n', 'text/plain; charset=utf-8');
  if (req.url === '/subs/en.srt') return send(200, '1\n00:00:01,000 --> 00:00:03,000\nHello world\n', 'text/plain');
  send(404, '{}');
};

let noCors, withCors, main;
noCors = await listen(addonRoutes('com.example.no-cors', () => `http://127.0.0.1:${noCors.address().port}`, false));
withCors = await listen(addonRoutes('com.example.cors-addon', () => `http://127.0.0.1:${withCors.address().port}`, true));
main = await listen((req, res) => {
  const url = req.url.split('?')[0];
  const send = (c, b, type = 'text/plain') => { res.writeHead(c, { 'content-type': type }); res.end(b); };
  if (url === '/mappings') return send(200, JSON.stringify({ data: [] }), 'application/json'); // id mapping service: no counterpart
  if (url === '/token/public') return send(200, pub);
  if (url === '/token/lifetime') return send(200, issue('supporter_lifetime', null));
  if (url === '/token/expired') return send(200, issue('supporter_monthly', now - 10 * 86400));
  if (url === '/other-origin') return send(200, `http://127.0.0.1:${noCors.address().port}`);
  if (url === '/other-origin-cors') return send(200, `http://127.0.0.1:${withCors.address().port}`);
  if (url.startsWith('/addon/')) return addonRoutes('com.example.browser-smoke', () => `http://127.0.0.1:${main.address().port}/addon`, true)({ url: url.slice('/addon'.length) }, res);
  const file = path.join(root, decodeURIComponent(url === '/' ? '/web/check/index.html' : url));
  if (file.startsWith(root) && existsSync(file) && statSync(file).isFile()) return send(200, readFileSync(file), MIME[path.extname(file)] || 'application/octet-stream');
  send(404, 'not found');
});
const origin = `http://127.0.0.1:${main.address().port}`;

const browser = await playwright.chromium.launch();
const ctx = await browser.newContext();
let failed = 0, passed = 0;
const consoleErrors = [];
for (const phase of ['first', 'reload']) {
  const page = await ctx.newPage();
  page.on('pageerror', (e) => consoleErrors.push(String(e)));
  await page.goto(`${origin}/web/check/index.html?phase=${phase}`);
  await page.waitForFunction(() => window.__results && window.__results.done, null, { timeout: 60000 });
  const r = await page.evaluate(() => window.__results);
  console.log(`== phase "${phase}" (${await page.evaluate(() => navigator.userAgent.match(/Chrome\/[\d.]+/)?.[0])})`);
  for (const i of r.items) console.log(`  [${i.ok ? 'PASS' : 'FAIL'}] ${i.name}${i.detail ? ' — ' + i.detail : ''}`);
  passed += r.pass; failed += r.fail;
  if (process.env.SHOT) await page.screenshot({ path: path.join(process.env.SHOT, `web-${phase}.png`) });
  await page.close();
}
await browser.close();
for (const s of [main, noCors, withCors]) s.close();
if (consoleErrors.length) { console.log('uncaught page errors:', consoleErrors); failed += consoleErrors.length; }
console.log(`\nSUMMARY (real browser: headless Chromium via Playwright): ${passed}/${passed + failed} passed` + (failed ? ` — ${failed} FAILED` : ''));
process.exit(failed ? 1 : 0);
