// Pure rules with no DOM or Tauri access, so `node --test src/logic.test.mjs` can check them.

export type UpdateStatus = "up_to_date" | "update_available" | "updating" | "unknown";

export function isPendingStatus(s: UpdateStatus): boolean {
  return s === "update_available" || s === "updating";
}

// ------------------------------------------------------------------ ignore
export interface IgnoredEntry {
  label: string;
  build: string | null;
}

// keep           = still the ignored update
// missing        = game not listed on this read: keep it once (a drive may be unplugged)
// drop           = the ignored update is over
// drop-new-build = a different installed build: over, and any update on it is a new one
export type IgnoreVerdict = "keep" | "missing" | "drop" | "drop-new-build";

// Rule (also stated in Settings): an ignore covers the update that was pending
// when you clicked it. It ends once a successful read shows the game up to date
// or updating, shows a different installed build, or no longer lists the game
// on two successful reads in a row. Unknown and failed reads keep it.
export function ignoreVerdict(
  entry: IgnoredEntry,
  game: { status: UpdateStatus; installed_build: string | null } | undefined,
  missedBefore: number,
): IgnoreVerdict {
  if (!game) return missedBefore >= 1 ? "drop" : "missing";
  if (entry.build != null && game.installed_build != null && game.installed_build !== entry.build) return "drop-new-build";
  if (game.status === "up_to_date" || game.status === "updating") return "drop";
  return "keep";
}

// ---------------------------------------------------------- notifications
// One launcher's new baseline and the names to notify about.
// Real transitions only: update_available now, and not pending at the last
// good read. "updating" counts as known (updating -> update_available doesn't
// re-notify), Unknown never qualifies, and Unknown does not erase the
// baseline either: a game keeps its previous known state until a definitive
// status (or its disappearance) replaces it, so a network blip can't re-notify.
// `prev` undefined = first good read: only seeds, never notifies.
export function diffPending(
  prev: ReadonlySet<string> | undefined,
  games: ReadonlyArray<{ key: string; name: string; status: UpdateStatus }>,
  isIgnored: (key: string) => boolean,
): { next: Set<string>; fresh: string[] } {
  const next = new Set<string>();
  const fresh: string[] = [];
  for (const g of games) {
    const pending = isPendingStatus(g.status);
    if (pending || (g.status === "unknown" && prev?.has(g.key))) next.add(g.key);
    if (prev && g.status === "update_available" && !prev.has(g.key) && !isIgnored(g.key)) fresh.push(g.name);
  }
  return { next, fresh };
}

// ------------------------------------------------------------ what changed
// key `${launcher}:${gameId}` -> what one completed check read.
export type Snapshot = Record<string, { name: string; status: UpdateStatus }>;

export interface Changes {
  newUpdates: string[];
  finished: string[];
  newGames: string[];
}

// Only games of launchers read successfully both times are compared
// (`comparable(launcher)`), so a launcher that failed or was just installed
// does not show its whole library as "new". Unknown on either side is not a change.
export function diffSnapshots(
  prev: Snapshot,
  next: Snapshot,
  comparable: (launcher: string) => boolean,
  isIgnored: (key: string) => boolean,
): Changes {
  const out: Changes = { newUpdates: [], finished: [], newGames: [] };
  for (const [key, g] of Object.entries(next)) {
    if (!comparable(key.slice(0, key.indexOf(":")))) continue;
    const before = prev[key];
    if (!before) out.newGames.push(g.name);
    else if (before.status === "up_to_date" && g.status === "update_available" && !isIgnored(key)) out.newUpdates.push(g.name);
    else if (isPendingStatus(before.status) && g.status === "up_to_date") out.finished.push(g.name);
  }
  return out;
}

// One completed check as stored in `lp.lastSeen`.
export interface StoredSnapshot {
  at: number;
  ok: string[]; // launchers read successfully in that check
  games: Snapshot;
}

// What to store after a check: launchers that failed this time keep their
// entries (and `ok` membership) from `prev`, so the next good read is compared
// with the last good one instead of with nothing (review R4 M3).
export function keepFailedLanes(prev: StoredSnapshot | null, next: StoredSnapshot): StoredSnapshot {
  if (!prev) return next;
  const kept = prev.ok.filter((l) => !next.ok.includes(l));
  const games: Snapshot = { ...next.games };
  for (const [key, g] of Object.entries(prev.games)) {
    if (kept.includes(key.slice(0, key.indexOf(":")))) games[key] = g;
  }
  return { at: next.at, ok: [...next.ok, ...kept], games };
}

