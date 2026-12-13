import { test } from "node:test";
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { chromium } from "playwright-core";
import { start, volume } from "./fixture.mjs";

test("Radio, Library and Reader share a player across desktop and phone navigation", async (t) => {
  const { base } = await start(t);
  const browser = await chromium.launch({
    executablePath: process.env.CHROMIUM || "/usr/bin/chromium",
  });
  t.after(() => browser.close());
  const errors = [];
  for (const width of [1366, 390]) {
    const page = await browser.newPage({ viewport: { width, height: 850 } });
    page.setDefaultTimeout(6000);
    page.on("pageerror", (error) => errors.push(error.stack));
    await page.route("https://services.home.zakstak.com/**", (route) =>
      route.abort(),
    );
    await page.goto(base);
    await page.locator("#title").filter({ hasText: "Glass Harbor" }).waitFor();
    await page.locator("#emptyCover svg").waitFor();
    await page.locator("#radioNext").press("Enter");
    assert.equal(
      await page.evaluate(() => document.activeElement.id),
      "radioQueueTitle",
    );
    await page.locator("#playPause").click();
    await page.waitForFunction(
      () => document.querySelector("audio")?.currentTime > 0,
    );
    await page.locator('.primary-nav [data-route="/library"]').click();
    await page.locator("#player").waitFor();
    await page
      .locator("#libraryTracks .track-cover-fallback")
      .first()
      .waitFor();
    assert.ok(await page.locator("#libraryJumpAll").isHidden());
    const more = page.getByRole("button", { name: "More song filters" });
    if (width === 390) {
      await more.click();
      await page.waitForFunction(
        () => document.querySelector("#libraryFilterRow").scrollLeft > 0,
      );
    } else {
      assert.ok(await more.isHidden());
    }
    await page.locator("#librarySearch").fill("harbour");
    const cards = page.locator("#libraryTracks");
    await cards.getByText("Glass Harbor", { exact: true }).first().waitFor();
    await cards.locator('[data-track-id="song1"]').waitFor({ state: "hidden" });
    assert.doesNotMatch(await cards.innerText(), /Aurora/);
    assert.equal(await page.locator("audio").count(), 1);
    await page.locator("#librarySaveFilter").click();
    await page.locator("dialog[open]").first().waitFor();
    await page.goBack();
    await page.locator("dialog[open]").first().waitFor({ state: "hidden" });
    await page.locator('.primary-nav [data-route="/reader"]').click();
    await page.locator('#readerItems [data-item-id="test"]').first().click();
    await page
      .locator("#readerTitle")
      .filter({ hasText: "Night Train" })
      .waitFor();
    await page
      .getByText("A reading for the train.", { exact: true })
      .first()
      .waitFor();
    await page.getByRole("progressbar", { name: "Item progress" }).waitFor();
    assert.ok(
      await page.evaluate(() => {
        const root = document.documentElement;
        return root.scrollWidth <= root.clientWidth;
      }),
    );
    assert.equal(await page.locator("audio").count(), 1);
    assert.deepEqual(errors, []);
    await page.close();
  }
});

