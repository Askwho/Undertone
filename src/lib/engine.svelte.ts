// The playback engine. Lives in the main window (which hides to the tray rather than
// closing), so audio keeps going while the window is out of sight.

import { listen } from "@tauri-apps/api/event";
import {
  api,
  mediaUrl,
  type Analysis,
  type Book,
  type BookChapter,
  type BookDetail,
  type BookFile,
  type Chapter,
  type Episode,
  type MixState,
  type PlayerCommand,
  type PlayerState,
  type TrimLevel,
} from "./api";
import { bookById, notify, podcastById, ui } from "./store.svelte";

export const player = $state({
  /**
   * What the player has loaded: a podcast episode, or (while `book` is set) a stand-in
   * for the file of the audiobook that is playing, whose id is the file's, negated.
   * `position` and `duration` are always within that one file.
   */
  episode: null as Episode | null,
  /** The audiobook being played, with its files and chapters. */
  book: null as BookDetail | null,
  /** Which of the book's files is playing. */
  fileIdx: 0,
  /** Which of the book's chapters you are in. */
  chapterIdx: 0,
  playing: false,
  buffering: false,
  position: 0,
  duration: 0,
  speed: 1,
  volume: 0.85,
  error: null as string | null,
  liftDb: 0,
  duckDb: 0,
  /** Silence trimming chosen for this episode's podcast. */
  trim: "off" as TrimLevel,
  /** Pauses are actually being shortened (the audio has been listened to ahead). */
  trimming: false,
  /** Why nothing is being trimmed yet, when a level is chosen. */
  trimNote: "",
  /** Seconds of pauses this episode loses at the chosen level (estimated until fully analysed). */
  saved: 0,
  /** Speed including the trimmed pauses. */
  effSpeed: 1,
  /** Loudness correction in dB that brings this episode to the common level. */
  levelDb: 0,
  chapters: [] as Chapter[],
  chapter: -1,
  sleep: null as null | "episode" | { at: number; minutes: number },
  /** Seconds until the sleep timer pauses; -1 at the end of the episode. */
  sleepLeft: null as number | null,
});

/**
 * The two things you listen to, and where each was left: the podcast episode and the
 * audiobook. One is in the player; switching brings back the other, where you left it.
 */
export const decks = $state({
  episode: null as Episode | null,
  book: null as Book | null,
});

/**
 * What the player shows. A podcast episode is shown whole. An audiobook is shown a
 * chapter at a time (a scrubber across thirty hours is no use), with the book's own
 * progress beside it.
 */
export const now = {
  /** The chapter of the audiobook you are in. */
  get chapter(): BookChapter | null {
    return player.book?.chapters[player.chapterIdx] ?? null;
  },
  /** Seconds into the audiobook as a whole. */
  get bookPos(): number {
    const d = player.book;
    return d ? (d.files[player.fileIdx]?.offset ?? 0) + player.position : 0;
  },
  /** Where the scrubber starts, in seconds of the book. */
  get base(): number {
    return this.chapter?.at ?? 0;
  },
  get pos(): number {
    return player.book ? clamp(this.bookPos - this.base, 0, this.dur) : player.position;
  },
  get dur(): number {
    const d = player.book;
    return d ? (this.chapter?.duration ?? d.book.duration) : player.duration;
  },
  /** Listening time left in what the scrubber shows, at the speed you actually get. */
  get left(): number {
    return player.book ? Math.max(0, this.dur - this.pos) / (player.effSpeed || player.speed || 1) : engine.remaining(player.position);
  },
  /** Listening time left in the whole audiobook. */
  get bookLeft(): number {
    const d = player.book;
    return d ? Math.max(0, d.book.duration - this.bookPos) / (player.effSpeed || player.speed || 1) : 0;
  },
  /** What switching would bring back: the other deck. */
  get other(): { kind: "book" | "podcast"; title: string } | null {
    if (player.book) {
      const ep = decks.episode && !decks.episode.played ? decks.episode : ui.queue[0];
      return ep ? { kind: "podcast", title: ep.title } : null;
    }
    return decks.book && !decks.book.finished ? { kind: "book", title: decks.book.title } : null;
  },
};

/** How far to go back when picking something up again, by how long you were away. */
function rewindFor(awaySeconds: number): number {
  return awaySeconds < 8 ? 0 : awaySeconds < 60 ? 3 : awaySeconds < 600 ? 8 : awaySeconds < 3600 ? 15 : 25;
}

/** One file of an audiobook, in the shape the player loads. */
function fileAsEpisode(d: BookDetail, f: BookFile): Episode {
  return {
    id: -f.id,
    podcastId: -d.book.id,
    podcastTitle: d.book.title,
    guid: "",
    title: f.title,
    pubDate: 0,
    duration: f.duration,
    url: "",
    mime: null,
    size: null,
    imageUrl: null,
    position: 0,
    played: false,
    lastPlayedAt: null,
    downloaded: true,
    queuePos: null,
    link: null,
    dismissed: false,
  };
}

/** How each trimming level treats a pause: the shortest it touches, and how much it leaves. */
export const TRIM: Record<Exclude<TrimLevel, "off">, { min: number; keep: number }> = {
  mild: { min: 0.6, keep: 0.36 },
  medium: { min: 0.4, keep: 0.24 },
  max: { min: 0.26, keep: 0.14 },
};
export const TRIM_LEVELS: TrimLevel[] = ["off", "mild", "medium", "max"];
export const SPEED_MIN = 0.5;
export const SPEED_MAX = 3;

/** Every episode is brought to this loudness (the usual podcast standard). */
const TARGET_LUFS = -16;

const dbToGain = (db: number) => Math.pow(10, db / 20);
const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

/** Index of the first value greater than x in a sorted array. */
function firstAfter(arr: number[], x: number): number {
  let lo = 0;
  let hi = arr.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (arr[mid] > x) hi = mid;
    else lo = mid + 1;
  }
  return lo;
}

class Engine {
  audio = new Audio();
  ctx: AudioContext | null = null;
  norm: GainNode | null = null;
  dry: GainNode | null = null;
  wet: GainNode | null = null;
  userGain: GainNode | null = null;
  autoGain: GainNode | null = null;
  fade: GainNode | null = null;
  pausedAt = 0;
  lastSave = 0;
  lastReport = 0;
  pendingSeek: number | null = null;
  volumeSaveTimer: number | undefined;
  /** The volume to come back to when unmuting. */
  beforeMute = 0.8;
  loadToken = 0;
  finishing = false;
  /** The loudness the audiobook is levelled from: one figure for the whole book. */
  private bookLoudness: number | null = null;
  /** When the listener last moved the position themselves. */
  private seekedAt = 0;
  /** The seek in flight is the player going to where a file was left, on loading it. */
  private restoring = false;
  /**
   * A new item is being opened but the old file is still in the player (while asking
   * the library about the new one): nothing the old file does counts for the new one.
   */
  private switching = 0;

  // What the analyser has told us about the current episode.
  private ana = { sil: [] as number[], state: "none" as Analysis["state"], upTo: 0, exact: false, remux: false, loudness: null as number | null };
  private anaBusy = false;
  private anaAgain = false;
  /** Playing the repackaged (MP4) form of the file, which always seeks exactly. */
  private repackaged = false;
  // The trimming plan: jump from skipFrom[i] to skipTo[i]; cum[i] is the time removed by the first i jumps.
  private skipFrom: number[] = [];
  private skipTo: number[] = [];
  private cum: number[] = [0];
  private skipTimer: number | undefined;
  private skipGuard: number | undefined;
  /** A trimming jump is in flight (so its seek isn't treated as the listener's). */
  private skipping = false;

  private stats = { listened: 0, speedSaved: 0, trimSaved: 0 };
  private lastTick = 0;
  private lastFlush = Date.now();

