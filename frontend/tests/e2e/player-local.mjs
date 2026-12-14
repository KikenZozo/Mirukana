// Browser test of a LOCAL video (run by hand: `node frontend/tests/e2e/player-local.mjs`). The desktop shell is a stub of `window.__TAURI__`.
// Covers: subtitle files next to the video are listed and the Japanese one loads by itself, nothing leaves the machine before a click,
// the manual offset, the audio resynchronisation (applied, and refused with a clear message), the online search from a library file.
import { fileURLToPath } from 'node:url';
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { createRequire } from 'node:module';
import { execFileSync } from 'node:child_process';
const require = createRequire(import.meta.url);
const { chromium } = require('playwright');
const FRONT = fileURLToPath(new URL('../..', import.meta.url)), SP = fs.mkdtempSync(path.join(os.tmpdir(), 'immersion-local-'));
execFileSync('ffmpeg', ['-loglevel', 'error', '-y', '-f', 'lavfi', '-i', 'testsrc=size=320x180:duration=1', '-frames:v', '1', path.join(SP, 'frame.jpg')]);
execFileSync('ffmpeg', ['-loglevel', 'error', '-y', '-f', 'lavfi', '-i', 'testsrc=duration=8:size=320x180:rate=15', '-f', 'lavfi', '-i', 'sine=frequency=440:duration=8', '-c:v', 'libvpx', '-b:v', '200k', '-c:a', 'libvorbis', path.join(SP, 't.webm')]);
const types = { '.jpg': 'image/jpeg', '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.webm': 'video/webm' };
const server = http.createServer((req, res) => {
  const u = req.url.split('?')[0];
  const file = u === '/t.webm' ? path.join(SP, 't.webm') : u === '/frame.jpg' ? path.join(SP, 'frame.jpg') : path.join(FRONT, u === '/' ? 'index.html' : u);
  if (!fs.existsSync(file)) { res.writeHead(404); return res.end(); }
  const buf = fs.readFileSync(file), range = req.headers.range;
  if (range) { const m = /bytes=(\d+)-(\d*)/.exec(range); const a = +m[1], b = m[2] ? +m[2] : buf.length - 1; res.writeHead(206, { 'Content-Type': types[path.extname(file)], 'Content-Range': `bytes ${a}-${b}/${buf.length}`, 'Accept-Ranges': 'bytes' }); return res.end(buf.subarray(a, b + 1)); }
  res.writeHead(200, { 'Content-Type': types[path.extname(file)] || 'application/octet-stream', 'Accept-Ranges': 'bytes' }); res.end(buf);
}).listen(0);
const port = server.address().port;
const browser = await chromium.launch();
const page = await browser.newPage();
const errors = []; page.on('pageerror', (e) => errors.push(String(e))); page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
await page.addInitScript(() => {
  const calls = (window.__calls = []);
  const SRT = (a, b) => `1\n00:00:0${a},000 --> 00:00:0${b},000\nこんにちは\n\n2\n00:00:05,000 --> 00:00:07,000\nありがとう\n`;
  window.__resync = 'ok';
  // a webview that decodes the sound but not the video codec: the element reports no picture and raises no error
  const realWidth = Object.getOwnPropertyDescriptor(HTMLVideoElement.prototype, 'videoWidth').get;
  Object.defineProperty(HTMLVideoElement.prototype, 'videoWidth', { get() { return window.__blind ? 0 : realWidth.call(this); } });
  const cuesOf = (text, second) => [{ start: 1, end: 4, primary: 'こんにちは', secondary: second ? 'Bonjour' : null }, { start: 5, end: 7, primary: 'ありがとう', secondary: second ? 'Merci' : null }];
  const h = {
    app_status: () => ({ license: { state: 'none' }, core_features: [], features: [], support_notice: { fr: '' }, machine_hash: 'x' }),
    profiles_list: () => ({ profiles: [{ id: 1, name: 'D' }], active: 1, locked: true }),
    catalog_list: () => ({ items: [], stale: false }), catalog_trending: () => ({ items: [], stale: false }), catalog_search: () => ({ items: [], stale: false }),
    library_items: () => [{ path: '/t.webm', title_guess: 'Demo', season: null, episode: 3, anilist_id: 7 }],
    flags_list: () => [], dict_status: () => ({ installed: { version: '1' } }), dict_langs_get: () => ({ selected: ['eng'], available: ['eng'], max: 5 }),
    translate_prefs_get: () => ({ overlay: false, machine: false, auto: false, target: 'fr', provider: 'MyMemory', max_bytes: 500 }),
    subtitles_parse: (a) => cuesOf(a.text, a.secondaryText != null),
    catalog_media: (a) => ({ id: a.id, title_romaji: 'Demo', title_native: 'デモ', title_english: 'Demo' }),
    subtitle_sources_search: () => ({ items: [], notes: [] }),
    player_progress: () => ({}),
  };
  const nat = {
    mpv_available: () => ({ available: true, reason: null }),
    mpv_open: (a) => { if (window.__mpvOpen === 'fail') throw 'Le lecteur mpv n’a pas pu démarrer.'; return { ok: true, frame_url: location.origin + '/frame.jpg' }; },
    mpv_control: () => true,
    mpv_close: () => true,
    local_subtitles: () => [{ name: 'Demo - 03.ja.srt', lang: 'ja', format: 'srt', size: 100 }, { name: 'Demo - 03.fr.srt', lang: 'fr', format: 'srt', size: 100 }],
    local_subtitle_read: (a) => ({ text: SRT(1, 4) + '\n#' + a.name }),
    subtitle_resync: () => { if (window.__resync === 'fail') throw 'ffmpeg est introuvable : installez-le pour resynchroniser, ou réglez le décalage à la main.'; return { offset: 2, drift: 0, t0: 1, t1: 7, score: 0.42 }; },
  };
  window.__TAURI__ = { core: { convertFileSrc: (p) => p, invoke: async (c, a) => {
    if (c !== 'invoke') { calls.push([c, a]); if (!nat[c]) throw 'native ' + c; return JSON.stringify(nat[c](a)); }
    const args = JSON.parse(a.payload || '{}'); calls.push([a.command, args]);
    if (!h[a.command]) throw 'unstubbed ' + a.command;
    return JSON.stringify(h[a.command](args));
  } }, event: { listen: async (name, cb) => { window.__emitMpv = (payload) => cb({ payload }); return () => {}; } } };
});
const ok = (c, m) => { console.log((c ? 'PASS ' : 'FAIL ') + m); if (!c) process.exitCode = 1; };
const called = (name) => page.evaluate((n) => window.__calls.filter((c) => c[0] === n), name);
await page.goto(`http://127.0.0.1:${port}/`);
await page.waitForSelector('#optin'); await page.click('#optin');
await page.click('nav button[data-view=library]');
await page.waitForSelector('#items button[data-i]'); await page.click('#items button[data-i]');
await page.waitForSelector('#v');

