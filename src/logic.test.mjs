// Run: node --test src/logic.test.mjs   (Node strips the types from logic.ts)
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  ignoreVerdict,
  diffPending,
  diffSnapshots,
  keepFailedLanes,
  changesText,
  orderLanes,
  moveLane,
  playTimeText,
  groupLeftovers,
  parseClock,
  inQuietHours,
  sizeByLauncher,
  libraryJson,
  parseLibrary,
  compareLibraries,
  MAX_LIBRARY_CHARS,
  filterAnnouncement,
  listKeyApplies,
  compareGames,
  parseSortMode,
} from "./logic.ts";

test("quiet hours: plain range, range across midnight, empty range", () => {
  assert.equal(parseClock("22:00"), 1320);
  assert.equal(parseClock("07:05"), 425);
  for (const bad of ["24:00", "7:05", "12:60", "", "12:00:00"]) assert.equal(parseClock(bad), null, bad);
  // 09:00-17:00
  assert.equal(inQuietHours(540, 540, 1020), true);
  assert.equal(inQuietHours(1019, 540, 1020), true);
  assert.equal(inQuietHours(1020, 540, 1020), false);
  assert.equal(inQuietHours(100, 540, 1020), false);
  // 22:00-08:00 crosses midnight
  assert.equal(inQuietHours(1320, 1320, 480), true);
  assert.equal(inQuietHours(1439, 1320, 480), true);
  assert.equal(inQuietHours(0, 1320, 480), true);
  assert.equal(inQuietHours(479, 1320, 480), true);
  assert.equal(inQuietHours(480, 1320, 480), false);
  assert.equal(inQuietHours(720, 1320, 480), false);
  assert.equal(inQuietHours(600, 600, 600), false);
});

test("disk usage: known sizes summed per launcher, unknown only counted", () => {
  const r = sizeByLauncher([
    { launcher: "steam", size_bytes: 10 },
    { launcher: "battlenet", size_bytes: null },
    { launcher: "steam", size_bytes: 5 },
    { launcher: "steam", size_bytes: null },
    { launcher: "ea", size_bytes: 20 },
  ]);
  assert.deepEqual(r, [
    { launcher: "ea", bytes: 20, sized: 1, unsized: 0 },
    { launcher: "steam", bytes: 15, sized: 2, unsized: 1 },
    { launcher: "battlenet", bytes: 0, sized: 0, unsized: 1 },
  ]);
});

const lg = (launcher, id, name, installed_build = null, status = "up_to_date") => ({ launcher, id, name, installed_build, status, size_bytes: 1, last_played: 2 });

test("library export: only launcher, id, name, status, build; round-trips", () => {
  const text = libraryJson([lg("steam", "730", "CS2", "1")]);
  const obj = JSON.parse(text);
  assert.deepEqual(Object.keys(obj.games[0]), ["launcher", "id", "name", "status", "build"]);
  assert.ok(!/size_bytes|last_played|\\\\/.test(text));
  assert.deepEqual(parseLibrary(text), { games: [{ launcher: "steam", id: "730", name: "CS2", status: "up_to_date", build: "1" }] });
});

test("library import: untrusted text is rejected with a reason", () => {
  for (const bad of ["", "nope", "[]", "{}", '{"format":"x","games":[]}', '{"format":"launchpilot-library","games":[{"id":"1"}]}', '{"format":"launchpilot-library","games":[{"launcher":"s","id":"1","name":"A","build":5}]}', '{"format":"launchpilot-library","games":[null]}']) {
    assert.ok("error" in parseLibrary(bad), bad);
  }
  assert.ok("error" in parseLibrary(" ".repeat(MAX_LIBRARY_CHARS + 1)));
  const long = '{"format":"launchpilot-library","games":[{"launcher":"s","id":"1","name":"' + "x".repeat(600) + '"}]}';
  assert.match(parseLibrary(long).error, /too long/);
  // An unknown status becomes unknown; markup stays plain text (rendered with textContent).
  const ok = parseLibrary('{"format":"launchpilot-library","games":[{"launcher":"s","id":"1","name":"<img src=x>","status":"pwned"}]}');
  assert.deepEqual(ok, { games: [{ launcher: "s", id: "1", name: "<img src=x>", status: "unknown", build: null }] });
});

