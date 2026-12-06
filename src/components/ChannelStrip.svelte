<script lang="ts">
  let {
    label,
    value,
    color = "var(--brass)",
    meterDb = null,
    badge = "",
    badgeColor = "",
    height = 128,
    disabled = false,
    onchange,
  }: {
    label: string;
    value: number;
    color?: string;
    meterDb?: number | null;
    badge?: string;
    badgeColor?: string;
    height?: number;
    disabled?: boolean;
    onchange: (v: number) => void;
  } = $props();

  let track: HTMLDivElement;
  let dragging = $state(false);

  const meter = $derived(meterDb == null ? null : Math.max(0, Math.min(1, (meterDb + 60) / 60)));

  function fromEvent(e: PointerEvent) {
    const r = track.getBoundingClientRect();
    const v = 1 - (e.clientY - r.top) / r.height;
    onchange(Math.round(Math.max(0, Math.min(1, v)) * 100) / 100);
  }
  function down(e: PointerEvent) {
    if (disabled) return;
    dragging = true;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    fromEvent(e);
  }
  function move(e: PointerEvent) {
    if (dragging) fromEvent(e);
  }
  function up() {
    dragging = false;
  }
  function key(e: KeyboardEvent) {
    if (disabled) return;
    const step = e.shiftKey ? 0.1 : 0.05;
    if (e.key === "ArrowUp" || e.key === "ArrowRight") onchange(Math.min(1, Math.round((value + step) * 100) / 100));
    else if (e.key === "ArrowDown" || e.key === "ArrowLeft") onchange(Math.max(0, Math.round((value - step) * 100) / 100));
    else return;
    e.preventDefault();
    e.stopPropagation();
  }
  function wheel(e: WheelEvent) {
    if (disabled) return;
    e.preventDefault();
    onchange(Math.max(0, Math.min(1, Math.round((value - Math.sign(e.deltaY) * 0.05) * 100) / 100)));
  }
</script>

<div class="strip" class:disabled style:--c={color}>
  <div class="value num">{Math.round(value * 100)}</div>
  <div class="body" style:height="{height}px">
    <div
      class="track"
      bind:this={track}
      role="slider"
      tabindex={disabled ? -1 : 0}
      aria-label="{label} volume"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(value * 100)}
      aria-disabled={disabled}
      onpointerdown={down}
      onpointermove={move}
      onpointerup={up}
      onpointercancel={up}
      onkeydown={key}
      onwheel={wheel}
    >
      <div class="rail"></div>
      <div class="fill" style:height="{value * 100}%"></div>
      {#each [0.25, 0.5, 0.75] as t}
        <div class="tick" style:bottom="{t * 100}%"></div>
      {/each}
      <div class="thumb" class:dragging style:bottom="{value * 100}%"></div>
    </div>
    {#if meter != null}
      <div class="meter" aria-hidden="true">
        <div class="level" style:height="{meter * 100}%"></div>
      </div>
    {/if}
  </div>
  <div class="label">{label}</div>
  <div class="badge num" style:color={badgeColor || "var(--faint)"}>{badge || " "}</div>
</div>

<style>
  .strip {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    width: 58px;
  }
  .strip.disabled {
    opacity: 0.45;
  }
  .value {
    font-size: 12px;
    font-weight: 650;
    color: var(--c);
  }
  .body {
    display: flex;
    gap: 7px;
    align-items: stretch;
  }
  .track {
    position: relative;
    width: 28px;
    cursor: ns-resize;
    touch-action: none;
    outline: none;
    border-radius: 6px;
  }
  .track:focus-visible {
    outline: 2px solid var(--c);
    outline-offset: 3px;
  }
  .disabled .track {
    cursor: default;
  }
  .rail {
    position: absolute;
    left: 50%;
    top: 0;
    bottom: 0;
    width: 4px;
    transform: translateX(-50%);
    border-radius: 4px;
    background: #ffffff14;
  }
  .fill {
    position: absolute;
    left: 50%;
    bottom: 0;
    width: 4px;
    transform: translateX(-50%);
    border-radius: 4px;
    background: var(--c);
    transition: height 90ms linear;
  }
  .tick {
    position: absolute;
    left: 4px;
    right: 4px;
    height: 1px;
    background: #ffffff1c;
  }
  .thumb {
    position: absolute;
    left: 50%;
    width: 26px;
    height: 12px;
    transform: translate(-50%, 50%);
    border-radius: 4px;
    background: #2f2a39;
    border: 1.5px solid var(--c);
    box-shadow: 0 2px 6px #0007, inset 0 -3px 0 #0000002e;
    transition: bottom 90ms linear;
  }
  .thumb::after {
    content: "";
    position: absolute;
    left: 5px;
    right: 5px;
    top: 50%;
    height: 1.5px;
    margin-top: -0.75px;
    background: var(--c);
    border-radius: 2px;
  }
  .thumb.dragging,
  .track:hover .thumb {
    background: #3a3446;
  }
  .meter {
    width: 5px;
    border-radius: 3px;
    background: #ffffff0d;
    position: relative;
    overflow: hidden;
  }
  .level {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    background: linear-gradient(to top, var(--c) 0%, var(--c) 70%, #f3e2b8 100%);
    opacity: 0.85;
    transition: height 100ms linear;
  }
  .label {
    font-size: 12px;
    font-weight: 600;
    color: var(--text);
    max-width: 72px;
    text-align: center;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .badge {
    font-size: 11px;
    margin-top: -4px;
    white-space: nowrap;
  }
</style>
