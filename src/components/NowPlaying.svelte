<script lang="ts">
  import { api, type TrimLevel } from "../lib/api";
  import { decks, engine, now, player, SPEED_MAX, SPEED_MIN, TRIM_LEVELS } from "../lib/engine.svelte";
  import { clock, span, speedLabel } from "../lib/format";
  import { go, ui } from "../lib/store.svelte";
  import Artwork from "./Artwork.svelte";
  import BookCover from "./BookCover.svelte";
  import Icon from "./Icon.svelte";
  import MixPanel from "./MixPanel.svelte";
  import Scrubber from "./Scrubber.svelte";

  const ep = $derived(player.episode);
  /** The audiobook in the player, when it is one. */
  const book = $derived(player.book?.book ?? null);
  const bookChapters = $derived(player.book?.chapters.length ?? 0);
  const bookPct = $derived(book && book.duration > 0 ? Math.min(100, Math.floor((now.bookPos / book.duration) * 100)) : 0);
  /** What one press of Switch would bring back. */
  const other = $derived(now.other);
  const s = $derived(ui.settings);
  const mixOpen = $derived(ui.pop === "mix");
  const speedOpen = $derived(ui.pop === "speed");
  const speeds = [1, 1.25, 1.5, 1.75, 2, 2.5, 3];
  const trimNames: Record<TrimLevel, string> = { off: "Off", mild: "Mild", medium: "Medium", max: "Max" };
  const sleeps: { label: string; value: number | "episode" | null }[] = [
    { label: "Off", value: null },
    { label: "15", value: 15 },
    { label: "30", value: 30 },
    { label: "45", value: 45 },
    { label: "60", value: 60 },
    { label: "End", value: "episode" },
  ];

  const chapter = $derived(player.chapter >= 0 ? player.chapters[player.chapter] : null);
  const boosted = $derived(player.trimming && player.effSpeed > player.speed + 0.005);
  const trimText = $derived.by(() => {
    if (player.trim === "off") return "Shortens the pauses between sentences, so you hear more in less time.";
    if (!player.trimming) return player.trimNote;
    const wall = player.saved / (player.speed || 1);
    const what = book ? "this part of the book" : "this episode";
    return wall >= 45 ? `Saves about ${span(wall)} of ${what}.` : `Hardly any pauses to trim in ${what}.`;
  });
  const sleepText = $derived.by(() => {
    const left = player.sleepLeft;
    if (left == null) return "";
    if (left < 0) return book ? "Pauses when this chapter ends." : "Pauses when this episode ends.";
    return left < 90 ? "Pauses in about a minute." : `Pauses in ${Math.round(left / 60)} minutes.`;
  });
  const sleepOn = (v: number | "episode" | null) => {
    const s = player.sleep;
    if (v == null) return s == null;
    if (v === "episode") return s === "episode";
    return s != null && s !== "episode" && s.minutes === v;
  };

  const gameMeter = $derived(ui.mix.game ? Math.max(0, Math.min(1, (ui.mix.game.levelDb + 60) / 60)) : 0);

  function closeAll(e: MouseEvent) {
    const t = e.target as HTMLElement;
    if (!t.closest(".pop") && !t.closest(".pop-trigger")) ui.pop = null;
  }
</script>

<svelte:window onclick={closeAll} />

