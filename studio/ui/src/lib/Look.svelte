<script lang="ts">
  // The Look page: caption style and the picture's color for the whole
  // video. Each change is one undoable edit and shows in the viewer.
  import { look, type Edit, type Inspection, type ProjectView } from './api';
  import Properties from './Properties.svelte';

  let { project, onedit }: { project: ProjectView; onedit: (edit: Edit) => void } = $props();

  let shown = $state<Inspection | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    void project;
    let live = true;
    look().then((r) => { if (live) { shown = r; error = null; } }).catch((e) => { if (live) error = String(e); });
    return () => { live = false; };
  });

  const presets: { name: string; changes: [string, number | boolean | string][] }[] = [
    { name: 'Clean', changes: [['style.bold', false], ['style.uppercase', false], ['style.outline', 0], ['style.text_color', '#ffffff']] },
    { name: 'Bold pop', changes: [['style.bold', true], ['style.uppercase', true], ['style.outline', 4], ['style.outline_color', '#000000']] },
    { name: 'Wine', changes: [['style.bold', true], ['style.text_color', '#f2d6e0'], ['style.outline', 3], ['style.outline_color', '#6e263d']] },
    { name: 'Black & white', changes: [['fx.saturation', 0], ['fx.contrast', 115]] },
    { name: 'Warm', changes: [['fx.temperature', 25], ['fx.saturation', 110]] },
    { name: 'Neutral color', changes: [['fx.saturation', 100], ['fx.contrast', 100], ['fx.brightness', 0], ['fx.temperature', 0], ['fx.tint', 0], ['fx.hue', 0]] },
  ];

  function apply(changes: [string, number | boolean | string][]) {
    for (const [key, value] of changes) if (shown?.properties.some((p) => p.key === key)) onedit({ op: 'look', key, value });
  }
</script>

<section class="look" aria-label="Look">
  <div class="bar"><span>Look</span><span>Whole video</span></div>
  <div class="body">
    <h3>Quick looks</h3>
    <div class="presets">
      {#each presets as p (p.name)}<button onclick={() => apply(p.changes)}>{p.name}</button>{/each}
    </div>
    {#if shown}
      <Properties {shown} onset={(property, value) => onedit({ op: 'look', key: property.key, value })} />
    {:else if error}
      <p class="error">{error}</p>
    {/if}
  </div>
</section>

<style>
  .look { width: 400px; flex: none; background: var(--panel); display: flex; flex-direction: column; min-height: 0; }
  .bar { height: 34px; flex: none; display: flex; align-items: center; justify-content: space-between; padding: 0 12px; border-bottom: 1px solid var(--hair); color: var(--muted); }
  .body { padding: 8px 14px 16px; overflow-y: auto; display: flex; flex-direction: column; gap: 8px; }
  h3 { margin: 6px 0 0; font-size: 11px; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; color: var(--muted); }
  .presets { display: flex; flex-wrap: wrap; gap: 6px; padding-bottom: 6px; border-bottom: 1px solid var(--hair); }
  .presets button { height: 28px; padding: 0 12px; border-radius: 14px; border: 1px solid #34343a; background: #19191c; color: var(--soft); }
  .presets button:hover { border-color: var(--wine); color: #fff; }
  .error { color: var(--rose); }
</style>