  constructor() {
    const a = this.audio;
    a.crossOrigin = "anonymous";
    a.preload = "auto";
    a.addEventListener("play", () => {
      player.playing = true;
      this.lastTick = 0;
      this.report();
      this.armTrim();
    });
    a.addEventListener("pause", () => {
      player.playing = false;
      this.pausedAt = Date.now();
      clearTimeout(this.skipTimer);
      this.lastTick = 0;
      this.save();
      this.flushStats();
      this.report();
    });
    a.addEventListener("waiting", () => {
      if (this.skipping) return;
      player.buffering = true;
      this.report();
    });
    const flowing = () => {
      if (player.buffering) {
        player.buffering = false;
        this.report();
      }
    };
    a.addEventListener("playing", flowing);
    a.addEventListener("canplay", flowing);
    a.addEventListener("loadedmetadata", () => {
      if (isFinite(a.duration) && a.duration > 0) player.duration = a.duration;
      if (this.pendingSeek != null) {
        const at = this.pendingSeek;
        this.pendingSeek = null;
        // An episode left within its last seconds starts over; a file of a book is
        // entered exactly where asked, however near its end.
        if (at > 0 && at < a.duration - (player.book ? 0.3 : 3)) {
          // Going to where it was left isn't the listener moving: nothing to save.
          this.restoring = true;
          a.currentTime = at;
        }
      }
      a.playbackRate = player.speed;
      this.totals();
      this.report();
    });
    a.addEventListener("durationchange", () => {
      if (isFinite(a.duration) && a.duration > 0) {
        player.duration = a.duration;
        this.totals();
      }
    });
    a.addEventListener("timeupdate", () => this.tick());
    a.addEventListener("seeked", () => {
      player.position = a.currentTime;
      this.syncChapter(false);
      if (this.skipping) {
        // Our own jump over a pause: carry on quietly.
        this.skipping = false;
        clearTimeout(this.skipGuard);
        this.armTrim();
        return;
      }
      if (this.restoring) this.restoring = false;
      else this.save();
      this.report();
      this.armTrim();
    });
    a.addEventListener("ratechange", () => {
      player.speed = a.playbackRate;
      this.totals();
      this.report();
      this.armTrim();
    });
    a.addEventListener("ended", () => {
      if (!this.switching) this.finished();
    });
    a.addEventListener("error", () => {
      if (!a.src || !player.episode) return;
      const code = a.error?.code;
      player.playing = false;
      player.buffering = false;
      this.skipping = false;
      const b = player.book?.book;
      player.error = b
        ? b.elsewhere && !b.kept
          ? `This book is on ${b.folder}, which can't be reached just now. Press play to try again, or keep a copy on this PC to play it while ${b.folder} is off.`
          : "This part of the book couldn't be opened. Its file may have moved or changed: rescan from Audiobooks, then press play."
        : code === MediaError.MEDIA_ERR_SRC_NOT_SUPPORTED
          ? "This episode couldn't be opened. The host may be down, or the file format isn't supported."
          : "Playback stopped because the episode couldn't be downloaded. Check your connection and press play to try again.";
      this.report();
    });
  }

  private graph() {
    if (this.ctx) return;
    const ctx = new AudioContext({ latencyHint: "playback" });
    const src = ctx.createMediaElementSource(this.audio);

    // Levelling: every episode arrives at the same loudness, so one volume
    // setting suits them all and the processing below behaves the same for each.
    this.norm = ctx.createGain();
    src.connect(this.norm);

    // Voice clarity: gentle compression evens out quiet guests and loud laughs, so
    // the podcast stays intelligible over game audio without riding the volume.
    const comp = ctx.createDynamicsCompressor();
    comp.threshold.value = -28;
    comp.knee.value = 10;
    comp.ratio.value = 3.5;
    comp.attack.value = 0.008;
    comp.release.value = 0.3;
    const makeup = ctx.createGain();
    makeup.gain.value = dbToGain(6);

    this.dry = ctx.createGain();
    this.wet = ctx.createGain();
    this.norm.connect(this.dry);
    this.norm.connect(comp);
    comp.connect(makeup);
    makeup.connect(this.wet);

    this.userGain = ctx.createGain();
    this.dry.connect(this.userGain);
    this.wet.connect(this.userGain);

    // Automatic adjustments: lift over loud game moments, duck under voice chat.
    this.autoGain = ctx.createGain();
    this.userGain.connect(this.autoGain);

    // The sleep timer fades out here.
    this.fade = ctx.createGain();
    this.autoGain.connect(this.fade);

    // A limiter so lifts never clip.
    const lim = ctx.createDynamicsCompressor();
    lim.threshold.value = -1.5;
    lim.knee.value = 0;
    lim.ratio.value = 20;
    lim.attack.value = 0.002;
    lim.release.value = 0.12;
    this.fade.connect(lim);
    lim.connect(ctx.destination);

    this.ctx = ctx;
    this.applyClarity();
    this.applyVolume(true);
    this.applyLevel(true);
  }

  applyClarity() {
    if (!this.ctx || !this.dry || !this.wet) return;
    const on = ui.settings?.voiceClarity ?? true;
    const t = this.ctx.currentTime;
    this.dry.gain.setTargetAtTime(on ? 0 : 1, t, 0.05);
    this.wet.gain.setTargetAtTime(on ? 1 : 0, t, 0.05);
  }

  private applyVolume(instant = false) {
    if (!this.ctx || !this.userGain) return;
    const g = player.volume * player.volume;
    if (instant) this.userGain.gain.value = g;
    else this.userGain.gain.setTargetAtTime(g, this.ctx.currentTime, 0.04);
  }

  /** Sets the gain that brings this episode to the common loudness. */
  private applyLevel(instant = false) {
    const on = ui.settings?.levelLoudness ?? true;
    // A book keeps one level from cover to cover, so chapters don't step up and down.
    if (player.book && this.bookLoudness == null && this.ana.state === "done") this.bookLoudness = this.ana.loudness;
    const l = (player.book ? this.bookLoudness : null) ?? this.ana.loudness;
    const db = on && l != null ? clamp(TARGET_LUFS - l, -10, 10) : 0;
    player.levelDb = Math.round(db * 10) / 10;
    if (!this.ctx || !this.norm) return;
    if (instant || this.audio.paused) this.norm.gain.value = dbToGain(db);
    else this.norm.gain.setTargetAtTime(dbToGain(db), this.ctx.currentTime, 0.6);
  }

  /** Call when settings change, so the playing episode follows them. */
  applySettings() {
    this.applyClarity();
    this.applyLevel();
    const ep = player.episode;
    if (ep) {
      const own = player.book ? player.book.book.trim : podcastById(ep.podcastId)?.trim;
      const level = own ?? ui.settings?.trimSilence ?? "off";
      if (level !== player.trim) {
        player.trim = level;
        this.plan();
        this.report();
      }
    }
  }

  onMix(m: MixState) {
    ui.mix = m;
    const s = ui.settings;
    let lift = 0;
    if (s?.liftEnabled && m.game && player.playing) {
      // Game peak envelope from about -36 dBFS (quiet) to -8 dBFS (loud).
      lift = clamp((m.game.levelDb + 36) / 28, 0, 1) * s.liftMaxDb;
    }
    const duck = s?.duckVoiceChat && m.voiceActive ? -s.duckDb : 0;
    lift = Math.round(lift * 2) / 2;
    if (lift === player.liftDb && duck === player.duckDb) return;
    const goingDown = lift + duck < player.liftDb + player.duckDb;
    player.liftDb = lift;
    player.duckDb = duck;
    if (this.ctx && this.autoGain) {
      // Duck fast so the first words of a teammate aren't masked; recover slowly.
      this.autoGain.gain.setTargetAtTime(dbToGain(lift + duck), this.ctx.currentTime, goingDown ? 0.06 : 0.6);
    }
  }

  // ---------- silence trimming ----------

  private resetAnalysis() {
    this.ana = { sil: [], state: "none", upTo: 0, exact: false, remux: false, loudness: null };
    this.repackaged = false;
    this.skipping = false;
    clearTimeout(this.skipTimer);
    clearTimeout(this.skipGuard);
    this.skipFrom = [];
    this.skipTo = [];
    this.cum = [0];
    player.trimming = false;
    player.trimNote = "";
    player.saved = 0;
    player.effSpeed = player.speed;
  }

  /** Takes in what the analyser knows. Returns false if it doesn't follow on from what we hold. */
  private applyAnalysis(s: Analysis): boolean {
    const a = this.ana;
    if (s.from === 0) a.sil = s.silences.slice();
    else if (s.from === a.sil.length) for (const v of s.silences) a.sil.push(v);
    else return false;
    a.state = s.state;
    a.upTo = s.upTo;
    a.remux = s.remux;
    a.exact = this.repackaged || s.exact;
    if (s.loudness != null) a.loudness = s.loudness;
    // A book's chapters come from the library, across all its files.
    if (s.chapters.length && !player.chapters.length && !player.book) player.chapters = s.chapters;
    this.applyLevel();
    this.plan();
    return true;
  }

