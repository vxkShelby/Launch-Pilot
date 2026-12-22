// Run: node --test src/logic.test.mjs   (Node strips the types from logic.ts)
import { test } from "node:test";
import assert from "node:assert/strict";
import { ignoreVerdict, diffPending, diffSnapshots, changesText, orderLanes, moveLane, playTimeText, groupLeftovers } from "./logic.ts";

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