<footer class="bar">
  <div class="left">
    {#if book}
      <button class="art-btn" onclick={() => go({ name: "book", id: book.id })} aria-label="Open the book">
        <BookCover {book} size={56} radius={8} eager />
      </button>
      <div class="titles">
        <button class="title serif" onclick={() => go({ name: "book", id: book.id })} title="Chapter {player.chapterIdx + 1} of {bookChapters}. Click for the chapters; Shift+← and Shift+→ move between them.">
          {now.chapter?.title ?? book.title}
        </button>
        {#if player.error}
          <div class="err">{player.error}</div>
        {:else}
          <div class="sub">
            <button class="pod" onclick={() => go({ name: "book", id: book.id })}>{book.title}</button>
            <span class="chap num" title="How far through the whole book you are, and the listening time left at this speed">
              {bookPct}% · {span(now.bookLeft) || "moments"} left
            </span>
          </div>
        {/if}
      </div>
    {:else if ep}
      <button class="art-btn" onclick={() => (ui.sheet = ep.id)} aria-label="Show episode notes">
        <Artwork podcastId={ep.podcastId} title={ep.podcastTitle} size={56} radius={8} eager />
      </button>
      <div class="titles">
        <button class="title serif" onclick={() => (ui.sheet = ep.id)}>{ep.title}</button>
        {#if player.error}
          <div class="err">{player.error}</div>
        {:else}
          <div class="sub">
            <button class="pod" onclick={() => go({ name: "podcast", id: ep.podcastId })}>{ep.podcastTitle}</button>
            {#if chapter}
              <button class="chap" onclick={() => (ui.sheet = ep.id)} title="Chapter {player.chapter + 1} of {player.chapters.length}. Click for the list; Shift+← and Shift+→ move between chapters.">
                {chapter.title}
              </button>
            {/if}
          </div>
        {/if}
      </div>
    {:else}
      <div class="idle">
        <span class="serif">Nothing playing</span>
        <span>Pick an episode, or press {s?.hotkeys.overlay || "the overlay hotkey"} in a game.</span>
      </div>
    {/if}
  </div>

  <div class="center">
    <div class="transport">
      {#if other}
        <button
          class="icon-btn small swap"
          onclick={() => engine.swap()}
          title="{other.kind === 'book' ? 'Switch to your book' : 'Switch to your podcast'}: {other.title} (B)"
          aria-label={other.kind === "book" ? "Switch to your book" : "Switch to your podcast"}
        >
          <Icon name={other.kind === "book" ? "book" : "listen"} size={16} />
        </button>
      {/if}
      {#if player.chapters.length > 1 || bookChapters > 1}
        <button class="icon-btn small" onclick={() => engine.chapterBy(-1)} title="Previous chapter (Shift+←)"><Icon name="chapterBack" size={16} /></button>
      {/if}
      <button class="icon-btn" onclick={() => engine.command({ type: "skipBack" })} title="Back {s?.skipBack ?? 15} seconds (←)" disabled={!ep}>
        <Icon name="skipBack" size={24} label={s?.skipBack ?? 15} />
      </button>
      <button
        class="playbtn"
        class:busy={player.buffering && player.playing}
        onclick={() => engine.toggle()}
        aria-label={player.playing ? "Pause" : "Play"}
        title="{player.playing ? 'Pause' : 'Play'} (Space)"
        disabled={!ep && !ui.queue.length && !decks.book}
      >
        <Icon name={player.playing ? "pause" : "play"} size={22} />
      </button>
      <button class="icon-btn" onclick={() => engine.command({ type: "skipForward" })} title="Forward {s?.skipForward ?? 30} seconds (→)" disabled={!ep}>
        <Icon name="skipForward" size={24} label={s?.skipForward ?? 30} />
      </button>
      {#if player.chapters.length > 1 || bookChapters > 1}
        <button class="icon-btn small" onclick={() => engine.chapterBy(1)} title="Next chapter (Shift+→)"><Icon name="chapterForward" size={16} /></button>
      {/if}
      <button
        class="icon-btn small next"
        onclick={() => engine.next()}
        title={ui.queue.length ? `Next: ${ui.queue.find((e) => e.id !== ep?.id)?.title ?? "nothing"} (N)` : "Up next is empty"}
        disabled={!ui.queue.some((e) => e.id !== ep?.id)}
      >
        <Icon name="next" size={16} />
      </button>
    </div>
    <div class="timeline">
      <span class="t num">{clock(now.pos)}</span>
      <Scrubber position={now.pos} duration={now.dur} chapters={book ? [] : player.chapters} onseek={(t) => engine.seekView(t)} />
      <span class="t num" title="Time left {book ? 'in this chapter ' : ''}at this speed{player.trimming ? ', with pauses trimmed' : ''}">-{clock(now.left)}</span>
    </div>
  </div>

  <div class="right">
    <div class="speed-wrap">
      <button
        class="speed pop-trigger num"
        onclick={() => (ui.pop = speedOpen ? null : "speed")}
        onwheel={(e) => {
          e.preventDefault();
          engine.setSpeed(player.speed + (e.deltaY < 0 ? 0.05 : -0.05));
        }}
        title={boosted
          ? `Speed ${speedLabel(player.speed)}×, ${speedLabel(player.effSpeed)}× with pauses trimmed (scroll to fine-tune)`
          : "Speed, silence trimming and sleep timer (scroll to fine-tune the speed)"}
      >
        {speedLabel(player.speed)}×
        {#if player.trimming}<i class="trimdot" aria-label="Trimming pauses"></i>{/if}
        {#if player.sleep}<Icon name="moon" size={12} />{/if}
      </button>
      {#if speedOpen}
        <div class="pop playback">
          <div class="phead">
            <span class="lbl">Speed</span>
            <span class="now num">{speedLabel(player.speed)}×</span>
            {#if boosted}<span class="eff num">{speedLabel(player.effSpeed)}× with pauses trimmed</span>{/if}
          </div>
          <div class="fine">
            <button class="step" onclick={() => engine.setSpeed(player.speed - 0.05)} aria-label="Slower">−</button>
            <input
              class="slider"
              type="range"
              min={SPEED_MIN}
              max={SPEED_MAX}
              step="0.05"
              value={player.speed}
              oninput={(e) => engine.setSpeed(+e.currentTarget.value)}
              style:--v="{((player.speed - SPEED_MIN) / (SPEED_MAX - SPEED_MIN)) * 100}%"
              aria-label="Playback speed"
            />
            <button class="step" onclick={() => engine.setSpeed(player.speed + 0.05)} aria-label="Faster">+</button>
          </div>
          <div class="presets">
            {#each speeds as sp}
              <button class="num" class:on={Math.abs(sp - player.speed) < 0.01} onclick={() => engine.setSpeed(sp)}>{sp}×</button>
            {/each}
          </div>

          <div class="prow">
            <span class="lbl">Trim silence</span>
            <div class="seg" role="group" aria-label="Trim silence">
              {#each TRIM_LEVELS as lv}
                <button class:on={player.trim === lv} onclick={() => engine.setTrim(lv)}>{trimNames[lv]}</button>
              {/each}
            </div>
          </div>
          <p class="pnote">{trimText}</p>

          <div class="prow">
            <span class="lbl">Sleep timer</span>
            <div class="seg" role="group" aria-label="Sleep timer">
              {#each sleeps as sl}
                <button
                  class:on={sleepOn(sl.value)}
                  onclick={() => engine.setSleep(sl.value)}
                  title={typeof sl.value === "number" ? `Pause in ${sl.value} minutes` : sl.value ? `Pause when this ${book ? "chapter" : "episode"} ends` : "No sleep timer"}
                >
                  {sl.label}
                </button>
              {/each}
            </div>
          </div>
          <p class="pnote">{sleepText || `Minutes until playback pauses itself, or the end of this ${book ? "chapter" : "episode"}.`}</p>

          {#if ep}<p class="pfoot">Speed and trimming are remembered for {ep.podcastTitle}.</p>{/if}
        </div>
      {/if}
    </div>

    <div class="vol">
      <button class="icon-btn" onclick={() => engine.toggleMute()} title="{player.volume > 0 ? 'Mute' : 'Unmute'} (M)">
        <Icon name={player.volume > 0 ? "volume" : "mute"} size={18} />
      </button>
      <input
        class="slider"
        type="range"
        min="0"
        max="1"
        step="0.01"
        value={player.volume}
        oninput={(e) => engine.setVolume(+e.currentTarget.value)}
        onwheel={(e) => {
          e.preventDefault();
          engine.setVolume(player.volume + (e.deltaY < 0 ? 0.05 : -0.05));
        }}
        style:--v="{player.volume * 100}%"
        aria-label="Podcast volume"
        title="Podcast volume {Math.round(player.volume * 100)}% (scroll, or Ctrl+↑ and Ctrl+↓)"
      />
    </div>

    <div class="mix-wrap">
      <button class="mixbtn pop-trigger" class:on={mixOpen} onclick={() => (ui.pop = mixOpen ? null : "mix")} title="Game and podcast mix">
        <span class="meters" aria-hidden="true">
          <i style:height="{20 + player.volume * 80}%" class="pod"></i>
          <i style:height="{8 + gameMeter * 92}%" class="game" class:idle={!ui.mix.game}></i>
          {#if ui.mix.voiceActive}<i class="voice" style:height="70%"></i>{/if}
        </span>
        Mix
      </button>
      {#if mixOpen}
        <div class="pop mixpop"><MixPanel /></div>
      {/if}
    </div>
    <button class="icon-btn" onclick={() => api.overlayToggle()} title="Open the in-game controls ({s?.hotkeys.overlay})">
      <Icon name="overlay" size={18} />
    </button>
  </div>
</footer>

<style>
  .bar {
    display: grid;
    grid-template-columns: minmax(220px, 1fr) minmax(340px, 1.35fr) minmax(220px, 1fr);
    align-items: center;
    gap: 24px;
    padding: 12px 20px;
    background: var(--bg-deep);
    border-top: 1px solid var(--line-soft);
    position: relative;
    z-index: 5;
  }
  .left {
    display: flex;
    gap: 14px;
    align-items: center;
    min-width: 0;
  }
  .art-btn {
    border-radius: 8px;
  }
  .titles {
    min-width: 0;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
  }
  .title {
    font-size: 16px;
    font-weight: 500;
    line-height: 1.25;
    text-align: left;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pod {
    color: var(--muted);
    font-size: 12.5px;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sub {
    display: flex;
    align-items: baseline;
    gap: 8px;
    max-width: 100%;
    min-width: 0;
  }
  .sub .pod {
    flex: 0 1 auto;
    min-width: 40px;
  }
  .chap {
    flex: 1 1 0;
    min-width: 0;
    text-align: left;
    color: var(--faint);
    font-size: 12.5px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .chap::before {
    content: "·";
    margin-right: 8px;
  }
  .chap:hover {
    color: var(--muted);
  }
  .pod:hover,
  .title:hover {
    text-decoration: underline;
    text-underline-offset: 3px;
    text-decoration-color: var(--faint);
  }
  .err {
    color: var(--danger);
    font-size: 12px;
    line-height: 1.3;
  }
  .idle {
    display: flex;
    flex-direction: column;
    gap: 2px;
    color: var(--muted);
    font-size: 12.5px;
  }
  .idle .serif {
    color: var(--text);
    font-size: 16px;
  }
  .center {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }
  .transport {
    display: flex;
    justify-content: center;
    align-items: center;
    gap: 14px;
  }
  .transport .icon-btn {
    width: 38px;
    height: 38px;
    color: var(--text);
  }
  .transport .icon-btn.small {
    width: 30px;
    height: 30px;
    color: var(--muted);
    margin: 0 -6px;
  }
  .transport .icon-btn.small.next {
    margin: 0 -24px 0 -2px;
  }
  /* Its mirror at the other end: the way over to the other deck. */
  .transport .icon-btn.small.swap {
    margin: 0 -2px 0 -24px;
    color: var(--brass);
  }
  /* The book's progress stays whole; a long title gives way to it. */
  span.chap {
    cursor: default;
    flex: none;
  }
  .transport button:disabled {
    opacity: 0.35;
    cursor: default;
  }
  .playbtn {
    width: 44px;
    height: 44px;
    border-radius: 999px;
    display: grid;
    place-items: center;
    background: var(--brass);
    color: var(--brass-ink);
    position: relative;
    transition: transform 120ms var(--ease), background 120ms;
  }
  .playbtn:hover {
    background: #ebc47f;
  }
  .playbtn:active {
    transform: scale(0.95);
  }
  .playbtn.busy::after {
    content: "";
    position: absolute;
    inset: -4px;
    border-radius: 999px;
    border: 2px solid transparent;
    border-top-color: var(--brass);
    animation: spin 0.9s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  .timeline {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .t {
    font-size: 11.5px;
    color: var(--muted);
    width: 54px;
  }
  .t:first-child {
    text-align: right;
  }
  .right {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 10px;
  }
  .speed {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 30px;
    padding: 0 10px;
    border-radius: 999px;
    font-weight: 650;
    font-size: 12.5px;
    color: var(--text);
    background: var(--surface);
  }
  .speed:hover {
    background: var(--surface-2);
  }
  .speed-wrap,
  .mix-wrap {
    position: relative;
  }
  .pop {
    animation: popin 140ms var(--ease);
    position: absolute;
    bottom: calc(100% + 14px);
    right: 0;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--r-lg);
    box-shadow: 0 18px 50px #000a;
    z-index: 20;
  }
  @keyframes popin {
    from {
      opacity: 0;
      translate: 0 6px;
    }
  }
  .trimdot {
    width: 6px;
    height: 6px;
    border-radius: 9px;
    background: var(--brass);
  }
  .speed :global(svg) {
    color: var(--lilac);
  }
  .playback {
    right: auto;
    left: 50%;
    transform: translateX(-50%);
    width: 372px;
    padding: 16px 18px 14px;
  }
  .phead {
    display: flex;
    align-items: baseline;
    gap: 10px;
  }
  .lbl {
    font-size: 12.5px;
    font-weight: 650;
    color: var(--muted);
    white-space: nowrap;
  }
  .now {
    font-size: 22px;
    font-weight: 650;
    color: var(--brass);
    line-height: 1;
  }
  .eff {
    margin-left: auto;
    font-size: 12px;
    color: var(--brass);
  }
  .fine {
    display: flex;
    align-items: center;
    gap: 10px;
    margin: 12px 0 10px;
  }
  .fine input[type="range"] {
    flex: 1;
    width: auto;
  }
  .step {
    width: 26px;
    height: 26px;
    border-radius: 99px;
    background: var(--surface-2);
    font-size: 16px;
    font-weight: 600;
    line-height: 1;
  }
  .step:hover {
    background: var(--surface-3);
  }
  .presets {
    display: grid;
    grid-template-columns: repeat(7, 1fr);
    gap: 4px;
  }
  .presets button {
    height: 30px;
    border-radius: 8px;
    font-size: 12.5px;
    font-weight: 600;
    color: var(--muted);
  }
  .presets button:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  .presets button.on {
    background: var(--brass);
    color: var(--brass-ink);
  }
  .prow {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    margin-top: 16px;
    padding-top: 14px;
    border-top: 1px solid var(--line-soft);
  }
  .pnote {
    margin: 8px 0 0;
    font-size: 12px;
    line-height: 1.45;
    color: var(--faint);
  }
  .pfoot {
    margin: 14px 0 0;
    font-size: 11.5px;
    color: var(--faint);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .vol {
    display: flex;
    align-items: center;
    gap: 2px;
  }
  .vol input {
    width: 92px;
  }
  .mixbtn {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    height: 30px;
    padding: 0 12px 0 10px;
    border-radius: 999px;
    background: var(--surface);
    font-size: 12.5px;
    font-weight: 650;
  }
  .mixbtn:hover,
  .mixbtn.on {
    background: var(--surface-2);
  }
  .meters {
    display: flex;
    gap: 2px;
    align-items: flex-end;
    height: 14px;
  }
  .meters i {
    width: 3px;
    border-radius: 2px;
    transition: height 100ms linear;
  }
  .meters .pod {
    background: var(--brass);
  }
  .meters .game {
    background: var(--teal);
  }
  .meters .game.idle {
    background: var(--faint);
  }
  .meters .voice {
    background: var(--lilac);
  }
</style>
