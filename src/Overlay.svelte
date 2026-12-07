<script lang="ts">
  import { emitTo, listen } from "@tauri-apps/api/event";
  import { onMount } from "svelte";
  import { api, initLibrary, type MixState, type PlayerCommand, type PlayerState, type Settings } from "./lib/api";
  import { clock, span, speedLabel } from "./lib/format";
  import Artwork from "./components/Artwork.svelte";
  import BookCover from "./components/BookCover.svelte";
  import ChannelStrip from "./components/ChannelStrip.svelte";
  import Icon from "./components/Icon.svelte";
  import Scrubber from "./components/Scrubber.svelte";

  type Mode = "hidden" | "full" | "toast";
  let mode = $state<Mode>("hidden");
  let p = $state<PlayerState | null>(null);
  let mix = $state<MixState | null>(null);
  let settings = $state<Settings | null>(null);
  let toast = $state<{ seq: number; action: string; detail: string | null } | null>(null);
  let receivedAt = 0;
  let now = $state(performance.now());
  let panel = $state<HTMLDivElement>();
  let localGame = $state<number | null>(null);
  let localVol = $state<number | null>(null);
  let toastTimer: number | undefined;
  /** The list of keys is showing in place of the player. */
  let help = $state(false);

  const send = (c: PlayerCommand) => emitTo("main", "player-command", c);

  // Interpolate the clock between state reports so the scrubber moves smoothly.
  const position = $derived.by(() => {
    if (!p) return 0;
    if (!p.playing || p.buffering) return p.position;
    const t = p.position + ((now - receivedAt) / 1000) * (p.speed || 1);
    return Math.min(p.duration || t, t);
  });
  const game = $derived(mix?.game ?? null);
  /** Something is in the player: an episode, or an audiobook. */
  const loaded = $derived(p?.episodeId != null || p?.bookId != null);
  /** The audiobook in the player, as much of it as the cover needs. */
  const book = $derived(p?.bookId != null ? { id: p.bookId, title: p.podcastTitle, hasCover: true } : null);
  /** How far through the whole book, and the listening time left in it. */
  const bookLine = $derived.by(() => {
    if (!p?.bookId || !p.bookDuration) return "";
    const at = p.bookPosition + (position - p.position);
    const left = Math.max(0, p.bookDuration - at) / (p.effSpeed || p.speed || 1);
    return `${Math.min(100, Math.floor((at / p.bookDuration) * 100))}% · ${span(left) || "moments"} left`;
  });
  const volume = $derived(localVol ?? p?.volume ?? 0.85);
  // Time left at the speed you actually get, trimmed pauses included.
  const left = $derived(p ? Math.max(0, p.duration - position) / (p.effSpeed || p.speed || 1) : 0);
  const speeds = [1, 1.25, 1.5, 1.75, 2, 2.5, 3];
  const trimNames = { off: "off", mild: "mild", medium: "medium", max: "max" } as const;

  /** The speed pill steps through the usual speeds and wraps round to 1×. */
  function nextSpeed() {
    const cur = p?.speed ?? 1;
    send({ type: "setSpeed", value: speeds.find((s) => s > cur + 0.01) ?? speeds[0] });
  }

  let raf = 0;
  function tick() {
    now = performance.now();
    raf = mode !== "hidden" && p?.playing ? requestAnimationFrame(tick) : 0;
  }
  $effect(() => {
    if (mode !== "hidden" && p?.playing && !raf) raf = requestAnimationFrame(tick);
  });

  onMount(() => {
    // Covers are asked for by library, so know which one is in use before showing any.
    initLibrary()
      .catch(() => {})
      .then(() => api.playerState())
      .then((s) => {
        p = s;
        receivedAt = performance.now();
      });
    api.mixState().then((m) => (mix = m));
    api.getSettings().then((v) => (settings = v.settings));
    const un = [
      listen<Mode>("overlay-mode", (e) => {
        mode = e.payload;
        if (mode === "full") {
          help = false;
          api.getSettings().then((v) => (settings = v.settings));
          queueMicrotask(() => panel?.focus());
        }
      }),
      listen<PlayerState>("player-state", (e) => {
        p = e.payload;
        receivedAt = performance.now();
        now = receivedAt;
      }),
      listen<MixState>("mix-state", (e) => (mix = e.payload)),
      listen<{ seq: number; action: string; detail: string | null }>("toast", (e) => {
        toast = e.payload;
        clearTimeout(toastTimer);
        const seq = e.payload.seq;
        toastTimer = window.setTimeout(() => {
          if (mode === "toast") api.overlayToastDone(seq);
          if (toast?.seq === seq) toast = null;
        }, 1700);
      }),
      listen<Settings>("settings-changed", (e) => (settings = e.payload)),
    ];
    return () => un.forEach((u) => u.then((f) => f()));
  });

  function setGame(v: number) {
    localGame = v;
    api.setGameMix(v);
    setTimeout(() => (localGame = null), 700);
  }
  function setVol(v: number) {
    localVol = v;
    send({ type: "setVolume", value: v });
    setTimeout(() => (localVol = null), 500);
  }

  const keyList: [string[], string][] = [
    [["Space"], "Play, pause"],
    [["←", "→"], "Skip"],
    [["Shift", "←", "→"], "Chapters"],
    [["↑", "↓"], "Volume"],
    [["Shift", "↑", "↓"], "Game volume"],
    [["M"], "Mute"],
    [["[", "]"], "Speed"],
    [["T"], "Trim silence"],
    [["S"], "Sleep timer"],
    [["N"], "Next episode"],
    [["B"], "Book or podcast"],
    [["O"], "Open app"],
    [["Esc"], "Back to game"],
  ];

  function key(e: KeyboardEvent) {
    if ((e.target as HTMLElement).closest("[role=slider]") && e.key.startsWith("Arrow")) return;
    if (e.ctrlKey || e.altKey || e.metaKey) return;
    switch (e.key) {
      case " ":
      case "k":
        send({ type: "toggle" });
        break;
      case "ArrowLeft":
      case "j":
        send(e.shiftKey ? { type: "chapterBy", value: -1 } : { type: "skipBack" });
        break;
      case "ArrowRight":
      case "l":
        send(e.shiftKey ? { type: "chapterBy", value: 1 } : { type: "skipForward" });
        break;
      case "ArrowUp":
        if (e.shiftKey) setGame(Math.min(1, (game?.mix ?? 0.8) + 0.05));
        else setVol(Math.min(1, volume + 0.05));
        break;
      case "ArrowDown":
        if (e.shiftKey) setGame(Math.max(0, (game?.mix ?? 0.8) - 0.05));
        else setVol(Math.max(0, volume - 0.05));
        break;
      case "PageUp":
        setGame(Math.min(1, (game?.mix ?? 0.8) + 0.1));
        break;
      case "PageDown":
        setGame(Math.max(0, (game?.mix ?? 0.8) - 0.1));
        break;
      case "[":
        send({ type: "speedBy", value: -0.1 });
        break;
      case "]":
        send({ type: "speedBy", value: 0.1 });
        break;
      case "m":
      case "M":
        send({ type: "toggleMute" });
        break;
      case "t":
      case "T":
        send({ type: "cycleTrim" });
        break;
      case "s":
      case "S":
        send({ type: "cycleSleep" });
        break;
      case "n":
      case "N":
        send({ type: "next" });
        break;
      case "b":
      case "B":
        send({ type: "swap" });
        break;
      case "o":
      case "O":
        api.openMain();
        break;
      case "?":
      case "/":
      case "h":
      case "H":
        help = !help;
        break;
      case "Escape":
        if (help) help = false;
        else api.overlayHide(true);
        break;
      case "Enter":
        if ((e.target as HTMLElement).closest("button")) return;
        api.overlayHide(true);
        break;
      default:
        return;
    }
    e.preventDefault();
  }

  const sleepText = $derived.by(() => {
    const left = p?.sleepLeft;
    if (left == null) return "";
    if (left < 0) return p?.bookId != null ? "Sleep at chapter end" : "Sleep at the end";
    return left < 90 ? "Sleep in a minute" : `Sleep in ${Math.round(left / 60)} min`;
  });

  /** What a hotkey just changed, as a level from 0 to 1 (null when it wasn't a level). */
  const toastLevel = $derived.by((): { value: number; color: string } | null => {
    const a = toast?.action ?? "";
    if (a.startsWith("volume")) return { value: p?.volume ?? 0, color: "var(--brass)" };
    if (a.startsWith("game") && toast?.detail) return { value: (+toast.detail.split("|")[1] || 0) / 100, color: "var(--teal)" };
    return null;
  });

  const toastText = $derived.by(() => {
    if (!toast) return "";
    const s = settings;
    switch (toast.action) {
      case "playPause":
        return p?.playing ? "Playing" : "Paused";
      case "back":
        return `Back ${s?.skipBack ?? 15} seconds`;
      case "forward":
        return `Forward ${s?.skipForward ?? 30} seconds`;
      case "volumeUp":
      case "volumeDown":
        return `Podcast volume ${Math.round((p?.volume ?? 0) * 100)}%`;
      case "gameUp":
      case "gameDown": {
        if (!toast.detail) return "No game to adjust. Click into the game first.";
        const [name, pct] = toast.detail.split("|");
        return `${name} at ${pct}% while listening`;
      }
      case "next":
        return "Next episode";
      case "swap": {
        // The detail says where the switch is going: "book|Title" or "podcast|Title".
        const kind = toast.detail?.split("|")[0];
        return kind === "book" ? "Back to your book" : kind === "podcast" ? "Back to your podcast" : "Nothing to switch to yet";
      }
      case "speedUp":
      case "speedDown": {
        const sp = p?.speed ?? 1;
        const eff = p?.effSpeed ?? sp;
        return p?.trimming && eff > sp + 0.005 ? `Speed ${speedLabel(sp)}× (${speedLabel(eff)}× trimmed)` : `Speed ${speedLabel(sp)}×`;
      }
      default:
        return "";
    }
  });
  const toastIcon = $derived(
    toast?.action === "playPause" ? (p?.playing ? "play" : "pause")
    : toast?.action === "back" ? "skipBack"
    : toast?.action === "forward" ? "skipForward"
    : toast?.action?.startsWith("volume") ? "volume"
    : toast?.action?.startsWith("game") ? "game"
    : toast?.action?.startsWith("speed") ? "speed"
    : toast?.action === "swap" ? (toast.detail?.startsWith("podcast") ? "listen" : "book")
    : "next",
  );
  /** A switch is announced by where it is going, which the player reports a moment later. */
  const toastSub = $derived(
    toast?.action === "swap" && toast.detail?.includes("|") ? toast.detail.slice(toast.detail.indexOf("|") + 1) : p?.title || "Nothing playing",
  );
  const status = $derived.by(() => {
    if (mix?.voiceActive && settings?.duckVoiceChat) return { kind: "voice", text: `${mix.voiceApp ?? "Voice chat"} is talking` };
    if (game) return { kind: "game", text: `Following ${game.name}` };
    return { kind: "none", text: "No game detected yet" };
  });
  const podBadge = $derived((p?.duckDb ?? 0) < 0 ? `${p!.duckDb} dB` : (p?.liftDb ?? 0) > 0 ? `+${p!.liftDb} dB` : "");
