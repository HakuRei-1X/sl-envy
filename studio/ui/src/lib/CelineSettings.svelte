<script lang="ts">
  // Céline's AI settings, shared with Classic through preferences.json.
  import { onMount } from 'svelte';
  import { aiSettings, pickAiPath, setAiSettings, type AiPrefs } from './api';

  let { onclose }: { onclose: () => void } = $props();
  let prefs = $state<AiPrefs | null>(null);
  let found = $state<string | null>(null);
  let saved = $state(false);
  const providers = ['Built-in model', 'My model file (GGUF)', 'AI server (OpenAI-compatible)'];

  onMount(async () => { const s = await aiSettings(); prefs = s.prefs; found = s.found; });

  async function save() {
    if (!prefs) return;
    const s = await setAiSettings($state.snapshot(prefs));
    prefs = s.prefs; found = s.found; saved = true;
    setTimeout(() => (saved = false), 1600);
  }
  async function pick(kind: 'folder' | 'model') {
    if (!prefs) return;
    const path = await pickAiPath(kind);
    if (!path) return;
    if (kind === 'folder') prefs.ai_assistant_dir = path; else prefs.ai_model_path = path;
    await save();
  }
</script>

<div class="settings enter">
  <div class="head">
    <strong>Céline settings</strong>
    <button class="ib" onclick={onclose} aria-label="Back to chat">✕</button>
  </div>
  {#if prefs}
    <label>Model
      <select bind:value={prefs.ai_provider} onchange={save}>
        {#each providers as name, i}<option value={i}>{name}</option>{/each}
      </select>
    </label>
    {#if prefs.ai_provider !== 2}
      <div class="found" class:ok={found}>
        {#if found}<span>Local runtime found</span><code>{found}</code>
        {:else}<span>Local runtime not found</span><small>Pick the folder that holds llama-completion.exe and model.gguf, or run SL-Envy-Offline.exe once so it unpacks.</small>{/if}
      </div>
      <label>Runtime folder
        <div class="row">
          <input bind:value={prefs.ai_assistant_dir} onchange={save} placeholder="Found automatically" />
          <button onclick={() => pick('folder')}>Browse</button>
        </div>
      </label>
    {/if}
    {#if prefs.ai_provider === 1}
      <label>Model file
        <div class="row">
          <input bind:value={prefs.ai_model_path} onchange={save} placeholder="C:\Models\my-model.gguf" />
          <button onclick={() => pick('model')}>Browse</button>
        </div>
      </label>
    {/if}
    {#if prefs.ai_provider === 2}
      <label>Server URL<input bind:value={prefs.ai_url} onchange={save} placeholder="http://localhost:11434/v1" /></label>
      <label>Model name<input bind:value={prefs.ai_model} onchange={save} placeholder="llama3.1, qwen2.5…" /></label>
      <label>API key<input type="password" bind:value={prefs.ai_key} onchange={save} placeholder="Leave empty for local servers" /></label>
    {/if}
    <p class="note">{saved ? 'Saved. Classic uses these settings too.' : 'Shared with Classic.'}</p>
  {/if}
</div>

<style>
  .settings { display: flex; flex-direction: column; gap: 12px; padding: 14px; overflow-y: auto; }
  .head { display: flex; align-items: center; justify-content: space-between; }
  label { display: flex; flex-direction: column; gap: 6px; font-size: 12px; color: var(--muted, #a9a3a6); }
  select, input { height: 30px; border-radius: 8px; border: 1px solid rgba(255,255,255,.1); background: rgba(255,255,255,.05); color: inherit; padding: 0 10px; font: inherit; font-size: 13px; min-width: 0; }
  select option { background: #1b1418; }
  .row { display: flex; gap: 6px; }
  .row input { flex: 1; }
  .row button { height: 30px; padding: 0 12px; border-radius: 8px; }
  .found { border-radius: 10px; padding: 10px 12px; background: rgba(233,162,187,.08); border: 1px solid rgba(233,162,187,.25); display: flex; flex-direction: column; gap: 4px; font-size: 12px; }
  .found.ok { background: rgba(120,200,150,.08); border-color: rgba(120,200,150,.3); }
  .found span { font-weight: 600; }
  .found code { font-size: 11px; opacity: .8; word-break: break-all; }
  .found small { opacity: .8; line-height: 1.4; }
  .note { font-size: 11px; opacity: .6; margin: 0; }
</style>
