<script lang="ts">
  import type { Episode } from "../lib/api";
  import { dismiss, episodeMenu, isDownloaded, isQueued, playOrPause, putBack, queueAdd, setPlayed, toggleDownload, unqueue } from "../lib/actions";
  import { player } from "../lib/engine.svelte";
  import { pubDate, remaining, span } from "../lib/format";
  import { elsewhere, isKept, keeping, openMenu, ui } from "../lib/store.svelte";
  import Artwork from "./Artwork.svelte";
  import Icon from "./Icon.svelte";

  let {
    ep,
    showArt = true,
    inQueue = false,
    inbox,
    dismissed = false,
  }: {
    ep: Episode;
    showArt?: boolean;
    inQueue?: boolean;
    /** The row is in the Inbox: the episodes loaded there, so bulk dismissals can drop them at once. */
    inbox?: Episode[];
    /** The row is in the Inbox's list of dismissed episodes. */
    dismissed?: boolean;
  } = $props();

  const menu = () => episodeMenu(ep, { inQueue, showPodcast: showArt, inbox });

  const current = $derived(player.episode?.id === ep.id);
  const playing = $derived(current && player.playing);
  const pos = $derived(current ? player.position : ep.position);
  const dur = $derived(current && player.duration ? player.duration : ep.duration);
  const started = $derived(!ep.played && pos > 5);
  const progress = $derived(started && dur ? Math.min(1, pos / dur) : 0);
  const queued = $derived(inQueue || isQueued(ep));
  const downloaded = $derived(isDownloaded(ep));
  /** How much of a download has arrived: 0 to 1, -1 when the size isn't known, null when none is under way. */
  const arriving = $derived(downloaded ? null : (ui.progress[ep.id] ?? null));
  /** A copy is kept on this PC (from another PC's library), or is being made. */
  const kept = $derived(elsewhere() && isKept("episode", ep.id));
  const copying = $derived(elsewhere() && !kept ? keeping("episode", ep.id) : null);

  /** Runs an action from a button inside the row without also opening the notes. */
  const act = (fn: () => void) => (e: MouseEvent) => {
    e.stopPropagation();
    fn();
  };
</script>

<div
  class="row"
  class:current
  class:played={ep.played && !current}
  role="button"
  tabindex="0"
  data-ep={ep.id}
  onclick={() => (ui.sheet = ep.id)}
  onkeydown={(e) => {
    if (e.target !== e.currentTarget) return;
    if (e.key === "Enter") ui.sheet = ep.id;
    else if (e.key === " ") {
      e.preventDefault();
      e.stopPropagation();
      playOrPause(ep);
    } else if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
      e.preventDefault();
      const r = e.currentTarget.getBoundingClientRect();
      openMenu({ x: r.left + 60, y: r.top + r.height / 2 }, menu());
    }
  }}
  oncontextmenu={(e) => openMenu(e, menu())}
