// Things you can do to an episode, shared by the rows, the notes panel and the menus.

import { openUrl } from "@tauri-apps/plugin-opener";
import { api, type Episode } from "./api";
import { engine, player } from "./engine.svelte";
import { elsewhere, go, isKept, keeping, notify, startDownload, toggleKept, ui, type MenuEntry } from "./store.svelte";

const queueIds = () => ui.queue.map((e) => e.id);

/**
 * Undoes what an action did to Up next: the episodes it removed go back where they
 * were, and anything queued or removed since then is left as it is now.
 * `was` is the queue before the action, `after` the queue just after it.
 */
export async function restoreQueue(was: number[], after: number[]) {
  const lost = was.filter((id) => !after.includes(id));
  if (!lost.length) return;
  const now = queueIds();
  const merged = [...was.filter((id) => lost.includes(id) || now.includes(id)), ...now.filter((id) => !was.includes(id))];
  ui.queue = await api.queueSet(merged);
}
export const isQueued = (ep: Episode) => ui.queue.some((q) => q.id === ep.id);
export const isDownloaded = (ep: Episode) => ui.downloads[ep.id] ?? ep.downloaded;

export function playOrPause(ep: Episode) {
  if (player.episode?.id === ep.id) engine.toggle();
  else engine.playEpisode(ep.id);
}

export async function queueAdd(ep: Episode, next: boolean) {
  ui.queue = await api.queueAdd(ep.id, next);
  notify(next ? `Playing next: ${ep.title}` : "Added to the end of Up next");
}

export async function unqueue(ep: Episode) {
  const was = queueIds();
  ui.queue = await api.queueRemove(ep.id);
  const after = queueIds();
  notify("Removed from Up next", { label: "Undo", run: () => restoreQueue(was, after) });
}

/** Marks an episode played or unplayed. Marking it played can be undone, to the second it was left at. */
export async function setPlayed(ep: Episode, played: boolean) {
  // If it is the one in the player, where the player has got to: the row may have been
  // listed before it was started, and Undo should come back to here, not to there.
  const live = !player.book && player.episode?.id === ep.id ? player.position : null;
  const was = { id: ep.id, position: live ?? ep.position, lastPlayedAt: live != null ? Math.floor(Date.now() / 1000) : ep.lastPlayedAt };
  const queueWas = queueIds();
  await api.setPlayed(ep.id, played);
  ep.played = played;
  if (played) {
    ep.position = 0;
    ui.queue = await api.queue();
  }
  ui.libraryTick++;
  if (!played) return;
  const queueAfter = queueIds();
  notify("Marked as played", {
    label: "Undo",
    run: async () => {
      await api.restoreUnplayed([was]);
      ep.played = false;
      ep.position = was.position;
      await restoreQueue(queueWas, queueAfter);
      ui.libraryTick++;
    },
  });
}

/**
 * The download button: on another PC's library it keeps a copy on this PC, which is
 * what downloading means to the PC you are sitting at.
 */
export async function toggleDownload(ep: Episode) {
  if (elsewhere()) return toggleKept("episode", ep.id, ep.title);
  return toggleHostDownload(ep);
}

/** Downloads an episode where the library is (or removes the download). */
async function toggleHostDownload(ep: Episode) {
  if (isDownloaded(ep)) {
    await api.deleteDownload(ep.id);
    ui.downloads[ep.id] = false;
    notify("Removed the download");
  } else if (ui.progress[ep.id] == null) {
    await startDownload(ep);
    notify(elsewhere() ? `Downloading on ${ui.library.hostName}` : "Downloading for offline listening");
  }
}

export async function clearQueue() {
  const was = queueIds();
  if (!was.length) return;
  ui.queue = await api.queueSet([]);
  notify(`Cleared ${was.length} ${was.length === 1 ? "episode" : "episodes"} from Up next`, {
    label: "Undo",
    run: () => restoreQueue(was, []),
  });
}

// ---------- the Inbox ----------

/** Marks loaded episodes as dismissed or not, so the lists showing them follow at once. */
function flag(eps: Episode[], dismissed: boolean) {
  for (const e of eps) e.dismissed = dismissed;
  ui.inboxTick++;
  // The page may have been refreshed since these were loaded; have it fetch them back.
  if (!dismissed) ui.inboxRestored++;
}

/** Dismisses an episode from the Inbox. It stays in New episodes and on its podcast's page. */
export async function dismiss(ep: Episode) {
  await api.setDismissed([ep.id], true);
  flag([ep], true);
  notify("Dismissed from the Inbox", {
    label: "Undo",
    run: async () => {
      await api.setDismissed([ep.id], false);
      flag([ep], false);
    },
  });
}

