import { check, type Update } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  type UpdateStatus,
  type IgnoredEntry,
  type Snapshot,
  type StoredSnapshot,
  keepFailedLanes,
  ignoreVerdict,
  diffPending,
  diffSnapshots,
  changesText,
  orderLanes,
  moveLane,
  playTimeText,
  groupLeftovers,
  type Leftover,
  parseClock,
  inQuietHours,
  sizeByLauncher,
  libraryJson,
  toLibraryEntries,
  parseLibrary,
  compareLibraries,
  type LibraryEntry,
  filterAnnouncement,
  listKeyApplies,
  type SortMode,
  parseSortMode,
  compareGames,
} from "./logic";

// Every field below mirrors the backend JSON (snake_case). `null` always means
// "no verified source" and is rendered as nothing, never as 0 / "never".
interface Game {
  launcher: string;
  id: string;
  name: string;
  installed_build: string | null;
  status: UpdateStatus;
  size_bytes: number | null;
  last_updated: number | null;
  last_played: number | null;
  install_date: string | null;
  update_bytes_total: number | null;
  update_bytes_done: number | null;
  update_scheduled: number | null;
  // Steam only; unit (minutes) inferred by the backend, shown as "about N h".
  play_time_minutes: number | null;
  // Steam only: Workshop items whose installed manifest differs from the latest one Steam knows.
  workshop_pending: number | null;
  // Omitted from the JSON when there is nothing to say.
  status_reason?: string;
}

interface ProviderResult {
  id: string;
  name: string;
  games: Game[];
  running: boolean;
  can_launch: boolean;
  can_update: boolean;
  error: string | null;
  notice: string | null;
}

// One entry per launcher id. "absent" = provider_data resolved null (not installed).
// Times are LaunchPilot's own clock (ms) when the read settled. A failed read
// keeps the last good list (`last`) so it can be shown, marked as old.
interface GoodRead {
  result: ProviderResult;
  checkedAt: number;
}
type LaneState =
  | { kind: "loading" }
  | { kind: "absent" }
  | ({ kind: "ok" } & GoodRead)
  | { kind: "error"; name: string; message: string; retrying: boolean; failedAt: number; last?: GoodRead };

type StatusFilter = "all" | "pending" | "up_to_date" | "unknown";
type Theme = "system" | "dark" | "light";

const STATUS_LABEL: Record<UpdateStatus, string> = {
  up_to_date: "Up to date",
  update_available: "Update available",
  updating: "Updating…",
  unknown: "Unknown",
};

const LAUNCHER_LABEL: Record<string, string> = {
  steam: "Steam",
  epic: "Epic Games",
  gog: "GOG Galaxy",
  ea: "EA app",
  ubisoft: "Ubisoft Connect",
  battlenet: "Battle.net",
  riot: "Riot Client",
  rockstar: "Rockstar Games Launcher",
  prismlauncher: "PrismLauncher",
  wargaming: "Wargaming Game Center",
  ageofthering: "Age of the Ring",
};

// Providers whose list_games always returns [] (src-tauri/src/providers riot.rs,
// rockstar.rs; keep in sync). For every other launcher an empty list means no installed game was found
// (not proof there is none: Epic also returns an empty list when its manifest folder can't be read).
const DETECT_ONLY = new Set(["riot", "rockstar"]);

const PLAY_TIME_TIP = "From Steam's own localconfig.vdf. Steam doesn't document the unit; LaunchPilot reads it as minutes, so this is rounded.";

const WORKSHOP_TIP =
  "From Steam's appworkshop file: the installed version of these Workshop items differs from the latest one Steam has seen. Steam updates them itself; this does not change the game's status.";

const UNKNOWN_TIP ="No reliable update info: the launcher doesn't expose it, or the online check failed. LaunchPilot won't guess.";

// Backend contract: EA's size_bytes comes from the installer-written
// Uninstall EstimatedSize, so it is approximate. Other launchers' sizes are not flagged.
const APPROX_SIZE_LAUNCHERS = new Set(["ea"]);

// What `trigger_update` really does per launcher (mirrors each provider's
// trigger_update in src-tauri/src/providers; keep in sync). Only Steam gets a
// per-game request (steam://validate/<id>); GOG opens that game's page in
// Galaxy; every other launcher is only started. Unlisted = "open" (the
// weaker claim), so a new launcher is never described as updating by itself.
type UpdateKind = "request" | "page" | "open";
const UPDATE_KIND: Record<string, UpdateKind> = { steam: "request", gog: "page" };
function updateKind(launcher: string): UpdateKind {
  return UPDATE_KIND[launcher] ?? "open";
}

const REFRESH_INTERVAL_KEY = "lp.refreshIntervalMinutes";
const DEFAULT_REFRESH_MINUTES = 30;
const REFRESH_CHOICES = [0, 15, 30, 60];
// A provider_data call that has not settled by then is shown as a failed check.
const PROVIDER_TIMEOUT_MS = 60_000;
const ZOOM_KEY = "lp.zoom";
const ZOOM_STEPS = [100, 110, 125, 150, 175, 200];
const ONBOARDING_SEEN_KEY = "lp.onboardingSeen";
const THEME_KEY = "lp.theme";
const SORT_KEY = "lp.sort";
const IGNORED_KEY = "lp.ignored";
const DENSITY_KEY = "lp.density";
const LANE_ORDER_KEY = "lp.laneOrder";
const URGENT_FIRST_KEY = "lp.urgentFirst";
const LAST_SEEN_KEY = "lp.lastSeen";
const QUIET_KEY = "lp.quietHours";
const SINGLE_KEYS_KEY = "lp.singleKeys";
// No answer from trigger_update / launch_game by then: stop waiting (the call may still act).
const ACTION_TIMEOUT_MS = 30_000;

// ---------------------------------------------------------------- storage
// localStorage can throw or come back empty (private window, blocked data).
const store = {
  get(key: string): string | null {
    try {
      return localStorage.getItem(key);
    } catch {
      return null;
    }
  },
  set(key: string, value: string) {
    try {
      localStorage.setItem(key, value);
    } catch {
      /* the setting just won't persist */
    }
  },
};

// ------------------------------------------------------------------ state
const lanes = new Map<string, LaneState>();
const laneEls = new Map<string, HTMLElement>();
let launcherIds: string[] = [];
let loadRequestId = 0;
let loadingNow = false;
let refreshQueued = false; // at most one trailing refresh while a pass runs
let lastCheckedAt: Date | null = null;
let updateAllRunning = false;
let refreshTimer: number | undefined;
let listError: string | null = null; // launcher_ids failed: shown in the empty state with Retry
let firstPassDone = false;

let statusFilter: StatusFilter = "all";
let sortMode: SortMode = "name";

// What the user opened/closed by hand. Absent = default (auto-open lanes with updates).
const openState = new Map<string, boolean>();
const restOpenState = new Map<string, boolean>();

// key `${launcher}:${gameId}` -> display name (Settings restore list) and the
// installed build at the time it was ignored. An ignore covers one pending
// update only: see pruneIgnored().
const ignored = new Map<string, IgnoredEntry>();
// key -> successful reads in a row that did not list the game (in memory only).
const ignoredMissing = new Map<string, number>();

// Row messages live here, not in the DOM, so a re-render keeps them.
// key = gameKey (a launcher-level "Open" row uses `${launcher}:`).
interface RowMsg {
  text: string;
  isError: boolean;
  until: number;
}
const rowMsgs = new Map<string, RowMsg>();

const $ = <T extends HTMLElement>(sel: string) => document.querySelector<T>(sel);

function gameKey(g: { launcher: string; id: string }): string {
  return `${g.launcher}:${g.id}`;
}

function launcherLabel(id: string, fallback?: string): string {
  return LAUNCHER_LABEL[id] ?? fallback ?? id;
}

function loadIgnored() {
  try {
    const raw = store.get(IGNORED_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : {};
    if (parsed && typeof parsed === "object") {
      for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
        // v0.9.1 stored just the label.
        if (typeof v === "string") ignored.set(k, { label: v, build: null });
        else if (v && typeof v === "object" && typeof (v as IgnoredEntry).label === "string") {
          const b = (v as IgnoredEntry).build;
          ignored.set(k, { label: (v as IgnoredEntry).label, build: typeof b === "string" ? b : null });
        }
      }
    }
  } catch {
    /* corrupt value: start empty */
  }
}

function saveIgnored() {
  store.set(IGNORED_KEY, JSON.stringify(Object.fromEntries(ignored)));
}

// Rule: see ignoreVerdict() in logic.ts. Call once per settled read.
function pruneIgnored(): boolean {
  let changed = false;
  for (const [key, entry] of ignored) {
    const launcher = key.slice(0, key.indexOf(":"));
    const lane = lanes.get(launcher);
    if (lane?.kind !== "ok") continue;
    const v = ignoreVerdict(entry, lane.result.games.find((g) => gameKey(g) === key), ignoredMissing.get(key) ?? 0);
    if (v === "missing") {
      ignoredMissing.set(key, (ignoredMissing.get(key) ?? 0) + 1);
      continue;
    }
    ignoredMissing.delete(key);
    if (v === "keep") continue;
    // A new build's update is a new update: let the notification diff see it.
    if (v === "drop-new-build") knownPending.get(launcher)?.delete(key);
    ignored.delete(key);
    changed = true;
  }
  if (changed) saveIgnored();
  return changed;
}

// ------------------------------------------------------------------ zoom
// WebView2's own zoom keys are off in this app's window config, so Ctrl+Plus /
// Ctrl+Minus / Ctrl+0 scale the root font size; all text sizes are in rem.
function applyZoom(pct: number) {
  if (pct === 100) delete document.documentElement.dataset.zoom;
  else document.documentElement.dataset.zoom = String(pct);
}

function getZoom(): number {
  const z = Number(store.get(ZOOM_KEY));
  return ZOOM_STEPS.includes(z) ? z : 100;
}

function stepZoom(dir: -1 | 0 | 1) {
  const i = ZOOM_STEPS.indexOf(getZoom());
  const next = dir === 0 ? 100 : ZOOM_STEPS[Math.max(0, Math.min(ZOOM_STEPS.length - 1, i + dir))];
  store.set(ZOOM_KEY, String(next));
  applyZoom(next);
  announce(`Text size ${next}%`);
}

applyZoom(getZoom());

function applyDensity(d: string) {
  if (d === "compact") document.documentElement.dataset.density = "compact";
  else delete document.documentElement.dataset.density;
}
applyDensity(store.get(DENSITY_KEY) ?? "");

// ------------------------------------------------------------------ theme
function applyTheme(theme: Theme) {
  if (theme === "system") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = theme;
  // Make the OS title bar follow the in-app choice (null = follow Windows).
  // Needs the core:window:allow-set-theme capability.
  try {
    getCurrentWindow()
      .setTheme(theme === "system" ? null : theme)
      .catch(() => {});
  } catch {
    /* not running inside Tauri (plain browser): the CSS theme still applies */
  }
}

function getTheme(): Theme {
  const t = store.get(THEME_KEY);
  return t === "dark" || t === "light" ? t : "system";
}

applyTheme(getTheme());

// --------------------------------------------------------------- formatting
// One size formatter for every place a size is shown (B up to TB).
function formatSize(bytes: number | null): string {
  if (bytes == null) return "—";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let u = 0;
  while (value >= 1024 && u < units.length - 1) {
    value /= 1024;
    u += 1;
  }
  // Rounding must not produce "1024.0 GB": bump the unit instead.
  const decimals = u >= 3 ? 1 : 0;
  if (u < units.length - 1 && Number(value.toFixed(decimals)) >= 1024) {
    value /= 1024;
    u += 1;
  }
  return `${(u >= 3 ? SIZE_FMT1 : SIZE_FMT0).format(Number(value.toFixed(decimals)))} ${units[u]}`;
}
// OS locale, like the dates (e.g. "1,4 GB" on a Slovak system).
const SIZE_FMT1 = new Intl.NumberFormat(undefined, { minimumFractionDigits: 1, maximumFractionDigits: 1, useGrouping: false });
const SIZE_FMT0 = new Intl.NumberFormat(undefined, { maximumFractionDigits: 0, useGrouping: false });

function formatTime(ms: number): string {
  const d = new Date(ms);
  return d.toDateString() === new Date().toDateString()
    ? d.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" })
    : d.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
}

// English words like the rest of the UI (numbers in dates still follow the OS locale).
const REL_FMT = new Intl.RelativeTimeFormat("en", { numeric: "auto" });
function relTime(ms: number): string {
  const min = Math.round((Date.now() - ms) / 60000);
  if (min < 1) return "just now";
  if (min < 60) return REL_FMT.format(-min, "minute");
  const h = Math.round(min / 60);
  return h < 48 ? REL_FMT.format(-h, "hour") : REL_FMT.format(-Math.round(h / 24), "day");
}

// A corrupt manifest value must not render as "Invalid Date": callers skip "".
function validDate(unixSeconds: number): Date | null {
  const d = new Date(unixSeconds * 1000);
  return Number.isNaN(d.getTime()) ? null : d;
}

// Cached formatters: toLocale*String builds a new one per call, which made a
// 1500-row rebuild several times slower.
const DATE_FMT = new Intl.DateTimeFormat(undefined, { year: "numeric", month: "short", day: "numeric" });
const DATETIME_FMT = new Intl.DateTimeFormat(undefined, { year: "numeric", month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });

function formatDate(unixSeconds: number): string {
  const d = validDate(unixSeconds);
  return d ? DATE_FMT.format(d) : "";
}

function formatDateTime(unixSeconds: number): string {
  const d = validDate(unixSeconds);
  return d ? DATETIME_FMT.format(d) : "";
}

