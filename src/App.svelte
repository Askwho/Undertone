<script lang="ts">
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { onMount, untrack } from "svelte";
  import { api, initLibrary, type BookScan, type LibraryStatus, type RefreshProgress, type Settings as AppSettings } from "./lib/api";
  import { engine, player } from "./lib/engine.svelte";
  import { checkForUpdate, downloadChanged, elsewhere, go, goBack, loadKept, notify, reloadBooks, shownBooks, ui, watchDownloads, type View } from "./lib/store.svelte";
  import EpisodeSheet from "./components/EpisodeSheet.svelte";
  import Icon from "./components/Icon.svelte";
  import Menu from "./components/Menu.svelte";
  import NowPlaying from "./components/NowPlaying.svelte";
  import Shortcuts from "./components/Shortcuts.svelte";
  import AddPodcast from "./views/AddPodcast.svelte";
  import Books from "./views/Books.svelte";
  import BookView from "./views/BookView.svelte";
  import Feed from "./views/Feed.svelte";
  import Home from "./views/Home.svelte";
  import Inbox from "./views/Inbox.svelte";
  import PodcastView from "./views/PodcastView.svelte";
  import Podcasts from "./views/Podcasts.svelte";
  import Queue from "./views/Queue.svelte";
  import Search from "./views/Search.svelte";
  import Settings from "./views/Settings.svelte";

  const win = getCurrentWindow();
  let query = $state("");
  let searchEl: HTMLInputElement;
  let ready = $state(false);
  let maximized = $state(false);

  const nav: { view: View; label: string; icon: string }[] = [
    { view: { name: "home" }, label: "Listen now", icon: "listen" },
    { view: { name: "queue" }, label: "Up next", icon: "queue" },
    { view: { name: "inbox" }, label: "Inbox", icon: "inbox" },
    { view: { name: "latest" }, label: "New episodes", icon: "latest" },
    { view: { name: "podcasts" }, label: "Podcasts", icon: "grid" },
    { view: { name: "books" }, label: "Audiobooks", icon: "book" },
    { view: { name: "history" }, label: "History", icon: "history" },
  ];

  let reloadTimer: number | undefined;
  let lastReload = 0;
  async function reloadLibrary() {
    lastReload = Date.now();
    ui.podcasts = await api.listPodcasts();
    ui.queue = await api.queue();
    ui.libraryTick++;
  }
  function reloadSoon() {
    if (Date.now() - lastReload > 5000) return reloadLibrary();
    clearTimeout(reloadTimer);
    reloadTimer = window.setTimeout(reloadLibrary, 5000);
  }

  const syncMaximized = async () => (maximized = await win.isMaximized().catch(() => false));

  /** The library couldn't be read at startup (another PC's, out of reach): try again when it answers. */
  let missedLibrary = false;
  let awayTimer: ReturnType<typeof setTimeout> | undefined;
  /** The player has done its own restoring at startup. */
  let engineReady = false;
  let queueReading = 0;

  onMount(() => {
    const unsubs: Promise<() => void>[] = [];
    (async () => {
      const sv = await api.getSettings();
      ui.settings = sv.settings;
      ui.hotkeyErrors = sv.hotkeyErrors;
      ui.library = await initLibrary().catch(() => ui.library);
      await loadKept().catch(() => {});
      try {
        ui.podcasts = await api.listPodcasts();
        ui.queue = await api.queue();
      } catch {
        // Settings, and the way back to this PC's own library, must still work.
        missedLibrary = true;
      }
      ui.mix = await api.mixState();
      await reloadBooks().catch(() => {});
      ready = true;
      await engine.init();
      engineReady = true;
      watchDownloads();
    })();
    unsubs.push(
      listen<LibraryStatus>("remote-status", async (e) => {
        const was = ui.library.connected;
        ui.library = { ...e.payload, libraryId: ui.library.libraryId };
        // Out of reach for more than a moment: show what is kept on this PC instead.
        // (Coming back, the lists are fetched again when that PC says so.)
        if (was && !e.payload.connected && e.payload.hostName) {
          clearTimeout(awayTimer);
          awayTimer = setTimeout(async () => {
            if (ui.library.connected) return;
            await reloadLibrary().catch(() => {});
            await reloadBooks().catch(() => {});
            ui.inboxTick++;
          }, 5000);
        }
        if (e.payload.connected && !was) ui.inboxTick++;
        if (e.payload.connected && missedLibrary) {
          missedLibrary = false;
          await reloadLibrary().catch(() => (missedLibrary = true));
          await reloadBooks().catch(() => {});
        }
        if (e.payload.connected && engineReady && !player.episode) await engine.restore();
        if (e.payload.connected) watchDownloads();
      }),
    );
    syncMaximized();
    unsubs.push(win.onResized(syncMaximized));
    unsubs.push(listen("library-changed", () => reloadLibrary()));
    unsubs.push(
      listen<RefreshProgress>("refresh-progress", (e) => {
        ui.refresh = e.payload;
        if (e.payload.done > 0) reloadSoon();
      }),
    );
    unsubs.push(
      listen<string>("navigate", (e) => {
        const n = e.payload;
        if (["home", "queue", "inbox", "latest", "podcasts", "books", "history", "add", "settings"].includes(n)) go({ name: n } as View);
      }),
    );
    unsubs.push(listen("books-changed", () => reloadBooks()));
    // Copies kept on this PC from another PC's library.
    unsubs.push(listen("kept-changed", () => loadKept().catch(() => {})));
    unsubs.push(
      listen<{ key: string; fraction: number }>("kept-progress", (e) => {
        if (e.payload.key in ui.kept.busy) ui.kept.busy[e.payload.key] = e.payload.fraction;
      }),
    );
    unsubs.push(
      listen<{ key: string; error: string }>("kept-failed", (e) => {
        notify(`Couldn't copy that to this PC: ${e.payload.error}`);
      }),
    );
    unsubs.push(
      listen("inbox-changed", () => {
        ui.inboxTick++;
      }),
    );
    unsubs.push(listen<BookScan>("books-scan", (e) => (ui.bookScan = e.payload)));
    // The game level set from a hotkey or the in-game controls is remembered by the app
    // itself; keep this window's copy of the settings in step, or its next save would
    // put the old levels back.
    unsubs.push(
      listen<AppSettings>("settings-changed", (e) => {
        if (ui.settings) ui.settings.gameMix = e.payload.gameMix;
      }),
    );
    unsubs.push(
      listen("queue-changed", async () => {
        // Two changes close together: only the later reading is shown.
        const reading = ++queueReading;
        const q = await api.queue().catch(() => null);
        if (!q || reading !== queueReading) return;
        ui.queue = q;
        // The in-game controls and the tray say what is next, and can start it: tell
        // them now (a paused or empty player reports nothing by itself).
        if (engineReady) engine.report();
        // Queued episodes may have started downloading ahead of time.
        watchDownloads();
      }),
    );
    unsubs.push(listen<{ id: number; downloaded: boolean; error?: string | null }>("download-changed", (e) => downloadChanged(e.payload)));
    return () => unsubs.forEach((u) => u.then((f) => f()));
  });

  $effect(() => {
    if (ui.view.name !== "search") query = "";
  });

  // A newer Undertone: looked for a minute after launch, then every six hours. Nothing
  // is installed until you say so, in Settings.
  $effect(() => {
    if (!ready || !ui.settings?.checkUpdates) return;
    const first = window.setTimeout(() => checkForUpdate(), 60_000);
    const every = window.setInterval(() => checkForUpdate(), 6 * 3600_000);
    return () => {
      clearTimeout(first);
      clearInterval(every);
    };
  });

  // The Inbox's count follows the library, Up next, and what is dismissed.
  let countTimer: number | undefined;
  $effect(() => {
    ui.libraryTick;
    ui.inboxTick;
    ui.queue.length;
    ui.settings?.inboxDays;
    if (!ready) return;
    clearTimeout(countTimer);
    countTimer = window.setTimeout(() => api.inboxCount(ui.settings?.inboxDays ?? null).then((n) => (ui.inboxCount = n)).catch(() => {}), 150);
  });

  // A new episode streams as it downloads: show that on its row.
  $effect(() => {
    player.episode?.id;
    watchDownloads();
  });

  // Going back returns to the place you were reading, once the page has filled in again.
  $effect(() => {
    ui.view;
    const target = untrack(() => ui.restoreScroll);
    if (target == null) return;
    const el = document.querySelector(".content");
    let tries = 0;
    let raf = 0;
    const step = () => {
      if (!el || ui.restoreScroll !== target) return;
      if (el.scrollHeight - el.clientHeight >= target || tries++ > 120) {
        el.scrollTop = target;
        ui.restoreScroll = null;
      } else raf = requestAnimationFrame(step);
    };
    raf = requestAnimationFrame(step);
    return () => cancelAnimationFrame(raf);
  });

  function onSearch() {
    const q = query.trim();
    if (q) {
      if (ui.view.name === "search") ui.view = { name: "search", q };
      else go({ name: "search", q });
    } else if (ui.view.name === "search") goBack();
  }

  function focusSearch() {
    searchEl?.focus();
    searchEl?.select();
  }

  function keys(e: KeyboardEvent) {
    const t = e.target as HTMLElement;
    if (e.key === "Escape") {
      // One thing closes per press, the topmost first.
      if (ui.menu) ui.menu = null;
      else if (ui.keysOpen) ui.keysOpen = false;
      else if (ui.sheet != null) ui.sheet = null;
      else if (ui.pop) ui.pop = null;
      else if (document.activeElement === searchEl) searchEl.blur();
      else return;
      e.preventDefault();
      return;
    }
    if (e.ctrlKey && !e.altKey && !e.shiftKey) {
      const n = "1234567".indexOf(e.key);
      if (e.key === "f") focusSearch();
      else if (e.key === "z") {
        // Undo whatever the message at the bottom is offering to undo.
        const a = ui.notice?.action;
        if (!a || t.closest("input, textarea")) return;
        ui.notice = null;
        a.run();
      }
      else if (n >= 0 && e.key.length === 1) go(nav[n].view);
      else if (e.key === ",") go({ name: "settings" });
      else if (e.key === "ArrowUp") engine.setVolume(player.volume + 0.05);
      else if (e.key === "ArrowDown") engine.setVolume(player.volume - 0.05);
      else return;
      e.preventDefault();
      return;
    }
    if (e.ctrlKey || e.metaKey) return;
    if (t.closest("input:not([type=range]):not([type=checkbox]), textarea, select, [contenteditable]")) return;
    // A focused slider or switch keeps Space and the arrow keys for itself.
    const onControl = !!t.closest("[role=slider], input[type=range], input[type=checkbox]");
    if (e.altKey) {
      if (e.key !== "ArrowLeft") return;
      goBack();
    } else if (e.key === "/") focusSearch();
    else if (e.key === "?") ui.keysOpen = !ui.keysOpen;
    else if (e.key === " ") {
      if (onControl || t.closest("button, a, [role=menu]")) return;
      engine.toggle();
    } else if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      if (onControl) return;
      const fwd = e.key === "ArrowRight";
      if (e.shiftKey) engine.chapterBy(fwd ? 1 : -1);
      else engine.command({ type: fwd ? "skipForward" : "skipBack" });
    } else if (e.key === "[" || e.key === "]") engine.command({ type: "speedBy", value: e.key === "]" ? 0.1 : -0.1 });
    else if (e.key === "m" || e.key === "M") engine.toggleMute();
    else if (e.key === "n" || e.key === "N") engine.next();
    else if (e.key === "b" || e.key === "B") engine.swap();
    else return;
    e.preventDefault();
  }

  /** This is an app, not a web page: no browser menu, except where there is text to cut, copy or paste. */
  function context(e: MouseEvent) {
    const t = e.target as HTMLElement;
    if (t.closest("input, textarea")) return;
    const sel = getSelection();
    if (sel && !sel.isCollapsed && t.closest(".sheet, .desc")) return;
    e.preventDefault();
  }

  /** The mouse's back button. */
  function mouseNav(e: MouseEvent) {
    if (e.button !== 3) return;
    e.preventDefault();
    goBack();
  }

  const active = (v: View) =>
    ui.view.name === v.name ||
    (v.name === "podcasts" && ui.view.name === "podcast") ||
    (v.name === "books" && (ui.view.name === "book" || ui.view.name === "shelf"));
  const r = $derived(ui.refresh);
