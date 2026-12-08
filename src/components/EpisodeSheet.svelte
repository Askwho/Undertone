<script lang="ts">
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { api, type Chapter, type Episode } from "../lib/api";
  import { engine, player } from "../lib/engine.svelte";
  import { isDownloaded, playOrPause, queueAdd, setPlayed, toggleDownload, unqueue } from "../lib/actions";
  import { clock, pubDate, remaining, span } from "../lib/format";
  import { elsewhere, go, isKept, keeping, ui } from "../lib/store.svelte";
  import Artwork from "./Artwork.svelte";
  import Icon from "./Icon.svelte";

  let ep = $state<Episode | null>(null);
  let fetched = $state<Chapter[]>([]);

  $effect(() => {
    const id = ui.sheet;
    ui.libraryTick;
    if (id == null) {
      ep = null;
      fetched = [];
      return;
    }
    api.episode(id).then((e) => {
      if (ui.sheet === id) ep = e;
    });
    api
      .chapters(id)
      .then((c) => {
        if (ui.sheet === id) fetched = c;
      })
      .catch(() => {});
  });

  const current = $derived(ep != null && player.episode?.id === ep.id);
  const pos = $derived(current ? player.position : (ep?.position ?? 0));
  const queued = $derived(ep != null && ui.queue.some((q) => q.id === ep!.id));
  // The playing episode's chapters come from the player (it may know more than the feed).
  const chapters = $derived(current && player.chapters.length ? player.chapters : fetched);
  const chapterNow = $derived.by(() => {
    if (!current) return -1;
    let i = chapters.length - 1;
    while (i >= 0 && chapters[i].start > pos + 0.25) i--;
    return i;
  });

  function toChapter(c: Chapter) {
    if (!ep) return;
    if (current) {
      engine.seekTo(c.start);
      if (!player.playing) engine.play();
    } else engine.load(ep, { autoplay: true, at: c.start, keep: true });
  }

  // Make timestamps in show notes ("12:34", "1:02:03") jump to that point.
  const notes = $derived.by(() => {
    const html = ep?.description ?? "";
    let inLink = 0;
    return html
      .split(/(<[^>]+>)/)
      .map((part) => {
        if (part.startsWith("<")) {
          if (/^<a[\s>]/i.test(part)) inLink++;
          else if (/^<\/a>/i.test(part)) inLink = Math.max(0, inLink - 1);
          return part;
        }
        if (inLink) return part;
        return part.replace(/\b(\d{1,2}:)?([0-5]?\d):([0-5]\d)\b/g, (m, h, mm, ss) => {
          const t = (h ? parseInt(h) * 3600 : 0) + parseInt(mm) * 60 + parseInt(ss);
          return `<button class="ts" data-t="${t}">${m}</button>`;
        });
      })
      .join("");
  });

  function notesClick(e: MouseEvent) {
    const t = e.target as HTMLElement;
    const ts = t.closest("button.ts") as HTMLElement | null;
    if (ts && ep) {
      e.preventDefault();
      const at = +ts.dataset.t!;
      if (current) engine.seekTo(at);
      else engine.load(ep, { autoplay: true, at, keep: true });
      return;
    }
    const a = t.closest("a") as HTMLAnchorElement | null;
    if (a?.href) {
      e.preventDefault();
      openUrl(a.href);
    }
  }

  const downloaded = $derived(ep != null && isDownloaded(ep));
  const arriving = $derived(ep == null || downloaded ? null : (ui.progress[ep.id] ?? null));
  /** On another PC's library the button keeps a copy here, as the one on the row does. */
  const kept = $derived(ep != null && elsewhere() && isKept("episode", ep.id));
  const copying = $derived(ep != null && elsewhere() && !kept ? keeping("episode", ep.id) : null);
  function close() {
    ui.sheet = null;
  }

  // While the notes are open the keyboard belongs to them, not to the row behind
  // (where Delete would dismiss an episode out of sight). Closing hands it back.
  let sheet = $state<HTMLElement>();
  let opener: HTMLElement | null = null;
  $effect(() => {
    if (ui.sheet == null) return;
    const had = document.activeElement as HTMLElement | null;
    if (!sheet?.contains(had)) {
      opener = had;
      sheet?.focus();
    }
    return () => {
      if (ui.sheet == null && opener?.isConnected) opener.focus();
    };
  });
