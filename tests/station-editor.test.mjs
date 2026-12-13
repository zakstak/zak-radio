import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { test } from "node:test";
import { chromium } from "playwright-core";
import { start, volume } from "./fixture.mjs";

async function openPage(t, options) {
  const browser = await chromium.launch({
    executablePath: process.env.CHROMIUM || "/usr/bin/chromium",
  });
  t.after(() => browser.close());
  const page = await browser.newPage(options);
  page.setDefaultTimeout(6000);
  await page.route("https://services.home.zakstak.com/**", (route) =>
    route.abort(),
  );
  return page;
}

test("inspect and preview songs before adding them to a station", async (t) => {
  const root = volume();
  writeFileSync(
    root + "/music-library/album/Test/song1/prompt.txt",
    "A quiet piano duet.\nModel: Test model",
  );
  const { base } = await start(t, root);
  const page = await openPage(t, {
    viewport: { width: 390, height: 844 },
    hasTouch: true,
    isMobile: true,
  });
  await page.goto(base + "/library#stations");
  await page.locator("#newStation").click();
  await page.getByRole("button", { name: "Hand-picked station" }).click();
  const editor = page.locator("#stationEditorDialog");
  const results = editor.locator("#stationEditorResults");
  const name = editor.getByLabel("Station name");
  const search = editor.getByLabel("Find songs to add");
  const aurora = results.locator('[data-track-id="song1"]');
  const inspect = aurora.getByRole("button", { name: /Song details/ });
  const details = page.locator("#queueDetails");
  await inspect.waitFor();
  await name.fill("Night shift");
  await search.fill("lyrics");
  await aurora.locator(".editor-song-excerpt mark").waitFor();
  await inspect.click();
  await details.getByText("Aurora").waitFor();
  await details.getByText("A quiet piano duet.").waitFor();
  await details.getByText("Creation details").click();
  await details.getByText("Test model").waitFor();
  await details.getByText("Lyrics", { exact: true }).click();
  await details.getByText("A line of lyrics").waitFor();
  assert.ok(await page.locator("audio").evaluate((audio) => audio.paused));
  // A vote from another listener refreshes the rows behind the dialog.
  await page.request.post(base + "/api/reaction", {
    data: { track_id: "song1", reaction: "like" },
  });
  await page
    .locator('#libraryTracks [data-track-id="song1"] .track-card-liked-badge')
    .waitFor({ state: "attached" });
  await page.goBack();
  await details.waitFor({ state: "hidden" });
  assert.equal(await search.inputValue(), "lyrics");
  assert.equal(await name.inputValue(), "Night shift");
  assert.equal(
    await editor.locator("#stationEditorSongCount").innerText(),
    "(0)",
  );
  await aurora.locator('[data-lib="details"]:focus').waitFor();

  await aurora.getByRole("button", { name: "Preview Aurora" }).click();
  await aurora.getByRole("button", { name: "Pause Aurora" }).click();
  assert.equal(
    await editor.locator("#stationEditorSongCount").innerText(),
    "(0)",
  );
  await inspect.click();
  await details.getByRole("button", { name: "Add to station" }).click();
  await aurora.locator('[data-lib="remove"]:focus').waitFor();
  await results.getByRole("button", { name: "Add Garden" }).click();
  await editor.getByRole("button", { name: "Selected (2)" }).click();
  await editor.getByRole("button", { name: "Remove Garden" }).click();
  await editor.getByRole("button", { name: /Aurora.*Song details/ }).click();
  assert.ok(
    await details.getByRole("button", { name: "Add to station" }).isHidden(),
  );
  await page.keyboard.press("Escape");
  await editor.getByRole("button", { name: "Browse songs" }).click();
  assert.equal(await search.inputValue(), "lyrics");
  const saved = page.waitForRequest(
    (request) =>
      request.method() === "POST" && request.url() === base + "/api/stations",
  );
  await editor.getByRole("button", { name: "Create station" }).click();
  const body = (await saved).postDataJSON();
  assert.equal(body.name, "Night shift");
  assert.deepEqual(body.track_ids, ["song1"]);
  await editor.waitFor({ state: "hidden" });
  await page.locator("#savedStationList").getByText("Night shift").waitFor();
});

