<script lang="ts">
  // The Inbox: recent episodes to go through. Queue the ones you want and dismiss the
  // rest; a dismissed episode stays out for good (it is still under New episodes and on
  // its podcast's page). Episodes in Up next have been dealt with, so they aren't here.
  import { untrack } from "svelte";
  import { dismiss, dismissMany, queueAdd } from "../lib/actions";
  import { api, type Episode } from "../lib/api";
  import { pubDate } from "../lib/format";
  import { go, lengthArg, lengthOf, openMenuBelow, saveSettings, setLength, ui } from "../lib/store.svelte";
  import EpisodeRow from "../components/EpisodeRow.svelte";
  import Icon from "../components/Icon.svelte";
  import LengthFilter from "../components/LengthFilter.svelte";

  const PAGE = 120;
  const spans = [
    { days: 3, label: "3 days", long: "the last 3 days" },
    { days: 7, label: "Week", long: "the last week" },
    { days: 14, label: "2 weeks", long: "the last 2 weeks" },
    { days: 30, label: "Month", long: "the last month" },
  ];

  /** Looking at what was dismissed, rather than what is waiting. */
  let showDismissed = $state(false);
  let items = $state<Episode[]>([]);
  let loading = $state(false);
  let done = $state(false);
  let loadedOnce = $state(false);
  let sentinel = $state<HTMLDivElement>();
  let page = $state<HTMLDivElement>();
  let token = 0;

  const days = $derived(ui.settings?.inboxDays ?? 7);
  const span = $derived(spans.find((s) => s.days === days) ?? { days, label: `${days} days`, long: `the last ${days} days` });
  const queued = $derived(new Set(ui.queue.map((e) => e.id)));
  // What is on the page follows what happens to each episode: dismissed, queued or played, it leaves.
  const shown = $derived(
    showDismissed ? items.filter((e) => e.dismissed && !e.played) : items.filter((e) => !e.dismissed && !e.played && !queued.has(e.id)),
  );

  async function load(reset: boolean) {
    if (loading && !reset) return;
    const mine = ++token;
    loading = true;
    const last = reset ? null : items.at(-1);
    // A refresh brings back as much as was showing, so the page doesn't jump under you.
    const limit = reset ? Math.max(PAGE, items.length) : PAGE;
    const next = await api.inbox(showDismissed, last ? [last.pubDate, last.id] : null, limit, ui.settings?.inboxDays ?? null, lengthArg());
    if (mine !== token) return;
    items = reset ? next : [...items, ...next];
    done = next.length < limit;
    loading = false;
    loadedOnce = true;
  }

  let view = "";
  $effect(() => {
    const now = `${showDismissed}/${days}/${ui.length}`;
    ui.libraryTick;
    ui.inboxRestored;
    untrack(() => {
      // A different list starts from the top; the same one refreshed keeps its length.
      if (now !== view) items = [];
      view = now;
      load(true);
    });
  });

  // More arrive as the end of the list comes into view.
  $effect(() => {
    const el = sentinel;
    if (!el) return;
    const io = new IntersectionObserver((entries) => entries.some((e) => e.isIntersecting) && !done && load(false), {
      root: el.closest(".content"),
      rootMargin: "600px",
    });
    io.observe(el);
    return () => io.disconnect();
  });

  // Culling can empty the page while more is waiting to be loaded.
  $effect(() => {
    if (!shown.length && !done && !loading && loadedOnce) untrack(() => load(false));
  });

  const groups = $derived.by(() => {
    const out: { label: string; eps: Episode[] }[] = [];
    for (const e of shown) {
      const label = pubDate(e.pubDate);
      const last = out.at(-1);
      if (last && last.label === label) last.eps.push(e);
      else out.push({ label, eps: [e] });
    }
    return out;
  });

  /** The local day an episode was published on, as [start, end) in seconds. */
  function dayOf(ep: Episode): [number, number] {
    const d = new Date(ep.pubDate * 1000);
    const start = new Date(d.getFullYear(), d.getMonth(), d.getDate());
    const end = new Date(d.getFullYear(), d.getMonth(), d.getDate() + 1);
    return [start.getTime() / 1000, end.getTime() / 1000];
  }

  async function setDays(n: number) {
    if (!ui.settings || n === days) return;
    ui.settings.inboxDays = n;
    await saveSettings(true);
  }

  const cut = $derived(ui.length !== "any");

  function more(e: MouseEvent) {
    openMenuBelow(e, [
      {
        label: cut
          ? `Dismiss everything in the Inbox ${lengthOf(ui.length).label.toLowerCase()}`
          : `Dismiss everything in the Inbox${ui.inboxCount ? ` (${ui.inboxCount.toLocaleString()})` : ""}`,
        icon: "dismiss",
        disabled: !ui.inboxCount,
        run: () => dismissMany(items, 0, Number.MAX_SAFE_INTEGER),
      },
      "sep",
      { label: "See every new episode", icon: "latest", run: () => go({ name: "latest" }) },
    ]);
  }

  /** Going through the list from the keyboard: arrows move, Q queues, Delete dismisses. */
  function keys(e: KeyboardEvent) {
    if (e.ctrlKey || e.altKey || e.metaKey || ui.sheet != null) return;
    const row = (e.target as HTMLElement).closest<HTMLElement>("[data-ep]");
    if (!row || e.target !== row || !page) return;
    const rows = [...page.querySelectorAll<HTMLElement>("[data-ep]")];
    const i = rows.indexOf(row);
    const ep = shown.find((x) => x.id === Number(row.dataset.ep));
    const k = e.key.toLowerCase();
    // After an episode leaves, the keyboard moves to the one that takes its place.
    const after = () => {
      const next = rows[i + 1] ?? rows[i - 1];
      next?.focus();
    };
    if (e.key === "ArrowDown" || k === "j") rows[i + 1]?.focus();
    else if (e.key === "ArrowUp" || k === "k") rows[i - 1]?.focus();
    else if (!ep) return;
    else if (!showDismissed && (e.key === "Delete" || e.key === "Backspace" || k === "d" || k === "x")) {
      after();
      dismiss(ep);
    } else if (!showDismissed && k === "q") {
      after();
      queueAdd(ep, e.shiftKey);
    } else return;
    e.preventDefault();
    e.stopPropagation();
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="page" bind:this={page} onkeydown={keys}>
  <header>
    <div class="title">
      <h1 class="serif">Inbox</h1>
      <p>
        {#if showDismissed}
          What you dismissed from {span.long}. Put back anything you'd like to see again.
        {:else if ui.inboxCount && cut}
          Episodes from {span.long} that are {lengthOf(ui.length).label.toLowerCase()}, out of {ui.inboxCount.toLocaleString()} waiting.
        {:else if ui.inboxCount}
          {ui.inboxCount.toLocaleString()} {ui.inboxCount === 1 ? "episode" : "episodes"} from {span.long}. Queue what you want and dismiss the rest: what you dismiss stays gone.
        {:else}
          New episodes from {span.long} land here to be queued or dismissed.
        {/if}
      </p>
    </div>
    <div class="tools">
      <div class="seg" role="group" aria-label="Show">
        <button class:on={!showDismissed} onclick={() => (showDismissed = false)}>To go through</button>
        <button class:on={showDismissed} onclick={() => (showDismissed = true)}>Dismissed</button>
      </div>
      <div class="seg" role="group" aria-label="How far back">
        {#each spans as s}
          <button class:on={days === s.days} onclick={() => setDays(s.days)}>{s.label}</button>
        {/each}
      </div>
      <LengthFilter />
      <button class="btn" onclick={more} aria-label="More actions" title="More"><Icon name="more" size={16} /></button>
    </div>
  </header>

  {#if !showDismissed && shown.length}
    <p class="hint">
      Select an episode, then <kbd>↓</kbd> <kbd>↑</kbd> to move, <kbd>Q</kbd> to add it to Up next, <kbd>Del</kbd> to dismiss it, <kbd>Ctrl</kbd> <kbd>Z</kbd> to undo.
    </p>
  {/if}

  {#each groups as g (g.label + (showDismissed ? "d" : "n"))}
    <section>
      <div class="day">
        <h2>{g.label || "Undated"}</h2>
        <span class="n num">{g.eps.length}</span>
        {#if !showDismissed}
          <button class="clear" onclick={() => dismissMany(items, ...dayOf(g.eps[0]))} title="Dismiss everything published on this day">
            Dismiss the day
          </button>
        {/if}
      </div>
      {#each g.eps as ep (ep.id)}
        <EpisodeRow {ep} inbox={showDismissed ? undefined : items} dismissed={showDismissed} />
      {/each}
    </section>
  {/each}

  {#if !shown.length && loadedOnce && (done || !loading)}
    <div class="empty">
      {#if showDismissed}
        <p class="serif">Nothing dismissed</p>
        <p>Episodes you dismiss from the Inbox are listed here, in case you change your mind.</p>
      {:else if ui.refresh?.running}
        <p class="serif">Checking your podcasts…</p>
      {:else if cut}
        <p class="serif">Nothing {lengthOf(ui.length).label.toLowerCase()}</p>
        <p>
          No episode waiting in the Inbox is that length.
          <button class="link" onclick={() => setLength("any")}>Show every length</button>
        </p>
      {:else}
        <p class="serif">Nothing left to go through</p>
        <p>
          New episodes will land here as they arrive. Everything, dismissed or not, is still under
          <button class="link" onclick={() => go({ name: "latest" })}>New episodes</button>.
        </p>
      {/if}
    </div>
  {/if}
  <div bind:this={sentinel} class="sentinel"></div>
</div>

<style>
  .page {
    padding: 28px 36px 60px;
    max-width: 1000px;
  }
  header {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    align-items: flex-end;
    gap: 14px 24px;
    padding-left: 12px;
    margin-bottom: 10px;
  }
  .title {
    flex: 1 1 320px;
    min-width: 0;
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
    max-width: 62ch;
  }
  .tools {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    align-items: center;
  }
  .seg {
    background: var(--surface);
  }
  .hint {
    margin: 14px 12px 0;
    color: var(--faint);
    font-size: 12.5px;
  }
  .hint kbd {
    font-size: 10.5px;
    color: var(--muted);
    background: transparent;
    border-color: var(--line-soft);
    border-bottom-width: 1px;
  }
  section {
    margin-top: 14px;
  }
  .day {
    position: sticky;
    top: 0;
    z-index: 2;
    display: flex;
    align-items: baseline;
    gap: 10px;
    padding: 8px 12px;
    background: linear-gradient(var(--bg) 70%, transparent);
  }
  h2 {
    margin: 0;
    font-size: 13px;
    font-weight: 650;
    color: var(--muted);
  }
  .n {
    font-size: 12px;
    color: var(--faint);
  }
  .clear {
    margin-left: auto;
    padding: 2px 10px;
    border-radius: 999px;
    font-size: 12px;
    font-weight: 600;
    color: var(--faint);
  }
  .clear:hover {
    color: var(--text);
    background: var(--surface-2);
  }
  .empty {
    padding: 56px 12px 0;
    color: var(--muted);
    max-width: 52ch;
  }
  .empty p {
    margin: 0 0 6px;
  }
  .empty .serif {
    font-size: 24px;
    color: var(--text);
  }
  .link {
    color: var(--brass);
    text-decoration: underline;
    text-decoration-color: #e0b66c66;
    text-underline-offset: 3px;
  }
  .sentinel {
    height: 1px;
  }
</style>
