import test from "node:test";
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import {
  appendFileSync,
  readFileSync,
  writeFileSync,
  symlinkSync,
  unlinkSync,
  utimesSync,
  linkSync,
} from "node:fs";
import { start, tone, validate, volume } from "./fixture.mjs";

const write = (url, data, method = "POST", extra = {}) =>
  fetch(url, {
    method,
    headers: { "Content-Type": "application/json", ...extra },
    body: JSON.stringify(data),
  });

test("shared stations, saved search, queue ownership and live events", async (t) => {
  const { base } = await start(t);
  const feed = await fetch(base + "/api/station/events", {
    signal: AbortSignal.timeout(5000),
  });
  const reader = feed.body.pipeThrough(new TextDecoderStream()).getReader();
  let events = "";
  async function until(pattern) {
    while (!pattern.test(events)) {
      const { value, done } = await reader.read();
      assert.equal(done, false);
      events += value;
    }
  }
  await until(/event: presence/);
  const changed = await write(base + "/api/control", { action: "next" });
  assert.equal(changed.status, 200);
  await until(
    new RegExp('"revision":' + (await changed.json()).revision + "\\b"),
  );
  await reader.cancel();
  const credentials = () => ({
    owner_token: randomBytes(24).toString("hex"),
    idempotency_key: randomBytes(16).toString("hex"),
  });
  const stations = base + "/api/stations";
  const create = { ...credentials(), track_id: "song0" };
  const { station_id, owner_token } = await (
    await write(stations, create)
  ).json();
  assert.ok(station_id);
  assert.equal(
    (await (await write(stations, create)).json()).station_id,
    station_id,
  );
  const next = { station_id, action: "play_next", track_id: "song1" };
  assert.equal((await write(base + "/api/control", next)).status, 403);
  const queued = await write(base + "/api/control", { ...next, owner_token });
  assert.deepEqual((await queued.json()).queue, ["song1"]);
  const saved = await (
    await write(stations, {
      ...credentials(),
      name: "Harbour",
      source_type: "filter",
      filter_query: "harbour",
    })
  ).json();
  const station = await (
    await fetch(base + "/api/station?station_id=" + saved.station_id)
  ).json();
  assert.equal(station.track_id, "song0");
  const edit = { name: "New name", owner_token: saved.owner_token };
  const url = stations + "/" + saved.station_id;
  assert.equal(
    (await write(url, edit, "PATCH", { Origin: "https://other.test" })).status,
    403,
  );
  assert.equal((await write(url, edit, "PATCH")).status, 200);
  assert.equal(
    (await write(url, { owner_token: saved.owner_token }, "DELETE")).status,
    200,
  );
  for (const remove of [false, true, true]) {
    const reaction = await write(base + "/api/reaction", {
      track_id: "song1",
      reaction: "like",
      remove,
    });
    assert.equal((await reaction.json()).like_count, remove ? 0 : 1);
  }
});

test("open event streams share a client limit and release it on disconnect", async (t) => {
  const { base } = await start(t);
  const url = base + "/api/station/events";
  const controller = new AbortController();
  const connect = (ip = "192.0.2.1") =>
    fetch(url, {
      headers: { "X-Real-IP": ip },
      signal: AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]),
    });
  try {
    const feeds = await Promise.all(
      Array.from({ length: 16 }, () => connect()),
    );
    for (const feed of feeds) assert.equal(feed.status, 200);
    const full = await connect();
    assert.equal(full.status, 429);
    assert.equal(full.headers.get("retry-after"), "1");
    assert.equal((await connect("192.0.2.2")).status, 200);
    assert.equal((await fetch(base + "/api/station")).status, 200);
    await Promise.all(feeds.map((feed) => feed.body.cancel()));
    assert.equal((await connect()).status, 200);
  } finally {
    controller.abort();
  }
});

