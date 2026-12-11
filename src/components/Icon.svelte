<script lang="ts">
  let { name, size = 18, label = "" }: { name: string; size?: number; label?: string | number } = $props();

  const paths: Record<string, string> = {
    play: "M8 5.6v12.8a1 1 0 0 0 1.5.86l10.4-6.4a1 1 0 0 0 0-1.72L9.5 4.74A1 1 0 0 0 8 5.6Z",
    pause: "M7 5h3.2v14H7zM13.8 5H17v14h-3.2z",
    next: "M6 5.6v12.8a.9.9 0 0 0 1.4.75l9-6.4a.9.9 0 0 0 0-1.5l-9-6.4A.9.9 0 0 0 6 5.6ZM17.5 5h2v14h-2z",
    listen: "M4 13a8 8 0 0 1 16 0M4 13v4a2 2 0 0 0 2 2h1v-6H4m16 0v4a2 2 0 0 1-2 2h-1v-6h3",
    queue: "M4 6h12M4 11h12M4 16h7M16 14v6m-3-3h6",
    shuffle: "M3 7h3.5c4.5 0 6.5 10 11 10H21m0 0-2.5-2.5M21 17l-2.5 2.5M3 17h3.5c1.6 0 2.8-1.3 3.9-3M13.6 10c1.1-1.7 2.3-3 3.9-3H21m0 0-2.5-2.5M21 7l-2.5 2.5",
    latest: "M12 7v5l3 2M21 12a9 9 0 1 1-9-9 9 9 0 0 1 9 9Z",
    grid: "M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z",
    history: "M3 12a9 9 0 1 0 3-6.7L3 8m0-5v5h5m4-1v5l3 2",
    plus: "M12 5v14M5 12h14",
    check: "M5 12.5l4.5 4.5L19 7.5",
    download: "M12 4v11m-4.5-4.5L12 15l4.5-4.5M5 19h14",
    downloaded: "M5 12.5l4.5 4.5L19 7.5M5 21h14",
    trash: "M5 7h14M10 7V5h4v2M7 7l1 12h8l1-12",
    search: "M11 18a7 7 0 1 1 0-14 7 7 0 0 1 0 14Zm5-2 4 4",
    settings:
      "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6Zm7.4-3a7.4 7.4 0 0 0-.1-1.2l2-1.6-2-3.4-2.4.9a7.5 7.5 0 0 0-2-1.2L14.5 3h-5l-.4 2.5a7.5 7.5 0 0 0-2 1.2l-2.4-.9-2 3.4 2 1.6a7.4 7.4 0 0 0 0 2.4l-2 1.6 2 3.4 2.4-.9a7.5 7.5 0 0 0 2 1.2l.4 2.5h5l.4-2.5a7.5 7.5 0 0 0 2-1.2l2.4.9 2-3.4-2-1.6c.1-.4.1-.8.1-1.2Z",
    x: "M6 6l12 12M18 6 6 18",
    back: "M15 5l-7 7 7 7",
    refresh: "M20 11a8 8 0 0 0-14.6-4.5L4 8m0-5v5h5m-5 5a8 8 0 0 0 14.6 4.5L20 16m0 5v-5h-5",
    more: "M5 12h.01M12 12h.01M19 12h.01",
    minimize: "M6 12h12",
    maximize: "M6.5 6.5h11v11h-11z",
    close: "M6.5 6.5l11 11m0-11-11 11",
    mix: "M7 4v6m0 4v6M17 4v2m0 4v10M4 12h6M14 8h6",
    link: "M14 5h5v5m0-5-8 8M10 5H6a1 1 0 0 0-1 1v12a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-4",
    game: "M7 9v4M5 11h4M15 10h.01M17.5 12.5h.01M8 6h8a5 5 0 0 1 4.9 6l-.8 4a2.5 2.5 0 0 1-4.3 1.2L14 15h-4l-1.8 2.2A2.5 2.5 0 0 1 3.9 16l-.8-4A5 5 0 0 1 8 6Z",
    mic: "M12 15a3 3 0 0 0 3-3V6a3 3 0 0 0-6 0v6a3 3 0 0 0 3 3Zm-6-3a6 6 0 0 0 12 0M12 18v3",
    volume: "M4 9.5v5h3.5L12 18.5v-13L7.5 9.5H4Zm11 .2a3.2 3.2 0 0 1 0 4.6m2.5-7a6.5 6.5 0 0 1 0 9.4",
    mute: "M4 9.5v5h3.5L12 18.5v-13L7.5 9.5H4Zm12 .5 4 4m0-4-4 4",
    up: "M12 19V5m-6 6 6-6 6 6",
    undo: "M9 14 4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 0 11H11",
    overlay: "M3 5h18v14H3zM13 8h5v4h-5z",
    file: "M14 3H6v18h12V7l-4-4Zm0 0v4h4",
    moon: "M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5Z",
    speed: "M12 14l4.5-4.5M4.6 17.5a8.5 8.5 0 1 1 14.8 0",
    trim: "M3 12h6m-2.5-2.5L9 12l-2.5 2.5M21 12h-6m2.5-2.5L15 12l2.5 2.5M12 5v14",
    list: "M9 6h11M9 12h11M9 18h11M4.5 6h.01M4.5 12h.01M4.5 18h.01",
    sliders: "M4 7h9m5 0h2M4 17h2m5 0h9M15.5 4.5v5M8.5 14.5v5",
    down: "M12 5v14m-6-6 6 6 6-6",
    inbox: "M4 13.5 6.6 6h10.8L20 13.5V18a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1v-4.5Zm0 0h4.6a3.4 3.4 0 0 0 6.8 0H20",
    dismiss: "M5 5l14 14M19 5 5 19",
    grip: "M9 6h.01M15 6h.01M9 12h.01M15 12h.01M9 18h.01M15 18h.01",
    restore: "M8.5 8.5v-2h9v9h-2M6.5 8.5h9v9h-9z",
    keyboard: "M3 7h18v10H3zM7 10.5h.01M10.3 10.5h.01M13.7 10.5h.01M17 10.5h.01M8 14h8",
    chapterBack: "M11.5 6.5 6 12l5.5 5.5M18 6.5 12.5 12l5.5 5.5",
    chapterForward: "M12.5 6.5 18 12l-5.5 5.5M6 6.5 11.5 12 6 17.5",
    copy: "M9 9h10v11H9zM5 15V4h10",
    book: "M12 6.5C10.5 5 8.5 4.5 4 4.5v13c4.5 0 6.5.5 8 2 1.5-1.5 3.5-2 8-2v-13c-4.5 0-6.5.5-8 2Zm0 0v13",
    bookmark: "M7 4h10v16l-5-4-5 4Z",
    folder: "M3.5 7A1.5 1.5 0 0 1 5 5.5h4l2 2.5h8a1.5 1.5 0 0 1 1.5 1.5v8A1.5 1.5 0 0 1 19 19H5a1.5 1.5 0 0 1-1.5-1.5Z",
    swap: "M7 4 3.5 7.5 7 11M3.5 7.5H17M17 13l3.5 3.5L17 20m3.5-3.5H7",
    hide: "M4 4l16 16M10 6.3A9 9 0 0 1 12 6c5 0 8.5 4.2 9.5 6a14 14 0 0 1-2.8 3.4M6.5 7.8C4.5 9.1 3.1 10.9 2.5 12c1 1.8 4.5 6 9.5 6a9 9 0 0 0 3.6-.8M10 10a3 3 0 0 0 4 4",
    show: "M2.5 12C3.5 10.2 7 6 12 6s8.5 4.2 9.5 6c-1 1.8-4.5 6-9.5 6s-8.5-4.2-9.5-6Zm9.5 3a3 3 0 1 0 0-6 3 3 0 0 0 0 6Z",
  };
  const filled = new Set(["play", "pause", "next"]);
</script>

{#if name === "skipBack" || name === "skipForward"}
  <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true">
    <g fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
      {#if name === "skipBack"}
        <path d="M4.5 12a7.5 7.5 0 1 0 2.2-5.3L4.5 9M4.5 4.5V9H9" />
      {:else}
        <path d="M19.5 12a7.5 7.5 0 1 1-2.2-5.3L19.5 9m0-4.5V9H15" />
      {/if}
    </g>
    <text x="12" y="15.6" text-anchor="middle" font-size="7.6" font-weight="700" fill="currentColor" font-family="Figtree Variable, sans-serif">{label}</text>
  </svg>
{:else}
  <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true">
    {#if filled.has(name)}
      <path d={paths[name]} fill="currentColor" />
    {:else}
      <path d={paths[name] ?? ""} fill="none" stroke="currentColor" stroke-width={name === "more" || name === "grip" ? 3 : 1.7} stroke-linecap="round" stroke-linejoin="round" />
    {/if}
  </svg>
{/if}
