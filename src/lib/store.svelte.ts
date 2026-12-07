import { api, library, type Book, type BookScan, type Episode, type KeptKind, type KeptList, type LibraryStatus, type MixState, type Podcast, type RefreshProgress, type Settings, type UpdateInfo } from "./api";

export type View =
  | { name: "home" }
  | { name: "queue" }
  | { name: "inbox" }
  | { name: "latest" }
  | { name: "podcasts" }
  | { name: "podcast"; id: number }
  | { name: "books" }
  /** The books that share a shelf: a series, or a folder of several books. */
  | { name: "shelf"; series: string }
  | { name: "book"; id: number }
  | { name: "history" }
  | { name: "search"; q: string }
  | { name: "add" }
  | { name: "settings" };

/** One line of a pop-up menu, or a divider. */
export type MenuEntry =
  | "sep"
  | { label: string; icon?: string; hint?: string; danger?: boolean; disabled?: boolean; run: () => void };

export const ui = $state({
  view: { name: "home" } as View,
  back: [] as { view: View; scroll: number }[],
  /** Where to put the page after going back, once its content has loaded. */
  restoreScroll: null as number | null,
  podcasts: [] as Podcast[],
  queue: [] as Episode[],
  settings: null as Settings | null,
  hotkeyErrors: [] as string[],
  mix: { game: null, voiceActive: false, voiceApp: null, listening: false, managing: true, ducked: false } as MixState,
  refresh: null as RefreshProgress | null,
  sheet: null as number | null,
  notice: null as { text: string; id: number; action?: { label: string; run: () => void } } | null,
  libraryTick: 0,
  downloads: {} as Record<number, boolean>,
  /** Downloads under way: episode id to the fraction done (-1 when the size isn't known). */
  progress: {} as Record<number, number>,
  /** The pop-up menu that is open (right-click, or a "more" button). */
  menu: null as { x: number; y: number; items: MenuEntry[] } | null,
  /** Which panel above the player bar is open. */
  pop: null as "speed" | "mix" | null,
  /** The keyboard shortcuts sheet. */
  keysOpen: false,
  /** How many episodes are waiting in the Inbox. */
  inboxCount: 0,
  /** Bumped whenever something is dismissed or put back, so the count follows. */
  inboxTick: 0,
  /** Bumped when episodes come back to the Inbox, so the page fetches them again. */
  inboxRestored: 0,
  /** Every audiobook in the library folders, hidden ones included. */
  books: [] as Book[],
  /** The audiobook folders are being read. */
  bookScan: null as BookScan | null,
  /** A newer Undertone, once one has been found. */
  update: null as UpdateInfo | null,
  /** The update being downloaded: bytes so far, and the size when known. */
  updating: null as { got: number; total: number | null } | null,
  /** The library in use: this PC's own, or another PC's on the network. */
  library: library as LibraryStatus,
  /** Copies kept on this PC from another PC's library. */
  kept: { episodes: [], books: [], busy: {}, bytes: 0 } as KeptList,
});

/** Using another PC's library (so its folders, downloads and feeds are that PC's business). */
export const elsewhere = () => ui.library.hostName != null;

/** That PC can't be reached just now, so only what is kept on this PC is here. */
export const unreachable = () => elsewhere() && !ui.library.connected;

/** A copy of it is kept on this PC. */
export const isKept = (kind: KeptKind, id: number) => (kind === "book" ? ui.kept.books : ui.kept.episodes).includes(id);

/** How far along a copy being made is (0 to 1), or null if none is under way. */
export const keeping = (kind: KeptKind, id: number): number | null => ui.kept.busy[(kind === "book" ? "b" : "e") + id] ?? null;

export async function loadKept() {
  ui.kept = elsewhere() ? await api.keptList() : { episodes: [], books: [], busy: {}, bytes: 0 };
}

/** Keeps a copy on this PC, or stops keeping it (or calls off one being made). */
export async function toggleKept(kind: KeptKind, id: number, title: string) {
  try {
    if (isKept(kind, id) || keeping(kind, id) != null) {
      await api.unkeep(kind, id);
      notify(isKept(kind, id) ? `Removed ${title} from this PC` : "Stopped copying it to this PC");
    } else {
      await api.keep(kind, id);
      notify(`Copying ${title} to this PC`);
    }
  } catch (e) {
    notify(String(e));
  }
  await loadKept();
}