test("library compare: only here, only there, build differences", () => {
  const e = (launcher, id, name, build = null) => ({ launcher, id, name, status: "up_to_date", build });
  const here = [e("steam", "1", "B", "10"), e("steam", "2", "A", "5"), e("epic", "x", "C"), e("gog", "g", "D", "1")];
  const there = [e("steam", "1", "B", "11"), e("steam", "3", "Z"), e("epic", "x", "C", "9"), e("gog", "g", "D", "1")];
  const c = compareLibraries(here, there);
  assert.deepEqual(c.onlyHere.map((g) => g.name), ["A"]);
  assert.deepEqual(c.onlyThere.map((g) => g.name), ["Z"]);
  // Epic C has no build here: not a difference.
  assert.deepEqual(c.builds.map((b) => `${b.here.name}:${b.here.build}>${b.there.build}`), ["B:10>11"]);
});

test("play time: whole hours, always 'about'; 0 is a real value", () => {
  assert.equal(playTimeText(41045), "Played about 684 h");
  assert.equal(playTimeText(90), "Played about 2 h");
  assert.equal(playTimeText(59), "Played under 1 h");
  assert.equal(playTimeText(0), "No play time recorded");
});

test("leftovers: grouped per launcher, kinds in fixed order, unknown kind kept last", () => {
  const l = (kind, path, launcher = "steam") => ({ kind, launcher, path_display: path, size_bytes: null });
  const groups = groupLeftovers([l("stuck_download", "D:\\b"), l("weird", "X"), l("orphan_folder", "D:\\z"), l("orphan_folder", "C:\\a"), l("orphan_folder", "E", "other")]);
  assert.deepEqual(groups.map((g) => `${g.launcher}/${g.kind}`), ["steam/orphan_folder", "steam/stuck_download", "steam/weird", "other/orphan_folder"]);
  assert.deepEqual(groups[0].items.map((i) => i.path_display), ["C:\\a", "D:\\z"]);
  assert.deepEqual(groupLeftovers([]), []);
});

const e = { label: "A (Steam)", build: "1" };
const g = (status, installed_build = "1") => ({ status, installed_build });

test("ignore: kept while the same update is pending or unknown", () => {
  assert.equal(ignoreVerdict(e, g("update_available"), 0), "keep");
  assert.equal(ignoreVerdict(e, g("unknown"), 0), "keep");
  assert.equal(ignoreVerdict({ label: "x", build: null }, g("update_available", "9"), 0), "keep");
});

test("ignore: ends on up to date / updating / new build", () => {
  assert.equal(ignoreVerdict(e, g("up_to_date"), 0), "drop");
  assert.equal(ignoreVerdict(e, g("updating"), 0), "drop");
  assert.equal(ignoreVerdict(e, g("update_available", "2"), 0), "drop-new-build");
});

test("ignore: a missing game must be missing twice in a row", () => {
  assert.equal(ignoreVerdict(e, undefined, 0), "missing");
  assert.equal(ignoreVerdict(e, undefined, 1), "drop");
});

test("baseline: first read seeds only; a real transition notifies once", () => {
  const games = [{ key: "s:1", name: "A", status: "update_available" }];
  const first = diffPending(undefined, games, () => false);
  assert.deepEqual(first.fresh, []);
  assert.ok(first.next.has("s:1"));
  assert.deepEqual(diffPending(first.next, games, () => false).fresh, []);
  assert.deepEqual(diffPending(new Set(), games, () => false).fresh, ["A"]);
  assert.deepEqual(diffPending(new Set(), games, () => true).fresh, []);
});

test("baseline: unknown keeps the previous state (no re-notify after a blip)", () => {
  const prev = new Set(["s:1"]);
  const blip = diffPending(prev, [{ key: "s:1", name: "A", status: "unknown" }], () => false);
  assert.ok(blip.next.has("s:1"));
  assert.deepEqual(diffPending(blip.next, [{ key: "s:1", name: "A", status: "update_available" }], () => false).fresh, []);
});

