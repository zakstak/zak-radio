import test from "node:test";
import { request } from "node:http";
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { chromium } from "playwright-core";
import { start, tone } from "./fixture.mjs";

const origin = "https://radio.example.test";
const playlist = "a".repeat(32);
const options = { recordingLan: "192.168.5.40/32", allowedOrigins: origin };
const identity = { "X-Identity": "fixture-user" };
const endpoint = "/api/recordings/yoto/";

test("Yoto sync is dormant until configured and scoped to one Dad playlist", async (t) => {
  const { base, root, stop } = await start(t, undefined, options);
  for (const id of [playlist, "b".repeat(32)]) {
    const body = new FormData();
    for (const [k, v] of Object.entries({
      playlist: id,
      name: "Dad",
      revision: 0,
      request: id,
      title: "Example",
    }))
      body.set(k, v);
    body.set("audio", new Blob([tone]), "story.mp3");
    const r = await fetch(base + "/api/recordings/audio", {
      method: "POST",
      headers: identity,
      body,
    });
    assert.equal(r.status, 201);
    assert.equal((await r.json()).yoto, null);
  }
  await stop();
  writeFileSync(
    root + "/recordings/yoto.json",
    JSON.stringify({ playlist, origin, client_id: "public-fixture" }),
    { mode: 0o600 },
  );
  const server = await start(t, root, options);
  const lists = await (
    await fetch(server.base + "/api/recordings", { headers: identity })
  ).json();
  assert.deepEqual(
    lists.playlists.map((p) => p.yoto),
    ["create", null],
  );
  const call = (data, headers = {}) =>
    fetch(server.base + endpoint + "start", {
      method: "POST",
      body: JSON.stringify({ id: playlist, revision: 1, ...data }),
      headers: {
        ...identity,
        Origin: origin,
        "X-Forwarded-Host": "radio.example.test",
        "Content-Type": "application/json",
        "X-Real-IP": "10.0.1.1",
        ...headers,
      },
    });
  assert.equal((await call({}, { "X-Identity": "other" })).status, 404);
  assert.equal((await call({}, { "X-Real-IP": "203.0.113.8" })).status, 403);
  assert.equal((await call({ id: "b".repeat(32) })).status, 409);
  assert.equal((await call({ cardId: "foreign" })).status, 400);
  assert.equal((await call({ revision: 2 })).status, 409);
  const startReply = await call({});
  assert.equal(startReply.status, 200);
  const login = new URL((await startReply.json()).url);
  assert.equal(login.searchParams.get("response_mode"), "query");
  assert.equal(login.searchParams.get("code_challenge_method"), "S256");
  const headers = { "Sec-Fetch-Site": "cross-site" };
  const callback = server.base + "/recordings/yoto?code=fixture&state=test";
  const page = await fetch(callback, { headers });
  assert.equal(page.status, 200);
  assert.equal(page.headers.get("cache-control"), "no-store");
  assert.equal(page.headers.get("referrer-policy"), "no-referrer");
  for (const url of [callback, server.base + endpoint + "return"]) {
    const denied = await fetch(url, { method: "POST", headers });
    assert.equal(denied.status, 403);
  }
});

test("Folio admits only the exact cross-site document navigation", async (t) => {
  const { base } = await start(t);
  const entry = "/recordings?folio=1";
  function visit(path, method = "GET", extra = {}) {
    // fetch() supplies its own mode. Replay the Android Custom Tab headers.
    const headers = {
      "Sec-Fetch-Site": "cross-site",
      "Sec-Fetch-Mode": "navigate",
      "Sec-Fetch-Dest": "document",
      ...extra,
    };
    return new Promise((resolve, reject) => {
      request(base + path, { method, headers }, (res) => {
        res.resume();
        resolve(res.statusCode);
      }).on("error", reject).end();
    });
  }
  assert.equal(await visit(entry), 200);
  assert.equal(await visit(entry, "GET", { "Sec-Fetch-Site": "same-site" }), 200);
  for (const path of ["/recordings", entry + "&x=1", "/api/recordings?folio=1"]) {
    assert.equal(await visit(path), 403);
  }
  for (const method of ["POST", "HEAD", "PATCH"]) {
    assert.equal(await visit(entry, method), 403);
  }
  assert.equal(await visit(entry, "GET", { "Sec-Fetch-Dest": "iframe" }), 403);
  assert.equal(await visit(entry, "GET", { "Sec-Fetch-Mode": "cors" }), 403);
});

