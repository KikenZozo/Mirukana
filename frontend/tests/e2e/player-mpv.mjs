// Browser test of the player view (run by hand: `node frontend/tests/e2e/player-mpv.mjs`). Needs Playwright (`npm i playwright` or the
// preinstalled one). The desktop shell is replaced by a stub of `window.__TAURI__` that answers the IPC commands and, for mpv,
// sends the same events the real shell forwards. Covers: mpv_open, embedded tracks, clickable subtitle line, A-B loop, online subtitles, translation over the video, libmpv absent, Jimaku key.
import { fileURLToPath } from 'node:url';
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const { chromium } = require('playwright');
const FRONT = fileURLToPath(new URL('../..', import.meta.url));
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css' };
const server = http.createServer((req, res) => {
  const u = req.url.split('?')[0]; const file = path.join(FRONT, u === '/' ? 'index.html' : u);
  if (!fs.existsSync(file)) { res.writeHead(404); return res.end(); }
  res.writeHead(200, { 'Content-Type': types[path.extname(file)] || 'application/octet-stream' }); res.end(fs.readFileSync(file));
}).listen(0);
const port = server.address().port;
const browser = await chromium.launch();
// The page player is the default (the video stays in the application window). mpv is the way out for a format the page cannot decode:
// the stub makes the page player fail the way a browser does on an unsupported codec, then the user picks mpv.
const toMpv = async (page) => {
  await page.click('[data-play]'); await page.waitForSelector('#v');
  await page.evaluate(() => document.getElementById('v').dispatchEvent(new Event('error')));
  await page.waitForSelector('#fbmpv'); await page.click('#fbmpv');
  await page.waitForSelector('#mpvinfo');
};
const ok = (c, m) => { console.log((c ? 'PASS ' : 'FAIL ') + m); if (!c) process.exitCode = 1; };

async function session(mpvAvailable) {
  const page = await browser.newPage();
  const errors = []; page.on('pageerror', (e) => errors.push(String(e)));
  await page.addInitScript((mpvAvailable) => {
    const calls = (window.__calls = []); const listeners = [];
    window.__emit = (m) => listeners.forEach((l) => l({ payload: m }));
    const state = { overlay: false, machine: true, auto: true, target: 'fr', provider: 'MyMemory', max_bytes: 500 };
    let hasKey = false;
    const h = {
      app_status: () => ({ license: { state: 'none' }, core_features: [], features: [], support_notice: { fr: '' }, machine_hash: 'x' }),
      profiles_list: () => ({ profiles: [{ id: 1, name: 'D' }], active: 1, locked: true }),
      catalog_search: () => ({ items: [{ id: 7, title_romaji: 'Demo', title_native: 'デモ', title_english: 'Demo EN', cover_url: '', description: 'd', year: 2024, format: 'TV', episodes: 12, jlpt: { level: 'N3' } }] }),
      anime_subtitles: () => ({ items: [] }),
      anime_streams: (a) => ({ queried: 1, failures: [], partial: false, ids: [], id_mapping: 'ok', outcome: { all: [{ url: 'http://127.0.0.1:9/ep.mkv' }], shown: [0], locked: false, meta: [{ resolution: 1080 }], views: [{ label: '1080p', addon_id: 'a', playable: true }] } }),
      flags_list: () => [], dict_status: () => ({ installed: { version: '1' } }), dict_langs_get: () => ({ selected: ['eng'], available: ['eng'], max: 5 }),
      dictionary_lookup: () => ({ installed: true, outdated: false, token: { start: 0, end: 1, surface: '猫' }, alternatives: [], entry: null,
        entries: [{ id: 1, expression: '猫', headword: '猫', reading: 'ねこ', common: true, tags: [], deinflection: [], forms: [], readings: [{ text: 'ねこ', common: true, downsteps: [1] }], pitch: [],
          senses: [{ pos: ['n'], field: [], misc: [], info: [], glosses: ['cat'], lang: 'eng' }] }] }),
      sentence_analysis: () => { throw 'supporter_feature:grammar_analysis'; },
      translate_prefs_get: () => ({ ...state }),
      translate_prefs_set: (a) => { for (const k of ['overlay', 'target', 'machine', 'auto']) if (k in a) state[k] = a[k]; return { ...state }; },
      translate_sentence: (a) => ({ text: 'TR:' + a.text, cached: false }),
      player_progress: () => ({}),
      jimaku_key_status: () => ({ has_key: hasKey }),
      jimaku_key_set: (a) => { hasKey = !!a.key; return { has_key: hasKey }; },
      subtitle_sources_search: (a) => ({ items: [{ lang: 'ja', url: 'https://raw.githubusercontent.com/x/E03.ja.srt', addon_id: 'ajatt', name: 'E03.ja.srt', entry: 'Demo', format: 'srt', size: 20000, episode: 3 }], notes: [{ provider: 'jimaku', status: 'needs_key', message: null, count: 0 }] }),
      jimaku: null,
    };
    const native = {
      mpv_available: () => ({ available: mpvAvailable, reason: mpvAvailable ? null : 'libmpv is not installed' }),
      mpv_open: (a) => ({ ok: true }),
      mpv_close: () => true,
      mpv_control: (a) => {
        if (a.action === 'subtitle_add') setTimeout(() => __emit({ event: 'property', name: 'track-list', value: JSON.stringify([{ id: 1, type: 'sub', lang: 'jpn', codec: 'ass', selected: true }, { id: 2, type: 'sub', lang: 'eng', codec: 'subrip' }, { id: 3, type: 'sub', lang: 'ja', external: true, title: 'ajatt', codec: 'subrip', selected: true }]) }), 30);
        return true;
      },
    };
    window.__TAURI__ = { event: { listen: async (n, cb) => { listeners.push(cb); return () => {}; } }, core: { convertFileSrc: (p) => p,
      invoke: async (c, a) => {
        if (native[c]) { calls.push([c, a]); return JSON.stringify(native[c](a)); }
        if (c !== 'invoke') throw 'native ' + c;
        const args = JSON.parse(a.payload || '{}'); calls.push([a.command, args]);
        if (!h[a.command]) throw 'unstubbed ' + a.command;
        return JSON.stringify(h[a.command](args));
      } } };
  }, mpvAvailable);
  await page.goto(`http://127.0.0.1:${port}/`);
  await page.waitForSelector('#optin'); await page.click('#optin'); await page.waitForSelector('.card'); await page.click('.card');
  await page.fill('#ep', '3'); await page.click('#watch'); await page.waitForSelector('[data-play]');
  return { page, errors, calls: (name) => page.evaluate((n) => window.__calls.filter((c) => c[0] === n), name) };
}