/** Looks for a newer Undertone. Quiet unless asked: a failed check by itself says nothing. */
export async function checkForUpdate(asked = false): Promise<UpdateInfo | null> {
  try {
    ui.update = await api.checkUpdate();
    if (asked && !ui.update) notify("Undertone is up to date.");
  } catch (e) {
    if (asked) notify(`Couldn't check for updates: ${e}`);
  }
  return ui.update;
}

/** The books on the shelves: not hidden by you or by the scanner. */
export const shownBooks = () => ui.books.filter((b) => !b.hidden);

export function bookById(id: number): Book | undefined {
  return ui.books.find((b) => b.id === id);
}

export async function reloadBooks() {
  ui.books = await api.books();
}

let noticeId = 0;
/** Shows a brief message at the bottom, optionally with something to press (usually Undo). */
export function notify(text: string, action?: { label: string; run: () => void }) {
  const id = ++noticeId;
  ui.notice = { text, id, action };
  setTimeout(
    () => {
      if (ui.notice?.id === id) ui.notice = null;
    },
    action ? 7000 : 4200,
  );
}

const content = () => document.querySelector(".content");

export function go(v: View) {
  if (JSON.stringify(v) === JSON.stringify(ui.view)) return;
  ui.back = [...ui.back.slice(-30), { view: ui.view, scroll: content()?.scrollTop ?? 0 }];
  ui.restoreScroll = null;
  ui.menu = null;
  ui.view = v;
  content()?.scrollTo({ top: 0 });
}

export function goBack() {
  const prev = ui.back.at(-1);
  if (!prev) return;
  ui.back = ui.back.slice(0, -1);
  ui.restoreScroll = prev.scroll;
  ui.menu = null;
  ui.view = prev.view;
}

export function openMenu(e: MouseEvent | { x: number; y: number }, items: MenuEntry[]) {
  if (e instanceof MouseEvent) {
    e.preventDefault();
    e.stopPropagation();
    ui.menu = { x: e.clientX, y: e.clientY, items };
  } else ui.menu = { ...e, items };
}

/** Opens a menu hanging from the button that was pressed. */
export function openMenuBelow(e: MouseEvent, items: MenuEntry[]) {
  e.stopPropagation();
  const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
  ui.menu = { x: r.left, y: r.bottom + 6, items };
}

export function podcastById(id: number): Podcast | undefined {
  return ui.podcasts.find((p) => p.id === id);
}

let saveTimer: number | undefined;
/** Persists ui.settings (debounced) and applies it in the backend. */
export function saveSettings(immediate = false) {
  clearTimeout(saveTimer);
  const run = async () => {
    if (!ui.settings) return;
    const v = await api.setSettings($state.snapshot(ui.settings));
    ui.hotkeyErrors = v.hotkeyErrors;
  };
  if (immediate) return run();
  saveTimer = window.setTimeout(run, 400);
}

// ---------- downloads in progress ----------

/** Episodes the listener asked to download, so they hear how it went. */
const wanted = new Set<number>();
let pollTimer: number | undefined;

async function pollDownloads() {
  pollTimer = undefined;
  let active: { id: number; downloaded: number; total: number | null }[] = [];
  try {
    active = await api.activeDownloads();
  } catch {
    /* try again next time */
  }
  const next: Record<number, number> = {};
  for (const d of active) next[d.id] = d.total ? Math.min(1, d.downloaded / d.total) : -1;
  ui.progress = next;
  // Keep watching while anything is arriving; otherwise wait to be told.
  if (active.length) pollTimer = window.setTimeout(pollDownloads, document.hidden ? 4000 : 900);
}

/** Starts (or keeps) watching download progress. */
export function watchDownloads() {
  if (pollTimer == null) pollTimer = window.setTimeout(pollDownloads, 250);
}

export async function startDownload(ep: Episode) {
  wanted.add(ep.id);
  await api.download(ep.id);
  ui.progress[ep.id] = ui.progress[ep.id] ?? 0;
  watchDownloads();
}

/** Called when the backend reports a download finished, was removed, or failed. */
export function downloadChanged(p: { id: number; downloaded: boolean; error?: string | null }) {
  ui.downloads[p.id] = p.downloaded;
  delete ui.progress[p.id];
  if (wanted.delete(p.id)) {
    if (p.error) notify(`That download didn't finish: ${p.error}.`);
    else if (p.downloaded) notify(elsewhere() ? `Downloaded on ${ui.library.hostName}.` : "Downloaded and ready to play offline.");
  }
}
