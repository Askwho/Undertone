<script lang="ts">
  import { open, save } from "@tauri-apps/plugin-dialog";
  import { api, type DirectoryResult } from "../lib/api";
  import { go, notify, ui } from "../lib/store.svelte";
  import Icon from "../components/Icon.svelte";

  let term = $state("");
  let results = $state<DirectoryResult[]>([]);
  let busy = $state(false);
  let error = $state("");
  let adding = $state<string | null>(null);

  const isUrl = $derived(/^https?:\/\//i.test(term.trim()));

  async function submit(e: Event) {
    e.preventDefault();
    error = "";
    if (!term.trim()) return;
    if (isUrl) return add(term.trim());
    busy = true;
    try {
      results = await api.searchDirectory(term.trim());
      if (!results.length) error = "No podcasts found. Try different words, or paste the feed address.";
    } catch (e) {
      error = String(e);
    }
    busy = false;
  }

  async function add(url: string) {
    adding = url;
    error = "";
    try {
      const p = await api.subscribe(url);
      ui.podcasts = await api.listPodcasts();
      notify(`Subscribed to ${p.title}`);
      go({ name: "podcast", id: p.id });
    } catch (e) {
      error = String(e);
    }
    adding = null;
  }

  async function importOpml() {
    const path = await open({ multiple: false, filters: [{ name: "Podcast subscriptions", extensions: ["opml", "xml"] }] });
    if (!path) return;
    try {
      const n = await api.importOpml(path as string);
      notify(n ? `Added ${n} podcasts. Fetching their episodes now.` : "Those podcasts are already in your library.");
    } catch (e) {
      error = String(e);
    }
  }

  async function exportOpml() {
    const path = await save({ defaultPath: "Undertone subscriptions.opml", filters: [{ name: "OPML", extensions: ["opml"] }] });
    if (!path) return;
    await api.exportOpml(path);
    notify("Saved your subscriptions");
  }
</script>

<div class="page">
  <h1 class="serif">Add a podcast</h1>
  <form onsubmit={submit}>
    <input class="field big" placeholder="Search by name, or paste a feed address" bind:value={term} />
    <button class="btn primary" disabled={busy || !!adding}>{isUrl ? "Subscribe" : busy ? "Searching…" : "Search"}</button>
  </form>
  {#if error}<p class="error">{error}</p>{/if}

  {#if results.length}
    <ul class="results">
      {#each results as r (r.feedUrl)}
        <li>
          {#if r.artwork}<img src={r.artwork} alt="" loading="lazy" />{:else}<div class="noart"></div>{/if}
          <div class="t">
            <strong>{r.title}</strong>
            <small>{r.author}</small>
          </div>
          {#if r.subscribed || ui.podcasts.some((p) => p.feedUrl === r.feedUrl)}
            <span class="have"><Icon name="check" size={15} />Following</span>
          {:else}
            <button class="btn" disabled={!!adding} onclick={() => add(r.feedUrl)}>{adding === r.feedUrl ? "Adding…" : "Subscribe"}</button>
          {/if}
        </li>
      {/each}
    </ul>
    <p class="credit">Search results come from the Apple Podcasts directory.</p>
  {/if}

  <section class="files">
    <h2>Move subscriptions between apps</h2>
    <p>Most podcast apps can export your subscriptions as an OPML file. Import one here, or save Undertone's list to take elsewhere.</p>
    <div class="row">
      <button class="btn" onclick={importOpml}><Icon name="file" size={15} />Import OPML</button>
      <button class="btn quiet" onclick={exportOpml}>Export OPML</button>
    </div>
  </section>
</div>

<style>
  .page {
    padding: 28px 36px 60px;
    max-width: 820px;
  }
  h1 {
    font-size: 34px;
    font-weight: 450;
    margin: 0 0 18px;
    letter-spacing: -0.01em;
  }
  form {
    display: flex;
    gap: 10px;
  }
  .big {
    flex: 1;
    height: 42px;
    font-size: 15px;
  }
  form .btn {
    height: 42px;
    padding: 0 20px;
  }
  .error {
    color: var(--danger);
  }
  .results {
    list-style: none;
    padding: 0;
    margin: 18px 0 0;
  }
  li {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 9px 10px;
    border-radius: var(--r-md);
  }
  li:hover {
    background: var(--surface);
  }
  li img,
  .noart {
    width: 52px;
    height: 52px;
    border-radius: 8px;
    object-fit: cover;
    background: var(--surface-2);
    flex: none;
  }
  .t {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .t strong {
    font-weight: 600;
  }
  .t small {
    color: var(--faint);
  }
  .have {
    display: flex;
    gap: 6px;
    align-items: center;
    color: var(--teal);
    font-size: 13px;
    font-weight: 600;
    padding-right: 8px;
  }
  .credit {
    color: var(--faint);
    font-size: 12px;
    margin: 10px;
  }
  .files {
    margin-top: 48px;
    padding-top: 24px;
    border-top: 1px solid var(--line-soft);
  }
  .files h2 {
    font-size: 15px;
    font-weight: 650;
    margin: 0 0 6px;
  }
  .files p {
    color: var(--muted);
    margin: 0 0 14px;
    max-width: 60ch;
  }
  .row {
    display: flex;
    gap: 8px;
  }
</style>
