// Exercise a real release package and all its maintenance gates on disposable data.
import { strict as assert } from "node:assert";
import { execFileSync } from "node:child_process";
import {
  appendFileSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { volume, start, tone } from "./fixture.mjs";

test("the packaged binary can migrate, snapshot, restore and reject a modified backup", async (t) => {
  assert.ok(process.argv[2], "pass the release package directory");
  const pkg = resolve(process.argv[2]);
  const work = mkdtempSync(join(tmpdir(), "zak-recovery-"));
  const source = volume();
  t.after(() => {
    rmSync(work, { recursive: true, force: true });
    rmSync(source, { recursive: true, force: true });
  });
  const run = (cmd, ...args) =>
    execFileSync(cmd, args, {
      encoding: "utf8",
      stdio: "pipe",
      env: { ...process.env, ZAK_RADIO_SERVICE_QUIESCED: "1" },
    }).trim();
  const release = run("scripts/verify-release-package.sh", pkg);
  run("tar", "-xzf", join(pkg, "zak-radio.tar.gz"), "-C", work);
  const exe = join(work, "zak-radio");
  const dockerfile = readFileSync(join(pkg, "Dockerfile"), "utf8");
  const [, archiveName] = dockerfile.match(
    /ZAK_RADIO_ARCHIVE=\/data\/zak-radio\/([\w.-]+)/,
  );
  const archive = join(source, archiveName);
  renameSync(join(source, "music-library"), archive);
  run(
    "sqlite3",
    join(source, "station.sqlite3"),
    "drop table song_upload_keys; pragma user_version=18;",
  );
  const service = await start(t, source, {
    exe,
    assets: join(pkg, "static"),
    archive,
  });
  const health = await (await fetch(service.base + "/health")).json();
  assert.equal(health.release, release);
  assert.equal(health.ok, true);
  assert.throws(
    () => run("scripts/with-volume-lock.py", source, "--", "true"),
    /retained volume is active/,
  );
  const recording = new FormData();
  for (const [key, value] of Object.entries({
    name: "Fixture",
    title: "Private tone",
    playlist: "a".repeat(32),
    revision: "0",
    request: "b".repeat(32),
  }))
    recording.set(key, value);
  recording.set("audio", new Blob([tone]), "fixture.mp3");
  const saved = await fetch(service.base + "/api/recordings/audio", {
    method: "POST",
    headers: { "X-Identity": "fixture" },
    body: recording,
  });
  assert.equal(saved.status, 201);
  const track = (await saved.json()).tracks[0];
  await service.stop();
  writeFileSync(
    join(source, "recordings/yoto.json"),
    JSON.stringify({
      playlist: "a".repeat(32),
      origin: "https://music.example.test",
      client_id: "fixture-client",
    }),
    { mode: 0o600 },
  );
  assert.equal(
    readdirSync(source).filter((f) =>
      f.startsWith("station.sqlite3.schema-v18-"),
    ).length,
    1,
  );
  const receipt = join(work, "identity");
  const restored = join(work, "restored");
  const proof = ["--release-package", pkg, "--identity-receipt", receipt];
  const snapshot = run(
    "scripts/backup-volume.sh",
    "--source",
    source,
    "--output",
    join(work, "backups"),
    "--source-package",
    pkg,
    "--expected-runtime-release",
    release,
    "--identity-receipt",
    receipt,
  );
  const verify = () =>
    run("scripts/verify-snapshot.sh", "--snapshot", snapshot, ...proof);
  verify();
  const restore = () =>
    run(
      "scripts/restore-volume.sh",
      "--backup",
      snapshot,
      "--target",
      restored,
      "--ownership",
      "preserve",
      "--receipt",
      join(work, "restore-receipt"),
      ...proof,
    );
  restore();
  run(exe, "--validate-volume", restored);
  assert.deepEqual(
    readFileSync(join(restored, "station.sqlite3")),
    readFileSync(join(snapshot, "volume/station.sqlite3")),
  );
  assert.deepEqual(
    readFileSync(join(restored, "recordings/playlists.json")),
    readFileSync(join(source, "recordings/playlists.json")),
  );
  assert.deepEqual(
    readFileSync(join(restored, "recordings/yoto.json")),
    readFileSync(join(source, "recordings/yoto.json")),
  );
  const media = join(restored, "recordings", track.id.slice(2) + ".mp3");
  assert.deepEqual(readFileSync(media), tone);
  appendFileSync(media, "changed");
  assert.throws(() => run(exe, "--validate-volume", restored));
  assert.throws(restore, /refusing to overwrite restore receipt/);
  appendFileSync(
    join(snapshot, "volume/reader-library/test/audio.mp3"),
    "changed",
  );
  assert.throws(verify);
});
