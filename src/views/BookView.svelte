<script lang="ts">
  // One audiobook: where you are in it, its chapters, your bookmarks.
  import { untrack } from "svelte";
  import { bookMenu, bookTimeLeft, playBook, setBookOption, showBook } from "../lib/bookActions";
  import { api, type BookDetail, type Bookmark, type TrimLevel } from "../lib/api";
  import { engine, now, player } from "../lib/engine.svelte";
  import { clock, plural, span, speedLabel } from "../lib/format";
  import { elsewhere, go, isKept, keeping, notify, openMenuBelow, shownBooks, toggleKept, ui } from "../lib/store.svelte";
  import BookCover from "../components/BookCover.svelte";
  import Icon from "../components/Icon.svelte";

  let { id }: { id: number } = $props();

  let detail = $state<BookDetail | null>(null);
  let gone = $state(false);
  let optionsOpen = $state(false);
  let list = $state<HTMLElement>();
  const speedChoices = [0.8, 0.9, 1, 1.1, 1.2, 1.25, 1.3, 1.4, 1.5, 1.6, 1.75, 1.8, 2, 2.25, 2.5, 2.75, 3];

  $effect(() => {
    id;
    ui.books; // the shelf was re-read (a rescan, or new chapters arrived)
    api.book(id).then((d) => {
      detail = d;
      gone = !d;
    });
  });

  const book = $derived(detail?.book ?? null);
  /** This is the book in the player, so its place moves as it plays. */
  const live = $derived(player.book?.book.id === id);
  const pos = $derived(live ? now.bookPos : (book?.position ?? 0));
  const chapters = $derived(detail?.chapters ?? []);
  const here = $derived.by(() => {
    if (live) return player.chapterIdx;
    let i = 0;
    for (let n = 0; n < chapters.length; n++) if (chapters[n].at <= pos + 0.2) i = n;
    return i;
  });
  const begun = $derived(pos > 5 && !book?.finished);
  const pct = $derived(book && book.duration > 0 ? Math.min(100, (pos / book.duration) * 100) : 0);
  const speed = $derived(live ? player.speed : (book?.speed ?? ui.settings?.defaultSpeed ?? 1));
  /** Several files, each holding several chapters: the list is headed by part. */
  const parts = $derived(detail != null && detail.files.length > 1 && chapters.length > detail.files.length);
  const custom = $derived(book != null && (book.speed != null || book.trim != null));
  /** How many other books are on show on the same shelf. */
  const shelfMates = $derived(book?.series ? shownBooks().filter((b) => b.series === book.series && b.id !== book.id).length : 0);
  /** The same book recorded again: other editions, and copies kept off the shelf. Clips
   *  and samples far shorter than this one are left out. */
  const editions = $derived.by(() => {
    if (!book?.work) return [];
    const who = book.author.toLowerCase();
    return ui.books
      .filter((b) => b.id !== book.id && b.work === book.work && b.duration >= book.duration * 0.25)
      .filter((b) => !who || !b.author || b.author.toLowerCase() === who)
      .sort((a, b) => Number(a.hidden) - Number(b.hidden) || b.mtime - a.mtime);
  });

  // Open on the chapter you are in, if it is far down the list.
  let placed: number | null = null;
  $effect(() => {
    if (!detail || !list || placed === id) return;
    placed = id;
    const at = untrack(() => here);
    if (at < 6 || untrack(() => ui.restoreScroll) != null) return;
    requestAnimationFrame(() => list?.querySelector(".ch.here")?.scrollIntoView({ block: "center" }));
  });

  function showHere() {
    list?.querySelector(".ch.here")?.scrollIntoView({ block: "center", behavior: "smooth" });
  }

  async function addBookmark() {
    if (!detail || !book) return;
    const at = live ? engine.bookPosition() : book.position;
    const mark = await api.addBookmark(book.id, at, "");
    detail.bookmarks = [...detail.bookmarks, mark].sort((a, b) => a.position - b.position);
    notify("Bookmarked this place");
  }
  async function removeBookmark(m: Bookmark) {
    if (!detail) return;
    await api.deleteBookmark(m.id);
    detail.bookmarks = detail.bookmarks.filter((b) => b.id !== m.id);
    const bookId = id;
    notify("Bookmark removed", {
      label: "Undo",
      run: async () => {
        const back = await api.addBookmark(bookId, m.position, m.note);
        if (detail?.book.id === bookId) detail.bookmarks = [...detail.bookmarks, back].sort((a, b) => a.position - b.position);
      },
    });
  }
  const chapterAt = (at: number) => {
    let found = chapters[0];
    for (const c of chapters) if (c.at <= at + 0.2) found = c;
    return found;
  };
</script>

