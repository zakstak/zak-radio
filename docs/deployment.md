# Deploy Zak Radio through Pyre and Kiln

Zak Radio owns its package and retained-data compatibility. Pyre owns the
execution host and scoped client. Kiln owns backup and publication transactions.
Resolve the actual Pyre checkout and revision on the execution host, then read
its `AGENTS.md`, `docs/ownership.md`, `docs/plan.md`, and
`docs/kiln-releases.md`. Saga source is frozen provenance. Existing owner names,
volume keys, and service paths can retain `saga` without making Saga the
deployment owner.

## Prepare the release

1. Build from the selected release revision with
   `scripts/prepare-kiln-package.sh`. Use the live deployment's exact routing
   settings and qualified lyrics bundle, as described in the README.
2. Run `scripts/verify-release-package.sh PACKAGE_DIRECTORY`.
3. Run the installed Pyre client's `kiln.doctor` and `kiln.inventory`. Forge's
   verified entrypoint is `~/.local/bin/pyre-lab`. Discover the installed path
   when executing elsewhere.
4. Read Music's `currentDeployment` through Kiln's authenticated `/api/state`.
   Preserve that deployment's complete package and compare its content digest
   with the recorded `packageDigest`. Preserve file modes as well as bytes. The
   newest local package directory can be older than the live release.
5. Verify application schema compatibility and retain the prior runtime for
   recovery. Keep runtime data and credentials outside Git.

## Publish with the current owner workflow

When the installed Pyre policy qualifies both manifests, use its normal
transaction:

```sh
pyre-lab kiln.release-plan music "$manifest" "$previous_manifest"
pyre-lab kiln.release music "$manifest" "$previous_manifest"
```

The previous manifest must point at the complete, verified live package. The
release command backs up retained data, rechecks the deployment, publishes, and
verifies committed state. A lost response requires state reconciliation before
another attempt.

Forge's profile observed on November 6, 2026 still contains the obsolete volume
quota. It rejects the corrected manifest before publication. The release below
used Kiln's native API with the existing scoped Forge credential instead.
Neither the installed profile nor authentication policy changed. A future Pyre
profile update belongs to Pyre's owner procedure.

For that supported native path, use Kiln's current typed client or operator UI:

1. Freeze a `PublishRequest` containing the qualified package bytes, modes,
   package digests, and supported manifest. Bind its idempotency key to the
   current deployment and candidate. Preserve the request's SHA-256.
2. Plan `/api/product/backup` with `app: "music"` and `mode: "dryRun"`.
3. Apply that exact backup plan with `expectedPlanDigest` and a stable
   idempotency key. Require a successful receipt covering every required volume.
4. Recheck the current deployment, then submit the frozen request once to
   `/api/deployments/publish`.
5. Verify the committed deployment and package digest through `/api/state`.
   Check runtime `/health`, the retained volume identity, and the intended
   access route. Public HTTPS requires the existing SSO session.

Do not install the frozen `saga appv` client to repair a Pyre policy mismatch.
Kiln's producer contracts define request schemas and publication behavior.
Compatible code rollback uses retained current data and a supported manifest. It
does not restore an old database over newer writes.

## Song upload gateway configuration

The reviewed Music gateway configuration is
[`deploy/zak-radio.nginx.conf`](../deploy/zak-radio.nginx.conf). It preserves
the existing SSO flow and trusted `X-Zakstak-Authenticated-User` identity for
browser requests. Package this release with that upload identity header and the
live deployment's existing routing settings and lyrics bundle.

The gateway exposes `/ai.json`, `/.well-known/ai.json`, and the OpenAPI document
without SSO. Bearer requests to the upload and capability endpoints reach the
app's key validation. Requests with no cookie or credential reach the same
validation. Key management and other application routes retain SSO. The gateway
discards supplied identity headers on the agent route and permits 33 MiB bodies
on the two upload routes. The internal auth check accepts the same
Content-Length without forwarding request bodies.

Before activating this configuration through the Pyre owner lane, run its
isolated gateway test on a host with nginx and Python 3:

```sh
scripts/test-song-upload-gateway.sh
```

The test binds temporary loopback ports with mock SSO and app servers. It reads
no production TLS keys, sockets, identities, or data volumes. The owner must
preserve the exact current gateway file, reject unexpected live-file changes,
validate the complete nginx configuration, and reload the existing service. On
validation or reload failure, restore the preserved file before retrying.