function names(list: string[], max = 3): string {
  const shown = list.slice(0, max).join(", ");
  return list.length > max ? `${shown} and ${list.length - max} more` : shown;
}

// "" when nothing changed.
export function changesText(c: Changes): string {
  const parts: string[] = [];
  const n = (k: number, one: string, many: string) => `${k} ${k === 1 ? one : many}`;
  if (c.newUpdates.length) parts.push(`${n(c.newUpdates.length, "new update", "new updates")} (${names(c.newUpdates)})`);
  if (c.finished.length) parts.push(`${n(c.finished.length, "update finished", "updates finished")} (${names(c.finished)})`);
  if (c.newGames.length) parts.push(`${n(c.newGames.length, "new game", "new games")} (${names(c.newGames)})`);
  return parts.join(" · ");
}

// -------------------------------------------------------------- lane order
// rank 0 = has updates, 1 = check failed, 2 = the rest. With `urgentFirst`
// the rank wins; ties (or all, without it) follow the user's order, then the backend's.
export function orderLanes(ids: readonly string[], rank: (id: string) => number, userOrder: readonly string[], urgentFirst: boolean): string[] {
  const pos = (id: string) => {
    const i = userOrder.indexOf(id);
    return i >= 0 ? i : userOrder.length + ids.indexOf(id);
  };
  return [...ids].sort((a, b) => (urgentFirst ? rank(a) - rank(b) : 0) || pos(a) - pos(b));
}

// ------------------------------------------------------------- play time
// Steam's localconfig.vdf `Playtime`. Its unit (minutes) is inferred, not
// documented, so only whole hours are shown, always as "about". 0 is a real value.
export function playTimeText(minutes: number): string {
  if (minutes <= 0) return "No play time recorded";
  if (minutes < 60) return "Played under 1 h";
  return `Played about ${Math.round(minutes / 60)} h`;
}

// ------------------------------------------------------------- leftovers
export interface Leftover {
  kind: string;
  launcher: string;
  path_display: string;
  size_bytes: number | null;
}

const LEFTOVER_KIND_ORDER = ["orphan_folder", "orphan_shader_cache", "stuck_download"];

// Groups per launcher (first-seen order), then per kind in a fixed order
// (unknown kinds last, kept); paths sorted inside a group.
export function groupLeftovers(list: readonly Leftover[]): Array<{ launcher: string; kind: string; items: Leftover[] }> {
  const groups = new Map<string, { launcher: string; kind: string; items: Leftover[] }>();
  for (const l of list) {
    const k = `${l.launcher}\u0000${l.kind}`;
    if (!groups.has(k)) groups.set(k, { launcher: l.launcher, kind: l.kind, items: [] });
    groups.get(k)!.items.push(l);
  }
  const launchers = [...new Set(list.map((l) => l.launcher))];
  const kindPos = (k: string) => {
    const i = LEFTOVER_KIND_ORDER.indexOf(k);
    return i < 0 ? LEFTOVER_KIND_ORDER.length : i;
  };
  const out = [...groups.values()].sort((a, b) => launchers.indexOf(a.launcher) - launchers.indexOf(b.launcher) || kindPos(a.kind) - kindPos(b.kind));
  for (const g of out) g.items.sort((a, b) => a.path_display.localeCompare(b.path_display));
  return out;
}

// ------------------------------------------------------------ quiet hours
// "HH:MM" (what <input type="time"> gives) -> minutes after midnight, else null.
export function parseClock(s: string): number | null {
  const m = /^([01]\d|2[0-3]):([0-5]\d)$/.exec(s);
  return m ? Number(m[1]) * 60 + Number(m[2]) : null;
}

// Wall-clock minutes, so a DST change just shifts the clock; `from` is
// inside, `to` is not; a range with from > to crosses midnight; from == to is empty.
export function inQuietHours(nowMin: number, fromMin: number, toMin: number): boolean {
  if (fromMin === toMin) return false;
  return fromMin < toMin ? nowMin >= fromMin && nowMin < toMin : nowMin >= fromMin || nowMin < toMin;
}

