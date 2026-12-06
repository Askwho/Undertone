<script lang="ts">
  // A book's cover: its own art where it has some, otherwise a cloth binding with the
  // title set on it, so a shelf of untagged files still looks like a shelf of books.
  import { coverUrl } from "../lib/api";
  import { hue, initials } from "../lib/format";
  import { untrack } from "svelte";

  let {
    book,
    size = "100%",
    radius = 8,
    big = false,
    eager = false,
  }: {
    book: { id: number; title: string; author?: string; hasCover: boolean };
    size?: number | string;
    radius?: number;
    big?: boolean;
    eager?: boolean;
  } = $props();

  let failed = $state(false);
  let loaded = $state(false);
  let lastId = untrack(() => book.id);
  $effect(() => {
    if (book.id !== lastId) {
      lastId = book.id;
      failed = false;
      loaded = false;
    }
  });
  const dim = $derived(typeof size === "number" ? `${size}px` : size);
  /** Too small to set a title on: initials instead. */
  const tiny = $derived(typeof size === "number" && size < 100);
  const h = $derived(hue(book.title));
  const withArt = $derived(book.hasCover && !failed);
</script>

<div class="cover" class:tiny style:width={dim} style:height={dim} style:border-radius="{radius}px" style:--h={h} aria-hidden="true">
  {#if !withArt || !loaded}
    <div class="cloth">
      {#if tiny}
        <span class="mono serif">{initials(book.title)}</span>
      {:else}
        <span class="t serif">{book.title}</span>
        {#if book.author}<span class="a">{book.author}</span>{/if}
      {/if}
    </div>
  {/if}
  {#if withArt}
    <img
      src={coverUrl(book.id, big)}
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
  .cover {
    position: relative;
    flex: none;
    overflow: hidden;
    container-type: inline-size;
    background: linear-gradient(155deg, hsl(var(--h) 30% 27%), hsl(calc(var(--h) + 28) 34% 15%));
    box-shadow: inset 0 0 0 1px #ffffff12;
  }
  .cloth {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 6cqw;
    padding: 10cqw 9cqw 10cqw 15cqw;
  }
  /* The spine: a darker band down the binding edge, with a worn highlight beside it. */
  .cloth::before {
    content: "";
    position: absolute;
    inset: 0 auto 0 0;
    width: 7cqw;
    background: linear-gradient(90deg, #0000004d, #0000001f);
    box-shadow: 1px 0 0 #ffffff14;
  }
  .tiny .cloth {
    padding: 0 0 0 7cqw;
    align-items: center;
  }
  .mono {
    font-size: 36cqw;
    font-weight: 500;
    color: hsl(var(--h) 40% 84%);
  }
  .t {
    font-size: clamp(11px, 10.5cqw, 30px);
    line-height: 1.14;
    font-weight: 500;
    letter-spacing: -0.005em;
    color: hsl(var(--h) 42% 88%);
    display: -webkit-box;
    -webkit-line-clamp: 5;
    line-clamp: 5;
    -webkit-box-orient: vertical;
    overflow: hidden;
    text-wrap: balance;
  }
  .a {
    font-size: clamp(9px, 5.6cqw, 15px);
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: hsl(var(--h) 30% 70%);
    padding-top: 5cqw;
    border-top: 1px solid hsl(var(--h) 40% 80% / 0.28);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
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
