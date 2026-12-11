<script lang="ts">
  import { api, type AudioApp, type FoundPc, type Hotkeys, type PeerPc, type PocketCastsInfo, type TrimLevel } from "../lib/api";
  import { engine } from "../lib/engine.svelte";
  import { bytes, span, speedLabel } from "../lib/format";
  import { checkForUpdate, go, loadKept, loadSync, notify, saveSettings, ui } from "../lib/store.svelte";
  import { getVersion } from "@tauri-apps/api/app";
  import { confirm } from "@tauri-apps/plugin-dialog";
  import { listen } from "@tauri-apps/api/event";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import HotkeyInput from "../components/HotkeyInput.svelte";
  import Icon from "../components/Icon.svelte";

  const s = $derived(ui.settings);
  let apps = $state<AudioApp[]>([]);
  let cache = $state<{ bytes: number; files: number } | null>(null);
  let newVoice = $state("");
  let stats = $state<Record<string, number> | null>(null);

  let version = $state("");
  let autostart = $state<boolean | null>(null);
  let checking = $state(false);

  $effect(() => {
    api.audioApps().then((a) => (apps = a));
    api.cacheInfo().then((c) => (cache = c));
    api.stats().then((v) => (stats = v));
    getVersion().then((v) => (version = v));
    api.getAutostart().then((v) => (autostart = v)).catch(() => {});
  });

  const REPO = "https://github.com/Askwho/Undertone";

  async function checkNow() {
    checking = true;
    await checkForUpdate(true);
    checking = false;
  }

  async function installUpdate() {
    ui.updating = { got: 0, total: null };
    const stop = await listen<{ got: number; total: number | null }>("update-progress", (e) => (ui.updating = e.payload));
    try {
      // Undertone closes and the installer takes over; it starts the new version when done.
      await api.installUpdate();
    } catch (e) {
      notify(`The update didn't install: ${e}`);
      ui.updating = null;
    }
    stop();
  }

  async function setAutostart(on: boolean) {
    try {
      await api.setAutostart(on);
      autostart = on;
    } catch (e) {
      notify(`Couldn't change that: ${e}`);
      autostart = await api.getAutostart().catch(() => !on);
    }
  }

  const listened = $derived(stats?.listened ?? 0);
  const speedSaved = $derived(Math.max(0, stats?.speedSaved ?? 0));
  const trimSaved = $derived(stats?.trimSaved ?? 0);

  const sections = [
    { id: "hotkeys", label: "Hotkeys" },
    { id: "ingame", label: "In-game controls" },
    { id: "game", label: "Game and voice chat" },
    { id: "playback", label: "Playback" },
    { id: "listening", label: "Listening" },
    { id: "pcs", label: "Other PCs" },
    { id: "pocketcasts", label: "Pocket Casts" },
    { id: "library", label: "Downloads" },
    { id: "about", label: "Undertone" },
  ];
  let here = $state("hotkeys");
  let page = $state<HTMLDivElement>();

  // The jump links follow along as the page scrolls.
  $effect(() => {
    const scroller = page?.closest(".content");
    if (!scroller || !page) return;
    const update = () => {
      const top = scroller.getBoundingClientRect().top + 90;
      let cur = sections[0].id;
      for (const sec of sections) {
        const el = page!.querySelector(`#set-${sec.id}`);
        if (el && el.getBoundingClientRect().top <= top) cur = sec.id;
      }
      // The last section can't reach the top of a tall window.
      if (scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - 4) cur = sections.at(-1)!.id;
      here = cur;
    };
    update();
    scroller.addEventListener("scroll", update, { passive: true });
    return () => scroller.removeEventListener("scroll", update);
  });

  function jump(id: string) {
    page?.querySelector(`#set-${id}`)?.scrollIntoView({ behavior: "smooth", block: "start" });
  }

  // In pairs, so each row of the two columns reads as one idea.
  const hotkeyRows: { key: keyof Hotkeys; label: string }[] = [
    { key: "overlay", label: "In-game controls" },
    { key: "playPause", label: "Play or pause" },
    { key: "back", label: "Skip back" },
    { key: "forward", label: "Skip forward" },
    { key: "volumeDown", label: "Podcast quieter" },
    { key: "volumeUp", label: "Podcast louder" },
    { key: "gameDown", label: "Game quieter" },
    { key: "gameUp", label: "Game louder" },
    { key: "speedDown", label: "Slower" },
    { key: "speedUp", label: "Faster" },
    { key: "next", label: "Next in Up next" },
    { key: "swap", label: "Book or podcast" },
  ];
  const speedChoices = [0.8, 0.9, 1, 1.1, 1.2, 1.25, 1.3, 1.4, 1.5, 1.6, 1.75, 1.8, 2, 2.25, 2.5, 2.75, 3];
  const corners = [
    ["top-left", "Top left"],
    ["top-center", "Top centre"],
    ["top-right", "Top right"],
    ["bottom-left", "Bottom left"],
    ["bottom-center", "Bottom centre"],
    ["bottom-right", "Bottom right"],
  ];

  function set<K extends keyof NonNullable<typeof ui.settings>>(k: K, v: NonNullable<typeof ui.settings>[K]) {
    if (!ui.settings) return;
    ui.settings[k] = v;
    engine.applySettings();
    saveSettings();
  }
  function setHotkey(k: keyof Hotkeys, v: string) {
    if (!ui.settings) return;
    ui.settings.hotkeys[k] = v;
    saveSettings(true);
  }
  function addVoice(e: Event) {
    e.preventDefault();
    const v = newVoice.trim().toLowerCase();
    if (!v || !ui.settings) return;
    const exe = v.endsWith(".exe") ? v : `${v}.exe`;
    if (!ui.settings.voiceApps.includes(exe)) ui.settings.voiceApps = [...ui.settings.voiceApps, exe];
    newVoice = "";
    saveSettings();
  }
  function removeVoice(exe: string) {
    if (!ui.settings) return;
    ui.settings.voiceApps = ui.settings.voiceApps.filter((v) => v !== exe);
    saveSettings();
  }
  function forgetGame(exe: string) {
    if (!ui.settings) return;
    const m = { ...ui.settings.gameMix };
    delete m[exe];
    ui.settings.gameMix = m;
    saveSettings();
  }
  const pct = (v: number, lo: number, hi: number) => `${((v - lo) / (hi - lo)) * 100}%`;

  // ---------- Pocket Casts ----------

  let pcInfo = $state<PocketCastsInfo | null>(null);
  let pcBusy = $state(false);
  $effect(() => {
    api.pcInfo().then((i) => (pcInfo = i)).catch(() => {});
    const off = listen<PocketCastsInfo>("pocketcasts-changed", (e) => (pcInfo = e.payload));
    return () => {
      off.then((f) => f());
    };
  });
  async function pcConnect() {
    pcBusy = true;
    try {
      pcInfo = await api.pcConnect();
      if (pcInfo.pairing) pcOpen(pcInfo.pairing.url);
    } catch (e) {
      notify(`Couldn't reach Pocket Casts: ${e}`);
    }
    pcBusy = false;
  }
  function pcOpen(url: string) {
    openUrl(url).catch(() => notify(`Couldn't open your browser. Go to ${url} instead.`));
  }
  async function pcDisconnect() {
    if (!(await confirm("Disconnect Pocket Casts? What's played stays as it is in both.", { title: "Undertone", kind: "warning" }))) return;
    pcInfo = await api.pcDisconnect();
  }
  async function pcSyncNow() {
    pcBusy = true;
    try {
      pcInfo = await api.pcSyncNow();
    } catch (e) {
      notify(String(e));
    }
    pcBusy = false;
  }
  const pcWhen = (t: number | null) => {
    if (!t) return "not yet";
    const mins = Math.round((Date.now() / 1000 - t) / 60);
    return mins < 1 ? "just now" : mins < 60 ? `${mins} min ago` : new Date(t * 1000).toLocaleString([], { weekday: "short", hour: "numeric", minute: "2-digit" });
  };

  // ---------- your other PCs ----------

  const sync = $derived(ui.sync);
  let found = $state<FoundPc[] | null>(null);
  let finding = $state(false);
  let pairHost = $state("");
  let pairCode = $state("");
  let copySettings = $state(true);
  let pairing = $state(false);
  let pairError = $state("");
  let codeLeft = $state(0);
  let urlField = $state("");
  let hubField = $state("");
  let addrError = $state("");

  const loadPcs = () => loadSync().catch(() => {});
  $effect(() => {
    loadPcs();
  });
  // The fields start from what is set, and follow it when it changes elsewhere.
  let lastUrl: string | null | undefined;
  let lastHub: string | null | undefined;
  $effect(() => {
    if (!sync) return;
    if (sync.url !== lastUrl) urlField = (lastUrl = sync.url) ?? "";
    if (sync.hub.url !== lastHub) hubField = (lastHub = sync.hub.url) ?? "";
  });
  // The pairing code counts down, and goes when it runs out (or is used).
  $effect(() => {
    if (!sync?.code) return;
    codeLeft = sync.codeLeft ?? 0;
    const t = window.setInterval(() => {
      codeLeft = Math.max(0, codeLeft - 1);
      if (codeLeft === 0) loadPcs();
    }, 1000);
    return () => clearInterval(t);
  });

  async function newCode() {
    ui.sync = await api.syncCode().catch((e) => (notify(String(e)), ui.sync));
  }

  async function forgetPc(id: string, name: string) {
    ui.sync = await api.forgetPc(id);
    notify(`${name} is off the list. Its audiobooks are gone from this one.`);
  }

  async function findPcs() {
    finding = true;
    pairError = "";
    try {
      found = await api.findPcs();
      if (found.length === 1 && !pairHost) pairHost = found[0].host;
    } catch (e) {
      pairError = String(e);
    }
    finding = false;
  }

  async function join(e: Event) {
    e.preventDefault();
    if (!pairHost.trim() || pairCode.replace(/\D/g, "").length !== 6) {
      pairError = "Enter the other PC's name or address, and the six-digit code it shows.";
      return;
    }
    pairing = true;
    pairError = "";
    await engine.settle();
    try {
      // On success the window reloads, with the library the PCs share.
      ui.sync = await api.pair(pairHost.trim(), pairCode.replace(/\D/g, ""), copySettings);
    } catch (err) {
      pairError = String(err);
    }
    pairing = false;
  }

  async function leave() {
    const ok = await confirm(
      "Stop keeping this PC in step with the others? It keeps its podcasts, Up next and places as they are now. Audiobooks from the other PCs go from its shelf, with any copies kept here.",
      { title: "Undertone", kind: "warning", okLabel: "Stop", cancelLabel: "Keep in step" },
    );
    if (!ok) return;
    ui.sync = await api.leave().catch((e) => (notify(String(e)), ui.sync));
  }

  async function saveAddress(which: "url" | "hub") {
    addrError = "";
    try {
      ui.sync = which === "url" ? await api.setSync(urlField.trim() || null, undefined) : await api.setSync(undefined, hubField.trim() || null);
      notify(which === "url" ? (urlField.trim() ? "Saved this PC's internet address" : "Cleared this PC's internet address") : hubField.trim() ? "The hub is set" : "No hub now");
    } catch (e) {
      addrError = String(e);
    }
  }

  async function removeKept() {
    const n = ui.kept.books.length;
    await api.unkeepAll().catch((e) => notify(String(e)));
    await loadKept();
    notify(`Removed ${n} ${n === 1 ? "copy" : "copies"} from this PC`);
  }

  /** Being off is ordinary; anything else that keeps a PC out of touch is worth saying. */
  const troubled = (p: PeerPc) => !p.connected && !!p.error && !p.error.startsWith("Not found");
  const peerLine = (p: PeerPc) => {
    if (p.connected) return p.via === "internet" ? "In step now, over the internet." : "In step now, at home.";
    const when = p.last ? `Last in step ${ago(p.last)}.` : "Not in touch yet.";
    return troubled(p) ? `${when} ${p.error}` : `${when} Off or out of reach: it catches up when it's back.`;
  };

  const ago = (secs: number | null) => {
    if (!secs) return "not yet";
    const d = Date.now() / 1000 - secs;
    if (d < 120) return "just now";
    if (d < 7200) return `${Math.round(d / 60)} minutes ago`;
    if (d < 172800) return `${Math.round(d / 3600)} hours ago`;
    return `${Math.round(d / 86400)} days ago`;
  };
