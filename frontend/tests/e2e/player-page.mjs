// Browser test of the player view (run by hand: `node frontend/tests/e2e/player-page.mjs`). Needs Playwright (`npm i playwright` or the
// preinstalled one). The desktop shell is replaced by a stub of `window.__TAURI__` that answers the IPC commands and, for mpv,
// sends the same events the real shell forwards. Covers: episode picker, seeders, page-player subtitles, translation overlay (track first, consent, manual/automatic).
import { fileURLToPath } from 'node:url';
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const { chromium } = require('playwright');
import { execFileSync } from 'node:child_process';
import os from 'node:os';
const FRONT = fileURLToPath(new URL('../..', import.meta.url)), SP = fs.mkdtempSync(path.join(os.tmpdir(), 'immersion-ui-'));
// an 8 s WebM test clip (needs ffmpeg)
execFileSync('ffmpeg', ['-loglevel', 'error', '-y', '-f', 'lavfi', '-i', 'testsrc=duration=8:size=320x180:rate=15', '-f', 'lavfi', '-i', 'sine=frequency=440:duration=8', '-c:v', 'libvpx', '-b:v', '200k', '-c:a', 'libvorbis', path.join(SP, 't.webm')]);
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.webm': 'video/webm' };
const server = http.createServer((req, res) => {
  const u = req.url.split('?')[0];
  const file = u === '/t.webm' ? path.join(SP, 't.webm') : path.join(FRONT, u === '/' ? 'index.html' : u);
  if (!fs.existsSync(file)) { res.writeHead(404); return res.end(); }
  const buf = fs.readFileSync(file);
  const range = req.headers.range;
  if (range) { const m = /bytes=(\d+)-(\d*)/.exec(range); const a = +m[1], b = m[2] ? +m[2] : buf.length - 1; res.writeHead(206, { 'Content-Type': types[path.extname(file)], 'Content-Range': `bytes ${a}-${b}/${buf.length}`, 'Content-Length': b - a + 1, 'Accept-Ranges': 'bytes' }); return res.end(buf.subarray(a, b + 1)); }
  res.writeHead(200, { 'Content-Type': types[path.extname(file)] || 'application/octet-stream', 'Accept-Ranges': 'bytes' }); res.end(buf);
}).listen(0);
const port = server.address().port;
const browser = await chromium.launch();
const page = await browser.newPage();
const errors = []; page.on('pageerror', (e) => errors.push(String(e))); page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
await page.addInitScript(() => {
  const calls = (window.__calls = []);
  const state = { overlay: false, machine: false, auto: false, target: 'fr', provider: 'MyMemory', max_bytes: 500 };
  const cues = [{ start: 0, end: 4, primary: '今日はいい天気ですね。', secondary: null }, { start: 4, end: 8, primary: '猫が<好き>です。', secondary: null }];
  const h = {
    app_status: () => ({ license: { state: 'none' }, core_features: [], features: [], support_notice: { fr: '' }, machine_hash: 'x' }),
    profiles_list: () => ({ profiles: [{ id: 1, name: 'D' }], active: 1, locked: true }),
    catalog_search: () => ({ items: [{ id: 7, title_romaji: 'Demo', title_native: 'デモ', title_english: 'Demo', cover_url: '', description: 'd', year: 2024, format: 'TV', episodes: 12, jlpt: { level: 'N3' } }] }),
    anime_subtitles: () => ({ items: [{ lang: 'ja', url: 'http://x/ja.srt', addon_id: 'a' }, { lang: 'fr', url: 'http://x/fr.srt', addon_id: 'a' }] }),
    anime_streams: (a) => ({ queried: 1, failures: [], partial: false, ids: ['kitsu:1:' + a.episode], id_mapping: 'unknown', outcome: { all: [{ url: '/t.webm' }], shown: [0], locked: false, meta: [{ resolution: 1080, seeders: 42, size: 1.4e9 }], views: [{ label: '1080p', addon_id: 'a', playable: true }] } }),
    subtitles_load: (a) => (a.secondaryUrl ? cues.map((c) => ({ ...c, secondary: 'Beau temps (piste)' })) : cues),
    flags_list: () => [], dict_status: () => ({ installed: { version: '1' } }), dict_langs_get: () => ({ selected: ['eng'], available: ['eng'], max: 5 }),
    dictionary_lookup: (a) => {
      const sense = (pos, glosses, misc = []) => ({ pos, field: [], misc, info: [], glosses, lang: 'eng' });
      const day = { id: 1, expression: '今日', headword: '今日', reading: 'きょう', common: true, tags: [], deinflection: [], forms: [{ text: 'けふ', kind: 'kana', common: false, tags: ['ok'] }],
        readings: [{ text: 'きょう', common: true, downsteps: [1] }, { text: 'こんにち', common: false, downsteps: [0] }], pitch: [],
        senses: [sense(['n-adv', 'n-t'], ['today', 'this day']), sense(['n-adv', 'n-t'], ['these days', 'recently']), sense(['n'], ['present age'], ['uk'])] };
      const short = a.start === 1 && a.end === 2;
      return { installed: true, outdated: false, token: short ? { start: 1, end: 2, surface: 'は' } : { start: 0, end: 2, surface: '今日' },
        entries: short ? [{ ...day, expression: 'は', reading: 'は', headword: 'は', readings: [{ text: 'は', common: true, downsteps: [] }], forms: [], senses: [sense(['prt'], ['topic marker'])] }] : [day],
        alternatives: short ? [{ start: 0, end: 2, surface: '今日' }] : [{ start: 0, end: 1, surface: '今' }],
        entry: { expression: '今日', reading: 'きょう', glosses: ['today'], langs: ['eng'] } };
    }, sentence_analysis: () => { throw 'supporter_feature:grammar_analysis'; },
    translate_prefs_get: () => ({ ...state }),
    translate_prefs_set: (a) => { for (const k of ['overlay', 'target', 'machine', 'auto']) if (k in a) state[k] = a[k]; if (a.machine === false) state.auto = false; return { ...state }; },
    translate_sentence: (a) => { if (!state.machine) throw 'machine translation is off'; if (a.text.includes('quota')) throw 'quota'; return { text: 'TR:' + a.text, cached: false }; },
    player_progress: () => ({}),
  };
  window.__TAURI__ = { core: { convertFileSrc: (p) => p, invoke: async (c, a) => {
    if (c !== 'invoke') throw 'native ' + c;
    const args = JSON.parse(a.payload || '{}'); calls.push([a.command, args]);
    if (!h[a.command]) throw 'unstubbed ' + a.command;
    return JSON.stringify(h[a.command](args));
  } } };
});
const ok = (c, m) => { console.log((c ? 'PASS ' : 'FAIL ') + m); if (!c) process.exitCode = 1; };
await page.goto(`http://127.0.0.1:${port}/`);
await page.waitForSelector('#optin'); await page.click('#optin'); await page.waitForSelector('.card'); if (process.env.SHOT) { await page.setViewportSize({ width: 1280, height: 800 }); await page.waitForTimeout(400); await page.screenshot({ path: `${process.env.SHOT}/discover.png` }); }
await page.click('.card');
ok(await page.isVisible('#ep'), 'episode picker shown for a series');
await page.fill('#ep', '3'); await page.click('#watch');
await page.waitForSelector('[data-play]'); if (process.env.SHOT) { await page.waitForTimeout(400); await page.screenshot({ path: `${process.env.SHOT}/detail.png`, fullPage: true }); }
const row = await page.textContent('.source');
ok(row.includes('42 seeders') && row.includes('1.4 Go'), 'seeders and size on the source row: ' + row.replace(/\s+/g, ' ').trim());
ok((await page.textContent('#streams')).includes('correspondance'), 'id mapping note shown');
const asked = await page.evaluate(() => window.__calls.filter((c) => c[0] === 'anime_streams').map((c) => c[1].episode));
ok(asked[0] === 3, 'episode 3 sent to anime_streams: ' + asked);
await page.click('[data-play]');
await page.waitForSelector('#v');
ok(await page.evaluate(() => document.getElementById('js').value === '0'), 'first Japanese track selected automatically');
await page.waitForFunction(() => document.getElementById('subs').textContent.includes('今日'), null, { timeout: 8000 });
ok(true, 'subtitle line displayed while playing');
ok(await page.evaluate(() => !!document.querySelector('#stage #subs') && !!document.querySelector('#stage #dict') && !!document.querySelector('#stage video')), 'video, clickable subtitles and dictionary are one surface (inside the stage)');
ok(!(await page.evaluate(() => window.__calls.some((c) => c[0] === 'mpv_open'))), 'the video plays in the application window, mpv is not opened');
{ // click a word: the video pauses, the card opens over the picture; closing it resumes
  await page.click('#subs .jp span[data-i="0"]'); await page.waitForSelector('#dict:not([hidden]) .dentry');
  ok(await page.evaluate(() => document.getElementById('v').paused), 'clicking a subtitle pauses the picture');
  ok((await page.textContent('#dict')).includes('今日') && (await page.textContent('#dict')).includes('today'), 'dictionary card shown in the player');
  // the card of a Jitendex-class dictionary: several senses grouped under their part of speech, pitch curves, other readings
  ok((await page.locator('#dict .dsenses li').count()) === 3, 'every sense of the entry is listed (3)');
  ok((await page.locator('#dict .dgroup').count()) === 2, 'senses grouped by part of speech (2 groups)');
  ok((await page.textContent('#dict .dpos')).includes('nom adverbial'), 'part of speech in French');
  ok((await page.locator('#dict svg.pitchsvg').count()) === 2, 'a pitch curve per reading (きょう, こんにち)');
  ok(await page.evaluate(() => document.querySelector('#dict svg.pitchsvg.atamadaka .pl').getAttribute('points').split(' ').length === 3), 'curve has a point per mora and one for the particle');
  ok((await page.textContent('#dict')).includes('généralement en kana') && (await page.textContent('#dict')).includes('Autres formes'), 'misc tags and other forms shown');
  ok(await page.evaluate(() => [...document.querySelectorAll('#subs .jp span.hit')].map((x) => x.textContent).join('') === '今日'), 'the words found are highlighted in the subtitle');
  // another cut of the same text: asks for exactly that span
  await page.click('#dict .alt:not(.on)'); await page.waitForSelector('#dict .alt.on');
  ok(await page.evaluate(() => window.__calls.filter((c) => c[0] === 'dictionary_lookup').some((c) => c[1].start === 0 && c[1].end === 1)), 'choosing an alternative cut asks for that span');
  await page.click('#subs .jp span[data-i="0"]'); await page.waitForSelector('#dict .dentry');
  if (process.env.SHOT) {   // `SHOT=/dir node frontend/tests/e2e/player-page.mjs`: pictures of the player to look at
    await page.setViewportSize({ width: 1280, height: 800 }); await page.waitForTimeout(500); await page.screenshot({ path: `${process.env.SHOT}/player-dict.png` });
    await page.click('#dclose'); await page.click('#cc'); await page.waitForTimeout(500); await page.screenshot({ path: `${process.env.SHOT}/player-drawer.png` }); await page.click('#cc');
    await page.click('#subs .jp span[data-i="0"]'); await page.waitForSelector('#dict:not([hidden]) .dentry');
  }
  await page.click('#dclose');
  ok(await page.evaluate(() => document.getElementById('dict').hidden && !document.getElementById('v').paused), 'closing the card resumes playback');
}
// overlay off by default: nothing
ok((await page.innerHTML('#tr')) === '', 'overlay off by default');
console.log('state', await page.evaluate(() => { const v = document.getElementById('v'); return [v.currentTime, v.paused, v.ended, document.getElementById('subs').textContent]; })); await page.click('#trt');
await page.waitForFunction(() => document.getElementById('tr').textContent.includes('Traduire automatiquement'), null, { timeout: 5000 });
ok(true, 'overlay on, no 2nd track, no consent: offers to enable');
let before = await page.evaluate(() => window.__calls.filter((c) => c[0] === 'translate_sentence').length);
ok(before === 0, 'no translation request without consent');
await page.click('[data-tr=enable]');
ok((await page.textContent('#trconsent')).includes('api.mymemory.translated.net'), 'consent text names the service');
await page.click('#trc-no');
ok(await page.evaluate(() => document.getElementById('trconsent').hidden), 'declining closes it');
ok((await page.evaluate(() => window.__calls.filter((c) => c[0] === 'translate_prefs_set' && c[1].machine).length)) === 0, 'declining records nothing');
await page.click('[data-tr=enable]'); await page.click('#trc-yes');
await page.waitForFunction(() => document.querySelector('[data-tr=ask]'), null, { timeout: 5000 });
ok((await page.evaluate(() => window.__calls.filter((c) => c[0] === 'translate_sentence').length)) === 0, 'manual mode: still nothing sent');
await page.click('[data-tr=ask]');
await page.waitForFunction(() => document.getElementById('tr').textContent.startsWith('TR:'), null, { timeout: 5000 });
ok(true, 'click translates the current sentence: ' + await page.textContent('#tr'));
// automatic mode on the next line
await page.click('#trs'); await page.check('#tr-auto');
await page.waitForFunction(() => document.getElementById('subs').textContent.includes('猫'), null, { timeout: 8000 });
await page.waitForFunction(() => document.getElementById('tr').textContent.includes('TR:猫が<好き>です'), null, { timeout: 5000 });
ok((await page.innerHTML('#tr')).includes('&lt;好き&gt;'), 'automatic mode translated line 2, text escaped');
const sent = await page.evaluate(() => window.__calls.filter((c) => c[0] === 'translate_sentence').length);
ok(sent === 2, 'exactly one request per sentence: ' + sent);
// second-language track: used first, no request
await page.click('#cc'); await page.selectOption('#os', '0');
await page.waitForTimeout(800);
await page.evaluate(() => { const v = document.getElementById('v'); v.currentTime = 0.5; });
await page.waitForFunction(() => document.getElementById('tr').textContent.includes('Beau temps (piste)'), null, { timeout: 5000 });
ok((await page.evaluate(() => window.__calls.filter((c) => c[0] === 'translate_sentence').length)) === sent, 'a 2nd-language track is shown offline, nothing sent');
ok(!(await page.textContent('#subs')).includes('Beau temps'), 'the track is not drawn twice (overlay replaces the plain line)');
// revoke
await page.click('#tr-revoke');
ok((await page.evaluate(() => window.__calls.filter((c) => c[0] === 'translate_prefs_set').pop()[1].machine)) === false, 'revoking sends machine=false');
ok(errors.length === 0, 'no page error: ' + errors.join(' | '));
await browser.close(); server.close();