  private async refreshAnalysis() {
    const ep = player.episode;
    if (!ep) return;
    if (this.anaBusy) {
      this.anaAgain = true;
      return;
    }
    this.anaBusy = true;
    const token = this.loadToken;
    try {
      let snap = await api.analysis(ep.id, this.ana.sil.length);
      if (token === this.loadToken && !this.applyAnalysis(snap)) {
        snap = await api.analysis(ep.id, 0);
        if (token === this.loadToken) this.applyAnalysis(snap);
      }
      if (token === this.loadToken && snap.state === "done") {
        if (!player.chapters.length && !player.book) this.loadChapters(ep.id, token);
        // A file that couldn't be seeked exactly has now been repackaged: switch to
        // that form at a moment the listener won't notice.
        if (snap.remux && !this.repackaged && this.audio.paused && !player.error) this.repackage(this.audio.currentTime || player.position, false);
      }
    } catch {
      /* the next change will try again */
    }
    this.anaBusy = false;
    if (this.anaAgain) {
      this.anaAgain = false;
      this.refreshAnalysis();
    }
  }

  /** Reloads the current episode in its repackaged form, at the same place. */
  private repackage(at: number, autoplay: boolean) {
    const ep = player.episode;
    if (!ep) return;
    this.repackaged = true;
    this.ana.exact = true;
    this.pendingSeek = at;
    player.position = at;
    this.audio.defaultPlaybackRate = player.speed;
    this.audio.playbackRate = player.speed;
    this.audio.src = mediaUrl(ep.id, true);
    this.plan();
    if (autoplay) this.audio.play().catch(() => {});
  }

  /** Works out which pauses to jump over at the current level. */
  private plan() {
    const level = player.trim;
    const a = this.ana;
    const from: number[] = [];
    const to: number[] = [];
    const cum = [0];
    const usable = level !== "off" && a.exact;
    if (usable) {
      const { min, keep } = TRIM[level];
      // More is kept before speech resumes than after it stops: the soft
      // beginnings of words matter more than their tails.
      const lead = keep * 0.4;
      const tail = keep * 0.6;
      for (let i = 0; i + 1 < a.sil.length; i += 2) {
        const s = a.sil[i];
        const e = a.sil[i + 1];
        if (e - s >= min) {
          from.push(s + lead);
          to.push(e - tail);
          cum.push(cum[cum.length - 1] + (e - tail - (s + lead)));
        }
      }
    }
    this.skipFrom = from;
    this.skipTo = to;
    this.cum = cum;
    player.trimming = usable && a.state !== "none" && a.state !== "failed";
    player.trimNote =
      level === "off" || player.trimming
        ? ""
        : a.state === "failed"
          ? "This episode's audio can't be read ahead, so its pauses are left alone."
          : a.state === "none"
            ? "Pauses are trimmed once the episode starts downloading."
            : a.state === "running"
              ? "Listening ahead to find the pauses…"
              : a.remux
                ? "Trimming starts after your next pause or skip."
                : "This file's timing is too loose to trim pauses safely.";
    this.totals();
    this.armTrim();
  }

  /** Updates the time saved and the effective speed. */
  private totals() {
    const a = this.ana;
    const d = player.duration;
    const known = this.cum[this.cum.length - 1];
    let total = known;
    // While the analyser is still listening, assume the rest is like what it has heard.
    if (a.state === "running" && a.upTo > 120 && d > a.upTo) total += (known / a.upTo) * (d - a.upTo);
    player.saved = player.trimming ? total : 0;
    player.effSpeed = d > player.saved + 1 ? (player.speed * d) / (d - player.saved) : player.speed;
  }

  /** Listening time left, at the current speed and with pauses trimmed. */
  remaining(pos = player.position): number {
    const d = player.duration;
    if (!d) return 0;
    let left = Math.max(0, d - pos);
    if (player.trimming) {
      const ahead = player.saved - this.cum[firstAfter(this.skipTo, pos)];
      left -= clamp(ahead, 0, left);
    }
    return left / (player.speed || 1);
  }

  /** Arranges the next jump over a pause. */
  private armTrim() {
    clearTimeout(this.skipTimer);
    if (!player.trimming || this.skipping || this.pendingSeek != null) return;
    const a = this.audio;
    if (a.paused || a.seeking || !this.skipTo.length) return;
    const rate = a.playbackRate || 1;
    const t = a.currentTime;
    for (let i = firstAfter(this.skipTo, t + 0.03); i < this.skipTo.length; i++) {
      const from = this.skipFrom[i];
      const to = this.skipTo[i];
      const wait = ((from - t) / rate) * 1000;
      if (wait > 4) {
        this.skipTimer = window.setTimeout(() => this.armTrim(), wait);
        return;
      }
      // We're at (or inside) this pause. A jump costs a few hundredths of a second
      // of dead air, so tiny ones aren't worth making.
      if ((to - Math.max(t, from)) / rate > 0.05) {
        this.jump(Math.max(t, from), to, rate);
        return;
      }
    }
  }

  private jump(from: number, to: number, rate: number) {
    this.skipping = true;
    this.stats.trimSaved += (to - from) / rate;
    this.audio.currentTime = to;
    // If the jump stalls (data not there yet), show it as buffering.
    clearTimeout(this.skipGuard);
    this.skipGuard = window.setTimeout(() => {
      if (!this.skipping) return;
      this.skipping = false;
      if (this.audio.readyState < 3 && !this.audio.paused) {
        player.buffering = true;
        this.report();
      }
    }, 600);
  }

  // ---------- state ----------

  private tick() {
    const a = this.audio;
    if (this.pendingSeek != null) return;
    player.position = a.currentTime;
    const now = Date.now();
    const ep = player.episode;

    if (player.playing && !player.buffering) {
      const mono = performance.now();
      const dt = this.lastTick ? (mono - this.lastTick) / 1000 : 0;
      this.lastTick = mono;
      if (dt > 0 && dt < 2) {
        if (!player.book && ep?.id === this.onDeck.id) this.onDeck.listened += dt;
        this.stats.listened += dt;
        this.stats.speedSaved += dt * (a.playbackRate - 1);
      }
      if (now - this.lastFlush > 60_000) this.flushStats();
    }

    if (player.chapters.length) {
      const c = player.chapters;
      let i = c.length - 1;
      while (i >= 0 && c[i].start > a.currentTime + 0.25) i--;
      player.chapter = i;
    }
    if (player.book) {
      if (this.syncChapter(true)) return;
      this.warmNextFile();
    }

    this.tickSleep();

    // Skip the outro: treat the last stretch as finished.
    if (ep && player.playing) {
      const outro = podcastById(ep.podcastId)?.skipOutro ?? 0;
      const d = player.duration;
      if (outro > 0 && d > outro + 60 && a.currentTime >= d - outro) {
        this.finished();
        return;
      }
    }

    if (now - this.lastReport > 1000) this.report();
    if (player.playing && now - this.lastSave > 5000) this.save();
    // A safety net: the trimming timer is the precise one.
    if (player.trimming && !this.skipping) this.armTrim();
  }

  snapshot(): PlayerState {
    const ep = player.episode;
    const d = player.book;
    const pod = ep && !d ? podcastById(ep.podcastId) : undefined;
    const other = now.other;
    return {
      episodeId: d ? null : (ep?.id ?? null),
      podcastId: d ? null : (ep?.podcastId ?? null),
      title: d ? (now.chapter?.title ?? ep?.title ?? "") : (ep?.title ?? ""),
      podcastTitle: ep?.podcastTitle ?? "",
      artUrl: d ? null : (ep?.imageUrl ?? pod?.imageUrl ?? null),
      playing: player.playing,
      buffering: player.buffering,
      position: now.pos,
      duration: now.dur,
      speed: player.speed,
      volume: player.volume,
      error: player.error,
      nextTitle: ui.queue.find((e) => e.id !== ep?.id)?.title ?? null,
      liftDb: player.liftDb,
      duckDb: player.duckDb,
      effSpeed: player.effSpeed,
      trim: player.trim,
      trimming: player.trimming,
      sleepLeft: player.sleepLeft,
      chapter: !d && player.chapter >= 0 ? (player.chapters[player.chapter]?.title ?? null) : null,
      bookId: d?.book.id ?? null,
      bookPosition: d ? now.bookPos : 0,
      bookDuration: d?.book.duration ?? 0,
      bookFile: d?.files[player.fileIdx]?.id ?? null,
      bookOffset: d ? player.position : 0,
      swapKind: other?.kind ?? null,
      swapTitle: other?.title ?? null,
    };
  }

  report() {
    this.lastReport = Date.now();
    api.reportState(this.snapshot()).catch(() => {});
  }

