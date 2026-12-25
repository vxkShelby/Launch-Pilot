// Run: node --test .github/scripts/latest-json.test.mjs
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const here = (p) => fileURLToPath(new URL(p, import.meta.url));
// The pair in updater.rs: b"installer" signed as 9.9.9 by the Tauri CLI, throwaway key.
const rust = readFileSync(here("../../src-tauri/crates/launchpilot-native/src/updater.rs"), "utf8");
const [KEY, SIGNATURE] = ["KEY", "SIGNATURE"].map((n) => rust.match(new RegExp(`const ${n}: &str = "([^"]+)"`))[1]);
const released = JSON.parse(readFileSync(here("../../src-tauri/tauri.conf.json"), "utf8"));

/** Runs the script on a good release changed by `change`; its error text, or the latest.json written. */
function run(change = () => {}) {
  const dir = mkdtempSync(join(tmpdir(), "lp-latest-"));
  try {
    const r = {
      tag: "v9.9.9",
      installer: "installer",
      pubkey: KEY,
      sig: SIGNATURE,
      notes: "### Added\n- „ä“\n",
      platform: {
        signature: SIGNATURE,
        url: "https://github.com/vxkShelby/Launch-Pilot/releases/download/v9.9.9/LaunchPilot_9.9.9_x64-setup.exe",
      },
      manifest: { version: "9.9.9", notes: "", pub_date: "2026-12-25T10:00:00Z" },
    };
    change(r);
    const put = (name, text) => (writeFileSync(join(dir, name), text), join(dir, name));
    const setup = `LaunchPilot_${r.tag.slice(1)}_x64-setup.exe`;
    put(setup, r.installer);
    put(`${setup}.sig`, r.sig);
    const latest = put("latest.json", JSON.stringify({ ...r.manifest, platforms: { "windows-x86_64": r.platform } }));
    const updater = { ...released.plugins.updater, pubkey: r.pubkey };
    const conf = put("conf.json", JSON.stringify({ plugins: { updater } }));
    const p = spawnSync(process.execPath, [here("latest-json.mjs"), dir, r.tag, put("notes.md", r.notes), conf], { encoding: "utf8" });
    return p.status === 0 ? JSON.parse(readFileSync(latest, "utf8")) : p.stderr;
  } finally {
    rmSync(dir, { recursive: true });
  }
}

test("a good release gets its notes", () => {
  const latest = run();
  assert.equal(latest.notes, "### Added\n- „ä“");
  assert.equal(latest.platforms["windows-x86_64"].signature, SIGNATURE);
});

test("what an installed copy would refuse stops the release", () => {
  const cases = [
    [(r) => (r.installer = "Installer"), /does not fit the installer/],
    [(r) => (r.pubkey = released.plugins.updater.pubkey), /another key/],
    [(r) => (r.sig = r.platform.signature += "\n"), /strict base64/],
    [(r) => (r.sig = "other"), /signature and \.sig/],
    [(r) => (r.manifest.version = "9.9.8"), /version/],
    [(r) => (r.manifest.pub_date = "25.12.2026"), /pub_date/],
    [(r) => (r.platform.url = r.platform.url.replace("https", "http")), /url/],
    [(r) => (r.notes = "x".repeat(65536)), /64 KiB/],
    // An installer signed as 9.9.9 announced as 9.9.10.
    [
      (r) => {
        r.tag = "v9.9.10";
        r.manifest.version = "9.9.10";
        r.platform.url = r.platform.url.replaceAll("9.9.9", "9.9.10");
      },
      /signed version/,
    ],
    // The version edited after signing.
    [
      (r) => {
        const text = Buffer.from(SIGNATURE, "base64").toString().replace("version:9.9.9", "version:9.9.8");
        r.sig = r.platform.signature = Buffer.from(text).toString("base64");
      },
      /trusted comment is not signed/,
    ],
  ];
  for (const [change, why] of cases) assert.match(String(run(change)), why);
});