test("Android controls handle late replies, Next, Stop and Reader seeks", async (t) => {
  const { base } = await start(t);
  const browser = await chromium.launch({
    executablePath: process.env.CHROMIUM || "/usr/bin/chromium",
  });
  t.after(() => browser.close());
  const page = await browser.newPage();
  page.setDefaultTimeout(6000);
  await page.route("https://services.home.zakstak.com/**", (route) =>
    route.abort(),
  );
  await page.addInitScript(() => {
    window.outbound = [];
    window.hostReply = (message) =>
      window.ZakstakNativeBridge.onmessage({
        data: JSON.stringify({ schema: "zakstak.native.v1", ...message }),
      });
    window.ZakstakNativeBridge = {
      postMessage(raw) {
        const message = JSON.parse(raw);
        if (message.schema !== "zakstak.native.v1") return;
        outbound.push(message);
        if (window.autoReady && message.type === "media.prepare") {
          hostReply({
            type: "media.ready",
            requestId: message.requestId,
            ready: true,
          });
        }
        if (message.type === "hello") {
          hostReply({
            type: "capabilities",
            foregroundMediaPreparation: true,
            mediaBuffering: true,
            mediaSkipNext: true,
          });
        }
      },
    };
    window.command = (command) =>
      window.dispatchEvent(
        new CustomEvent("zakstak-native-media-command", {
          detail: { command },
        }),
      );
  });
  await page.goto(base);
  await page.locator("#title").filter({ hasText: "Glass Harbor" }).waitFor();
  const requests = (n) =>
    page.waitForFunction(
      (n) => outbound.filter((m) => m.type === "media.prepare").length === n,
      n,
    );
  await page.locator("#download:enabled").click();
  const saved = page.locator("#download[data-downloaded]");
  await saved.waitFor();
  await page.locator("#playPause").click();
  await requests(1);
  const audio = page.locator("audio");
  assert.match(await audio.getAttribute("src"), /^blob:/);
  await saved.click();
  await saved.waitFor({ state: "hidden" });
  await page.evaluate(() => {
    command("pause");
    const { requestId } = outbound.find((m) => m.type === "media.prepare");
    hostReply({ type: "media.ready", requestId, ready: true });
  });
  assert.equal(
    await page.evaluate(() => document.querySelector("audio").paused),
    true,
  );
  assert.match(await audio.getAttribute("src"), /^\/media\/song0\//);
  // This time the native start completes after removal, with Radio already cued.
  await page.locator("#download").click();
  await saved.waitFor();
  await page.request.post(base + "/api/control", {
    data: { action: "seek", position: 8 },
  });
  await page.waitForFunction(
    () => document.querySelector("audio").currentTime >= 8,
  );
  await page.evaluate(() => command("play"));
  await requests(2);
  assert.match(await audio.getAttribute("src"), /^blob:/);
  await saved.click();
  await saved.waitFor({ state: "hidden" });
  assert.match(await audio.getAttribute("src"), /^\/media\/song0\//);
  await page.evaluate(() => {
    const { requestId } = outbound.findLast((m) => m.type === "media.prepare");
    hostReply({ type: "media.ready", requestId, ready: true });
  });
  const playing = (canSkipNext) =>
    page.waitForFunction((allowed) => {
      const media = outbound.findLast((m) => m.type === "media");
      return media?.state === "playing" && media.canSkipNext === allowed;
    }, canSkipNext);
  await playing(true);
  assert.ok(await audio.evaluate((a) => a.currentTime >= 8));
  await page.evaluate(() => command("nexttrack"));
  await requests(3);
  await page.evaluate(() => {
    const { requestId } = outbound.findLast((m) => m.type === "media.prepare");
    hostReply({ type: "media.ready", requestId, ready: true });
  });
  await playing(true);
  const station = async () => (await fetch(base + "/api/station")).json();
  const { track_id } = await station();
  assert.notEqual(track_id, "song0");
  await page.evaluate(() => command("stop"));
  await page.waitForFunction(
    () => outbound.findLast((m) => m.type === "media")?.state === "none",
  );
  assert.equal(await page.locator("audio").getAttribute("src"), null);

  await page.evaluate(() => {
    window.autoReady = true;
  });
  await page.locator('.primary-nav [data-route="/library"]').click();
  await page
    .locator('#libraryTracks [data-track-id="song0"] [data-control="preview"]')
    .first()
    .click();
  await playing(true);
  await page.evaluate(() => command("nexttrack"));
  await page.waitForFunction(
    () => !document.querySelector("audio").src.includes("/song0/"),
  );
  await playing(true);
  assert.equal((await station()).track_id, track_id);
  const lastPreview = await page.evaluate(() => {
    command("pause");
    const src = document.querySelector("audio").src;
    command("nexttrack");
    return src;
  });
  await page.waitForFunction(
    (src) => document.querySelector("audio").src !== src,
    lastPreview,
  );
  assert.ok(await page.locator("audio").evaluate((audio) => audio.paused));
  await page.locator("#librarySearch").fill("harbour");
  await page.waitForFunction(
    () => outbound.findLast((m) => m.type === "media")?.canSkipNext === false,
  );

  await page.locator('.primary-nav [data-route="/reader"]').click();
  await page.locator('#readerItems [data-item-id="test"]').first().click();
  await page.locator("#readerResume").click();
  await playing(false);
  await page.evaluate(() => document.activeElement?.blur());
  await page.waitForFunction(
    () => document.querySelector("audio").currentTime > 0.3,
  );
  await page.evaluate(() => {
    window.pauses = 0;
    document
      .querySelector("audio")
      .addEventListener("pause", () => window.pauses++);
  });
  await page.keyboard.press("ArrowRight");
  await page.waitForFunction(
    () => document.querySelector("audio").currentTime > 10,
  );
  assert.deepEqual(
    await page.evaluate(() => [
      window.pauses,
      outbound.filter((m) => m.type === "media.prepare").length,
      document.querySelector("audio").paused,
    ]),
    [0, 6, false],
  );
});

async function downloadContext(t, { root, viewport } = {}) {
  const { base } = await start(t, root);
  const browser = await chromium.launch({
    executablePath: process.env.CHROMIUM || "/usr/bin/chromium",
  });
  t.after(() => browser.close());
  const context = await browser.newContext({ viewport });
  context.setDefaultTimeout(8000);
  const errors = [];
  context.on("page", (page) =>
    page.on("pageerror", (e) => errors.push(e.stack)),
  );
  t.after(() => assert.deepEqual(errors, []));
  await context.route("https://services.home.zakstak.com/**", (r) => r.abort());
  return { base, context };
}

test("Downloads survive an offline launch and play without the station", async (t) => {
  const root = volume();
  writeFileSync(
    root + "/curated-tracks.json",
    JSON.stringify({
      tracks: { song0: { cover: "cover.png" } },
    }),
  );
  writeFileSync(
    root + "/cover.png",
    Buffer.from(
      "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=",
      "base64",
    ),
  );
  const { base, context } = await downloadContext(t, {
    root,
    viewport: { width: 390, height: 850 },
  });
  let page = await context.newPage();
  await page.goto(base);
  await page.locator("#download:enabled").click();
  await page.locator("#download[data-downloaded]").waitFor();
  await page.getByRole("button", { name: "Show downloads" }).click();
  const songs = () => page.locator("#libraryTracks [data-track-id]");
  const menu = () => page.locator("#libraryTrackMenu");
  const song = (id) => page.locator(`#libraryTracks [data-track-id="${id}"]`);
  const more = (id) => song(id).locator('[data-control="more"]');
  const play = (id) => song(id).locator('[data-control="preview"]');
  await play("song0").waitFor();
  assert.equal(await songs().count(), 1);
  await page.locator('[data-library-filter="all"]').click();
  await more("song2").click();
  await menu().getByRole("menuitem", { name: "Download", exact: true }).click();
  await page
    .locator('#libraryTracks [data-track-id="song2"][data-downloaded]')
    .waitFor();
  await page.waitForFunction(() => navigator.serviceWorker.ready);
  await page.close();

  await context.setOffline(true);
  page = await context.newPage();
  const response = await page.goto(base);
  assert.ok(response.fromServiceWorker());
  await page.locator("#radioDownloads").click();
  await play("song0").waitFor();
  assert.equal(await songs().count(), 2);
  assert.match(await song("song0").innerText(), /Glass Harbor/);
  assert.match(await song("song2").innerText(), /Garden/);
  await song("song0")
    .locator('img[src^="blob:"]')
    .evaluate((image) => image.decode());
  assert.ok(await page.locator("#newStation").isDisabled());
  await play("song0").click();
  const playing = () =>
    page.waitForFunction(() => {
      const audio = document.querySelector("audio");
      return (
        audio.src.startsWith("blob:") && !audio.paused && audio.currentTime > 0
      );
    });
  await playing();
  await page.locator('#player [data-player="open"]').click();
  await page.locator('#playerSheet [data-player="forward"]').click();
  await page.locator('#playerSheet [data-player="close"]').click();
  await page.waitForFunction(
    () => document.querySelector("audio").currentTime > 9,
  );
  // The Android notification's Next command must work with no catalog.
  await page.evaluate(() =>
    window.dispatchEvent(
      new CustomEvent("zakstak-native-media-command", {
        detail: { command: "nexttrack" },
      }),
    ),
  );
  await page
    .locator("#player .player-title")
    .filter({ hasText: "Garden" })
    .waitFor();
  await playing();
  await more("song2").click();
  assert.match(
    await menu().getByText("Save MP3").getAttribute("href"),
    /^blob:/,
  );
  await menu().getByRole("menuitem", { name: "Remove download" }).click();
  await play("song2").waitFor({ state: "detached" });
  await playing();
  await page.reload();
  await play("song0").waitFor();
  assert.equal(await songs().count(), 1);
  await more("song0").click();
  await menu().getByRole("menuitem", { name: "Remove download" }).click();
  await page.getByText("No downloads yet").waitFor();

  await context.setOffline(false);
  await page.locator('[data-library-filter="all"]').click();
  await play("song2").waitFor();
  assert.equal(await songs().count(), 3);
});

test("Corruption and full storage leave no partial download and allow retry", async (t) => {
  const { base, context } = await downloadContext(t);
  const page = await context.newPage();
  await page.goto(base + "/library?view=list");
  await page
    .locator('#libraryTracks [data-track-id="song1"] [data-control="preview"]')
    .click();
  await page.waitForFunction(
    () => document.querySelector("audio").currentTime > 0,
  );
  const button = page.locator('#player [data-player="download"]');
  await page.route(
    "**/media/song1/audio?*",
    async (route) => {
      const response = await route.fetch();
      const body = await response.body();
      body[0] ^= 1;
      await route.fulfill({ response, body });
    },
    { times: 1 },
  );
  await button.click();
  await page
    .locator(".snackbar-message")
    .filter({ hasText: "Couldn’t download this song" })
    .waitFor();
  assert.equal(await button.getAttribute("aria-label"), "Download");
  assert.equal(
    await page.locator("#libraryTracks [data-downloaded]").count(),
    0,
  );
  await page.evaluate(() => {
    const put = IDBObjectStore.prototype.put;
    IDBObjectStore.prototype.put = function () {
      IDBObjectStore.prototype.put = put;
      throw new DOMException("Full", "QuotaExceededError");
    };
  });
  await page.locator(".snackbar-action").click();
  await page
    .locator(".snackbar-message")
    .filter({ hasText: "Storage is full" })
    .waitFor();
  assert.equal(await button.getAttribute("aria-label"), "Download");
  assert.equal(
    await page.locator("#libraryTracks [data-downloaded]").count(),
    0,
  );
  await page.locator(".snackbar-action").click();
  await page
    .locator('#player [data-player="download"][data-downloaded]')
    .waitFor();
  // Saving must not reset the in-flight preview.
  assert.match(
    await page.locator("audio").getAttribute("src"),
    /\/media\/song1\//,
  );
  const toggle = page.locator('#player [data-player="toggle"]');
  await toggle.click();
  await context.setOffline(true);
  await toggle.click();
  await page.waitForFunction(() => {
    const audio = document.querySelector("audio");
    return (
      audio.src.startsWith("blob:") && !audio.paused && audio.currentTime > 0
    );
  });
  await context.setOffline(false);
  await page.reload();
  await page
    .locator(
      '#libraryTracks [data-track-id="song1"][data-downloaded] [data-control="preview"]',
    )
    .click();
  await page.waitForFunction(() => {
    const audio = document.querySelector("audio");
    return audio.src.startsWith("blob:") && audio.currentTime > 0;
  });
  await context.setOffline(true);
  await page.locator("#libraryReconnect").waitFor();
  assert.ok(
    await page
      .locator(
        '#libraryTracks [data-track-id="song2"] [data-control="preview"]',
      )
      .isDisabled(),
  );
  await page.locator('[data-library-filter="downloaded"]').click();
  assert.equal(await page.locator("#libraryTracks [data-track-id]").count(), 1);
});

test("Going offline after removal lets Radio finish the song only once", async (t) => {
  const { base, context } = await downloadContext(t);
  const page = await context.newPage();
  await page.goto(base);
  await page.locator("#download:enabled").click();
  const saved = page.locator("#download[data-downloaded]");
  await saved.waitFor();
  await page.locator("#playPause").click();
  await page.waitForFunction(
    () => document.querySelector("audio").currentTime > 0,
  );
  await saved.click();
  await saved.waitFor({ state: "hidden" });
  await context.setOffline(true);
  await page.waitForFunction(() => !navigator.onLine);
  const audio = page.locator("audio");
  assert.match(await audio.getAttribute("src"), /^blob:/);
  assert.ok(await audio.evaluate((a) => !a.paused && !a.loop));
  await audio.evaluate((a) => (a.currentTime = a.duration - 0.1));
  await page.waitForFunction(
    () => !document.querySelector("audio").src.startsWith("blob:"),
  );
});

test("A stalled shell install leaves songs usable and a failed install retries on launch", async (t) => {
  const { base, context } = await downloadContext(t, {
    viewport: { width: 390, height: 640 },
  });
  const page = await context.newPage();
  await page.goto(base);
  const font = "**/static/fonts/jetbrains-mono-700.woff2";
  const stalled = Promise.withResolvers();
  await context.route(
    font,
    async (route) => {
      await stalled.promise;
      await route.fulfill({ status: 503 });
    },
    { times: 1 },
  );
  const request = context.waitForEvent("request", (r) =>
    r.url().endsWith("jetbrains-mono-700.woff2"),
  );
  await page.locator("#download:enabled").click();
  try {
    await request;
    await page.locator("#download[data-downloaded]").waitFor();
    await page.getByRole("button", { name: "Show downloads" }).waitFor();
    assert.match(
      await page.locator(".snackbar-message").innerText(),
      /keep .*open/i,
    );
    await page.locator("#next").click();
    await page.getByRole("button", { name: "Undo" }).waitFor();
    assert.ok(await page.locator("#downloadLaunchStatus").isVisible());
  } finally {
    stalled.resolve();
  }
  await page
    .locator("#downloadLaunchStatus")
    .filter({ hasText: "retry" })
    .waitFor();
  const warning = await page.locator("#downloadLaunchStatus").boundingBox();
  const undo = await page.getByRole("button", { name: "Undo" }).boundingBox();
  assert.ok(warning.y >= 0 && warning.y + warning.height <= undo.y);
  assert.ok(undo.y + undo.height <= page.viewportSize().height);
  await page.setViewportSize({ width: 1200, height: 600 });
  await page.evaluate(() => window.scrollTo(0, 300));
  const header = await page.locator(".app-rail").boundingBox();
  const lyrics = await page.locator(".radio-side").boundingBox();
  assert.ok(lyrics.y >= header.y + header.height);
  assert.ok(lyrics.y + lyrics.height <= page.viewportSize().height);
  await page.locator("#lyricsOpen").click();
  await page.locator("#lyricsSheetClose").click();
  await page.locator('.primary-nav [data-route="/library"]').click();
  // A new safe-area inset grows the header without changing its content box.
  await page.evaluate(() =>
    document.documentElement.style.setProperty("--safe-top", "48px"),
  );
  await page.waitForFunction(() => {
    const search = document.querySelector(".library-tools");
    const header = document.querySelector(".app-rail").getBoundingClientRect();
    return parseFloat(getComputedStyle(search).top) === header.bottom;
  });
  await page.locator('[data-library-filter="downloaded"]').click();
  await page.locator("#libraryTracks [data-downloaded]").waitFor();
  assert.ok(await page.locator("#librarySaveFilter").isHidden());
  await page.reload();
  await page.waitForFunction(() => navigator.serviceWorker.ready);
  await context.setOffline(true);
  assert.ok((await page.reload()).fromServiceWorker());
  await page.locator("#libraryTracks [data-downloaded]").waitFor();
});

test("Open tabs follow downloads and distinguish a replacement with the same song ID", async (t) => {
  const { base, context } = await downloadContext(t);
  const radio = await context.newPage();
  await radio.goto(base);
  const library = await context.newPage();
  await library.route("**/api/tracks", async (route) => {
    const response = await route.fetch();
    const catalog = await response.json();
    catalog.tracks.find((t) => t.id === "song0").audio_sha256 = "a".repeat(64);
    await route.fulfill({ response, json: catalog });
  });
  await library.goto(base + "/library?filter=downloaded&view=list");
  await library.getByText("No downloads yet").waitFor();
  await radio.locator("#download:enabled").click();
  const preview = library.locator(
    '#libraryTracks [data-track-id="song0"] [data-control="preview"]',
  );
  await preview.click();
  await library.waitForFunction(
    () => document.querySelector("audio").currentTime > 0,
  );
  await context.setOffline(true);
  await library.locator('[data-library-filter="all"]').click();
  await library.locator('#libraryTracks [data-track-id="song1"]').waitFor();
  assert.ok(await preview.isDisabled());
  assert.equal(
    await preview.getAttribute("aria-label"),
    "Preview Glass Harbor",
  );
  await library.locator('[data-library-filter="downloaded"]').click();
  assert.equal(await preview.getAttribute("aria-label"), "Pause Glass Harbor");
  await library.locator('#libraryTracks [data-control="more"]').click();
  const menu = library.locator("#libraryTrackMenu");
  await menu.getByText("Save MP3").waitFor();
  await radio.locator("#download[data-downloaded]").click();
  await library.getByText("No downloads yet").waitFor();
  assert.ok(await menu.isHidden());
  const audio = library.locator("audio");
  assert.ok(await audio.evaluate((a) => !a.paused));
  await audio.evaluate((a) => (a.currentTime = a.duration - 0.1));
  await library.locator("#player").waitFor({ state: "hidden" });
  assert.equal(await audio.getAttribute("src"), null);
});

test("Removing an old revision from song details preserves a newer download", async (t) => {
  const { base, context } = await downloadContext(t);
  const page = await context.newPage();
  await page.goto(base + "/library?view=list");
  await page
    .locator('#libraryTracks [data-track-id="song0"] [data-control="more"]')
    .click();
  await page.getByRole("menuitem", { name: "Song details" }).click();
  await page.locator("#queueDetailsDownload:enabled").click();
  const remove = page.locator("#queueDetailsDownload[data-downloaded]");
  await remove.waitFor();
  // Simulate a write committed before its cross-tab notification arrives.
  await page.evaluate(async () => {
    const { saveDownload } = await import("/static/downloads.js");
    const { tracks } = await (await fetch("/api/tracks")).json();
    const next = tracks.find((t) => t.id === "song1");
    await saveDownload(
      JSON.stringify({ ...next, id: "song0" }),
      "/media/song1/audio?v=" + next.audio_sha256,
    );
  });
  await remove.click();
  await page.locator("#queueDetailsDownload:not([data-downloaded])").waitFor();
  await page.goto(base + "/library?filter=downloaded&view=list");
  await page
    .locator('#libraryTracks [data-track-id="song0"]')
    .filter({ hasText: "Aurora" })
    .waitFor();
});
