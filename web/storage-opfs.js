// Persistence adapter for the WASM core, backed by the Origin Private File System (OPFS).
// One JSON file per collection: `{ load(collection) -> string|null, save(collection, json) }` — the contract of
// `init_core({ storage })`. OPFS needs a secure context (https:// or http://localhost).
export function opfsAdapter(dirName = 'immersion') {
  const dir = async () => (await navigator.storage.getDirectory()).getDirectoryHandle(dirName, { create: true });
  return {
    async load(collection) {
      try {
        const file = await (await (await dir()).getFileHandle(`${collection}.json`)).getFile();
        return await file.text();
      } catch (e) {
        if (e && e.name === 'NotFoundError') return null;
        throw e;
      }
    },
    async save(collection, json) {
      const handle = await (await dir()).getFileHandle(`${collection}.json`, { create: true });
      const w = await handle.createWritable();
      await w.write(json);
      await w.close();
    },
    async clear() {
      await (await navigator.storage.getDirectory()).removeEntry(dirName, { recursive: true }).catch(() => {});
    },
  };
}
