<script lang="ts">
  import { artUrl } from "../lib/api";
  import { hue, initials } from "../lib/format";
  import { ui } from "../lib/store.svelte";
  import { untrack } from "svelte";

  let {
    podcastId,
    title = "",
    size = 48,
    radius = 8,
    eager = false,
  }: { podcastId: number | null | undefined; title?: string; size?: number | string; radius?: number; eager?: boolean } = $props();

  let failed = $state(false);
  let loaded = $state(false);
  let attempt = $state(0);
  let lastId: number | null | undefined = untrack(() => podcastId);
  $effect(() => {
    if (podcastId !== lastId) {
      lastId = podcastId;
      failed = false;
      loaded = false;
    }
  });
  // Artwork can be missing before a podcast's first refresh; try again when the library updates.
  $effect(() => {
    ui.libraryTick;
    if (untrack(() => failed && attempt < 4)) {
      attempt++;
      failed = false;
    }
  });
  const h = $derived(hue(title || String(podcastId)));
  const dim = $derived(typeof size === "number" ? `${size}px` : size);
</script>

<div
  class="art"
  style:width={dim}
  style:height={dim}
  style:border-radius="{radius}px"
  style:--h={h}
  aria-hidden="true"
>
  {#if !loaded || failed}
    <span class="fallback serif" style:font-size="calc({dim} * 0.36)">{initials(title)}</span>
  {/if}
  {#if podcastId != null && !failed}
    <img
      src={artUrl(podcastId) + (attempt ? `?r=${attempt}` : "")}
      alt=""
      loading={eager ? "eager" : "lazy"}
      decoding="async"
      class:shown={loaded}
      onload={() => (loaded = true)}
      onerror={() => (failed = true)}
    />
  {/if}
</div>

<style>
  .art {
    position: relative;
    flex: none;
    overflow: hidden;
    background: linear-gradient(150deg, hsl(var(--h) 28% 30%), hsl(calc(var(--h) + 40) 30% 18%));
    box-shadow: inset 0 0 0 1px #ffffff12;
  }
  .fallback {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    color: hsl(var(--h) 40% 82%);
    font-weight: 500;
    letter-spacing: 0.02em;
  }
  img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
    opacity: 0;
    transition: opacity 180ms ease;
  }
  img.shown {
    opacity: 1;
  }
</style>