  save() {
    const ep = player.episode;
    // A finished episode has been reset to the start; don't write its end position back.
    if (!ep || this.switching || this.pendingSeek != null || ep.played || this.audio.ended) return;
    this.lastSave = Date.now();
    const pos = this.audio.currentTime || player.position;
    if (player.book) return this.saveBook(pos);
    ep.position = pos;
    ep.lastPlayedAt = Math.floor(Date.now() / 1000);
    api.saveProgress(ep.id, pos, player.duration || null).catch(() => {});
  }

  /** Keeps your place in the audiobook: which file, and how far into it. */
  private saveBook(within: number) {
    const d = player.book;
    const f = d?.files[player.fileIdx];
    if (d && f) this.saveBookAt(d, f, within);
  }

  private saveBookAt(d: BookDetail, f: BookFile, within: number) {
    if (d.book.finished) return;
    this.lastSave = Date.now();
    const at = f.offset + within;
    const stamp = Math.floor(Date.now() / 1000);
    d.book.position = at;
    d.book.lastPlayedAt = stamp;
    // The shelf's copy of the book follows, so its progress bar moves as you listen.
    const shelved = bookById(d.book.id);
    if (shelved) {
      shelved.position = at;
      shelved.lastPlayedAt = stamp;
    }
    api.saveBookProgress(d.book.id, at, f.id, within).catch(() => {});
  }

  /**
   * Works out which chapter of the audiobook the position is in. While playing
   * (`natural`), running on into the next chapter is where a sleep timer set to "end
   * of chapter" stops: returns true if it did.
   */
  private syncChapter(natural: boolean): boolean {
    const d = player.book;
    if (!d || !d.chapters.length) return false;
    // A touch ahead, so a chapter's first words count as that chapter; but never past
    // the end of the file that is playing (the next file's chapters aren't here yet).
    const f = d.files[player.fileIdx];
    const at = f ? Math.min(now.bookPos + 0.2, f.offset + Math.max(0, f.duration - 0.05)) : now.bookPos;
    const c = d.chapters;
    let i = clamp(player.chapterIdx, 0, c.length - 1);
    if (!(c[i].at <= at && (i + 1 >= c.length || c[i + 1].at > at))) {
      let lo = 0;
      let hi = c.length - 1;
      while (lo < hi) {
        const mid = (lo + hi + 1) >> 1;
        if (c[mid].at <= at) lo = mid;
        else hi = mid - 1;
      }
      i = lo;
    }
    if (i === player.chapterIdx) return false;
    const was = player.chapterIdx;
    player.chapterIdx = i;
    // (A chapter that ends with its file is stopped at by bookFileEnded instead.)
    if (natural && i === was + 1 && player.sleep === "episode" && player.playing && Date.now() - this.seekedAt > 1500) {
      this.setSleep(null);
      this.pause();
      notify("The sleep timer paused at the end of the chapter.");
      return true;
    }
    this.report();
    return false;
  }

  /** Near the end of one file of a book, has the next one listened to ahead of time. */
  private warmed = 0;
  private warmNextFile() {
    const d = player.book;
    const next = d?.files[player.fileIdx + 1];
    if (!d || !next || this.warmed === next.id) return;
    if (player.duration > 0 && player.duration - player.position < 90) {
      this.warmed = next.id;
      api.analysis(-next.id, 0).catch(() => {});
    }
  }

  private flushStats() {
    const s = this.stats;
    this.lastFlush = Date.now();
    if (s.listened < 1 && s.trimSaved < 0.5) return;
    this.stats = { listened: 0, speedSaved: 0, trimSaved: 0 };
    api.addStats(s).catch(() => {});
  }

  /**
   * Loads a podcast episode. `rewind` backs up a little if it has been a while since
   * it was last heard (coming back to it after a restart, or from the audiobook).
   */
  async load(ep: Episode, opts: { autoplay: boolean; at?: number; rewind?: boolean; keep?: boolean }) {
    const token = ++this.loadToken;
    this.intent++;
    // Playing, the place moves on: write it. Paused, it was written when it paused or
    // was moved, and writing it again could undo listening done since on another PC.
    if (player.episode && player.episode.id !== ep.id && player.playing) this.save();
    // The episode this one takes the place of: in the player, or waiting behind the
    // audiobook. (Not one that was still being opened when this pick overtook it.)
    const left = decks.episode && decks.episode.id !== ep.id && decks.episode.id !== this.opening ? decks.episode : null;
    const reached = left && !player.book && player.episode?.id === left.id ? player.position : 0;
    const was = this.onDeck;
    // Whether it is worth keeping, where that is known: it came from Up next, already
    // had a place when it was loaded, or has been listened to since.
    const worth = left && was.id === left.id ? was.queued || was.begun || was.listened > 5 : null;
    // One that has just played to its end is done with, though the library may not
    // have been told so yet.
    const ended = this.finishing && !player.book && player.episode?.id === left?.id;
    const kept = opts.keep && left && !ended ? this.queueWork(() => this.keepWaiting(left.id, reached, worth)) : null;
    this.opening = ep.id;
    // (Coming back to the same episode from the audiobook, what was known of it stands.)
    if (was.id !== ep.id) {
      const queued = ep.queuePos != null || ui.queue.some((q) => q.id === ep.id);
      this.onDeck = { id: ep.id, queued, begun: !ep.played && ep.position > 5, listened: 0 };
    }
    this.flushStats();
    const pod = podcastById(ep.podcastId);
    player.book = null;
    this.bookLoudness = null;
    player.episode = ep;
    decks.episode = ep;
    player.error = null;
    player.duration = ep.duration ?? 0;
    let at = opts.at ?? (ep.played ? 0 : ep.position);
    // Skip this podcast's intro when starting an episode afresh.
    const intro = pod?.skipIntro ?? 0;
    if (opts.at == null && intro > 0 && at < intro && (!ep.duration || ep.duration > intro + 60)) at = intro;
    // Coming back to it after a while: starting to play goes back a little. If it is
    // only being loaded, it stays where it was until play is pressed.
    const heard = opts.rewind && at > 0 && ep.lastPlayedAt ? ep.lastPlayedAt * 1000 : 0;
    if (heard && opts.autoplay && ui.settings?.smartRewind) at = Math.max(0, at - rewindFor((Date.now() - heard) / 1000));
    player.position = at;
    player.speed = pod?.speed ?? ui.settings?.defaultSpeed ?? 1;
    player.trim = pod?.trim ?? ui.settings?.trimSilence ?? "off";
    if (!(await this.begin(ep, at, opts.autoplay, token))) return;
    this.opening = 0;
    if (heard && !opts.autoplay) this.pausedAt = heard;
    this.loadChapters(ep.id, token);
    // Up next follows by itself: playing doesn't wait for it, or fail with it.
    this.queueWork(() => this.tidyQueue(ep, kept));
    if (ep.played) {
      api.setPlayed(ep.id, false).catch(() => {});
      ep.played = false;
    }
    if (opts.autoplay) await this.play();
    this.report();
  }

  /**
   * Counts what the listener has asked for. Choosing something means asking the library
   * about it first, and the answers can come back out of order: one that arrives after
   * a later choice was made is dropped, so the last thing picked is what plays.
   */
  private intent = 0;
  /** The episode a load is still opening: it hasn't begun to play, so it was never left. */
  private opening = 0;
  /**
   * What is known of the episode on the podcast deck, for deciding whether it is kept
   * when the listener turns away from it: whether it was taken from Up next, whether it
   * already had a place when it was loaded, and for how long it has been heard since
   * (time spent playing: a skipped intro or a jump along it is not listening).
   */
  private onDeck = { id: 0, queued: false, begun: false, listened: 0 };
  /** The changes a load makes to Up next, one after another in the order they were asked for. */
  private queueJobs: Promise<unknown> = Promise.resolve();

  /**
   * Runs a change to Up next after those asked for before it. Each takes a moment to
   * reach the library, and two under way at once could finish in either order: an
   * episode put back by the latest pick must not be taken out again by the one before.
   */
  private queueWork<T>(job: () => Promise<T>): Promise<T> {
    const run = this.queueJobs.then(job, job);
    this.queueJobs = run.catch(() => {});
    return run;
  }