test("baseline: an ignore ending on a new build notifies once its key leaves the baseline", () => {
  const prev = new Set(["s:1"]);
  prev.delete("s:1"); // what finishPass does on "drop-new-build"
  assert.deepEqual(diffPending(prev, [{ key: "s:1", name: "A", status: "update_available" }], () => false).fresh, ["A"]);
});

test("changes: new update, finished, new game; unknown and failed lanes ignored", () => {
  const prev = {
    "s:1": { name: "A", status: "up_to_date" },
    "s:2": { name: "B", status: "update_available" },
    "s:3": { name: "C", status: "unknown" },
    "s:5": { name: "E", status: "updating" },
    "g:1": { name: "G", status: "up_to_date" },
  };
  const next = {
    "s:1": { name: "A", status: "update_available" },
    "s:2": { name: "B", status: "up_to_date" },
    "s:3": { name: "C", status: "update_available" },
    "s:4": { name: "D", status: "up_to_date" },
    "s:5": { name: "E", status: "update_available" },
    "g:1": { name: "G", status: "update_available" },
    "g:2": { name: "H", status: "up_to_date" },
  };
  const c = diffSnapshots(prev, next, (l) => l === "s", () => false);
  assert.deepEqual(c, { newUpdates: ["A"], finished: ["B"], newGames: ["D"] });
  assert.equal(changesText(c), "1 new update (A) · 1 update finished (B) · 1 new game (D)");
  assert.deepEqual(diffSnapshots(prev, next, (l) => l === "s", (k) => k === "s:1").newUpdates, []);
  assert.equal(changesText({ newUpdates: [], finished: [], newGames: [] }), "");
  assert.equal(changesText({ newUpdates: ["a", "b", "c", "d", "e"], finished: [], newGames: [] }), "5 new updates (a, b, c and 2 more)");
});

test("lane order: urgency first, then the user's order, then backend order", () => {
  const ids = ["steam", "epic", "gog", "ea"];
  const rank = (id) => (id === "gog" ? 0 : id === "ea" ? 1 : 2);
  assert.deepEqual(orderLanes(ids, rank, [], true), ["gog", "ea", "steam", "epic"]);
  assert.deepEqual(orderLanes(ids, rank, ["epic", "steam"], true), ["gog", "ea", "epic", "steam"]);
  assert.deepEqual(orderLanes(ids, rank, ["epic", "steam"], false), ["epic", "steam", "gog", "ea"]);
});

test("moveLane swaps with the neighbour and stops at the ends", () => {
  assert.deepEqual(moveLane(["a", "b", "c"], "b", -1), ["b", "a", "c"]);
  assert.deepEqual(moveLane(["a", "b", "c"], "c", 1), ["a", "b", "c"]);
  assert.deepEqual(moveLane(["a", "b", "c"], "x", 1), ["a", "b", "c"]);
});

test("what changed: a failed check keeps that launcher's last good baseline (R4 M3)", () => {
  const ok = (status) => ({ name: "A", status });
  const p1 = { at: 1, ok: ["steam", "gog"], games: { "steam:a": ok("up_to_date"), "gog:g": ok("up_to_date") } };
  // Pass 2: Steam times out.
  const p2 = keepFailedLanes(p1, { at: 2, ok: ["gog"], games: { "gog:g": ok("up_to_date") } });
  assert.deepEqual(p2.ok.sort(), ["gog", "steam"]);
  assert.equal(p2.at, 2);
  assert.deepEqual(p2.games["steam:a"], ok("up_to_date"));
  // Pass 3: Steam back with an update for A -> reported against pass 1.
  const p3 = { at: 3, ok: ["steam", "gog"], games: { "steam:a": ok("update_available"), "gog:g": ok("up_to_date") } };
  const c = diffSnapshots(p2.games, p3.games, (l) => p2.ok.includes(l) && p3.ok.includes(l), () => false);
  assert.deepEqual(c.newUpdates, ["A"]);
  // A good read replaces the kept entries (removed games do not linger).
  assert.deepEqual(keepFailedLanes(p2, { at: 4, ok: ["steam", "gog"], games: {} }).games, {});
  // A launcher never read before is not invented.
  assert.deepEqual(keepFailedLanes(null, p3), p3);
});

