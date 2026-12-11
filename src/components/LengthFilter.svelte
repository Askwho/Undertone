<script lang="ts">
  // Cuts an episode list to a length. One choice, shared by the Inbox, New episodes and
  // each podcast's page, so "only long ones tonight" holds wherever you look.
  import { lengthOf, lengths, openMenuBelow, setLength, ui } from "../lib/store.svelte";
  import Icon from "./Icon.svelte";

  const cur = $derived(lengthOf(ui.length));
  const on = $derived(cur.key !== "any");

  function open(e: MouseEvent) {
    openMenuBelow(
      e,
      lengths.flatMap((l, i) => [
        ...(i === 1 || i === 4 ? (["sep"] as const) : []),
        { label: l.label, icon: l.key === cur.key ? "check" : undefined, run: () => setLength(l.key) },
      ]),
    );
  }
</script>

<button class="btn len" class:on onclick={open} title="Show only episodes of a certain length" aria-label="Length: {cur.label}">
  <Icon name="latest" size={14} />{cur.short}
  {#if on}
    <span
      class="clear"
      role="button"
      tabindex="-1"
      title="Any length"
      onclick={(e) => {
        e.stopPropagation();
        setLength("any");
      }}
      onkeydown={() => {}}><Icon name="x" size={12} /></span
    >
  {/if}
</button>

<style>
  .len.on {
    color: var(--brass);
    background: var(--brass-soft);
    border-color: #e0b66c55;
  }
  .clear {
    display: inline-flex;
    margin: 0 -4px 0 2px;
    padding: 2px;
    border-radius: 999px;
    opacity: 0.75;
  }
  .clear:hover {
    opacity: 1;
    background: #e0b66c33;
  }
</style>
