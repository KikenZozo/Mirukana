# Addon protocol (v1)

An **addon** is an independent HTTP service. The application does not ship, recommend or index
any addon: the user adds one by typing its URL. This document is the whole contract — it is meant
to be enough to write a compatible addon without reading the application's source.

The application only ever talks to an addon **from the user's device** (no relay, no proxy run by
the application's authors).

## 1. Transport

* Plain `GET` over HTTP(S), JSON responses (`Content-Type: application/json`).
* Allow cross-origin requests (`Access-Control-Allow-Origin: *`) so web clients also work.
* Bodies are limited to **2 MiB**; the client gives up after **8 s** per request.
* A trailing `.json` on resource URLs is required.

`baseUrl` is the manifest URL without `/manifest.json`. Everything below is relative to it.

## 2. `GET /manifest.json`

```json
{
  "id": "com.example.my-addon",
  "version": "1.0.0",
  "name": "My addon",
  "description": "What it does",
  "types": ["series", "movie"],
  "catalogs": [{ "type": "series", "id": "top", "name": "Top series" }],
  "resources": [
    "subtitles",
    { "name": "stream", "types": ["series", "movie"], "idPrefixes": ["anilist:"] }
  ],
  "idPrefixes": ["anilist:"],
  "protocolVersion": 1
}
```

| Field | Rules |
|---|---|
| `id` | reverse-domain (`com.example.name`), unique, stable |
| `version` | semantic version (`1.2.3`) |
| `name` | non-empty |
| `types` | non-empty list of content types (`series`, `movie`, …) |
| `catalogs` | optional; required if `catalog` is a resource |
| `resources` | non-empty. Each is a string (`"stream"`) or `{name, types?, idPrefixes?}` limiting the types/id prefixes it answers |
| `idPrefixes` | optional; ids the addon understands (the application uses `anilist:<id>` for anime) |
| `protocolVersion` | integer, default 1. A manifest announcing a version the application does not support is refused |

The application validates the manifest at install time and shows the precise reason if it is refused.
Resource names: `catalog`, `meta`, `stream`, `subtitles`.

## 3. Resources

All answers are `200` with JSON. **Unknown id → empty list, not an error.**

### `GET /catalog/{type}/{catalogId}.json` → `{ "metas": [MetaPreview] }`
`MetaPreview = { id, type, name, poster?, year? }`

### `GET /meta/{type}/{id}.json` → `{ "meta": Meta }`
`Meta = { id, type, name, description?, poster?, background?, genres?, year? }`

### `GET /stream/{type}/{id}.json` → `{ "streams": [Stream] }`
```json
{ "streams": [{ "name": "1080p", "title": "Episode 1", "url": "https://host/file.mp4" }] }
```
* `url` — a direct media URL the player can open. Played by every build of the application.
* `infoHash` (40 hexadecimal characters) / `fileIdx` (index of the video file, optional; the largest
  file is played when absent) — played by the **desktop application only**, which opens the source with a
  local engine and gives the player the address of a local stream (`docs/architecture.md`, « Sources
  `infoHash` dans l'interface »). The web build lists these sources greyed out, with the reason. A malformed
  `infoHash` is listed greyed out too and never reaches the engine.
* `sources` — optional, with an `infoHash`: `tracker:<announce url>` and `dht:<infohash>` entries telling where to find
  peers. Only `tracker:` entries are used, and only `udp`/`http`/`https` URLs with a public host (no credentials, no
  `localhost`, loopback, private or link-local address), at most 12. Other fields an addon may send
  (`behaviorHints`, …) are ignored.
* Optional hints (ignored when absent) let clients filter and sort: `size` (bytes), `published`
  (Unix seconds), `subLangs` (ISO 639 codes of subtitles shipped with the source). Resolution and
  codec are read from `name`/`title` (`1080p`, `HEVC`, `x264`, `AV1`, `4K`, …) — write them there.
* Streams are de-duplicated across addons by `infoHash`+`fileIdx` (hash compared case-insensitively; a missing `fileIdx`, i.e. "the largest file", is **not** the same source as `fileIdx: 0`), or by URL.
* Malformed entries are dropped individually; they do not invalidate the others.

### `GET /subtitles/{type}/{id}.json` → `{ "subtitles": [Subtitle] }`
`Subtitle = { id, url, lang }` — `lang` is an ISO 639 code (`jpn`/`ja`, `eng`, `fre`, …). The
`url` must serve `.srt`, `.vtt` or `.ass` text (UTF-8, UTF-16 with BOM or Shift-JIS are decoded).

## 4. Client behaviour you can rely on

* All installed, enabled addons whose manifest matches the request (resource name, type, id prefix)
  are queried **in parallel** under a hard deadline; results from the ones that answered are used
  (**partial results** are normal and reported to the user).
* An addon that keeps failing is put in **exponential backoff** (it is skipped, not removed) and
  retried later. Health is shown on the Addons screen.
* The user can disable or remove any addon at any time.

## 5. Errors
Return a non-2xx status or invalid JSON → counted as a failure of *your addon only*. Never return
HTML error pages with `200`.

## 6. Writing one with the Rust SDK
The `addon-sdk` crate implements the five endpoints:

```rust
use addon_protocol::{Manifest, Stream};
use addon_sdk::Addon;

struct Mine;
impl Addon for Mine {
    fn manifest(&self) -> Manifest { /* build or Manifest::parse(include_str!("manifest.json")) */ }
    async fn streams(&self, _kind: &str, _id: &str) -> Vec<Stream> { Vec::new() }
}
// addon_sdk::serve(Mine, "127.0.0.1:7000").await
```
`crates/addon-sdk/examples/hello_world.rs` serves the files of a local `./media` folder you own.
It is a demonstration and is **never installed or shipped by the application**.

Any language works: implement the endpoints above and test with `curl`:

```bash
curl http://127.0.0.1:7000/manifest.json
curl http://127.0.0.1:7000/stream/series/anilist:1.json
```

## 7. Responsibility
An addon's operator is solely responsible for what it exposes and for having the rights to it.
The application is a neutral client: it neither hosts, indexes nor endorses any addon content.