test("filterAnnouncement: empty-state text wins, then count, then cleared", () => {
  assert.equal(filterAnnouncement(0, true, 'No games match "zz".'), 'No games match "zz".');
  assert.equal(filterAnnouncement(1, true, ""), "1 game shown.");
  assert.equal(filterAnnouncement(12, true, ""), "12 games shown.");
  assert.equal(filterAnnouncement(40, false, ""), "Filter cleared, all games shown.");
});

test("listKeyApplies: J/K scoped to the list or no focus; arrows/Enter list only", () => {
  assert.equal(listKeyApplies("j", true, false, true), true);
  assert.equal(listKeyApplies("k", false, true, true), true);
  // Focus on a toolbar button, chip or the Copy report button: J/K do nothing.
  assert.equal(listKeyApplies("j", false, false, true), false);
  assert.equal(listKeyApplies("ArrowDown", false, true, true), false);
  assert.equal(listKeyApplies("ArrowUp", true, false, true), true);
  assert.equal(listKeyApplies("Enter", true, false, true), true);
  assert.equal(listKeyApplies("Enter", false, true, true), false);
  assert.equal(listKeyApplies("x", true, true, true), false);
});

test("listKeyApplies: single-key shortcuts off stops J/K everywhere, arrows and Enter stay", () => {
  for (const key of ["j", "k"]) {
    assert.equal(listKeyApplies(key, true, false, false), false);
    assert.equal(listKeyApplies(key, false, true, false), false);
  }
  for (const key of ["ArrowDown", "ArrowUp", "Enter"]) assert.equal(listKeyApplies(key, true, false, false), true);
});

const game = (name, over = {}) => ({
  name,
  status: "up_to_date",
  last_updated: null,
  last_played: null,
  play_time_minutes: null,
  size_bytes: null,
  ...over,
});
const sorted = (games, mode) => [...games].sort((a, b) => compareGames(a, b, mode)).map((g) => g.name);

test("compareGames: recently updated is newest first, no date (null or 0) last by name", () => {
  const games = [
    game("Zed"),
    game("Old", { last_updated: 100 }),
    game("Never", { last_updated: 0 }),
    game("New", { last_updated: 300 }),
    game("Alpha"),
    game("Also new", { last_updated: 300 }),
  ];
  const want = ["Also new", "New", "Old", "Alpha", "Never", "Zed"];
  assert.deepEqual(sorted(games, "last_updated"), want);
  assert.deepEqual(sorted([...games].reverse(), "last_updated"), want);
  // Fully equal rows keep their incoming order.
  const twins = [game("Same", { id: 1 }), game("Same", { id: 2 })];
  assert.deepEqual([...twins].sort((a, b) => compareGames(a, b, "last_updated")).map((g) => g.id), [1, 2]);
});

test("compareGames: the other modes keep their order", () => {
  const games = [
    game("B", { status: "unknown", last_played: 5, play_time_minutes: 0, size_bytes: 10 }),
    game("C", { status: "update_available", last_played: 9, size_bytes: 30 }),
    game("A", { play_time_minutes: 60 }),
  ];
  assert.deepEqual(sorted(games, "name"), ["A", "B", "C"]);
  assert.deepEqual(sorted(games, "status"), ["C", "B", "A"]);
  assert.deepEqual(sorted(games, "last_played"), ["C", "B", "A"]);
  assert.deepEqual(sorted(games, "play_time"), ["A", "B", "C"]); // 0 minutes is a real value
  assert.deepEqual(sorted(games, "size"), ["C", "B", "A"]);
});

test("parseSortMode: saved values survive, anything else is name", () => {
  for (const m of ["name", "status", "last_updated", "last_played", "play_time", "size"]) assert.equal(parseSortMode(m), m);
  for (const bad of [null, "", "Last_updated", "toString"]) assert.equal(parseSortMode(bad), "name");
});
