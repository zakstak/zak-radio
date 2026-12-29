# Architecture

## Server

`src/main.rs` starts
[Laravel Rust](https://laravel.com/blog/introducing-laravel-for-rust), registers
route groups and runs the station clock and health monitor under Tokio. The
outer HTTP guard validates the immediate peer, forwarded host, origin, upload
scope and request limits before Laravel dispatches a handler.

- `src/db/` and `src/schema.sql` own schema version 19, earlier migrations,
  integrity checks and pre-migration backups. A dedicated thread owns one SQLite
  WAL connection for application queries. Async handlers submit work over a
  bounded channel. Audits read a separate WAL snapshot. Each transaction ends on
  that thread before the caller receives its result.
- `src/station/` owns playback, queue, station membership, reactions and live
  updates. Subscribers receive complete snapshots so a slow listener can safely
  skip intermediate revisions.
- `src/catalog/` and `src/upload/` validate the library and publish uploads.
  Readers hold a consistent catalog through an atomic reference swap.
- `src/recordings/` publishes a separate private index. Playlist ownership uses
  the hash of the trusted SSO identity. The index stores random per-file
  capabilities separately from recording IDs. Recording IDs contain a colon,
  which song IDs cannot contain. Neither station membership nor search reads
  this index. Music and recording writers share a permit and reject identical
  audio across collections. Both use the same bounded multipart parser, frame
  decoder, volume budget and checked file serving.
- `src/reader/` handles article pagination, narration, progress and images.
  `src/files.rs` serves byte ranges from checked regular files.
- `src/health.rs` combines periodic data audits with a bounded database probe.
  Startup and stopped-volume checks hash every media file. Healthy instances
  check sizes every five minutes and rotate through the digests over an hour. A
  failed media check triggers a full pass on the next cycle.

## Browser

`static/index.html` and the Tailwind styles define the shell. `static/boot.js`
loads the generated wasm-bindgen module. The application lives under
`browser/src/`. Its Rust modules call browser APIs through web-sys.

`router.rs` coordinates page navigation and overlay history. `player.rs` owns
the shared dock, full player and audio element. `radio/`, `library/` and
`reader/` manage their own views and playback state. `native.rs` handles the
browser Media Session API and the
[Zak Radio Android app's playback bridge](docs/native-playback.md).

`recordings.rs` handles On demand. Its temporary preview element exists only
after an explicit preview and is removed on navigation. The browser builds M3U
exports locally. Playlist metadata, link capabilities and recordings stay out of
the song download store and service worker cache.

Folio launches the SSO-protected `GET /recordings?folio=1` in an Android Custom
Tab. The cross-site exception for this URL requires an exact query, navigation
mode and a top-level document destination. Playlist and sync requests still
require the original same-origin and ownership checks.

The optional Dad sync uses a public Yoto client with S256 PKCE. Only
`GET /recordings/yoto` can return from Yoto across sites. The gateway still
requires SSO. The browser removes the callback query from history, retrieves a
separate one-time ticket from session storage and submits the code and state to
the same origin. The server keeps the verifier and access token in memory for up
to ten minutes per step. A new login supersedes the old ticket. The grant covers
a whole MYO account. Zak Radio limits its use to a single configured local ID,
the owning SSO identity, the exact HTTPS origin, private ingress and one bound
Yoto playlist. The signed-in browser checks owner preview ranges. Anonymous
playback has a separate player-only allowlist. The browser cannot supply a
remote card ID or stream URL. Requests go to fixed HTTPS endpoints without
redirects or retries.

The server journals an intended metadata digest in the recording index before
writing to Yoto. It verifies the returned card and records the remote ID and
applied digest after readback. Digests include stable chapter keys, ordered
titles, images and stream links. Optional images are decoded and re-encoded
before transfer. Unchanged chapters retain their icons across reordering and
renaming. A definite rejection restores the prior binding. An uncertain write
remains pending. A returned ID stays pinned if verification fails and a check
must match the intended digest before the first binding is accepted. The
[deployment procedure](docs/deployment.md#enable-dad-sync-after-approval) covers
configuration, backups and rollback.

`downloads.rs` manages device-local songs. `static/downloads.js` checks the
audio digest and size and commits each MP3, its metadata and optional artwork as
one IndexedDB record. The player matches the catalog URL including its digest,
then holds the local blob URL until playback switches sources. `src/offline.js`
is the service worker served at `/offline.js`. It installs the app shell on the
first download and falls back to it on network failure. API responses and live
station state stay out of the offline cache.

The shared crate supplies search matching and MP3 frame checks to both server
and browser. The browser build optimizes the WebAssembly with Binaryen and
produces Brotli and gzip variants. Clients that request ranges receive the
uncompressed representation.

Self-hosted font subsets and their licenses live in `static/fonts/`.

## Retained data and releases

The release may also carry an immutable timed-lyrics directory. Its sidecars are
audio-digest-bound, schema-validated during startup, and digest-verified again
when served. `subjects.json` in the same directory can replace only weak
imported display titles. Neither artifact modifies the media archive or the
retained database.

The retained-volume contract is product-owned and provider-neutral. The current
Kiln volume uses this archive directory:

```text
suno-organized-2026-06-27/
reader-library/
recordings/       # optional, created on first upload
station.sqlite3
curated-tracks.json
```

Local or newly imported volumes may name the archive `music-library/`; the
service always receives its exact location through `ZAK_RADIO_ARCHIVE`.

The recordings directory is private (0700). It contains 0600 MP3s and a bounded
`playlists.json` index. Each update syncs new audio before replacing the index
atomically. A crash can leave an unreachable file. Startup and stopped-volume
validation check the index, IDs, catalog separation and referenced media.
Existing schema 19 needs no migration. Back up the entire volume together.
Protect snapshots like credentials. Restoring an older index can reactivate
links revoked after the snapshot.

Kiln packaging compiles the static musl server before publication, compresses
the executable to satisfy Kiln's per-file upload limit, then generates a small
offline build context containing that executable archive, runtime browser
assets, the optional timed-lyrics bundle, and a `FROM scratch` Dockerfile. The
image needs no Rust, Node or SQLite installation.

Kiln runs the image under rootless Podman. The process uses namespace UID 0 so
the retained bind mount maps to Kiln's unprivileged host account, and startup
fails unless `/proc/self/uid_map` proves that container root maps to a non-root
host UID.