// install_date is "YYYY-MM-DD HH:MM:SS" in machine-local time with no timezone,
// so it is shown as-is (date part) and never fed through `new Date()`.
function formatInstallDate(s: string): string {
  const m = /^\d{4}-\d{2}-\d{2}/.exec(s);
  return m ? m[0] : s;
}

function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`;
}

// ------------------------------------------------------------ pending logic
// The single definition of "pending", used by the lane badge, the header
// stats, the lane ordering and the Update-all button.
interface PendingCounts {
  available: number;
  updating: number;
}

function countPending(games: Game[]): PendingCounts {
  let available = 0;
  let updating = 0;
  for (const g of games) {
    if (g.status === "update_available") available += 1;
    else if (g.status === "updating") updating += 1;
  }
  return { available, updating };
}

function pendingLabel(c: PendingCounts): string {
  const parts: string[] = [];
  if (c.available > 0) parts.push(plural(c.available, "update"));
  if (c.updating > 0) parts.push(`${c.updating} updating`);
  return parts.join(" · ");
}

function isPending(g: Game): boolean {
  return g.status === "update_available" || g.status === "updating";
}

function visibleGamesOf(result: ProviderResult): Game[] {
  return result.games.filter((g) => !ignored.has(gameKey(g)));
}

function allVisibleGames(): Game[] {
  const out: Game[] = [];
  for (const state of lanes.values()) {
    if (state.kind === "ok") out.push(...visibleGamesOf(state.result));
  }
  return out;
}

function allGames(): Game[] {
  const out: Game[] = [];
  for (const state of lanes.values()) {
    if (state.kind === "ok") out.push(...state.result.games);
  }
  return out;
}

// ---------------------------------------------------------------- sorting
const bySort = (a: Game, b: Game) => compareGames(a, b, sortMode);

// --------------------------------------------------------------- icons (H2)
// Icons are requested only when their <img> becomes visible (rows inside a
// closed <details> are never rendered, so they are never requested), requests
// are de-duplicated while in flight, and results are cached per id.
const iconData = new Map<string, string | null>();
const iconPromises = new Map<string, Promise<string | null>>();
const iconFetchers = new WeakMap<HTMLImageElement, { key: string; fetch: () => Promise<string | null> }>();
let iconObserver: IntersectionObserver | null = null;

function requestIcon(key: string, fetcher: () => Promise<string | null>): Promise<string | null> {
  let p = iconPromises.get(key);
  if (!p) {
    p = fetcher().then(
      (uri) => {
        iconData.set(key, uri);
        return uri;
      },
      () => {
        // A failed call is not remembered as "no icon": the next sighting retries.
        iconPromises.delete(key);
        return null;
      },
    );
    iconPromises.set(key, p);
  }
  return p;
}

function getIconObserver(): IntersectionObserver {
  if (!iconObserver) {
    iconObserver = new IntersectionObserver(
      (entries) => {
        for (const e of entries) {
          if (!e.isIntersecting) continue;
          const img = e.target as HTMLImageElement;
          iconObserver?.unobserve(img);
          const job = iconFetchers.get(img);
          if (!job) continue;
          void requestIcon(job.key, job.fetch).then((uri) => {
            if (uri) img.src = uri;
          });
        }
      },
      // Viewport root: at large text sizes the page scrolls instead of #container.
      // Ancestor clipping still applies, so rows scrolled out of #container stay unrequested.
      { root: null, rootMargin: "200px" },
    );
  }
  return iconObserver;
}

function buildIcon(key: string, className: string, fetcher: () => Promise<string | null>): HTMLImageElement {
  const img = document.createElement("img");
  img.className = className;
  img.alt = "";
  const cached = iconData.get(key);
  if (cached) {
    img.src = cached;
  } else if (!iconData.has(key)) {
    iconFetchers.set(img, { key, fetch: fetcher });
    getIconObserver().observe(img);
  }
  return img;
}

function buildLauncherIcon(launcher: string): HTMLImageElement {
  return buildIcon(`launcher:${launcher}`, "launcher-icon", () => invoke<string | null>("launcher_icon", { launcher }));
}

function buildGameIcon(game: Game): HTMLImageElement {
  return buildIcon(gameKey(game), "game-icon", () => invoke<string | null>("game_icon", { launcher: game.launcher, gameId: game.id }));
}

// --------------------------------------------------------- focus / messages
// Re-rendering a lane replaces its DOM; keep keyboard focus on "the same" control.
function withFocusKept(fn: () => void) {
  const active = document.activeElement as HTMLElement | null;
  const focusId = active?.dataset?.focusId;
  fn();
  if (focusId) {
    document.querySelector<HTMLElement>(`[data-focus-id="${CSS.escape(focusId)}"]`)?.focus({ preventScroll: true });
  }
}

function rowFor(key: string): HTMLElement | null {
  return document.querySelector<HTMLElement>(`[data-key="${CSS.escape(key)}"]`);
}

// Draws the stored message (if any, and not expired) into whichever row
// currently has this key. Called by the row builders, so it survives re-renders.
function attachRowMsg(row: HTMLElement) {
  row.querySelector(".row-msg")?.remove();
  const m = rowMsgs.get(row.dataset.key ?? "");
  if (!m || m.until <= Date.now()) return;
  const el = document.createElement("div");
  el.className = m.isError ? "row-msg row-msg-error" : "row-msg";
  el.textContent = m.text;
  row.append(el);
}

// The text is spoken once through announce(), not via a role on a node
// that is rebuilt on every refresh (that would re-announce it each time).
function showRowMsg(key: string, text: string, isError: boolean, ms = isError ? 30_000 : 8_000) {
  const m: RowMsg = { text, isError, until: Date.now() + ms };
  rowMsgs.set(key, m);
  const row = rowFor(key);
  if (row) attachRowMsg(row);
  announce(text);
  window.setTimeout(() => {
    if (rowMsgs.get(key) !== m) return;
    rowMsgs.delete(key);
    const r = rowFor(key);
    if (r) attachRowMsg(r);
  }, ms);
}

let actionTimer: number | undefined;
function setAction(text: string, autoClearMs = 0) {
  const el = $("#action-status");
  if (!el) return;
  el.textContent = text;
  el.hidden = text === "";
  window.clearTimeout(actionTimer);
  if (text && autoClearMs > 0) actionTimer = window.setTimeout(() => setAction(""), autoClearMs);
  // The banner is display:none until now, which some screen readers miss.
  if (text) announce(text);
}

// A new line per message: the same sentence twice is still a change, and a second message does not
// replace one that is waiting to be spoken. The region is not atomic, so only the new line is read.
function announce(text: string) {
  const line = document.createElement("div");
  line.textContent = text;
  // An open modal dialog makes everything outside it inert, so its own region speaks (added in setupDialog).
  $("dialog[open] > .sr-status, body:not(:has(dialog[open])) > #sr-status")?.append(line);
  window.setTimeout(() => line.remove(), 10_000);
}

// -------------------------------------------------------------- game rows
function buildRunningDot(running: boolean): HTMLElement {
  const dot = document.createElement("span");
  dot.className = running ? "running-dot running-dot-on" : "running-dot running-dot-off";
  dot.setAttribute("role", "img");
  const label = running ? "Launcher is running" : "Launcher is not running";
  dot.setAttribute("aria-label", label);
  dot.title = label;
  return dot;
}

function buildSubLine(game: Game, result: ProviderResult): HTMLElement | null {
  const parts: Array<string | HTMLElement> = [];

  if (isPending(game)) {
    const total = game.update_bytes_total;
    const done = game.update_bytes_done;
    if (game.status === "updating" && total != null && done != null) {
      const pct = total > 0 ? Math.min(100, Math.floor((done / total) * 100)) : 0;
      const wrap = document.createElement("span");
      wrap.className = "sub-progress";
      const bar = document.createElement("progress");
      bar.max = total;
      bar.value = Math.min(done, total);
      bar.setAttribute("aria-label", `Download progress for ${game.name}`);
      wrap.append(bar, ` ${formatSize(done)} of ${formatSize(total)} (${pct}%)`);
      parts.push(wrap);
    } else if (total != null) {
      parts.push(`${formatSize(total)} to download`);
    }
    if (game.update_scheduled != null && formatDateTime(game.update_scheduled)) {
      const s = document.createElement("span");
      const past = game.update_scheduled * 1000 < Date.now();
      s.textContent = `${past ? "Was scheduled for" : "Scheduled"} ${formatDateTime(game.update_scheduled)}`;
      s.title = past ? "The time the launcher had planned for this update has passed" : "When the launcher plans to start this update";
      parts.push(s);
    }
    if (game.status === "update_available" && !result.can_update) {
      parts.push("Start this update from the launcher itself");
    }
  }
  if (game.installed_build) parts.push(`Build ${game.installed_build}`);
  // 0 = no date (it would show as 1970).
  if (game.last_updated && formatDate(game.last_updated)) parts.push(`Updated ${formatDate(game.last_updated)}`);
  if (game.last_played != null && formatDate(game.last_played)) parts.push(`Last played ${formatDate(game.last_played)}`);
  if (game.install_date) parts.push(`Installed ${formatInstallDate(game.install_date)}`);
  if (game.play_time_minutes != null) {
    const pt = document.createElement("span");
    pt.textContent = playTimeText(game.play_time_minutes);
    pt.title = PLAY_TIME_TIP;
    parts.push(pt);
  }
  if (game.workshop_pending != null && game.workshop_pending > 0) {
    const ws = document.createElement("span");
    ws.textContent = `${plural(game.workshop_pending, "Workshop item")} not on the latest version`;
    ws.title = WORKSHOP_TIP;
    parts.push(ws);
  }

  if (parts.length === 0) return null;
  const line = document.createElement("div");
  line.className = "row-sub";
  parts.forEach((p, i) => {
    if (i > 0) line.append(" · ");
    line.append(p);
  });
  return line;
}

// Message after a successful trigger_update: says only what was really done.
function updateSentText(game: Game, launcherName: string): string {
  switch (updateKind(game.launcher)) {
    case "request":
      return `Asked ${launcherName} to verify "${game.name}". What it downloads is up to ${launcherName}.`;
    case "page":
      return `Opened "${game.name}" in ${launcherName}. Start the update there.`;
    default:
      return `Opened ${launcherName}. Update "${game.name}" there.`;
  }
}

// Focus the first of these that exists after a re-render, else the lane header.
function focusAfterRender(launcher: string, focusIds: string[]) {
  for (const id of focusIds) {
    const el = document.querySelector<HTMLElement>(`[data-focus-id="${CSS.escape(id)}"]`);
    if (el && el.offsetParent !== null) {
      el.focus({ preventScroll: false });
      return;
    }
  }
  document.querySelector<HTMLElement>(`[data-focus-id="${CSS.escape(`lane:${launcher}`)}"]`)?.focus();
}

function rowButtonsFocusIds(key: string): string[] {
  return ["update", "ignore", "restore", "launch"].map((p) => `${p}:${key}`);
}

// trigger_update / launch_game with a time limit, so a call that never settles
// (e.g. behind an unanswered UAC prompt) can't keep a button or Update all stuck.
function invokeAction(cmd: "trigger_update" | "launch_game", launcher: string, gameId: string): Promise<unknown> {
  return withTimeout(invoke(cmd, { launcher, gameId }), ACTION_TIMEOUT_MS).catch((err) => {
    throw err instanceof Error && err.message.startsWith("timed out")
      ? `no answer after ${ACTION_TIMEOUT_MS / 1000} s (the launcher may still act on it)`
      : err;
  });
}

// `stale` = this lane's latest check failed and these are the last good read's
// games: no Update / Ignore on data that may be out of date.
function buildGameRow(game: Game, result: ProviderResult, isIgnored = false, stale = false): HTMLElement {
  const row = document.createElement("div");
  row.className = isIgnored ? "game-row game-row-ignored" : "game-row";
  row.setAttribute("role", "listitem");
  const key = gameKey(game);
  row.dataset.key = key;
  // j/k / arrow-key stop (not in the Tab order: the buttons are).
  row.tabIndex = -1;
  row.dataset.focusId = `row:${key}`;
  row.dataset.name = `${game.name} ${launcherLabel(game.launcher, result.name)}`.toLowerCase();
  // Ignored rows match only the "All" chip: they are out of the counts on purpose.
  row.dataset.status = isIgnored ? "ignored" : game.status;
  const launcherName = launcherLabel(game.launcher, result.name);

  const status = document.createElement("span");
  status.className = `status status-${game.status}`;
  status.textContent = STATUS_LABEL[game.status];
  if (game.status_reason) status.title = game.status_reason;
  else if (game.status === "unknown") status.title = UNKNOWN_TIP;

  const nameWrap = document.createElement("span");
  nameWrap.className = "game-name";
  const name = document.createElement("span");
  name.className = "game-name-text";
  name.textContent = game.name;
  name.title = game.name;
  nameWrap.append(buildGameIcon(game), name);
  if (isIgnored) {
    const tag = document.createElement("span");
    tag.className = "tag";
    tag.textContent = "Ignored";
    tag.title = "Left out of the counts, notifications and Update all";
    nameWrap.append(tag);
  }
  if (game.size_bytes != null) {
    const size = document.createElement("span");
    size.className = "game-size";
    const approx = APPROX_SIZE_LAUNCHERS.has(game.launcher);
    size.textContent = `${approx ? "approx. " : ""}${formatSize(game.size_bytes)}`;
    if (approx) size.title = "Approximate: the installer's own size estimate";
    nameWrap.append(size);
  }

  const actions = document.createElement("span");
  actions.className = "row-actions";

  // Only "update_available" gets the amber Update button — amber means
  // actionable, and re-triggering an update that is already running is not.
  if (!isIgnored && !stale && game.status === "update_available" && result.can_update) {
    const btn = document.createElement("button");
    btn.className = "btn-update";
    const request = updateKind(game.launcher) === "request";
    // Only Steam takes a per-game request; elsewhere the button only opens the launcher, and says so.
    btn.textContent = request ? "Update" : "Open launcher";
    btn.dataset.focusId = `update:${key}`;
    // The title is not spoken when aria-label is set, so the name says what the click really does.
    // It starts with the visible label (WCAG 2.5.3), so voice control can match it.
    btn.setAttribute(
      "aria-label",
      request ? `Update ${game.name}: asks ${launcherName} to verify it` : `Open launcher to update ${game.name}: opens ${launcherName}`,
    );
    btn.title = request ? `Ask ${launcherName} to verify this game` : `Open ${launcherName} to update it there`;
    btn.onclick = () => {
      btn.disabled = true;
      invokeAction("trigger_update", game.launcher, game.id)
        .then(() => {
          showRowMsg(key, updateSentText(game, launcherName), false, 15_000);
          // Re-read a little later so the row shows what the launcher now reports.
          window.setTimeout(() => void loadGames(), 5000);
        })
        .catch((err) => showRowMsg(key, `Update failed: ${err}`, true))
        .finally(() => {
          btn.disabled = false;
        });
    };
    actions.append(btn);
  }

  if (!isIgnored && !stale && game.status === "update_available") {
    const ign = document.createElement("button");
    ign.className = "btn-quiet";
    ign.textContent = "Ignore";
    ign.dataset.focusId = `ignore:${key}`;
    ign.setAttribute("aria-label", `Ignore this update of ${game.name}`);
    ign.title = "Leave this update out of the counts, notifications and Update all. It ends when the game is next seen up to date or on a new build.";
    ign.onclick = () => {
      // Keyboard focus goes to the neighbouring row, not to <body>.
      const isRow = (el: Element | null): el is HTMLElement => !!el?.classList.contains("game-row");
      const sib = isRow(row.nextElementSibling) ? row.nextElementSibling : isRow(row.previousElementSibling) ? row.previousElementSibling : null;
      const sibKey = sib?.dataset.key ?? "";
      ignored.set(key, { label: `${game.name} (${launcherName})`, build: game.installed_build });
      saveIgnored();
      setAction(`Ignoring this update of "${game.name}". It stays listed with the lane's other games; Restore it there or in Settings.`, 8000);
      refreshLaneUi(game.launcher);
      focusAfterRender(game.launcher, sibKey ? rowButtonsFocusIds(sibKey) : []);
    };
    actions.append(ign);
  }

  if (isIgnored) {
    const rst = document.createElement("button");
    rst.className = "btn-quiet";
    rst.textContent = "Restore";
    rst.dataset.focusId = `restore:${key}`;
    rst.setAttribute("aria-label", `Restore ${game.name}: stop ignoring its update`);
    rst.onclick = () => {
      ignored.delete(key);
      saveIgnored();
      refreshLaneUi(game.launcher);
      focusAfterRender(game.launcher, rowButtonsFocusIds(key));
    };
    actions.append(rst);
  }

  if (result.can_launch) {
    const launchBtn = document.createElement("button");
    launchBtn.className = "btn-launch";
    launchBtn.textContent = "Launch";
    launchBtn.dataset.focusId = `launch:${key}`;
    launchBtn.setAttribute("aria-label", `Launch ${game.name}`);
    launchBtn.onclick = () => {
      launchBtn.disabled = true;
      invokeAction("launch_game", game.launcher, game.id)
        .catch((err) => showRowMsg(key, `Launch failed: ${err}`, true))
        .finally(() => {
          launchBtn.disabled = false;
        });
    };
    actions.append(launchBtn);
  }

  row.append(status, nameWrap, actions);
  const sub = buildSubLine(game, result);
  if (sub) row.append(sub);
  if (game.status_reason) {
    // Visible, not only a tooltip; clamped to two lines by CSS, full text in the title.
    const why = document.createElement("div");
    why.className = "row-reason";
    why.textContent = game.status === "unknown" ? `Why unknown: ${game.status_reason}` : `Note: ${game.status_reason}`;
    why.title = game.status_reason;
    row.append(why);
  }
  attachRowMsg(row);
  return row;
}

