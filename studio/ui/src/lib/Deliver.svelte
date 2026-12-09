<script lang="ts">
  // The Deliver page: pick where the video is going, then export to MP4.
  import { onMount } from 'svelte';
  import { cancelExport, exportVideo, onExport, reveal, type ProjectView } from './api';
  import { shortTime } from './time';

  let { project }: { project: ProjectView } = $props();

  const targets = [
    { id: 'custom', name: 'Original', detail: 'Project size and frame rate' },
    { id: 'tiktok', name: 'TikTok', detail: 'Vertical, up to 1080p 60' },
    { id: 'reel', name: 'Reels', detail: 'Instagram vertical' },
    { id: 'story', name: 'Stories', detail: 'Short vertical' },
    { id: 'android', name: 'Phone', detail: 'Smaller file for sharing' },
  ];
  const qualities = [
    { id: 'fast', name: 'Small file' },
    { id: 'high', name: 'High' },
    { id: 'maximum', name: 'Best' },
  ];
  let target = $state('custom');
  let quality = $state('maximum');
  let progress = $state<number | null>(null);
  let output = $state<string | null>(null);
  let done = $state<string | null>(null);
  let error = $state<string | null>(null);

  onMount(() => onExport((e) => {
    if (e.progress !== null) progress = e.progress;
    if (e.done) { done = e.done; progress = null; }
    if (e.error) { error = e.error; progress = null; }
    if (e.cancelled) { progress = null; error = 'Export cancelled.'; }
  }));

  async function start() {
    error = null; done = null;
    try {
      output = await exportVideo(target, quality);
      if (output) progress = 0;
    } catch (e) { error = String(e); }
  }
</script>

<section class="deliver" aria-label="Deliver">
  <div class="bar"><span>Deliver</span><span>{project.width}×{project.height} · {Math.round(project.fps)} fps · {shortTime(project.duration)}</span></div>
  <div class="body">
    <h3>Where is it going?</h3>
    <div class="targets">
      {#each targets as t (t.id)}
        <button class:on={target === t.id} aria-pressed={target === t.id} onclick={() => (target = t.id)} disabled={progress !== null}>
          <strong>{t.name}</strong><span>{t.detail}</span>
        </button>
      {/each}
    </div>
    {#if target === 'custom'}
      <h3>Quality</h3>
      <div class="seg">
        {#each qualities as q (q.id)}
          <button class:on={quality === q.id} aria-pressed={quality === q.id} onclick={() => (quality = q.id)} disabled={progress !== null}>{q.name}</button>
        {/each}
      </div>
    {/if}
    {#if progress !== null}
      <div class="progress" role="progressbar" aria-valuenow={Math.round(progress * 100)} aria-valuemin="0" aria-valuemax="100">
        <div style:width="{progress * 100}%"></div>
      </div>
      <div class="row"><span>Exporting… {Math.round(progress * 100)}%</span><button class="ghost" onclick={cancelExport}>Cancel</button></div>
    {:else}
      <button class="primary" onclick={start}>Export MP4…</button>
    {/if}
    {#if done}
      <div class="done"><span>Saved {done.split(/[\\/]/).pop()}</span><button class="ghost" onclick={() => reveal(done!)}>Show in folder</button></div>
    {/if}
    {#if error}<p class="error">{error}</p>{/if}
    <p class="note">Exports use the same renderer as the viewer, so what you see is what you get.</p>
  </div>
</section>

<style>
  .deliver { width: 460px; flex: none; background: var(--panel); display: flex; flex-direction: column; min-height: 0; }
  .bar { height: 34px; flex: none; display: flex; align-items: center; justify-content: space-between; padding: 0 12px; border-bottom: 1px solid var(--hair); color: var(--muted); }
  .body { padding: 12px 14px; display: flex; flex-direction: column; gap: 12px; overflow-y: auto; }
  h3 { margin: 4px 0 0; font-size: 11px; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; color: var(--muted); }
  .targets { display: grid; grid-template-columns: 1fr 1fr; gap: 8px; }
  .targets button { display: flex; flex-direction: column; gap: 3px; align-items: flex-start; padding: 10px 12px; border-radius: 10px; border: 1px solid #2c2c31; background: #19191c; color: var(--soft); text-align: left; }
  .targets button span { font-size: 11px; color: var(--muted); }
  .targets button.on { border-color: var(--wine); background: rgba(110, 38, 61, .35); color: #fff; }
  .seg { display: flex; gap: 4px; padding: 3px; border-radius: 9px; background: #141416; align-self: flex-start; }
  .seg button { height: 28px; padding: 0 14px; border: 0; border-radius: 7px; background: transparent; color: var(--muted); }
  .seg button.on { background: var(--wine); color: #fff; }
  .primary { align-self: flex-start; height: 36px; padding: 0 18px; border: 0; border-radius: 9px; background: var(--wine); color: #fff; font-weight: 600; }
  .ghost { height: 28px; padding: 0 12px; border-radius: 7px; border: 1px solid #34343a; background: transparent; color: var(--soft); }
  .progress { height: 8px; border-radius: 4px; background: #141416; overflow: hidden; }
  .progress div { height: 100%; background: linear-gradient(90deg, var(--wine), var(--rose)); transition: width .2s; }
  .row, .done { display: flex; align-items: center; justify-content: space-between; gap: 10px; color: var(--soft); }
  .done span { color: #8fd6ac; }
  .error { margin: 0; color: var(--rose); }
  .note { margin: 0; font-size: 11px; color: var(--muted); }
</style>