test("Dad sync on phone and desktop reviews art, checks owner-only previews and only submits after confirmation", async (t) => {
  const { base } = await start(t);
  const browser = await chromium.launch({
    executablePath: process.env.CHROMIUM || "/usr/bin/chromium",
  });
  t.after(() => browser.close());
  for (const [width, folio] of [[390, false], [1280, false], [360, true]]) {
    const entry = base + (folio ? "/recordings?folio=1" : "/recordings");
    const p = await browser.newPage({
      viewport: { width, height: 844 },
      isMobile: width < 600,
      hasTouch: width < 600,
    });
    p.setDefaultTimeout(5000);
    const errors = [];
    p.on("pageerror", (err) => errors.push(err.message));
    await p.route("https://services.home.zakstak.com/**", (r) => r.abort());
    const tracks = ["The Lantern", "Across the Lake", "The Way Home"].map(
      (title, i) => ({
        id: "r:" + String(i + 1).repeat(32),
        title,
        seconds: 143,
        path: "/listen/" + String(i + 1).repeat(64) + ".mp3",
      }),
    );
    const pixel = "iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAMAAAAoLQ9TAAAAA1BMVEX/h8TxKQESAAAADUlEQVQY02NgGAXIAAABEAAB7JfjegAAAABJRU5ErkJggg==";
    const cover = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAMCAgICAgMCAgIDAwMDBAYEBAQEBAgGBgUGCQgKCgkICQkKDA8MCgsOCwkJDRENDg8QEBEQCgwSExIQEw8QEBD/2wBDAQMDAwQDBAgEBAgQCwkLEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBD/wAARCAAQABADAREAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAj/xAAUEAEAAAAAAAAAAAAAAAAAAAAA/8QAFgEBAQEAAAAAAAAAAAAAAAAAAAUI/8QAFBEBAAAAAAAAAAAAAAAAAAAAAP/aAAwDAQACEQMRAD8AoVbaTAAAf//Z";
    let writes = 0,
      reads = 0,
      returned = false;
    await p.route("**/api/recordings", (r) =>
      r.fulfill({
        json: {
          playlists: [
            ...(folio ? [{
              id: "b".repeat(32),
              name: "Other",
              revision: 1,
              tracks: [],
              yoto: null,
            }] : []),
            {
              id: playlist,
              name: "Dad",
              revision: 3,
              cover: writes ? cover : null,
              tracks: tracks.map((t, i) => ({
                ...t,
                icon: writes && i === 0 ? pixel : null,
              })),
              yoto: writes ? "update" : "create",
            },
          ],
        },
      }),
    );
    await p.route("**" + endpoint + "start", (r) =>
      r.fulfill({
        json: {
          ticket: "first-ticket",
          url: "https://login.yotoplay.com/authorize?fixture=1",
        },
      }),
    );
    await p.route("https://login.yotoplay.com/**", (r) =>
      r.fulfill({
        contentType: "text/html",
        body:
          '<a href="' +
          base +
          '/recordings/yoto?code=one-use&state=example">Allow</a>',
      }),
    );
    await p.route("**" + endpoint + "return", (r) => {
      assert.deepEqual(r.request().postDataJSON(), {
        code: "one-use",
        state: "example",
        ticket: "first-ticket",
      });
      returned = true;
      return r.fulfill({
        json: { id: playlist, revision: 3, ticket: "approved" },
      });
    });
    await p
      .context()
      .addCookies([{ url: base, name: "fixture", value: "auth" }]);
    await p.route("**/listen/**", () =>
      assert.fail("Only the player uses a stream link"),
    );
    await p.route("**/recording-preview/**", async (r) => {
      const headers = await r.request().allHeaders();
      assert.equal(headers.range, "bytes=0-0");
      assert.equal(headers.cookie, "fixture=auth");
      if (++reads === 1)
        return r.fulfill({
          status: 200,
          contentType: "text/html",
          body: "sign in",
        });
      return r.fulfill({
        status: 206,
        contentType: "audio/mpeg",
        headers: { "Content-Range": "bytes 0-0/1200" },
        body: "x",
      });
    });
    let finish;
    const paused = new Promise((resolve) => {
      finish = resolve;
    });
    await p.route("**" + endpoint + "sync", async (r) => {
      const data = r.request().postDataBuffer().toString();
      assert.match(data, /approved/);
      if (!writes) {
        assert.match(data, /name="cover"/);
        assert.ok(data.includes(tracks[0].id));
      }
      assert.ok(!data.includes("/listen/"));
      writes++;
      if (writes === 2) {
        await paused;
        return r.fulfill({ status: 422, body: "" });
      }
      return r.fulfill({ json: { result: "created" } });
    });
    await p.goto(entry);
    await p.locator("#recordingSync").waitFor();
    assert.equal(await p.locator(".app-rail").isVisible(), !folio);
    if (folio) {
      assert.equal(await p.locator("#recordingList").inputValue(), playlist);
      await p.selectOption("#recordingList", { label: "Other" });
      assert.equal(await p.locator("#recordingSync").isVisible(), false);
      await p.selectOption("#recordingList", playlist);
    }
    await p.locator("#recordingSync").click();
    await p.getByText("Allow").click();
    await p.locator("#yotoSheet").waitFor();
    assert.ok(returned);
    assert.equal(p.url(), entry);
    assert.equal(await p.locator(".app-rail").isVisible(), !folio);
    assert.equal(await p.evaluate(() => sessionStorage.getItem("dad-yoto-folio")), null);
    assert.equal(
      await p.evaluate(() => sessionStorage.getItem("dad-yoto-login")),
      null,
    );
    assert.equal(await p.locator("#yotoImages input").count(), 4);
    assert.ok(
      await p
        .locator("#yotoSheet")
        .evaluate((s) => s.scrollWidth <= s.clientWidth),
    );
    assert.equal(writes, 0);
    for (const file of [0, 1])
      await p
        .locator("#yotoImages input")
        .nth(file)
        .setInputFiles({
          name: "icon.png",
          mimeType: "image/png",
          buffer: Buffer.from("image fixture"),
        });
    await p.getByRole("button", { name: "Create Dad" }).click();
    await p.getByText(/Can’t preview/).waitFor();
    assert.equal(writes, 0);
    await p.locator("#yotoSend").click();
    await p
      .locator("#toast")
      .getByText(/Dad created/)
      .waitFor();
    const icon = p.locator("#recordingTracks .recording-art");
    await icon.waitFor();
    assert.equal(await icon.evaluate((el) => getComputedStyle(el).imageRendering), "pixelated");
    assert.equal(await icon.getAttribute("src"), "data:image/png;base64," + pixel);
    assert.equal(await p.locator("#recordingCover img").getAttribute("src"), "data:image/jpeg;base64," + cover);
    assert.equal(await p.locator("#recordingTracks .track-cover-fallback").count(), 2);
    await p.locator("img.recording-art").evaluateAll((images) => Promise.all(images.map((image) => image.decode())));
    assert.equal(reads, 4);
    assert.equal(writes, 1);
    await p.locator("#recordingSync").click();
    await p.getByText("Allow").click();
    await p.getByRole("button", { name: "Update Dad" }).click();
    await p.locator("#yotoCancel", { hasText: "Close" }).click();
    finish();
    await p
      .locator("#toast")
      .getByText(/Yoto declined/)
      .waitFor();
    assert.equal(writes, 2);
    assert.deepEqual(errors, []);
    await p.close();
  }
});
