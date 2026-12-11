<script lang="ts">
  import { clearQueue } from "../lib/actions";
  import { api } from "../lib/api";
  import { engine, player } from "../lib/engine.svelte";
  import { span } from "../lib/format";
  import { notify, podcastById, ui } from "../lib/store.svelte";
  import EpisodeRow from "../components/EpisodeRow.svelte";
  import Icon from "../components/Icon.svelte";

  /** The speed an episode will play at: its podcast's own, or the usual one. */
  const speedOf = (podcastId: number) => podcastById(podcastId)?.speed ?? ui.settings?.defaultSpeed ?? 1;
  /** How long Up next will take to hear, at the speed each podcast plays at. */
  const total = $derived(ui.queue.reduce((t, e) => t + Math.max(0, (e.duration ?? 0) - e.position) / speedOf(e.podcastId), 0));
  const sped = $derived(ui.queue.some((e) => speedOf(e.podcastId) !== 1));
  /** The episode in the player: what Up next follows on from. */
  const current = $derived(player.book ? null : player.episode);

  /** Up next when the PC whose library this is is out of reach: the episodes kept here, the one playing among them. */
  const amongThem = $derived(current != null && ui.queue.some((e) => e.id === current.id));

  /**
   * Plays the first episode waiting, as the library has Up next now (another PC may
   * have changed it a moment ago). What it interrupts carries on after it.
   */
  function playTop() {
    const now = current?.id;
    engine.playFound(async () => (await api.queue()).find((e) => e.id !== now));
  }

  /** Puts Up next in a random order, once. Undo puts it back. */
  async function shuffleQueue() {
    const was = ui.queue.map((e) => e.id);
    if (was.length < 2) return;
    const ids = [...was];
    for (let i = ids.length - 1; i > 0; i--) {
      const j = Math.floor(Math.random() * (i + 1));
      [ids[i], ids[j]] = [ids[j], ids[i]];
    }
    ui.queue = await api.queueSet(ids);
    notify("Shuffled Up next", {
      label: "Undo",
      run: async () => {
        // The old order, for what is still there; anything added since goes at the end.
        const now = ui.queue.map((e) => e.id);
        ui.queue = await api.queueSet([...was.filter((id) => now.includes(id)), ...now.filter((id) => !was.includes(id))]);
      },
    });
  }

  async function move(id: number, delta: number) {
    const ids = ui.queue.map((e) => e.id);
    const i = ids.indexOf(id);
    const j = i + delta;
    if (j < 0 || j >= ids.length) return;
    [ids[i], ids[j]] = [ids[j], ids[i]];
    ui.queue = await api.queueSet(ids);
    // Keep the keyboard on the episode that moved.
    requestAnimationFrame(() => list?.querySelector<HTMLElement>(`[data-ep="${id}"]`)?.focus());
  }

  // ---------- dragging ----------
  //
  // Done with the pointer directly rather than the browser's drag and drop, which
  // Windows webviews hand to the system (and the row then never moves). The episode
  // follows the pointer and the others slide out of its way.

  let list = $state<HTMLOListElement>();
  /** The drag under way: which row, where it would land, and how far it has travelled. */
  let drag = $state<{ from: number; to: number; dy: number; h: number } | null>(null);
  /** Rows snap to their new places without animating, for the frame after a drop. */
  let settling = $state(false);

  let armed: { index: number; y: number; grip: boolean } | null = null;
  let tops: number[] = [];
  let heights: number[] = [];
  let grab = 0;
  let lastY = 0;
  let raf = 0;
  let swallowClick = false;

  function down(e: PointerEvent, index: number) {
    if (e.button !== 0 || drag) return;
    const t = e.target as HTMLElement;
    const grip = !!t.closest(".grip");
    if (!grip && t.closest("button, a, input")) return;
    armed = { index, y: e.clientY, grip };
    lastY = e.clientY;
    window.addEventListener("pointermove", moved);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("keydown", escape, true);
    if (grip) e.preventDefault();
  }

  function begin(y: number) {
    if (!armed || !list) return;
    const items = [...list.children] as HTMLElement[];
    const base = list.getBoundingClientRect().top;
    tops = items.map((el) => el.getBoundingClientRect().top - base);
    heights = items.map((el) => el.offsetHeight);
    const from = armed.index;
    grab = y - base - tops[from];
    drag = { from, to: from, dy: 0, h: heights[from] };
    raf = requestAnimationFrame(edgeScroll);
  }

  function place(y: number) {
    if (!drag || !list) return;
    const { from, h } = drag;
    const end = tops[tops.length - 1] + heights[heights.length - 1];
    const top = Math.max(0, Math.min(end - h, y - list.getBoundingClientRect().top - grab));
    const centre = top + h / 2;
    // It lands after every other row whose middle it has passed.
    let to = 0;
    for (let i = 0; i < tops.length; i++) if (i !== from && tops[i] + heights[i] / 2 < centre) to++;
    drag = { from, to, dy: top - tops[from], h };
  }

  function moved(e: PointerEvent) {
    lastY = e.clientY;
    if (!drag) {
      // A press on the handle drags at once; anywhere else on the row, after a little
      // travel, so a click still opens the notes.
      if (!armed || (!armed.grip && Math.abs(e.clientY - armed.y) < 6)) return;
      begin(armed.y);
    }
    place(e.clientY);
  }

  /** Scrolls the page while the pointer is held near its top or bottom edge. */
  function edgeScroll() {
    if (!drag || !list) return;
    const scroller = list.closest(".content");
    if (scroller) {
      const r = scroller.getBoundingClientRect();
      const reach = 56;
      const over = lastY < r.top + reach ? lastY - (r.top + reach) : lastY > r.bottom - reach ? lastY - (r.bottom - reach) : 0;
      if (over) {
        scroller.scrollTop += Math.max(-18, Math.min(18, over / 3));
        place(lastY);
      }
    }
    raf = requestAnimationFrame(edgeScroll);
  }

  function release() {
    window.removeEventListener("pointermove", moved);
    window.removeEventListener("pointerup", up);
    window.removeEventListener("pointercancel", cancel);
    window.removeEventListener("keydown", escape, true);
    cancelAnimationFrame(raf);
    armed = null;
  }

  function settle() {
    settling = true;
    drag = null;
    // The click that ends a drag must not open the episode's notes.
    swallowClick = true;
    setTimeout(() => (swallowClick = false), 0);
    requestAnimationFrame(() => requestAnimationFrame(() => (settling = false)));
  }

  function up() {
    const d = drag;
    release();
    if (!d) return;
    if (d.to !== d.from) {
      const next = [...ui.queue];
      const [ep] = next.splice(d.from, 1);
      next.splice(d.to, 0, ep);
      // Show it where it was dropped straight away; the saved order follows.
      ui.queue = next;
      api.queueSet(next.map((e) => e.id)).then((q) => (ui.queue = q));
    }
    settle();
  }

  function cancel() {
    release();
    if (drag) settle();
  }

  function escape(e: KeyboardEvent) {
    if (e.key !== "Escape") return;
    e.preventDefault();
    e.stopPropagation();
    cancel();
  }

  /** How far a row is shifted while a drag is under way. */
  function shift(i: number): number {
    if (!drag) return 0;
    const { from, to, dy, h } = drag;
    if (i === from) return dy;
    if (from < to && i > from && i <= to) return -h;
    if (to < from && i >= to && i < from) return h;
    return 0;
  }