<div class="page">
  {#if book && detail}
    <header>
      <div class="art"><BookCover {book} size={208} radius={14} big eager /></div>
      <div class="info">
        {#if book.series && (shelfMates > 0 || book.seriesIndex != null)}
          <button class="series" onclick={() => go({ name: "shelf", series: book.series! })}>
            {#if book.series.toLowerCase() === book.title.toLowerCase()}
              On a shelf with {plural(shelfMates, "other book")}
            {:else}
              {book.series}{book.seriesIndex != null ? `, book ${book.seriesIndex}` : ""}{book.thread && book.thread !== book.series
                ? ` · ${book.thread}`
                : ""}
            {/if}
          </button>
        {/if}
        <h1 class="serif">{book.title}</h1>
        {#if book.author}<div class="author">{book.author}</div>{/if}
        <div class="stats">
          {#if book.narrator}<span>Read by {book.narrator}</span>{/if}
          {#if book.edition}<span class="edition">{book.edition}</span>{/if}
          {#if book.year}<span title="First published">{book.year}</span>{/if}
          <span>{span(book.duration)}</span>
          <span>{plural(chapters.length, "chapter")}</span>
          {#if detail.files.length > 1 && parts}<span>{detail.files.length} parts</span>{/if}
          {#if book.source === "feed"}<span title="Read from a podcast feed kept on this PC; new chapters appear as they are added">Still being added to</span>{/if}
          {#if speed !== 1}<span class="brass num">Plays at {speedLabel(speed)}×</span>{/if}
        </div>

        <div class="progress">
          <div class="rail"><span style:width="{book.finished ? 100 : pct}%"></span></div>
          <span class="num">
            {#if book.finished}
              Finished
            {:else if begun}
              {Math.floor(pct)}% · {span(bookTimeLeft(book, pos)) || "moments"} left{speed !== 1 ? ` at ${speedLabel(speed)}×` : ""}
            {:else}
              Not started · {span(book.duration / speed)}{speed !== 1 ? ` at ${speedLabel(speed)}×` : ""}
            {/if}
          </span>
        </div>

        <div class="actions">
          <button class="btn primary" onclick={() => playBook(book)} disabled={book.missing}>
            <Icon name={live && player.playing ? "pause" : "play"} size={14} />
            {live && player.playing ? "Pause" : book.finished ? "Listen again" : begun ? "Resume" : "Play"}
          </button>
          <button class="btn" onclick={addBookmark} disabled={!begun} title="Mark this place so you can come back to it"><Icon name="bookmark" size={15} />Bookmark</button>
          <button class="btn" class:on={optionsOpen} onclick={() => (optionsOpen = !optionsOpen)} aria-expanded={optionsOpen}>
            <Icon name="sliders" size={15} />Playback{#if custom}<i class="customdot" title="This book has its own settings"></i>{/if}
          </button>
          {#if elsewhere()}
            {@const kept = isKept("book", book.id)}
            {@const copying = keeping("book", book.id)}
            <button
              class="btn"
              class:on={kept}
              onclick={() => toggleKept("book", book.id, book.title)}
              title={kept
                ? `A copy is kept on this PC, so it plays even when ${ui.library.hostName} can't be reached. Click to remove it.`
                : copying != null
                  ? "Click to stop copying"
                  : `Copy it to this PC, to play when ${ui.library.hostName} can't be reached`}
            >
              <Icon name={kept ? "check" : copying != null ? "x" : "download"} size={15} />
              <span class="num">{kept ? "On this PC" : copying != null ? `Copying ${Math.round(copying * 100)}%` : "Keep on this PC"}</span>
            </button>
          {/if}
          <button class="btn" onclick={(e) => openMenuBelow(e, bookMenu(book, { onPage: true }))} aria-label="More actions" title="More"><Icon name="more" size={16} /></button>
        </div>

        {#if optionsOpen}
          <div class="options">
            <label for="bk-speed">Speed</label>
            <select id="bk-speed" class="field" value={book.speed == null ? "" : String(book.speed)} onchange={(e) => setBookOption(book, { speed: e.currentTarget.value ? +e.currentTarget.value : null })}>
              <option value="">The usual speed ({speedLabel(ui.settings?.defaultSpeed ?? 1)}×)</option>
              {#each speedChoices as n}<option value={String(n)}>{speedLabel(n)}×</option>{/each}
              {#if book.speed != null && !speedChoices.includes(book.speed)}<option value={String(book.speed)}>{speedLabel(book.speed)}×</option>{/if}
            </select>
            <label for="bk-trim">Trim silence</label>
            <select id="bk-trim" class="field" value={book.trim ?? ""} onchange={(e) => setBookOption(book, { trim: (e.currentTarget.value || null) as TrimLevel | null })}>
              <option value="">The usual setting ({ui.settings?.trimSilence ?? "off"})</option>
              <option value="off">Off</option>
              <option value="mild">Mild</option>
              <option value="medium">Medium</option>
              <option value="max">Max</option>
            </select>
          </div>
        {/if}

        {#if book.missing}
          <p class="notice warn">This book's files weren't found when the folders were last read. Your place in it is kept; it will be back when its folder is.</p>
        {:else if book.hidden}
          <p class="notice">
            Kept off the shelves{book.hiddenReason ? `: ${book.hiddenReason.charAt(0).toLowerCase()}${book.hiddenReason.slice(1)}` : " because you hid it"}.
            <button class="link" onclick={() => showBook(book)}>Put it on the shelf</button>
          </p>
        {/if}
      </div>
    </header>

    {#if detail.bookmarks.length}
      <section>
        <h2>Bookmarks</h2>
        {#each detail.bookmarks as m (m.id)}
          <div class="mark">
            <button class="mark-go" onclick={() => engine.playBookAt(book.id, m.position)} title="Play from here">
              <Icon name="bookmark" size={15} />
              <span class="mark-title">{chapterAt(m.position)?.title ?? book.title}</span>
              <span class="mark-at num">{clock(m.position - (chapterAt(m.position)?.at ?? 0))} in · {Math.floor((m.position / book.duration) * 100)}% of the book</span>
            </button>
            <button class="icon-btn" onclick={() => removeBookmark(m)} aria-label="Remove this bookmark" title="Remove"><Icon name="x" size={15} /></button>
          </div>
        {/each}
      </section>
    {/if}

    {#if editions.length}
      <section>
        <h2>Other editions</h2>
        {#each editions as e (e.id)}
          <button class="edrow" onclick={() => go({ name: "book", id: e.id })} title="Open this edition">
            <BookCover book={e} size={40} radius={6} />
            <span class="edtext">
              <span class="edtitle">{e.edition ?? e.title}{#if e.author}<small>{e.author}</small>{/if}</span>
              <span class="edwhy">
                {span(e.duration)}{e.narrator ? ` · read by ${e.narrator}` : ""} ·
                {#if !e.hidden}on the shelf{:else if e.hiddenReason}kept off the shelf: {e.hiddenReason.charAt(0).toLowerCase()}{e.hiddenReason.slice(1)}{:else}you took it off the shelf{/if}
              </span>
            </span>
            {#if e.position > 5 && !e.finished}<span class="edplace num">{Math.floor((e.position / e.duration) * 100)}% heard</span>{/if}
          </button>
        {/each}
      </section>
    {/if}

    <section bind:this={list}>
      <div class="listhead">
        <h2>Chapters</h2>
        {#if begun && chapters.length > 12}<button class="btn quiet" onclick={showHere}>Show where I am</button>{/if}
      </div>
      {#each chapters as ch, i (ch.idx)}
        {#if parts && (i === 0 || chapters[i - 1].fileIdx !== ch.fileIdx)}
          <div class="part">{detail.files[ch.fileIdx]?.title || `Part ${ch.fileIdx + 1}`}</div>
        {/if}
        <button
          class="ch"
          class:here={i === here && (begun || live)}
          class:heard={book.finished || (i < here && begun)}
          onclick={() => engine.playBookAt(book.id, ch.at)}
          title="Play from this chapter"
        >
          <span class="n num">{#if book.finished || (i < here && begun)}<Icon name="check" size={13} />{:else}{i + 1}{/if}</span>
          <span class="t">{ch.title}</span>
          {#if i === here && (begun || live)}
            <span class="bar"><i style:width="{ch.duration > 0 ? Math.min(100, ((pos - ch.at) / ch.duration) * 100) : 0}%"></i></span>
            <span class="d num">-{clock(Math.max(0, ch.at + ch.duration - pos) / speed)}</span>
          {:else}
            <span class="d num">{clock(ch.duration)}</span>
          {/if}
        </button>
      {/each}
    </section>
  {:else if gone}
    <p class="empty">That book isn't in the library any more. <button class="link" onclick={() => go({ name: "books" })}>Back to Audiobooks</button></p>
  {/if}
</div>

<style>
  .page {
    padding: 28px 36px 60px;
    max-width: 1000px;
  }
  header {
    display: flex;
    gap: 30px;
    margin-bottom: 30px;
  }
  .art {
    border-radius: 14px;
    box-shadow: 0 14px 36px #0008;
    align-self: flex-start;
  }
  .info {
    min-width: 0;
    flex: 1;
  }
  .series {
    color: var(--muted);
    font-size: 12.5px;
    font-weight: 600;
    letter-spacing: 0.02em;
  }
  .series:hover {
    color: var(--brass);
  }
  h1 {
    font-size: 36px;
    line-height: 1.08;
    font-weight: 450;
    letter-spacing: -0.014em;
    margin: 2px 0 6px;
    text-wrap: balance;
  }
  .author {
    color: var(--brass);
    font-weight: 600;
  }
  .stats {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 14px;
    color: var(--muted);
    font-size: 13px;
    margin-top: 8px;
  }
  .edition {
    font-style: italic;
  }
  .brass {
    color: var(--brass);
  }
  .progress {
    display: flex;
    align-items: center;
    gap: 14px;
    margin-top: 18px;
    color: var(--muted);
    font-size: 13px;
  }
  .progress > .num {
    flex: none;
  }
  .progress .rail {
    flex: 0 1 300px;
    min-width: 60px;
    height: 5px;
    border-radius: 5px;
    background: var(--surface-3);
    overflow: hidden;
  }
  .progress .rail span {
    display: block;
    height: 100%;
    background: var(--brass);
    border-radius: 5px;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin-top: 18px;
  }
  .btn.on {
    background: var(--surface-3);
  }
  .customdot {
    width: 6px;
    height: 6px;
    border-radius: 9px;
    background: var(--brass);
    margin-left: -2px;
  }
  .options {
    display: grid;
    grid-template-columns: auto minmax(220px, 320px);
    gap: 8px 20px;
    align-items: center;
    justify-content: start;
    margin-top: 14px;
    padding: 16px 18px;
    border-radius: var(--r-lg);
    background: var(--surface);
  }
  .options label {
    font-size: 13px;
    color: var(--muted);
  }
  .options select {
    height: 32px;
    font-size: 13px;
  }
  .notice {
    margin: 16px 0 0;
    font-size: 13px;
    color: var(--muted);
    max-width: 64ch;
  }
  .notice.warn {
    color: var(--danger);
  }
  .link {
    color: var(--brass);
    text-decoration: underline;
    text-decoration-color: #e0b66c66;
    text-underline-offset: 3px;
  }
  section {
    margin-bottom: 30px;
  }
  h2 {
    font-size: 15px;
    font-weight: 650;
    margin: 0 0 8px 12px;
  }
  .listhead {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: 4px;
  }
  .listhead h2 {
    margin-bottom: 0;
  }
  .part {
    margin: 22px 12px 6px;
    padding-bottom: 6px;
    border-bottom: 1px solid var(--line-soft);
    font-family: var(--serif);
    font-size: 17px;
    color: var(--text);
  }
  .part:first-of-type {
    margin-top: 10px;
  }
  .ch {
    display: grid;
    grid-template-columns: 34px minmax(0, 1fr) auto auto;
    align-items: center;
    gap: 12px;
    width: 100%;
    min-height: 38px;
    padding: 6px 12px;
    border-radius: var(--r-md);
    text-align: left;
    content-visibility: auto;
    contain-intrinsic-size: auto 38px;
  }
  .ch:hover {
    background: var(--surface);
  }
  .n {
    color: var(--faint);
    font-size: 12.5px;
    text-align: right;
    display: grid;
    justify-items: end;
  }
  .t {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .d {
    color: var(--faint);
    font-size: 12.5px;
    min-width: 56px;
    text-align: right;
  }
  .heard .t {
    color: var(--faint);
  }
  .heard .n {
    color: var(--brass);
    opacity: 0.7;
  }
  .here {
    background: var(--surface);
  }
  .here .t {
    color: var(--brass);
    font-weight: 600;
  }
  .here .d {
    color: var(--muted);
  }
  .bar {
    width: 120px;
    height: 4px;
    border-radius: 4px;
    background: var(--surface-3);
    overflow: hidden;
  }
  .bar i {
    display: block;
    height: 100%;
    background: var(--brass);
  }
  .edrow {
    display: flex;
    align-items: center;
    gap: 12px;
    width: 100%;
    padding: 6px 12px;
    border-radius: var(--r-md);
    text-align: left;
  }
  .edrow:hover {
    background: var(--surface);
  }
  .edtext {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .edtitle {
    font-weight: 600;
    font-size: 13.5px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .edtitle small {
    margin-left: 8px;
    color: var(--faint);
    font-weight: 400;
  }
  .edwhy {
    color: var(--faint);
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .edplace {
    flex: none;
    color: var(--brass);
    font-size: 12px;
  }
  .mark {
    display: flex;
    align-items: center;
    gap: 6px;
    padding-right: 4px;
    border-radius: var(--r-md);
  }
  .mark:hover {
    background: var(--surface);
  }
  .mark-go {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 8px 12px;
    text-align: left;
    color: var(--brass);
  }
  .mark-title {
    color: var(--text);
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .mark-at {
    flex: none;
    margin-left: auto;
    color: var(--faint);
    font-size: 12.5px;
  }
  .empty {
    color: var(--faint);
  }
</style>
