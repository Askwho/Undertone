<script lang="ts">
  // The audiobook shelves: every book found in the library folders, or (given `series`)
  // the books that share one shelf.
  import { open } from "@tauri-apps/plugin-dialog";
  import { bookMenu, bookTimeLeft, playBook } from "../lib/bookActions";
  import { api, type Book } from "../lib/api";
  import { player } from "../lib/engine.svelte";
  import { plural, span } from "../lib/format";
  import { elsewhere, go, notify, openMenu, saveSettings, shownBooks, ui } from "../lib/store.svelte";
  import BookCover from "../components/BookCover.svelte";
  import Icon from "../components/Icon.svelte";

  let { series = null }: { series?: string | null } = $props();

  let filter = $state("");
  let sort = $state<"recent" | "title">(localStorage.getItem("undertone.bookSort") === "title" ? "title" : "recent");
  function setSort(v: "recent" | "title") {
    sort = v;
    localStorage.setItem("undertone.bookSort", v);
  }
  /** How a shelf is laid out: by the threads of the series, in series order, or A to Z. */
  type Arrange = "threads" | "order" | "title";
  const savedArrange = (): Arrange => {
    try {
      const v = localStorage.getItem("undertone.shelfArrange");
      return v === "order" || v === "title" ? v : "threads";
    } catch {
      return "threads";
    }
  };
  let arrange = $state<Arrange>(savedArrange());
  function setArrange(v: Arrange) {
    arrange = v;
    try {
      localStorage.setItem("undertone.shelfArrange", v);
    } catch {}
  }
  let foldersOpen = $state(false);
  let hiddenOpen = $state(false);

  type Tile = { kind: "book"; book: Book } | { kind: "shelf"; name: string; books: Book[] };

  const bare = (t: string) => t.replace(/^(the|a|an)\s+/i, "");
  const byTitle = (a: string, b: string) => bare(a).localeCompare(bare(b), undefined, { sensitivity: "base", numeric: true });
  /** Most recently listened to first; then the newest files. */
  const recency = (b: Book) => (b.lastPlayedAt ? b.lastPlayedAt * 10 : b.mtime);
  /** In reading order where the series has one, else by title. */
  const inOrder = (a: Book, b: Book) => (a.seriesIndex ?? 1e9) - (b.seriesIndex ?? 1e9) || byTitle(a.title, b.title);

  const all = $derived(shownBooks());
  const matching = $derived.by(() => {
    const f = filter.trim().toLowerCase();
    const pool = series != null ? all.filter((b) => b.series === series) : all;
    return f ? pool.filter((b) => [b.title, b.author, b.series ?? "", b.narrator].some((s) => s.toLowerCase().includes(f))) : pool;
  });
  /** The shelf has threads to show (the catalogue's, or its authors or stories). */
  const threaded = $derived(series != null && new Set(matching.map((b) => b.thread)).size > 1);
  const layout = $derived<Arrange>(arrange === "threads" && !threaded ? "order" : arrange);
  /** A thread that gathers the books that belong to none. */
  const catchAll = (name: string) => /^(others|standalones|other stories|other authors)$/i.test(name);
  const threads = $derived.by(() => {
    if (series == null || layout !== "threads") return [];
    const by = new Map<string, Book[]>();
    for (const b of matching) {
      const k = b.thread ?? "Others";
      by.set(k, [...(by.get(k) ?? []), b]);
    }
    const first = (books: Book[]) => Math.min(...books.map((b) => b.seriesIndex ?? 1e9));
    return [...by]
      .map(([name, books]) => ({ name, books: books.sort(inOrder) }))
      .sort((a, b) => Number(catchAll(a.name)) - Number(catchAll(b.name)) || first(a.books) - first(b.books) || byTitle(a.name, b.name));
  });
  /** Every book on this shelf is by one author: the tiles say when each came out instead. */
  const oneAuthor = $derived(series != null && new Set(matching.map((b) => b.author.toLowerCase())).size === 1);
  const byline = (b: Book) => {
    const place = series != null && b.seriesIndex != null ? `Book ${b.seriesIndex}` : null;
    const rest = oneAuthor ? [b.year, span(b.duration)] : [b.author || (b.finished ? "Finished" : span(b.duration))];
    return [place, ...rest].filter(Boolean).join(" · ");
  };
  /** Under a thread's heading, "Story - Episode" needs only "Episode". */
  const inThread = (title: string, thread: string | null) => {
    if (!thread || title.length <= thread.length || title.slice(0, thread.length).toLowerCase() !== thread.toLowerCase()) return title;
    const rest = title.slice(thread.length).replace(/^\s*[-–—:]\s*/, "");
    return rest && rest !== title.slice(thread.length) ? rest : title;
  };

  const tiles = $derived.by((): Tile[] => {
    if (series != null)
      return [...matching]
        .sort(layout === "title" ? (a, b) => byTitle(a.title, b.title) : inOrder)
        .map((book) => ({ kind: "book", book }));
    const shelves = new Map<string, Book[]>();
    for (const b of matching) if (b.series) shelves.set(b.series, [...(shelves.get(b.series) ?? []), b]);
    const out: Tile[] = [];
    for (const b of matching) {
      const shelf = b.series ? shelves.get(b.series)! : null;
      if (!shelf || shelf.length < 2) out.push({ kind: "book", book: b });
      else if (shelf[0] === b) out.push({ kind: "shelf", name: b.series!, books: [...shelf].sort(inOrder) });
    }
    const name = (t: Tile) => (t.kind === "book" ? t.book.title : t.name);
    const recent = (t: Tile) => (t.kind === "book" ? recency(t.book) : Math.max(...t.books.map(recency)));
    return sort === "title" ? out.sort((a, b) => byTitle(name(a), name(b))) : out.sort((a, b) => recent(b) - recent(a));
  });
  /** Titles on show more than once: those tiles say which edition they are. */
  const repeated = $derived.by(() => {
    const seen = new Map<string, number>();
    for (const b of matching) seen.set(b.title.toLowerCase(), (seen.get(b.title.toLowerCase()) ?? 0) + 1);
    return new Set([...seen].filter(([, n]) => n > 1).map(([t]) => t));
  });
  // A book you are part-way through stays here even if a better edition has since
  // turned up; only one you hid yourself doesn't.
  const started = $derived(
    series == null && !filter.trim()
      ? ui.books
          .filter((b) => (!b.hidden || b.hiddenReason != null) && b.position > 5 && !b.finished)
          .sort((a, b) => (b.lastPlayedAt ?? 0) - (a.lastPlayedAt ?? 0))
          .slice(0, 4)
      : [],
  );
  const hidden = $derived(series == null ? ui.books.filter((b) => b.hidden).sort((a, b) => byTitle(a.title, b.title)) : []);
  const totalHours = $derived(Math.round(matching.reduce((n, b) => n + b.duration, 0) / 3600));
  const folders = $derived(ui.settings?.bookFolders ?? []);
  const scan = $derived(ui.bookScan);
  /** The next book to hear on this shelf: the one in progress, else the first unfinished. */
  const nextUp = $derived.by(() => {
    if (series == null) return null;
    const inSeries = [...matching].sort(inOrder);
    return inSeries.find((b) => b.position > 5 && !b.finished) ?? inSeries.find((b) => !b.finished) ?? null;
  });

  const pct = (b: Book) => (b.duration > 0 ? Math.min(100, (b.position / b.duration) * 100) : 0);
  const current = (b: Book) => player.book?.book.id === b.id;

  async function addFolder() {
    const dir = await open({ directory: true, multiple: false, title: "Choose a folder of audiobooks" });
    if (!dir || !ui.settings) return;
    const path = String(dir);
    if (folders.some((f) => f.toLowerCase() === path.toLowerCase())) return notify("That folder is already in the library.");
    ui.settings.bookFolders = [...folders, path];
    await saveSettings(true);
    notify("Reading that folder for audiobooks.");
  }
  async function removeFolder(path: string) {
    if (!ui.settings) return;
    const was = folders;
    ui.settings.bookFolders = folders.filter((f) => f !== path);
    await saveSettings(true);
    notify("Folder removed. Its files are untouched, and your place in its books is kept if you add it back.", {
      label: "Undo",
      run: () => {
        if (ui.settings) ui.settings.bookFolders = was;
        saveSettings(true);
      },
    });
  }
  async function rescan() {
    await api.scanBooks();
  }
  async function unhide(b: Book) {
    await api.setBookHidden(b.id, false);
    b.hidden = false;
    notify(`${b.title} is on the shelf.`);
  }