// ------------------------------------------------------------------ lanes
function buildChevron(): HTMLElement {
  const c = document.createElement("span");
  c.className = "chevron";
  c.setAttribute("aria-hidden", "true");
  return c;
}

// Text for a lane's "data from" marker; patched in place (renderLaneTimes) so a
// refresh that read the same data does not need to rebuild the lane.
function laneTimeText(state: LaneState): { text: string; title: string } {
  if (state.kind === "ok") return { text: `data from ${formatTime(state.checkedAt)}`, title: `Read ${relTime(state.checkedAt)}` };
  if (state.kind === "error" && state.last)
    return {
      text: `check failed ${formatTime(state.failedAt)} · data from ${formatTime(state.last.checkedAt)}`,
      title: "The latest check failed; the list below is from the last check that worked",
    };
  return { text: "", title: "" };
}

function renderLaneTimes() {
  document.querySelectorAll<HTMLElement>(".lane-time").forEach((el) => {
    const s = lanes.get(el.dataset.launcher ?? "");
    if (!s) return;
    const t = laneTimeText(s);
    if (el.textContent !== t.text) el.textContent = t.text;
    el.title = t.title;
  });
}

function buildLauncherSection(launcher: string, result: ProviderResult, staleErr?: Extract<LaneState, { kind: "error" }>): HTMLElement {
  const stale = !!staleErr;
  const visible = visibleGamesOf(result);
  const ignoredGames = result.games.filter((g) => ignored.has(gameKey(g))).sort(bySort);
  const ignoredCount = ignoredGames.length;
  const needsUpdate = visible.filter(isPending).sort(bySort);
  const rest = visible.filter((g) => !isPending(g)).sort(bySort);
  const counts = countPending(visible);
  const pendingTotal = counts.available + counts.updating;
  const label = launcherLabel(launcher, result.name);

  const section = document.createElement("details");
  section.className = stale ? "launcher-section lane-stale" : "launcher-section";
  section.dataset.launcher = launcher;
  // Default-open: lanes with updates, and a lane whose check failed (its banner says why).
  section.dataset.pending = String(stale ? 1 : pendingTotal);
  section.open = openState.get(launcher) ?? (stale || pendingTotal > 0);

  const summary = document.createElement("summary");
  summary.dataset.focusId = `lane:${launcher}`;
  summary.append(buildChevron(), buildLauncherIcon(launcher), buildRunningDot(result.running));
  // The click fires before the browser toggles `open`, so the new value is the
  // opposite. While a filter is active the open state is the filter's, not a choice.
  summary.addEventListener("click", () => {
    if (!isFiltering()) openState.set(launcher, !section.open);
  });

  // A heading, so screen-reader users can jump launcher to launcher.
  const title = document.createElement("h2");
  title.className = "lane-title";
  title.textContent = label;
  summary.appendChild(title);

  if (stale) {
    const badge = document.createElement("span");
    badge.className = "lane-badge lane-badge-failed";
    badge.textContent = "Check failed";
    summary.appendChild(badge);
  } else if (pendingTotal > 0) {
    const badge = document.createElement("span");
    badge.className = "lane-badge";
    badge.textContent = pendingLabel(counts);
    summary.appendChild(badge);
  }

  const sized = visible.filter((g) => g.size_bytes != null);
  const totalBytes = sized.reduce((sum, g) => sum + (g.size_bytes ?? 0), 0);
  const meta = document.createElement("span");
  meta.className = "lane-meta";
  let metaText = plural(visible.length, "game");
  if (sized.length > 0) {
    metaText += ` · ${formatSize(totalBytes)}`;
    if (sized.length < visible.length) {
      metaText += ` (size known for ${sized.length} of ${visible.length})`;
      meta.title = "Only games with a known size are summed";
    }
  }
  if (ignoredCount > 0) metaText += ` · ${ignoredCount} ignored`;
  meta.textContent = metaText;
  const time = document.createElement("span");
  time.className = "lane-time";
  time.dataset.launcher = launcher;
  summary.append(meta, time);
  section.appendChild(summary);

  // role="list" only on containers whose direct children are the rows.
  const body = document.createElement("div");
  body.className = "launcher-body";

  if (staleErr) {
    const banner = document.createElement("div");
    banner.className = "lane-banner";
    const text = document.createElement("span");
    text.className = "error-text";
    text.textContent = `Check failed: ${staleErr.message}. Showing the list from the last check that worked; statuses may be out of date and are left out of the counts and Update all.`;
    banner.append(text, buildRetryButton(launcher, staleErr));
    body.appendChild(banner);
  }

  if (result.notice) {
    const notice = document.createElement("div");
    notice.className = "lane-banner muted";
    notice.textContent = result.notice;
    body.appendChild(notice);
  }

  if (needsUpdate.length > 0) {
    const pendingList = document.createElement("div");
    pendingList.className = "pending-list";
    pendingList.setAttribute("role", "list");
    pendingList.setAttribute("aria-label", `${label}: needs update`);
    needsUpdate.forEach((g) => pendingList.appendChild(buildGameRow(g, result, false, stale)));
    body.appendChild(pendingList);
  }

  if (rest.length + ignoredCount > 0) {
    const restSection = document.createElement("details");
    restSection.className = "rest-section";
    restSection.dataset.defaultOpen = needsUpdate.length === 0 ? "1" : "0";
    restSection.dataset.launcher = launcher;
    restSection.open = restOpenState.get(launcher) ?? needsUpdate.length === 0;
    const restSummary = document.createElement("summary");
    restSummary.dataset.focusId = `rest:${launcher}`;
    restSummary.addEventListener("click", () => {
      if (!isFiltering()) restOpenState.set(launcher, !restSection.open);
    });
    const upToDate = rest.filter((g) => g.status === "up_to_date").length;
    const unknown = rest.length - upToDate;
    const bits: string[] = [];
    if (upToDate > 0) bits.push(`${upToDate} up to date`);
    if (unknown > 0) bits.push(`${unknown} unknown`);
    if (ignoredCount > 0) bits.push(`${ignoredCount} ignored`);
    restSummary.append(buildChevron(), bits.join(" · "));
    restSection.appendChild(restSummary);
    const restBody = document.createElement("div");
    restBody.setAttribute("role", "list");
    restBody.setAttribute("aria-label", `${label}: other games`);
    rest.forEach((g) => restBody.appendChild(buildGameRow(g, result, false, stale)));
    ignoredGames.forEach((g) => restBody.appendChild(buildGameRow(g, result, true, stale)));
    restSection.appendChild(restBody);
    body.appendChild(restSection);
  }

  section.appendChild(body);
  return section;
}

function buildLoadingPlaceholder(launcher: string): HTMLElement {
  const el = document.createElement("div");
  el.className = "launcher-loading muted";
  el.dataset.launcher = launcher;
  el.textContent = `${launcherLabel(launcher)} — loading…`;
  return el;
}

function buildErrorRow(launcher: string, state: Extract<LaneState, { kind: "error" }>): HTMLElement {
  const el = document.createElement("div");
  el.className = "launcher-error";
  el.dataset.launcher = launcher;
  const glyph = document.createElement("span");
  glyph.className = "state-glyph";
  glyph.setAttribute("aria-hidden", "true");
  glyph.textContent = "!";
  const text = document.createElement("span");
  text.className = "error-text";
  text.textContent = `${launcherLabel(launcher, state.name)} — check failed at ${formatTime(state.failedAt)}: ${state.message}`;
  el.append(glyph, text, buildRetryButton(launcher, state));
  return el;
}

function buildRetryButton(launcher: string, state: Extract<LaneState, { kind: "error" }>): HTMLButtonElement {
  const retry = document.createElement("button");
  retry.textContent = state.retrying ? "Retrying…" : "Retry";
  retry.disabled = state.retrying;
  retry.dataset.focusId = `retry:${launcher}`;
  retry.setAttribute("aria-label", `Retry ${launcherLabel(launcher, state.name)}`);
  retry.onclick = () => void retryLane(launcher);
  return retry;
}

function buildConnectedRow(result: ProviderResult): HTMLElement {
  const row = document.createElement("div");
  row.className = "connected-row";
  row.setAttribute("role", "listitem");
  row.dataset.launcher = result.id;
  const key = `${result.id}:`;
  row.dataset.key = key;
  const name = document.createElement("span");
  const note = document.createElement("span");
  note.className = "muted connected-note";
  note.textContent = DETECT_ONLY.has(result.id)
    ? "detected; LaunchPilot can't read this launcher's game list"
    : "no installed games found";
  name.append(buildLauncherIcon(result.id), buildRunningDot(result.running), launcherLabel(result.id, result.name), note);
  const btn = document.createElement("button");
  btn.textContent = "Open";
  btn.dataset.focusId = `open:${result.id}`;
  btn.setAttribute("aria-label", `Open ${launcherLabel(result.id, result.name)}`);
  btn.onclick = () => {
    btn.disabled = true;
    invokeAction("trigger_update", result.id, "")
      .catch((err) => showRowMsg(key, `Open failed: ${err}`, true))
      .finally(() => {
        btn.disabled = false;
      });
  };
  row.append(name, btn);
  attachRowMsg(row);
  return row;
}

// Launchers that are installed but expose no game list.
function renderConnected() {
  const list = $("#game-list");
  if (!list) return;
  list.querySelector(".connected-only")?.remove();
  const results: ProviderResult[] = [];
  for (const id of launcherIds) {
    const s = lanes.get(id);
    if (s?.kind === "ok" && s.result.games.length === 0) results.push(s.result);
  }
  if (results.length === 0) return;
  const section = document.createElement("div");
  section.className = "connected-only";
  const heading = document.createElement("p");
  heading.className = "muted";
  heading.textContent = "Installed, no games listed:";
  const wrap = document.createElement("div");
  wrap.setAttribute("role", "list");
  results.forEach((r) => wrap.appendChild(buildConnectedRow(r)));
  section.append(heading, wrap);
  list.appendChild(section);
}

