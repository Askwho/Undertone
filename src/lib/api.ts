import { invoke, convertFileSrc } from "@tauri-apps/api/core";

export interface Podcast {
  id: number;
  feedUrl: string;
  title: string;
  author: string;
  description: string;
  imageUrl: string | null;
  link: string | null;
  lastChecked: number | null;
  lastError: string | null;
  speed: number | null;
  episodeCount: number;
  unplayedCount: number;
  latestPub: number | null;
  recentUnplayed: number;
  /** Silence trimming for this podcast; null follows the default in Settings. */
  trim: TrimLevel | null;
  /** Seconds skipped at the start and end of every episode. */
  skipIntro: number;
  skipOutro: number;
  /** New episodes go into Up next: 0 no, 1 at the end, 2 at the top. */
  autoQueue: number;
  /** This podcast's episodes are kept out of the Inbox. */
  skipInbox: boolean;
}

export type TrimLevel = "off" | "mild" | "medium" | "max";

export interface Chapter {
  start: number;
  title: string;
  url?: string | null;
}

/** What the analyser has learned about an episode's audio. */
export interface Analysis {
  episodeId: number;
  state: "none" | "running" | "done" | "partial" | "failed";
  upTo: number;
  duration: number | null;
  loudness: number | null;
  /** Seeks in the plain stream land exactly, so pauses can be skipped. */
  exact: boolean;
  /** A repackaged stream that seeks exactly is available. */
  remux: boolean;
  from: number;
  /** Flat pairs of seconds: start, end, start, end. */
  silences: number[];
  chapters: Chapter[];
}

export interface Episode {
  id: number;
  podcastId: number;
  podcastTitle: string;
  guid: string;
  title: string;
  pubDate: number;
  duration: number | null;
  url: string;
  mime: string | null;
  size: number | null;
  imageUrl: string | null;
  position: number;
  played: boolean;
  lastPlayedAt: number | null;
  downloaded: boolean;
  queuePos: number | null;
  link: string | null;
  /** Dismissed from the Inbox (it stays everywhere else). */
  dismissed: boolean;
  description?: string | null;
}

/** An audiobook: audio files in one of the library folders, played from where they are. */
export interface Book {
  id: number;
  /** "files" (audio files in a folder) or "feed" (a local podcast feed folder). */
  source: string;
  title: string;
  author: string;
  narrator: string;
  /** The shelf it sits on: a series, or a folder it shares with other books. */
  series: string | null;
  /** Its place in the series, when the series has an order. */
  seriesIndex: number | null;
  edition: string | null;
  /** The strand of its series it belongs to (Discworld's "Death"), when known. */
  thread: string | null;
  /** The year it first came out, when known. */
  year: number | null;
  /** What it is a recording of: books with the same `work` are editions of one book. */
  work: string;
  folder: string;
  hasCover: boolean;
  duration: number;
  addedAt: number;
  mtime: number;
  /** Seconds from the start of the book. */
  position: number;
  finished: boolean;
  lastPlayedAt: number | null;
  speed: number | null;
  trim: TrimLevel | null;
  loudness: number | null;
  hidden: boolean;
  /** Why the scanner keeps it off the shelf (null when you hid it yourself). */
  hiddenReason: string | null;
  fileCount: number;
  chapterCount: number;
  missing: boolean;
  /** Its files are on another PC (`folder` is that PC's name), and play from there. */
  elsewhere: boolean;
  /** On another PC, with a copy of every file kept on this one. */
  kept: boolean;
}

export interface BookFile {
  id: number;
  idx: number;
  title: string;
  duration: number;
  /** Seconds of the book before this file. */
  offset: number;
}

export interface BookChapter {
  idx: number;
  fileIdx: number;
  /** Seconds from the start of its file. */
  start: number;
  /** Seconds from the start of the book. */
  at: number;
  duration: number;
  title: string;
}

export interface Bookmark {
  id: number;
  position: number;
  note: string;
  createdAt: number;
}

export interface BookDetail {
  book: Book;
  files: BookFile[];
  chapters: BookChapter[];
  bookmarks: Bookmark[];
}

export interface BookScan {
  running: boolean;
  done: number;
  total: number;
  added?: number;
  error?: string;
}

/** What was in the player last time, and what each deck holds. */
export interface ResumeState {
  active: "podcast" | "book" | null;
  episodeId: number | null;
  bookId: number | null;
}

