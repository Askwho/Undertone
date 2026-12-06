<script lang="ts">
  import { open } from "@tauri-apps/plugin-dialog";
  import { api, type Episode } from "../lib/api";
  import { bookTimeLeft, playBook } from "../lib/bookActions";
  import { decks, engine, now, player } from "../lib/engine.svelte";
  import { prettyKey, remaining, span } from "../lib/format";
  import { go, notify, ui } from "../lib/store.svelte";
  import Artwork from "../components/Artwork.svelte";
  import BookCover from "../components/BookCover.svelte";
  import EpisodeRow from "../components/EpisodeRow.svelte";
  import Icon from "../components/Icon.svelte";

  let progress = $state<Episode[]>([]);
  let latest = $state<Episode[]>([]);

  $effect(() => {
    ui.libraryTick;
    ui.podcasts.length;
    api.inProgress().then((v) => (progress = v));
    api.latest(0, 12).then((v) => (latest = v));
  });

  /** The audiobook in the player, when it is one; it takes the top of the page. */
  const liveBook = $derived(player.book?.book ?? null);
  /** The audiobook you are in the middle of but aren't playing: it waits beside the podcast. */
  const waitingBook = $derived(!liveBook && decks.book && !decks.book.finished ? decks.book : null);
  const bookPos = $derived(liveBook ? now.bookPos : (waitingBook?.position ?? 0));
  const other = $derived(now.other);
  const hero = $derived(liveBook ? null : (player.episode ?? progress[0] ?? ui.queue[0] ?? null));
  const heroIsCurrent = $derived(hero != null && player.episode?.id === hero.id);
  const heroPos = $derived(heroIsCurrent ? player.position : (hero?.position ?? 0));
  const heroDur = $derived(heroIsCurrent && player.duration ? player.duration : (hero?.duration ?? 0));
  const more = $derived(progress.filter((e) => e.id !== hero?.id).slice(0, 5));
  const keys = $derived(ui.settings?.hotkeys);

  async function importOpml() {
    const path = await open({ multiple: false, filters: [{ name: "Podcast subscriptions", extensions: ["opml", "xml"] }] });
    if (!path) return;
    try {
      const n = await api.importOpml(path as string);
      notify(n ? `Added ${n} podcasts. Fetching their episodes now.` : "Those podcasts are already in your library.");
    } catch (e) {
      notify(String(e));
    }
  }
</script>

