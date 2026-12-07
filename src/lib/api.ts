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
  /** Let PCs paired with this one use its library over the network. */
  shareLibrary: boolean;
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
  /** The library the ids belong to. */
  library: string | null;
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

/** What is known about the library in use: this PC's own, or another PC's on the network. */
export interface LibraryStatus {
  /** Changes whenever the library in use does; sent with every call (see `lib`). */
  libraryId: string;
  /** The PC whose library is in use, or null for this PC's own. */
  hostName: string | null;
  host: string | null;
  /** That PC is answering. */
  connected: boolean;
  error: string | null;
  thisPc: string;
}

/** The library this window was loaded with. Set by `initLibrary` before anything else. */
export let library: LibraryStatus = { libraryId: "local", hostName: null, host: null, connected: true, error: null, thisPc: "" };

export async function initLibrary(): Promise<LibraryStatus> {
  library = await invoke<LibraryStatus>("remote_status");
  return library;
}

/**
 * A library command: run on this PC, or on the PC whose library is in use. Carries the
 * library id, so a call made for one library is refused once another is in use.
 */
function lib<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  return invoke<T>("lib_call", { cmd, args, library: library.libraryId });
}

/** Pictures and files are kept apart per library, so ids from one never show another's. */
const tag = (extra: string[] = []) => {
  const q = [`lib=${encodeURIComponent(library.libraryId)}`, ...extra];
  return "?" + q.join("&");
};
/** `repackaged` asks for the MP4 form of a finished MP3 download, which seeks exactly. */
export const mediaUrl = (episodeId: number, repackaged = false) =>
  convertFileSrc(String(episodeId), "media") + tag(repackaged ? ["fmt=mp4"] : []);
/** A podcast's artwork; `attempt` asks again after a failure. */
export const artUrl = (podcastId: number, attempt = 0) => convertFileSrc(String(podcastId), "thumb") + tag(attempt ? [`r=${attempt}`] : []);
/** A book's cover; `big` for its own page. */
export const coverUrl = (bookId: number, big = false) => convertFileSrc(`b${bookId}`, "thumb") + tag(big ? ["big"] : []);

/** This PC sharing its library. */
export interface Sharing {
  on: boolean;
  running: boolean;
  error: string | null;
  name: string;
  port: number;
  addresses: string[];
  devices: { id: string; name: string; pairedAt: number; lastSeen: number | null }[];
  code: string | null;
  codeLeft: number | null;
}

/** A PC on the network that is sharing its library. */
export interface FoundPc {
  name: string;
  host: string;
  port: number;
  version: string;
  protocol: number;
}

export const api = {
  listPodcasts: () => lib<Podcast[]>("list_podcasts"),
  getPodcast: (id: number) => lib<Podcast | null>("get_podcast", { id }),
  podcastEpisodes: (podcastId: number, unplayedOnly: boolean, oldestFirst: boolean, offset: number, limit: number) =>
    lib<Episode[]>("podcast_episodes", { podcastId, unplayedOnly, oldestFirst, offset, limit }),
  latest: (offset: number, limit: number) => lib<Episode[]>("latest_episodes", { offset, limit }),
  /** The Inbox, or what was dismissed from it. `before` is [pubDate, id] of the last episode already loaded. */
  inbox: (dismissed: boolean, before: [number, number] | null, limit: number, days: number | null = null) =>
    lib<Episode[]>("inbox", { dismissed, before, limit, days }),
  inboxCount: (days: number | null = null) => lib<number>("inbox_count", { days }),
  setDismissed: (ids: number[], dismissed: boolean) => lib<void>("set_dismissed", { ids, dismissed }),
  /** Dismisses everything in the Inbox published in [from, to), optionally from one podcast. Returns the ids. */
  dismissInbox: (from: number, to: number, podcastId: number | null = null, days: number | null = null) =>
    lib<number[]>("dismiss_inbox", { from, to, podcastId, days }),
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
  // Sharing this PC's library, and using another PC's.
  libraryStatus: () => invoke<LibraryStatus>("remote_status"),
  findPcs: () => invoke<FoundPc[]>("remote_find"),
  pair: (host: string, code: string, copySettings: boolean) => invoke<LibraryStatus>("remote_pair", { host, code, copySettings }),
  disconnect: () => invoke<LibraryStatus>("remote_disconnect"),
  sharing: () => invoke<Sharing>("sharing_info"),
  sharingCode: () => invoke<Sharing>("sharing_code"),
  sharingForget: (id: string) => invoke<Sharing>("sharing_forget", { id }),
  // Copies kept on this PC of episodes and books from another PC's library.
  keptList: () => invoke<KeptList>("kept_list"),
  keep: (kind: KeptKind, id: number) => invoke<void>("keep", { kind, id }),
  unkeep: (kind: KeptKind, id: number) => invoke<void>("unkeep", { kind, id }),
  unkeepAll: () => invoke<void>("unkeep_all"),
};

export type KeptKind = "episode" | "book";

export interface KeptList {
  episodes: number[];
  books: number[];
  /** Copies being made ("e12" for an episode, "b3" for a book), and how far along: 0 to 1. */
  busy: Record<string, number>;
  bytes: number;
}
