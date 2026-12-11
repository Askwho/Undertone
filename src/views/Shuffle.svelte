<script lang="ts">
  // Shuffle: Undertone picks for you. Say what to pick from (everything, the Inbox, some
  // podcasts), how long and how old, and how much: a number of episodes or an evening's
  // worth of listening. By default every podcast gets the same chance, so a daily news
  // show with thousands of episodes doesn't crowd out a monthly one.
  import { untrack } from "svelte";
  import { restoreQueue } from "../lib/actions";
  import { api, type Episode, type ShuffleOpts } from "../lib/api";
  import { engine } from "../lib/engine.svelte";
  import { span } from "../lib/format";
  import { lengthOf, lengths, notify, podcastById, ui } from "../lib/store.svelte";
  import EpisodeRow from "../components/EpisodeRow.svelte";
  import Icon from "../components/Icon.svelte";

  let { podcastId }: { podcastId?: number } = $props();

  type From = "all" | "inbox" | "some";
  interface Prefs {
    from: From;
    podcasts: number[];
    length: string;
    age: string;
    amount: string;
    spread: boolean;
    played: boolean;
  }
  const KEY = "undertone.shuffle";
  const defaults: Prefs = { from: "all", podcasts: [], length: "any", age: "any", amount: "n5", spread: true, played: false };
  function loadPrefs(): Prefs {
    try {
      return { ...defaults, ...JSON.parse(localStorage.getItem(KEY) ?? "{}") };
    } catch {
      return { ...defaults };
    }
  }
  const p = $state<Prefs>(loadPrefs());
  // Opened from a podcast's page: that podcast, without forgetting the usual choice.
  // (The page is made afresh for each podcast, so the first value is the only one.)
  const only = untrack(() => podcastId);
  if (only != null) {
    p.from = "some";
    p.podcasts = [only];
  }
  $effect(() => {
    const snap = JSON.stringify(p);
    if (only == null) localStorage.setItem(KEY, snap);
  });

  const ages = [
    { key: "any", label: "Any time" },
    { key: "w", label: "Last week", newer: 7 },
    { key: "m", label: "Last month", newer: 30 },
    { key: "y", label: "Last year", newer: 365 },
    { key: "old", label: "Over a year ago", older: 365 },
  ];
  const amounts = [
    { key: "n1", label: "1", count: 1 },
    { key: "n5", label: "5", count: 5 },
    { key: "n10", label: "10", count: 10 },
    { key: "n20", label: "20", count: 20 },
    { key: "h1", label: "1 hr", hours: 1 },
    { key: "h2", label: "2 hr", hours: 2 },
    { key: "h3", label: "3 hr", hours: 3 },
    { key: "h5", label: "5 hr", hours: 5 },
  ];

  let picks = $state<Episode[]>([]);
  /** Turned down from this round, so a reshuffle doesn't bring them back. */
  let dropped: number[] = [];
  let busy = $state(false);
  let tried = $state(false);

  const chosen = $derived(p.podcasts.map((id) => podcastById(id)).filter((x) => x != null));
  const addable = $derived(ui.podcasts.filter((x) => !p.podcasts.includes(x.id)).sort((a, b) => a.title.localeCompare(b.title)));
  /** The speed an episode will play at: its podcast's own, or the usual one. */
  const speedOf = (podcastId: number) => podcastById(podcastId)?.speed ?? ui.settings?.defaultSpeed ?? 1;
  /** How long the picks take to hear, at the speed each plays at. */
  const total = $derived(picks.reduce((t, e) => t + Math.max(0, (e.duration ?? 0) - (e.played ? 0 : e.position)) / speedOf(e.podcastId), 0));
  const sped = $derived(picks.some((e) => speedOf(e.podcastId) !== 1));

  function opts(extra: Partial<ShuffleOpts> = {}): ShuffleOpts {
    const l = lengthOf(p.length);
    const a = ages.find((x) => x.key === p.age);
    const n = amounts.find((x) => x.key === p.amount) ?? amounts[1];
    return {
      podcasts: p.from === "some" ? p.podcasts : null,
      inboxDays: p.from === "inbox" ? (ui.settings?.inboxDays ?? 7) : null,
      minLen: l.min != null ? l.min * 60 : null,
      maxLen: l.max != null ? l.max * 60 : null,
      newerThanDays: a?.newer ?? null,
      olderThanDays: a?.older ?? null,
      includePlayed: p.played,
      spread: p.spread,
      count: n.count ?? 0,
      budget: n.hours ? n.hours * 3600 : null,
      defaultSpeed: ui.settings?.defaultSpeed ?? 1,
      exclude: dropped,
      ...extra,
    };
  }

  async function shuffle() {
    if (p.from === "some" && !p.podcasts.length) {
      picks = [];
      return;
    }
    busy = true;
    try {
      picks = await api.shuffle(opts());
    } catch (e) {
      notify(String(e));
    }
    busy = false;
    tried = true;
  }

  // A new set of picks whenever what to pick from changes.
  $effect(() => {
    JSON.stringify(p);
    untrack(() => {
      dropped = [];
      shuffle();
    });
  });

  function reshuffle() {
    dropped = [...dropped, ...picks.map((e) => e.id)];
    // Once everything has been seen, start again rather than come up empty.
    shuffle().then(() => {
      if (!picks.length && dropped.length) {
        dropped = [];
        shuffle();
      }
    });
  }

  /** Swaps one pick for another at random. */
  async function swap(ep: Episode) {
    dropped = [...dropped, ep.id];
    const [other] = await api.shuffle(opts({ count: 1, budget: null, exclude: [...dropped, ...picks.map((e) => e.id)] })).catch(() => []);
    picks = other ? picks.map((e) => (e.id === ep.id ? other : e)) : picks.filter((e) => e.id !== ep.id);
  }

  function drop(ep: Episode) {
    dropped = [...dropped, ep.id];
    picks = picks.filter((e) => e.id !== ep.id);
  }

  const queueIds = () => ui.queue.map((e) => e.id);

  /** Puts the picks at the top of Up next and plays the first. */
  async function playThem() {
    if (!picks.length) return;
    const ids = picks.map((e) => e.id);
    const was = queueIds();
    ui.queue = await api.queueSet([...ids, ...was.filter((id) => !ids.includes(id))]);
    await engine.playEpisode(ids[0]);
    // What the first one interrupted waits until the whole set has played, not just the first.
    const now = queueIds();
    const rest = ids.filter((id) => now.includes(id));
    if (now.slice(0, rest.length).join() !== rest.join()) ui.queue = await api.queueSet([...rest, ...now.filter((id) => !rest.includes(id))]);
    notify(ids.length === 1 ? "Playing a random episode" : `Playing ${ids.length} random episodes from the top of Up next`);
    picks = [];
  }

  async function addThem() {
    if (!picks.length) return;
    const ids = picks.map((e) => e.id);
    const was = queueIds();
    ui.queue = await api.queueSet([...was.filter((id) => !ids.includes(id)), ...ids]);
    notify(`Added ${ids.length} ${ids.length === 1 ? "episode" : "episodes"} to Up next`, {
      label: "Undo",
      // Takes back only what this added; anything queued since stays.
      run: async () => (ui.queue = await api.queueSet(queueIds().filter((id) => !ids.includes(id) || was.includes(id)))),
    });
    picks = [];
  }

  async function replaceWithThem() {
    if (!picks.length) return;
    const ids = picks.map((e) => e.id);
    const was = queueIds();
    ui.queue = await api.queueSet(ids);
    const after = queueIds();
    notify("Up next is now these episodes", {
      label: "Undo",
      // What was there comes back; the new ones go, unless they had been there already.
      run: async () => {
        await restoreQueue(was, after);
        ui.queue = await api.queueSet(queueIds().filter((id) => !ids.includes(id) || was.includes(id)));
      },
    });
    picks = [];
  }

  function addPodcast(id: number) {
    if (!p.podcasts.includes(id)) p.podcasts = [...p.podcasts, id];
    p.from = "some";
  }