// ---- libmpv present
{
  const { page, errors, calls } = await session(true);
  const _first = await page.$('#v');
  await toMpv(page);
  const open = (await calls('mpv_open'))[0][1];
  ok(open.source === 'http://127.0.0.1:9/ep.mkv' && open.title.includes('épisode 3'), 'mpv_open gets the address and a title: ' + JSON.stringify(open));
  ok(!(await page.$('video')), 'no <video> element in mpv mode');
  await page.evaluate(() => __emit({ event: 'property', name: 'duration', value: '1440' }));
  await page.evaluate(() => __emit({ event: 'property', name: 'track-list', value: JSON.stringify([{ id: 1, type: 'sub', lang: 'jpn', codec: 'ass', selected: true }, { id: 2, type: 'sub', lang: 'eng', codec: 'subrip' }]) }));
  await page.evaluate(() => __emit({ event: 'property', name: 'sid', value: '1' }));
  ok((await page.textContent('#js')).includes('JPN · ASS') && await page.evaluate(() => document.getElementById('js').value === 't:1'), 'embedded Japanese ASS track listed and selected');
  ok((await page.textContent('#os')).includes('ENG · SRT'), 'embedded English track offered as 2nd language');
  await page.evaluate(() => { __emit({ event: 'property', name: 'time-pos', value: '12.5' }); __emit({ event: 'property', name: 'sub-text', value: '猫が好きです。' }); });
  await page.waitForFunction(() => document.querySelectorAll('#subs .jp span').length === 7);
  ok((await page.textContent('#mpvtime')).includes('0:12 / 24:00'), 'clock: ' + await page.textContent('#mpvtime'));
  // click a character: pauses mpv (it is playing: mpv says so), dictionary shows
  await page.evaluate(() => __emit({ event: 'property', name: 'pause', value: 'no' }));
  await page.click('#subs .jp span[data-i="0"]');
  await page.waitForSelector('#dict:not([hidden]) .dentry');
  ok((await calls('mpv_control')).some((c) => c[1].action === 'pause' && c[1].args.value === true), 'clicking a subtitle pauses mpv');
  ok((await page.textContent('#dict')).includes('猫') && (await page.textContent('#dict')).includes('cat'), 'dictionary entry shown');
  if (process.env.SHOT) { await page.setViewportSize({ width: 1100, height: 800 }); await page.waitForTimeout(400); await page.screenshot({ path: `${process.env.SHOT}/player-mpv-dict.png` }); }
  await page.click('#dclose');   // the card floats over the toolbar in this layout: closing it is part of the gesture
  // second language
  await page.selectOption('#os', 't:2');
  ok((await calls('mpv_control')).some((c) => c[1].action === 'track' && c[1].args.kind === 'secondary-sid' && c[1].args.id === 2), 'choosing the 2nd language sets secondary-sid');
  await page.selectOption('#js', '');
  ok((await calls('mpv_control')).some((c) => c[1].action === 'track' && c[1].args.kind === 'sid' && c[1].args.id === null), 'the empty option turns the subtitles off');
  // A-B loop is native
  await page.evaluate(() => __emit({ event: 'property', name: 'time-pos', value: '20' })); await page.click('#a');
  await page.evaluate(() => __emit({ event: 'property', name: 'time-pos', value: '25' })); await page.click('#b');
  const ab = (await calls('mpv_control')).filter((c) => c[1].action === 'ab_loop').pop();
  ok(ab && ab[1].args.a === 20 && ab[1].args.b === 25, 'A-B loop handed to mpv: ' + JSON.stringify(ab?.[1]));
  // speed
  await page.selectOption('#rate', '0.75');
  ok((await calls('mpv_control')).some((c) => c[1].action === 'speed' && c[1].args.value === 0.75), 'speed goes to mpv');
  // online subtitles
  await page.click('#subonline'); await page.waitForSelector('[data-use]');
  const q = (await calls('subtitle_sources_search'))[0][1];
  ok(q.anilistId === 7 && q.episode === 3 && q.titles.romaji === 'Demo' && q.titles.native === 'デモ' && q.titles.english === 'Demo EN', 'search sends the title and the episode only: ' + JSON.stringify(q));
  ok((await page.textContent('#subpanel')).includes('clé API'), 'the missing Jimaku key is explained');
  await page.click('[data-use="0"]');
  await page.waitForFunction(() => document.querySelector('[data-use]').textContent.includes('Ajouté'));
  const add = (await calls('mpv_control')).find((c) => c[1].action === 'subtitle_add');
  ok(add && add[1].args.url.endsWith('E03.ja.srt') && add[1].args.format === 'srt', 'the chosen file is added to mpv: ' + JSON.stringify(add?.[1]));
  ok((await page.textContent('#js')).includes('externe'), 'the new external track appears in the selector');
  // translation: machine text goes over the video in mpv
  await page.click('#trt');
  await page.evaluate(() => __emit({ event: 'property', name: 'sub-text', value: '次の文です。' }));
  await page.waitForFunction(() => document.getElementById('tr').textContent.includes('TR:次の文です。'));
  await page.waitForFunction(() => window.__calls.some((c) => c[0] === 'mpv_control' && c[1].action === 'overlay' && c[1].args.text === 'TR:次の文です。'));
  ok(true, 'the machine translation is drawn by mpv over the video');
  await page.evaluate(() => __emit({ event: 'property', name: 'sub-text', value: null }));
  await page.waitForFunction(() => window.__calls.some((c) => c[0] === 'mpv_control' && c[1].action === 'overlay' && c[1].args.text === null));
  ok(true, 'and removed when the line ends');
  // mpv window closed by the user
  await page.evaluate(() => __emit({ event: 'closed' }));
  ok((await page.textContent('#mpverr')).includes('fermée'), 'closing mpv\'s window is shown');
  // leaving the player closes mpv
  await page.click('#back');
  ok((await calls('mpv_close')).length >= 1, 'leaving the player closes mpv');
  ok(errors.length === 0, 'no page error: ' + errors.join(' | '));
  await page.close();
}
// ---- libmpv absent: the page player is used and says why
{
  const { page, errors, calls } = await session(false);
  await page.click('[data-play]');
  await page.waitForSelector('#v');
  ok((await calls('mpv_open')).length === 0, 'no mpv_open without libmpv');
  await page.evaluate(() => document.getElementById('v').dispatchEvent(new Event('error')));
  await page.waitForSelector('#fallback:not([hidden]) #fbback');
  ok(!(await page.$('#fbmpv')) && (await page.textContent('#fallback')).includes('ne peut pas être lue'), 'without libmpv the page says the format is unsupported and offers another source, not mpv');
  ok(!(await page.$('#mpvinfo')), 'page player used');
  ok(errors.length === 0, 'no page error: ' + errors.join(' | '));
  await page.close();
}
// ---- a video without Japanese subtitles: the page says so and offers the search, which only runs when asked
{
  const { page, calls } = await session(true);
  await toMpv(page);
  await page.evaluate(() => __emit({ event: 'property', name: 'track-list', value: JSON.stringify([{ id: 1, type: 'sub', lang: 'eng', codec: 'subrip', selected: true }]) }));
  await page.waitForSelector('#jphint:not([hidden])', { timeout: 8000 });
  ok((await page.textContent('#jphint')).includes('Pas de sous-titres japonais'), 'the hint says there is no Japanese subtitle');
  ok((await calls('subtitle_sources_search')).length === 0, 'nothing is searched before the button is pressed');
  await page.click('#jphintgo');
  await page.waitForSelector('#subpanel .subresult, #subpanel [data-use]', { timeout: 5000 });
  ok((await calls('subtitle_sources_search')).length === 1, 'the button runs the search');
  await page.close();
}
// ---- settings: the Jimaku key
{
  const { page } = await session(true);
  await page.click('nav [data-view=settings]'); await page.waitForSelector('#jkey');
  await page.fill('#jkey', 'my-secret-key'); await page.click('#jsave');
  await page.waitForSelector('#jdel');
  ok((await page.evaluate(() => window.__calls.find((c) => c[0] === 'jimaku_key_set')[1].key)) === 'my-secret-key', 'the key is sent to the shell');
  const html = await page.innerHTML('#subsbox');
  ok(!html.includes('my-secret-key') && html.includes('clé enregistrée'), 'the key is never shown again');
  await page.close();
}
await browser.close(); server.close();
