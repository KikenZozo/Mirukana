#!/usr/bin/env node
// Assembles the static web app into web/dist/ : the UI (web/app), the OPFS adapter, the WASM package (crates/web/pkg) and a
// generated config.js. Like the desktop build, a RELEASE build has no default licence key:
//   IMMERSION_LICENSE_PUBLIC_KEY=<base64> node scripts/build_web.mjs          (release)
//   node scripts/build_web.mjs --dev                                         (insecure development key, URL overrides allowed)
// Optional: --opt runs `wasm-opt -Oz` on the .wasm when binaryen is installed (CI always does; see docs/dev-setup.md).
import { cpSync, mkdirSync, rmSync, writeFileSync, existsSync, statSync } from 'node:fs';
import { execSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const dist = path.join(root, 'web/dist');
const args = new Set(process.argv.slice(2));
const dev = args.has('--dev');
const DEV_KEY = 'zDCUZMSBjaTfFmEwVtiSMmdnEoPwl2XlVCUCn0flNZU=';
let key = (process.env.IMMERSION_LICENSE_PUBLIC_KEY || '').trim();
if (!key) {
  if (!dev) { console.error('IMMERSION_LICENSE_PUBLIC_KEY is not set. A release web build must inject the real public key (docs/release.md). For development only: --dev.'); process.exit(1); }
  key = DEV_KEY;
}
if (Buffer.from(key, 'base64').length !== 32) { console.error('IMMERSION_LICENSE_PUBLIC_KEY must be base64 of exactly 32 bytes'); process.exit(1); }
const pkg = path.join(root, 'crates/web/pkg');
if (!existsSync(path.join(pkg, 'immersion_web_bg.wasm'))) { console.error('crates/web/pkg is missing: run wasm-pack build crates/web --target web --release --out-dir pkg'); process.exit(1); }

rmSync(dist, { recursive: true, force: true });
mkdirSync(path.join(dist, 'pkg'), { recursive: true });
for (const f of ['index.html', 'app.js', 'style.css']) cpSync(path.join(root, 'web/app', f), path.join(dist, f));
cpSync(path.join(root, 'web/storage-opfs.js'), path.join(dist, 'storage-opfs.js'));
for (const f of ['immersion_web.js', 'immersion_web_bg.wasm']) cpSync(path.join(pkg, f), path.join(dist, 'pkg', f));
writeFileSync(path.join(dist, 'config.js'), `window.IMMERSION_CONFIG = ${JSON.stringify({
  licensePublicKey: key,
  devKeys: dev && key === DEV_KEY,
  anilistEndpoint: 'https://graphql.anilist.co',
  dictManifestUrl: 'https://github.com/KikenZozo/mirukana/releases/download/dictionary/manifest.json',
  allowOverrides: dev,
}, null, 2)};\n`);

const wasm = path.join(dist, 'pkg/immersion_web_bg.wasm');
const before = statSync(wasm).size;
if (args.has('--opt')) {
  try {
    // Explicit feature list, NOT --all-features: binaryen >= 120 would then emit "compact imports", which browsers reject. binaryen 108
    // (Debian/Ubuntu apt) produces a module whose externref table breaks at run time: use the npm `binaryen` package (tested: 132).
    const bin = process.env.WASM_OPT || 'wasm-opt';
    execSync(`${bin} -Oz --enable-bulk-memory --enable-bulk-memory-opt --enable-sign-ext --enable-mutable-globals --enable-nontrapping-float-to-int --enable-reference-types --enable-multivalue --strip-debug --strip-producers "${wasm}" -o "${wasm}.opt" && mv "${wasm}.opt" "${wasm}"`, { stdio: 'inherit' });
  } catch { console.error('wasm-opt is not available: the .wasm is NOT optimised (install binaryen)'); }
}
const after = statSync(wasm).size;
console.log(`web/dist ready (${dev ? 'DEV keys' : 'release key'}); immersion_web_bg.wasm ${(before / 1048576).toFixed(2)} MiB${after !== before ? ` → ${(after / 1048576).toFixed(2)} MiB after wasm-opt` : ''}`);