  /**
   * Puts the episode the listener turned away from at the top of Up next, so that
   * picking something else never loses it: it carries on after the one picked.
   * `reached` is how far the player had got with it, `worth` whether it is known to be
   * worth keeping (null: go by the place the library has for it). Returns it if it
   * went in.
   *
   * It is kept if it came from Up next or has been listened to. One picked by a slip of
   * the mouse a moment ago is neither. Nor is one marked played since it was loaded, or
   * left in its last moments (its skipped outro, or the few seconds that would only
   * start it over).
   */
  private async keepWaiting(id: number, reached: number, worth: boolean | null): Promise<Episode | null> {
    try {
      const left = await api.episode(id);
      if (!left || left.played) return null;
      const at = Math.max(reached, left.position);
      if (!(worth ?? left.position > 5)) return null;
      const outro = podcastById(left.podcastId)?.skipOutro ?? 0;
      const d = left.duration ?? 0;
      if (d > 0 && at >= d - Math.max(3, d > outro + 60 ? outro : 0)) return null;
      ui.queue = await api.queueAdd(id, true);
      return left;
    } catch {
      // The library is out of reach. The episode keeps its place all the same.
      return null;
    }
  }

  /** Up next after a load: the episode that was left is back in it, the one loaded is out of it. */
  private async tidyQueue(ep: Episode, kept: Promise<Episode | null> | null) {
    try {
      // One change at a time, so the list shown is the one that results.
      const back = await kept;
      if (ep.queuePos != null || ui.queue.some((q) => q.id === ep.id)) ui.queue = await api.queueRemove(ep.id);
      // (Said only if it wouldn't take an Undo off the screen.)
      if (back && !ui.notice?.action) notify(`${back.title} will carry on after this one.`);
    } catch {
      /* the library is out of reach: Up next is as it was */
    }
  }

  /**
   * Points the player at one audio file (an episode, or a file of an audiobook), `at`
   * seconds in. False if another load has overtaken this one.
   */
  private async begin(ep: Episode, at: number, autoplay: boolean, token: number): Promise<boolean> {
    player.chapters = [];
    player.chapter = -1;
    this.resetAnalysis();
    this.pendingSeek = at;
    this.pausedAt = 0;
    this.finishing = false;

    // The analyser says which form of the file to play, and may already know its pauses.
    // (From another PC's library this goes over the network: don't wait long for it.)
    let snap: Analysis | null = null;
    this.switching = token;
    try {
      snap = await Promise.race([api.analysis(ep.id, 0), new Promise<null>((r) => setTimeout(() => r(null), 4000))]);
    } catch {
      /* play without it */
    }
    if (this.switching === token) this.switching = 0;
    if (token !== this.loadToken) return false;
    this.repackaged = snap?.state === "done" && snap.remux;
    if (snap) this.applyAnalysis(snap);
    else this.plan();

    if (!autoplay) {
      // Replacing the source stops playback without a pause event, so say so ourselves.
      this.audio.pause();
      player.playing = false;
    }
    this.audio.defaultPlaybackRate = player.speed;
    this.audio.playbackRate = player.speed;
    this.audio.src = mediaUrl(ep.id, this.repackaged);
    return true;
  }

  // ---------- audiobooks ----------

  /**
   * Loads an audiobook where you left it, or `at` seconds from its start. The podcast
   * episode in the player keeps its place and waits on its own deck.
   */
  async loadBook(id: number, opts: { autoplay: boolean; at?: number; rewind?: boolean }) {
    if (player.book?.book.id === id && opts.at == null) {
      if (opts.autoplay) await this.play();
      return;
    }
    const token = ++this.loadToken;
    this.intent++;
    if (player.playing) this.save();
    this.flushStats();
    this.switching = token;
    let failed: string | null = null;
    const d = await api.book(id).catch((e) => ((failed = String(e)), null));
    if (this.switching === token) this.switching = 0;
    if (token !== this.loadToken) return;
    if (failed) {
      // Most likely the PC whose library this is can't be reached.
      notify(failed);
      return;
    }
    if (!d || !d.files.length || d.book.missing) {
      notify("That book's files aren't where they were. Rescan from Audiobooks.");
      return;
    }
    if (d.book.finished) {
      // Hearing it again.
      d.book.finished = false;
      api.setBookFinished(id, false).catch(() => {});
      if (opts.at == null) d.book.position = 0;
    }
    let at = opts.at ?? d.book.position;
    // As for an episode: playing after a while away goes back a little; a book that is
    // only being loaded stays where it was until play is pressed.
    const heard = opts.at == null && opts.rewind && at > 0 && d.book.lastPlayedAt ? d.book.lastPlayedAt * 1000 : 0;
    if (heard && opts.autoplay && ui.settings?.smartRewind) at = Math.max(0, at - rewindFor((Date.now() - heard) / 1000));
    if (at >= d.book.duration - 2) at = 0;
    player.book = d;
    decks.book = d.book;
    this.bookLoudness = d.book.loudness;
    this.warmed = 0;
    player.speed = d.book.speed ?? ui.settings?.defaultSpeed ?? 1;
    player.trim = d.book.trim ?? ui.settings?.trimSilence ?? "off";
    await this.openBookAt(at, opts.autoplay, token, heard && !opts.autoplay ? heard : 0);
  }

  /** Plays an audiobook from a place in it (a chapter, a bookmark). */
  async playBookAt(id: number, at: number) {
    this.seekedAt = Date.now();
    const d = player.book;
    if (d?.book.id !== id) return this.loadBook(id, { autoplay: true, at });
    const target = clamp(at, 0, Math.max(0, d.book.duration - 0.5));
    if (this.locate(target).idx === player.fileIdx && !player.error) {
      this.seekTo(this.locate(target).within);
      // A place that was asked for is played from exactly, however long the pause was.
      this.pausedAt = 0;
      await this.play();
    }
    // In another file of the book: that file is opened playing. (Opening it and then
    // pressing play would play the old file for a moment, and leave the new one paused.)
    else await this.openBookAt(target, true);
  }

  /** Where the audiobook in the player is, in seconds from its start, as of this instant. */
  bookPosition(): number {
    const f = player.book?.files[player.fileIdx];
    return f ? f.offset + (this.pendingSeek ?? (this.audio.currentTime || player.position)) : 0;
  }

  /** Which file of the book holds a place in it, and how far into that file. */
  private locate(at: number): { idx: number; within: number } {
    const files = player.book?.files ?? [];
    let idx = 0;
    for (let i = 0; i < files.length; i++) if (files[i].offset <= at + 0.001) idx = i;
    const f = files[idx];
    return { idx, within: f ? clamp(at - f.offset, 0, Math.max(0, f.duration - 0.25)) : 0 };
  }

  /**
   * Opens the file of the loaded book that holds `at` seconds from its start. `heard`
   * is when the book was last listened to, if it is being loaded to wait (so that
   * pressing play goes back a little); otherwise this is the listener moving about.
   */
  private async openBookAt(at: number, autoplay: boolean, token = ++this.loadToken, heard = 0) {
    const d = player.book;
    if (!d) return;
    const { idx, within } = this.locate(at);
    const f = d.files[idx];
    const ep = fileAsEpisode(d, f);
    player.fileIdx = idx;
    player.episode = ep;
    player.error = null;
    player.duration = f.duration;
    player.position = within;
    this.syncChapter(false);
    if (!(await this.begin(ep, within, autoplay, token))) return;
    if (heard) this.pausedAt = heard;
    // Moving about in the book is a moment to note where you are; loading it to wait isn't.
    else this.saveBookAt(d, f, within);
    if (autoplay) await this.play();
    this.report();
  }

  /** Moves to a place in the audiobook, changing file if it is in another one. */
  seekBook(at: number) {
    const d = player.book;
    if (!d) return;
    const target = clamp(at, 0, Math.max(0, d.book.duration - 0.5));
    const { idx, within } = this.locate(target);
    this.seekedAt = Date.now();
    if (idx === player.fileIdx && !player.error) this.seekTo(within);
    else this.openBookAt(target, player.playing);
  }

  /**
   * Takes in the audiobook in the player as the library has it now. A book still being
   * made gains chapters between one scan and the next; without this the player would
   * go on believing the old last file ends the book. The file playing keeps its place.
   */
  async refreshBook() {
    const d = player.book;
    const cur = d?.files[player.fileIdx];
    if (!d || !cur) return;
    const fresh = await api.book(d.book.id).catch(() => null);
    if (!fresh || fresh.book.missing || player.book !== d || d.files[player.fileIdx] !== cur) return;
    const same =
      fresh.files.length === d.files.length &&
      fresh.chapters.length === d.chapters.length &&
      fresh.files.every((f, i) => f.id === d.files[i].id && Math.abs(f.duration - d.files[i].duration) < 0.5);
    if (same) return;
    const idx = fresh.files.findIndex((f) => f.id === cur.id);
    // The file playing is no longer part of it (the book was made again): it plays out
    // as it is, and the book is read afresh when it is next opened.
    if (idx < 0) return;
    // Where you are is the player's to say, not the library's.
    fresh.book.position = d.book.position;
    fresh.book.lastPlayedAt = d.book.lastPlayedAt;
    fresh.book.finished = d.book.finished;
    player.book = fresh;
    player.fileIdx = idx;
    if (decks.book?.id === fresh.book.id) decks.book = fresh.book;
    this.syncChapter(false);
    this.report();
  }

