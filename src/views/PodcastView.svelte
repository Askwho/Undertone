<script lang="ts">
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { restoreQueue } from "../lib/actions";
  import { api, type Episode, type Podcast, type TrimLevel } from "../lib/api";
  import { engine, player } from "../lib/engine.svelte";
  import { pubDate, speedLabel } from "../lib/format";
  import { go, goBack, lengthArg, notify, openMenuBelow, podcastById, ui, type MenuEntry } from "../lib/store.svelte";
  import Artwork from "../components/Artwork.svelte";
  import EpisodeRow from "../components/EpisodeRow.svelte";
  import Icon from "../components/Icon.svelte";
  import LengthFilter from "../components/LengthFilter.svelte";

  let { id }: { id: number } = $props();

  let pod = $state<Podcast | null>(null);
  let eps = $state<Episode[]>([]);
  let unplayedOnly = $state(false);
  // Serials are listened to from the start; the choice is remembered per podcast.
  const sortKey = $derived(`undertone.oldestFirst.${id}`);
  let oldestFirst = $state(false);
  $effect(() => {
    oldestFirst = localStorage.getItem(sortKey) === "1";
  });
  function setOrder(v: boolean) {
    oldestFirst = v;
    if (v) localStorage.setItem(sortKey, "1");
    else localStorage.removeItem(sortKey);
  }
  let done = $state(false);
  let expanded = $state(false);
  let confirmUnsub = $state(false);
  let optionsOpen = $state(false);
  const PAGE = 100;
  const speedChoices = [0.8, 0.9, 1, 1.1, 1.2, 1.25, 1.3, 1.4, 1.5, 1.6, 1.75, 1.8, 2, 2.25, 2.5, 2.75, 3];
  const skipChoices = [0, 5, 10, 15, 20, 30, 45, 60, 90, 120, 180, 240, 300];
  const skipLabel = (n: number) => (n === 0 ? "Nothing" : n < 60 ? `${n} seconds` : n % 60 ? `${Math.floor(n / 60)} min ${n % 60} s` : `${n / 60} min`);
  const custom = $derived(
    pod != null && (pod.speed != null || pod.trim != null || pod.skipIntro > 0 || pod.skipOutro > 0 || pod.autoQueue > 0 || pod.skipInbox),
  );

  /** Changes one of this podcast's playback options, here and in the shared list the player reads. */
  function setOption(change: Partial<Pick<Podcast, "speed" | "trim" | "skipIntro" | "skipOutro" | "autoQueue" | "skipInbox">>) {
    if (!pod) return;
    Object.assign(pod, change);
    const shared = podcastById(pod.id);
    if (shared) Object.assign(shared, change);
    if ("speed" in change) api.setPodcastSpeed(pod.id, pod.speed);
    else api.setPodcastOptions($state.snapshot(pod)).then(() => "skipInbox" in change && ui.inboxTick++);
    // The episode that's playing follows along.
    if (player.episode?.podcastId === pod.id) {
      if ("speed" in change) engine.setSpeed(pod.speed ?? ui.settings?.defaultSpeed ?? 1);
      if ("trim" in change) engine.applySettings();
    }
  }

  async function load(reset: boolean) {
    const next = await api.podcastEpisodes(id, unplayedOnly, oldestFirst, reset ? 0 : eps.length, PAGE, lengthArg());
    eps = reset ? next : [...eps, ...next];
    done = next.length < PAGE;
  }

  $effect(() => {
    id;
    unplayedOnly;
    oldestFirst;
    ui.length;
    ui.libraryTick;
    api.getPodcast(id).then((p) => (pod = p));
    load(true);
  });

  async function unsubscribe() {
    await api.unsubscribe(id);
    notify(`Unsubscribed from ${pod?.title ?? "the podcast"}`);
    goBack();
  }
  /** Marks the whole podcast as played. One press of Undo puts every episode back as it was. */
  async function allPlayed() {
    const queueWas = ui.queue.map((e) => e.id);
    const changed = await api.markAllPlayed(id);
    if (!changed.length) return notify("Every episode was already played");
    const gone = new Set(changed.map((c) => c.id));
    const queueAfter = queueWas.filter((q) => !gone.has(q));
    notify(`Marked ${changed.length.toLocaleString()} ${changed.length === 1 ? "episode" : "episodes"} as played`, {
      label: "Undo",
      run: async () => {
        await api.restoreUnplayed(changed);
        await restoreQueue(queueWas, queueAfter);
      },
    });
  }
  function more(e: MouseEvent) {
    if (!pod) return;
    const p = pod;
    const items: MenuEntry[] = [
      { label: "Shuffle this podcast…", icon: "shuffle", run: () => go({ name: "shuffle", podcastId: p.id }) },
      { label: "Mark all as played", icon: "check", disabled: !p.unplayedCount, run: allPlayed },
      { label: "Check for new episodes", icon: "refresh", run: refresh },
      "sep",
    ];
    if (p.link) items.push({ label: "Open the podcast's website", icon: "link", run: () => openUrl(p.link!) });
    items.push({
      label: "Copy the feed address",
      icon: "copy",
      run: () => navigator.clipboard.writeText(p.feedUrl).then(() => notify("Copied the feed address")),
    });
    items.push("sep", { label: "Unsubscribe…", icon: "trash", danger: true, run: () => (confirmUnsub = true) });
    openMenuBelow(e, items);
  }
  /** Plays an unplayed episode of this podcast picked at random (of the length chosen, if one is). */
  async function playRandom() {
    const len = lengthArg();
    await engine.playFound(async () => {
      const [ep] = await api.shuffle({ podcasts: [id], minLen: len?.min, maxLen: len?.max, count: 1 }).catch(() => []);
      if (!ep) notify(len ? "No unplayed episode of that length" : "Every episode has been played");
      return ep ? api.episode(ep.id) : null;
    });
  }
  async function refresh() {
    await api.refresh(id);
    notify("Checking for new episodes");
  }
  /** Plays the first unplayed episode in the order shown: the newest, or for a serial the earliest. */
  async function playFirst() {
    // Asked of the library, not of the page: in a long serial the first unplayed
    // episode can be hundreds of rows below what has been loaded.
    await engine.playFound(async () => {
      const [unplayed] = await api.podcastEpisodes(id, true, oldestFirst, 0, 1, lengthArg()).catch(() => []);
      const ep = unplayed ?? eps[0];
      return ep ? api.episode(ep.id) : null;
    });
  }
