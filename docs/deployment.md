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

1. Confirm the actual device subnet and the address nginx sees. The candidate
   gateway allows only `192.168.4.0/22`, the home route observed from Forge.
   Verify this includes the player and excludes guest, public and forwarded
   traffic. Reject a shared proxy or NAT that hides the client. Keep the private
   listener, firewall, DNS and certificate chain. Never open a public port, add
   a blanket SSO exception or trust a client-supplied address.
2. Run `scripts/test-song-upload-gateway.sh`. It substitutes isolated loopback
   addresses and checks allowed and denied sources, forged headers, sign-in,
   path shape, method restrictions, forwarding and log redaction. Run `npm test`
   for application and browser coverage. Rehearse backup and restore with
   `npm run test:recovery -- PACKAGE_DIRECTORY`.
3. Add `--recording-lan 192.168.4.0/22` and
   `--upload-identity-header X-Zakstak-Authenticated-User` to the routed package
   command above, preserving exact live ingress peers and the lyrics bundle.
   Match any owner-approved subnet correction in both configurations. The server
   option also accepts `ZAK_RADIO_RECORDING_LAN`. It requires one private IPv4
   prefix of /16 or narrower. Omitting it disables link reads and export.
   Management and preview always require trusted SSO.
4. Use the backup, publication and nginx activation procedures above. Confirm
   the gateway overwrites identity on the authenticated routes and sends only
   canonical, query-free `GET` or `HEAD` requests for one 256-bit link through
   the LAN exception. It rewrites the URI to `/private-stream`, strips
   credentials and forwards the capability in `X-Radio-Link` with `X-Real-IP`
   and range headers. Kiln must preserve those headers. External requests to the
   internal path must return 404. Keep request URLs, headers, response bodies
   and exports out of diagnostics, access logs and caches.
5. Start with a disposable MP3. From the device LAN without cookies or auth
   headers, verify trusted HTTPS and DNS, HEAD length, full GET byte equality,
   `audio/mpeg`, resume with `Range: bytes=100-` (206), and a range past EOF
   (416 with the complete size). Check denial from outside that LAN. Reset the
   test link and verify the old one returns 404. Recheck signed-out management
   redirects, signed-in preview, normal Radio and health. On failure, close the
   exception first and restore the preserved gateway. Keep the retained volume
   and use the qualified previous package if needed. A pre-feature binary cannot
   enforce the private digest exclusion. Suspend song uploads during such a
   rollback.

### Moving a linked audio card after approval

Use **On demand** to import the original files privately in numbered order.
Compare each stream with its original from the home network. Do not place
recordings, artwork, private URLs, card IDs or authorization data in the
repository, test fixtures, shell history or release package.

Use supported Yoto Developer API access with fresh authorization. Read the
existing private playlist again, retain a secure rollback copy and match the
chapter order, titles, cover and display icons. Stop on any unexpected change.
Update only the stream URLs in that playlist, preserving its ID, `type: stream`
and `format: mp3`. Never upload audio to Yoto, create another playlist or relink
the card. Read back and compare the metadata. Test the physical card with the
workstation server and phone off, including a chapter change and a resume.
Restore the saved metadata if validation fails and recheck the prior source's
availability. Streaming requires the home network and the always-on service.
Offline downloads are unverified.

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
