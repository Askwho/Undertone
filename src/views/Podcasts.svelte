<script lang="ts">
  import { api, type Podcast } from "../lib/api";
  import { engine } from "../lib/engine.svelte";
  import { go, notify, openMenu, ui } from "../lib/store.svelte";
  import Artwork from "../components/Artwork.svelte";
  import Icon from "../components/Icon.svelte";

  let filter = $state("");
  // The order you last chose is kept.
  let sort = $state<"recent" | "title">(localStorage.getItem("undertone.podcastSort") === "title" ? "title" : "recent");
  function setSort(v: "recent" | "title") {
    sort = v;
    localStorage.setItem("undertone.podcastSort", v);
  }

  function menu(e: MouseEvent, p: Podcast) {
    openMenu(e, [
      { label: "Open", icon: "grid", run: () => go({ name: "podcast", id: p.id }) },
      {
        label: "Play the latest episode",
        icon: "play",
        disabled: !p.episodeCount,
        run: () => engine.playFound(async () => (await api.podcastEpisodes(p.id, false, false, 0, 1))[0]),
      },
      "sep",
      { label: "Check for new episodes", icon: "refresh", run: () => api.refresh(p.id).then(() => notify(`Checking ${p.title}`)) },
    ]);
  }

  /** Feeds whose last check failed: a feed that has moved or died is otherwise silent. */
  const failing = $derived(ui.podcasts.filter((p) => p.lastError).length);
  let onlyFailing = $state(false);
  $effect(() => {
    if (!failing) onlyFailing = false;
  });

  const shown = $derived.by(() => {
    const f = filter.trim().toLowerCase();
    let list = f ? ui.podcasts.filter((p) => p.title.toLowerCase().includes(f) || p.author.toLowerCase().includes(f)) : ui.podcasts;
    if (onlyFailing) list = list.filter((p) => p.lastError);
    if (sort === "recent") list = [...list].sort((a, b) => (b.latestPub ?? 0) - (a.latestPub ?? 0));
    else list = [...list].sort((a, b) => a.title.replace(/^(the|a|an)\s+/i, "").localeCompare(b.title.replace(/^(the|a|an)\s+/i, ""), undefined, { sensitivity: "base" }));
    return list;
  });
</script>

<div class="page">
  <header>
    <div>
      <h1 class="serif">Podcasts</h1>
      <p>
        {ui.podcasts.length.toLocaleString()} followed{#if failing}.
          <button class="failing" aria-pressed={onlyFailing} onclick={() => (onlyFailing = !onlyFailing)}>
            {onlyFailing ? "Show them all" : `${failing.toLocaleString()} couldn't be checked last time`}
          </button>
        {/if}
      </p>
    </div>
    <div class="tools">
      <input class="field" placeholder="Filter podcasts" bind:value={filter} />
      <div class="seg" role="group" aria-label="Sort">
        <button class:on={sort === "recent"} onclick={() => setSort("recent")}>Recently updated</button>
        <button class:on={sort === "title"} onclick={() => setSort("title")}>A to Z</button>
      </div>
      <button class="btn" onclick={() => go({ name: "add" })}><Icon name="plus" size={15} />Add</button>
    </div>
  </header>
  <div class="grid">
    {#each shown as p (p.id)}
      <button class="tile" onclick={() => go({ name: "podcast", id: p.id })} oncontextmenu={(e) => menu(e, p)} title={p.title}>
        <div class="cover">
          <Artwork podcastId={p.id} title={p.title} size="100%" radius={10} />
          {#if p.recentUnplayed > 0}
            <span class="count num" title="{p.recentUnplayed} unplayed from the last month">{p.recentUnplayed > 99 ? "99+" : p.recentUnplayed}</span>
          {/if}
          {#if p.lastError && (onlyFailing || !p.episodeCount)}
            <span class="warn" title={p.lastError}>!</span>
          {/if}
        </div>
        <span class="name">{p.title || p.feedUrl}</span>
        <span class="by">{p.author}</span>
      </button>
    {/each}
  </div>
  {#if !shown.length}
    <p class="empty">{filter ? `No podcasts match “${filter}”.` : "You don't follow any podcasts yet."}</p>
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
  .failing {
    color: var(--danger);
    text-decoration: underline;
    text-underline-offset: 3px;
  }
  .failing:hover {
    color: var(--text);
  }
  .tools {
    display: flex;
    gap: 10px;
    align-items: center;
  }
  .tools .field {
    width: 200px;
  }
  .seg {
    display: flex;
    background: var(--surface);
    border-radius: 999px;
    padding: 3px;
  }
  .seg button {
    height: 28px;
    padding: 0 12px;
    border-radius: 999px;
    font-size: 12.5px;
    font-weight: 600;
    color: var(--muted);
  }
  .seg button.on {
    background: var(--surface-3);
    color: var(--text);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
    gap: 24px 18px;
  }
  .tile {
    display: flex;
    flex-direction: column;
    gap: 3px;
    text-align: left;
    min-width: 0;
    content-visibility: auto;
    contain-intrinsic-size: 150px 210px;
  }
  .cover {
    position: relative;
    aspect-ratio: 1;
    margin-bottom: 7px;
    border-radius: 10px;
    transition: transform 160ms var(--ease);
  }
  .tile:hover .cover {
    transform: translateY(-2px);
  }
  .tile:hover .name {
    color: var(--brass);
  }
  .count {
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
  .warn {
    position: absolute;
    top: 7px;
    left: 7px;
    width: 22px;
    height: 22px;
    border-radius: 999px;
    background: var(--danger);
    color: #2a0f0c;
    font-weight: 800;
    display: grid;
    place-items: center;
    font-size: 13px;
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
  .by {
    color: var(--faint);
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .empty {
    color: var(--faint);
  }
</style>