export interface Hotkeys {
  overlay: string;
  playPause: string;
  back: string;
  forward: string;
  volumeUp: string;
  volumeDown: string;
  gameUp: string;
  gameDown: string;
  next: string;
  speedUp: string;
  speedDown: string;
  /** Switch between the podcast and the audiobook. */
  swap: string;
}

export interface Settings {
  hotkeys: Hotkeys;
  skipBack: number;
  skipForward: number;
  defaultSpeed: number;
  volume: number;
  overlayCorner: string;
  toasts: boolean;
  smartRewind: boolean;
  voiceClarity: boolean;
  trimSilence: TrimLevel;
  levelLoudness: boolean;
  keepPlaying: boolean;
  liftEnabled: boolean;
  liftMaxDb: number;
  duckVoiceChat: boolean;
  duckDb: number;
  voiceApps: string[];
  manageGameVolume: boolean;
  defaultGameMix: number;
  gameMix: Record<string, number>;
  pinnedApp: string | null;
  pauseOnDeviceChange: boolean;
  autoDownloadQueue: boolean;
  cacheLimitGb: number;
  refreshHours: number;
  startHidden: boolean;
  /** How many days back the Inbox reaches. */
  inboxDays: number;
  /** Folders whose audiobooks are in the library. */
  bookFolders: string[] | null;
  /** When Up next runs out, carry on with the audiobook you were in. */
  returnToBook: boolean;
  /** Look for a new version of Undertone at launch and every few hours. */
  checkUpdates: boolean;
}

export interface UpdateInfo {
  version: string;
  current: string;
  notes: string | null;
}

export interface SettingsView {
  settings: Settings;
  hotkeyErrors: string[];
}

export interface GameInfo {
  exe: string;
  name: string;
  levelDb: number;
  volume: number;
  mix: number;
  fullscreen: boolean;
  pinned: boolean;
}

export interface MixState {
  game: GameInfo | null;
  voiceActive: boolean;
  voiceApp: string | null;
  listening: boolean;
  managing: boolean;
  ducked: boolean;
}

export interface PlayerState {
  episodeId: number | null;
  podcastId: number | null;
  title: string;
  podcastTitle: string;
  artUrl: string | null;
  playing: boolean;
  buffering: boolean;
  position: number;
  duration: number;
  speed: number;
  volume: number;
  error: string | null;
  nextTitle: string | null;
  liftDb: number;
  duckDb: number;
  /** Speed including the pauses being trimmed. */
  effSpeed: number;
  trim: TrimLevel;
  trimming: boolean;
  /** Seconds until the sleep timer pauses; -1 means at the end of the episode. */
  sleepLeft: number | null;
  chapter: string | null;
  /**
   * Set while an audiobook is playing. Then `title` is the chapter, `podcastTitle` the
   * book, and `position` and `duration` are within the chapter.
   */
  bookId: number | null;
  /** Where the book is as a whole, in seconds, and how long it is. */
  bookPosition: number;
  bookDuration: number;
  /** The file of the book that is playing, and the place in it. */
  bookFile: number | null;
  bookOffset: number;
  /** What switching would go to, and its title. */
  swapKind: "book" | "podcast" | null;
  swapTitle: string | null;
}

/** An episode's state before it was marked played, so that can be undone. */
export interface Unplayed {
  id: number;
  position: number;
  lastPlayedAt: number | null;
}

export interface RefreshProgress {
  done: number;
  total: number;
  newEpisodes: number;
  failed: number;
  running: boolean;
}

export interface DirectoryResult {
  title: string;
  author: string;
  feedUrl: string;
  artwork: string | null;
  subscribed: boolean;
}

export interface AudioApp {
  exe: string;
  name: string;
  active: boolean;
}

export type PlayerCommand =
  | { type: "toggle" | "play" | "pause" | "skipBack" | "skipForward" | "next" }
  | { type: "seekBy" | "seekTo" | "volumeBy" | "setVolume" | "setSpeed" | "speedBy"; value: number }
  | { type: "playEpisode" | "playBook"; value: number }
  | { type: "setTrim"; value: TrimLevel }
  | { type: "cycleTrim" | "cycleSleep" | "toggleMute" }
  /** Switch between the podcast and the audiobook. */
  | { type: "swap" }
  /** Move to the next (1) or previous (-1) chapter. */
  | { type: "chapterBy"; value: 1 | -1 };

