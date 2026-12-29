import test from "node:test";
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { readFileSync, symlinkSync, unlinkSync } from "node:fs";
import { start, tone, validate } from "./fixture.mjs";

const owner = { "X-Identity": "test-owner" };
const other = { "X-Identity": "someone-else" };
const options = { recordingLan: "192.168.4.0/22" };
const id = () => randomBytes(16).toString("hex");
const get = (base, headers = owner) =>
  fetch(base + "/api/recordings", { headers });
const write = (base, path, data, headers = owner, method = "POST") =>
  fetch(base + path, {
    method,
    headers: { ...headers, "Content-Type": "application/json" },
    body: JSON.stringify(data),
  });
function add(
  base,
  playlist,
  revision,
  key = id(),
  bytes = tone,
  headers = owner,
) {
  const body = new FormData();
  for (const [k, v] of Object.entries({
    playlist,
    revision,
    request: key,
    name: "Private",
    title: "Secret tale " + revision,
  }))
    body.set(k, v);
  body.set("audio", new Blob([bytes]), "../../escape.mp3");
  return fetch(base + "/api/recordings/audio", {
    method: "POST",
    headers,
    body,
  });
}
const stream = (base, path, headers = {}, method = "GET") =>
  fetch(base + "/private-stream", {
    method,
    headers: {
      "X-Radio-Link": path.slice(8, -4),
      "X-Real-IP": "192.168.5.20",
      ...headers,
    },
  });

async function isolated(base, track) {
  const feed = await (await fetch(base + "/api/tracks")).json();
  assert.deepEqual(feed.tracks.map((t) => t.id).sort(), [
    "song0",
    "song1",
    "song2",
  ]);
  assert.doesNotMatch(
    JSON.stringify(feed),
    /Secret tale|listen\/|recording-preview/,
  );
  for (const path of [
    "/api/track/" + track.id,
    "/media/" + track.id + "/audio",
  ]) {
    assert.equal((await fetch(base + path)).status, 404);
  }
  const station = await (
    await write(base, "/api/stations", {
      owner_token: randomBytes(24).toString("hex"),
      idempotency_key: id(),
      track_id: "song0",
    })
  ).json();
  const { station_id, owner_token } = station;
  assert.ok(station_id);
  for (const action of ["select", "play_next", "add_to_queue"]) {
    const r = await write(base, "/api/control", {
      station_id,
      owner_token,
      action,
      track_id: track.id,
    });
    assert.equal(r.status, 400);
    assert.match(await r.text(), /unknown track/);
  }
  let previous;
  for (const action of [
    "play",
    "seek",
    "random",
    "next",
    "next",
    "next",
    "random",
  ]) {
    // Seek past the end so the station clock automatically advances the deck.
    const state = await (
      await write(base, "/api/control", {
        action,
        position: action === "seek" ? 999 : undefined,
      })
    ).json();
    if (action === "seek") assert.notEqual(state.track_id, previous);
    previous = state.track_id;
    assert.match(state.track_id, /^song[0-2]$/);
    assert.equal(
      (
        await fetch(base + "/media/" + state.track_id + "/audio", {
          headers: { Range: "bytes=0-3" },
        })
      ).status,
      206,
    );
  }
  const body = new FormData();
  body.set("title", "Private");
  body.set("artist", "Test");
  body.set("audio", new Blob([tone]), "test.mp3");
  assert.equal(
    (
      await fetch(base + "/api/tracks", {
        method: "POST",
        body,
        headers: owner,
      })
    ).status,
    409,
  );
}

