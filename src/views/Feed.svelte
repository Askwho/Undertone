<script lang="ts">
  import { api, type Episode } from "../lib/api";
  import { pubDate } from "../lib/format";
  import { lengthArg, ui } from "../lib/store.svelte";
  import EpisodeRow from "../components/EpisodeRow.svelte";
  import LengthFilter from "../components/LengthFilter.svelte";

  let { kind }: { kind: "latest" | "history" } = $props();

  let items = $state<Episode[]>([]);
  let loading = $state(false);
  let done = $state(false);
  const PAGE = 80;

  async function load(reset: boolean) {
    loading = true;
    if (kind === "history") {
      items = await api.history();
      done = true;
    } else {
      const next = await api.latest(reset ? 0 : items.length, PAGE, lengthArg());
      items = reset ? next : [...items, ...next];
      done = next.length < PAGE;
    }
    loading = false;
  }

  $effect(() => {
    kind;
    ui.libraryTick;
    if (kind === "latest") ui.length;
    load(true);
  });

  // Group by the day label ("Today", "Yesterday", "Monday", "3 Nov").
  const groups = $derived.by(() => {
    const out: { label: string; eps: Episode[] }[] = [];
    for (const e of items) {
      const label = kind === "history" ? pubDate(e.lastPlayedAt ?? 0) : pubDate(e.pubDate);
      const last = out.at(-1);
      if (last && last.label === label) last.eps.push(e);
      else out.push({ label, eps: [e] });
    }
    return out;
  });
</script>

<div class="page">
  <header>
    <h1 class="serif">{kind === "latest" ? "New episodes" : "History"}</h1>
    <p>{kind === "latest" ? "Unplayed episodes from every podcast you follow, newest first." : "What you've listened to recently."}</p>
    {#if kind === "latest"}<div class="tools"><LengthFilter /></div>{/if}
  </header>
  {#each groups as g (g.label + g.eps[0].id)}
    <section>
      <h2>{g.label || "Undated"}</h2>
      {#each g.eps as ep (ep.id)}<EpisodeRow {ep} />{/each}
    </section>
  {/each}
  {#if !items.length && !loading}
    <p class="empty">
      {kind === "latest"
        ? ui.refresh?.running
          ? "Fetching episodes from your podcasts…"
          : ui.length !== "any"
            ? "No unplayed episodes of that length."
            : "You're all caught up."
        : "Nothing played yet."}
    </p>
  {/if}
  {#if !done && items.length}
    <button class="btn more" disabled={loading} onclick={() => load(false)}>{loading ? "Loading…" : "Show older episodes"}</button>
  {/if}
</div>

<style>
  .page {
    padding: 28px 36px 60px;
    max-width: 1000px;
  }
  header {
    padding-left: 12px;
    margin-bottom: 14px;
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
  .tools {
    margin-top: 12px;
  }
  section {
    margin-top: 18px;
  }
  h2 {
    position: sticky;
    top: 0;
    z-index: 2;
    margin: 0;
    padding: 8px 12px;
    font-size: 13px;
    font-weight: 650;
    color: var(--muted);
    background: linear-gradient(var(--bg) 70%, transparent);
  }
  .empty {
    color: var(--faint);
    padding-left: 12px;
  }
  .more {
    margin: 20px 12px;
  }
</style>