## Private home streaming

Zak Radio owns the recording format, management API and link validation. Kiln
owns the always-on Music service, private application ingress, package and
retained volume. Pyre owns the LAN, DNS, TLS and gateway changes. Publishing the
app and activating the gateway are separate operations. Keep the current gateway
and card unchanged until their respective rollouts are authorized.

1. Follow Pyre’s `docs/music-private-stream.md`. The sample subnet in the
   producer configuration is for isolated tests. Render the gateway with the
   verified, reserved player address (/32). Confirm what nginx sees and exclude
   guest, public and forwarded traffic. Reject a shared proxy or NAT that hides
   the player. Keep the private listener, firewall, DNS and certificate chain.
   Never open a public port, add a blanket SSO exception or trust a
   client-supplied address.
2. Run `scripts/test-song-upload-gateway.sh`. It substitutes isolated loopback
   addresses and checks allowed and denied sources, forged headers, sign-in,
   path shape, method restrictions, forwarding and log redaction. Run `npm test`
   for application and browser coverage. Rehearse backup and restore with
   `npm run test:recovery -- PACKAGE_DIRECTORY`.
3. Add `--recording-lan "$verified_player_ipv4/32"` and
   `--upload-identity-header X-Zakstak-Authenticated-User` to the routed package
   command above, preserving exact live ingress peers and the lyrics bundle. Use
   the same reservation in both configurations. The server option also accepts
   `ZAK_RADIO_RECORDING_LAN`. It requires one private IPv4 prefix of /16 or
   narrower. Omitting it disables link reads and export. Management and preview
   always require trusted SSO.
4. Use the backup, publication and nginx activation procedures above. Confirm
   the gateway overwrites identity on the authenticated routes and sends only
   canonical, query-free `GET` or `HEAD` requests for one 256-bit link through
   the LAN exception. It rewrites the URI to `/private-stream`, strips
   credentials and forwards the capability in `X-Radio-Link` with `X-Real-IP`
   and range headers. Kiln must preserve those headers. External requests to the
   internal path must return 404. Keep request URLs, headers, response bodies
   and exports out of diagnostics, access logs and caches.
5. Start with a disposable MP3. From the admitted test peer without cookies or
   auth headers, verify trusted HTTPS and DNS, HEAD length, full GET byte
   equality, `audio/mpeg`, resume with `Range: bytes=100-` (206), and a range
   past EOF (416 with the complete size). Check denial from outside that LAN.
   Reset the test link and verify the old one returns 404. Recheck signed-out
   management redirects, signed-in preview, normal Radio and health. On failure,
   close the exception first and restore the preserved gateway. Keep the
   retained volume and use the qualified previous package if needed. A
   pre-feature binary cannot enforce the private digest exclusion. Suspend song
   uploads during such a rollback.

### Enable Dad sync after approval

The Music owner enables this optional integration for one existing local
playlist. The operator must first verify home streaming above. A player can
stream only while it can reach the home service. The browser checks one byte
range per recording through the owner’s signed-in preview before a write. This
checks the source files only. Verify anonymous streaming separately from the
reserved player. Never add a browser or a shared gateway to its allowlist.

1. Sign in to Zak Radio, create **Dad** in On demand, and import the numbered
   MP3s. Check titles, order, home links, and SSO with disposable data before
   using private content. Keep all real audio and art outside the checkout,
   package, logs and test fixtures.