</script>

<svelte:window oncontextmenu={(e) => e.preventDefault()} />

{#if mode === "full"}
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div class="panel" bind:this={panel} tabindex="-1" onkeydown={key} role="dialog" aria-label="Undertone controls">
    <div class="main">
      {#if help}
        <div class="keys">
          <div class="keyhead">
            <span>Keys</span>
            <button class="tb small" onclick={() => (help = false)} title="Back to the player (Esc)"><Icon name="x" size={14} /></button>
          </div>
          <dl>
            {#each keyList as [ks, what]}
              <dt>{#each ks as k}<kbd>{k}</kbd>{/each}</dt>
              <dd>{what}</dd>
            {/each}
          </dl>
        </div>
      {:else}
        {#if p && loaded}
          <div class="head">
            {#if book}
              <BookCover {book} size={62} radius={9} eager />
            {:else}
              <Artwork podcastId={p.podcastId} title={p.podcastTitle} size={62} radius={9} eager />
            {/if}
            <div class="titles">
              <div class="pod">
                {p.podcastTitle}{#if book && bookLine}<span class="chap num">{bookLine}</span>{:else if p.chapter}<span class="chap">{p.chapter}</span>{/if}
              </div>
              <div class="title serif">{p.title}</div>
            </div>
          </div>
          {#if p.error}
            <div class="err">{p.error}</div>
          {:else}
            <div class="time">
              <Scrubber position={position} duration={p.duration} onseek={(t) => send({ type: "seekTo", value: t })} thin />
              <div class="clock num"><span>{clock(position)}</span><span>-{clock(left)}</span></div>
            </div>
          {/if}
        {:else}
          <div class="empty">
            <div class="title serif">Nothing playing</div>
            <p>
              {p?.nextTitle
                ? `Up next: ${p.nextTitle}. Press Space to start it.`
                : p?.swapKind === "book"
                  ? `Press Space to go on with ${p.swapTitle}.`
                  : "Open Undertone to choose something to listen to."}
            </p>
          </div>
        {/if}

        <div class="transport">
          <button class="tb" onclick={() => send({ type: "skipBack" })} title="Back (←)" disabled={!loaded}><Icon name="skipBack" size={24} label={settings?.skipBack ?? 15} /></button>
          <button class="play" class:busy={p?.buffering && p?.playing} onclick={() => send({ type: "toggle" })} title="Play or pause (Space)" disabled={!loaded && !p?.nextTitle && !p?.swapTitle}>
            <Icon name={p?.playing ? "pause" : "play"} size={20} />
          </button>
          <button class="tb" onclick={() => send({ type: "skipForward" })} title="Forward (→)" disabled={!loaded}><Icon name="skipForward" size={24} label={settings?.skipForward ?? 30} /></button>
          <button class="tb small" onclick={() => send({ type: "next" })} title={p?.nextTitle ? `Next: ${p.nextTitle} (N)` : "Up next is empty"} disabled={!p?.nextTitle}>
            <Icon name="next" size={15} />
          </button>
          {#if p?.swapTitle}
            <button
              class="tb small swap"
              onclick={() => send({ type: "swap" })}
              title="{p.swapKind === 'book' ? 'Switch to your book' : 'Switch to your podcast'}: {p.swapTitle} (B)"
            >
              <Icon name={p.swapKind === "book" ? "book" : "listen"} size={16} />
            </button>
          {/if}
          <button
            class="speed num"
            onclick={nextSpeed}
            onwheel={(e) => {
              e.preventDefault();
              send({ type: "speedBy", value: e.deltaY < 0 ? 0.05 : -0.05 });
            }}
            title="Speed: click for the next step, scroll or [ and ] to fine-tune"
          >
            {speedLabel(p?.speed ?? 1)}×
          </button>
          <span class="grow"></span>
          <button class="tb small" onclick={() => (help = true)} title="Keys (?)"><Icon name="keyboard" size={16} /></button>
          <button class="tb small" onclick={() => api.openMain()} title="Open Undertone (O)"><Icon name="grid" size={15} /></button>
        </div>
      {/if}

      <div class="foot">
        <span class="status {status.kind}"><i></i><span>{status.text}</span></span>
        <span class="footr">
          {#if sleepText}
            <button class="trim sleep" onclick={() => send({ type: "cycleSleep" })} title="Sleep timer (S)"><Icon name="moon" size={11} />{sleepText}</button>
          {/if}
          <button class="trim" class:on={p?.trimming} onclick={() => send({ type: "cycleTrim" })} title="Trim silence (T)">Trim {trimNames[p?.trim ?? "off"]}</button>
        </span>
      </div>
    </div>

    <div class="strips">
      <ChannelStrip label="Podcast" value={volume} color="var(--brass)" height={108} badge={podBadge} badgeColor={(p?.duckDb ?? 0) < 0 ? "var(--lilac)" : "var(--brass)"} onchange={setVol} />
      <ChannelStrip
        label={game ? game.name : "Game"}
        value={localGame ?? game?.mix ?? settings?.defaultGameMix ?? 0.8}
        color="var(--teal)"
        meterDb={game?.levelDb ?? null}
        height={108}
        disabled={!game || !settings?.manageGameVolume}
        badge={game && settings?.manageGameVolume ? "while playing" : ""}
        onchange={setGame}
      />
    </div>
  </div>
{:else if mode === "toast" || toast}
  {#if toast}
    {#key toast.seq}
      <div class="toast">
        {#if book}
          <BookCover {book} size={46} radius={7} eager />
        {:else if p?.episodeId}
          <Artwork podcastId={p.podcastId} title={p.podcastTitle} size={46} radius={7} eager />
        {/if}
        <div class="ticon"><Icon name={toastIcon} size={toastIcon.startsWith("skip") ? 22 : 18} label={toast.action === "back" ? settings?.skipBack : settings?.skipForward} /></div>
        <div class="ttext">
          <div class="tmain">{toastText}</div>
          <div class="tsub">{toastSub}</div>
          {#if toastLevel}
            <div class="tbar level"><span style:width="{toastLevel.value * 100}%" style:background={toastLevel.color}></span></div>
          {:else if p?.duration}
            <div class="tbar"><span style:width="{(position / p.duration) * 100}%"></span></div>
          {/if}
        </div>
      </div>
    {/key}
  {/if}
{/if}

<style>
  :global(body) {
    background: transparent !important;
  }
  .panel {
    position: fixed;
    inset: 8px;
    display: grid;
    grid-template-columns: 1fr auto;
    gap: 14px;
    padding: 16px 14px 12px 18px;
    border-radius: 18px;
    background: rgba(26, 22, 32, 0.95);
    border: 1px solid #ffffff14;
    box-shadow: 0 10px 30px #000b, inset 0 1px 0 #ffffff0d;
    outline: none;
    animation: drop 160ms var(--ease);
  }
  @keyframes drop {
    from {
      opacity: 0;
      transform: translateY(-6px) scale(0.985);
    }
  }
  .main {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .head {
    display: flex;
    gap: 12px;
    align-items: center;
  }
  .titles {
    min-width: 0;
  }
  .pod {
    color: var(--brass);
    font-size: 12px;
    font-weight: 600;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .title {
    font-size: 16.5px;
    line-height: 1.2;
    font-weight: 500;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .empty p {
    color: var(--muted);
    margin: 4px 0 0;
    font-size: 12.5px;
  }
  .err {
    color: var(--danger);
    font-size: 12px;
    line-height: 1.35;
  }
  .time {
    margin-top: -2px;
  }
  .clock {
    display: flex;
    justify-content: space-between;
    font-size: 11px;
    color: var(--muted);
    margin-top: -1px;
  }
  .transport {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .tb {
    width: 36px;
    height: 36px;
    border-radius: 99px;
    display: grid;
    place-items: center;
    color: var(--text);
  }
  .tb:hover {
    background: #ffffff12;
  }
  .tb.small {
    width: 30px;
    height: 30px;
    color: var(--muted);
  }
  .tb:disabled {
    opacity: 0.3;
  }
  .tb.small.swap {
    color: var(--brass);
  }
  .play {
    width: 42px;
    height: 42px;
    border-radius: 99px;
    display: grid;
    place-items: center;
    background: var(--brass);
    color: var(--brass-ink);
    position: relative;
  }
  .play.busy::after {
    content: "";
    position: absolute;
    inset: -4px;
    border-radius: 99px;
    border: 2px solid transparent;
    border-top-color: var(--brass);
    animation: spin 0.9s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  .speed {
    height: 26px;
    padding: 0 9px;
    border-radius: 99px;
    background: #ffffff10;
    font-size: 12px;
    font-weight: 650;
    margin-left: 4px;
  }
  .grow {
    flex: 1;
  }
  .foot {
    margin-top: auto;
    display: flex;
    justify-content: space-between;
    gap: 10px;
    font-size: 11.5px;
    color: var(--faint);
    white-space: nowrap;
  }
  .status {
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .status span {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .footr {
    flex: none;
    display: flex;
    gap: 12px;
  }
  .trim.sleep {
    color: var(--lilac);
  }
  .keys {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .keyhead {
    display: flex;
    align-items: center;
    justify-content: space-between;
    height: 22px;
    font-size: 12px;
    font-weight: 650;
    color: var(--muted);
  }
  .keys dl {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto minmax(0, 1fr);
    gap: 6px 8px;
    align-items: center;
    margin: 0;
    font-size: 11.5px;
  }
  .keys dt {
    display: flex;
    gap: 2px;
  }
  .keys dd {
    margin: 0 6px 0 0;
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .keys kbd {
    min-width: 17px;
    padding: 0 4px;
    font-size: 10.5px;
    background: #ffffff10;
    border-color: #ffffff1c;
  }
  .play:disabled {
    opacity: 0.4;
  }
  .status i {
    width: 6px;
    height: 6px;
    border-radius: 9px;
    background: var(--faint);
    flex: none;
  }
  .status.game {
    color: var(--teal);
  }
  .status.game i {
    background: var(--teal);
  }
  .status.voice {
    color: var(--lilac);
  }
  .status.voice i {
    background: var(--lilac);
    box-shadow: 0 0 0 3px var(--lilac-soft);
  }
  .chap {
    color: var(--muted);
    font-weight: 500;
  }
  .chap::before {
    content: "·";
    margin: 0 6px;
  }
  .trim {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 11.5px;
    color: var(--faint);
    padding: 1px 0;
  }
  .trim:hover {
    color: var(--text);
  }
  .trim.on {
    color: var(--brass);
  }
  .trim :global(svg) {
    color: var(--lilac);
  }
  .strips {
    display: flex;
    gap: 4px;
    padding: 6px 4px 0;
    border-radius: 12px;
    background: #00000038;
    box-shadow: inset 0 0 0 1px #ffffff0a;
    align-self: start;
  }

  .toast {
    position: fixed;
    inset: 8px;
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 0 18px 0 12px;
    border-radius: 16px;
    background: rgba(26, 22, 32, 0.94);
    border: 1px solid #ffffff14;
    box-shadow: 0 8px 24px #000a;
    animation: toast 1700ms var(--ease) forwards;
  }
  @keyframes toast {
    0% {
      opacity: 0;
      transform: translateY(-4px);
    }
    8%,
    82% {
      opacity: 1;
      transform: none;
    }
    100% {
      opacity: 0;
    }
  }
  .ticon {
    color: var(--brass);
    display: grid;
    place-items: center;
    width: 26px;
  }
  .ttext {
    min-width: 0;
    flex: 1;
  }
  .tmain {
    font-weight: 650;
    font-size: 15px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .tsub {
    color: var(--muted);
    font-size: 12.5px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .tbar {
    height: 3px;
    border-radius: 3px;
    background: #ffffff14;
    margin-top: 6px;
    overflow: hidden;
  }
  .tbar span {
    display: block;
    height: 100%;
    background: var(--brass);
  }
  .tbar.level {
    height: 4px;
  }
  .tbar.level span {
    border-radius: 3px;
    transition: width 140ms var(--ease);
  }
</style>
