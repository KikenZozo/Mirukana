// Development configuration. A real build is produced by `node scripts/build_web.mjs`, which writes this file with the
// licence public key injected from IMMERSION_LICENSE_PUBLIC_KEY (no default for a release build, like the desktop).
window.IMMERSION_CONFIG = {
  licensePublicKey: 'zDCUZMSBjaTfFmEwVtiSMmdnEoPwl2XlVCUCn0flNZU=', // DEV key (see crates/app-tauri/dev-keys/README.md)
  devKeys: true,
  anilistEndpoint: 'https://graphql.anilist.co',
  dictManifestUrl: 'https://github.com/KikenZozo/mirukana/releases/download/dictionary/manifest.json',
  allowOverrides: true, // ?anilist=…&dict=… (tests, development only)
};