  /**
   * Says, later, whether the listener has put something else in the player or picked
   * something since now. What an ending sets in train (the next episode, the next
   * book, stopping) gives way to that.
   */
  private movedOn(): () => boolean {
    const token = this.loadToken;
    const intent = this.intent;
    return () => token !== this.loadToken || intent !== this.intent;
  }

  /** One file of the book has played to its end: on to the next, or the book is done. */
  private async bookFileEnded() {
    let d = player.book;
    if (this.finishing || !d) return;
    this.finishing = true;
    const stopHere = player.sleep === "episode";
    if (stopHere) this.setSleep(null);
    // As for an episode: what the listener opens meanwhile is theirs.
    const moved = this.movedOn();
    const ended = d.files[player.fileIdx];
    if (!d.files[player.fileIdx + 1]) {
      // The last file as far as the player knows. A book still being made may have
      // gained chapters since it was opened: ask before calling it finished.
      await this.refreshBook();
      if (moved()) return;
      d = player.book ?? d;
      const now = d.files[player.fileIdx];
      if (ended && now?.id === ended.id && now.duration > ended.duration + 1) {
        // The file itself has grown (a book kept in one file, made again with more in
        // it): carry on from where the old one ended.
        await this.openBookAt(now.offset + ended.duration, !stopHere);
        if (stopHere) notify("The sleep timer paused at the end of the chapter.");
        return;
      }
    }
    const next = d.files[player.fileIdx + 1];
    if (next) {
      await this.openBookAt(next.offset, !stopHere);
      if (stopHere) notify("The sleep timer paused at the end of the chapter.");
      return;
    }
    this.flushStats();
    await api.setBookFinished(d.book.id, true).catch(() => {});
    d.book.finished = true;
    d.book.position = 0;
    const shelved = bookById(d.book.id);
    if (shelved) {
      shelved.finished = true;
      shelved.position = 0;
    }
    if (moved()) return;
    const follow = stopHere ? null : await api.nextInSeries(d.book.id).catch(() => null);
    if (moved()) return;
    if (follow) {
      notify(`Finished ${d.book.title}. On to ${follow.title}${follow.series ? `, next in ${follow.series}` : ""}.`);
      await this.loadBook(follow.id, { autoplay: true });
      return;
    }
    // Nothing follows: the book rests at its start, ready to be heard again.
    notify(`You finished ${d.book.title}.`);
    await this.openBookAt(0, false);
  }

  /**
   * Switches between the two decks: from the audiobook to the podcast you left (or the
   * first thing in Up next), or from the podcast to the audiobook you were in. Each
   * picks up where it was, a few seconds back if it has been a while.
   */
  async swap() {
    const pick = ++this.intent;
    if (player.book) {
      let ep = decks.episode ? await api.episode(decks.episode.id).catch(() => null) : null;
      if (pick !== this.intent) return;
      if (!ep || ep.played) ep = ui.queue[0] ?? null;
      if (!ep) return notify("No podcast is waiting. Add episodes to Up next and one press brings you back to them.");
      await this.load(ep, { autoplay: true, rewind: true });
    } else {
      const id = decks.book && !decks.book.finished ? decks.book.id : ((await api.resumeState().catch(() => null))?.bookId ?? null);
      if (pick !== this.intent) return;
      if (id == null) return notify("No audiobook on the go yet. Start one from Audiobooks and one press brings you back to it.");
      await this.loadBook(id, { autoplay: true, rewind: true });
    }
  }

  private loadChapters(id: number, token: number) {
    api
      .chapters(id)
      .then((c) => {
        if (token === this.loadToken && c.length && !player.chapters.length) player.chapters = c;
      })
      .catch(() => {});
  }

  // ---------- one library, several PCs ----------

  /**
   * An episode or book has moved on in the library: on another PC sharing it, or here a
   * moment ago. If it is the one waiting in this player, paused, it moves too, so that
   * pressing play carries on from there rather than from where this PC left it. Returns
   * true if the book's file had to be opened afresh (which plays it, with `autoplay`).
   */
  private async follow(p: { kind: "podcast" | "book"; id: number; position: number; at: number }, autoplay = false): Promise<boolean> {
    if (player.playing || this.switching) return false;
    // Our own save or seek, echoed back: what is in the player is newer.
    if (Date.now() - this.lastSave < 4000 || Date.now() - this.seekedAt < 4000) return false;
    const heardAt = p.at * 1000;
    if (p.kind === "book") {
      const shelved = bookById(p.id);
      if (shelved) {
        shelved.position = p.position;
        shelved.lastPlayedAt = p.at;
      }
      const d = player.book;
      if (d?.book.id !== p.id) {
        if (decks.book?.id === p.id) {
          decks.book.position = p.position;
          decks.book.lastPlayedAt = p.at;
        }
        return false;
      }
      d.book.position = p.position;
      d.book.lastPlayedAt = p.at;
      if (Math.abs(this.bookPosition() - p.position) < 3) return false;
      const { idx, within } = this.locate(p.position);
      if (idx !== player.fileIdx || player.error) {
        await this.openBookAt(p.position, autoplay, ++this.loadToken, autoplay ? 0 : heardAt);
        return true;
      }
      this.moveTo(within);
    } else {
      const ep = player.book ? null : player.episode;
      if (ep?.id !== p.id) {
        if (decks.episode?.id === p.id) {
          decks.episode.position = p.position;
          decks.episode.lastPlayedAt = p.at;
        }
        return false;
      }
      ep.position = p.position;
      ep.lastPlayedAt = p.at;
      if (Math.abs((this.pendingSeek ?? (this.audio.currentTime || player.position)) - p.position) < 3) return false;
      this.moveTo(p.position);
    }
    // Pressing play goes back a little, counting from when it was last heard there.
    this.pausedAt = heardAt;
    this.report();
    return false;
  }

  /**
   * Another PC has put something else in its player. A paused one here takes it up, so
   * pressing play carries on with whatever was listened to last, wherever that was.
   */
  private async followDeck() {
    if (player.playing || this.switching) return;
    if (Date.now() - this.lastSave < 4000 || Date.now() - this.seekedAt < 4000) return;
    const last = await api.resumeState().catch(() => null);
    if (!last || player.playing || this.switching) return;
    const d = player.book;
    const here = d ? { kind: "book", id: d.book.id } : player.episode ? { kind: "podcast", id: player.episode.id } : null;
    const there = last.active === "book" ? last.bookId : last.active === "podcast" ? last.episodeId : null;
    if (there == null || (here && here.kind === last.active && here.id === there)) return;
    await this.restore();
  }

  /** Moves within the file in the player without counting it as the listener's seek. */
  private moveTo(at: number) {
    player.position = at;
    if (this.pendingSeek != null || this.audio.readyState === 0) {
      this.pendingSeek = at;
    } else {
      this.restoring = true;
      this.audio.currentTime = at;
    }
    this.syncChapter(false);
  }

  /**
   * Before carrying on after a while away: has the library moved on (on another PC)
   * since? Asks it, briefly. True if the player was reopened there and is playing.
   */
  private async catchUp(): Promise<boolean> {
    const ep = player.episode;
    if (!ep || !this.pausedAt || Date.now() - this.pausedAt < 20_000) return false;
    const d = player.book;
    const ask = d ? api.book(d.book.id).then((x) => x?.book ?? null) : api.episode(ep.id);
    const fresh = await Promise.race([ask, new Promise<null>((r) => setTimeout(() => r(null), 1500))]).catch(() => null);
    if (!fresh || fresh.lastPlayedAt == null || player.episode !== ep) return false;
    const mine = d ? d.book.lastPlayedAt : ep.lastPlayedAt;
    if (mine != null && fresh.lastPlayedAt <= mine + 2) return false;
    this.lastSave = 0;
    this.seekedAt = 0;
    return this.follow({ kind: d ? "book" : "podcast", id: d ? d.book.id : ep.id, position: fresh.position, at: fresh.lastPlayedAt }, true);
  }