</script>

<div class="page">
  {#if pod}
    <header>
      <Artwork podcastId={pod.id} title={pod.title} size={176} radius={14} eager />
      <div class="info">
        <h1 class="serif">{pod.title || "Untitled podcast"}</h1>
        {#if pod.author}<div class="author">{pod.author}</div>{/if}
        <div class="stats">
          <span>{pod.episodeCount.toLocaleString()} episodes</span>
          <span>{pod.unplayedCount.toLocaleString()} unplayed</span>
          {#if pod.latestPub}<span>Newest: {pubDate(pod.latestPub)}</span>{/if}
          {#if pod.speed && pod.speed !== 1}<span class="speed num">Plays at {speedLabel(pod.speed)}×</span>{/if}
          {#if pod.autoQueue}<span class="speed">New episodes go to Up next</span>{/if}
        </div>
        {#if pod.description}
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
          <div class="desc" class:expanded onclick={() => (expanded = !expanded)}>{@html pod.description}</div>
        {/if}
        <div class="actions">
          <button class="btn primary" onclick={playFirst} disabled={!eps.length}>
            <Icon name="play" size={14} />{oldestFirst ? "Play next unplayed" : "Play latest"}
          </button>
          <button class="btn" onclick={playRandom} disabled={!pod.unplayedCount} title="Play an unplayed episode picked at random">
            <Icon name="shuffle" size={15} />Random episode
          </button>
          <button class="btn" class:on={optionsOpen} onclick={() => (optionsOpen = !optionsOpen)} aria-expanded={optionsOpen}>
            <Icon name="sliders" size={15} />Playback{#if custom}<i class="customdot" title="This podcast has its own settings"></i>{/if}
          </button>
          <button class="btn" onclick={more} aria-label="More actions" title="More"><Icon name="more" size={16} /></button>
        </div>
        {#if confirmUnsub}
          <div class="confirm" role="alertdialog" aria-label="Unsubscribe">
            <span>Unsubscribe from {pod.title}? Its downloads and your place in its episodes go too.</span>
            <button class="btn danger" onclick={unsubscribe}>Unsubscribe</button>
            <button class="btn quiet" onclick={() => (confirmUnsub = false)}>Keep it</button>
          </div>
        {/if}
        {#if pod.lastError}
          <p class="error">The last check failed: {pod.lastError}</p>
        {/if}
        {#if optionsOpen}
          <div class="options">
            <label for="opt-speed">Speed</label>
            <select id="opt-speed" class="field" value={pod.speed == null ? "" : String(pod.speed)} onchange={(e) => setOption({ speed: e.currentTarget.value ? +e.currentTarget.value : null })}>
              <option value="">Same as other podcasts ({speedLabel(ui.settings?.defaultSpeed ?? 1)}×)</option>
              {#each speedChoices as n}<option value={String(n)}>{speedLabel(n)}×</option>{/each}
              {#if pod.speed != null && !speedChoices.includes(pod.speed)}<option value={String(pod.speed)}>{speedLabel(pod.speed)}×</option>{/if}
            </select>
            <label for="opt-trim">Trim silence</label>
            <select id="opt-trim" class="field" value={pod.trim ?? ""} onchange={(e) => setOption({ trim: (e.currentTarget.value || null) as TrimLevel | null })}>
              <option value="">Same as other podcasts ({ui.settings?.trimSilence ?? "off"})</option>
              <option value="off">Off</option>
              <option value="mild">Mild</option>
              <option value="medium">Medium</option>
              <option value="max">Max</option>
            </select>
            <label for="opt-intro">Skip at the start of each episode</label>
            <select id="opt-intro" class="field" value={String(pod.skipIntro)} onchange={(e) => setOption({ skipIntro: +e.currentTarget.value })}>
              {#each skipChoices as n}<option value={String(n)}>{skipLabel(n)}</option>{/each}
              {#if !skipChoices.includes(pod.skipIntro)}<option value={String(pod.skipIntro)}>{skipLabel(pod.skipIntro)}</option>{/if}
            </select>
            <label for="opt-outro">Skip at the end of each episode</label>
            <select id="opt-outro" class="field" value={String(pod.skipOutro)} onchange={(e) => setOption({ skipOutro: +e.currentTarget.value })}>
              {#each skipChoices as n}<option value={String(n)}>{skipLabel(n)}</option>{/each}
              {#if !skipChoices.includes(pod.skipOutro)}<option value={String(pod.skipOutro)}>{skipLabel(pod.skipOutro)}</option>{/if}
            </select>
            <label for="opt-queue">When a new episode arrives</label>
            <select id="opt-queue" class="field" value={String(pod.autoQueue)} onchange={(e) => setOption({ autoQueue: +e.currentTarget.value })}>
              <option value="0">Just list it under New episodes</option>
              <option value="1">Add it to the end of Up next</option>
              <option value="2">Put it at the top of Up next</option>
            </select>
            <label for="opt-inbox">Its new episodes in the Inbox</label>
            <select id="opt-inbox" class="field" value={pod.skipInbox ? "1" : "0"} onchange={(e) => setOption({ skipInbox: e.currentTarget.value === "1" })}>
              <option value="0">Show them</option>
              <option value="1">Leave them out</option>
            </select>
          </div>
        {/if}
      </div>
    </header>

    <div class="listhead">
      <div class="seg" role="group" aria-label="Show">
        <button class:on={!unplayedOnly} onclick={() => (unplayedOnly = false)}>All episodes</button>
        <button class:on={unplayedOnly} onclick={() => (unplayedOnly = true)}>Unplayed</button>
      </div>
      <div class="seg" role="group" aria-label="Order">
        <button class:on={!oldestFirst} onclick={() => setOrder(false)}>Newest first</button>
        <button class:on={oldestFirst} onclick={() => setOrder(true)}>Oldest first</button>
      </div>
      <LengthFilter />
    </div>
    {#each eps as ep (ep.id)}<EpisodeRow {ep} showArt={false} />{/each}
    {#if !eps.length}
      <p class="empty">{ui.length !== "any" ? "No episodes of that length." : pod.episodeCount ? "No unplayed episodes." : pod.lastChecked ? "This feed has no playable episodes." : "Fetching episodes…"}</p>
    {/if}
    {#if !done}<button class="btn more" onclick={() => load(false)}>{oldestFirst ? "Show later episodes" : "Show older episodes"}</button>{/if}
  {/if}
</div>

<style>
  .page {
    padding: 28px 36px 60px;
    max-width: 1000px;
  }
  header {
    display: flex;
    gap: 28px;
    margin-bottom: 26px;
  }
  .info {
    min-width: 0;
    flex: 1;
  }
  h1 {
    font-size: 34px;
    line-height: 1.1;
    font-weight: 450;
    letter-spacing: -0.012em;
    margin: 4px 0 4px;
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
  .speed {
    color: var(--brass);
  }
  .desc {
    margin-top: 12px;
    color: var(--muted);
    font-size: 13.5px;
    line-height: 1.55;
    max-width: 70ch;
    max-height: 4.65em;
    overflow: hidden;
    cursor: pointer;
    mask-image: linear-gradient(#000 60%, transparent);
  }
  .desc.expanded {
    max-height: none;
    mask-image: none;
    user-select: text;
  }
  .desc :global(p) {
    margin: 0 0 0.6em;
  }
  .desc :global(a) {
    color: var(--brass);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin-top: 16px;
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
  .btn.on {
    background: var(--surface-3);
  }
  .btn.danger {
    background: #ec8f8622;
    color: var(--danger);
  }
  .btn.danger:hover {
    background: #ec8f8638;
  }
  .confirm {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    margin-top: 12px;
    padding: 10px 10px 10px 16px;
    border-radius: var(--r-lg);
    background: #ec8f8612;
    font-size: 13px;
  }
  .confirm span {
    flex: 1 1 260px;
    color: var(--text);
  }
  .error {
    color: var(--danger);
    font-size: 12.5px;
    margin: 12px 0 0;
  }
  .listhead {
    display: flex;
    flex-wrap: wrap;
    gap: 8px 12px;
    padding: 0 12px 8px;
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
  .empty {
    color: var(--faint);
    padding-left: 12px;
  }
  .more {
    margin: 20px 12px;
  }
</style>