// ------------------------------------------------------------- disk usage
// Sizes the launchers reported, per launcher. Games without a size are only
// counted, never estimated. Sorted by known bytes, largest first.
export function sizeByLauncher(
  games: ReadonlyArray<{ launcher: string; size_bytes: number | null }>,
): Array<{ launcher: string; bytes: number; sized: number; unsized: number }> {
  const m = new Map<string, { launcher: string; bytes: number; sized: number; unsized: number }>();
  for (const g of games) {
    const e = m.get(g.launcher) ?? { launcher: g.launcher, bytes: 0, sized: 0, unsized: 0 };
    if (g.size_bytes == null) e.unsized++;
    else {
      e.bytes += g.size_bytes;
      e.sized++;
    }
    m.set(g.launcher, e);
  }
  return [...m.values()].sort((a, b) => b.bytes - a.bytes || a.launcher.localeCompare(b.launcher));
}

// ------------------------------------------------- library export / compare
// No paths, sizes or times: only what identifies a game and its build.
export interface LibraryEntry {
  launcher: string;
  id: string;
  name: string;
  status: UpdateStatus;
  build: string | null;
}

export const LIBRARY_FORMAT = "launchpilot-library";
export const MAX_LIBRARY_CHARS = 2_000_000;
const MAX_LIBRARY_GAMES = 20_000;
const MAX_FIELD_CHARS = 512;
const STATUSES: readonly string[] = ["up_to_date", "update_available", "updating", "unknown"];

type ExportableGame = { launcher: string; id: string; name: string; status: UpdateStatus; installed_build: string | null };

export function toLibraryEntries(games: readonly ExportableGame[]): LibraryEntry[] {
  return games.map((g) => ({ launcher: g.launcher, id: g.id, name: g.name, status: g.status, build: g.installed_build }));
}

export function libraryJson(games: readonly ExportableGame[]): string {
  return JSON.stringify({ format: LIBRARY_FORMAT, version: 1, games: toLibraryEntries(games) }, null, 1);
}

// Pasted text is untrusted: size-capped, every field type- and length-checked.
// Returns the entries or a message for the user. Never evaluates anything.
export function parseLibrary(text: string): { games: LibraryEntry[] } | { error: string } {
  if (text.length > MAX_LIBRARY_CHARS) return { error: `That is more than ${MAX_LIBRARY_CHARS / 1_000_000} MB of text; a LaunchPilot library is much smaller.` };
  let data: unknown;
  try {
    data = JSON.parse(text);
  } catch {
    return { error: "That is not valid JSON. Paste the whole text from Copy library as JSON on the other PC." };
  }
  const d = data as { format?: unknown; games?: unknown };
  if (!d || typeof d !== "object" || d.format !== LIBRARY_FORMAT || !Array.isArray(d.games)) return { error: "That JSON is not a LaunchPilot library." };
  if (d.games.length > MAX_LIBRARY_GAMES) return { error: `Too many games (more than ${MAX_LIBRARY_GAMES}).` };
  const str = (v: unknown) => typeof v === "string" && v.length > 0 && v.length <= MAX_FIELD_CHARS;
  const games: LibraryEntry[] = [];
  for (const g of d.games as unknown[]) {
    const e = g as Record<string, unknown>;
    if (e && typeof e === "object" && [e.launcher, e.id, e.name].some((v) => typeof v === "string" && v.length > MAX_FIELD_CHARS)) return { error: `Entry ${games.length + 1} has a launcher, id or name that is too long.` };
    if (!e || typeof e !== "object" || !str(e.launcher) || !str(e.id) || !str(e.name)) return { error: `Entry ${games.length + 1} is missing its launcher, id or name.` };
    if (e.build != null && !str(e.build)) return { error: `Entry ${games.length + 1} has an unreadable build.` };
    games.push({
      launcher: e.launcher as string,
      id: e.id as string,
      name: e.name as string,
      status: STATUSES.includes(e.status as string) ? (e.status as UpdateStatus) : "unknown",
      build: (e.build as string | null | undefined) ?? null,
    });
  }
  return { games };
}