test("private recordings stay outside music, survive restart, and only play by scoped links", async (t) => {
  const { base, root, stop } = await start(t, undefined, options);
  const playlist = id(),
    key = id();
  assert.equal((await get(base, {})).status, 401);
  assert.equal(
    (await fetch(base + "/api/recordings/audio", { method: "POST" })).status,
    401,
  );
  assert.equal(
    (await get(base, { ...owner, Authorization: "Bearer zru_test" })).status,
    403,
  );
  assert.equal(
    (
      await fetch(base + "/api/recordings/audio", {
        method: "POST",
        headers: { ...owner, Origin: "https://other.test" },
      })
    ).status,
    403,
  );
  assert.equal(
    (await add(base, playlist, 0, key, Buffer.from("bad"))).status,
    400,
  );
  assert.equal(
    (
      await add(
        base,
        playlist,
        0,
        key,
        readFileSync(root + "/music-library/album/Test/song0/audio.mp3"),
      )
    ).status,
    409,
  );
  const response = await add(base, playlist, 0, key);
  assert.equal(response.status, 201);
  const first = await response.json();
  assert.deepEqual(await (await add(base, playlist, 0, key)).json(), first);
  assert.equal((await add(base, playlist, 1, id(), tone, other)).status, 404);
  assert.deepEqual(await (await get(base, other)).json(), { playlists: [] });
  const track = first.tracks[0];
  assert.equal(track.seconds, 1);
  assert.match(track.path, /^\/listen\/[a-f0-9]{64}\.mp3$/);
  assert.equal((await fetch(base + "/listen/")).status, 404);
  assert.equal((await fetch(base + track.path)).status, 404);
  assert.equal((await fetch(base + "/private-stream")).status, 404);
  const preview = base + "/recording-preview/" + track.id;
  assert.equal((await fetch(preview)).status, 401);
  assert.equal((await fetch(preview, { headers: other })).status, 404);
  assert.equal((await fetch(preview, { headers: owner })).status, 200);
  for (const ip of ["", "10.0.0.1", "203.0.113.9", "192.168.4.1,192.168.4.2"]) {
    assert.equal(
      (await stream(base, track.path, { "X-Real-IP": ip })).status,
      404,
    );
  }
  assert.equal(
    (await stream(base, track.path, { "X-Radio-Link": "0".repeat(64) })).status,
    404,
  );
  assert.equal((await stream(base, track.path, {}, "POST")).status, 405);
  for (const method of ["HEAD", "GET"]) {
    const r = await stream(base, track.path, {}, method);
    assert.equal(r.status, 200);
    assert.equal(r.headers.get("content-type"), "audio/mpeg");
    assert.equal(r.headers.get("content-length"), String(tone.length));
    assert.match(r.headers.get("cache-control"), /no-store/);
    assert.deepEqual(
      Buffer.from(await r.arrayBuffer()),
      method === "HEAD" ? Buffer.alloc(0) : tone,
    );
  }
  const part = await stream(base, track.path, { Range: "bytes=77-" });
  assert.equal(part.status, 206);
  assert.equal(
    part.headers.get("content-range"),
    `bytes 77-${tone.length - 1}/${tone.length}`,
  );
  assert.deepEqual(Buffer.from(await part.arrayBuffer()), tone.subarray(77));
  for (const Range of ["bytes=999999-", "bytes=1-3,5-9"]) {
    const r = await stream(base, track.path, { Range });
    assert.equal(r.status, 416);
    assert.equal(r.headers.get("content-range"), "bytes */" + tone.length);
  }
  const resumed = await stream(
    base,
    track.path,
    { Range: "bytes=7-53" },
    "HEAD",
  );
  assert.equal(resumed.status, 206);
  assert.equal(resumed.headers.get("content-length"), "47");
  assert.equal((await resumed.arrayBuffer()).byteLength, 0);
  const second = await (await add(base, playlist, 1)).json();
  const patch = (data, headers = owner) =>
    write(base, "/api/recordings", data, headers, "PATCH");
  assert.equal((await patch(second, other)).status, 404);
  assert.equal((await patch(first)).status, 409);
  assert.equal(
    (await patch({ ...second, tracks: [track, track] })).status,
    400,
  );
  second.name = "Updated";
  second.tracks.reverse();
  second.tracks[1].title = "Renamed";
  const updated = await (await patch(second)).json();
  assert.deepEqual(updated.tracks, second.tracks);
  await isolated(base, track);
  await stop();
  validate(root);
  const again = await start(t, root, options);
  assert.deepEqual((await (await get(again.base)).json()).playlists, [updated]);
  await isolated(again.base, track);
  assert.equal((await stream(again.base, track.path)).status, 200);
  const rotated = await (
    await write(
      again.base,
      "/api/recordings",
      { ...updated, rotate: track.id },
      owner,
      "PATCH",
    )
  ).json();
  assert.equal((await stream(again.base, track.path)).status, 404);
  assert.equal((await stream(again.base, rotated.tracks[1].path)).status, 200);
  assert.deepEqual(rotated.tracks[0], updated.tracks[0]);
  await again.stop();
  const closed = await start(t, root);
  assert.equal((await stream(closed.base, rotated.tracks[1].path)).status, 404);
  assert.equal(
    (await (await get(closed.base)).json()).playlists[0].tracks[0].path,
    null,
  );
  await closed.stop();
  const file = root + "/recordings/" + track.id.slice(2) + ".mp3";
  unlinkSync(file);
  symlinkSync(root + "/music-library/album/Test/song0/audio.mp3", file);
  assert.throws(() => validate(root));
});