  /**
   * Plays the episode the listener picked. The one it interrupts goes to the top of Up
   * next, to carry on with afterwards.
   */
  async playEpisode(id: number) {
    if (player.episode?.id === id) return this.play();
    await this.playFound(() => api.episode(id));
  }

  /**
   * Plays the episode a question to the library comes back with (the first unplayed of
   * a podcast, the top of Up next), as the listener's pick. The pick is counted from
   * the moment it was made, not from when the answer arrives, so a later pick wins.
   */
  async playFound(find: () => Promise<Episode | null | undefined>) {
    const pick = ++this.intent;
    const ep = await find();
    if (!ep || pick !== this.intent) return;
    if (!player.book && player.episode?.id === ep.id) return this.play();
    await this.load(ep, { autoplay: true, keep: true });
  }

  async play() {
    if (!player.episode) {
      // Nothing loaded: Up next, else the audiobook you were in.
      const next = ui.queue[0];
      if (next) return this.load(next, { autoplay: true });
      if (decks.book && !decks.book.finished) return this.loadBook(decks.book.id, { autoplay: true, rewind: true });
      return;
    }
    this.graph();
    if (this.ctx?.state === "suspended") await this.ctx.resume().catch(() => {});
    const ep = player.episode;
    const d = player.book;
    if (d?.book.finished) {
      // Playing a finished book again: it's in progress once more.
      d.book.finished = false;
      const shelved = bookById(d.book.id);
      if (shelved) shelved.finished = false;
      api.setBookFinished(d.book.id, false).catch(() => {});
    }
    if (ep.played) {
      // Replaying a finished episode: it's in progress again.
      ep.played = false;
      api.setPlayed(ep.id, false).catch(() => {});
      if (this.finishing) {
        // It ran to its end (or to its skipped outro) with nothing to follow: start over.
        this.finishing = false;
        if (this.pendingSeek == null && !player.error) this.audio.currentTime = 0;
      }
    }
    // A sleep timer that ran out while paused has done its job.
    if (player.sleep && player.sleep !== "episode" && player.sleep.at <= Date.now()) this.setSleep(null);
    if (this.fade && this.ctx && !player.sleep) {
      this.fade.gain.cancelScheduledValues(this.ctx.currentTime);
      this.fade.gain.value = 1;
    }
    // Another PC sharing the library may have played on since this one paused.
    if (!player.error && this.pendingSeek == null && (await this.catchUp())) return;
    let rewound = false;
    if (player.error) {
      // Retry from where we were, with the plain file.
      const at = player.position;
      player.error = null;
      this.pendingSeek = at;
      this.repackaged = false;
      this.audio.src = mediaUrl(ep.id);
      this.refreshAnalysis();
    } else if (this.pendingSeek == null) {
      // Smart rewind: pick the thread back up after a break.
      let at = this.audio.currentTime;
      if (ui.settings?.smartRewind && this.pausedAt) {
        const away = (Date.now() - this.pausedAt) / 1000;
        const back = away < 8 ? 0 : away < 60 ? 3 : away < 600 ? 8 : away < 3600 ? 15 : 25;
        if (back) {
          at = Math.max(0, at - back);
          rewound = true;
        }
      }
      if (this.ana.remux && this.ana.state === "done" && !this.repackaged) {
        // Resuming is a seamless moment to switch to the form that seeks exactly.
        this.pausedAt = 0;
        this.repackage(at, true);
        return;
      }
      if (rewound) this.audio.currentTime = at;
    }
    this.pausedAt = 0;
    try {
      await this.audio.play();
    } catch (e) {
      if ((e as DOMException)?.name !== "AbortError") {
        player.error = "Playback couldn't start. Press play to try again.";
        this.report();
      }
    }
  }

  pause() {
    this.audio.pause();
  }

  toggle() {
    if (player.playing) this.pause();
    else this.play();
  }

  /** Moves within the file that is loaded (an episode, or one file of a book). */
  seekTo(t: number) {
    const d = player.duration || this.audio.duration || 0;
    const target = clamp(t, 0, d > 0 ? d - 0.5 : t);
    this.skipping = false;
    this.restoring = false;
    this.seekedAt = Date.now();
    if (this.pendingSeek != null) {
      this.pendingSeek = target;
      player.position = target;
    } else if (this.ana.remux && this.ana.state === "done" && !this.repackaged && !player.error) {
      // The plain file can't land exactly; its repackaged form can, and is ready.
      this.repackage(target, !this.audio.paused);
    } else {
      this.audio.currentTime = target;
      player.position = target;
    }
    this.syncChapter(false);
    this.report();
  }

  /** Moves to a place on the scrubber: in the episode, or in the book's current chapter. */
  seekView(t: number) {
    if (player.book) this.seekBook(now.base + clamp(t, 0, Math.max(0, now.dur - 0.25)));
    else this.seekTo(t);
  }

  seekBy(delta: number) {
    const cur = this.pendingSeek ?? this.audio.currentTime ?? player.position;
    // In a book, skipping carries on across the join between two files.
    const f = player.book?.files[player.fileIdx];
    if (f) this.seekBook(f.offset + cur + delta);
    else this.seekTo(cur + delta);
  }

  /** Jumps to the next or previous chapter (previous restarts the current one first). */
  chapterBy(dir: 1 | -1) {
    const d = player.book;
    if (d) {
      const at = now.bookPos;
      const cur = d.chapters[player.chapterIdx];
      if (dir > 0) {
        const nxt = d.chapters[player.chapterIdx + 1];
        if (nxt) this.seekBook(nxt.at);
      } else if (cur && at - cur.at > 4) this.seekBook(cur.at);
      else this.seekBook(d.chapters[player.chapterIdx - 1]?.at ?? 0);
      return;
    }
    const c = player.chapters;
    if (!c.length) return;
    const t = this.pendingSeek ?? this.audio.currentTime;
    if (dir > 0) {
      const nxt = c.find((ch) => ch.start > t + 0.5);
      if (nxt) this.seekTo(nxt.start);
    } else {
      const cur = player.chapter;
      const target = cur >= 0 && t - c[cur].start > 4 ? cur : cur - 1;
      this.seekTo(target >= 0 ? c[target].start : 0);
    }
  }

  setVolume(v: number) {
    player.volume = clamp(Math.round(v * 100) / 100, 0, 1);
    this.applyVolume();
    this.report();
    clearTimeout(this.volumeSaveTimer);
    this.volumeSaveTimer = window.setTimeout(() => {
      if (ui.settings) {
        ui.settings.volume = player.volume;
        api.setSettings($state.snapshot(ui.settings)).catch(() => {});
      }
    }, 900);
  }

  /** Silences the podcast, or brings it back to where it was. */
  toggleMute() {
    if (player.volume > 0) {
      this.beforeMute = player.volume;
      this.setVolume(0);
    } else this.setVolume(this.beforeMute || 0.8);
  }

  /** Steps the sleep timer on: off, 15, 30, 45, 60 minutes, the end of the episode, off. */
  cycleSleep() {
    const s = player.sleep;
    const steps = [15, 30, 45, 60];
    if (s == null) return this.setSleep(15);
    if (s === "episode") return this.setSleep(null);
    const i = steps.indexOf(s.minutes);
    this.setSleep(i >= 0 && i < steps.length - 1 ? steps[i + 1] : "episode");
  }

  /** Sets the speed, and (unless told not to) remembers it for this podcast or book. */
  setSpeed(s: number, remember = true) {
    const speed = clamp(Math.round(s * 20) / 20, SPEED_MIN, SPEED_MAX);
    player.speed = speed;
    this.audio.playbackRate = speed;
    this.audio.defaultPlaybackRate = speed;
    const ep = player.episode;
    const book = player.book?.book;
    if (!remember) {
      // The caller has stored its own choice (which may be "the usual speed").
    } else if (book) {
      // Each book keeps its own speed.
      if (book.speed !== speed) {
        book.speed = speed;
        const shelved = bookById(book.id);
        if (shelved) shelved.speed = speed;
        api.setBookOptions($state.snapshot(book)).catch(() => {});
      }
    } else if (ep) {
      const pod = podcastById(ep.podcastId);
      if (pod) pod.speed = speed;
      api.setPodcastSpeed(ep.podcastId, speed).catch(() => {});
    }
    this.totals();
    this.report();
  }