</script>

<svelte:window onkeydown={keys} oncontextmenu={context} onmouseup={mouseNav} />

<div class="shell">
  <header class="titlebar" data-tauri-drag-region>
    <div class="brand" data-tauri-drag-region>
      <button class="icon-btn back" onclick={goBack} disabled={!ui.back.length} aria-label="Back" title="Back (Alt+←)"><Icon name="back" size={16} /></button>
      <span class="wordmark serif" data-tauri-drag-region>Undertone</span>
    </div>
    <div class="search" data-tauri-drag-region>
      <Icon name="search" size={15} />
      <input bind:this={searchEl} bind:value={query} oninput={onSearch} placeholder="Search your podcasts and books" spellcheck="false" />
      {#if !query}<kbd class="skey">Ctrl F</kbd>{/if}
    </div>
    <div class="winctl">
      <button class="keys" onclick={() => (ui.keysOpen = !ui.keysOpen)} aria-label="Keyboard shortcuts" title="Keyboard shortcuts (?)"><Icon name="keyboard" size={17} /></button>
      <button onclick={() => win.minimize()} aria-label="Minimise"><Icon name="minimize" size={15} /></button>
      <button onclick={() => win.toggleMaximize()} aria-label={maximized ? "Restore" : "Maximise"}><Icon name={maximized ? "restore" : "maximize"} size={maximized ? 15 : 13} /></button>
      <button class="close" onclick={() => win.hide()} aria-label="Close to tray" title="Keeps playing in the tray"><Icon name="close" size={15} /></button>
    </div>
  </header>

  <nav class="side">
    {#each nav as n}
      <button class="nav" class:on={active(n.view)} onclick={() => go(n.view)}>
        <Icon name={n.icon} size={18} />
        <span>{n.label}</span>
        {#if n.view.name === "queue" && ui.queue.length}<span class="count num">{ui.queue.length}</span>{/if}
        {#if n.view.name === "inbox" && ui.inboxCount}<span class="count num">{ui.inboxCount.toLocaleString()}</span>{/if}
        {#if n.view.name === "podcasts" && ui.podcasts.length}<span class="count num">{ui.podcasts.length}</span>{/if}
        {#if n.view.name === "books" && shownBooks().length}<span class="count num">{shownBooks().length}</span>{/if}
      </button>
    {/each}
    <div class="spacer"></div>
    <button class="nav" class:on={ui.view.name === "add"} onclick={() => go({ name: "add" })}><Icon name="plus" size={18} /><span>Add a podcast</span></button>
    <button class="nav" class:on={ui.view.name === "settings"} onclick={() => go({ name: "settings" })}><Icon name="settings" size={18} /><span>Settings</span>{#if ui.update}<span class="count update" title="Undertone {ui.update.version} is ready to install">Update</span>{/if}</button>
    {#if elsewhere()}
      <button
        class="where"
        class:lost={!ui.library.connected}
        onclick={() => go({ name: "settings" })}
        title={ui.library.connected ? `Your library is on ${ui.library.hostName}` : `${ui.library.error ?? ""} Showing what is kept on this PC until it answers.`}
      >
        <i></i>
        <span>{ui.library.connected ? `Library on ${ui.library.hostName}` : `Not connected to ${ui.library.hostName}`}</span>
      </button>
    {/if}
    <div class="sync">
      {#if r?.running}
        <div class="sync-text num">Checking feeds, {r.done} of {r.total}</div>
        <div class="sync-bar"><span style:width="{r.total ? (r.done / r.total) * 100 : 0}%"></span></div>
      {:else if r}
        <button class="sync-text done" onclick={() => api.refresh()} title="Check again">
          {r.newEpisodes ? `${r.newEpisodes.toLocaleString()} new episodes` : "Feeds are up to date"}{r.failed ? `, ${r.failed} unreachable` : ""}
        </button>
      {:else}
        <button class="sync-text done" onclick={() => api.refresh()}>Check for new episodes</button>
      {/if}
    </div>
  </nav>

  <main class="content">
    {#if ready}
      {#key ui.view.name === "podcast" ? `p${ui.view.id}` : ui.view.name === "book" ? `b${ui.view.id}` : ui.view.name === "shelf" ? `s${ui.view.series}` : ui.view.name}
        {#if ui.view.name === "home"}<Home />
        {:else if ui.view.name === "queue"}<Queue />
        {:else if ui.view.name === "inbox"}<Inbox />
        {:else if ui.view.name === "latest"}<Feed kind="latest" />
        {:else if ui.view.name === "history"}<Feed kind="history" />
        {:else if ui.view.name === "podcasts"}<Podcasts />
        {:else if ui.view.name === "podcast"}<PodcastView id={ui.view.id} />
        {:else if ui.view.name === "books"}<Books />
        {:else if ui.view.name === "shelf"}<Books series={ui.view.series} />
        {:else if ui.view.name === "book"}<BookView id={ui.view.id} />
        {:else if ui.view.name === "search"}<Search q={ui.view.q} />
        {:else if ui.view.name === "add"}<AddPodcast />
        {:else if ui.view.name === "settings"}<Settings />
        {/if}
      {/key}
    {/if}
  </main>

  <div class="player"><NowPlaying /></div>

  {#if ui.notice}
    {#key ui.notice.id}
      <div class="notice" role="status">
        <span>{ui.notice.text}</span>
        {#if ui.notice.action}
          <button
            onclick={() => {
              const a = ui.notice?.action;
              ui.notice = null;
              a?.run();
            }}>{ui.notice.action.label}</button
          >
        {/if}
      </div>
    {/key}
  {/if}
  <EpisodeSheet />
  <Shortcuts />
  <Menu />
</div>

<style>
  .where {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 6px 10px 0;
    padding: 6px 10px;
    border-radius: var(--r-md);
    font-size: 12.5px;
    color: var(--muted);
    text-align: left;
  }
  .where:hover {
    background: var(--surface);
    color: var(--text);
  }
  .where i {
    flex: none;
    width: 7px;
    height: 7px;
    border-radius: 99px;
    background: var(--teal);
  }
  .where.lost {
    color: var(--danger);
  }
  .where.lost i {
    background: var(--danger);
  }
  .shell {
    height: 100%;
    display: grid;
    grid-template-columns: 220px 1fr;
    grid-template-rows: 40px 1fr auto;
    grid-template-areas: "title title" "side main" "player player";
    background: var(--bg);
  }
  .titlebar {
    grid-area: title;
    display: grid;
    grid-template-columns: 220px 1fr auto;
    align-items: center;
    background: var(--bg-deep);
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 6px;
    padding-left: 10px;
    height: 100%;
  }
  .back:disabled {
    opacity: 0.3;
    cursor: default;
  }
  .wordmark {
    font-size: 17px;
    font-weight: 500;
    letter-spacing: 0.01em;
    color: var(--text);
  }
  .search {
    display: flex;
    align-items: center;
    gap: 8px;
    width: min(420px, 100%);
    height: 28px;
    padding: 0 12px;
    border-radius: 999px;
    background: var(--surface);
    color: var(--faint);
    margin-left: 16px;
  }
  .search:focus-within {
    box-shadow: 0 0 0 1.5px var(--brass);
    color: var(--muted);
  }
  .search input {
    flex: 1;
    min-width: 0;
    border: 0;
    outline: 0;
    background: transparent;
    font-size: 13px;
    user-select: text;
  }
  .skey {
    font-size: 10.5px;
    color: var(--faint);
    background: transparent;
    border-color: var(--line-soft);
    border-bottom-width: 1px;
    pointer-events: none;
  }
  .search:focus-within .skey {
    display: none;
  }
  .winctl {
    display: flex;
    height: 100%;
  }
  .winctl button {
    width: 46px;
    height: 100%;
    display: grid;
    place-items: center;
    color: var(--muted);
  }
  .winctl button:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  .winctl .close:hover {
    background: #c4453a;
    color: white;
  }
  .winctl .keys {
    width: 40px;
    color: var(--faint);
  }
  .side {
    grid-area: side;
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 14px 10px 12px;
    background: var(--bg-deep);
    min-height: 0;
  }
  .nav {
    display: flex;
    align-items: center;
    gap: 12px;
    height: 38px;
    padding: 0 12px;
    border-radius: var(--r-md);
    color: var(--muted);
    font-weight: 550;
    font-size: 13.5px;
    text-align: left;
  }
  .nav:hover {
    color: var(--text);
    background: var(--surface);
  }
  .nav.on {
    color: var(--text);
    background: var(--surface-2);
  }
  .nav.on :global(svg) {
    color: var(--brass);
  }
  .nav span:not(.count) {
    flex: 1;
  }
  .count {
    font-size: 11.5px;
    color: var(--faint);
  }
  .count.update {
    color: var(--brass);
    font-weight: 650;
  }
  .spacer {
    flex: 1;
  }
  .sync {
    padding: 12px 12px 2px;
    margin-top: 8px;
    border-top: 1px solid var(--line-soft);
  }
  .sync-text {
    font-size: 12px;
    color: var(--faint);
    text-align: left;
  }
  .sync-text.done:hover {
    color: var(--muted);
  }
  .sync-bar {
    height: 3px;
    margin-top: 7px;
    border-radius: 3px;
    background: var(--surface-2);
    overflow: hidden;
  }
  .sync-bar span {
    display: block;
    height: 100%;
    background: var(--teal);
    transition: width 300ms linear;
  }
  .content {
    grid-area: main;
    overflow-y: auto;
    min-height: 0;
    border-top-left-radius: 14px;
    background: var(--bg);
  }
  .player {
    grid-area: player;
  }
  .notice {
    position: fixed;
    left: 50%;
    bottom: 104px;
    transform: translateX(-50%);
    padding: 9px 16px;
    border-radius: 999px;
    background: var(--surface-3);
    box-shadow: 0 10px 30px #0009;
    font-size: 13px;
    z-index: 40;
    max-width: 70vw;
    display: flex;
    align-items: center;
    gap: 14px;
    white-space: nowrap;
    animation: rise 200ms var(--ease);
  }
  .notice span {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .notice button {
    flex: none;
    margin-right: -6px;
    padding: 3px 10px;
    border-radius: 999px;
    color: var(--brass);
    font-weight: 650;
  }
  .notice button:hover {
    background: var(--brass-soft);
  }
  .content > :global(*) {
    animation: viewin 170ms var(--ease);
  }
  @keyframes viewin {
    from {
      opacity: 0;
      transform: translateY(5px);
    }
  }
  @keyframes rise {
    from {
      opacity: 0;
      transform: translate(-50%, 6px);
    }
  }
</style>
