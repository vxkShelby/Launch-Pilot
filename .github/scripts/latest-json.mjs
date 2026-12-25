// Puts the release notes into the latest.json that package-native.ps1 wrote, then
// checks it and the installer by the rules of the updaters that will read them:
// tauri-plugin-updater 2.14.1 (installed 0.9.x) and updater.rs (native). `tauri
// bundle` only warns when the signing key is not the one those copies trust.
// Usage: node latest-json.mjs <folder> <tag> <notes file> <tauri.conf.json>
import { ok, equal } from "node:assert/strict";
import { createHash, createPublicKey, verify } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [folder, tag, notesFile, confFile] = process.argv.slice(2);
const version = tag.replace(/^v/, "");
const { pubkey, endpoints } = JSON.parse(readFileSync(confFile, "utf8")).plugins.updater;
const name = `LaunchPilot_${version}_x64-setup.exe`;
const installer = readFileSync(join(folder, name));
const file = join(folder, "latest.json");
const manifest = JSON.parse(readFileSync(file, "utf8"));
manifest.notes = readFileSync(notesFile, "utf8").trim();
const json = JSON.stringify(manifest, null, 2);

equal(manifest.version, version, "version");
// The plugin refuses the whole file if this is not RFC 3339.
ok(/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z$/.test(manifest.pub_date), `pub_date ${manifest.pub_date}`);
const { url, signature } = manifest.platforms["windows-x86_64"];
equal(url, endpoints[0].replace("/latest/download/latest.json", `/download/${tag}/${name}`), "url");
equal(signature, readFileSync(join(folder, `${name}.sig`), "utf8"), "signature and .sig");
ok(/^[A-Za-z0-9+/]+={0,2}$/.test(signature), "both updaters decode strict base64: no line breaks");
// MAX_MANIFEST and MAX_INSTALLER in updater.rs: a native copy stops reading there.
ok(Buffer.byteLength(json) <= 64 * 1024, "latest.json is over 64 KiB: shorten the release notes");
ok(installer.length <= 32 * 1024 * 1024, "the installer is over 32 MiB");

// minisign: https://jedisct1.github.io/minisign/#signature-format
const lines = (b64) => Buffer.from(b64, "base64").toString("utf8").split(/\r?\n/);
const key = Buffer.from(lines(pubkey)[1], "base64"); // "Ed", key id (8), key (32)
const [, first, trusted, global] = lines(signature);
const sig = Buffer.from(first, "base64"); // "ED" = of the BLAKE2b hash, key id (8), signature (64)
equal(sig.subarray(0, 2).toString(), "ED", "signature kind");
ok(sig.subarray(2, 10).equals(key.subarray(2, 10)), "signed with another key than installed copies trust");
const publicKey = createPublicKey({
  key: Buffer.concat([Buffer.from("302a300506032b6570032100", "hex"), key.subarray(10)]),
  format: "der",
  type: "spki",
});
ok(verify(null, createHash("blake2b512").update(installer).digest(), publicKey, sig.subarray(10)), "the signature does not fit the installer");
const comment = trusted.replace(/^trusted comment: /, "");
ok(
  verify(null, Buffer.concat([sig.subarray(10), Buffer.from(comment)]), publicKey, Buffer.from(global, "base64")),
  "the trusted comment is not signed",
);
equal(comment.split("\t").find((f) => f.startsWith("version:")), `version:${version}`, "signed version");

writeFileSync(file, json);
console.log(`latest.json for ${tag} fits the installer, its signature and the updaters`);
