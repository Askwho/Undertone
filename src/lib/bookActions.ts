// Things you can do to an audiobook, shared by the shelves, the book's page and the menus.

import { api, type Book } from "./api";
import { decks, engine, player } from "./engine.svelte";
import { bookById, elsewhere, go, isKept, keeping, notify, toggleKept, ui, type MenuEntry } from "./store.svelte";

const isCurrent = (b: Book) => player.book?.book.id === b.id;

/**
 * A book is held in a few places at once (the shelves, its own page, the player, the
 * deck it waits on); a change made through one of them is copied to the rest.
 */
function everywhere(b: Book, change: Partial<Book>) {
  for (const copy of [b, bookById(b.id), player.book?.book.id === b.id ? player.book.book : null, decks.book?.id === b.id ? decks.book : null]) {
    if (copy) Object.assign(copy, change);
  }
}

/** Plays a book from where it was left (or pauses it, if it is the one playing). */
export function playBook(b: Book) {
  if (isCurrent(b)) engine.toggle();
  else engine.loadBook(b.id, { autoplay: true, rewind: true });
}

/** Listening time left in a book, at the speed it plays at. */
export function bookTimeLeft(b: Book, position = b.position): number {
  const speed = (isCurrent(b) ? player.effSpeed || player.speed : null) ?? b.speed ?? ui.settings?.defaultSpeed ?? 1;
  return Math.max(0, b.duration - position) / (speed || 1);
}

/** Marks a book finished, or not. Finishing it can be undone, back to the second you were at. */
export async function setFinished(b: Book, finished: boolean) {
  const was = isCurrent(b) ? engine.bookPosition() : b.position;
  // A book being put down as finished stops playing first, so its place isn't written back.
  if (finished && isCurrent(b)) engine.pause();
  await api.setBookFinished(b.id, finished);
  everywhere(b, finished ? { finished, position: 0 } : { finished });
  if (!finished) return;
  notify(`Marked ${b.title} as finished`, {
    label: "Undo",
    run: async () => {
      await api.setBookFinished(b.id, false);
      await api.saveBookProgress(b.id, was, null, 0);
      everywhere(b, { finished: false, position: was });
      if (isCurrent(b)) engine.seekBook(was);
    },
  });
}

/** Takes a book off the shelves (it stays in its folder, and under "kept off the shelves"). */
export async function hideBook(b: Book) {
  await api.setBookHidden(b.id, true);
  everywhere(b, { hidden: true, hiddenReason: null });
  notify(`${b.title} is off the shelf`, {
    label: "Undo",
    run: async () => {
      await api.setBookHidden(b.id, false);
      everywhere(b, { hidden: false });
    },
  });
}

export async function showBook(b: Book) {
  await api.setBookHidden(b.id, false);
  everywhere(b, { hidden: false });
  notify(`${b.title} is on the shelf`);
}

/** Changes a book's own speed or silence trimming; the player follows if it is the one playing. */
export async function setBookOption(b: Book, change: Partial<Pick<Book, "speed" | "trim">>) {
  everywhere(b, change);
  await api.setBookOptions({ id: b.id, speed: b.speed, trim: b.trim });
  if (!isCurrent(b)) return;
  if ("speed" in change) engine.setSpeed(b.speed ?? ui.settings?.defaultSpeed ?? 1, false);
  if ("trim" in change) engine.applySettings();
}

/** The right-click menu for a book. */
export function bookMenu(b: Book, opts: { onPage?: boolean } = {}): MenuEntry[] {
  const current = isCurrent(b);
  const items: MenuEntry[] = [
    {
      label: current && player.playing ? "Pause" : b.position > 5 && !b.finished ? "Resume" : b.finished ? "Listen again" : "Play",
      icon: current && player.playing ? "pause" : "play",
      run: () => playBook(b),
    },
  ];
  if (!opts.onPage) items.push({ label: "Open", icon: "book", run: () => go({ name: "book", id: b.id }) });
  if (b.position > 5 && !b.finished) {
    items.push({ label: "Start from the beginning", icon: "undo", run: () => engine.playBookAt(b.id, 0) });
  }
  items.push("sep");
  items.push(
    b.finished
      ? { label: "Mark as not finished", icon: "undo", run: () => setFinished(b, false) }
      : { label: "Mark as finished", icon: "check", run: () => setFinished(b, true) },
  );
  if (b.series && !opts.onPage) items.push({ label: `Go to ${b.series}`, icon: "grid", run: () => go({ name: "shelf", series: b.series! }) });
  // Its files are on another PC when that PC's library is in use; a copy can be kept here.
  if (!elsewhere()) items.push({ label: "Show its files", icon: "folder", run: () => api.revealBook(b.id).catch((e) => notify(String(e))) });
  else if (isKept("book", b.id)) items.push({ label: "Remove from this PC", icon: "trash", run: () => toggleKept("book", b.id, b.title) });
  else if (keeping("book", b.id) != null) items.push({ label: "Stop copying to this PC", icon: "x", run: () => toggleKept("book", b.id, b.title) });
  else items.push({ label: "Keep on this PC", icon: "download", run: () => toggleKept("book", b.id, b.title) });
  items.push("sep");
  items.push(
    b.hidden
      ? { label: "Put on the shelf", icon: "show", run: () => showBook(b) }
      : { label: "Take off the shelf", icon: "hide", run: () => hideBook(b) },
  );
  return items;
}