</script>

{#snippet toggle(key: "toasts" | "manageGameVolume" | "liftEnabled" | "duckVoiceChat" | "levelLoudness" | "keepPlaying" | "returnToBook" | "smartRewind" | "voiceClarity" | "pauseOnDeviceChange" | "autoDownloadQueue" | "startHidden" | "checkUpdates", label: string, note?: string)}
  <label class="row">
    <span class="what">{label}{#if note}<small>{note}</small>{/if}</span>
    <input class="switch" type="checkbox" checked={s![key]} onchange={(e) => set(key, e.currentTarget.checked)} />
  </label>
{/snippet}

{#if s}
  <div class="page" bind:this={page}>
    <h1 class="serif">Settings</h1>
    <nav class="jump" aria-label="Sections">
      {#each sections as sec}
        <button class:on={here === sec.id} onclick={() => jump(sec.id)}>{sec.label}</button>
      {/each}
    </nav>

    <section id="set-hotkeys">
      <h2>Hotkeys</h2>
      <p class="lead">These work everywhere, including inside games. Click one and press new keys; Backspace clears it.</p>
      {#if ui.hotkeyErrors.length}
        <div class="warn">
          {#each ui.hotkeyErrors as e}<div>{e}</div>{/each}
        </div>
      {/if}
      <div class="rows two">
        {#each hotkeyRows as r}
          <div class="row">
            <span class="what">{r.label}</span>
            <HotkeyInput value={s.hotkeys[r.key]} onchange={(v) => setHotkey(r.key, v)} />
          </div>
        {/each}
      </div>
      <p class="note">
        Media keys on your keyboard and the Windows media flyout also control Undertone.
        <button class="link" onclick={() => (ui.keysOpen = true)}>See every keyboard shortcut</button>
      </p>
    </section>

    <section id="set-ingame">
      <h2>In-game controls</h2>
      <div class="rows">
        <div class="row">
          <span class="what">Where the controls appear<small>On whichever screen the game is on.</small></span>
          <div class="screen" role="radiogroup" aria-label="Where the controls appear">
            {#each corners as [value, label]}
              <button role="radio" aria-checked={s.overlayCorner === value} aria-label={label} title={label} class:on={s.overlayCorner === value} onclick={() => set("overlayCorner", value)}>
                <i></i>
              </button>
            {/each}
          </div>
        </div>
        {@render toggle("toasts", "Confirm hotkeys with a brief pop-up", "It never takes focus, and clicks pass through it.")}
        <div class="row">
          <span class="what">Try them</span>
          <button class="btn" onclick={() => api.overlayToggle()}><Icon name="overlay" size={15} />Show the controls</button>
        </div>
      </div>
      <p class="note">
        The controls show over games running in borderless or windowed mode. Games in exclusive fullscreen hide every
        overlay; switch the game to borderless to see them. Hotkeys work either way.
      </p>
    </section>

    <section id="set-game">
      <h2>Game and voice chat</h2>
      <div class="rows">
        {@render toggle("manageGameVolume", "Turn the game down while the podcast plays", "It goes back to full when you pause, and when Undertone quits.")}
        <div class="row">
          <span class="what">Game level while listening, for new games<small>Each game remembers its own level once you change it.</small></span>
          <div class="range">
            <input
              class="slider"
              type="range"
              min="0"
              max="1"
              step="0.05"
              value={s.defaultGameMix}
              disabled={!s.manageGameVolume}
              oninput={(e) => set("defaultGameMix", +e.currentTarget.value)}
              style:--v={pct(s.defaultGameMix, 0, 1)}
              style:--c="var(--teal)"
              aria-label="Game level while listening"
            />
            <span class="num">{Math.round(s.defaultGameMix * 100)}%</span>
          </div>
        </div>
        {@render toggle("liftEnabled", "Lift the podcast over loud moments")}
        <div class="row sub" class:off={!s.liftEnabled}>
          <span class="what">By up to</span>
          <div class="range">
            <input
              class="slider"
              type="range"
              min="1"
              max="10"
              step="0.5"
              value={s.liftMaxDb}
              disabled={!s.liftEnabled}
              oninput={(e) => set("liftMaxDb", +e.currentTarget.value)}
              style:--v={pct(s.liftMaxDb, 1, 10)}
              aria-label="Most the podcast is lifted"
            />
            <span class="num">{s.liftMaxDb} dB</span>
          </div>
        </div>
        {@render toggle("duckVoiceChat", "Duck the podcast while voice chat is talking")}
        <div class="row sub" class:off={!s.duckVoiceChat}>
          <span class="what">By</span>
          <div class="range">
            <input
              class="slider"
              type="range"
              min="4"
              max="30"
              step="1"
              value={s.duckDb}
              disabled={!s.duckVoiceChat}
              oninput={(e) => set("duckDb", +e.currentTarget.value)}
              style:--v={pct(s.duckDb, 4, 30)}
              style:--c="var(--lilac)"
              aria-label="How far the podcast is ducked"
            />
            <span class="num">{s.duckDb} dB</span>
          </div>
        </div>
        <div class="row">
          <span class="what">Which app counts as the game<small>Normally the one you last had in front that makes sound.</small></span>
          <select class="field" value={s.pinnedApp ?? ""} onchange={(e) => set("pinnedApp", e.currentTarget.value || null)}>
            <option value="">Whichever app is in front</option>
            {#each apps as a}<option value={a.exe}>{a.name} only</option>{/each}
            {#if s.pinnedApp && !apps.some((a) => a.exe === s.pinnedApp)}<option value={s.pinnedApp}>{s.pinnedApp} only</option>{/if}
          </select>
        </div>
      </div>

      <h3>Voice chat apps</h3>
      <p class="lead">When one of these makes sound, Undertone treats it as someone talking.</p>
      <div class="chips">
        {#each s.voiceApps as v}
          <span class="chip">{v}<button aria-label="Remove {v}" onclick={() => removeVoice(v)}>×</button></span>
        {/each}
        <form onsubmit={addVoice}><input class="field small" placeholder="Add an app, e.g. guilded.exe" bind:value={newVoice} /></form>
      </div>

      {#if Object.keys(s.gameMix).length}
        <h3>Remembered game levels</h3>
        <div class="chips">
          {#each Object.entries(s.gameMix) as [exe, v]}
            <span class="chip teal">{exe} at {Math.round(v * 100)}%<button aria-label="Forget {exe}" onclick={() => forgetGame(exe)}>×</button></span>
          {/each}
        </div>
      {/if}
    </section>

    <section id="set-playback">
      <h2>Playback</h2>
      <div class="rows">
        <div class="row">
          <span class="what">Skip back</span>
          <select class="field" value={String(s.skipBack)} onchange={(e) => set("skipBack", +e.currentTarget.value)}>
            {#each [5, 10, 15, 30] as n}<option value={String(n)}>{n} seconds</option>{/each}
          </select>
        </div>
        <div class="row">
          <span class="what">Skip forward</span>
          <select class="field" value={String(s.skipForward)} onchange={(e) => set("skipForward", +e.currentTarget.value)}>
            {#each [10, 15, 30, 45, 60] as n}<option value={String(n)}>{n} seconds</option>{/each}
          </select>
        </div>
        <div class="row">
          <span class="what">Speed<small>For podcasts and audiobooks you haven't set a speed for.</small></span>
          <select class="field" value={String(s.defaultSpeed)} onchange={(e) => set("defaultSpeed", +e.currentTarget.value)}>
            {#each speedChoices as n}<option value={String(n)}>{speedLabel(n)}×</option>{/each}
            {#if !speedChoices.includes(s.defaultSpeed)}<option value={String(s.defaultSpeed)}>{speedLabel(s.defaultSpeed)}×</option>{/if}
          </select>
        </div>
        <div class="row">
          <span class="what">Trim silence<small>For podcasts you haven't set a level for. Mild only shortens long pauses; Max tightens every gap.</small></span>
          <div class="seg" role="group" aria-label="Trim silence">
            {#each ["off", "mild", "medium", "max"] as lv}
              <button class:on={s.trimSilence === lv} onclick={() => set("trimSilence", lv as TrimLevel)}>{lv[0].toUpperCase() + lv.slice(1)}</button>
            {/each}
          </div>
        </div>
        {@render toggle("levelLoudness", "Play every episode at the same loudness", "Quiet shows and loud ones need the same volume setting.")}
        {@render toggle("voiceClarity", "Voice clarity", "Evens out quiet guests and loud laughs.")}
        {@render toggle("smartRewind", "Rewind a little when resuming after a break", "A few seconds after a short pause, up to 25 after a long one.")}
        {@render toggle("keepPlaying", "Keep playing when Up next runs out", "Carries on with the next unplayed episode of the same podcast, or the newest in your library.")}
        {@render toggle("returnToBook", "Go back to my audiobook when Up next runs out", "Picks the book up where you left it, once there are no more episodes to play.")}
        {@render toggle("pauseOnDeviceChange", "Pause when headphones or speakers change")}
      </div>
      <p class="note">
        Speed, trimming, and skipping intros and outros can also be set for one podcast, under Playback on its page. Each
        audiobook keeps its own speed and trimming the same way. Where your audiobooks are kept is set from
        <button class="link" onclick={() => go({ name: "books" })}>Audiobooks</button>, under Folders.
      </p>
    </section>

    <section id="set-listening">
      <h2>Listening</h2>
      {#if listened >= 60}
        <div class="stats">
          <div><strong class="num">{span(listened)}</strong><span>spent listening</span></div>
          <div><strong class="num">{span(speedSaved) || "nothing yet"}</strong><span>saved by speed</span></div>
          <div><strong class="num">{span(trimSaved) || "nothing yet"}</strong><span>saved by trimming silence</span></div>
        </div>
      {:else}
        <p class="lead">Time spent listening, and time saved by speed and silence trimming, will be counted here.</p>
      {/if}
    </section>

    <section id="set-pcs">
      <h2>Your other PCs</h2>
      {#if !sync}
        <p class="lead faint">…</p>
      {:else}
        {#if sync.movingFrom}
          <div class="warn">
            Moving over from using the library on {sync.movingFrom}: this happens by itself once both PCs run this version of Undertone.
          </div>
        {/if}
        {#if sync.on && sync.peers.length}
          <p class="lead">
            These PCs share your podcasts, Up next, and your place in every episode and audiobook. Each downloads podcasts itself, so
            it carries on when the others are off, and catches them up when they're back.
          </p>
          <div class="rows">
            {#each sync.peers as p (p.id)}
              <div class="row">
                <span class="what">
                  <span class="pcname"><i class="dot" class:on={p.connected}></i>{p.name}</span>
                  <small class:bad={troubled(p)}>
                    {peerLine(p)}
                    {p.books ? ` ${p.books.toLocaleString()} ${p.books === 1 ? "audiobook" : "audiobooks"} on it.` : ""}
                  </small>
                </span>
                <button class="btn" onclick={() => forgetPc(p.id, p.name)} title="For a PC that has gone for good">Remove</button>
              </div>
            {/each}
            <div class="row">
              <span class="what">
                {#if sync.code}
                  <span class="code num">{sync.code.slice(0, 3)} {sync.code.slice(3)}</span>
                  <small>Enter this on the new PC, in Settings under Your other PCs. It works once, for {Math.ceil(codeLeft / 60)} more {Math.ceil(codeLeft / 60) === 1 ? "minute" : "minutes"}.</small>
                {:else}
                  Add another PC<small>Shows a code to type on it. Both need to be at home for this.</small>
                {/if}
              </span>
              <button class="btn" onclick={newCode}>{sync.code ? "New code" : "Add a PC"}</button>
            </div>
            <div class="row">
              <span class="what">
                Audiobooks kept on this PC
                <small class="num">
                  {#if ui.kept.books.length}
                    {ui.kept.books.length} {ui.kept.books.length === 1 ? "audiobook" : "audiobooks"} from other PCs, {bytes(ui.kept.bytes)}.
                  {:else}
                    None. Audiobooks on another PC play from there; choose “Keep a copy on this PC” on one to play it when that PC is off.
                  {/if}
                  {#if Object.keys(ui.kept.busy).length}Copying {Object.keys(ui.kept.busy).length} now.{/if}
                </small>
              </span>
              {#if ui.kept.books.length || Object.keys(ui.kept.busy).length}
                <button class="btn" onclick={removeKept}>Remove all</button>
              {/if}
            </div>
          </div>

          <h3>Away from home</h3>
          <div class="rows">
            <div class="row addr">
              <span class="what">
                Hub
                <small class:bad={!!sync.hub.error}>
                  {#if !sync.hub.url}
                    None. PCs catch up with each other directly, when both are on.
                  {:else if sync.hub.error}
                    {sync.hub.error}
                  {:else if sync.hub.ok}
                    Holds what changed, sealed, for PCs that are off. Last in touch {ago(sync.hub.last)}.
                  {:else}
                    Not in touch yet.
                  {/if}
                </small>
              </span>
              <input class="field" placeholder="https://undertone-hub.example.workers.dev" bind:value={hubField} spellcheck="false" onkeydown={(e) => e.key === "Enter" && saveAddress("hub")} />
              <button class="btn" disabled={(hubField.trim() || null) === sync.hub.url} onclick={() => saveAddress("hub")}>Save</button>
            </div>
            <div class="row addr">
              <span class="what">
                This PC's internet address
                <small>
                  {sync.url
                    ? "The other PCs reach this one here when they aren't at home: to keep in step, and to play its audiobooks."
                    : "Optional: an address that reaches this PC from anywhere (a Cloudflare tunnel to it, for instance), so the others can play its audiobooks away from home."}
                </small>
              </span>
              <input class="field" placeholder="https://undertone.example.com" bind:value={urlField} spellcheck="false" onkeydown={(e) => e.key === "Enter" && saveAddress("url")} />
              <button class="btn" disabled={(urlField.trim() || null) === sync.url} onclick={() => saveAddress("url")}>Save</button>
            </div>
            {#if addrError}<div class="warn">{addrError}</div>{/if}
          </div>
          <p class="note">
            Records left at the hub are sealed on this PC with a key only your PCs have; the hub can't read them. Hotkeys, game levels and
            the rest of these settings belong to each PC.
            {#if sync.listenError}<br /><span class="bad">{sync.listenError}</span>{/if}
          </p>
          <div class="rows">
            <div class="row">
              <span class="what">Stop keeping this PC in step<small>It keeps its library as it is now.</small></span>
              <button class="btn" onclick={leave}>Stop</button>
            </div>
          </div>
        {:else}
          <p class="lead">
            Keep your PCs in step: the same podcasts, Up next, and your place in every episode and audiobook, whichever one you listen
            on. Each downloads podcasts itself, so none depends on another being on. Audiobooks play from the PC they're on.
          </p>
          <div class="rows">
            <div class="row">
              <span class="what">
                {#if sync.code}
                  <span class="code num">{sync.code.slice(0, 3)} {sync.code.slice(3)}</span>
                  <small>
                    Enter this on the other PC, in Settings under Your other PCs. It works once, for {Math.ceil(codeLeft / 60)} more {Math.ceil(codeLeft / 60) === 1 ? "minute" : "minutes"}.
                    {sync.addresses.length ? ` This PC's address: ${sync.addresses.join(" or ")}.` : ""}
                  </small>
                {:else}
                  Add a PC to this one<small>Shows a code to type on the other PC. Its library becomes this one's.</small>
                {/if}
              </span>
              <button class="btn" onclick={newCode}>{sync.code ? "New code" : "Add a PC"}</button>
            </div>
          </div>

          <h3>Join another PC</h3>
          <form class="pair" onsubmit={join}>
            <div class="found">
              <button type="button" class="btn" disabled={finding} onclick={findPcs}>{finding ? "Looking…" : "Find PCs"}</button>
              {#if found}
                {#each found as f}
                  <button type="button" class="chip pick" class:on={pairHost === f.host} onclick={() => (pairHost = f.host)}>{f.name} <span class="faint">{f.host}</span></button>
                {:else}
                  <span class="faint">None found. Is Undertone running there? You can also type its name or address.</span>
                {/each}
              {/if}
            </div>
            <div class="fields">
              <input class="field" placeholder="PC name or address" bind:value={pairHost} spellcheck="false" />
              <input class="field code-in num" placeholder="Code" inputmode="numeric" maxlength="7" bind:value={pairCode} />
              <button class="btn primary" disabled={pairing}>{pairing ? "Joining…" : "Join"}</button>
            </div>
            <label class="check"><input type="checkbox" bind:checked={copySettings} /> Also bring over my settings from that PC (hotkeys, speeds, game levels)</label>
            {#if pairError}<div class="warn">{pairError}</div>{/if}
          </form>
          <p class="note">
            Joining replaces this PC's podcasts, Up next and places with the other PC's. A copy of this PC's library as it is now is kept,
            beside it, in case you want it back. This PC's audiobooks stay, and the other PC can play them too.
          </p>
        {/if}
      {/if}
    </section>

    <section id="set-pocketcasts">
      <h2>Pocket Casts</h2>
      {#if !pcInfo}
        <p class="lead faint">…</p>
      {:else if pcInfo.connected}
        <p class="lead">
          What you play here shows as played in Pocket Casts, and what you play there shows as played here, for the podcasts you follow in both.
        </p>
        <div class="rows">
          <div class="row">
            <span class="what">
              <span class="pcname"><i class="dot" class:on={!pcInfo.error}></i>Connected</span>
              <small class:bad={!!pcInfo.error}>
                {#if pcInfo.error}
                  {pcInfo.error}
                {:else if pcInfo.busy}
                  {pcInfo.busy}…
                {:else}
                  Last synced {pcWhen(pcInfo.lastSync)}. {pcInfo.podcastsMatched.toLocaleString()} of the {pcInfo.podcastsThere.toLocaleString()} podcasts you follow
                  there are matched here, {pcInfo.episodesMatched.toLocaleString()} episodes.
                {/if}
              </small>
              {#if pcInfo.report}<small>The first sync: {pcInfo.report}</small>{/if}
            </span>
            <button class="btn" onclick={pcSyncNow} disabled={pcBusy || !!pcInfo.busy}>{pcInfo.busy ? "Syncing…" : "Sync now"}</button>
          </div>
          <label class="row">
            <span class="what">Keep your place in episodes in step too<small>Start on your phone, carry on here, and the other way round.</small></span>
            <input class="switch" type="checkbox" checked={pcInfo.positions} onchange={async (e) => (pcInfo = await api.pcSetPositions(e.currentTarget.checked))} />
          </label>
          <div class="row">
            <span class="what">Disconnect<small>Undertone stops syncing and forgets the sign-in.</small></span>
            <button class="btn" onclick={pcDisconnect}>Disconnect</button>
          </div>
        </div>
      {:else if pcInfo.pairing}
        <div class="rows">
          <div class="row">
            <span class="what">
              <span class="code num">{pcInfo.pairing.code}</span>
              <small>
                Approve this code in Pocket Casts at <span class="sel">{pcInfo.pairing.url.split("?")[0]}</span>: the page should have
                opened in your browser. Sign in there however you usually do. Undertone carries on by itself once it's approved.
              </small>
            </span>
            <button class="btn" onclick={() => pcOpen(pcInfo!.pairing!.url)}>Open the page</button>
            <button class="btn quiet" onclick={async () => (pcInfo = await api.pcCancel())}>Cancel</button>
          </div>
        </div>
      {:else}
        <p class="lead">
          Connect your Pocket Casts account to keep what's played the same in both: play an episode on your phone and it shows as played here,
          and the other way round.
        </p>
        {#if pcInfo.error}<div class="warn">{pcInfo.error}</div>{/if}
        <div class="rows">
          <div class="row">
            <span class="what">Pocket Casts<small>Shows a code to approve on the Pocket Casts website.</small></span>
            <button class="btn primary" onclick={pcConnect} disabled={pcBusy}>Connect</button>
          </div>
        </div>
        <p class="note">
          Pocket Casts has no public way in for other apps, so this uses the one its own apps use. It may stop working if they change it.
        </p>
      {/if}
    </section>

    <section id="set-library">
      <h2>Downloads and library</h2>
      <div class="rows">
        {@render toggle("autoDownloadQueue", "Download the next two in Up next ahead of time")}
        <div class="row">
          <span class="what">
            Space for downloaded episodes
            {#if cache}
              <small>
                {cache.files ? `${cache.files} ${cache.files === 1 ? "file" : "files"} using ${bytes(cache.bytes)} now.` : "Nothing downloaded yet."}
                When it runs out, played episodes go first.
              </small>
            {/if}
          </span>
          <select class="field" value={String(s.cacheLimitGb)} onchange={(e) => set("cacheLimitGb", +e.currentTarget.value)}>
            {#each [1, 2, 4, 8, 16, 32] as n}<option value={String(n)}>{n} GB</option>{/each}
          </select>
        </div>
        <div class="row">
          <span class="what">Check for new episodes every</span>
          <select class="field" value={String(s.refreshHours)} onchange={(e) => set("refreshHours", +e.currentTarget.value)}>
            {#each [0.5, 1, 2, 4, 8, 24] as n}<option value={String(n)}>{n < 1 ? "30 minutes" : n === 1 ? "hour" : `${n} hours`}</option>{/each}
          </select>
        </div>
        {@render toggle("startHidden", "Start in the tray, without opening this window")}
      </div>
    </section>

    <section id="set-about">
      <h2>Undertone</h2>
      <div class="rows">
        <div class="row">
          <span class="what">
            {#if ui.updating}
              Downloading Undertone {ui.update?.version ?? ""}
              <small class="num">
                {ui.updating.total ? `${Math.round((ui.updating.got / ui.updating.total) * 100)}%. ` : ""}Undertone will close, update itself and start again.
              </small>
            {:else if ui.update}
              Undertone {ui.update.version} is ready to install
              <small>You have {version}. Installing closes Undertone for a moment; your place is kept.</small>
            {:else}
              Version {version}
            {/if}
          </span>
          {#if ui.update}
            <button class="btn primary" disabled={!!ui.updating} onclick={installUpdate}>Install and restart</button>
          {:else}
            <button class="btn" disabled={checking} onclick={checkNow}>{checking ? "Checking…" : "Check for updates"}</button>
          {/if}
        </div>
        {#if ui.update?.notes}
          <p class="notes">{ui.update.notes.replace(/\*\*|`/g, "").replace(/^#+\s*/gm, "")}</p>
        {/if}
        {@render toggle("checkUpdates", "Look for updates by itself", "Undertone tells you here when there is a new version; it never installs one without asking.")}
        {#if autostart !== null}
          <label class="row">
            <span class="what">Start Undertone when Windows starts<small>In the tray, ready for the hotkeys.</small></span>
            <input class="switch" type="checkbox" checked={autostart} onchange={(e) => setAutostart(e.currentTarget.checked)} />
          </label>
        {/if}
      </div>
      <p class="note">
        <button class="link" onclick={() => openUrl(REPO)}>Undertone on GitHub</button>: what's new, and where to
        <button class="link" onclick={() => openUrl(`${REPO}/issues`)}>report a problem</button>.
      </p>
    </section>

    <section class="last">
      <button class="btn" onclick={() => api.quit()}>Quit Undertone</button>
      <p class="note">Closing the window keeps Undertone playing in the tray. Quit stops it and puts every game's volume back.</p>
    </section>
  </div>
{/if}

<style>
  .page {
    padding: 28px 36px 80px;
    max-width: 860px;
  }
  h1 {
    font-size: 34px;
    font-weight: 450;
    margin: 0 0 12px;
    letter-spacing: -0.01em;
  }
  .jump {
    position: sticky;
    top: 0;
    z-index: 3;
    display: flex;
    flex-wrap: wrap;
    gap: 2px;
    margin: 0 -10px;
    padding: 8px 0;
    background: linear-gradient(var(--bg) 82%, transparent);
  }
  .jump button {
    height: 28px;
    padding: 0 10px;
    border-radius: 999px;
    font-size: 12.5px;
    font-weight: 600;
    color: var(--faint);
    white-space: nowrap;
  }
  .jump button:hover {
    color: var(--text);
  }
  .jump button.on {
    color: var(--text);
    background: var(--surface-2);
  }
  section {
    padding: 22px 0 26px;
    border-bottom: 1px solid var(--line-soft);
    scroll-margin-top: 44px;
  }
  section.last {
    border: 0;
  }
  h2 {
    font-size: 16px;
    font-weight: 650;
    margin: 0 0 8px;
  }
  h3 {
    font-size: 13.5px;
    font-weight: 650;
    margin: 24px 0 4px;
  }
  .lead,
  .note {
    color: var(--muted);
    margin: 0 0 12px;
    max-width: 66ch;
  }
  .note {
    margin: 14px 0 0;
    font-size: 13px;
    color: var(--faint);
  }
  .link {
    color: var(--brass);
    text-decoration: underline;
    text-decoration-color: #e0b66c66;
    text-underline-offset: 3px;
  }
  .warn {
    color: var(--danger);
    background: #ec8f8614;
    border-radius: var(--r-md);
    padding: 10px 14px;
    margin-bottom: 14px;
    font-size: 13px;
  }
  .rows {
    display: flex;
    flex-direction: column;
  }
  .rows.two {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    column-gap: 36px;
  }
  @media (max-width: 1000px) {
    .rows.two {
      grid-template-columns: 1fr;
    }
  }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 24px;
    min-height: 46px;
    padding: 6px 0;
    border-top: 1px solid #ffffff08;
  }
  .rows > .row:first-child,
  .rows.two > .row:nth-child(2) {
    border-top-color: transparent;
  }
  label.row {
    cursor: pointer;
  }
  .notes {
    margin: 0 0 10px;
    padding: 10px 14px;
    max-height: 180px;
    overflow-y: auto;
    white-space: pre-wrap;
    font-size: 12.5px;
    color: var(--muted);
    background: var(--surface);
    border-radius: var(--r-md);
  }
  .row.sub {
    min-height: 34px;
    margin-top: -8px;
    padding: 0 0 8px 18px;
    border-top: 0;
  }
  .row.sub .what {
    color: var(--muted);
    font-size: 13px;
  }
  .row.off {
    opacity: 0.5;
  }
  .what {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }
  .what small {
    color: var(--faint);
    font-size: 12.5px;
    line-height: 1.4;
    max-width: 52ch;
  }
  .row > :global(:last-child) {
    flex: none;
  }
  select.field {
    width: 230px;
    padding-right: 8px;
  }
  .range {
    display: flex;
    gap: 12px;
    align-items: center;
  }
  .range input {
    width: 170px;
  }
  .range .num {
    width: 48px;
    text-align: right;
    color: var(--muted);
    font-size: 13px;
  }
  /* A little screen with six places the controls can sit. */
  .screen {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    grid-template-rows: repeat(2, 1fr);
    width: 132px;
    height: 76px;
    padding: 4px;
    border-radius: 8px;
    background: var(--bg-deep);
    border: 1px solid var(--line);
  }
  .screen button {
    display: flex;
    padding: 3px;
    border-radius: 4px;
  }
  .screen button:nth-child(-n + 3) {
    align-items: flex-start;
  }
  .screen button:nth-child(n + 4) {
    align-items: flex-end;
  }
  .screen button:nth-child(3n + 1) {
    justify-content: flex-start;
  }
  .screen button:nth-child(3n + 2) {
    justify-content: center;
  }
  .screen button:nth-child(3n) {
    justify-content: flex-end;
  }
  .screen i {
    width: 22px;
    height: 12px;
    border-radius: 3px;
    background: var(--surface-3);
    transition: background 120ms var(--ease);
  }
  .screen button:hover i {
    background: var(--faint);
  }
  .screen button.on i {
    background: var(--brass);
  }
  .stats {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
  }
  .stats div {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 180px;
    padding: 14px 18px;
    border-radius: var(--r-lg);
    background: var(--surface);
  }
  .stats strong {
    font-size: 20px;
    font-weight: 650;
    color: var(--brass);
  }
  .stats span {
    font-size: 12.5px;
    color: var(--muted);
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
  }
  .chip {
    display: inline-flex;
    gap: 6px;
    align-items: center;
    height: 28px;
    padding: 0 6px 0 11px;
    border-radius: 999px;
    background: var(--lilac-soft);
    color: var(--lilac);
    font-size: 12.5px;
  }
  .chip.teal {
    background: var(--teal-soft);
    color: var(--teal);
  }
  .chip button {
    width: 18px;
    height: 18px;
    border-radius: 99px;
    line-height: 1;
    opacity: 0.7;
  }
  .chip button:hover {
    opacity: 1;
    background: #ffffff14;
  }
  .code {
    font-size: 26px;
    font-weight: 650;
    letter-spacing: 0.08em;
    color: var(--brass);
  }
  .bad {
    color: var(--danger) !important;
  }
  .pcname {
    display: inline-flex;
    align-items: center;
    gap: 8px;
  }
  .dot {
    width: 7px;
    height: 7px;
    border-radius: 99px;
    background: var(--muted);
    opacity: 0.6;
  }
  .dot.on {
    background: var(--teal);
    opacity: 1;
  }
  .row.addr .field {
    width: 300px;
    flex: none;
  }
  .pair {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .found {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
  }
  .fields {
    display: flex;
    gap: 8px;
  }
  .fields .field {
    width: 240px;
  }
  .fields .code-in {
    width: 100px;
  }
  .check {
    display: flex;
    gap: 8px;
    align-items: center;
    font-size: 13px;
    color: var(--muted);
    cursor: pointer;
  }
  .chip.pick {
    background: var(--surface-2);
    color: var(--text);
    padding: 0 11px;
    cursor: pointer;
  }
  .chip.pick.on {
    background: var(--teal-soft);
    color: var(--teal);
  }
  .faint {
    color: var(--faint);
    font-size: 12.5px;
  }
  .small {
    height: 28px;
    font-size: 12.5px;
    width: 230px;
  }
  .sel {
    user-select: text;
    color: var(--text);
  }
</style>