<div class="page">
  {#if ui.podcasts.length === 0 && !liveBook && !waitingBook}
    <section class="welcome">
      <h1 class="serif">Something to listen to while you play.</h1>
      <p>
        Undertone sits in the tray and plays podcasts under your games. It turns the game down a little while you listen,
        lifts voices over loud moments, and gets out of the way when your friends talk.
      </p>
      <div class="cta">
        <button class="btn primary" onclick={importOpml}><Icon name="file" size={16} />Import subscriptions (OPML)</button>
        <button class="btn" onclick={() => go({ name: "add" })}><Icon name="plus" size={16} />Find a podcast</button>
      </div>
    </section>
  {:else}
    {#if liveBook}
      <section class="hero">
        <button class="hero-art" onclick={() => go({ name: "book", id: liveBook.id })} aria-label="Open the book">
          <BookCover book={liveBook} size={148} radius={14} big eager />
        </button>
        <div class="hero-text">
          <button class="hero-pod" onclick={() => go({ name: "book", id: liveBook.id })}>{liveBook.title}{liveBook.author ? `, ${liveBook.author}` : ""}</button>
          <button class="hero-title serif" onclick={() => go({ name: "book", id: liveBook.id })}>{now.chapter?.title ?? liveBook.title}</button>
          <div class="hero-progress">
            <div class="rail"><span style:width="{liveBook.duration ? Math.min(100, (bookPos / liveBook.duration) * 100) : 0}%"></span></div>
            <span class="num">{Math.floor(liveBook.duration ? (bookPos / liveBook.duration) * 100 : 0)}% · {span(now.bookLeft) || "moments"} left in the book</span>
          </div>
          <div class="hero-actions">
            <button class="btn primary" onclick={() => engine.toggle()}>
              <Icon name={player.playing ? "pause" : "play"} size={15} />{player.playing ? "Pause" : "Resume"}
            </button>
            {#if other}
              <button class="btn switch" onclick={() => engine.swap()} title="Switch to {other.title}. Your book keeps its place (B)">
                <Icon name="listen" size={15} /><span>Switch to {other.title}</span>
              </button>
            {/if}
          </div>
        </div>
      </section>
    {/if}
    {#if hero}
      <section class="hero">
        <Artwork podcastId={hero.podcastId} title={hero.podcastTitle} size={148} radius={14} eager />
        <div class="hero-text">
          <button class="hero-pod" onclick={() => go({ name: "podcast", id: hero.podcastId })}>{hero.podcastTitle}</button>
          <button class="hero-title serif" onclick={() => (ui.sheet = hero.id)}>{hero.title}</button>
          {#if heroDur}
            <div class="hero-progress">
              <div class="rail"><span style:width="{Math.min(100, (heroPos / heroDur) * 100)}%"></span></div>
              <span class="num">{remaining(heroPos, heroDur)}</span>
            </div>
          {/if}
          <div class="hero-actions">
            <button class="btn primary" onclick={() => (heroIsCurrent ? engine.toggle() : engine.playEpisode(hero.id))}>
              <Icon name={heroIsCurrent && player.playing ? "pause" : "play"} size={15} />
              {heroIsCurrent && player.playing ? "Pause" : heroPos > 5 ? "Resume" : "Play"}
            </button>
            {#if keys?.overlay}
              <span class="hint">In a game, press <kbd>{prettyKey(keys.overlay)}</kbd> for controls</span>
            {/if}
          </div>
        </div>
      </section>
    {/if}

    {#if waitingBook}
      <section class="bookstrip">
        <button class="strip-open" onclick={() => go({ name: "book", id: waitingBook.id })}>
          <BookCover book={waitingBook} size={64} radius={8} eager />
          <span class="strip-text">
            <span class="strip-label">Your book</span>
            <span class="strip-title serif">{waitingBook.title}</span>
            <span class="strip-left num">
              {Math.floor(waitingBook.duration ? (bookPos / waitingBook.duration) * 100 : 0)}% · {span(bookTimeLeft(waitingBook)) || "moments"} left
            </span>
          </span>
        </button>
        <button class="btn" onclick={() => playBook(waitingBook)} title="The podcast keeps its place (B)"><Icon name="book" size={15} />Back to your book</button>
      </section>
    {/if}

    {#if more.length}
      <section>
        <h2>Pick up where you left off</h2>
        {#each more as ep (ep.id)}<EpisodeRow {ep} />{/each}
      </section>
    {/if}

    <section>
      <div class="head">
        <h2>Up next</h2>
        {#if ui.queue.length > 4}<button class="btn quiet" onclick={() => go({ name: "queue" })}>See all {ui.queue.length}</button>{/if}
      </div>
      {#if ui.queue.length}
        {#each ui.queue.slice(0, 4) as ep (ep.id)}<EpisodeRow {ep} inQueue />{/each}
      {:else}
        <p class="empty">Up next is empty. Right-click an episode and choose Add to Up next, and it will play when the current one ends.</p>
      {/if}
    </section>

    <section>
      <div class="head">
        <h2>New episodes</h2>
        <button class="btn quiet" onclick={() => go({ name: "latest" })}>See all</button>
      </div>
      {#each latest as ep (ep.id)}<EpisodeRow {ep} />{/each}
      {#if !latest.length}
        <p class="empty">
          {ui.refresh?.running ? "Fetching episodes from your podcasts…" : "No unplayed episodes. You're all caught up."}
        </p>
      {/if}
    </section>
  {/if}
</div>

<style>
  .page {
    padding: 28px 36px 60px;
    max-width: 1060px;
  }
  .welcome {
    padding: 72px 0 0;
    max-width: 620px;
  }
  .welcome h1 {
    font-size: 42px;
    line-height: 1.1;
    font-weight: 450;
    letter-spacing: -0.015em;
    margin: 0 0 18px;
  }
  .welcome p {
    color: var(--muted);
    font-size: 16px;
    line-height: 1.6;
    margin: 0 0 28px;
  }
  .cta {
    display: flex;
    gap: 10px;
  }
  .hero {
    display: flex;
    gap: 28px;
    align-items: center;
    padding: 8px 0 34px;
  }
  .hero-art {
    border-radius: 14px;
    box-shadow: 0 12px 30px #0007;
  }
  .switch {
    min-width: 0;
    max-width: 380px;
  }
  .switch span {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  /* The audiobook you are in, waiting beside the podcast. */
  .bookstrip {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 10px 16px 10px 10px;
    margin: -8px 0 30px;
    border-radius: var(--r-lg);
    background: var(--surface);
    max-width: 640px;
  }
  .strip-open {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 14px;
    text-align: left;
  }
  .strip-text {
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .strip-label {
    font-size: 11.5px;
    font-weight: 650;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--brass);
  }
  .strip-title {
    font-size: 18px;
    font-weight: 500;
    line-height: 1.2;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .strip-left {
    font-size: 12.5px;
    color: var(--muted);
  }
  .hero-text {
    min-width: 0;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 6px;
  }
  .hero-pod {
    color: var(--brass);
    font-weight: 600;
    font-size: 13.5px;
  }
  .hero-title {
    font-size: 32px;
    line-height: 1.12;
    font-weight: 450;
    letter-spacing: -0.012em;
    text-align: left;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .hero-pod:hover,
  .hero-title:hover {
    text-decoration: underline;
    text-decoration-thickness: 1px;
    text-underline-offset: 4px;
  }
  .hero-progress {
    display: flex;
    align-items: center;
    gap: 12px;
    color: var(--muted);
    font-size: 12.5px;
    margin-top: 4px;
  }
  .hero-progress .rail {
    width: 220px;
    height: 4px;
    background: var(--surface-3);
    border-radius: 4px;
    overflow: hidden;
  }
  .hero-progress .rail span {
    display: block;
    height: 100%;
    background: var(--brass);
  }
  .hero-actions {
    display: flex;
    align-items: center;
    gap: 16px;
    margin-top: 12px;
  }
  .hint {
    color: var(--faint);
    font-size: 12.5px;
  }
  kbd {
    font-family: var(--sans);
    font-size: 11.5px;
    font-weight: 650;
    color: var(--text);
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-bottom-width: 2px;
    border-radius: 5px;
    padding: 1px 6px;
  }
  section {
    margin-bottom: 30px;
  }
  .head {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
  }
  h2 {
    font-size: 15px;
    font-weight: 650;
    margin: 0 0 8px 12px;
    color: var(--text);
  }
  .empty {
    color: var(--faint);
    margin: 4px 12px;
    max-width: 60ch;
  }
</style>