// 1. neighbours of the video
const lcall = await called('local_subtitles');
ok(lcall.length === 1 && lcall[0][1].video === '/t.webm', 'the neighbours of the chosen file are listed (and only that)');
ok(await page.evaluate(() => [...document.querySelectorAll('#js option')].some((o) => o.textContent === 'Demo - 03.ja.srt')), 'the Japanese file is offered by its name');
ok(await page.evaluate(() => [...document.querySelectorAll('#os option')].some((o) => o.textContent === 'Demo - 03.fr.srt')), 'the French file is offered as second language');
ok(await page.evaluate(() => document.getElementById('js').value === '0'), 'the Japanese file is selected without a click');
await page.waitForFunction(() => window.__calls.some((c) => c[0] === 'subtitles_parse'));
const read = await called('local_subtitle_read');
ok(read[0][1].video === '/t.webm' && read[0][1].name === 'Demo - 03.ja.srt', 'its text is read from the video folder');
ok(!(await page.evaluate(() => window.__calls.some((c) => ['subtitle_sources_search', 'subtitles_load', 'subtitle_text', 'catalog_media'].includes(c[0])))), 'nothing is fetched online by playing a local file');

// 2. the line shows while playing; the offset moves it
await page.evaluate(() => { const v = document.getElementById('v'); v.pause(); v.currentTime = 2; });
await page.waitForFunction(() => document.getElementById('subs').textContent.includes('こんにちは'), null, { timeout: 5000 });
ok(true, 'the cue is shown at 2 s');
await page.click('#cc');
for (let i = 0; i < 30; i++) await page.click('#sdp');
ok((await page.textContent('#sdv')) === '+3,0 s', 'the offset reads +3,0 s: ' + await page.textContent('#sdv'));
await page.evaluate(() => { document.getElementById('v').currentTime = 2.5; });
await page.waitForFunction(() => document.getElementById('subs').textContent === '', null, { timeout: 5000 });
ok(true, 'with +3 s the cue is no longer at 2.5 s (it starts at 4 s)');
await page.evaluate(() => { document.getElementById('v').currentTime = 4.5; });
await page.waitForFunction(() => document.getElementById('subs').textContent.includes('こんにちは'), null, { timeout: 5000 });
ok(true, '... and is there at 4.5 s');
await page.click('#sdr');
ok((await page.textContent('#sdv')) === '0,0 s', 'reset to zero');
await page.evaluate(() => { document.getElementById('v').currentTime = 2; });
await page.waitForFunction(() => document.getElementById('subs').textContent.includes('こんにちは'), null, { timeout: 5000 });
ok(true, 'back to the original timing');

