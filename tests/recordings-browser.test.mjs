import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { chromium } from "playwright-core";
import { start, tone } from "./fixture.mjs";

test("On demand reviews, retries and exports MP3s without sending them to Radio", async (t) => {
  const { base } = await start(t, undefined, {
    recordingLan: "192.168.4.0/22",
  });
  const browser = await chromium.launch({
    executablePath: process.env.CHROMIUM || "/usr/bin/chromium",
  });
  t.after(() => browser.close());
  for (const width of [1366, 360]) {
    const page = await browser.newPage({
      viewport: { width, height: 830 },
      extraHTTPHeaders: { "X-Identity": "listener-" + width },
    });
    const errors = [];
    page.setDefaultTimeout(6000);
    page.on("pageerror", (e) => errors.push(e.stack));
    await page.route("https://services.home.zakstak.com/**", (r) => r.abort());
    await page.addInitScript(() =>
      Object.defineProperty(navigator, "clipboard", {
        value: {
          writeText: async (value) => {
            window.copied = value;
          },
        },
      }),
    );
    const click = (selector) => page.locator(selector).click();
    await page.goto(base);
    await click("#playPause");
    await page.waitForFunction(
      () => document.querySelector("#audio").currentTime > 0,
    );
    await click('.primary-nav [data-route="/recordings"]');
    await page.locator("#recordingName").fill("Stories");
    await page
      .locator("#recordingFiles")
      .setInputFiles(
        ["10 - Moon", "2_Sun", "1. Dawn"].map((name) => ({
          name: name + ".mp3",
          mimeType: "audio/mpeg",
          buffer: tone,
        })),
      );
    const draft = page.locator("#recordingDraft input");
    assert.deepEqual(
      await draft.evaluateAll((fields) => fields.map((f) => f.value)),
      ["Dawn", "Sun", "Moon"],
    );
    await draft.first().fill("Sunrise");
    await page
      .locator("#recordingDraft [data-recording-action=down]")
      .first()
      .click();
    assert.equal(await draft.nth(1).inputValue(), "Sunrise");
    let sent = 0;
    await page.route("**/api/recordings/audio", async (r) => {
      if (++sent === 2) return r.fulfill({ status: 503, body: "Try again." });
      await r.continue();
    });
    await click("#recordingSave");
    await page.getByText("Retry upload").waitFor();
    assert.equal(await draft.count(), 2);
    await click("#recordingSave");
    const tracks = page.locator("#recordingTracks li");
    await tracks.nth(2).waitFor();
    assert.equal(sent, 4);
    assert.equal(await page.locator("audio").count(), 1);
    assert.ok(
      await page.evaluate(() => !document.querySelector("#audio").paused),
    );
    await tracks.first().getByText("Copy link").click();
    const link = await page.evaluate(() => window.copied);
    assert.ok(link.startsWith(base + "/listen/"));
    await click("#recordingEdit");
    await tracks.first().locator("input").fill("Morning");
    await tracks.first().getByRole("button", { name: "Move down" }).click();
    await click("#recordingSave");
    await tracks.nth(1).getByText("Morning").waitFor();
    await page.reload();
    await tracks.nth(1).getByText("Morning").waitFor();
    const download = page.waitForEvent("download");
    await click("#recordingExport");
    const m3u = readFileSync(await (await download).path(), "utf8")
      .trim()
      .split("\n");
    assert.deepEqual(
      [m3u[0], m3u[1], m3u[3], m3u[5]],
      [
        "#EXTM3U",
        "#EXTINF:-1,Sunrise",
        "#EXTINF:-1,Morning",
        "#EXTINF:-1,Moon",
      ],
    );
    assert.ok(m3u[4] === link);
    assert.ok(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    );
    await tracks.first().getByText("Preview").click();
    await page.waitForFunction(
      () => document.querySelector("#recordingTracks audio")?.currentTime > 0,
    );
    await page.locator("#recordingDrop").evaluate((drop, bytes) => {
      const dataTransfer = new DataTransfer();
      dataTransfer.items.add(
        new File([Uint8Array.from(bytes)], "11 - Dusk.mp3", {
          type: "audio/mpeg",
        }),
      );
      drop.dispatchEvent(
        new DragEvent("drop", { dataTransfer, bubbles: true }),
      );
    }, Array.from(tone));
    await click("#recordingSave");
    await tracks.nth(3).getByText("Dusk").waitFor();
    page.once("dialog", (d) => d.accept());
    await tracks.nth(1).getByText("Reset link").click();
    await page.getByText(/Old link revoked/).waitFor();
    await tracks.nth(1).getByText("Copy link").click();
    assert.ok((await page.evaluate(() => window.copied)) !== link);
    await click("#recordingNew");
    await page.locator("#recordingName").waitFor();
    await click('.primary-nav [data-route="/library"]');
    await page.locator("#librarySearch").fill("Sunrise");
    assert.equal(
      await page.locator("#libraryTracks").getByText("Sunrise").count(),
      0,
    );
    await click('.primary-nav [data-route="/"]');
    await click("#playPause");
    await page.waitForFunction(
      () => document.querySelector("#audio").currentTime > 0,
    );
    assert.deepEqual(errors, []);
    await page.close();
  }
});