  /** Chooses how hard pauses are trimmed; remembered for this podcast or book, like speed. */
  setTrim(level: TrimLevel) {
    player.trim = level;
    const ep = player.episode;
    const book = player.book?.book;
    const pod = ep && !book ? podcastById(ep.podcastId) : undefined;
    if (book) {
      book.trim = level;
      const shelved = bookById(book.id);
      if (shelved) shelved.trim = level;
      api.setBookOptions($state.snapshot(book)).catch(() => {});
    } else if (pod) {
      pod.trim = level;
      api.setPodcastOptions($state.snapshot(pod)).catch(() => {});
    } else if (ui.settings) {
      ui.settings.trimSilence = level;
      api.setSettings($state.snapshot(ui.settings)).catch(() => {});
    }
    this.plan();
    this.report();
  }

  /** Minutes from now, "episode" for the end of this episode, or null to cancel. */
  setSleep(v: number | "episode" | null) {
    player.sleep = v == null ? null : v === "episode" ? "episode" : { at: Date.now() + v * 60_000, minutes: v };
    // Whatever fade the last timer had begun is over (adding time in its final seconds
    // would otherwise leave the sound turned down). A new one fades when it is due.
    if (this.fade && this.ctx) {
      this.fade.gain.cancelScheduledValues(this.ctx.currentTime);
      this.fade.gain.setTargetAtTime(1, this.ctx.currentTime, 0.1);
    }
    this.tickSleep();
    this.report();
  }

  private tickSleep() {
    const s = player.sleep;
    if (!s) {
      player.sleepLeft = null;
      return;
    }
    if (s === "episode") {
      player.sleepLeft = -1;
      return;
    }
    const left = (s.at - Date.now()) / 1000;
    player.sleepLeft = Math.max(0, left);
    if (left <= 0) {
      player.sleep = null;
      player.sleepLeft = null;
      if (player.playing) {
        this.pause();
        notify(player.book ? "The sleep timer paused your book." : "The sleep timer paused the podcast.");
      }
    } else if (left < 12 && this.fade && this.ctx) {
      // Fade out over the last moments rather than stopping dead.
      this.fade.gain.setTargetAtTime(left / 12, this.ctx.currentTime, 0.3);
    }
  }

  /**
   * Skips to the first episode waiting in Up next. The one skipped keeps its place (it
   * is under "Pick up where you left off") but does not go back into Up next: it was
   * moved on from, and putting it back would have Next go round in circles.
   */
  async next() {
    const cur = player.episode?.id;
    const pick = ++this.intent;
    const q = await api.queue();
    if (pick !== this.intent) return;
    const nxt = q.find((e) => e.id !== cur);
    if (nxt) await this.load(nxt, { autoplay: true });
    else notify("Nothing is up next. Add episodes to Up next to keep listening.");
  }

  private async finished() {
    if (player.book) return this.bookFileEnded();
    const ep = player.episode;
    if (this.finishing || !ep) return;
    this.finishing = true;
    // If the listener puts something else in the player while the library is being
    // asked what follows, that is theirs: this episode's ending has no more say.
    // (So is something they have picked that the library is still being asked about.)
    const moved = this.movedOn();
    const stopHere = player.sleep === "episode";
    if (stopHere) this.setSleep(null);
    this.flushStats();
    await api.setPlayed(ep.id, true).catch(() => {});
    ep.played = true;
    ep.position = 0;
    ui.libraryTick++;
    const q = await api.queue().catch(() => ui.queue);
    ui.queue = q;
    if (moved()) return;
    let nxt: Episode | null = q.find((e) => e.id !== ep.id) ?? null;
    if (!nxt && ui.settings?.keepPlaying) nxt = await api.nextAuto(ep.id).catch(() => null);
    if (moved()) return;
    if (nxt) {
      await this.load(nxt, { autoplay: !stopHere });
      if (stopHere) notify("The sleep timer stopped at the end of the episode.");
    } else if (!stopHere && ui.settings?.returnToBook && decks.book && !decks.book.finished) {
      // Up next has run out: back to the audiobook, where it was left.
      notify(`Up next is empty. Back to ${decks.book.title}.`);
      await this.loadBook(decks.book.id, { autoplay: true, rewind: true });
    } else {
      if (!this.audio.paused) this.audio.pause();
      player.playing = false;
      player.position = 0;
      player.chapter = player.chapters.length && player.chapters[0].start < 0.5 ? 0 : -1;
      this.report();
    }
  }

  command(c: PlayerCommand) {
    const s = ui.settings;
    switch (c.type) {
      case "toggle":
        return this.toggle();
      case "play":
        return this.play();
      case "pause":
        return this.pause();
      case "skipBack":
        return this.seekBy(-(s?.skipBack ?? 15));
      case "skipForward":
        return this.seekBy(s?.skipForward ?? 30);
      case "seekBy":
        return this.seekBy(c.value);
      case "seekTo":
        // From the in-game controls and the media keys: a place on the scrubber.
        return this.seekView(c.value);
      case "volumeBy":
        return this.setVolume(player.volume + c.value);
      case "setVolume":
        return this.setVolume(c.value);
      case "setSpeed":
        return this.setSpeed(c.value);
      case "speedBy":
        return this.setSpeed(player.speed + c.value);
      case "setTrim":
        return this.setTrim(c.value);
      case "cycleTrim":
        return this.setTrim(TRIM_LEVELS[(TRIM_LEVELS.indexOf(player.trim) + 1) % TRIM_LEVELS.length]);
      case "cycleSleep":
        return this.cycleSleep();
      case "toggleMute":
        return this.toggleMute();
      case "chapterBy":
        return this.chapterBy(c.value);
      case "next":
        return this.next();
      case "playEpisode":
        return this.playEpisode(c.value);
      case "playBook":
        return this.loadBook(c.value, { autoplay: true, rewind: true });
      case "swap":
        return this.swap();
    }
  }

  async init() {
    await listen<PlayerCommand>("player-command", (e) => this.command(e.payload));
    await listen<MixState>("mix-state", (e) => this.onMix(e.payload));
    await listen<number>("analysis-changed", (e) => {
      if (e.payload === player.episode?.id) this.refreshAnalysis();
    });
    await listen<{ kind: "podcast" | "book"; id: number; position: number; at: number }>("progress-changed", (e) => {
      this.follow(e.payload);
    });
    // The audiobook folders were read again: the book in the player may have grown.
    await listen("books-changed", () => this.refreshBook());
    // Another PC has put something else in its player.
    await listen("deck-changed", () => this.followDeck());
    await listen("audio-device-changed", () => {
      if (player.playing && ui.settings?.pauseOnDeviceChange) {
        this.pause();
        notify("Paused because your audio output changed.");
      }
    });
    player.volume = ui.settings?.volume ?? 0.85;
    // If the page had to be reloaded mid-episode (its process died), carry on playing.
    const resume = await api.takeResume().catch(() => false);
    await this.restore(resume);
    window.addEventListener("beforeunload", () => {
      // A paused player wrote its place when it paused; the library may have moved on
      // since (on another PC), so only a playing one writes again.
      if (player.playing) this.save();
      this.flushStats();
    });
  }

  /**
   * Picks up what was in the player last time, where it was left; and notes what the
   * other deck holds, so one press switches to it. Also run when another PC's library
   * answers again after it couldn't be reached at startup.
   */
  async restore(resume = false) {
    const last = await api.resumeState().catch(() => null);
    if (last?.episodeId != null) decks.episode = await api.episode(last.episodeId).catch(() => null);
    if (last?.bookId != null) decks.book = (await api.book(last.bookId).catch(() => null))?.book ?? null;
    if (last?.active === "book" && decks.book) await this.loadBook(decks.book.id, { autoplay: resume, rewind: true });
    else if (decks.episode && !decks.episode.played) await this.load(decks.episode, { autoplay: resume, rewind: true });
    this.report();
  }

  /** Stops, and writes down where the player is: before the library in use changes. */
  async settle() {
    const ep = player.episode;
    const wasPlaying = player.playing;
    this.audio.pause();
    this.flushStats();
    // Paused, its place was written then; writing it again could undo another PC's progress.
    if (!ep || this.switching || !wasPlaying) return;
    const pos = this.pendingSeek ?? (this.audio.currentTime || player.position);
    const d = player.book;
    const f = d?.files[player.fileIdx];
    if (d && f) {
      if (!d.book.finished) await api.saveBookProgress(d.book.id, f.offset + pos, f.id, pos).catch(() => {});
    } else if (!ep.played) await api.saveProgress(ep.id, pos, player.duration || null).catch(() => {});
  }
}

export const engine = new Engine();
