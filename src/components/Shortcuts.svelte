<script lang="ts">
  // The keyboard reference: this window, the in-game controls, and the hotkeys that work everywhere.
  import type { Hotkeys } from "../lib/api";
  import { prettyKey } from "../lib/format";
  import { go, ui } from "../lib/store.svelte";
  import Icon from "./Icon.svelte";

  type Row = [keys: string[][], what: string];

  const here: Row[] = [
    [[["Space"]], "Play or pause"],
    [[["←"], ["→"]], "Skip back, skip forward"],
    [[["Shift", "←"], ["Shift", "→"]], "Previous or next chapter"],
    [[["Ctrl", "↑"], ["Ctrl", "↓"]], "Podcast louder or quieter"],
    [[["M"]], "Mute"],
    [[["["], ["]"]], "Slower, faster"],
    [[["N"]], "Next in Up next"],
    [[["B"]], "Switch between your audiobook and your podcast"],
    [[["/"], ["Ctrl", "F"]], "Search your podcasts and books"],
    [[["Ctrl", "1"], ["…"], ["Ctrl", "7"]], "Listen now, Up next, Inbox, New, Podcasts, Audiobooks, History"],
    [[["Q"], ["Del"]], "In the Inbox: queue the episode, or dismiss it"],
    [[["↑"], ["↓"]], "In the Inbox: previous or next episode"],
    [[["Ctrl", "Z"]], "Undo, while the message offers it"],
    [[["Ctrl", ","]], "Settings"],
    [[["Alt", "←"]], "Back (or the mouse's back button)"],
    [[["Esc"]], "Close a panel"],
    [[["?"]], "This list"],
  ];
  const panel: Row[] = [
    [[["Space"]], "Play or pause"],
    [[["←"], ["→"]], "Skip back, skip forward"],
    [[["Shift", "←"], ["Shift", "→"]], "Previous or next chapter"],
    [[["↑"], ["↓"]], "Podcast louder or quieter"],
    [[["Shift", "↑"], ["Shift", "↓"]], "Game louder or quieter"],
    [[["M"]], "Mute the podcast"],
    [[["["], ["]"]], "Slower, faster"],
    [[["T"]], "Trim silence: off, mild, medium, max"],
    [[["S"]], "Sleep timer: 15, 30, 45, 60, end of episode or chapter"],
    [[["N"]], "Next in Up next"],
    [[["B"]], "Switch between your audiobook and your podcast"],
    [[["O"]], "Open this window"],
    [[["Esc"]], "Back to the game"],
  ];
  const globalRows: { key: keyof Hotkeys; what: string }[] = [
    { key: "overlay", what: "Show or hide the in-game controls" },
    { key: "playPause", what: "Play or pause" },
    { key: "back", what: "Skip back" },
    { key: "forward", what: "Skip forward" },
    { key: "volumeUp", what: "Podcast louder" },
    { key: "volumeDown", what: "Podcast quieter" },
    { key: "gameUp", what: "Game louder while listening" },
    { key: "gameDown", what: "Game quieter while listening" },
    { key: "next", what: "Next in Up next" },
    { key: "swap", what: "Switch between audiobook and podcast" },
    { key: "speedUp", what: "Faster" },
    { key: "speedDown", what: "Slower" },
  ];

  const accel = (a: string) =>
    prettyKey(
      a
        .split("+")
        .map((k) => k.replace(/^Key([A-Z])$/, "$1").replace(/^Digit(\d)$/, "$1").replace(/^Arrow/, ""))
        .join("+"),
    ).split(" + ");

  const everywhere = $derived(
    globalRows.filter((r) => ui.settings?.hotkeys[r.key]).map((r): Row => [[accel(ui.settings!.hotkeys[r.key])], r.what]),
  );
  const close = () => (ui.keysOpen = false);
</script>

{#snippet list(rows: Row[])}
  <dl>
    {#each rows as [combos, what]}
      <dt>
        {#each combos as combo, i}
          {#if i > 0 && combo[0] !== "…" && combos[i - 1][0] !== "…"}<span class="or"></span>{/if}
          {#if combo[0] === "…"}<span class="to">to</span>{:else}<span class="combo">{#each combo as k}<kbd>{k}</kbd>{/each}</span>{/if}
        {/each}
      </dt>
      <dd>{what}</dd>
    {/each}
  </dl>
{/snippet}

{#if ui.keysOpen}
  <div class="scrim" role="presentation" onclick={close}></div>
  <div class="card" role="dialog" aria-label="Keyboard shortcuts">
    <header>
      <h2 class="serif">Keyboard</h2>
      <button class="icon-btn" onclick={close} aria-label="Close"><Icon name="x" /></button>
    </header>
    <div class="cols">
      <section>
        <h3>In this window</h3>
        {@render list(here)}
      </section>
      <section>
        <h3><i class="dot game"></i>In the in-game controls</h3>
        {@render list(panel)}
      </section>
      <section>
        <h3><i class="dot pod"></i>Everywhere, even in a game</h3>
        {#if everywhere.length}
          {@render list(everywhere)}
        {:else}
          <p class="none">No hotkeys are set.</p>
        {/if}
        <button class="btn quiet change" onclick={() => (close(), go({ name: "settings" }))}>Change these in Settings</button>
      </section>
    </div>
  </div>
{/if}

<style>
  .scrim {
    position: fixed;
    inset: 40px 0 0 0;
    background: #0a080db3;
    z-index: 50;
    animation: fade 140ms var(--ease);
  }
  .card {
    position: fixed;
    z-index: 51;
    left: 50%;
    top: calc(50% + 20px);
    transform: translate(-50%, -50%);
    width: min(1040px, calc(100vw - 48px));
    max-height: calc(100vh - 96px);
    overflow-y: auto;
    padding: 22px 28px 26px;
    border-radius: var(--r-lg);
    background: var(--surface);
    border: 1px solid var(--line);
    box-shadow: 0 24px 70px #000c;
    animation: rise 180ms var(--ease);
  }
  @keyframes rise {
    from {
      opacity: 0;
      transform: translate(-50%, calc(-50% + 8px));
    }
  }
  @keyframes fade {
    from {
      opacity: 0;
    }
  }
  header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-bottom: 14px;
  }
  h2 {
    margin: 0;
    font-size: 24px;
    font-weight: 450;
  }
  .cols {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 30px;
  }
  @media (max-width: 980px) {
    .cols {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }
  h3 {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 0 0 10px;
    padding-bottom: 8px;
    border-bottom: 1px solid var(--line-soft);
    font-size: 12.5px;
    font-weight: 650;
    color: var(--muted);
  }
  .dot {
    width: 7px;
    height: 7px;
    border-radius: 9px;
  }
  .dot.game {
    background: var(--teal);
  }
  .dot.pod {
    background: var(--brass);
  }
  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 7px 14px;
    margin: 0;
    align-items: center;
    font-size: 13px;
  }
  dt {
    display: flex;
    align-items: center;
    gap: 4px;
    white-space: nowrap;
  }
  dd {
    margin: 0;
    color: var(--muted);
    line-height: 1.3;
  }
  .combo {
    display: inline-flex;
    gap: 3px;
  }
  .or {
    width: 4px;
  }
  .to {
    color: var(--faint);
    font-size: 12px;
    padding: 0 2px;
  }
  .none {
    color: var(--faint);
    margin: 0;
    font-size: 13px;
  }
  .change {
    margin: 14px 0 0 -14px;
    height: 30px;
    font-size: 12.5px;
  }
</style>
