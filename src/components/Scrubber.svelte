<script lang="ts">
  import type { Chapter } from "../lib/api";
  import { clock } from "../lib/format";

  let {
    position,
    duration,
    onseek,
    thin = false,
    chapters = [],
  }: { position: number; duration: number; onseek: (t: number) => void; thin?: boolean; chapters?: Chapter[] } = $props();

  let bar: HTMLDivElement;
  let drag = $state<number | null>(null);
  let hover = $state<number | null>(null);

  const shown = $derived(drag ?? position);
  const frac = $derived(duration > 0 ? Math.min(1, Math.max(0, shown / duration)) : 0);
  const marks = $derived(duration > 0 ? chapters.filter((c) => c.start > 1 && c.start < duration - 1) : []);
  const tipAt = $derived(drag ?? hover);
  const tipChapter = $derived.by(() => {
    if (tipAt == null || !chapters.length) return "";
    let title = "";
    for (const c of chapters) {
      if (c.start > tipAt) break;
      title = c.title;
    }
    return title;
  });

  function at(e: PointerEvent) {
    const r = bar.getBoundingClientRect();
    return Math.min(1, Math.max(0, (e.clientX - r.left) / r.width)) * duration;
  }
  function down(e: PointerEvent) {
    if (!duration) return;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    drag = at(e);
  }
  function move(e: PointerEvent) {
    if (!duration) return;
    hover = at(e);
    if (drag != null) drag = hover;
  }
  function up() {
    if (drag != null) onseek(drag);
    drag = null;
  }
  function key(e: KeyboardEvent) {
    if (e.key === "ArrowLeft") onseek(Math.max(0, position - 5));
    else if (e.key === "ArrowRight") onseek(position + 5);
    else return;
    e.preventDefault();
    e.stopPropagation();
  }
</script>

<div
  class="scrub"
  class:thin
  class:active={drag != null}
  bind:this={bar}
  role="slider"
  tabindex="0"
  aria-label="Position"
  aria-valuemin={0}
  aria-valuemax={Math.round(duration)}
  aria-valuenow={Math.round(shown)}
  aria-valuetext={clock(shown)}
  onpointerdown={down}
  onpointermove={move}
  onpointerup={up}
  onpointercancel={() => (drag = null)}
  onpointerleave={() => (hover = null)}
  onkeydown={key}
>
  <div class="rail">
    <div class="fill" style:width="{frac * 100}%"></div>
    {#each marks as m (m.start)}<i class="mark" style:left="{(m.start / duration) * 100}%"></i>{/each}
  </div>
  <div class="knob" style:left="{frac * 100}%"></div>
  {#if tipAt != null && duration > 0}
    <div class="tip num" style:left="{Math.min(92, Math.max(8, (tipAt / duration) * 100))}%">
      {clock(tipAt)}{#if tipChapter}<span class="tipc">{tipChapter}</span>{/if}
    </div>
  {/if}
</div>

<style>
  .scrub {
    flex: 1;
    min-width: 60px;
    position: relative;
    height: 18px;
    display: flex;
    align-items: center;
    cursor: pointer;
    touch-action: none;
    outline: none;
  }
  .scrub:focus-visible .rail {
    outline: 2px solid var(--brass);
    outline-offset: 4px;
  }
  .rail {
    position: relative;
    width: 100%;
    height: 4px;
    border-radius: 4px;
    background: #ffffff1a;
    overflow: hidden;
    transition: height 120ms var(--ease);
  }
  .scrub:hover .rail,
  .active .rail {
    height: 6px;
  }
  .thin .rail {
    height: 3px;
  }
  .fill {
    height: 100%;
    background: var(--brass);
    border-radius: 4px;
  }
  .mark {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 2px;
    margin-left: -1px;
    background: var(--bg-deep);
    opacity: 0.85;
  }
  .tipc {
    margin-left: 8px;
    color: var(--muted);
    font-family: var(--sans);
  }
  .knob {
    position: absolute;
    top: 50%;
    width: 12px;
    height: 12px;
    border-radius: 999px;
    background: var(--text);
    transform: translate(-50%, -50%) scale(0);
    transition: transform 120ms var(--ease);
    box-shadow: 0 1px 4px #0008;
  }
  .scrub:hover .knob,
  .active .knob,
  .scrub:focus-visible .knob {
    transform: translate(-50%, -50%) scale(1);
  }
  .tip {
    position: absolute;
    bottom: 20px;
    transform: translateX(-50%);
    padding: 2px 7px;
    border-radius: 6px;
    background: var(--surface-3);
    font-size: 11.5px;
    pointer-events: none;
    white-space: nowrap;
    max-width: 320px;
    overflow: hidden;
    text-overflow: ellipsis;
    z-index: 3;
  }
</style>
