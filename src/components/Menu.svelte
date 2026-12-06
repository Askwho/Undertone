<script lang="ts">
  // The pop-up menu (right-click on an episode, "More" buttons). One at a time, held in ui.menu.
  import { tick, untrack } from "svelte";
  import { ui } from "../lib/store.svelte";
  import Icon from "./Icon.svelte";

  let el = $state<HTMLDivElement>();
  let pos = $state({ x: 0, y: 0 });

  $effect(() => {
    const m = ui.menu;
    if (!m) return;
    pos = { x: m.x, y: m.y };
    // Keep it inside the window, then take the keyboard.
    tick().then(() => {
      if (!el) return;
      const r = el.getBoundingClientRect();
      pos = {
        x: Math.max(8, Math.min(m.x, innerWidth - r.width - 8)),
        y: Math.max(8, m.y + r.height > innerHeight - 8 ? m.y - r.height : m.y),
      };
      el.focus();
    });
  });

  const close = () => (ui.menu = null);

  // A menu belongs to the page it was opened on.
  $effect(() => {
    ui.view;
    ui.sheet;
    untrack(close);
  });

  function key(e: KeyboardEvent) {
    const buttons = [...(el?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? [])];
    const i = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (e.key === "ArrowDown") buttons[(i + 1) % buttons.length]?.focus();
    else if (e.key === "ArrowUp") buttons[(i - 1 + buttons.length) % buttons.length]?.focus();
    else if (e.key === "Home") buttons[0]?.focus();
    else if (e.key === "End") buttons.at(-1)?.focus();
    else if (e.key === "Escape" || e.key === "Tab") close();
    else return;
    e.preventDefault();
    e.stopPropagation();
  }
</script>

<svelte:window
  onpointerdown={(e) => ui.menu && !(e.target as HTMLElement).closest(".menu") && close()}
  onblur={close}
  onresize={close}
  onwheel={(e) => ui.menu && !(e.target as HTMLElement).closest(".menu") && close()}
/>

{#if ui.menu}
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <div class="menu" role="menu" tabindex="-1" bind:this={el} style:left="{pos.x}px" style:top="{pos.y}px" onkeydown={key} oncontextmenu={(e) => e.preventDefault()}>
    {#each ui.menu.items as item}
      {#if item === "sep"}
        <div class="sep" role="separator"></div>
      {:else}
        <button
          role="menuitem"
          class:danger={item.danger}
          disabled={item.disabled}
          onclick={() => {
            close();
            item.run();
          }}
        >
          <span class="ic">{#if item.icon}<Icon name={item.icon} size={15} />{/if}</span>
          <span class="lb">{item.label}</span>
          {#if item.hint}<span class="hint">{item.hint}</span>{/if}
        </button>
      {/if}
    {/each}
  </div>
{/if}

<style>
  .menu {
    position: fixed;
    z-index: 60;
    min-width: 210px;
    max-width: 340px;
    padding: 5px;
    border-radius: 12px;
    background: var(--surface-2);
    border: 1px solid var(--line);
    box-shadow: 0 16px 44px #000b;
    outline: none;
    animation: pop 110ms var(--ease);
    transform-origin: top left;
  }
  @keyframes pop {
    from {
      opacity: 0;
      transform: scale(0.97);
    }
  }
  button {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    height: 32px;
    padding: 0 12px 0 8px;
    border-radius: 7px;
    font-size: 13px;
    text-align: left;
    color: var(--text);
    outline: none;
  }
  button:hover,
  button:focus-visible {
    background: var(--surface-3);
  }
  button:disabled {
    opacity: 0.4;
    cursor: default;
    background: none;
  }
  .ic {
    flex: none;
    width: 18px;
    display: grid;
    place-items: center;
    color: var(--muted);
  }
  .lb {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .hint {
    color: var(--faint);
    font-size: 12px;
  }
  .danger,
  .danger .ic {
    color: var(--danger);
  }
  .sep {
    height: 1px;
    margin: 5px 8px;
    background: var(--line);
  }
</style>