test("scoped uploads, Reader conflict handling, restart and stopped validation", async (t) => {
  const { base, root, stop } = await start(t);
  const keys = base + "/api/song-upload/keys";
  const identity = { "X-Identity": "listener" };
  const issued = await write(keys, { name: "test" }, "POST", identity);
  assert.equal(issued.status, 201);
  const { token, key } = await issued.json();
  const headers = { Authorization: "Bearer " + token };
  assert.equal((await fetch(base + "/api/station", { headers })).status, 403);
  const form = new FormData();
  form.append("title", "Demo");
  form.append("artist", "Zak");
  form.append("audio", new Blob([tone], { type: "audio/mpeg" }), "demo.mp3");
  const upload = () =>
    fetch(base + "/api/tracks", { method: "POST", headers, body: form });
  const uploaded = await upload();
  assert.equal(uploaded.status, 201);
  const { track } = await uploaded.json();
  assert.equal((await (await upload()).json()).existing_track_id, track.id);
  const res = await fetch(base + "/media/" + track.id + "/audio", {
    headers: { Range: "bytes=0-7" },
  });
  assert.equal(res.status, 206);
  assert.deepEqual(Buffer.from(await res.arrayBuffer()), tone.subarray(0, 8));
  assert.equal(
    (await fetch(keys + "/" + key.id, { method: "DELETE", headers: identity }))
      .status,
    200,
  );
  assert.equal(
    (await fetch(base + "/api/tracks", { method: "POST", headers })).status,
    401,
  );
  const playback = base + "/api/reader/playback";
  const progress = {
    item_id: "test",
    position: 0.1,
    segment_index: 0,
    base_revision: 0,
  };
  assert.equal((await write(playback, progress)).status, 200);
  assert.equal((await write(playback, progress)).status, 409);
  await stop();
  validate(root);
  const restarted = await start(t, root);
  assert.equal(
    (await (await fetch(restarted.base + "/api/tracks")).json()).tracks.length,
    4,
  );
  assert.equal(
    (
      await (
        await fetch(restarted.base + "/api/reader/playback?item_id=test")
      ).json()
    ).position,
    0.1,
  );
  await restarted.stop();
  appendFileSync(root + "/music-library/album/Test/song0/audio.mp3", "x");
  assert.throws(() => validate(root), /invalid audio/);
});

test("imported catalog ordering, conditional ranges and retained file boundaries", async (t) => {
  const root = volume();
  const index = root + "/music-library/index.json";
  const doc = JSON.parse(readFileSync(index, "utf8"));
  doc.tracks.forEach((track, i) => {
    track.batch_index = [2, "3", 1][i];
    track.artist = null;
  });
  doc.tracks[0].title = null;
  const dir = root + "/music-library/album/Test/song0/";
  const modified = new Date("2025-01-01T12:34:56Z");
  utimesSync(dir + "audio.mp3", modified, modified);
  writeFileSync(
    dir + "lyrics.timed.json",
    JSON.stringify({
      version: 2,
      track_id: "song0",
      duration: doc.tracks[0].duration,
      audio_sha256: doc.tracks[0].audio_sha256,
      origin: "provided",
      display_text: "Untimed line",
      cues: null,
      quality: { status: "warning" },
    }),
  );
  writeFileSync(index, JSON.stringify(doc));
  writeFileSync(
    root + "/curated-tracks.json",
    JSON.stringify({ tracks: { song1: { artist: null, cover: null } } }),
  );
  const { base, stop } = await start(t, root);
  const tracks = await (await fetch(base + "/api/tracks")).json();
  assert.deepEqual(
    tracks.tracks.map((t) => t.id),
    ["song2", "song0", "song1"],
  );
  assert.equal(
    (await (await fetch(base + "/api/station")).json()).track_id,
    "song2",
  );
  assert.equal(
    (await (await fetch(base + "/api/track/song0")).json()).lyrics,
    "Untimed line",
  );
  const url = base + "/media/song0/audio";
  const response = await fetch(url, { method: "HEAD" });
  const etag = response.headers.get("etag");
  assert.ok(etag);
  for (const [condition, expected] of [
    [{ "If-Match": '"changed"' }, 412],
    [{ "If-None-Match": "W/" + etag }, 304],
    [{ "If-Modified-Since": "Thu, 01 Jan 2099 00:00:00 GMT" }, 304],
    [{ "If-Unmodified-Since": "Thu, 01 Jan 1970 00:00:00 GMT" }, 412],
    [{ "If-Range": etag }, 206],
    [{ "If-Range": "Wednesday, 01-Jan-25 12:34:56 GMT" }, 206],
    [{ "If-Range": '"stale"' }, 200],
    [{ Range: "bytes=0-1,4-5" }, 416],
    [{ "Sec-Fetch-Site": "cross-site" }, 403],
  ]) {
    const res = await fetch(url, {
      headers: { Range: "bytes=2-4", ...condition },
    });
    await res.arrayBuffer();
    assert.equal(res.status, expected, JSON.stringify(condition));
  }
  await stop();
  validate(root);
  const original = root + "/curated-tracks.json";
  for (const makeLink of [symlinkSync, linkSync]) {
    const alias = root + "/other.json";
    makeLink(original, alias);
    assert.throws(() => validate(root), /unsupported retained entry/);
    unlinkSync(alias);
  }
});

test("the browser receives the same WebAssembly with each content encoding", async (t) => {
  const { base } = await start(t);
  const wasm = readFileSync("static/wasm/radio_bg.wasm");
  for (const [accept, coding] of [
    ["br, gzip", "br"],
    ["br;q=0, gzip", "gzip"],
    ["identity", null],
  ]) {
    const res = await fetch(base + "/static/wasm/radio_bg.wasm", {
      headers: { "Accept-Encoding": accept },
    });
    assert.equal(res.headers.get("content-encoding"), coding);
    assert.equal(res.headers.get("content-type"), "application/wasm");
    assert.match(res.headers.get("vary"), /accept-encoding/i);
    assert.deepEqual(Buffer.from(await res.arrayBuffer()), wasm);
  }
});
