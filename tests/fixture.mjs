// A real retained volume for black-box API and browser tests.
import { createHash } from "node:crypto";
import { DatabaseSync } from "node:sqlite";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawn, execFileSync } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:net";
import { setTimeout as delay } from "node:timers/promises";

export const binary =
  process.env.RADIO_BIN ||
  join(process.env.CARGO_TARGET_DIR || "target", "debug", "zak-radio");
export const tone = readFileSync(
  new URL("fixtures/upload.mp3", import.meta.url),
);
const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");

export function volume() {
  const root = mkdtempSync(join(tmpdir(), "zak-radio-"));
  const archive = join(root, "music-library");
  const article = join(root, "reader-library", "test");
  mkdirSync(article, { recursive: true });
  const tracks = ["Glass Harbor", "Aurora", "Garden"].map((title, i) => {
    const id = "song" + i;
    const organized_dir = "album/Test/" + id;
    const dir = join(archive, organized_dir);
    mkdirSync(dir, { recursive: true });
    // Repeat the generated tone's complete MPEG frames, without its ID3 header.
    const audio = Buffer.concat(Array(50 + i).fill(tone.subarray(44)));
    writeFileSync(join(dir, "audio.mp3"), audio);
    writeFileSync(join(dir, "lyrics.md"), "A line of lyrics");
    return {
      id,
      title,
      artist: "Zak",
      organized_dir,
      batch_index: i,
      duration: ((50 + i) * 15 * 1152) / 44100,
      audio_sha256: hash(audio),
    };
  });
  writeFileSync(join(archive, "index.json"), JSON.stringify({ tracks }));
  writeFileSync(join(root, "curated-tracks.json"), "{}");
  const db = new DatabaseSync(join(root, "station.sqlite3"));
  db.exec(readFileSync("src/schema.sql", "utf8"));
  db.exec(
    "pragma user_version=19; insert into app_metadata values ('logical_clock_high','0'),('track_stats_revision','0')",
  );
  db.prepare("insert into app_metadata values ('reader_root',?)").run(
    join(root, "reader-library"),
  );
  const source = join(article, "source.txt");
  const speech = join(article, "audio.mp3");
  const text = "A reading for the train.";
  writeFileSync(source, text);
  const narration = Buffer.concat(Array(80).fill(tone.subarray(44)));
  const seconds = (80 * 15 * 1152) / 44100;
  writeFileSync(speech, narration);
  db.prepare(
    `insert into reader_items(id,title,source_type,source_hash,uploaded_at,status,storage_dir,
    source_path,normalized_text_path,manifest_path,total_duration,segment_count,audio_bytes,extractor_version)
    values('test','Night Train','text',?,1,'ready',?,?,?,?,?,1,?,'1')`,
  ).run(hash(text), article, source, source, source, seconds, narration.length);
  db.prepare(
    `insert into reader_segments(item_id,segment_index,kind,text,char_start,char_end,audio_path,duration,audio_bytes,status,audio_sha256)
    values ('test',0,'paragraph',?,0,?,?,?,?,'ready',?)`,
  ).run(text, text.length, speech, seconds, narration.length, hash(narration));
  db.close();
  return root;
}

export async function start(
  t,
  root = volume(),
  {
    exe = binary,
    assets = process.env.RADIO_STATIC || "static",
    archive,
    recordingLan,
    allowedOrigins,
  } = {},
) {
  const reservation = createServer().listen(0, "127.0.0.1");
  await once(reservation, "listening");
  const { port } = reservation.address();
  reservation.close();
  await once(reservation, "close");
  const base = "http://127.0.0.1:" + port;
  const child = spawn(
    exe,
    [
      "--port",
      String(port),
      "--trusted-proxies",
      "127.0.0.1",
      "--upload-identity-header",
      "X-Identity",
    ],
    {
      env: {
        PATH: process.env.PATH,
        ZAK_RADIO_METADATA_ROOT: root,
        ZAK_RADIO_ARCHIVE: archive,
        ZAK_RADIO_STATIC: assets,
        ZAK_RADIO_RECORDING_LAN: recordingLan,
        ZAK_RADIO_ALLOWED_ORIGINS: allowedOrigins,
        ZAK_RADIO_ALLOWED_HOSTS: allowedOrigins
          ? "loopback," + new URL(allowedOrigins).host
          : undefined,
        ZAK_RADIO_TRUSTED_INGRESS: "127.0.0.1",
      },
      stdio: "inherit",
    },
  );
  const exit = once(child, "exit");
  async function stop() {
    if (child.exitCode === null) child.kill("SIGTERM");
    const [code] = await exit;
    if (code !== 0) throw new Error("service failed, exit " + code);
  }
  t.after(async () => {
    try {
      await stop();
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
  for (let attempt = 0; attempt < 150; attempt++) {
    if (child.exitCode !== null) throw new Error("failed to boot");
    const response = await fetch(base + "/live").catch(() => undefined);
    if (response?.ok) return { base, root, stop };
    await delay(40);
  }
  throw new Error("server startup timed out");
}

export function validate(root) {
  execFileSync(binary, ["--validate-volume", root], { stdio: "pipe" });
}