/** A library command, run against this PC's library (and recorded for the PCs in step with it). */
function lib<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  return invoke<T>("lib_call", { cmd, args });
}

const tag = (extra: string[] = []) => (extra.length ? "?" + extra.join("&") : "");
/** `repackaged` asks for the MP4 form of a finished MP3 download, which seeks exactly. */
export const mediaUrl = (episodeId: number, repackaged = false) =>
  convertFileSrc(String(episodeId), "media") + tag(repackaged ? ["fmt=mp4"] : []);
/** A podcast's artwork; `attempt` asks again after a failure. */
export const artUrl = (podcastId: number, attempt = 0) => convertFileSrc(String(podcastId), "thumb") + tag(attempt ? [`r=${attempt}`] : []);
/** A book's cover; `big` for its own page. */
export const coverUrl = (bookId: number, big = false) => convertFileSrc(`b${bookId}`, "thumb") + tag(big ? ["big"] : []);

/** Another PC in step with this one, as far as this one knows. */
export interface PeerPc {
  id: string;
  name: string;
  /** In touch right now. */
  connected: boolean;
  /** "home" or "internet", while connected. */
  via: "home" | "internet" | null;
  /** When the two last exchanged what they had (ms). */
  last: number | null;
  error: string | null;
  /** Audiobooks on that PC. */
  books: number;
  version: string;
}

/** Keeping in step with other PCs. */
export interface SyncInfo {
  on: boolean;
  thisPc: string;
  device: string;
  peers: PeerPc[];
  /** The hub that holds what changed while PCs are off. */
  hub: { url: string | null; ok: boolean; last: number | null; error: string | null };
  /** This PC's internet address, if it has one. */
  url: string | null;
  addresses: string[];
  port: number;
  listening: boolean;
  listenError: string | null;
  code: string | null;
  codeLeft: number | null;
  /** Moving over from 0.7's sharing, from this PC. */
  movingFrom: string | null;
}

/** A PC that answered on the home network. */
export interface FoundPc {
  name: string;
  host: string;
  port: number;
  version: string;
  protocol: number;
  device: string;
}

/** How long the episodes in a list may be, in seconds; either end may be left open. */
export interface Length {
  min: number | null;
  max: number | null;
}

/** What Shuffle picks from. Lengths in seconds. */
export interface ShuffleOpts {
  /** Only these podcasts; none for all of them. */
  podcasts?: number[] | null;
  /** Only what is in the Inbox, which reaches back this many days. */
  inboxDays?: number | null;
  minLen?: number | null;
  maxLen?: number | null;
  newerThanDays?: number | null;
  olderThanDays?: number | null;
  includePlayed?: boolean;
  /** Every podcast gets the same chance, rather than every episode. */
  spread?: boolean;
  count?: number;
  /** Seconds of listening to fill, instead of a count. */
  budget?: number | null;
  /** The speed podcasts without their own play at, for the budget. */
  defaultSpeed?: number | null;
  exclude?: number[];
}