// 2b. the transcript beside the picture and the line-by-line buttons
ok((await page.locator('#tlist .tline').count()) === 2, 'the transcript lists the two lines');
ok((await page.textContent('#tlist')).includes('こんにちは') && (await page.textContent('#tlist')).includes('0:05'), 'with their text and time');
ok(await page.evaluate(() => document.querySelector('#tlist .tline.on')?.dataset.n === '0'), 'the line on screen is highlighted');
await page.click('#tlist .tline[data-n="1"]');
await page.waitForFunction(() => document.getElementById('v').currentTime >= 4.9, null, { timeout: 5000 });
ok(true, 'clicking a line jumps to it (5 s)');
await page.evaluate(() => document.getElementById('v').pause());
await page.click('#prevl');
await page.waitForFunction(() => { const t = document.getElementById('v').currentTime; return t >= 0.9 && t < 1.6; }, null, { timeout: 5000 });
ok(true, 'previous goes back to the line before (1 s)');
await page.evaluate(() => document.getElementById('v').pause());
await page.click('#nextl');
await page.waitForFunction(() => document.getElementById('v').currentTime >= 4.9, null, { timeout: 5000 });
ok(true, 'next goes to the following line (5 s)');
await page.fill('#tsearch', 'ありが');
ok((await page.locator('#tlist .tline').count()) === 1, 'the search narrows the list');
await page.fill('#tsearch', '');
await page.click('#tt');
ok(await page.evaluate(() => document.getElementById('transcript').hidden), 'the transcript can be hidden');
await page.click('#tt');
if (process.env.SHOT) await page.screenshot({ path: `${process.env.SHOT}/player-local.png` });
await page.evaluate(() => { document.getElementById('v').pause(); document.getElementById('v').currentTime = 2; });

// 3. resynchronisation from the audio
await page.click('#resync');
await page.waitForFunction(() => document.getElementById('syncmsg').textContent.includes('décalés de +2,0 s'), null, { timeout: 5000 });
const rc = await called('subtitle_resync');
ok(rc.length === 1 && rc[0][1].video === '/t.webm' && rc[0][1].text.includes('こんにちは'), 'the video path and the subtitle text are sent');
await page.evaluate(() => { document.getElementById('v').currentTime = 2; });
await page.waitForFunction(() => document.getElementById('subs').textContent === '', null, { timeout: 5000 });
ok(true, 'after +2 s the cue (1–4 s) now starts at 3 s');
await page.evaluate(() => { document.getElementById('v').currentTime = 3.5; });
await page.waitForFunction(() => document.getElementById('subs').textContent.includes('こんにちは'), null, { timeout: 5000 });
ok(true, '... and shows at 3.5 s');
// a refusal says why and moves nothing
await page.evaluate(() => { window.__resync = 'fail'; });
await page.click('#sdr');
await page.click('#resync');
await page.waitForFunction(() => document.getElementById('syncmsg').textContent.includes('ffmpeg est introuvable'), null, { timeout: 5000 });
ok(await page.evaluate(() => !document.getElementById('resync').disabled), 'the button is usable again after a failure');
await page.evaluate(() => { document.getElementById('v').currentTime = 2; });
await page.waitForFunction(() => document.getElementById('subs').textContent.includes('こんにちは'), null, { timeout: 5000 });
ok(true, 'a failed resynchronisation leaves the timing alone');

// 4. online search from a library file: only after the click, with titles from the catalogue
ok((await called('subtitle_sources_search')).length === 0, 'no online search yet');
await page.click('#subonline');
await page.waitForFunction(() => window.__calls.some((c) => c[0] === 'subtitle_sources_search'), null, { timeout: 5000 });
const q = (await called('subtitle_sources_search'))[0][1];
ok(q.anilistId === 7 && q.episode === 3 && q.titles.native === 'デモ', 'the search uses the matched title and the episode: ' + JSON.stringify(q));
ok((await called('catalog_media')).length === 1, 'the titles were read from the catalogue once');

// 5. sound but no picture, libmpv unable to help: the page says so (no black rectangle) and offers the ways out
await page.evaluate(() => { window.__blind = true; window.__mpvOpen = 'fail'; });
await page.click('#back');
await page.click('nav button[data-view=library]');
await page.waitForSelector('#items button[data-i]'); await page.click('#items button[data-i]');
await page.waitForSelector('#fbmpv', { timeout: 8000 });
ok((await page.textContent('#fallback')).includes('image de cette vidéo ne peut pas être affichée'), 'a video without decodable picture is reported, not left black');
ok(await page.evaluate(() => document.getElementById('v').paused), 'the sound is stopped under the message');
ok((await page.textContent('#fallback')).includes('n’a pas pu démarrer'), 'and why libmpv could not take over');
ok(await page.evaluate(() => !!document.getElementById('fbback')), 'the way out is offered: another source');
await page.click('#fbback');