</script>

{#snippet bookTile(b: Book, thread: string | null = null)}
  <div class="tile" class:current={current(b)} oncontextmenu={(e) => openMenu(e, bookMenu(b))} role="presentation">
    <div class="cover">
      <!-- The title below opens the book too, and is the one the keyboard stops at. -->
      <button class="cover-open" onclick={() => go({ name: "book", id: b.id })} tabindex="-1" aria-hidden="true">
        <BookCover book={b} size="100%" radius={10} />
      </button>
      {#if b.finished}
        <span class="badge done" title="Finished"><Icon name="check" size={13} /></span>
      {/if}
      {#if pct(b) > 0 && !b.finished}<span class="prog"><i style:width="{pct(b)}%"></i></span>{/if}
      <button class="play" onclick={() => playBook(b)} aria-label={current(b) && player.playing ? "Pause" : `Play ${b.title}`} title={b.position > 5 && !b.finished ? "Resume" : "Play"}>
        <Icon name={current(b) && player.playing ? "pause" : "play"} size={17} />
      </button>
    </div>
    <button class="open" onclick={() => go({ name: "book", id: b.id })} title={b.title}>
      <span class="name">{inThread(b.title, thread)}</span>
      <span class="by">{byline(b)}</span>
      {#if b.edition && repeated.has(b.title.toLowerCase())}<span class="ed">{b.edition}</span>{/if}
    </button>
  </div>
{/snippet}

<div class="page">
  <header>
    <div>
      <h1 class="serif">{series ?? "Audiobooks"}</h1>
      <p>
        {#if scan?.running}
          Reading your folders{scan.total ? `, ${scan.done.toLocaleString()} of ${scan.total.toLocaleString()} files` : ""}…
        {:else}
          {plural(matching.length, "book")}{totalHours ? `, ${totalHours.toLocaleString()} hours of listening` : ""}
        {/if}
      </p>
    </div>
    <div class="tools">
      {#if nextUp}
        <button class="btn primary" onclick={() => playBook(nextUp)}>
          <Icon name="play" size={14} />{nextUp.position > 5 ? `Resume ${nextUp.title}` : `Play ${nextUp.title}`}
        </button>
      {/if}
      <input class="field" placeholder="Filter books" bind:value={filter} />
      {#if series != null}
        <div class="seg" role="group" aria-label="Arrange the shelf">
          {#if threaded}
            <button class:on={layout === "threads"} onclick={() => setArrange("threads")} title="Grouped by the threads of the series">Threads</button>
          {/if}
          <button class:on={layout === "order"} onclick={() => setArrange("order")} title="In series order">In order</button>
          <button class:on={layout === "title"} onclick={() => setArrange("title")}>A to Z</button>
        </div>
      {:else}
        <div class="seg" role="group" aria-label="Sort">
          <button class:on={sort === "recent"} onclick={() => setSort("recent")}>Recent</button>
          <button class:on={sort === "title"} onclick={() => setSort("title")}>A to Z</button>
        </div>
        {#if !elsewhere()}
          <button class="btn" class:on={foldersOpen} onclick={() => (foldersOpen = !foldersOpen)} aria-expanded={foldersOpen}>
            <Icon name="folder" size={15} />Folders
          </button>
        {/if}
      {/if}
    </div>
  </header>

  {#if foldersOpen && series == null && !elsewhere()}
    <section class="folders">
      <p class="lead">
        Undertone plays your audiobooks from the folders they are already in. Nothing is copied or moved, and files are never
        changed. A book can be one file with chapters, several files in parts, or a folder of chapters.
      </p>
      {#each folders as f (f)}
        <div class="folder">
          <Icon name="folder" size={16} />
          <span class="path">{f}</span>
          <button class="icon-btn" onclick={() => removeFolder(f)} aria-label="Remove {f}" title="Remove this folder from the library"><Icon name="x" size={15} /></button>
        </div>
      {/each}
      {#if !folders.length}<p class="none">No folders yet.</p>{/if}
      <div class="folder-actions">
        <button class="btn" onclick={addFolder}><Icon name="plus" size={15} />Add a folder</button>
        <button class="btn quiet" onclick={rescan} disabled={scan?.running}><Icon name="refresh" size={15} />{scan?.running ? "Reading…" : "Look again now"}</button>
      </div>
      {#if scan?.error}<p class="error">The last look failed: {scan.error}</p>{/if}
    </section>
  {/if}

  {#if started.length}
    <section>
      <h2>Carry on listening</h2>
      <div class="resume">
        {#each started as b (b.id)}
          <div class="card" class:current={current(b)} oncontextmenu={(e) => openMenu(e, bookMenu(b))} role="presentation">
            <button class="card-open" onclick={() => go({ name: "book", id: b.id })}>
              <BookCover book={b} size={84} radius={8} eager />
              <span class="card-text">
                <span class="card-title serif">{b.title}</span>
                <span class="card-by">{b.author}</span>
                <span class="rail"><i style:width="{pct(b)}%"></i></span>
                <span class="card-left num">{Math.floor(pct(b))}% · {span(bookTimeLeft(b)) || "moments"} left</span>
              </span>
            </button>
            <button class="card-play" onclick={() => playBook(b)} aria-label={current(b) && player.playing ? "Pause" : `Resume ${b.title}`}>
              <Icon name={current(b) && player.playing ? "pause" : "play"} size={17} />
            </button>
          </div>
        {/each}
      </div>
    </section>
  {/if}

  {#if threads.length}
    {#each threads as t (t.name)}
      <section class="thread">
        <h2>
          {t.name}
          <span>{plural(t.books.length, "book")} · {Math.round(t.books.reduce((n, b) => n + b.duration, 0) / 3600)} h{t.books.every((b) => b.finished)
              ? " · all heard"
              : ""}</span>
        </h2>
        <div class="grid">
          {#each t.books as b (b.id)}
            {@render bookTile(b, t.name)}
          {/each}
        </div>
      </section>
    {/each}
  {:else if tiles.length}
    <section>
      {#if started.length}<h2>The shelves</h2>{/if}
      <div class="grid">
        {#each tiles as t (t.kind === "book" ? `b${t.book.id}` : `s${t.name}`)}
          {#if t.kind === "book"}
            {@render bookTile(t.book)}
          {:else}
            <div class="tile">
              <button class="open" onclick={() => go({ name: "shelf", series: t.name })} title={t.name}>
                <span class="cover stack">
                  {#each t.books.slice(0, 3) as b, i (b.id)}
                    <span class="layer l{i}"><BookCover book={b} size="100%" radius={8} /></span>
                  {/each}
                </span>
                <span class="name">{t.name}</span>
                <span class="by">
                  {plural(t.books.length, "book")}{t.books.some((b) => b.position > 5 && !b.finished) ? ", one on the go" : ""}
                </span>
              </button>
            </div>
          {/if}
        {/each}
      </div>
    </section>
  {:else if !scan?.running}
    <section class="empty">
      {#if filter.trim()}
        <p>No books match “{filter}”.</p>
      {:else if elsewhere()}
        <p>No audiobooks have come from {ui.library.hostName}{ui.library.connected ? "" : " yet: it can't be reached"}. Its folders are set up there.</p>
      {:else if !folders.length}
        <h2 class="serif">Your audiobooks, under your games.</h2>
        <p>
          Point Undertone at the folders your audiobooks are in and it plays them from there: nothing is copied. It keeps your
          place in every book, and one key takes you between your book and your podcasts.
        </p>
        <button class="btn primary" onclick={addFolder}><Icon name="folder" size={15} />Add a folder of audiobooks</button>
      {:else}
        <p>No audiobooks were found in your folders. M4B, M4A, MP3 and FLAC files are read; open Folders to check where Undertone is looking.</p>
      {/if}
    </section>
  {/if}

  {#if hidden.length && !filter.trim()}
    <section class="off">
      <button class="off-head" onclick={() => (hiddenOpen = !hiddenOpen)} aria-expanded={hiddenOpen}>
        <Icon name={hiddenOpen ? "down" : "hide"} size={15} />
        {hidden.length.toLocaleString()} more kept off the shelves
        <span>review clips, samples, second copies and anything you hid</span>
      </button>
      {#if hiddenOpen}
        {#each hidden as b (b.id)}
          <div class="off-row">
            <BookCover book={b} size={40} radius={6} />
            <button class="off-text" onclick={() => go({ name: "book", id: b.id })}>
              <span class="off-title">{b.title}{#if b.edition}<small>{b.edition}</small>{/if}</span>
              <span class="off-why">{b.hiddenReason ?? "You took this one off the shelf"} · {span(b.duration) || "a few seconds"}</span>
            </button>
            <button class="btn quiet" onclick={() => unhide(b)}><Icon name="show" size={15} />Put on the shelf</button>
          </div>
        {/each}
      {/if}
    </section>
  {/if}
</div>

<style>
  .page {
    padding: 28px 36px 60px;
  }
  header {
    display: flex;
    justify-content: space-between;
    align-items: flex-end;
    gap: 20px;
    margin-bottom: 22px;
    flex-wrap: wrap;
  }
  h1 {
    font-size: 34px;
    font-weight: 450;
    margin: 0;
    letter-spacing: -0.01em;
  }
  header p {
    margin: 4px 0 0;
    color: var(--muted);
  }
  h2 {
    font-size: 15px;
    font-weight: 650;
    margin: 0 0 12px;
  }
  section {
    margin-bottom: 32px;
  }
  .tools {
    display: flex;
    gap: 10px;
    align-items: center;
    flex-wrap: wrap;
  }
  .tools .field {
    width: 180px;
  }
  .tools .btn.primary {
    max-width: 320px;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .seg {
    background: var(--surface);
  }
  .seg button {
    height: 28px;
    padding: 0 12px;
  }
  .btn.on {
    background: var(--surface-3);
  }

  /* Folders */
  .folders {
    padding: 18px 20px;
    border-radius: var(--r-lg);
    background: var(--surface);
  }
  .lead {
    margin: 0 0 12px;
    color: var(--muted);
    max-width: 78ch;
  }
  .folder {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 5px 4px 5px 10px;
    border-radius: var(--r-md);
    color: var(--muted);
  }
  .folder:hover {
    background: var(--surface-2);
  }
  .path {
    flex: 1;
    min-width: 0;
    color: var(--text);
    font-size: 13px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    user-select: text;
  }
  .folder-actions {
    display: flex;
    gap: 8px;
    margin-top: 12px;
  }
  .none,
  .error {
    color: var(--faint);
    margin: 4px 10px;
  }
  .error {
    color: var(--danger);
    margin-top: 12px;
  }

  /* Carry on listening */
  .resume {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(300px, 1fr));
    gap: 12px;
  }
  .card {
    position: relative;
    border-radius: var(--r-lg);
    background: var(--surface);
    transition: background 120ms var(--ease);
  }
  .card:hover {
    background: var(--surface-2);
  }
  .card.current {
    box-shadow: inset 0 0 0 1px var(--brass-soft);
  }
  .card-open {
    display: flex;
    align-items: center;
    gap: 14px;
    width: 100%;
    padding: 12px 58px 12px 12px;
    text-align: left;
  }
  .card-text {
    min-width: 0;
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .card-title {
    font-size: 17px;
    font-weight: 500;
    line-height: 1.2;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .card-by {
    color: var(--muted);
    font-size: 12.5px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .rail {
    display: block;
    height: 3px;
    margin-top: 7px;
    border-radius: 3px;
    background: var(--surface-3);
    overflow: hidden;
  }
  .rail i {
    display: block;
    height: 100%;
    background: var(--brass);
  }
  .card-left {
    color: var(--faint);
    font-size: 12px;
    margin-top: 3px;
  }
  .card-play {
    position: absolute;
    right: 14px;
    top: 50%;
    translate: 0 -50%;
    width: 36px;
    height: 36px;
    border-radius: 999px;
    display: grid;
    place-items: center;
    background: var(--brass);
    color: var(--brass-ink);
    transition: transform 120ms var(--ease);
  }
  .card-play:hover {
    background: #ebc47f;
  }
  .card-play:active {
    transform: scale(0.94);
  }

  /* A thread of a series */
  .thread h2 {
    display: flex;
    align-items: baseline;
    gap: 10px;
    font-family: var(--serif, inherit);
    font-size: 19px;
    font-weight: 500;
    margin-bottom: 14px;
  }
  .thread h2 span {
    font-family: var(--sans, inherit);
    font-size: 12.5px;
    font-weight: 400;
    color: var(--faint);
  }

  /* The shelves */
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
    gap: 26px 18px;
  }
  .tile {
    position: relative;
    min-width: 0;
    content-visibility: auto;
    contain-intrinsic-size: 150px 215px;
  }
  .open {
    display: flex;
    flex-direction: column;
    gap: 3px;
    width: 100%;
    text-align: left;
    min-width: 0;
  }
  .cover {
    display: block;
    position: relative;
    aspect-ratio: 1;
    margin-bottom: 7px;
    border-radius: 10px;
    box-shadow: 0 6px 16px #0006;
    transition: transform 160ms var(--ease);
  }
  .tile:hover .cover {
    transform: translateY(-2px);
  }
  .tile:hover .name,
  .tile.current .name {
    color: var(--brass);
  }
  .badge {
    position: absolute;
    top: 7px;
    right: 7px;
    min-width: 22px;
    height: 22px;
    padding: 0 6px;
    border-radius: 999px;
    background: #18151ee6;
    color: var(--brass);
    font-size: 11.5px;
    font-weight: 700;
    display: grid;
    place-items: center;
  }
  .badge.done {
    background: var(--brass);
    color: var(--brass-ink);
    padding: 0;
  }
  .prog {
    position: absolute;
    left: 8px;
    right: 8px;
    bottom: 8px;
    height: 4px;
    border-radius: 4px;
    background: #0009;
    overflow: hidden;
  }
  .prog i {
    display: block;
    height: 100%;
    background: var(--brass);
  }
  .cover-open {
    display: block;
    width: 100%;
    height: 100%;
    border-radius: 10px;
  }
  /* On the cover's lower corner: start the book without opening its page. */
  .play {
    position: absolute;
    right: 9px;
    bottom: 9px;
    width: 36px;
    height: 36px;
    border-radius: 999px;
    display: grid;
    place-items: center;
    background: var(--brass);
    color: var(--brass-ink);
    box-shadow: 0 4px 14px #0008;
    opacity: 0;
    transition: opacity 120ms var(--ease), transform 120ms var(--ease);
  }
  .play:hover {
    background: #ebc47f;
  }
  .play:active {
    transform: scale(0.94);
  }
  .tile:hover .play,
  .play:focus-visible {
    opacity: 1;
  }
  /* The progress line makes room for it. */
  .tile:hover .prog {
    right: 54px;
  }
  .name {
    font-weight: 600;
    font-size: 13.5px;
    line-height: 1.3;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .by,
  .ed {
    color: var(--faint);
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .ed {
    color: var(--muted);
    font-style: italic;
  }

  /* A shelf: its first books, fanned. */
  .stack {
    box-shadow: none;
  }
  .layer {
    position: absolute;
    width: 78%;
    aspect-ratio: 1;
    border-radius: 8px;
    box-shadow: 0 5px 14px #0009;
  }
  .l0 {
    left: 0;
    bottom: 0;
    z-index: 3;
  }
  .l1 {
    left: 11%;
    bottom: 11%;
    z-index: 2;
    filter: brightness(0.7);
  }
  .l2 {
    left: 22%;
    bottom: 22%;
    z-index: 1;
    filter: brightness(0.46);
  }

  .empty {
    max-width: 62ch;
    padding-top: 24px;
    color: var(--muted);
  }
  .empty h2 {
    font-size: 30px;
    font-weight: 450;
    line-height: 1.15;
    color: var(--text);
    margin-bottom: 12px;
  }
  .empty p {
    margin: 0 0 20px;
    line-height: 1.6;
  }

  /* Kept off the shelves */
  .off {
    margin-top: 44px;
    padding-top: 14px;
    border-top: 1px solid var(--line-soft);
  }
  .off-head {
    display: flex;
    align-items: center;
    gap: 9px;
    color: var(--muted);
    font-weight: 600;
    font-size: 13px;
    padding: 6px 0;
  }
  .off-head:hover {
    color: var(--text);
  }
  .off-head span {
    color: var(--faint);
    font-weight: 400;
  }
  .off-row {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 6px 8px;
    border-radius: var(--r-md);
  }
  .off-row:hover {
    background: var(--surface);
  }
  .off-text {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    text-align: left;
  }
  .off-title {
    font-weight: 600;
    font-size: 13.5px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .off-title small {
    margin-left: 8px;
    color: var(--faint);
    font-weight: 400;
    font-style: italic;
  }
  .off-why {
    color: var(--faint);
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
