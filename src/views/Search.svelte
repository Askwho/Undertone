<script lang="ts">
  import { api, type Book, type Episode, type Podcast } from "../lib/api";
  import { go } from "../lib/store.svelte";
  import Artwork from "../components/Artwork.svelte";
  import BookCover from "../components/BookCover.svelte";
  import EpisodeRow from "../components/EpisodeRow.svelte";

  let { q }: { q: string } = $props();
  let pods = $state<Podcast[]>([]);
  let eps = $state<Episode[]>([]);
  let books = $state<Book[]>([]);
  let loaded = $state(false);

  $effect(() => {
    const term = q;
    loaded = false;
    if (!term.trim()) {
      pods = [];
      eps = [];
      books = [];
      return;
    }
    const t = setTimeout(async () => {
      const r = await api.search(term);
      if (term !== q) return;
      pods = r.podcasts;
      eps = r.episodes;
      books = r.books;
      loaded = true;
    }, 140);
    return () => clearTimeout(t);
  });
</script>

<div class="page">
  <h1 class="serif">Results for “{q}”</h1>
  {#if pods.length}
    <section>
      <h2>Podcasts</h2>
      <div class="pods">
        {#each pods as p (p.id)}
          <button class="pod" onclick={() => go({ name: "podcast", id: p.id })}>
            <Artwork podcastId={p.id} title={p.title} size={52} radius={8} />
            <span><strong>{p.title}</strong><small>{p.author}</small></span>
          </button>
        {/each}
      </div>
    </section>
  {/if}
  {#if books.length}
    <section>
      <h2>Audiobooks</h2>
      <div class="pods">
        {#each books as b (b.id)}
          <button class="pod" onclick={() => go({ name: "book", id: b.id })}>
            <BookCover book={b} size={52} radius={8} />
            <span><strong>{b.title}</strong><small>{[b.author, b.series, b.edition].filter(Boolean).join(" · ")}</small></span>
          </button>
        {/each}
      </div>
    </section>
  {/if}
  {#if eps.length}
    <section>
      <h2>Episodes</h2>
      {#each eps as ep (ep.id)}<EpisodeRow {ep} />{/each}
    </section>
  {/if}
  {#if loaded && !pods.length && !eps.length && !books.length}
    <p class="empty">
      Nothing in your library matches. To find a new podcast, <button class="link" onclick={() => go({ name: "add" })}>search the directory</button>.
    </p>
  {/if}
</div>

<style>
  .page {
    padding: 28px 36px 60px;
    max-width: 1000px;
  }
  h1 {
    font-size: 28px;
    font-weight: 450;
    margin: 0 0 18px 12px;
  }
  h2 {
    font-size: 14px;
    font-weight: 650;
    margin: 0 0 8px 12px;
  }
  section {
    margin-bottom: 26px;
  }
  .pods {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
    gap: 4px;
  }
  .pod {
    display: flex;
    gap: 12px;
    align-items: center;
    padding: 8px 12px;
    border-radius: var(--r-md);
    text-align: left;
    min-width: 0;
  }
  .pod:hover {
    background: var(--surface);
  }
  .pod span {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .pod strong,
  .pod small {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .pod strong {
    font-weight: 600;
  }
  .pod small {
    color: var(--faint);
    font-size: 12px;
  }
  .empty {
    color: var(--faint);
    padding-left: 12px;
  }
  .link {
    color: var(--brass);
    text-decoration: underline;
  }
</style>
