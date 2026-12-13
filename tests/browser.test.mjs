import { test } from "node:test";
import assert from "node:assert/strict";
import { chromium } from "playwright-core";
import { start } from "./fixture.mjs";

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
  await page.locator("#playPause").click();
  await requests(1);
  await page.evaluate(() => {
    command("pause");
    const { requestId } = outbound.find((m) => m.type === "media.prepare");
    hostReply({ type: "media.ready", requestId, ready: true });
  });
  assert.equal(
    await page.evaluate(() => document.querySelector("audio").paused),
    true,
  );
  await page.evaluate(() => command("play"));
  await requests(2);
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