</script>

{#if ui.sheet != null}
  <div class="scrim" role="presentation" onclick={close}></div>
  <aside class="sheet" aria-label="Episode details" tabindex="-1" bind:this={sheet}>
    <button class="icon-btn close" onclick={close} aria-label="Close"><Icon name="x" /></button>
    {#if ep}
      <header>
        <Artwork podcastId={ep.podcastId} title={ep.podcastTitle} size={88} radius={12} eager />
        <div>
          <button class="pod" onclick={() => (close(), go({ name: "podcast", id: ep!.podcastId }))}>{ep.podcastTitle}</button>
          <h2 class="serif">{ep.title}</h2>
          <div class="meta">
            <span>{pubDate(ep.pubDate)}</span>
            {#if ep.duration}<span>{span(ep.duration)}</span>{/if}
            {#if pos > 5 && !ep.played}<span class="left">{remaining(pos, ep.duration)}</span>{/if}
          </div>
        </div>
      </header>
      <div class="actions">
        <button class="btn primary" onclick={() => playOrPause(ep!)}>
          <Icon name={current && player.playing ? "pause" : "play"} size={15} />
          {current && player.playing ? "Pause" : pos > 5 && !ep.played ? "Resume" : "Play"}
        </button>
        {#if queued}
          <button class="btn" onclick={() => unqueue(ep!)}><Icon name="x" size={15} />Remove from Up next</button>
        {:else}
          <button class="btn" onclick={() => queueAdd(ep!, true)}><Icon name="up" size={15} />Play next</button>
          <button class="btn" onclick={() => queueAdd(ep!, false)}><Icon name="queue" size={15} />Add to Up next</button>
        {/if}
        <button class="btn quiet" onclick={() => setPlayed(ep!, !ep!.played)}>
          <Icon name={ep.played ? "undo" : "check"} size={15} />{ep.played ? "Mark unplayed" : "Mark played"}
        </button>
        {#if elsewhere()}
          <button class="btn quiet" onclick={() => toggleDownload(ep!)} title={copying != null ? "Stop copying to this PC" : undefined}>
            <Icon name={kept ? "trash" : copying != null ? "x" : "download"} size={15} />
            {kept ? "Remove from this PC" : copying != null ? `Copying ${Math.round(copying * 100)}%` : "Keep on this PC"}
          </button>
        {:else}
          <button class="btn quiet" disabled={arriving != null} onclick={() => toggleDownload(ep!)}>
            <Icon name={downloaded ? "trash" : "download"} size={15} />
            {downloaded ? "Remove download" : arriving == null ? "Download" : arriving >= 0 ? `Downloading ${Math.round(arriving * 100)}%` : "Downloading"}
          </button>
        {/if}
        {#if ep.link}
          <button class="btn quiet" onclick={() => openUrl(ep!.link!)}><Icon name="link" size={15} />Website</button>
        {/if}
      </div>
      {#if chapters.length > 1}
        <section class="chapters" aria-label="Chapters">
          <h3>Chapters</h3>
          <ol>
            {#each chapters as c, i (c.start + c.title)}
              <li class:now={i === chapterNow} class:past={current && i < chapterNow}>
                <button onclick={() => toChapter(c)}>
                  <span class="ct num">{clock(c.start)}</span>
                  <span class="cn">{c.title}</span>
                </button>
                {#if c.url}
                  <button class="icon-btn clink" title="Open this chapter's link" onclick={() => openUrl(c.url!)}><Icon name="link" size={14} /></button>
                {/if}
              </li>
            {/each}
          </ol>
        </section>
      {/if}
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <div class="notes" onclick={notesClick}>
        {#if notes.trim()}
          {@html notes}
        {:else}
          <p class="empty">This episode has no show notes.</p>
        {/if}
      </div>
    {/if}
  </aside>
{/if}

<style>
  .scrim {
    position: fixed;
    inset: 40px 0 0 0;
    background: #0a080d99;
    z-index: 30;
    animation: fade 160ms var(--ease);
  }
  .sheet {
    position: fixed;
    top: 40px;
    right: 0;
    bottom: 0;
    width: min(560px, 92vw);
    background: var(--surface);
    border-left: 1px solid var(--line);
    z-index: 31;
    overflow-y: auto;
    padding: 28px 32px 40px;
    animation: slide 220ms var(--ease);
    user-select: text;
    outline: none;
  }
  @keyframes slide {
    from {
      transform: translateX(40px);
      opacity: 0;
    }
  }
  @keyframes fade {
    from {
      opacity: 0;
    }
  }
  .close {
    position: absolute;
    top: 14px;
    right: 14px;
  }
  header {
    display: flex;
    gap: 18px;
    align-items: flex-start;
    padding-right: 24px;
  }
  .pod {
    color: var(--brass);
    font-weight: 600;
    font-size: 13px;
    text-align: left;
  }
  .pod:hover {
    text-decoration: underline;
  }
  h2 {
    margin: 4px 0 6px;
    font-size: 24px;
    line-height: 1.2;
    font-weight: 500;
    letter-spacing: -0.005em;
  }
  .meta {
    display: flex;
    gap: 12px;
    color: var(--muted);
    font-size: 13px;
  }
  .left {
    color: var(--brass);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin: 22px 0 26px;
  }
  .chapters {
    margin: -6px 0 26px;
    user-select: none;
  }
  h3 {
    margin: 0 0 8px;
    font-size: 12.5px;
    font-weight: 650;
    color: var(--muted);
    letter-spacing: 0.02em;
  }
  ol {
    list-style: none;
    margin: 0;
    padding: 4px;
    border-radius: var(--r-md);
    background: var(--bg-deep);
    max-height: 264px;
    overflow-y: auto;
  }
  li {
    display: flex;
    align-items: center;
    border-radius: 7px;
  }
  li:hover {
    background: var(--surface-2);
  }
  li > button:first-child {
    flex: 1;
    min-width: 0;
    display: flex;
    gap: 12px;
    align-items: baseline;
    padding: 7px 10px;
    text-align: left;
    font-size: 13.5px;
  }
  .ct {
    flex: none;
    width: 52px;
    color: var(--faint);
    font-size: 12px;
  }
  .cn {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  li.past .cn {
    color: var(--muted);
  }
  li.now .cn,
  li.now .ct {
    color: var(--brass);
    font-weight: 600;
  }
  .clink {
    width: 28px;
    height: 28px;
    margin-right: 4px;
  }
  .notes {
    font-family: var(--serif);
    font-size: 16px;
    line-height: 1.62;
    color: #dcd5c8;
    max-width: 68ch;
    overflow-wrap: anywhere;
  }
  .notes :global(a) {
    color: var(--brass);
    text-decoration-color: #e0b66c66;
    text-underline-offset: 3px;
  }
  .notes :global(img) {
    max-width: 100%;
    height: auto;
    border-radius: 8px;
  }
  .notes :global(p) {
    margin: 0 0 0.9em;
  }
  .notes :global(ul),
  .notes :global(ol) {
    padding-left: 1.3em;
  }
  .notes :global(button.ts) {
    font-family: var(--sans);
    font-size: 0.82em;
    font-weight: 650;
    font-variant-numeric: tabular-nums;
    color: var(--brass);
    background: var(--brass-soft);
    padding: 1px 6px;
    border-radius: 5px;
  }
  .notes :global(button.ts:hover) {
    background: var(--brass);
    color: var(--brass-ink);
  }
  .empty {
    color: var(--faint);
    font-family: var(--sans);
    font-size: 14px;
  }
</style>