test("Library and filter matches open read-only song details", async (t) => {
  const { base } = await start(t);
  const page = await openPage(t);
  await page.goto(base + "/library");
  const details = page.locator("#queueDetails");
  await page
    .locator("#libraryTracks")
    .getByRole("button", { name: "More actions for Garden" })
    .click();
  await page.getByRole("menuitem", { name: "Song details" }).press("Enter");
  await details.getByRole("heading", { name: "Garden" }).waitFor();
  await details.getByRole("button", { name: "Close" }).click();
  await page.locator("#newStation").click();
  await page.getByRole("button", { name: "Filter station" }).click();
  const editor = page.locator("#stationEditorDialog");
  const query = editor.getByLabel("Search words");
  await query.fill("Harbor");
  await editor
    .getByRole("button", { name: /Glass Harbor.*Song details/ })
    .press("Enter");
  await details.getByRole("heading", { name: "Glass Harbor" }).waitFor();
  assert.ok(
    await details.getByRole("button", { name: "Add to station" }).isHidden(),
  );
  await page.keyboard.press("Escape");
  assert.equal(await query.inputValue(), "Harbor");
  assert.ok(await editor.isVisible());
});

test("Browse shows a catalog failure that arrives after opening the editor", async (t) => {
  const { base } = await start(t);
  const page = await openPage(t);
  const request = Promise.withResolvers();
  await page.route("**/api/tracks", (route) => request.resolve(route));
  await page.goto(base + "/library");
  await page.locator("#newStation").click();
  await page.getByRole("button", { name: "Hand-picked station" }).click();
  const results = page.locator("#stationEditorResults");
  await results.getByText("Loading songs…").waitFor();
  await (await request.promise).fulfill({ status: 503 });
  await results.getByText("Couldn’t load the library.").waitFor();
});

async function openForRefresh(t, kind) {
  const { base } = await start(t);
  const page = await openPage(t);
  await page.addInitScript(() => {
    window.EventSource = class extends EventSource {
      constructor(url) {
        super(url);
        window.stationStream = this;
      }
    };
  });
  await page.goto(base + "/library");
  await page.locator("#newStation").click();
  await page.getByRole("button", { name: kind }).click();
  return page;
}

async function failRefresh(page, vote) {
  const request = Promise.withResolvers();
  await page.route("**/api/tracks", (route) => request.resolve(route));
  const emit = (type, data) =>
    page.evaluate(
      ({ type, data }) =>
        window.stationStream.dispatchEvent(
          new MessageEvent(type, { data: JSON.stringify(data) }),
        ),
      { type, data },
    );
  await emit("catalog", {});
  const refresh = await request.promise;
  if (vote) await emit("track", { revision: 1, tracks: [vote] });
  // Library repaints on failure even when the editor keeps its existing rows.
  const card = await page
    .locator('#libraryTracks [data-track-id="song1"]')
    .elementHandle();
  await refresh.fulfill({ status: 503 });
  await page.waitForFunction((previous) => !previous.isConnected, card);
}

test("failed refresh keeps focus on already loaded songs", async (t) => {
  const page = await openForRefresh(t, "Hand-picked station");
  const add = page.getByRole("button", { name: "Add Aurora" });
  await add.focus();
  await failRefresh(page);
  assert.ok(await add.evaluate((button) => button === document.activeElement));
});

test("filter samples apply votes received during a failed refresh", async (t) => {
  const page = await openForRefresh(t, "Filter station");
  await page.locator("#stationEditorSkip").check();
  const sample = page.locator("#stationEditorPreview");
  await sample.getByText("Aurora", { exact: true }).waitFor();
  await failRefresh(page, {
    track_id: "song1",
    disliked: true,
    dislike_count: 1,
  });
  assert.doesNotMatch(await sample.innerText(), /Aurora/);
  assert.match(await sample.innerText(), /Glass Harbor/);
});