// 6. sound but no picture, libmpv available: the page switches to the embedded player by itself
await page.evaluate(() => { window.__mpvOpen = 'ok'; window.__calls.length = 0; });
await page.click('nav button[data-view=library]');
await page.waitForSelector('#items button[data-i]'); await page.click('#items button[data-i]');
await page.waitForSelector('#vframe', { timeout: 8000 });
const opened = (await called('mpv_open'))[0][1];
ok(opened.source === '/t.webm' && opened.embedded.width >= 64 && opened.embedded.height >= 64, 'libmpv is asked for a windowless player of the size of the picture area: ' + JSON.stringify(opened.embedded));
ok(await page.evaluate(() => !document.getElementById('v') && document.getElementById('vframe').getAttribute('src').endsWith('/frame.jpg')), 'the picture is an <img> fed by the frame address, there is no <video>');
await page.waitForFunction(() => document.getElementById('vframe').complete && document.getElementById('vframe').naturalWidth > 0, null, { timeout: 5000 });
ok(true, 'the frame address serves a real picture');
// libmpv's events drive the page
await page.evaluate(() => {
  const e = (name, value) => window.__emitMpv({ event: 'property', name, value });
  e('duration', '8'); e('pause', 'no'); e('time-pos', '2.0');
  e('track-list', JSON.stringify([{ id: 1, type: 'sub', lang: 'jpn', title: 'Embedded', codec: 'ass', selected: true }, { id: 2, type: 'audio', lang: 'jpn' }]));
});
await page.waitForFunction(() => document.getElementById('subs').textContent.includes('こんにちは'), null, { timeout: 5000 });
ok(true, 'the Japanese file of the folder is loaded and shown over the libmpv picture');
ok(await page.evaluate(() => document.getElementById('clock').textContent.includes('0:02') && document.getElementById('clock').textContent.includes('0:08')), 'the clock follows libmpv: ' + await page.textContent('#clock'));
ok((await page.locator('#tlist .tline').count()) === 2, 'the transcript is there too');
ok(await page.evaluate(() => [...document.querySelectorAll('#js option')].some((o) => o.value === 't:1') && [...document.querySelectorAll('#js option')].some((o) => o.value === 'f:0')), 'the selector offers libmpv\'s own track and the folder file');
// controls reach libmpv
await page.evaluate(() => { window.__calls.length = 0; });
await page.click('#pp');
await page.click('#nextl');
await page.click('#a'); await page.click('#b');
const mc = await page.evaluate(() => window.__calls.filter((c) => c[0] === 'mpv_control').map((c) => c[1]));
ok(mc.some((c) => c.action === 'pause' && c.args.value === true), 'pause reaches libmpv');
ok(mc.some((c) => c.action === 'seek' && c.args.absolute === true && c.args.seconds === 5), 'next line seeks libmpv to 5 s');
ok(mc.some((c) => c.action === 'ab_loop'), 'the A-B loop is libmpv\'s');
// the subtitle of libmpv's own track: its current line is drawn by the page, and clickable
await page.evaluate(() => { const j = document.getElementById('js'); j.value = 't:1'; j.dispatchEvent(new Event('change', { bubbles: true })); });
await page.evaluate(() => { window.__emitMpv({ event: 'property', name: 'sub-text', value: 'ピーマン' }); window.__emitMpv({ event: 'property', name: 'time-pos', value: '3.4' }); });
await page.waitForFunction(() => document.getElementById('subs').textContent.includes('ピーマン'), null, { timeout: 5000 });
ok(await page.evaluate(() => document.querySelectorAll('#subs .jp span[data-i]').length === 4), 'a line of libmpv\'s own track is split into clickable characters');
ok((await page.evaluate(() => window.__calls.filter((c) => c[0] === 'mpv_control' && c[1].action === 'track').pop()[1].args)).id === 1, 'choosing the track tells libmpv');
// the picture follows the window
await page.evaluate(() => { window.__calls.length = 0; });
await page.setViewportSize({ width: 900, height: 600 });
await page.waitForFunction(() => window.__calls.some((c) => c[0] === 'mpv_control' && c[1].action === 'resize'), null, { timeout: 5000 });
ok(true, 'resizing the window resizes libmpv\'s picture');

ok(errors.length === 0, 'no page error: ' + errors.join(' | '));
await browser.close(); server.close();