function laneElement(id: string, state: LaneState): HTMLElement | null {
  switch (state.kind) {
    case "loading":
      return buildLoadingPlaceholder(id);
    case "error":
      return state.last && state.last.result.games.length > 0
        ? buildLauncherSection(id, state.last.result, state)
        : buildErrorRow(id, state);
    case "ok":
      return state.result.games.length > 0 ? buildLauncherSection(id, state.result) : null;
    default:
      return null;
  }
}

// User's order (Settings) of launcher ids; ids not in it follow in backend order.
function userLaneOrder(): string[] {
  try {
    const v: unknown = JSON.parse(store.get(LANE_ORDER_KEY) ?? "[]");
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

function urgentFirst(): boolean {
  return store.get(URGENT_FIRST_KEY) !== "0";
}

// Default: lanes with updates, then failed checks, then the rest (see orderLanes).
function sortedLaneIds(): string[] {
  const rank = (id: string): number => {
    const s = lanes.get(id);
    if (s?.kind === "ok" && visibleGamesOf(s.result).some(isPending)) return 0;
    if (s?.kind === "error") return 1;
    return 2;
  };
  return orderLanes(launcherIds, rank, userLaneOrder(), urgentFirst());
}

// M1: lanes re-order on every pass. Only while the user is mid-interaction in
// the list (pointer or key input there in the last second) is the move put
// off, and then it runs as soon as that second has passed.
const REORDER_QUIET_MS = 1000;
let lastListInput = 0;
let reorderTimer: number | undefined;
// R4 L1: a pointer over the list also holds lanes and rows still, also while it rests (reading before a click),
// for up to POINTER_HOLD_MS after it last moved (a bound, so a pointer left over the window does not freeze it).
const POINTER_HOLD_MS = 15_000;
let lastListPointer = 0;

// Milliseconds the list must stay still for; <= 0 = it may move now.
function listHoldMs(): number {
  const pointed = $("#game-list")?.matches(":hover") ? lastListPointer + POINTER_HOLD_MS : 0;
  return Math.max(lastListInput + REORDER_QUIET_MS, pointed) - Date.now();
}

function reorderList() {
  const list = $("#game-list");
  if (!list) return;
  const wait = listHoldMs();
  if (wait > 0) {
    window.clearTimeout(reorderTimer);
    reorderTimer = window.setTimeout(reorderList, wait + 20);
    return;
  }
  const want = sortedLaneIds()
    .map((id) => laneEls.get(id))
    .filter((el): el is HTMLElement => !!el);
  // moveBefore (Chromium 133+) keeps focus; elsewhere withFocusKept restores it.
  type MoveList = HTMLElement & { moveBefore?: (n: Node, ref: Node | null) => void };
  const l = list as MoveList;
  const move = (el: Node, ref: Node | null) => (l.moveBefore ? l.moveBefore(el, ref) : list.insertBefore(el, ref));
  withFocusKept(() => {
    want.forEach((el, i) => {
      if (list.children[i] !== el) move(el, list.children[i] ?? null);
    });
    const connected = list.querySelector(".connected-only");
    if (connected && list.lastElementChild !== connected) move(connected, null);
  });
}

// M5: what a lane's DOM depends on. Same signature = the lane is not rebuilt
// (a timer refresh usually reads identical data). Times are patched separately.
const laneSigs = new Map<string, string>();
function laneSig(state: LaneState): string {
  const read = state.kind === "ok" ? state.result : state.kind === "error" ? state.last?.result : undefined;
  const now = Date.now();
  return JSON.stringify([
    state.kind,
    state.kind === "error" ? [state.message, state.retrying, state.last ? 0 : state.failedAt] : 0,
    read ?? null,
    read ? read.games.filter((g) => ignored.has(gameKey(g))).map(gameKey) : 0,
    read ? read.games.map((g) => (g.update_scheduled ?? Infinity) * 1000 < now) : 0,
    sortMode,
  ]);
}

// Replaces one lane's DOM in place (no full wipe), keeping everything else untouched.
// Returns false when nothing had to change.
function renderLane(id: string): boolean {
  const list = $("#game-list");
  if (!list) return false;
  list.querySelector("#initial-loading")?.remove();
  const state = lanes.get(id);
  const old = laneEls.get(id);
  const sig = state ? laneSig(state) : "";
  if (old?.isConnected && laneSigs.get(id) === sig) return false;
  laneSigs.set(id, sig);
  const next = state ? laneElement(id, state) : null;
  if (next) {
    if (old && old.isConnected) old.replaceWith(next);
    else list.appendChild(next);
    laneEls.set(id, next);
  } else {
    old?.remove();
    laneEls.delete(id);
  }
  return true;
}

// `hold`: a refresh result, which waits while the pointer is over the list (R4 L1) so rows do not move under
// it; a lane changed by the user's own action (retry) is drawn at once.
function setLane(id: string, state: LaneState, hold = false) {
  const prev = lanes.get(id);
  if (state.kind === "error" && !state.last) {
    // Keep the last good list on screen (marked as old) instead of dropping it.
    const last = prev?.kind === "ok" ? { result: prev.result, checkedAt: prev.checkedAt } : prev?.kind === "error" ? prev.last : undefined;
    if (last) state = { ...state, last };
  }
  // Speak a failed check once, not on every refresh that still fails.
  if (state.kind === "error" && !state.retrying && !(prev?.kind === "error" && prev.message === state.message)) {
    announce(`${launcherLabel(id, state.name)}: check failed: ${state.message}`);
  }
  lanes.set(id, state);
  window.clearTimeout(laneTimers.get(id));
  laneTimers.delete(id);
  if (hold && prev && prev.kind !== "loading") paintLaneWhenStill(id);
  else paintLane(id);
}

const laneTimers = new Map<string, number>();
function paintLaneWhenStill(id: string) {
  const wait = listHoldMs();
  if (wait <= 0) return paintLane(id);
  laneTimers.set(
    id,
    window.setTimeout(() => {
      laneTimers.delete(id);
      paintLaneWhenStill(id);
    }, wait + 20),
  );
}

function paintLane(id: string) {
  let changed = false;
  withFocusKept(() => {
    changed = renderLane(id);
    if (changed) renderConnected();
  });
  renderLaneTimes();
  if (changed) scheduleUi();
}

// Coalesces the list-wide work (stats, filters, order) of several lanes that
// settle close together into one pass. A timer, not rAF: rAF does not run while
// the window is hidden in the tray.
let uiTimer: number | undefined;
function scheduleUi() {
  if (uiTimer !== undefined) return;
  uiTimer = window.setTimeout(() => {
    uiTimer = undefined;
    updateStats();
    applyFilters();
    reorderList();
  }, 0);
}

function rebuildAll() {
  const container = $("#container");
  const top = container?.scrollTop ?? 0;
  withFocusKept(() => {
    for (const id of launcherIds) renderLane(id);
    renderConnected();
  });
  renderLaneTimes();
  reorderList();
  if (container) container.scrollTop = top;
  updateStats();
  applyFilters();
  renderNotDetected();
}

// One lane changed (Ignore / Restore): re-render only that lane.
function refreshLaneUi(launcher: string) {
  withFocusKept(() => renderLane(launcher));
  renderLaneTimes();
  updateStats();
  applyFilters();
  reorderList();
  renderIgnoredList();
  void announcePending();
}

// ------------------------------------------------------------------ stats
function updateStats() {
  const statsEl = $("#stats");
  const updateAllBtn = $<HTMLButtonElement>("#update-all-btn");
  if (!statsEl) return;

  const visible = allVisibleGames();
  const ignoredCount = allGames().length - visible.length;
  const counts = countPending(visible);
  const label = pendingLabel(counts);
  // Only the part that needs attention is amber.
  const pend = document.createElement("span");
  pend.textContent = label || "no updates";
  pend.classList.toggle("stats-pending", counts.available > 0);
  statsEl.replaceChildren(`${plural(visible.length, "game")} · `, pend, ignoredCount > 0 ? ` · ${ignoredCount} ignored` : "");
  statsEl.title = statsEl.textContent ?? "";

  if (updateAllBtn && !updateAllRunning) {
    const n = updatableGames().length;
    // Hiding the focused button would drop focus to <body>: hand it to Refresh first.
    if (n === 0 && document.activeElement === updateAllBtn) $("#refresh-btn")?.focus();
    updateAllBtn.hidden = n === 0;
    updateAllBtn.textContent = `Update all (${n})`;
    updateAllBtn.setAttribute("aria-label", `Update all, ${plural(n, "game")}`);
  }
  syncBusyButtons();
}

// Update all and installing LaunchPilot's own update exclude each other.
function syncBusyButtons() {
  const updateAllBtn = $<HTMLButtonElement>("#update-all-btn");
  const installBtn = $<HTMLButtonElement>("#update-install-btn");
  if (updateAllBtn) {
    updateAllBtn.disabled = updateAllRunning || installing;
    updateAllBtn.title = installing ? "Wait until LaunchPilot's own update has installed" : "";
  }
  if (installBtn) {
    installBtn.disabled = installing || updateAllRunning;
    installBtn.title = updateAllRunning ? "Wait for Update all to finish" : "";
  }
}

function setLastChecked(text: string, title = "") {
  const el = $("#last-checked");
  if (!el) return;
  el.textContent = text;
  el.title = title;
}

// Relative ("5 minutes ago", kept current by a 1-minute timer), exact time in
// the tooltip, and which launchers' latest check failed: old data is never shown as fresh.
function renderLastChecked() {
  if (loadingNow || !lastCheckedAt) return;
  const failed = launcherIds.filter((id) => lanes.get(id)?.kind === "error").map((id) => launcherLabel(id));
  setLastChecked(
    `Last checked ${relTime(lastCheckedAt.getTime())}${failed.length ? ` · check failed: ${failed.join(", ")}` : ""}`,
    `Last check finished ${lastCheckedAt.toLocaleString()}`,
  );
  renderLaneTimes();
}

function renderNotDetected() {
  const det = $("#not-detected");
  const summary = $("#not-detected-summary");
  const list = $("#not-detected-list");
  if (!det || !summary || !list) return;
  const names = launcherIds.filter((id) => lanes.get(id)?.kind === "absent").map((id) => launcherLabel(id));
  // Hidden only until the first pass has an answer, not during every refresh.
  det.hidden = !firstPassDone || names.length === 0;
  summary.replaceChildren(buildChevron(), `Not found on this PC (${names.length})`);
  list.textContent = `${names.join(", ")}. LaunchPilot looked for these launchers and found no install.`;
}

// ---------------------------------------------------------------- loading
// The backend call keeps running if it hangs; its late answer is just dropped.
function withTimeout<T>(p: Promise<T>, ms: number): Promise<T> {
  let timer: number | undefined;
  return Promise.race([
    p,
    new Promise<never>((_, reject) => {
      timer = window.setTimeout(() => reject(new Error(`timed out after ${Math.round(ms / 1000)} s`)), ms);
    }),
  ]).finally(() => window.clearTimeout(timer));
}

async function fetchLauncher(id: string): Promise<LaneState> {
  try {
    const result = await withTimeout(invoke<ProviderResult | null>("provider_data", { launcher: id }), PROVIDER_TIMEOUT_MS);
    if (!result) return { kind: "absent" };
    // A failed read is not "no games": say so.
    if (result.error) return { kind: "error", name: result.name, message: result.error, retrying: false, failedAt: Date.now() };
    return { kind: "ok", result, checkedAt: Date.now() };
  } catch (err) {
    return {
      kind: "error",
      name: launcherLabel(id),
      message: err instanceof Error ? err.message : String(err),
      retrying: false,
      failedAt: Date.now(),
    };
  }
}

async function retryLane(id: string) {
  // A running pass re-reads this lane anyway.
  if (loadingNow) return;
  const gen = loadRequestId;
  const cur = lanes.get(id);
  if (cur?.kind === "error") setLane(id, { ...cur, retrying: true });
  const next = await fetchLauncher(id);
  // A refresh started meanwhile: its newer result wins.
  if (gen !== loadRequestId) return;
  setLane(id, next);
  finishPass(true);
}

// The list is marked busy only for the first load: some screen readers skip
// an aria-busy region, and later passes keep valid rows on screen throughout.
function setBusy(busy: boolean) {
  if (!busy || !firstPassDone) $("#game-list")?.setAttribute("aria-busy", String(busy));
  $("#refresh-btn")?.setAttribute("aria-busy", String(busy));
}

// ------------------------------------------------------------ what changed
function takeSnapshot(at: number): StoredSnapshot {
  const ok: string[] = [];
  const games: Snapshot = {};
  for (const [id, s] of lanes) {
    if (s.kind !== "ok") continue;
    ok.push(id);
    for (const g of s.result.games) games[gameKey(g)] = { name: g.name, status: g.status };
  }
  return { at, ok, games };
}

function loadStoredSnapshot(): StoredSnapshot | null {
  try {
    const v = JSON.parse(store.get(LAST_SEEN_KEY) ?? "null") as StoredSnapshot | null;
    return v && typeof v.at === "number" && Array.isArray(v.ok) && v.games && typeof v.games === "object" ? v : null;
  } catch {
    return null;
  }
}

let lastSnapshot: StoredSnapshot | null = null;
let fromEarlierSession = false;

// Compares this completed check with the previous one (or, on the first check,
// the last check of an earlier session) and shows what differs. Returns the text ("" = nothing).
function showChanges(now: number): string {
  if (!lastSnapshot) {
    lastSnapshot = loadStoredSnapshot();
    fromEarlierSession = true;
  }
  const next = takeSnapshot(now);
  const prev = lastSnapshot;
  lastSnapshot = keepFailedLanes(prev, next);
  const earlier = fromEarlierSession;
  fromEarlierSession = false;
  store.set(LAST_SEEN_KEY, JSON.stringify(lastSnapshot));
  if (!prev) return "";
  const text = changesText(
    diffSnapshots(prev.games, next.games, (l) => prev.ok.includes(l) && next.ok.includes(l), (k) => ignored.has(k)),
  );
  if (!text) return "";
  const el = $("#changes");
  const msg = $("#changes-text");
  if (el && msg) {
    msg.textContent = earlier
      ? `Since LaunchPilot's last check in an earlier session (${formatTime(prev.at)}): ${text}.`
      : `Since the previous check (${formatTime(prev.at)}): ${text}.`;
    el.hidden = false;
  }
  return text;
}

// Loads each launcher independently and renders it the moment it resolves.
// Existing lanes stay on screen until their replacement arrives (no wipe).
// Only one pass runs at a time; a request during a pass queues one more.
// `userStarted`: a timer pass speaks to screen readers only when something changed.
async function loadGames(userStarted = false) {
  const list = $("#game-list");
  if (!list) return;

  if (updateAllRunning) {
    // Update all re-reads when it finishes; its result banner stays.
    refreshQueued = true;
    return;
  }
  if (loadingNow) {
    refreshQueued = true;
    return;
  }
  loadingNow = true;
  refreshQueued = false;
  const requestId = ++loadRequestId;
  setBusy(true);
  if (userStarted) announce("Refreshing launchers…");
  const pendingBefore = countPending(allVisibleGames()).available;
  let completed = false;

  try {
    let ids: string[];
    try {
      ids = await withTimeout(invoke<string[]>("launcher_ids"), PROVIDER_TIMEOUT_MS);
      listError = null;
    } catch (err) {
      list.querySelector("#initial-loading")?.remove();
      listError = `Could not list the launchers: ${err instanceof Error ? err.message : err}`;
      if (launcherIds.length > 0) setAction(`${listError}. The list below is from the previous check.`, 60_000);
      else announce(listError);
      // A lane retry that this failed pass superseded must not stay "Retrying…".
      for (const [id, s] of lanes) if (s.kind === "error" && s.retrying) setLane(id, { ...s, retrying: false });
      return;
    }

    launcherIds = ids;
    for (const id of ids) {
      if (!lanes.has(id)) setLane(id, { kind: "loading" });
    }
    updateStats();
    renderNotDetected();

    let settled = 0;
    setLastChecked(`Checking launchers 0/${ids.length}…`);
    await Promise.all(
      ids.map((id) =>
        fetchLauncher(id).then((state) => {
          if (requestId !== loadRequestId) return;
          settled += 1;
          setLane(id, state, true);
          if (settled < ids.length) setLastChecked(`Checking launchers ${settled}/${ids.length}…`);
        }),
      ),
    );
    lastCheckedAt = new Date();
    completed = true;
    firstPassDone = true;
  } finally {
    loadingNow = false;
    setBusy(false);
    finishPass(completed);
    renderLastChecked();
    if (completed) {
      const changed = showChanges(lastCheckedAt!.getTime());
      const c = countPending(allVisibleGames());
      if (userStarted) {
        announce(`Refresh finished. ${plural(allVisibleGames().length, "game")}, ${pendingLabel(c) || "no updates"}.${changed ? ` Changed: ${changed}.` : ""}`);
      } else if (changed || c.available !== pendingBefore) {
        announce(changed ? `Changed: ${changed}.` : `${pendingLabel(c) || "No updates"}.`);
      }
    }
    if (refreshQueued) {
      refreshQueued = false;
      void loadGames();
    }
  }
}

// After all lanes of a pass (or one retry) have settled. `readHappened` =
// new launcher data arrived (not a pass that failed before reading anything).
function finishPass(readHappened = false) {
  // Before the notification diff, so an ended ignore is not hidden from it.
  if (readHappened && pruneIgnored()) {
    rebuildAll();
    renderIgnoredList();
  }
  reorderList();
  renderNotDetected();
  updateStats();
  applyFilters();
  void announcePending();
}

// ------------------------------------------------- tray count + notifications
interface ShellSettings {
  tray: boolean;
  notify: boolean;
  autostart: boolean;
}
let shellSettings: ShellSettings = { tray: false, notify: false, autostart: false };

// launcher id -> keys (`launcher:gameId`) of its games that were update_available
// or updating the last time that launcher was read successfully. A launcher
// absent from the map has never been read OK in this session: its first
// successful read only seeds the map, so starting the app never notifies.
const knownPending = new Map<string, Set<string>>();

// A failed/absent lane keeps its previous baseline (a flaky launcher can't re-notify).
function takeNewUpdates(): string[] {
  const fresh: string[] = [];
  for (const [id, lane] of lanes) {
    if (lane.kind !== "ok") continue;
    const games = lane.result.games.map((g) => ({ key: gameKey(g), name: g.name, status: g.status }));
    const d = diffPending(knownPending.get(id), games, (k) => ignored.has(k));
    knownPending.set(id, d.next);
    fresh.push(...d.fresh);
  }
  return fresh;
}

async function announcePending() {
  // Always run the diff, so the baseline stays current even with notifications off.
  const fresh = takeNewUpdates();
  try {
    // A lane whose check failed still shows its last good list in the window; the tray counts the same games
    // instead of dropping to "no updates" (review R4 L7).
    const stale = [...lanes.values()].flatMap((s) => (s.kind === "error" && s.last ? visibleGamesOf(s.last.result) : []));
    await invoke("set_pending", { count: countPending([...allVisibleGames(), ...stale]).available });
    await sendToasts(fresh);
  } catch {
    /* tray/toast are best-effort; the list in the window is the source of truth */
  }
}

// Quiet hours (off by default): stored like the other interface preferences.
interface QuietHours {
  on: boolean;
  from: string;
  to: string;
}
function getQuietHours(): QuietHours {
  const def: QuietHours = { on: false, from: "22:00", to: "08:00" };
  try {
    const q = JSON.parse(store.get(QUIET_KEY) ?? "null") as Partial<QuietHours> | null;
    if (q && typeof q.from === "string" && typeof q.to === "string" && parseClock(q.from) != null && parseClock(q.to) != null)
      return { on: q.on === true, from: q.from, to: q.to };
  } catch {
    /* corrupt value: defaults */
  }
  return def;
}
function quietNow(): boolean {
  const q = getQuietHours();
  const now = new Date();
  return q.on && inQuietHours(now.getHours() * 60 + now.getMinutes(), parseClock(q.from) ?? 0, parseClock(q.to) ?? 0);
}

// Names found during quiet hours, toasted once they end (if still pending);
// without this the notify-once baseline would swallow them for good.
let heldToasts: string[] = [];

async function sendToasts(fresh: string[]) {
  // A toast over the window you are looking at is noise: only when it is hidden/unfocused.
  // Only skip when the window is both visible and focused: a hidden tray window can still report hasFocus().
  if (!shellSettings.notify || (document.visibilityState === "visible" && document.hasFocus())) {
    heldToasts = [];
    return;
  }
  if (quietNow()) {
    heldToasts = [...new Set([...heldToasts, ...fresh])];
    return;
  }
  const still = new Set(allVisibleGames().filter((g) => g.status === "update_available").map((g) => g.name));
  const names = [...new Set([...heldToasts.filter((n) => still.has(n)), ...fresh])];
  heldToasts = [];
  if (names.length > 0) await invoke("notify_updates", { names });
}

// -------------------------------------------------------------- filtering
// User-driven filter changes only (not refreshes): speak the result once typing pauses.
let filterSayTimer = 0;
function sayFilter() {
  const text = applyFilters();
  window.clearTimeout(filterSayTimer);
  filterSayTimer = window.setTimeout(() => announce(text), 500);
}

function isFiltering(): boolean {
  return ($<HTMLInputElement>("#search")?.value.trim() ?? "") !== "" || statusFilter !== "all";
}

// Returns the sentence to speak if the user just changed the filter (see sayFilter).
function applyFilters(): string {
  const search = $<HTMLInputElement>("#search");
  const query = search?.value.trim().toLowerCase() ?? "";
  const filtering = isFiltering();
  let anyMatch = false;
  let shown = 0;

  const match = (row: HTMLElement): boolean => {
    if (query !== "" && !(row.dataset.name ?? "").includes(query)) return false;
    const st = row.dataset.status;
    if (statusFilter === "all") return true;
    if (statusFilter === "pending") return st === "update_available" || st === "updating";
    return st === statusFilter;
  };
  const matches = (row: HTMLElement): boolean => {
    const m = match(row);
    if (m) shown++;
    return m;
  };

  document.querySelectorAll<HTMLDetailsElement>(".launcher-section").forEach((section) => {
    let sectionHasMatch = false;
    section.querySelectorAll<HTMLElement>(":scope > .launcher-body > .pending-list > .game-row").forEach((row) => {
      const m = matches(row);
      row.hidden = !m;
      if (m) sectionHasMatch = true;
    });
    section.querySelectorAll<HTMLDetailsElement>(".rest-section").forEach((rest) => {
      let restHasMatch = false;
      rest.querySelectorAll<HTMLElement>(".game-row").forEach((row) => {
        const m = matches(row);
        row.hidden = !m;
        if (m) restHasMatch = true;
      });
      if (restHasMatch) sectionHasMatch = true;
      rest.hidden = filtering && !restHasMatch;
      // While filtering, show the matches; when cleared, go back to what the user chose.
      rest.open = filtering ? restHasMatch : (restOpenState.get(rest.dataset.launcher ?? "") ?? rest.dataset.defaultOpen === "1");
    });
    section.hidden = filtering && !sectionHasMatch;
    section.open = filtering ? sectionHasMatch : (openState.get(section.dataset.launcher ?? "") ?? section.dataset.pending !== "0");
    if (sectionHasMatch) anyMatch = true;
  });

  const hasLanes = document.querySelector(".launcher-section") !== null;
  const empty = $("#empty-state");
  if (!empty) return "";
  let text = "";
  let button = "";
  if (listError && launcherIds.length === 0) {
    text = listError;
    button = "Retry";
  } else if (filtering && hasLanes && !anyMatch) {
    text = query !== "" ? `No games match "${search?.value.trim()}".` : "No games with this status.";
  } else if (!loadingNow && launcherIds.length > 0 && ![...lanes.values()].some((s) => s.kind === "ok" || s.kind === "error")) {
    text = `No supported launcher was found on this PC. LaunchPilot looked for: ${launcherIds.map((id) => launcherLabel(id)).join(", ")}.`;
    button = "Look again";
  }
  // Rebuilt only when it changes, so a focused Retry button is not replaced.
  const sig = `${text}|${button}`;
  if (empty.dataset.sig !== sig) {
    empty.dataset.sig = sig;
    empty.replaceChildren(text);
    if (button) {
      const b = document.createElement("button");
      b.textContent = button;
      b.className = "empty-btn";
      b.onclick = () => void loadGames(true);
      empty.append(" ", b);
    }
  }
  empty.hidden = text === "";
  return filterAnnouncement(shown, filtering, text);
}

// ------------------------------------------------------------- Update all
function updatableGames(): Game[] {
  const out: Game[] = [];
  for (const state of lanes.values()) {
    if (state.kind !== "ok" || !state.result.can_update) continue;
    out.push(...visibleGamesOf(state.result).filter((g) => g.status === "update_available"));
  }
  return out;
}

// The exact games shown in the confirm dialog; runUpdateAll sends these, not a fresh list.
let frozenUpdateAll: Game[] | null = null;

function updateSetSig(games: Game[]): string {
  return games
    .map((g) => `${gameKey(g)}|${g.update_bytes_total ?? ""}`)
    .sort()
    .join("\n");
}

function openUpdateAllConfirm(changedNote = "") {
  if (updateAllRunning) return;
  if (installing) {
    setAction("LaunchPilot is installing its own update; Update all is unavailable until it restarts.", 8000);
    return;
  }
  const pending = updatableGames();
  const dlg = $<HTMLDialogElement>("#confirm-panel");
  if (!dlg) return;
  if (pending.length === 0) {
    if (changedNote) setAction("Nothing left to update: the list changed after the dialog opened.", 8000);
    return;
  }
  frozenUpdateAll = pending;

  const byLauncher = new Map<string, number>();
  pending.forEach((g) => byLauncher.set(g.launcher, (byLauncher.get(g.launcher) ?? 0) + 1));
  let requests = 0;
  let opens = 0;
  const list = $("#confirm-list");
  list?.replaceChildren();
  for (const [launcher, n] of byLauncher) {
    const label = launcherLabel(launcher);
    const kind = updateKind(launcher);
    if (kind === "request") requests += n;
    else opens += 1;
    const li = document.createElement("li");
    li.textContent =
      kind === "request"
        ? `${label}: ${plural(n, "game")}. LaunchPilot asks ${label} to verify each one; what it downloads is up to ${label}.`
        : `${label}: ${plural(n, "game")}. LaunchPilot only opens ${label}; you start the ${n === 1 ? "update" : "updates"} there.`;
    list?.append(li);
  }
  const known = pending.filter((g) => g.update_bytes_total != null);
  const total = known.reduce((s, g) => s + (g.update_bytes_total ?? 0), 0);
  const unknown = pending.length - known.length;
  const body = $("#confirm-body");
  const ask: string[] = [];
  if (requests > 0) ask.push(`send ${plural(requests, "request")}`);
  if (opens > 0) ask.push(`open ${plural(opens, "launcher")}`);
  const askText = ask.join(" and ");
  if (body) body.textContent = `${changedNote}${askText.charAt(0).toUpperCase()}${askText.slice(1)} for ${plural(pending.length, "game")}?`;
  const go = $("#confirm-go");
  if (go) go.textContent = requests > 0 && opens > 0 ? "Send and open" : requests > 0 ? "Send requests" : "Open launchers";
  const sizeEl = $("#confirm-size");
  if (sizeEl) {
    if (known.length === 0) sizeEl.textContent = "Download size unknown for all of these games.";
    else
      sizeEl.textContent =
        `Known download size: ${formatSize(total)} (${known.length} of ${pending.length} games)` +
        (unknown > 0 ? `; size unknown for ${plural(unknown, "game")}.` : ".");
  }
  dlg.returnValue = "";
  dlg.showModal();
  void fillConfirmSpace(pending);
}

interface DriveSpace {
  drive: string;
  required_bytes: number;
  unknown_size: number;
  games: number;
  free_bytes: number | null;
}

let confirmSpaceToken = 0;

// Free space on the drive(s) the pending downloads land on. Shown after the
// dialog opens (the check runs on a worker thread); a warning never blocks.
async function fillConfirmSpace(pending: Game[]) {
  const token = ++confirmSpaceToken;
  const list = $("#confirm-space");
  const warn = $("#confirm-warn");
  list?.replaceChildren();
  if (warn) warn.hidden = true;
  let report: { drives: DriveSpace[]; unplaced: number };
  try {
    report = await invoke("update_space", {
      items: pending.map((g) => ({ launcher: g.launcher, game_id: g.id, bytes: g.update_bytes_total })),
    });
  } catch {
    return; // the size line above is still accurate; free space just isn't shown
  }
  if (token !== confirmSpaceToken || !list) return;
  const short: string[] = [];
  for (const d of report.drives) {
    const li = document.createElement("li");
    const need = d.required_bytes > 0 ? `${formatSize(d.required_bytes)} to download` : "download size unknown";
    const extra = d.unknown_size > 0 && d.required_bytes > 0 ? ` (+ ${plural(d.unknown_size, "game")} of unknown size)` : "";
    const free = d.free_bytes != null ? `${formatSize(d.free_bytes)} free on ${d.drive}` : `free space on ${d.drive} unreadable`;
    li.textContent = `${d.drive} ${need}${extra} · ${free}`;
    list.append(li);
    if (d.free_bytes != null && d.free_bytes < d.required_bytes) {
      short.push(`${d.drive} needs at least ${formatSize(d.required_bytes)} but has ${formatSize(d.free_bytes)} free`);
    }
  }
  if (report.unplaced > 0) {
    const li = document.createElement("li");
    li.textContent = `Drive unknown for ${plural(report.unplaced, "game")} (only Steam downloads are placed on a drive).`;
    list.append(li);
  }
  if (warn && short.length > 0) {
    warn.textContent = `Not enough free space: ${short.join("; ")}. You can still continue, but the download may stall.`;
    warn.hidden = false;
  }
}

const RESULT_MS = 120_000; // how long Update all results stay on screen (stated in the banner)

// Taskbar button progress = requests sent so far (not download progress); total 0 clears it.
function setTaskbarProgress(done: number, total: number) {
  invoke("set_taskbar_progress", { done, total }).catch(() => {});
}

// Tray menu "Update all…": the same confirmation as the button, never a silent start.
function updateAllFromTray() {
  if ($<HTMLDialogElement>("#confirm-panel")?.open) return;
  if (updateAllRunning) setAction("Update all is already running.", 5000);
  else if (updatableGames().length === 0) setAction("Nothing to update right now.", 8000);
  else openUpdateAllConfirm();
}

async function runUpdateAll() {
  const btn = $<HTMLButtonElement>("#update-all-btn");
  const frozen = frozenUpdateAll;
  frozenUpdateAll = null;
  if (!frozen || !btn || updateAllRunning) return;
  if (installing) {
    setAction("Nothing was sent: LaunchPilot started installing its own update while the dialog was open.", 8000);
    return;
  }
  // A refresh finished while the dialog was open and changed the list: show it again.
  if (updateSetSig(updatableGames()) !== updateSetSig(frozen)) {
    openUpdateAllConfirm("The list changed after this dialog opened. ");
    return;
  }

  // Per-game calls only where the launcher takes one; an open-only launcher is opened once.
  const steps: Array<{ launcher: string; gameId: string; games: Game[] }> = [];
  for (const g of frozen) {
    if (updateKind(g.launcher) === "request") steps.push({ launcher: g.launcher, gameId: g.id, games: [g] });
    else {
      const s = steps.find((x) => x.launcher === g.launcher && x.gameId === "");
      if (s) s.games.push(g);
      else steps.push({ launcher: g.launcher, gameId: "", games: [g] });
    }
  }

  updateAllRunning = true;
  syncBusyButtons();
  btn.setAttribute("aria-busy", "true");
  btn.removeAttribute("aria-label"); // the visible "Working 1/3…" is the name now; updateStats sets it again
  let requested = 0;
  const opened: string[] = [];
  let failedGames = 0;
  let firstFailure = "";
  for (let i = 0; i < steps.length; i++) {
    const step = steps[i];
    const label = launcherLabel(step.launcher);
    btn.textContent = `Working ${i + 1}/${steps.length}…`;
    setTaskbarProgress(i, steps.length);
    try {
      await invokeAction("trigger_update", step.launcher, step.gameId);
      if (step.gameId) {
        requested += 1;
        showRowMsg(gameKey(step.games[0]), updateSentText(step.games[0], label), false, RESULT_MS);
      } else {
        opened.push(label);
        for (const g of step.games) showRowMsg(gameKey(g), `Opened ${label}. Update "${g.name}" there.`, false, RESULT_MS);
      }
    } catch (err) {
      failedGames += step.games.length;
      if (!firstFailure) firstFailure = `${step.gameId ? step.games[0].name : label}: ${err}`;
      for (const g of step.games) {
        showRowMsg(gameKey(g), step.gameId ? `Update failed: ${err}` : `Could not open ${label}: ${err}`, true, RESULT_MS);
      }
    }
    await new Promise((r) => setTimeout(r, 400));
  }
  setTaskbarProgress(0, 0);
  const parts: string[] = [];
  if (requested > 0) parts.push(`Requests sent for ${plural(requested, "game")}`);
  if (opened.length > 0) parts.push(`opened ${opened.join(", ")}: start those updates there`);
  // The first reason goes in the banner too: the failed row may be collapsed or filtered out.
  if (failedGames > 0)
    parts.push(`${failedGames} failed (${firstFailure}${failedGames > 1 ? "; the other reasons are on their rows" : ""})`);
  const text = parts.join("; ");
  setAction(`${text.charAt(0).toUpperCase()}${text.slice(1)}. Statuses below come from the launchers. (Shown for 2 minutes.)`, RESULT_MS);
  // Give the launchers a moment to write their new state, then re-read it.
  await new Promise((r) => setTimeout(r, 1500));
  updateAllRunning = false;
  syncBusyButtons();
  btn.setAttribute("aria-busy", "false");
  await loadGames();
}

// -------------------------------------------------------------- refresh timer
// Only the values the Settings select offers; anything else is the default.
function getRefreshMinutes(): number {
  const n = Number(store.get(REFRESH_INTERVAL_KEY) ?? DEFAULT_REFRESH_MINUTES);
  return REFRESH_CHOICES.includes(n) ? n : DEFAULT_REFRESH_MINUTES;
}

function applyRefreshInterval() {
  if (refreshTimer) window.clearInterval(refreshTimer);
  const minutes = getRefreshMinutes();
  if (minutes <= 0) return;
  refreshTimer = window.setInterval(() => {
    if (updateAllRunning || loadingNow) return; // never race Update all or a running refresh
    void loadGames();
    void checkForUpdates();
  }, minutes * 60 * 1000);
}

// After sleep/resume or a long time hidden the interval may not have fired:
// on becoming visible or focused, catch up if the last check is older than the interval.
function refreshIfStale() {
  const m = getRefreshMinutes();
  if (m <= 0 || !lastCheckedAt || updateAllRunning || loadingNow) return;
  if (Date.now() - lastCheckedAt.getTime() >= m * 60_000) {
    void loadGames();
    void checkForUpdates();
  }
}

// ------------------------------------------------------------- self-update
let updateInFlight = false; // checking or installing: one at a time
let installing = false; // downloading/installing LaunchPilot itself: blocks Update all
let pendingUpdate: Update | null = null;

function setUpdateBanner(text: string, showInstall: boolean, installDisabled = false) {
  const banner = $("#update-banner");
  const statusEl = $("#update-status");
  const installBtn = $<HTMLButtonElement>("#update-install-btn");
  if (!banner || !statusEl || !installBtn) return;
  statusEl.textContent = text;
  installBtn.hidden = !showInstall;
  installBtn.disabled = installDisabled || updateAllRunning;
  banner.hidden = text === "";
  if (text) announce(text);
}

async function checkForUpdates() {
  // Never while another check/install runs, never during Update all, and
  // once an update is known there is nothing more to check.
  if (updateInFlight || updateAllRunning || pendingUpdate) return;
  updateInFlight = true;
  try {
    const update = await check();
    if (!update) {
      setUpdateBanner("", false);
      return;
    }
    pendingUpdate = update;
    setUpdateBanner(`Update available: v${update.version}.`, true);
  } catch (err) {
    // No retry/backoff: the next scheduled check (or launch) tries again. A
    // quiet, self-clearing line, not a warning that stays for the whole session.
    setUpdateBanner("", false);
    // Never over another message (e.g. an Update all result).
    if ($("#action-status")?.hidden) setAction(`Could not check for a LaunchPilot update (${err}). It is tried again on the next automatic refresh or the next start.`, 15_000);
  } finally {
    updateInFlight = false;
  }
}

// Only ever runs from the user's click on "Install & restart".
async function installUpdate() {
  if (!pendingUpdate || updateInFlight) return;
  if (updateAllRunning) {
    setUpdateBanner(`Update available: v${pendingUpdate.version}. Wait for Update all to finish, then install.`, true);
    return;
  }
  updateInFlight = true;
  installing = true;
  syncBusyButtons();
  const version = pendingUpdate.version;
  setUpdateBanner(`Downloading v${version}…`, true, true);
  let total: number | undefined;
  let received = 0;
  try {
    await pendingUpdate.downloadAndInstall((ev) => {
      if (ev.event === "Started") total = ev.data.contentLength;
      else if (ev.event === "Progress") {
        received += ev.data.chunkLength;
        const pct = total ? ` ${Math.min(100, Math.floor((received / total) * 100))}%` : "";
        setUpdateBanner(`Downloading v${version}…${pct}`, true, true);
      } else if (ev.event === "Finished") setUpdateBanner(`Installing v${version}…`, true, true);
    });
    setUpdateBanner("Update installed. Restarting…", false);
    await relaunch();
  } catch (err) {
    updateInFlight = false;
    installing = false;
    syncBusyButtons();
    setUpdateBanner(`Update to v${version} failed: ${err}`, true);
  }
}

// ----------------------------------------------------------------- report
function buildReport(): string {
  const games = allGames();
  // Names come from launcher manifests: keep them one plain table cell.
  const esc = (s: string) => s.replace(/[\r\n]+/g, " ").replace(/[\\|`*_[\]<>]/g, "\\$&");
  const dash = "—";
  const lines = [
    "# LaunchPilot library report",
    "",
    `Generated ${new Date().toLocaleString()}. ${plural(games.length, "game")}.`,
    "",
    "| Launcher | Game | Status | Size | Build | Last played | Last updated | Play time | Status note |",
    "|---|---|---|---|---|---|---|---|---|",
  ];
  for (const state of lanes.values()) {
    if (state.kind !== "ok") continue;
    for (const g of [...state.result.games].sort(bySort)) {
      const size = g.size_bytes == null ? dash : `${APPROX_SIZE_LAUNCHERS.has(g.launcher) ? "approx. " : ""}${formatSize(g.size_bytes)}`;
      lines.push(
        `| ${esc(launcherLabel(g.launcher, state.result.name))} | ${esc(g.name)} | ${STATUS_LABEL[g.status]}${ignored.has(gameKey(g)) ? " (ignored)" : ""} | ${size} | ${esc(g.installed_build ?? dash)} | ${(g.last_played != null && formatDate(g.last_played)) || dash} | ${(g.last_updated && formatDate(g.last_updated)) || dash} | ${g.play_time_minutes != null ? playTimeText(g.play_time_minutes) : dash} | ${g.status_reason ? esc(g.status_reason) : dash} |`,
      );
    }
  }
  if (games.some((g) => g.play_time_minutes != null)) lines.push("", "Play time is read from Steam's localconfig.vdf; its unit (minutes) is inferred, so it is rounded.");
  const failed = launcherIds.filter((id) => lanes.get(id)?.kind === "error").map((id) => launcherLabel(id));
  if (failed.length) lines.push("", `Not included (latest check failed): ${failed.join(", ")}.`);
  return lines.join("\n") + "\n";
}

async function copyText(text: string): Promise<void> {
  try {
    // The API can reject (no focus / no permission) or, in some WebViews, never settle: don't wait forever.
    await Promise.race([
      navigator.clipboard.writeText(text),
      new Promise<never>((_, reject) => window.setTimeout(() => reject(new Error("clipboard API timed out")), 2000)),
    ]);
    return;
  } catch {
    /* fall through to the textarea route */
  }
  const ta = document.createElement("textarea");
  ta.value = text;
  ta.setAttribute("readonly", "");
  ta.className = "visually-hidden";
  // Inside an open modal dialog everything outside it is inert, so the textarea goes into the dialog (R4 L3).
  const before = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  (document.querySelector("dialog[open]") ?? document.body).appendChild(ta);
  ta.select();
  let ok = false;
  try {
    ok = document.execCommand("copy");
  } finally {
    ta.remove();
    before?.focus();
  }
  if (!ok) throw new Error("the clipboard is not available");
}

async function copyReport() {
  if (allGames().length === 0) {
    setAction("Nothing to copy yet.", 5000);
    return;
  }
  try {
    await copyText(buildReport());
    setAction("Library report copied to the clipboard.", 5000);
  } catch (err) {
    setAction(`Could not copy the report: ${err}`, 10000);
  }
}

// ------------------------------------------------- library export / compare
async function copyLibraryJson(msg: HTMLElement | null) {
  const say = (t: string) => (msg ? (msg.textContent = t) : setAction(t, 6000));
  if (allGames().length === 0) return say("Nothing to copy yet.");
  try {
    await copyText(libraryJson(allGames()));
    say(`Library copied as JSON (${plural(allGames().length, "game")}; names, ids, status and build only, no folder paths).`);
  } catch (err) {
    say(`Could not copy the library: ${err}`);
  }
}

function compareSection(title: string, lines: string[], empty: string): HTMLElement {
  const sec = document.createElement("section");
  sec.className = "settings-section";
  const h = document.createElement("h3");
  h.textContent = `${title} (${lines.length})`;
  sec.append(h);
  if (lines.length === 0) {
    const p = document.createElement("p");
    p.className = "muted settings-note";
    p.textContent = empty;
    sec.append(p);
    return sec;
  }
  const ul = document.createElement("ul");
  ul.className = "confirm-list compare-list";
  for (const t of lines) {
    const li = document.createElement("li");
    li.textContent = t; // pasted text: never parsed as HTML
    ul.append(li);
  }
  sec.append(ul);
  return sec;
}

function runCompare() {
  const input = $<HTMLTextAreaElement>("#compare-input");
  const out = $("#compare-result");
  const state = $("#compare-state");
  if (!input || !out || !state) return;
  out.replaceChildren();
  state.classList.remove("opt-error");
  const parsed = parseLibrary(input.value.trim());
  if ("error" in parsed) {
    state.classList.add("opt-error");
    state.textContent = parsed.error;
    return;
  }
  const here = toLibraryEntries(allGames());
  const c = compareLibraries(here, parsed.games);
  const who = (g: LibraryEntry) => `${g.name} (${launcherLabel(g.launcher)})`;
  state.textContent = `This PC: ${plural(here.length, "game")}. Other PC: ${plural(parsed.games.length, "game")}.`;
  out.append(
    compareSection("Only on this PC", c.onlyHere.map(who), "None."),
    compareSection("Only on the other PC", c.onlyThere.map(who), "None."),
    compareSection(
      "Different build",
      c.builds.map((b) => `${who(b.here)}: ${b.here.build} here, ${b.there.build} there`),
      "None among games that report a build on both PCs.",
    ),
  );
}

// ------------------------------------------------------------- disk usage
// Sizes from the last check plus free space per drive (update_space); nothing is measured on disk here.
let diskToken = 0;

async function openDiskUsage() {
  const dlg = $<HTMLDialogElement>("#disk-panel");
  const launchersUl = $("#disk-launchers");
  const drivesUl = $("#disk-drives");
  if (!dlg || !launchersUl || !drivesUl) return;
  const token = ++diskToken;
  const games = allGames();
  launchersUl.replaceChildren();
  drivesUl.replaceChildren();
  const li = (ul: HTMLElement, text: string) => {
    const el = document.createElement("li");
    el.textContent = text;
    ul.append(el);
  };
  for (const r of sizeByLauncher(games)) {
    const approx = APPROX_SIZE_LAUNCHERS.has(r.launcher) ? "approx. " : "";
    const size = r.sized > 0 ? `${approx}${formatSize(r.bytes)} (${plural(r.sized, "game")})` : "size not reported";
    li(launchersUl, `${launcherLabel(r.launcher)}: ${size}${r.unsized > 0 && r.sized > 0 ? ` + ${plural(r.unsized, "game")} of unknown size` : r.unsized > 0 ? ` for ${plural(r.unsized, "game")}` : ""}`);
  }
  if (games.length === 0) li(launchersUl, "No games read yet.");
  li(drivesUl, "Reading free space…");
  if (!dlg.open) dlg.showModal();
  const steam = games.filter((g) => g.launcher === "steam");
  if (steam.length === 0) {
    drivesUl.replaceChildren();
    li(drivesUl, "No Steam games read.");
    return;
  }
  let report: { drives: DriveSpace[]; unplaced: number };
  try {
    report = await invoke("update_space", { items: steam.map((g) => ({ launcher: g.launcher, game_id: g.id, bytes: g.size_bytes })) });
  } catch (err) {
    if (token !== diskToken) return;
    drivesUl.replaceChildren();
    li(drivesUl, `Could not read the drives: ${err}`);
    return;
  }
  if (token !== diskToken) return;
  drivesUl.replaceChildren();
  for (const d of report.drives) {
    const extra = d.unknown_size > 0 ? ` + ${plural(d.unknown_size, "game")} of unknown size` : "";
    const free = d.free_bytes != null ? `${formatSize(d.free_bytes)} free` : "free space unreadable";
    li(drivesUl, `${d.drive} Steam games ${formatSize(d.required_bytes)} (${plural(d.games, "game")})${extra} · ${free}`);
  }
  if (report.unplaced > 0) li(drivesUl, `Drive unknown for ${plural(report.unplaced, "Steam game")}.`);
}

// -------------------------------------------------------------- leftovers
// find_leftovers walks folders on disk, so it runs only when this dialog opens,
// never on the refresh timer. Report-only: there is no delete command.
const LEFTOVER_KIND: Record<string, { title: string; note: string }> = {
  orphan_folder: {
    title: "Game folders no installed game points to",
    note: "This can be user data or a tool (for example Steam Controller Configs). Check before removing it.",
  },
  orphan_shader_cache: {
    title: "Shader caches without an installed game",
    note: "Steam rebuilds shader caches when a game needs them.",
  },
  stuck_download: {
    title: "Download folders without an installed game",
    note: "Leftovers of a download that no installed game owns.",
  },
};

let leftoversToken = 0;
// Paths of the list on screen, in display order, for "Copy all paths".
let leftoverPaths: string[] = [];

async function openLeftovers() {
  const dlg = $<HTMLDialogElement>("#leftovers-panel");
  const state = $("#leftovers-state");
  const list = $("#leftovers-list");
  const msg = $("#leftovers-msg");
  if (!dlg || !state || !list) return;
  const token = ++leftoversToken;
  list.replaceChildren();
  leftoverPaths = [];
  const copyAll = $("#leftovers-copy-all");
  if (copyAll) copyAll.hidden = true;
  if (msg) msg.textContent = "";
  state.classList.remove("opt-error");
  state.textContent = "Looking through your Steam library folders… this can take a few seconds.";
  dlg.setAttribute("aria-busy", "true");
  if (!dlg.open) dlg.showModal();
  let found: Leftover[];
  try {
    found = await withTimeout(invoke<Leftover[]>("find_leftovers"), 30_000);
  } catch (err) {
    if (token !== leftoversToken) return;
    dlg.removeAttribute("aria-busy");
    state.classList.add("opt-error");
    state.textContent = `Could not look for leftovers: ${err}`;
    return;
  }
  if (token !== leftoversToken) return;
  dlg.removeAttribute("aria-busy");
  if (found.length === 0) {
    state.textContent = "Nothing found. Only Steam libraries on local drives are checked.";
    return;
  }
  const known = found.filter((l) => l.size_bytes != null);
  const unknown = found.length - known.length;
  state.textContent =
    `${plural(found.length, "folder")} found.` +
    (known.length ? ` Known size: ${formatSize(known.reduce((s, l) => s + (l.size_bytes ?? 0), 0))}` : "") +
    (known.length && unknown ? `; size unknown for ${unknown}.` : known.length ? "." : " Size unknown for all of them.");
  const groups = groupLeftovers(found);
  leftoverPaths = groups.flatMap((g) => g.items.map((l) => l.path_display));
  if (copyAll) copyAll.hidden = false;
  for (const g of groups) {
    const kind = LEFTOVER_KIND[g.kind] ?? { title: g.kind, note: "" };
    const sec = document.createElement("section");
    sec.className = "settings-section";
    const h = document.createElement("h3");
    h.textContent = `${launcherLabel(g.launcher)}: ${kind.title} (${g.items.length})`;
    sec.append(h);
    if (kind.note) {
      const p = document.createElement("p");
      p.className = "muted settings-note";
      p.textContent = kind.note;
      sec.append(p);
    }
    const ul = document.createElement("ul");
    ul.className = "leftover-list";
    for (const l of g.items) {
      const li = document.createElement("li");
      const path = document.createElement("code");
      path.className = "leftover-path";
      path.textContent = l.path_display;
      const size = document.createElement("span");
      size.className = "game-size";
      size.textContent = l.size_bytes == null ? "size unknown" : formatSize(l.size_bytes);
      if (l.size_bytes == null) size.title = "Too many files to count within the time limit; no partial sum is shown";
      const btn = document.createElement("button");
      btn.className = "btn-quiet";
      btn.textContent = "Copy path";
      btn.setAttribute("aria-label", `Copy path ${l.path_display}`);
      btn.onclick = () => {
        copyText(l.path_display)
          .then(() => {
            if (msg) msg.textContent = `Copied: ${l.path_display}`;
          })
          .catch((err) => {
            if (msg) msg.textContent = `Could not copy the path: ${err}`;
          });
      };
      li.append(path, size, btn);
      ul.append(li);
    }
    sec.append(ul);
    list.append(sec);
  }
}

// -------------------------------------------------------------- settings UI
function renderIgnoredList() {
  const ul = $("#ignored-list");
  const empty = $("#ignored-empty");
  if (!ul || !empty) return;
  ul.replaceChildren();
  empty.hidden = ignored.size > 0;
  let i = 0;
  for (const [key, { label }] of ignored) {
    const index = i++;
    const li = document.createElement("li");
    const text = document.createElement("span");
    text.textContent = label;
    const btn = document.createElement("button");
    btn.textContent = "Restore";
    btn.setAttribute("aria-label", `Restore ${label}`);
    btn.onclick = () => {
      ignored.delete(key);
      saveIgnored();
      refreshLaneUi(key.slice(0, key.indexOf(":"))); // also re-renders this list
      // Keep focus in the dialog: the next Restore button, else Close.
      const btns = ul.querySelectorAll<HTMLButtonElement>("button");
      (btns[Math.min(index, btns.length - 1)] ?? $("#settings-close"))?.focus();
    };
    li.append(text, btn);
    ul.append(li);
  }
}

function setupDialog(dlg: HTMLDialogElement | null) {
  const region = document.createElement("div");
  region.className = "visually-hidden sr-status";
  region.setAttribute("role", "status");
  region.setAttribute("aria-atomic", "false");
  dlg?.prepend(region); // for announce()
  // The dialog has no padding, so a click whose target is the dialog itself hit
  // the backdrop. Both press and release must be there: selecting text inside and
  // releasing over the backdrop must not close it.
  let downOnBackdrop = false;
  dlg?.addEventListener("mousedown", (e) => {
    downOnBackdrop = e.target === dlg;
  });
  dlg?.addEventListener("click", (e) => {
    if (e.target === dlg && downOnBackdrop) dlg.close();
    downOnBackdrop = false;
  });
}

// Settings: launcher order with Up / Down buttons (persisted; no drag).
function renderLaneOrderList(focusId = "") {
  const ul = $("#lane-order-list");
  if (!ul) return;
  const saved = userLaneOrder();
  const order = [...saved.filter((id) => launcherIds.includes(id)), ...launcherIds.filter((id) => !saved.includes(id))];
  ul.replaceChildren();
  order.forEach((id, i) => {
    const li = document.createElement("li");
    const name = document.createElement("span");
    name.textContent = launcherLabel(id);
    const mk = (dir: -1 | 1) => {
      const b = document.createElement("button");
      b.className = "btn-quiet order-btn";
      b.textContent = dir < 0 ? "Up" : "Down";
      b.dataset.focusId = `order:${id}:${dir}`;
      b.setAttribute("aria-label", `Move ${launcherLabel(id)} ${dir < 0 ? "up" : "down"}`);
      b.disabled = dir < 0 ? i === 0 : i === order.length - 1;
      b.onclick = () => {
        store.set(LANE_ORDER_KEY, JSON.stringify(moveLane(order, id, dir)));
        // Keep focus on the same button, or its partner when it hit an end.
        renderLaneOrderList(b.dataset.focusId ?? "");
        reorderList();
        announce(`${launcherLabel(id)} moved ${dir < 0 ? "up" : "down"}`);
      };
      return b;
    };
    li.append(name, mk(-1), mk(1));
    ul.append(li);
  });
  if (focusId) {
    const want = document.querySelector<HTMLButtonElement>(`[data-focus-id="${CSS.escape(focusId)}"]`);
    const other = want?.parentElement?.querySelector<HTMLButtonElement>("button:not(:disabled)");
    (want && !want.disabled ? want : other)?.focus();
  }
}

const singleKeysOn = () => store.get(SINGLE_KEYS_KEY) !== "0"; // default on

// j/k or Up/Down move between visible lane headers and game rows; Enter on a
// row moves into its buttons (Enter/Space on a header opens/closes it natively).
// Never while typing in a field or with a dialog open. J/K can be switched off in Settings.
function handleListKeys(e: KeyboardEvent) {
  if (e.ctrlKey || e.altKey || e.metaKey || document.querySelector("dialog[open]")) return;
  const t = e.target as HTMLElement;
  if (t.closest("input, select, textarea, [contenteditable]")) return;
  const list = $("#game-list");
  if (!list) return;
  const inList = list.contains(t);
  if (!listKeyApplies(e.key, inList, t === document.body, singleKeysOn())) return;
  const stops = [...list.querySelectorAll<HTMLElement>(".launcher-section > summary, .rest-section > summary, .game-row")].filter(
    // checkVisibility also excludes rows inside a closed <details> (offsetParent does not).
    (el) => (el.checkVisibility ? el.checkVisibility() : el.offsetParent !== null) && !el.closest("[hidden]"),
  );
  const cur = t.closest<HTMLElement>("summary, .game-row");
  const i = cur ? stops.indexOf(cur) : -1;
  if (e.key === "Enter") {
    if (cur?.classList.contains("game-row") && t === cur) {
      e.preventDefault();
      cur.querySelector<HTMLElement>(".row-actions button")?.focus();
    }
    return;
  }
  const down = e.key === "j" || e.key === "ArrowDown";
  const next = i < 0 ? (down ? 0 : stops.length - 1) : i + (down ? 1 : -1);
  const el = stops[Math.max(0, Math.min(stops.length - 1, next))];
  if (!el) return;
  e.preventDefault();
  el.focus({ preventScroll: true });
  el.scrollIntoView({ block: "nearest" });
}

// Opt-in tray / notification / autostart toggles (all off by default; the
// backend persists them and reads the real autostart state from the registry).
function setupShellOptions() {
  const boxes = {
    tray: $<HTMLInputElement>("#opt-tray"),
    notify: $<HTMLInputElement>("#opt-notify"),
    autostart: $<HTMLInputElement>("#opt-autostart"),
  };
  const keys = Object.keys(boxes) as (keyof ShellSettings)[];
  const err = $("#opt-error");
  const show = (s: ShellSettings) => {
    shellSettings = s;
    for (const k of keys) {
      const b = boxes[k];
      if (b) b.checked = s[k];
    }
    // Quiet hours can only affect notifications: not offered while those are off (stored value kept).
    for (const id of ["#opt-quiet", "#quiet-from", "#quiet-to"]) {
      const el = $<HTMLInputElement>(id);
      if (el) el.disabled = !s.notify;
    }
  };
  const refresh = () =>
    invoke<ShellSettings>("get_settings")
      .then(show)
      .catch(() => {});
  void refresh();
  $("#settings-btn")?.addEventListener("click", () => void refresh());
  for (const k of keys) {
    const box = boxes[k];
    box?.addEventListener("change", () => {
      const wanted = box.checked;
      if (err) err.hidden = true;
      invoke<ShellSettings>("set_setting", { key: k, value: wanted })
        .then(show)
        .catch((e) => {
          // The change may have half happened (autostart: HKCU removed, HKLM remnant not, R4 L2): show what the
          // backend reads now, and the old value only if even that read fails.
          box.checked = !wanted;
          void refresh();
          if (err) {
            err.textContent = `Could not change this setting: ${e}`;
            err.hidden = false;
          }
        });
    });
  }
}

function setupControls() {
  const search = $<HTMLInputElement>("#search");
  search?.addEventListener("input", sayFilter);
  $("#refresh-btn")?.addEventListener("click", () => void loadGames(true));
  $("#changes-dismiss")?.addEventListener("click", () => {
    const el = $("#changes");
    if (el) el.hidden = true;
    $("#refresh-btn")?.focus();
  });
  // M1: input inside the list puts lane re-ordering off for a second.
  const list = $("#game-list");
  list?.addEventListener("pointerdown", () => (lastListInput = Date.now()));
  list?.addEventListener("pointermove", () => (lastListPointer = Date.now()), { passive: true });
  // The pointer left: what was held back is drawn now, not when the hold would have run out.
  list?.addEventListener("pointerleave", () => {
    lastListPointer = 0;
    for (const id of [...laneTimers.keys()]) {
      window.clearTimeout(laneTimers.get(id));
      laneTimers.delete(id);
      paintLaneWhenStill(id);
    }
    reorderList();
  });
  list?.addEventListener("keydown", (e) => {
    // F5 / Ctrl shortcuts are not interaction with a lane.
    if (e.key !== "F5" && !e.ctrlKey && !e.metaKey) lastListInput = Date.now();
  });
  $("#update-all-btn")?.addEventListener("click", () => openUpdateAllConfirm());
  $("#copy-report-btn")?.addEventListener("click", () => void copyReport());
  $("#update-install-btn")?.addEventListener("click", () => void installUpdate());

  const chips = document.querySelectorAll<HTMLButtonElement>(".chip");
  chips.forEach((chip) =>
    chip.addEventListener("click", () => {
      statusFilter = (chip.dataset.filter as StatusFilter) ?? "all";
      chips.forEach((c) => c.setAttribute("aria-pressed", String(c === chip)));
      sayFilter();
    }),
  );

  const sortSelect = $<HTMLSelectElement>("#sort-select");
  if (sortSelect) {
    sortMode = parseSortMode(store.get(SORT_KEY));
    sortSelect.value = sortMode;
    sortSelect.addEventListener("change", () => {
      sortMode = sortSelect.value as SortMode;
      store.set(SORT_KEY, sortMode);
      rebuildAll();
    });
  }

  const settings = $<HTMLDialogElement>("#settings-panel");
  setupDialog(settings);
  const openSettings = () => {
    renderIgnoredList();
    renderLaneOrderList();
    const urgent = $<HTMLInputElement>("#opt-urgent-first");
    if (urgent) urgent.checked = urgentFirst();
    settings?.showModal();
  };
  $("#settings-btn")?.addEventListener("click", openSettings);
  // Dialogs opened from Settings go back to it, on the button that opened them.
  const backToSettings = (opener: string) => {
    openSettings();
    $(opener)?.focus();
  };
  const leftovers = $<HTMLDialogElement>("#leftovers-panel");
  setupDialog(leftovers);
  leftovers?.addEventListener("close", () => {
    leftoversToken++; // a late answer must not fill a closed dialog
    backToSettings("#find-leftovers");
  });
  $("#find-leftovers")?.addEventListener("click", () => {
    settings?.close();
    void openLeftovers();
  });
  $("#leftovers-copy-all")?.addEventListener("click", () => {
    const msg = $("#leftovers-msg");
    copyText(leftoverPaths.join("\r\n"))
      .then(() => msg && (msg.textContent = `Copied ${plural(leftoverPaths.length, "path")}.`))
      .catch((err) => msg && (msg.textContent = `Could not copy the paths: ${err}`));
  });

  // Library: disk usage, JSON copy, compare with another PC.
  for (const [id, opener] of [
    ["#disk-panel", "#open-disk"],
    ["#compare-panel", "#open-compare"],
  ]) {
    const dlg = $<HTMLDialogElement>(id);
    setupDialog(dlg);
    dlg?.addEventListener("close", () => backToSettings(opener));
  }
  $("#disk-panel")?.addEventListener("close", () => diskToken++);
  $("#open-disk")?.addEventListener("click", () => {
    settings?.close();
    void openDiskUsage();
  });
  $("#copy-library")?.addEventListener("click", () => void copyLibraryJson($("#library-msg")));
  $("#open-compare")?.addEventListener("click", () => {
    settings?.close();
    $("#compare-result")?.replaceChildren();
    const state = $("#compare-state");
    if (state) {
      state.textContent = "";
      state.classList.remove("opt-error");
    }
    $<HTMLDialogElement>("#compare-panel")?.showModal();
  });
  $("#compare-run")?.addEventListener("click", runCompare);

  // Quiet hours for notifications.
  const quietBox = $<HTMLInputElement>("#opt-quiet");
  const quietFrom = $<HTMLInputElement>("#quiet-from");
  const quietTo = $<HTMLInputElement>("#quiet-to");
  if (quietBox && quietFrom && quietTo) {
    const q = getQuietHours();
    quietBox.checked = q.on;
    quietFrom.value = q.from;
    quietTo.value = q.to;
    const save = () => {
      // An emptied or half-typed time keeps the last good value.
      const cur = getQuietHours();
      const from = parseClock(quietFrom.value) != null ? quietFrom.value : cur.from;
      const to = parseClock(quietTo.value) != null ? quietTo.value : cur.to;
      store.set(QUIET_KEY, JSON.stringify({ on: quietBox.checked, from, to }));
    };
    for (const el of [quietBox, quietFrom, quietTo]) el.addEventListener("change", save);
  }

  $("#show-intro")?.addEventListener("click", () => {
    settings?.close();
    $<HTMLDialogElement>("#onboarding-panel")?.showModal();
  });

  const densitySelect = $<HTMLSelectElement>("#density-select");
  if (densitySelect) {
    densitySelect.value = store.get(DENSITY_KEY) === "compact" ? "compact" : "comfortable";
    densitySelect.addEventListener("change", () => {
      store.set(DENSITY_KEY, densitySelect.value);
      applyDensity(densitySelect.value);
    });
  }

  const urgentBox = $<HTMLInputElement>("#opt-urgent-first");
  if (urgentBox) {
    urgentBox.checked = urgentFirst();
    urgentBox.addEventListener("change", () => {
      store.set(URGENT_FIRST_KEY, urgentBox.checked ? "1" : "0");
      reorderList();
    });
  }

  const singleKeysBox = $<HTMLInputElement>("#opt-single-keys");
  if (singleKeysBox) {
    // The footer hint, the shortcut list and the introduction name J/K only while they work.
    const showHint = () =>
      document.querySelectorAll<HTMLElement>(".jk-hint").forEach((el) => {
        el.hidden = !singleKeysBox.checked;
      });
    singleKeysBox.checked = singleKeysOn();
    showHint();
    singleKeysBox.addEventListener("change", () => {
      store.set(SINGLE_KEYS_KEY, singleKeysBox.checked ? "1" : "0");
      showHint();
    });
  }

  const confirm = $<HTMLDialogElement>("#confirm-panel");
  setupDialog(confirm);
  confirm?.addEventListener("close", () => {
    if (confirm.returnValue === "go") void runUpdateAll();
  });

  const intervalSelect = $<HTMLSelectElement>("#interval-select");
  if (intervalSelect) {
    intervalSelect.value = String(getRefreshMinutes());
    intervalSelect.addEventListener("change", () => {
      store.set(REFRESH_INTERVAL_KEY, intervalSelect.value);
      applyRefreshInterval();
    });
  }

  setupShellOptions();

  const themeSelect = $<HTMLSelectElement>("#theme-select");
  if (themeSelect) {
    themeSelect.value = getTheme();
    themeSelect.addEventListener("change", () => {
      const t = themeSelect.value as Theme;
      store.set(THEME_KEY, t);
      applyTheme(t);
    });
  }

  document.addEventListener("keydown", (e) => {
    const modalOpen = document.querySelector("dialog[open]") !== null;
    const mod = e.ctrlKey || e.metaKey;
    const key = e.key.toLowerCase();
    // Held Enter presses a button once: opening or closing a dialog moves focus to another button.
    if (e.key === "Enter" && e.repeat && (e.target as HTMLElement).closest?.("button")) e.preventDefault();
    if (mod && key === "f") {
      e.preventDefault();
      if (!modalOpen && search) {
        search.focus();
        search.select();
      }
    } else if (e.key === "F5" || (mod && key === "r")) {
      e.preventDefault(); // otherwise WebView2 reloads the whole page
      // Held key: one refresh, not one per auto-repeat.
      if (!modalOpen && !e.repeat) void loadGames(true);
    } else if (mod && (key === "=" || key === "+" || key === "-" || key === "0")) {
      e.preventDefault();
      stepZoom(key === "0" ? 0 : key === "-" ? -1 : 1);
    } else if (e.key === "Escape") {
      // Only from the filter box or outside any form control (Esc in the Sort select closes its popup).
      const t = e.target as HTMLElement;
      const fromField = t !== search && !!t.closest?.("input, select, textarea");
      if (!modalOpen && !fromField && search && search.value !== "") {
        search.value = "";
        sayFilter();
      }
    } else {
      handleListKeys(e);
    }
  });

  // Ctrl+mouse wheel changes text size like Ctrl+Plus / Ctrl+Minus.
  window.addEventListener(
    "wheel",
    (e) => {
      if (!e.ctrlKey) return;
      e.preventDefault();
      if (e.deltaY !== 0) stepZoom(e.deltaY < 0 ? 1 : -1);
    },
    { passive: false },
  );
}

function setupOnboarding() {
  const dlg = $<HTMLDialogElement>("#onboarding-panel");
  if (!dlg) return;
  setupDialog(dlg);
  dlg.addEventListener("close", () => store.set(ONBOARDING_SEEN_KEY, "1"));
  // Focus starts on the title, not on "Got it": Enter there closes too. Not on auto-repeat (Enter held on
  // "Show the introduction again"), and without passing the key on to the button that gets focus back
  // (repeats that reach that button are ignored in setupControls).
  $("#onboarding-title")?.addEventListener("keydown", (e) => {
    if (e.key !== "Enter") return;
    e.preventDefault();
    if (!e.repeat) dlg.close();
  });
  if (!store.get(ONBOARDING_SEEN_KEY)) dlg.showModal();
}

window.addEventListener("DOMContentLoaded", () => {
  loadIgnored();
  setupControls();
  setupOnboarding();
  void checkForUpdates();
  void loadGames();
  applyRefreshInterval();
  // Tray menu "Refresh now" (the webview keeps running while hidden to tray).
  void listen("lp-refresh", () => {
    if (!updateAllRunning && !loadingNow) void loadGames();
  });
  void listen("lp-update-all", updateAllFromTray);
  window.addEventListener("focus", () => {
    renderLastChecked();
    refreshIfStale();
  });
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) {
      renderLastChecked();
      refreshIfStale();
    }
  });
  // Keeps "Last checked 5 minutes ago" and the lane times true.
  window.setInterval(() => {
    renderLastChecked();
    // Releases toasts held back by quiet hours even when no refresh runs.
    if (heldToasts.length > 0) sendToasts([]).catch(() => {});
  }, 60_000);
});
