<script lang="ts">
  import { api } from "../lib/api";
  import { engine, player } from "../lib/engine.svelte";
  import { saveSettings, ui } from "../lib/store.svelte";
  import ChannelStrip from "./ChannelStrip.svelte";

  let { compact = false }: { compact?: boolean } = $props();

  const game = $derived(ui.mix.game);
  const s = $derived(ui.settings);
  let localMix = $state<number | null>(null);
  let mixTimer: number | undefined;

  function setGame(v: number) {
    localMix = v;
    clearTimeout(mixTimer);
    api.setGameMix(v);
    mixTimer = window.setTimeout(() => (localMix = null), 600);
  }

  const podBadge = $derived(
    player.duckDb < 0 ? `${player.duckDb} dB` : player.liftDb > 0 ? `+${player.liftDb} dB` : "",
  );
  const podBadgeColor = $derived(player.duckDb < 0 ? "var(--lilac)" : "var(--brass)");

  function toggle(key: "liftEnabled" | "duckVoiceChat" | "voiceClarity" | "manageGameVolume") {
    if (!ui.settings) return;
    ui.settings[key] = !ui.settings[key];
    engine.applySettings();
    saveSettings(true);
  }
</script>

<div class="mix" class:compact>
  <div class="strips">
    <ChannelStrip
      label="Podcast"
      value={player.volume}
      color="var(--brass)"
      badge={podBadge}
      badgeColor={podBadgeColor}
      onchange={(v) => engine.setVolume(v)}
    />
    <ChannelStrip
      label={game ? game.name : "Game"}
      value={localMix ?? game?.mix ?? s?.defaultGameMix ?? 0.8}
      color="var(--teal)"
      meterDb={game ? game.levelDb : null}
      badge={game && s?.manageGameVolume ? "while playing" : ""}
      disabled={!game || !s?.manageGameVolume}
      onchange={setGame}
    />
  </div>
  <div class="side">
    <p class="status">
      {#if game}
        Following <strong>{game.name}</strong>.
        {#if s?.manageGameVolume}
          It plays at {Math.round((localMix ?? game.mix) * 100)}% of its volume while the podcast plays, and goes back to full when you pause.
        {:else}
          Its volume is left alone.
        {/if}
      {:else}
        Start a game (or any app with sound) and focus it, and Undertone will follow it here.
      {/if}
    </p>
    {#if ui.mix.voiceActive && s?.duckVoiceChat}
      <p class="voice"><span class="dot"></span>{ui.mix.voiceApp ?? "Voice chat"} is talking, so the podcast is lowered.</p>
    {/if}
    {#if s}
      <div class="toggles">
        <label><input class="switch" type="checkbox" checked={s.manageGameVolume} onchange={() => toggle("manageGameVolume")} /> Turn the game down while listening</label>
        <label><input class="switch" type="checkbox" checked={s.liftEnabled} onchange={() => toggle("liftEnabled")} /> Lift the podcast over loud moments</label>
        <label><input class="switch" type="checkbox" checked={s.duckVoiceChat} onchange={() => toggle("duckVoiceChat")} /> Duck under voice chat</label>
        <label><input class="switch" type="checkbox" checked={s.voiceClarity} onchange={() => toggle("voiceClarity")} /> Voice clarity</label>
      </div>
    {/if}
  </div>
</div>

<style>
  .mix {
    display: flex;
    gap: 22px;
    padding: 18px 20px 16px;
  }
  .strips {
    display: flex;
    gap: 10px;
    padding: 10px 8px 6px;
    border-radius: 12px;
    background: var(--bg-deep);
    box-shadow: inset 0 0 0 1px var(--line-soft);
  }
  .side {
    width: 290px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .status {
    margin: 0;
    color: var(--muted);
    font-size: 13px;
    line-height: 1.5;
  }
  .status strong {
    color: var(--teal);
    font-weight: 600;
  }
  .voice {
    margin: 0;
    font-size: 12.5px;
    color: var(--lilac);
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .dot {
    width: 7px;
    height: 7px;
    border-radius: 9px;
    background: var(--lilac);
    box-shadow: 0 0 0 4px var(--lilac-soft);
  }
  .toggles {
    display: flex;
    flex-direction: column;
    gap: 9px;
    margin-top: auto;
    font-size: 13px;
  }
  .toggles label {
    display: flex;
    gap: 9px;
    align-items: center;
    cursor: pointer;
  }
</style>