2. Register the exact Music HTTPS origin plus `/recordings/yoto` as an allowed
   callback for the public Yoto developer app. Keep the existing callbacks. Use
   [authorization code with PKCE](https://yoto.dev/authentication/browser-auth).
   Yoto returns the authorization code in the callback query. Keep request
   logging disabled for this route. The page clears the query from browser
   history before exchanging the code and sends no referrer. No client secret,
   refresh token, device permission or permanent API key is required. The Music
   process needs DNS and outbound HTTPS to `login.yotoplay.com` and
   `api.yotoplay.com`. Follow Pyre and Kiln owner procedures for approved
   changes. Keep SSO on the callback and all sync routes. The reviewed gateway
   allows a larger multipart body on the sync endpoint for optional images.
   Rehearse with `scripts/test-song-upload-gateway.sh`.
3. Back up the volume and follow the Music owner's stopped-volume procedure. In
   the private recording index, identify the authorized user's **local**
   playlist ID. Never use a Yoto card ID, an owner hash or a track link here.
   With the service stopped, place a service-owned, mode 0600 file at
   `recordings/yoto.json` in the retained volume. Use this shape with actual
   values supplied privately.

   ```json
   {
     "playlist": "<32 lowercase hexadecimal characters>",
     "client_id": "<public Yoto app client ID>",
     "origin": "https://music.example.test"
   }
   ```

   The origin must exactly match a configured HTTPS origin without a trailing
   slash. The service reads the file at startup. Missing or invalid settings
   disable sync. Confirm that only the designated owner and playlist get the
   button and another signed-in account cannot start a sync.

4. On the home LAN choose **Sync to Yoto**, sign in and review the order. Choose
   the portrait JPEG and the matching icon for each chapter on the first sync.
   Confirm **Create Dad** only after verifying there is no existing Dad on that
   account. Yoto receives titles, stream links, timing, sizes and chosen
   artwork. The MP3s stay on the home host. Readback verifies the ordered stream
   metadata and artwork. Once verified, link the new private playlist to a
   user-selected card once in Yoto. Test playback on the Mini with the phone and
   workstation off, including chapter changes and resume.
5. Add or edit tracks locally, then use **Sync to Yoto** and **Update Dad**. The
   same Yoto playlist ID is reused. Blank image selections keep the existing
   cover and chapter icons. If a link is revoked, sync again to replace it. A
   local edit alone never publishes anything.

If a write was interrupted, **Check Dad** reads the remote state without
publishing. Repeat sync after a successful check to apply outstanding edits. A
missing bound playlist, a pre-existing unbound Dad or conflicting remote edits
stop the operation. An unresolved first create stays blocked until the owner
reconciles the remote account and retained index. Do not blindly retry creation,
repoint an ID, or restore a stale index. A backup restore can roll back link
revocations and binding history. Disable sync while reconciling. To turn the
integration off, remove the optional configuration from the stopped volume,
preserve the recording index and restart **the same binary** under owner
control. After the first journal entry, the preceding On demand binary cannot
round-trip the binding. It refuses all recording writes including uploads and
link rotation. Close the stream route before such a rollback and keep it closed
until a compatible binary can revoke links. Never strip the binding or replace
the index with an older copy to work around this. Revoke the app grant in Yoto
if needed. This leaves the playlist and previously shared links intact. Disable
the gateway exception to stop all streaming.

## November 6, 2026 release checkpoint

Producing host: Forge. Runtime: primary Proxmox VM216, hostname
`saga-apphost-vnext`, UUID `eb4ca454-0b24-4019-92c3-d96f9a484644`. Kiln runs
version 2.1.0.

- Source: `v0.2.0`, commit `54b6611801b40def9b0f8c29849b27fad58c5975`.
- Package release:
  `ef4e076c50d46a626667fefd6f301e67986e036c6e6de91d9ffef458bbfe0295`.
- Kiln package:
  `sha256:20eb8ba13ecf53d3388448a95527097220fcc89b524760677dd1f8a2d1ee0ab4`.
- Previous deployment:
  `dep_ae74a9b51f4a1425b0250cdf7107639679f667f65c79e3b3d293e28d6a8d1ec7`.
- Committed deployment:
  `dep_706e17525e1650478314645d542a74ff1ebeee28c35c325639bc4ec1ddc10fbb`.
- Retained volume: `vol_a97aeabaa48f446b2c1bcc57`, mounted at `/data/zak-radio`.
- Schema: 18 before and after. The backup captured 1,854 retained files,
  totalling 1,605,169,462 bytes.

The tagged package bytes remain unchanged. Its external deployment manifest
removes only the unsupported `size-limit-bytes` declaration. This package script
correction makes future generated manifests compatible with Kiln 2.1. The
bundled lyrics and routing settings match the prior live package.

Verification passed all four Kiln publication gates and all eight application
health checks. Radio, Library, and Reader returned HTTP 200. The catalog retains
156 tracks and one Reader item. Served JavaScript and CSS hashes match the
tagged package, and a media range request returned HTTP 206. Public HTTPS
redirects to the existing SSO login. A signed-in device session was not
retested.

Private request bytes, the exact rollback package, and transaction receipts
remain on Forge under `~/.local/state/zak-radio-release-20261106/`. They are not
repository assets or a substitute for retained server-side backups.
