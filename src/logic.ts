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

// Moves `id` one place up (-1) or down (1) in the full order; returns the new order.
export function moveLane(order: readonly string[], id: string, dir: -1 | 1): string[] {
  const out = [...order];
  const i = out.indexOf(id);
  const j = i + dir;
  if (i < 0 || j < 0 || j >= out.length) return out;
  [out[i], out[j]] = [out[j], out[i]];
  return out;
}