// Keyed on launcher + id. A build difference needs a build on both sides.
export function compareLibraries(
  here: readonly LibraryEntry[],
  there: readonly LibraryEntry[],
): { onlyHere: LibraryEntry[]; onlyThere: LibraryEntry[]; builds: Array<{ here: LibraryEntry; there: LibraryEntry }> } {
  const key = (g: LibraryEntry) => `${g.launcher}\u0000${g.id}`;
  const theirs = new Map(there.map((g) => [key(g), g]));
  const mine = new Set(here.map(key));
  const byName = (a: LibraryEntry, b: LibraryEntry) => a.name.localeCompare(b.name);
  const builds: Array<{ here: LibraryEntry; there: LibraryEntry }> = [];
  for (const g of here) {
    const t = theirs.get(key(g));
    if (t && g.build != null && t.build != null && g.build !== t.build) builds.push({ here: g, there: t });
  }
  return {
    onlyHere: here.filter((g) => !theirs.has(key(g))).sort(byName),
    onlyThere: [...theirs.values()].filter((g) => !mine.has(key(g))).sort(byName),
    builds: builds.sort((a, b) => byName(a.here, b.here)),
  };
}

// Moves `id` one place up (-1) or down (1) in the full order; returns the new order.
export function moveLane(order: readonly string[], id: string, dir: -1 | 1): string[] {
  const out = [...order];
  const i = out.indexOf(id);
  const j = i + dir;
  if (i < 0 || j < 0 || j >= out.length) return out;
  [out[i], out[j]] = [out[j], out[i]];
  return out;
}

// Spoken after the user changes the filter. `emptyText` is the visible empty-state sentence, if any.
export function filterAnnouncement(shown: number, filtering: boolean, emptyText: string): string {
  if (emptyText) return emptyText;
  if (!filtering) return "Filter cleared, all games shown.";
  return shown === 1 ? "1 game shown." : `${shown} games shown.`;
}

// WCAG 2.1.4: single-letter J/K can be switched off in Settings (`singleKeys`), and act only with focus in
// the list or on nothing (body), never while another control has focus; arrows and Enter only inside the list.
export function listKeyApplies(key: string, inList: boolean, onBody: boolean, singleKeys: boolean): boolean {
  if (key === "j" || key === "k") return singleKeys && (inList || onBody);
  return inList && (key === "ArrowDown" || key === "ArrowUp" || key === "Enter");
}

// --------------------------------------------------------------- sorting
// The values stored in `lp.sort`; "name" is the default.
const SORT_MODES = ["name", "status", "last_updated", "last_played", "play_time", "size"] as const;
export type SortMode = (typeof SORT_MODES)[number];

export function parseSortMode(saved: string | null): SortMode {
  return SORT_MODES.find((m) => m === saved) ?? "name";
}

export interface SortableGame {
  name: string;
  status: UpdateStatus;
  last_updated: number | null;
  last_played: number | null;
  play_time_minutes: number | null;
  size_bytes: number | null;
}

const STATUS_RANK: Record<UpdateStatus, number> = { update_available: 0, updating: 1, unknown: 2, up_to_date: 3 };
const NAME_COLLATOR = new Intl.Collator(); // same order as localeCompare, without a new collator per call

// Largest first; a missing value goes last.
function descNullLast(a: number | null | undefined, b: number | null | undefined): number {
  if (a == null || b == null) return Number(a == null) - Number(b == null);
  return b - a;
}

// Ties, and rows without the sorted value, are ordered by name.
export function compareGames(a: SortableGame, b: SortableGame, mode: SortMode): number {
  let r = 0;
  if (mode === "status") r = STATUS_RANK[a.status] - STATUS_RANK[b.status];
  // Only Steam reports last_updated; 0 is "no date", not 1970.
  else if (mode === "last_updated") r = descNullLast(a.last_updated || null, b.last_updated || null);
  else if (mode === "last_played") r = descNullLast(a.last_played, b.last_played);
  else if (mode === "play_time") r = descNullLast(a.play_time_minutes, b.play_time_minutes);
  else if (mode === "size") r = descNullLast(a.size_bytes, b.size_bytes);
  return r || NAME_COLLATOR.compare(a.name, b.name);
}