export const api = {
  listPodcasts: () => lib<Podcast[]>("list_podcasts"),
  getPodcast: (id: number) => lib<Podcast | null>("get_podcast", { id }),
  podcastEpisodes: (podcastId: number, unplayedOnly: boolean, oldestFirst: boolean, offset: number, limit: number, length: Length | null = null) =>
    lib<Episode[]>("podcast_episodes", { podcastId, unplayedOnly, oldestFirst, offset, limit, length }),
  latest: (offset: number, limit: number, length: Length | null = null) => lib<Episode[]>("latest_episodes", { offset, limit, length }),
  /** Episodes picked at random, in the order to play them. */
  shuffle: (opts: ShuffleOpts) => lib<Episode[]>("shuffle", { opts }),
  /** The Inbox, or what was dismissed from it. `before` is [pubDate, id] of the last episode already loaded. */
  inbox: (dismissed: boolean, before: [number, number] | null, limit: number, days: number | null = null, length: Length | null = null) =>
    lib<Episode[]>("inbox", { dismissed, before, limit, days, length }),
  inboxCount: (days: number | null = null) => lib<number>("inbox_count", { days }),
  setDismissed: (ids: number[], dismissed: boolean) => lib<void>("set_dismissed", { ids, dismissed }),
  /** Dismisses everything in the Inbox published in [from, to), optionally from one podcast. Returns the ids. */
  dismissInbox: (from: number, to: number, podcastId: number | null = null, days: number | null = null, length: Length | null = null) =>
    lib<number[]>("dismiss_inbox", { from, to, podcastId, days, length }),
  inProgress: () => lib<Episode[]>("in_progress"),
  history: () => lib<Episode[]>("history"),
  episode: (id: number) => lib<Episode | null>("get_episode", { id }),
  search: (q: string) => lib<{ podcasts: Podcast[]; episodes: Episode[]; books: Book[] }>("search", { q }),
  books: () => lib<Book[]>("list_books"),
  book: (id: number) => lib<BookDetail | null>("get_book", { id }),
  scanBooks: () => lib<void>("scan_books"),
  saveBookProgress: (bookId: number, position: number, fileId: number | null, offset: number) =>
    lib<void>("save_book_progress", { bookId, position, fileId, offset }),
  setBookFinished: (bookId: number, finished: boolean) => lib<void>("set_book_finished", { bookId, finished }),
  setBookOptions: (b: Pick<Book, "id" | "speed" | "trim">) => lib<void>("set_book_options", { bookId: b.id, speed: b.speed, trim: b.trim }),
  setBookHidden: (bookId: number, hidden: boolean) => lib<void>("set_book_hidden", { bookId, hidden }),
  addBookmark: (bookId: number, position: number, note: string) => lib<Bookmark>("add_bookmark", { bookId, position, note }),
  deleteBookmark: (id: number) => lib<void>("delete_bookmark", { id }),
  nextInSeries: (bookId: number) => lib<Book | null>("next_in_series", { bookId }),
  revealBook: (bookId: number) => invoke<void>("reveal_book", { bookId }),
  resumeState: () => lib<ResumeState>("resume_state"),
  queue: () => lib<Episode[]>("get_queue"),
  queueAdd: (episodeId: number, next: boolean) => lib<Episode[]>("queue_add", { episodeId, next }),
  queueRemove: (episodeId: number) => lib<Episode[]>("queue_remove", { episodeId }),
  queueSet: (ids: number[]) => lib<Episode[]>("queue_set", { ids }),
  saveProgress: (episodeId: number, position: number, duration: number | null) =>
    lib<void>("save_progress", { episodeId, position, duration }),
  setPlayed: (episodeId: number, played: boolean) => lib<void>("set_played", { episodeId, played }),
  markAllPlayed: (podcastId: number) => lib<Unplayed[]>("mark_all_played", { podcastId }),
  restoreUnplayed: (items: Unplayed[]) => lib<void>("restore_unplayed", { items }),
  subscribe: (feedUrl: string) => lib<Podcast>("subscribe", { feedUrl }),
  unsubscribe: (podcastId: number) => lib<void>("unsubscribe", { podcastId }),
  refresh: (podcastId: number | null = null) => lib<void>("refresh", { podcastId }),
  importOpml: (path: string) => invoke<number>("import_opml", { path }),
  exportOpml: (path: string) => invoke<void>("export_opml", { path }),
  searchDirectory: (term: string) => lib<DirectoryResult[]>("search_directory", { term }),
  getSettings: () => invoke<SettingsView>("get_settings"),
  setSettings: (settings: Settings) => invoke<SettingsView>("set_settings", { settings }),
  suspendHotkeys: (suspend: boolean) => invoke<void>("suspend_hotkeys", { suspend }),
  setPodcastSpeed: (podcastId: number, speed: number | null) => lib<void>("set_podcast_speed", { podcastId, speed }),
  setPodcastOptions: (p: Pick<Podcast, "id" | "trim" | "skipIntro" | "skipOutro" | "autoQueue" | "skipInbox">) =>
    lib<void>("set_podcast_options", {
      podcastId: p.id,
      trim: p.trim,
      skipIntro: p.skipIntro,
      skipOutro: p.skipOutro,
      autoQueue: p.autoQueue,
      skipInbox: p.skipInbox,
    }),
  analysis: (episodeId: number, from: number) => lib<Analysis>("get_analysis", { episodeId, from }),
  chapters: (episodeId: number) => lib<Chapter[]>("episode_chapters", { episodeId }),
  nextAuto: (after: number) => lib<Episode | null>("next_auto", { after }),
  addStats: (deltas: Record<string, number>) => lib<void>("add_stats", { deltas }),
  stats: () => lib<Record<string, number>>("get_stats"),
  takeResume: () => invoke<boolean>("take_resume"),
  download: (episodeId: number) => lib<void>("download_episode", { episodeId }),
  deleteDownload: (episodeId: number) => lib<void>("delete_download", { episodeId }),
  activeDownloads: () => lib<{ id: number; downloaded: number; total: number | null }[]>("active_downloads"),
  reportState: (state: PlayerState) => invoke<void>("report_state", { state }),
  playerState: () => invoke<PlayerState>("get_player_state"),
  mixState: () => invoke<MixState>("get_mix_state"),
  setGameMix: (mix: number) => invoke<void>("set_game_mix", { mix }),
  audioApps: () => invoke<AudioApp[]>("list_audio_apps"),
  overlayToggle: () => invoke<void>("overlay_toggle"),
  overlayHide: (restoreFocus: boolean) => invoke<void>("overlay_hide", { restoreFocus }),
  overlayToastDone: (seq: number) => invoke<void>("overlay_toast_done", { seq }),
  openMain: () => invoke<void>("open_main"),
  quit: () => invoke<void>("quit_app"),
  checkUpdate: () => invoke<UpdateInfo | null>("check_update"),
  installUpdate: () => invoke<void>("install_update"),
  getAutostart: () => invoke<boolean>("get_autostart"),
  setAutostart: (on: boolean) => invoke<void>("set_autostart", { on }),
  cacheInfo: () => invoke<{ bytes: number; files: number; folder: string }>("cache_info"),
  // Keeping in step with other PCs.
  syncInfo: () => invoke<SyncInfo>("sync_info"),
  findPcs: () => invoke<FoundPc[]>("sync_find"),
  syncCode: () => invoke<SyncInfo>("sync_code"),
  pair: (host: string, code: string, copySettings: boolean) => invoke<SyncInfo>("sync_pair", { host, code, copySettings }),
  leave: () => invoke<SyncInfo>("sync_leave"),
  forgetPc: (id: string) => invoke<SyncInfo>("sync_forget", { id }),
  /** This PC's internet address and the hub's; null clears one, undefined leaves it. */
  setSync: (url: string | null | undefined, hub: string | null | undefined) =>
    invoke<SyncInfo>("sync_set", { url: url === undefined ? undefined : (url ?? ""), hub: hub === undefined ? undefined : (hub ?? "") }),
  syncNow: () => invoke<SyncInfo>("sync_now"),
  // Copies kept on this PC of audiobooks on another PC.
  keptList: () => invoke<KeptList>("kept_list"),
  keep: (kind: KeptKind, id: number) => invoke<void>("keep", { kind, id }),
  unkeep: (kind: KeptKind, id: number) => invoke<void>("unkeep", { kind, id }),
  unkeepAll: () => invoke<void>("unkeep_all"),
  // Pocket Casts.
  pcInfo: () => invoke<PocketCastsInfo>("pc_info"),
  pcConnect: () => invoke<PocketCastsInfo>("pc_connect"),
  pcCancel: () => invoke<PocketCastsInfo>("pc_cancel"),
  pcDisconnect: () => invoke<PocketCastsInfo>("pc_disconnect"),
  pcSyncNow: () => invoke<PocketCastsInfo>("pc_sync_now"),
  pcSetPositions: (on: boolean) => invoke<PocketCastsInfo>("pc_set_positions", { on }),
};

export type KeptKind = "episode" | "book";

/** Keeping played episodes (and places) in step with a Pocket Casts account. */
export interface PocketCastsInfo {
  connected: boolean;
  email: string | null;
  /** A pairing under way: the code to approve, and where. */
  pairing: { code: string; url: string; expiresAt: number } | null;
  busy: string | null;
  error: string | null;
  lastSync: number | null;
  podcastsThere: number;
  podcastsMatched: number;
  episodesMatched: number;
  positions: boolean;
  report: string | null;
}

export interface KeptList {
  episodes: number[];
  books: number[];
  /** Copies being made ("b3" for a book), and how far along: 0 to 1. */
  busy: Record<string, number>;
  bytes: number;
}