>
  <button class="play" class:on={playing} onclick={act(() => playOrPause(ep))} aria-label={playing ? "Pause" : "Play"}>
    {#if playing}
      <span class="bars" aria-hidden="true"><i></i><i></i><i></i></span>
    {:else}
      <Icon name="play" size={16} />
    {/if}
  </button>
  {#if showArt}
    <Artwork podcastId={ep.podcastId} title={ep.podcastTitle} size={44} radius={7} />
  {/if}
  <div class="text">
    <div class="title">{ep.title}</div>
    <div class="meta">
      {#if showArt}<span class="pod">{ep.podcastTitle}</span>{/if}
      <span>{pubDate(ep.pubDate)}</span>
      {#if started}
        <span class="left">{remaining(pos, dur)}</span>
      {:else if dur}
        <span>{span(dur)}</span>
      {/if}
      {#if ep.played}<span class="tag">Played</span>{/if}
      {#if kept}
        <span class="tag dl" title="A copy is kept on this PC: it plays even when {ui.library.hostName} can't be reached">On this PC</span>
      {:else if copying != null}
        <span class="tag dl arriving num">Copying {Math.round(copying * 100)}%</span>
      {:else if downloaded}
        {#if elsewhere()}
          <span class="tag dl" title="Downloaded on {ui.library.hostName}">On {ui.library.hostName}</span>
        {:else}
          <span class="tag dl" title="Downloaded: plays without a connection">Offline</span>
        {/if}
      {:else if arriving != null}
        <span class="tag dl arriving num">{arriving >= 0 ? `Downloading ${Math.round(arriving * 100)}%` : "Downloading"}</span>
      {/if}
    </div>
    {#if progress > 0}
      <div class="progress"><span style:width="{progress * 100}%"></span></div>
    {/if}
  </div>
  <div class="actions">
    {#if dismissed}
      <button class="icon-btn" title="Put back in the Inbox" onclick={act(() => putBack(ep))}><Icon name="undo" size={16} /></button>
    {:else if queued}
      <button class="icon-btn" title="Remove from Up next" onclick={act(() => unqueue(ep))}><Icon name="x" size={16} /></button>
    {:else}
      <button class="icon-btn" title="Play next{inbox ? ' (Shift+Q)' : ''}" onclick={act(() => queueAdd(ep, true))}><Icon name="up" size={16} /></button>
      <button class="icon-btn" title="Add to Up next{inbox ? ' (Q)' : ''}" onclick={act(() => queueAdd(ep, false))}><Icon name="queue" size={17} /></button>
    {/if}
    {#if inbox}
      <button class="icon-btn" title="Dismiss from the Inbox (Delete)" onclick={act(() => dismiss(ep))}><Icon name="dismiss" size={16} /></button>
    {:else if !dismissed}
      <button class="icon-btn" title={ep.played ? "Mark as unplayed" : "Mark as played"} onclick={act(() => setPlayed(ep, !ep.played))}>
        <Icon name={ep.played ? "undo" : "check"} size={16} />
      </button>
      {#if elsewhere()}
        <button
          class="icon-btn"
          title={kept ? "Remove from this PC" : copying != null ? "Stop copying to this PC" : "Keep on this PC"}
          onclick={act(() => toggleDownload(ep))}
        >
          <Icon name={kept ? "trash" : copying != null ? "x" : "download"} size={16} />
        </button>
      {:else}
        <button
          class="icon-btn"
          title={downloaded ? "Remove download" : arriving != null ? "Downloading" : "Download"}
          disabled={arriving != null}
          onclick={act(() => toggleDownload(ep))}
        >
          <Icon name={downloaded ? "trash" : "download"} size={16} />
        </button>
      {/if}
    {/if}
    <button class="icon-btn" title="More" aria-label="More actions" onclick={(e) => openMenu(e, menu())}>
      <Icon name="more" size={16} />
    </button>
  </div>
</div>

<style>
  .row {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 10px 12px;
    border-radius: var(--r-md);
    cursor: pointer;
    position: relative;
  }
  .row:hover {
    background: var(--surface);
  }
  .row.current {
    background: linear-gradient(90deg, var(--brass-soft), transparent 70%);
  }
  .play {
    flex: none;
    width: 34px;
    height: 34px;
    border-radius: 999px;
    display: grid;
    place-items: center;
    color: var(--text);
    background: var(--surface-2);
    transition: background 120ms var(--ease), color 120ms var(--ease);
  }
  .play :global(svg) {
    margin-left: 2px;
  }
  .row:hover .play,
  .play.on {
    background: var(--brass);
    color: var(--brass-ink);
  }
  .bars {
    display: flex;
    gap: 2px;
    align-items: flex-end;
    height: 12px;
  }
  .bars i {
    width: 3px;
    background: currentColor;
    border-radius: 2px;
    animation: bar 0.9s ease-in-out infinite;
  }
  .bars i:nth-child(2) {
    animation-delay: -0.3s;
  }
  .bars i:nth-child(3) {
    animation-delay: -0.6s;
  }
  @keyframes bar {
    0%,
    100% {
      height: 4px;
    }
    50% {
      height: 12px;
    }
  }
  .text {
    flex: 1;
    min-width: 0;
  }
  .title {
    font-weight: 560;
    font-size: 14px;
    line-height: 1.3;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .played .title {
    color: var(--muted);
    font-weight: 450;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 12px;
    margin-top: 3px;
    color: var(--muted);
    font-size: 12.5px;
  }
  .meta .pod {
    color: var(--text);
    opacity: 0.8;
    max-width: 280px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .meta .left {
    color: var(--brass);
  }
  .tag {
    color: var(--faint);
  }
  .tag.dl {
    color: var(--teal);
  }
  .tag.arriving {
    animation: breathe 1.6s ease-in-out infinite;
  }
  @keyframes breathe {
    50% {
      opacity: 0.55;
    }
  }
  .actions .icon-btn:disabled {
    opacity: 0.35;
    cursor: default;
  }
  .progress {
    margin-top: 7px;
    height: 3px;
    background: var(--surface-3);
    border-radius: 3px;
    max-width: 320px;
    overflow: hidden;
  }
  .progress span {
    display: block;
    height: 100%;
    background: var(--brass);
  }
  .actions {
    display: flex;
    gap: 2px;
    opacity: 0;
    transition: opacity 120ms var(--ease);
  }
  .row:hover .actions,
  .row:focus-within .actions {
    opacity: 1;
  }
</style>