</script>

<div class="page">
  <header>
    <h1 class="serif">Shuffle</h1>
    <p>Let Undertone choose. Say what to pick from and how much, then play them or add them to Up next.</p>
  </header>

  <div class="form">
    <span class="lbl">From</span>
    <div class="ctl">
      <div class="seg" role="group" aria-label="From">
        <button class:on={p.from === "all"} onclick={() => (p.from = "all")}>Every podcast</button>
        <button class:on={p.from === "inbox"} onclick={() => (p.from = "inbox")}>The Inbox</button>
        <button class:on={p.from === "some"} onclick={() => (p.from = "some")}>Some podcasts</button>
      </div>
      {#if p.from === "some"}
        <div class="chips">
          {#each chosen as c (c.id)}
            <span class="chip">
              {c.title}
              <button aria-label="Remove {c.title}" onclick={() => (p.podcasts = p.podcasts.filter((x) => x !== c.id))}><Icon name="x" size={12} /></button>
            </span>
          {/each}
          <select
            class="field add"
            value=""
            aria-label="Add a podcast"
            onchange={(e) => {
              const v = +e.currentTarget.value;
              e.currentTarget.value = "";
              if (v) addPodcast(v);
            }}
          >
            <option value="">{chosen.length ? "Add another…" : "Choose a podcast…"}</option>
            {#each addable as a (a.id)}<option value={a.id}>{a.title}</option>{/each}
          </select>
        </div>
      {/if}
    </div>

    <label class="lbl" for="sh-len">Length</label>
    <div class="ctl">
      <select id="sh-len" class="field" bind:value={p.length}>
        {#each lengths as l}<option value={l.key}>{l.label}</option>{/each}
      </select>
    </div>

    <span class="lbl">Published</span>
    <div class="ctl">
      <div class="seg" role="group" aria-label="Published">
        {#each ages as a}<button class:on={p.age === a.key} onclick={() => (p.age = a.key)}>{a.label}</button>{/each}
      </div>
    </div>

    <span class="lbl">How much</span>
    <div class="ctl row">
      <div class="seg" role="group" aria-label="How many episodes">
        {#each amounts.filter((a) => a.count) as a}<button class:on={p.amount === a.key} onclick={() => (p.amount = a.key)}>{a.label}</button>{/each}
      </div>
      <span class="or">episodes, or</span>
      <div class="seg" role="group" aria-label="How much listening">
        {#each amounts.filter((a) => a.hours) as a}<button class:on={p.amount === a.key} onclick={() => (p.amount = a.key)}>{a.label}</button>{/each}
      </div>
      <span class="or">of listening</span>
    </div>

    <span class="lbl"></span>
    <div class="ctl opts">
      <label class="check"><input class="switch" type="checkbox" bind:checked={p.spread} /> Give every podcast the same chance</label>
      <label class="check"><input class="switch" type="checkbox" bind:checked={p.played} /> Include episodes I've played</label>
    </div>
  </div>

  <div class="bar">
    <button class="btn" onclick={reshuffle} disabled={busy}><Icon name="shuffle" size={15} />Shuffle again</button>
    {#if picks.length}
      <span class="sum">{picks.length} {picks.length === 1 ? "episode" : "episodes"}{total ? `, about ${span(total)} of listening${sped ? " at your speeds" : ""}` : ""}</span>
      <span class="grow"></span>
      <button class="btn primary" onclick={playThem}><Icon name="play" size={14} />Play {picks.length === 1 ? "it" : "them"}</button>
      <button class="btn" onclick={addThem}><Icon name="queue" size={15} />Add to Up next</button>
      {#if ui.queue.length}<button class="btn quiet" onclick={replaceWithThem} title="Clear Up next and put these in it">Replace Up next</button>{/if}
    {/if}
  </div>

  {#if picks.length}
    <ol class="picks">
      {#each picks as ep (ep.id)}
        <li>
          <EpisodeRow {ep} />
          <div class="rowacts">
            <button class="icon" title="Pick another instead" aria-label="Pick another instead" onclick={() => swap(ep)}><Icon name="shuffle" size={15} /></button>
            <button class="icon" title="Leave this one out" aria-label="Leave this one out" onclick={() => drop(ep)}><Icon name="x" size={15} /></button>
          </div>
        </li>
      {/each}
    </ol>
  {:else if tried && !busy}
    <div class="empty">
      {#if p.from === "some" && !p.podcasts.length}
        <p>Choose a podcast or two to pick from.</p>
      {:else}
        <p class="serif">Nothing to pick from</p>
        <p>
          No {p.played ? "" : "unplayed "}episode{p.from === "inbox" ? " in the Inbox" : ""} fits all of that{p.amount.startsWith("h") ? ", or none whose length is known" : ""}.
          Try a different length or time.
        </p>
      {/if}
    </div>
  {/if}
</div>

<style>
  .page {
    padding: 28px 36px 60px;
    max-width: 1000px;
  }
  header {
    padding-left: 12px;
    margin-bottom: 18px;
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
  .form {
    display: grid;
    grid-template-columns: 110px 1fr;
    gap: 12px 16px;
    align-items: center;
    padding: 18px 20px;
    margin: 0 12px;
    border-radius: var(--r-lg);
    background: var(--surface);
  }
  .lbl {
    color: var(--muted);
    font-size: 13px;
    font-weight: 600;
  }
  .ctl {
    display: flex;
    flex-direction: column;
    gap: 10px;
    min-width: 0;
  }
  .ctl.row,
  .ctl.opts {
    flex-direction: row;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 12px;
  }
  .ctl.opts {
    gap: 8px 24px;
  }
  .seg {
    align-self: flex-start;
    background: var(--bg);
  }
  .or {
    color: var(--faint);
    font-size: 13px;
  }
  select.field {
    width: 260px;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 28px;
    padding: 0 6px 0 12px;
    border-radius: 999px;
    background: var(--surface-3);
    font-size: 12.5px;
    font-weight: 550;
    max-width: 280px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .chip button {
    display: inline-flex;
    padding: 3px;
    border-radius: 999px;
    color: var(--muted);
  }
  .chip button:hover {
    color: var(--text);
    background: var(--surface-2);
  }
  .chips .add {
    width: 200px;
    height: 28px;
  }
  .check {
    display: flex;
    gap: 10px;
    align-items: center;
    font-size: 13px;
    color: var(--muted);
    cursor: pointer;
  }
  .bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    margin: 18px 12px 6px;
  }
  .sum {
    margin-left: 6px;
    color: var(--muted);
    font-size: 13px;
  }
  .grow {
    flex: 1;
  }
  .picks {
    list-style: none;
    margin: 6px 0 0;
    padding: 0;
  }
  .picks li {
    position: relative;
  }
  .rowacts {
    position: absolute;
    top: 50%;
    right: -30px;
    transform: translateY(-50%);
    display: flex;
    flex-direction: column;
    gap: 2px;
    opacity: 0;
    transition: opacity 120ms var(--ease);
  }
  .picks li:hover .rowacts,
  .rowacts:focus-within {
    opacity: 1;
  }
  .icon {
    display: inline-flex;
    padding: 4px;
    border-radius: 999px;
    color: var(--faint);
  }
  .icon:hover {
    color: var(--text);
    background: var(--surface-2);
  }
  .empty {
    padding: 36px 12px 0;
    color: var(--muted);
    max-width: 56ch;
  }
  .empty p {
    margin: 0 0 6px;
  }
  .empty .serif {
    font-size: 24px;
    color: var(--text);
  }
</style>
