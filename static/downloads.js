// Browser storage bindings for the Rust player. One record owns the metadata
// and both disk-backed Blobs. Resolve writes only once the transaction commits.
async function songs(mode, operation) {
  const db = await new Promise((resolve, reject) => {
    const open = indexedDB.open("zak-radio-downloads", 1);
    open.onupgradeneeded = () => open.result.createObjectStore("songs");
    open.onsuccess = () => resolve(open.result);
    open.onerror = () => reject(open.error);
  });
  try {
    return await new Promise((resolve, reject) => {
      const tx = db.transaction("songs", mode);
      const request = operation(tx.objectStore("songs"));
      tx.oncomplete = () => resolve(request.result);
      tx.onabort = () => reject(tx.error);
    });
  } finally {
    db.close();
  }
}

export function readDownloads() {
  return songs("readonly", (store) => store.getAll());
}

export function readDownload(id) {
  return songs("readonly", (store) => store.get(id));
}

export function removeDownload(id) {
  return songs("readwrite", (store) => store.delete(id));
}

async function file(url, digest, signal) {
  if (!/^[a-f0-9]{64}$/.test(digest)) throw new Error("Missing digest");
  const bytes = digest.match(/../g).map((pair) => parseInt(pair, 16));
  const response = await fetch(url, {
    cache: "no-store",
    integrity: "sha256-" + btoa(String.fromCharCode(...bytes)),
    redirect: "error",
    signal,
  });
  if (response.status !== 200) throw new Error("Incomplete response");
  return response.blob();
}

export async function saveDownload(metadata, source, artwork) {
  const track = JSON.parse(metadata);
  const audio = await file(source, track.audio_sha256);
  if (audio.size !== track.audio_bytes || audio.type !== "audio/mpeg") {
    throw new Error("Invalid MP3");
  }
  const cover = artwork
    ? await file(artwork, track.cover_sha256, AbortSignal.timeout(10000)).catch(
        () => null,
      )
    : null;
  const song = { metadata, audio, cover };
  await songs("readwrite", (store) => store.put(song, track.id));
  return song;
}

// Register on the first download. A failed install must not leave the
// download waiting forever on navigator.serviceWorker.ready.
export async function prepareOffline() {
  if ((await navigator.serviceWorker.getRegistration())?.active) return;
  const registration = await navigator.serviceWorker.register("/offline.js");
  if (registration.active) return;
  const worker = registration.installing || registration.waiting;
  await new Promise((resolve, reject) => {
    function changed() {
      if (worker.state === "activated") resolve();
      else if (worker.state === "redundant")
        reject(new Error("Install failed"));
      else return;
      worker.removeEventListener("statechange", changed);
    }
    worker.addEventListener("statechange", changed);
    changed();
  });
}