</script>

<div class="page">
  <header>
    <div>
      <h1 class="serif">Up next</h1>
      {#if ui.queue.length}
        <p>{ui.queue.length} {ui.queue.length === 1 ? "episode" : "episodes"}, about {span(total) || "no time"} of listening{sped ? " at the speeds you play them" : ""}. Drag to reorder, or press Alt and an arrow key.</p>
      {/if}
    </div>
    {#if ui.queue.length}
      <div class="acts">
        <button class="btn primary" onclick={playTop}><Icon name="play" size={14} />Play from the top</button>
        {#if ui.queue.length > 1}<button class="btn" onclick={shuffleQueue} title="Put Up next in a random order"><Icon name="shuffle" size={15} />Shuffle</button>{/if}
        <button class="btn quiet" onclick={clearQueue}>Clear</button>
      </div>
    {/if}
  </header>
  {#if current && !current.played && !amongThem}
    <section class="now">
      <h2>Playing now</h2>
      <EpisodeRow ep={current} />
    </section>
    {#if ui.queue.length}<h2>Then</h2>{/if}
  {/if}
  {#if ui.queue.length}
    <ol bind:this={list} class:sorting={drag != null} class:settling>
      {#each ui.queue as ep, i (ep.id)}
        <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
        <li
          class:lifted={drag?.from === i}
          style:transform={drag ? `translateY(${shift(i)}px)` : undefined}
          onpointerdown={(e) => down(e, i)}
          onclickcapture={(e) => {
            if (!swallowClick) return;
            e.stopPropagation();
            e.preventDefault();
          }}
          onkeydown={(e) => {
            if (!e.altKey || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
            e.preventDefault();
            move(ep.id, e.key === "ArrowUp" ? -1 : 1);
          }}
        >
          <span class="grip" aria-hidden="true" title="Drag to reorder"><Icon name="grip" size={16} /></span>
          <div class="row"><EpisodeRow {ep} inQueue /></div>
        </li>
      {/each}
    </ol>
  {:else}
    <p class="empty">
      Nothing queued. Episodes you add play one after another, so a long session doesn't need you to tab out. Right-click an
      episode anywhere and choose Add to Up next.
    </p>
  {/if}
</div>

<style>
  .page {
    padding: 28px 36px 60px;
    max-width: 1000px;
  }
  header {
    display: flex;
    justify-content: space-between;
    align-items: flex-end;
    margin-bottom: 18px;
    padding-left: 12px;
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
  .acts {
    display: flex;
    gap: 8px;
  }
  h2 {
    font-size: 15px;
    font-weight: 650;
    margin: 0 0 8px 12px;
    color: var(--text);
  }
  /* In line with the rows below, which make room for a drag handle. */
  .now {
    margin: 0 0 22px 20px;
  }
  .now h2 {
    margin-left: -8px;
  }
  ol {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  li {
    display: flex;
    align-items: center;
    border-radius: var(--r-md);
    position: relative;
  }
  /* While sorting, the rows that make way glide; the one in hand follows the pointer exactly. */
  .sorting li {
    transition: transform 170ms var(--ease);
  }
  .sorting li.lifted {
    transition: none;
    z-index: 2;
    background: var(--surface-2);
    box-shadow: 0 14px 34px #000a, 0 0 0 1px var(--line);
  }
  .sorting,
  .sorting :global(*) {
    cursor: grabbing !important;
  }
  /* Nothing reacts to the pointer passing over it mid-drag. */
  .sorting li :global(*) {
    pointer-events: none;
  }
  .settling li {
    transition: none;
  }
  .grip {
    flex: none;
    display: grid;
    place-items: center;
    width: 24px;
    height: 44px;
    margin-right: -4px;
    color: var(--faint);
    cursor: grab;
    touch-action: none;
    border-radius: 6px;
  }
  li:hover .grip {
    color: var(--muted);
  }
  .row {
    flex: 1;
    min-width: 0;
  }
  .empty {
    color: var(--faint);
    max-width: 60ch;
    padding-left: 12px;
  }
</style>
