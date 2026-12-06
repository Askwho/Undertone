<script lang="ts">
  import { api } from "../lib/api";
  import { prettyKey } from "../lib/format";

  let { value, onchange }: { value: string; onchange: (v: string) => void } = $props();
  let recording = $state(false);
  let hint = $state("");

  const display = (accel: string) =>
    prettyKey(
      accel
        .split("+")
        .map((k) => k.replace(/^Key([A-Z])$/, "$1").replace(/^Digit(\d)$/, "$1").replace(/^Arrow/, ""))
        .join("+"),
    );

  async function start() {
    recording = true;
    hint = "Press the keys";
    await api.suspendHotkeys(true);
  }
  async function stop() {
    if (!recording) return;
    recording = false;
    hint = "";
    await api.suspendHotkeys(false);
  }
  function key(e: KeyboardEvent) {
    if (!recording) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.key === "Escape") return stop();
    if (["Control", "Alt", "Shift", "Meta"].includes(e.key)) return;
    if ((e.key === "Backspace" || e.key === "Delete") && !e.ctrlKey && !e.altKey) {
      onchange("");
      return stop();
    }
    const mods = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Super"].filter(Boolean) as string[];
    const isF = /^F\d{1,2}$/.test(e.code);
    if (!mods.length && !isF) {
      hint = "Add Ctrl, Alt or Shift so games don't trigger it by accident";
      return;
    }
    onchange([...mods, e.code].join("+"));
    stop();
  }
</script>

<button class="hk" class:recording onclick={() => (recording ? stop() : start())} onkeydown={key} onblur={stop}>
  {#if recording}
    <span class="rec">{hint}</span>
  {:else if value}
    {#each display(value).split(" + ") as k}<kbd>{k}</kbd>{/each}
  {:else}
    <span class="none">Not set</span>
  {/if}
</button>

<style>
  .hk {
    display: inline-flex;
    gap: 4px;
    align-items: center;
    min-width: 164px;
    height: 34px;
    padding: 0 10px;
    border-radius: var(--r-md);
    background: var(--bg-deep);
    border: 1px solid var(--line-soft);
  }
  .hk:hover {
    border-color: var(--line);
  }
  .hk.recording {
    border-color: var(--brass);
    background: var(--brass-soft);
  }
  kbd {
    font-family: var(--sans);
    font-size: 12px;
    font-weight: 650;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-bottom-width: 2px;
    border-radius: 5px;
    padding: 1px 7px;
  }
  .rec {
    color: var(--brass);
    font-size: 12.5px;
  }
  .none {
    color: var(--faint);
    font-size: 13px;
  }
</style>