export async function putBack(ep: Episode) {
  await api.setDismissed([ep.id], false);
  flag([ep], false);
  notify("Back in the Inbox");
}

/**
 * Dismisses a stretch of the Inbox at once: everything published in [from, to), from one
 * podcast if given. `loaded` is what the page is showing, so it can drop them straight away.
 */
export async function dismissMany(loaded: Episode[], from: number, to: number, podcastId: number | null = null) {
  const ids = await api.dismissInbox(from, to, podcastId, ui.settings?.inboxDays ?? null);
  if (!ids.length) return;
  const gone = new Set(ids);
  const hit = loaded.filter((e) => gone.has(e.id));
  flag(hit, true);
  notify(`Dismissed ${ids.length.toLocaleString()} ${ids.length === 1 ? "episode" : "episodes"} from the Inbox`, {
    label: "Undo",
    run: async () => {
      await api.setDismissed(ids, false);
      flag(hit, false);
    },
  });
}

/** The right-click menu for an episode. */
export function episodeMenu(
  ep: Episode,
  opts: { inQueue?: boolean; showPodcast?: boolean; inbox?: Episode[] } = {},
): MenuEntry[] {
  const current = player.episode?.id === ep.id;
  const queued = opts.inQueue || isQueued(ep);
  const items: MenuEntry[] = [
    {
      label: current && player.playing ? "Pause" : !ep.played && ep.position > 5 ? "Resume" : "Play",
      icon: current && player.playing ? "pause" : "play",
      run: () => playOrPause(ep),
    },
  ];
  if (queued) {
    const ids = queueIds();
    const others = ids.filter((i) => i !== ep.id);
    if (ids[0] !== ep.id) items.push({ label: "Move to the top of Up next", icon: "up", run: async () => (ui.queue = await api.queueSet([ep.id, ...others])) });
    if (ids.at(-1) !== ep.id) items.push({ label: "Move to the end of Up next", icon: "down", run: async () => (ui.queue = await api.queueSet([...others, ep.id])) });
    items.push({ label: "Remove from Up next", icon: "x", run: () => unqueue(ep) });
  } else {
    items.push({ label: "Play next", icon: "up", run: () => queueAdd(ep, true) });
    items.push({ label: "Add to Up next", icon: "queue", run: () => queueAdd(ep, false) });
  }
  items.push("sep");
  if (opts.inbox && !ep.dismissed) {
    const loaded = opts.inbox;
    items.push({ label: "Dismiss from the Inbox", icon: "dismiss", hint: "Del", run: () => dismiss(ep) });
    items.push({
      label: `Dismiss everything from ${ep.podcastTitle}`,
      icon: "dismiss",
      run: () => dismissMany(loaded, 0, Number.MAX_SAFE_INTEGER, ep.podcastId),
    });
    items.push("sep");
  } else if (ep.dismissed && !ep.played) {
    items.push({ label: "Put back in the Inbox", icon: "inbox", run: () => putBack(ep) }, "sep");
  }
  items.push({ label: ep.played ? "Mark as unplayed" : "Mark as played", icon: ep.played ? "undo" : "check", run: () => setPlayed(ep, !ep.played) });
  if (elsewhere()) {
    // A copy here plays when the other PC can't be reached; a download there doesn't.
    if (isKept("episode", ep.id)) items.push({ label: "Remove from this PC", icon: "trash", run: () => toggleKept("episode", ep.id, ep.title) });
    else if (keeping("episode", ep.id) != null) items.push({ label: "Stop copying to this PC", icon: "x", run: () => toggleKept("episode", ep.id, ep.title) });
    else items.push({ label: "Keep on this PC", icon: "download", run: () => toggleKept("episode", ep.id, ep.title) });
    const host = ui.library.hostName;
    if (isDownloaded(ep)) items.push({ label: `Remove the download on ${host}`, icon: "trash", run: () => toggleHostDownload(ep) });
    else if (ui.progress[ep.id] == null) items.push({ label: `Download on ${host}`, icon: "download", run: () => toggleHostDownload(ep) });
  } else if (isDownloaded(ep)) items.push({ label: "Remove download", icon: "trash", run: () => toggleDownload(ep) });
  else if (ui.progress[ep.id] == null) items.push({ label: "Download", icon: "download", run: () => toggleDownload(ep) });
  items.push("sep");
  items.push({ label: "Show notes and chapters", icon: "list", run: () => (ui.sheet = ep.id) });
  if (opts.showPodcast !== false) items.push({ label: `Go to ${ep.podcastTitle}`, icon: "grid", run: () => go({ name: "podcast", id: ep.podcastId }) });
  if (ep.link) items.push({ label: "Open the episode's web page", icon: "link", run: () => openUrl(ep.link!) });
  return items;
}
