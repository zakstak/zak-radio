# Zak Radio

Zak Radio runs shared radio, saved and temporary stations, a searchable music
library, Reader narration and private on-demand playlists. The server uses
[Laravel Rust](https://laravel.com/blog/introducing-laravel-for-rust) and
SQLite. The browser runs Rust compiled to WebAssembly. Radio, Library and Reader
share one player. See [Architecture](ARCHITECTURE.md) for the code layout.

## Run locally

On Linux, install rustup, a C compiler for bundled SQLite, Node 24 or later, and
npm. The checkout pins Rust 1.99.0. One command installs the locked npm
dependencies, adds the WebAssembly target and builds both applications. If the
matching wasm-bindgen CLI is missing, setup installs it in
`target/browser-tools/` for this checkout.

```bash
npm run setup
```

Run the service against a separate development data root:

```bash
export ZAK_RADIO_METADATA_ROOT=/path/to/zak-radio-data
export ZAK_RADIO_ARCHIVE="$ZAK_RADIO_METADATA_ROOT/music-library"
export ZAK_RADIO_DB="$ZAK_RADIO_METADATA_ROOT/station.sqlite3"
export ZAK_RADIO_READER_LIBRARY="$ZAK_RADIO_METADATA_ROOT/reader-library"
export ZAK_RADIO_ALLOWED_HOSTS=loopback
export ZAK_RADIO_ALLOWED_ORIGINS=loopback

cargo run --locked -- --host 127.0.0.1 --port 8793
```

The data root must contain `curated-tracks.json`. The archive must contain
`index.json` and playable media for every indexed track. Invalid, duplicate,
missing, or path-escaping catalog entries fail startup instead of producing dead
air.

`ZAK_RADIO_TIMED_LYRICS` is optional. When supplied, it must be an immutable,
flat directory of validated `<track-id>.json` timing sidecars and may include
`subjects.json` for weak imported-title replacements. Each sidecar is bound to
the exact audio digest. Sidecars can also carry display-ready text and an
explicit verified or warning status. Warning lyrics remain readable, but the UI
labels them instead of presenting uncertain transcription or timing as exact.

Unknown page addresses answer 404 with the app shell, which shows "Page not
found" with links to Radio, Library, and Reader. API, media, and asset paths
keep plain 404 responses.

Local endpoints:

- Radio: <http://127.0.0.1:8793/>
- Library: <http://127.0.0.1:8793/library>
- Reader: <http://127.0.0.1:8793/reader>
- On demand: <http://127.0.0.1:8793/recordings>
- Readiness: <http://127.0.0.1:8793/health>
- Process liveness: <http://127.0.0.1:8793/live>

## Listen offline

Choose **Download** on Radio, in the player, or in a song’s Library menu. Open
**Library > Downloaded** to search and play saved songs on this device. Use
**Remove download** in the song menu to free space. **Save MP3** exports a
separate file. Neither action changes the shared library.

Downloads belong to this browser profile or Android app. Clearing site or app
data removes them, and the browser may reclaim storage when space runs low.
Reopening offline requires HTTPS or localhost and service worker support. Live
stations and station changes still need a connection.

## Keep recordings off Radio

Sign in and choose **On demand**. Name a new playlist or tap the current
playlist title to switch playlists. Drop MP3s or choose **Add MP3s**. Check the
suggested titles and numbered order, move files with the arrows, then choose
**Add recordings**. Files upload in order. If one fails, fix or remove it and
retry the remaining files. **Edit** changes saved titles and order.

The play button previews one recording on this page. Open its **•••** menu and
choose **Copy link** to share it with a home streaming client. **Export M3U**
saves the playlist in order with its private links. Keep those links and exports
private. Anyone on the allowed LAN with a link can play that file. **Reset
link** revokes the old URL for future requests. Update devices and exports that
used it.

The same MP3 validation and upload limits below apply, with up to 100 tracks per
playlist. Signed-in users see only their own playlists. Song API keys have no
access. Identical files cannot be added to both collections. Home links are
disabled until the gateway and server have a matching
[LAN configuration](docs/deployment.md#private-home-streaming).

### Folio on Android

Open `/recordings?folio=1` for On demand without the music navigation. The
playlist picker starts on the configured Dad playlist when available. The same
owner sign-in, permissions and explicit sync confirmation apply. The Yoto round
trip returns to this view in the same tab. Open `/recordings` normally for the
full site.

### Sync Dad to Yoto

After [one-time setup](docs/deployment.md#enable-dad-sync-after-approval), open
**On demand → Dad → Sync to Yoto** on your home network. Sign in to Yoto, review
the tracks, optionally select a cover and 16 × 16 PNG chapter icons, then choose
**Create Dad**. Link the playlist to a card once in the Yoto app.

To add more books, choose **Add MP3s** on Dad and save the new tracks. Choose
**Sync to Yoto → Update Dad** to send the revised order, titles and home links
to the same Yoto playlist. Leave artwork blank to keep it. After Yoto confirms
the update, On demand displays the uploaded chapter icons and a thumbnail of the
cover. To display older artwork locally, select those files once during sync.
Only the configured Dad playlist has this button. The player needs access to
your home network. The sync sends metadata and selected artwork to Yoto and
keeps the audio on Zak Radio.

## Add songs

Signed-in listeners can use **Library > Add song** when the service has an SSO
identity source configured. The form requires a title, artist, and MP3 file.
Lyrics are optional. Accepted songs appear immediately in Library and Radio, and
persist across restarts.

The server enforces these requirements:

- Title and artist each contain 1 to 120 characters on one line.
- Audio is a complete, decodable MPEG-1 or MPEG-2 Layer III `.mp3`, at most 32
  MiB and 20 minutes, with a constant sample rate. ID3v2.3, ID3v2.4, and ID3v1
  tags are supported.
- Lyrics are UTF-8 text, at most 64 KiB, without control characters other than
  line breaks and tabs.
- The audio digest is new to the library, and the catalog and retained volume
  have capacity for the song.

Duration, track IDs, filenames, and audio digests come from the server. Uploads
cannot replace existing songs or choose storage paths. The service accepts one
upload at a time and limits each client address to 20 attempts per hour.

### Configure upload identity

Uploads are disabled by default. To enable them, configure
`ZAK_RADIO_UPLOAD_IDENTITY_HEADER` or `--upload-identity-header` with the exact
identity header that your SSO proxy sets after successful authentication.
`ZAK_RADIO_TRUSTED_PROXIES` must identify the immediate proxy peer by IP or
CIDR. The proxy must discard client-supplied copies of that header and overwrite
it with the authenticated user identity. Forwarding an arbitrary request header
does not establish a login.

For Kiln packages, pass `--upload-identity-header HEADER` to
`scripts/prepare-kiln-package.sh` along with the existing exact routing
settings. The header name becomes part of the package identity. The gateway must
allow POST requests to `/api/tracks` and bodies up to 33 MiB. This application
setting does not configure the gateway or change SSO policy.

### Give an agent upload access

Sign in and open **Library > API access** to create an upload key. Copy the key
once, then configure your agent to send it as `Authorization: Bearer <key>`.
Keys grant `songs:write`, expire after 30 days by default, and can be revoked in
the same dialog. Each user can have five active keys. Only hashes of keys and
their owners' SSO identities are stored.

Give the agent the instance's `/ai.json` URL. It includes the authentication
steps, upload format, curl examples, and retry rules in one document. The same
guide is available at `/.well-known/ai.json`, and it links to the complete
OpenAPI definition at `/api/song-upload/openapi.json`. `GET /api/song-upload`
checks its access and reports the limits. `POST /api/tracks` accepts multipart
fields `title`, `artist`, `audio`, and optional `lyrics`, and returns the new
track with status 201. Errors are JSON with stable codes. Duplicate audio
returns 409 with `existing_track_id`, so an agent can resolve a retry after a
lost response.

See [Upload songs through the API](docs/song-upload-api.md) for curl examples,
agent instructions, and gateway requirements. The gateway must forward bearer
credentials to these automation endpoints without an interactive SSO redirect.
Key management remains behind SSO. This checkout does not change the gateway.

Uploaded media lives under the configured archive's `uploads/Listener songs/`.
Files are flushed before an atomic index replacement, so an interrupted write
cannot expose a partial song. A crash before index publication can leave an
unreferenced upload directory. Retained-volume backups include these files. The
curated metadata format stays compatible. API keys add database schema 19 with
an automatic backup before migration. A schema-18 binary cannot open the
migrated database. Roll back with the matching pre-upgrade volume snapshot.

## Build and test

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo clippy --locked --manifest-path browser/Cargo.toml --target wasm32-unknown-unknown -- -D warnings
cargo build --locked
npm run build
npm test
```

The integration tests run the server on disposable volumes and use a local
Chromium for playback and navigation at desktop and phone widths. Set `CHROMIUM`
if the executable is outside `/usr/bin/chromium`. Set `RADIO_BIN` and
`RADIO_STATIC` to exercise a specific executable and asset directory. The tests
need no live catalog or credentials. Run
`python3 -m pytest scripts/test_verify_runtime.py` to check the deployment
verifier.

Rebuild with `npm run build` after editing browser or shared Rust. Generated
bindings and WebAssembly in `static/wasm/` are local build products.

`static/styles.tailwind.css` is the editable Tailwind v4 source.
`static/styles.css` is generated, served by the application, and must match it.

`static/signal-stack.css` is vendored byte-for-byte from Saga Product commit
[`15d427e`](https://github.com/zakstak/saga-product/commit/15d427e4944d3b209530dfa34a65a15d5b074886).
Its SHA-256 is
`93259cde1c74b2bb619d5259ee4aac8de4d70b7809179f9457ca0f8be8800c88`. The service
switcher adapts the canonical one in two ways: compact launcher tiles (name and
monogram), and a fallback note that links Fleet when the service directory
doesn't load. It shares the canonical directory validation and reliable Fleet
fallback.

Interface wording follows [docs/ui-glossary.md](docs/ui-glossary.md).

For a smoke test, use your development catalog and Reader counts:

```bash
scripts/verify-runtime.py \
  --base http://127.0.0.1:8793 \
  --expected-tracks 1 \
  --expected-reader-items 0 \
  --expected-release development
```

## Run in Kiln

Kiln requires a Dockerfile for container-backed web services and builds the
container without network access. Zak Radio does not keep that container build
or its dependencies in the source tree. The package script first compiles a
static Linux binary, compresses it for Kiln's per-file upload limit, then
generates a compact Kiln context containing only:

- a compressed archive containing the Rust server binary;
- the browser runtime assets;
- an optional validated timed-lyrics and subject-title bundle;
- a `FROM scratch` Dockerfile;
- the required Kiln manifest and package integrity metadata.

Install the musl C toolchain (e.g. `musl-tools` on Debian) and the Rust target.
Run setup above first so the checked-in CSS is current. To create a
loopback-only package on x86-64, run

```bash
rustup target add x86_64-unknown-linux-musl
manifest="$(scripts/prepare-kiln-package.sh)"
scripts/verify-release-package.sh "$(dirname "$manifest")"
```

On a host matching the package architecture, run the following rehearsal with
the [recovery tools](RECOVERY.md#quiesced-volume-backup) installed. It uses a
disposable schema-18 database and checks migration, backup, restore and tamper
detection.

```bash
npm run test:recovery -- "$(dirname "$manifest")"
```

For ARM64, install the `aarch64-unknown-linux-musl` Rust target and pass
`--arch arm64`. Cross-compiling also requires `aarch64-linux-musl-gcc` or the
equivalent compiler in `CC_aarch64_unknown_linux_musl`.

For a routed package, use the exact hostnames and the exact Kiln ingress peer.

```bash
route_hosts="music.home.zakstak.com"
route_origins="https://music.home.zakstak.com"
ingress_ips="<exact-Kiln-ingress-IP-or-dedicated-small-CIDR>"

manifest="$(scripts/prepare-kiln-package.sh \
  --timed-lyrics-root /path/to/validated-timed-lyrics-bundle \
  --allowed-hosts "$route_hosts" \
  --allowed-origins "$route_origins" \
  --trusted-proxies "$ingress_ips" \
  --trusted-ingress "$ingress_ips")"
```

Pyre owns deployment access and Kiln owns publication, backups, and runtime
health. Follow the execution host's current Pyre instructions and
[deployment procedure](docs/deployment.md). Forge has a scoped Pyre client;
publication does not require a Saga CLI or a worker VM.

On Forge, verify the installed client:

```bash
~/.local/bin/pyre-lab kiln.doctor
~/.local/bin/pyre-lab kiln.inventory
```

Preserve the exact live rollback package before publication. A directory's
timestamp does not prove that it matches the running deployment. Kiln 2.1
rejects volume size limits that its directory backend cannot enforce, so the
generated manifest omits that declaration. The retained volume, mount, and
backup requirement remain unchanged. The manifest's historical `owner = "saga"`
is a stored identity, not an instruction to use retired Saga tooling.

The generated directory lives under `.kiln-packages/<RELEASE>` and is ignored by
Git. The Dockerfile is required by Kiln, but Docker is not used to compile the
application and no `vendor/` tree is committed or packaged.

Kiln retains music, recordings, Reader artifacts, curated metadata, and SQLite
under `/data/zak-radio`. The image runs as namespace UID 0 under rootless Podman
and rejects real host-root execution. `/live` reports process liveness;
`/health` remains 503 until the full retained-data audit passes. Require
`/health` before promoting a route.

See [ARCHITECTURE](ARCHITECTURE.md) for package and data boundaries and
[RECOVERY](RECOVERY.md) before moving, migrating, backing up, or restoring data.

## Station model

The main station is server-authoritative. Anyone with direct access to this
private service may control it, while cross-origin browser writes, oversized
bodies, and abusive request rates are rejected.

Temporary stations are capability-controlled, listen-only when shared, limited
in number, and deleted after 24 hours of inactivity. Their owner can also end
them early with `DELETE /api/stations/{id}`. When the limit is reached, creation
answers 429 with `Retry-After` set to when the next slot frees up by expiry;
without it, saved stations hold every slot. `X-Station-Limit` gives the number
of stations the limit allows and `X-Station-Limit-Scope` says whether it is the
creator's own limit (`creator`) or the service-wide one (`service`), so the
browser can state the limit plainly. The controller token stays in the creator's
browser and is sent only in mutation bodies. Retrying creation with the same
browser-generated idempotency key returns the original station instead of
consuming another slot.

Saved stations persist across restarts and do not expire. They contain either an
explicit song list or a live library filter. A filter station matches its words
the way Library search does (case and accents folded, British spellings, and
close spellings when nothing matches exactly), so a saved search keeps playing
the songs it showed. Library supports creating, renaming, editing membership,
and deleting them. Add to station carries the selected song into the editor when
creating your first list station.

Like and Dislike are per-browser toggles. The browser remembers its own reaction
for each song, and `POST /api/reaction` with `"remove": true` withdraws it;
counts never go below zero.

Ownership is a capability token stored in the creator's browser, not an account
profile. Shared links are listen-only; clearing browser storage loses that
browser's controls. The station editor can copy a private edit link
(`/library#edit=<station>.<token>`) that moves editing of a saved station to
another browser. The token stays in the URL fragment, so it never reaches the
server's request log; the receiving browser checks it with an empty `PATCH` and
removes it from the address at once. Radio state stays server-authoritative,
Library preview is local, and Reader keeps its own progress while sharing the
same audio element.
