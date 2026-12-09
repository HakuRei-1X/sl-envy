<script lang="ts">
  // Classic's Preferences that matter in Studio: Whisper captions and autosave.
  // Saved in the shared preferences.json, so Classic sees the same values.
  import { onMount } from 'svelte';
  import { preferences, setPreferences, type PrefsView } from './api';

  let { onclose, topbar = $bindable('dark') }: { onclose: () => void; topbar?: string } = $props();
  let view = $state<PrefsView | null>(null);
  let saved = $state(false);
  const models: [string, string][] = [['', 'Automatic'], ['tiny', 'Tiny'], ['base', 'Base'], ['small', 'Small'], ['medium', 'Medium'], ['large-v3-turbo', 'Large v3 Turbo'], ['large-v3', 'Large v3']];
  const modes: [string, string, string][] = [['impact', 'Impact', 'Short phrases of 1–3 words'], ['word', 'Word', 'One word at a time'], ['line', 'Line', 'Full lyric lines']];

  onMount(async () => { view = await preferences(); });
  async function save() {
    if (!view) return;
    view = await setPreferences($state.snapshot(view.prefs));
    saved = true;
    setTimeout(() => (saved = false), 1400);
  }
</script>

<svelte:window onkeydown={(e) => { if (e.key === 'Escape') onclose(); }} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="scrim" onclick={onclose}>
  <div class="sheet" role="dialog" aria-modal="true" aria-label="Preferences" tabindex="-1" onclick={(e) => e.stopPropagation()}>
    <div class="head"><strong>Preferences</strong>{#if saved}<span class="ok">Saved</span>{/if}<button class="ib" onclick={onclose} aria-label="Close">✕</button></div>
    {#if view}
      <h4>Captions (Whisper)</h4>
      <div class="found" class:ok={view.speech}>{view.speech ? `Whisper found · ${view.models.join(', ') || 'no models'}` : 'Whisper not found. Put the speech folder from SL Envy beside Studio, or run SL-Envy-Offline.exe once.'}</div>
      <label>Model
        <select bind:value={view.prefs.whisper_model} onchange={save}>
          {#each models as [id, name]}<option value={id} disabled={!!id && !view.models.includes(name) && !(['medium', 'large-v3'].includes(id) && view.models.includes('Large v3 Turbo'))}>{name}</option>{/each}
        </select>
      </label>
      <label>Language <input bind:value={view.prefs.language} onchange={save} placeholder="auto, en, ja…" /></label>
      <div class="field">Caption style
        <div class="seg">
          {#each modes as [id, name, hint]}<button class:on={view.prefs.caption_mode === id} title={hint} onclick={() => { view!.prefs.caption_mode = id; save(); }}>{name}</button>{/each}
        </div>
      </div>
      {#if view.prefs.caption_mode !== 'line'}
        <label>Lead-in <span class="val">{view.prefs.lead_in.toFixed(2)} s</span>
          <input type="range" min="0" max="0.5" step="0.01" bind:value={view.prefs.lead_in} onchange={save} />
        </label>
      {/if}
      <label class="check"><input type="checkbox" bind:checked={view.prefs.word_alignment} onchange={save} /> Word-level alignment (slower, tighter timing)</label>
      <h4>Project</h4>
      <label>Autosave every <span class="val">{view.prefs.autosave_seconds} s</span>
        <input type="range" min="15" max="600" step="15" bind:value={view.prefs.autosave_seconds} onchange={save} />
      </label>
      <h4>Look</h4>
      <div class="field">Title bar
        <div class="seg">
          <button class:on={topbar !== 'light'} onclick={() => (topbar = 'dark')}>Dark</button>
          <button class:on={topbar === 'light'} onclick={() => (topbar = 'light')}>Light</button>
        </div>
      </div>
    {/if}
  </div>
</div>

<style>
  .scrim { position: fixed; inset: 0; z-index: 30; display: grid; place-items: center; background: rgba(8, 7, 10, .5); }
  .sheet { width: min(440px, calc(100vw - 40px)); max-height: 86vh; overflow-y: auto; padding: 14px 18px 18px; border-radius: 12px; display: flex; flex-direction: column; gap: 8px;
    background: #232328; border: 1px solid rgba(255, 255, 255, .12); box-shadow: 0 24px 70px rgba(0, 0, 0, .6); animation: pop .24s var(--spring) both; }
  @keyframes pop { from { opacity: 0; transform: scale(.96); } }
  .head { display: flex; align-items: center; gap: 8px; }
  .head strong { flex: 1; font-size: 15px; }
  .ok { color: #8fd6a8; font-size: 12px; }
  h4 { margin: 10px 0 0; font-size: 11px; text-transform: uppercase; letter-spacing: .06em; color: var(--muted); }
  label, .field { display: flex; flex-direction: column; gap: 5px; font-size: 12px; color: var(--soft); }
  label.check { flex-direction: row; align-items: center; gap: 8px; }
  .val { color: var(--muted); }
  select, input:not([type]) { height: 30px; padding: 0 8px; border-radius: 6px; border: 1px solid rgba(255, 255, 255, .14); background: #1a1a1e; color: var(--text); font: inherit; }
  input[type=range] { accent-color: #c4466e; }
  .found { font-size: 12px; padding: 8px 10px; border-radius: 6px; background: rgba(196, 70, 110, .12); color: #f2c4d3; }
  .found.ok { background: rgba(80, 160, 110, .14); color: #b9e8c9; }
  .seg { display: flex; gap: 2px; padding: 2px; border-radius: 8px; background: #1a1a1e; }
  .seg button { flex: 1; height: 28px; border: 0; border-radius: 6px; background: transparent; color: var(--soft); }
  .seg button.on { background: var(--wine); color: #fff; }
</style>
