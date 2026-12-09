<script lang="ts">
  // The inspector for the selected timeline item. The Rust side describes
  // the properties (labels, sections, ranges), so this panel only draws
  // them and sends one `set` edit per change.
  import { inspect, type Edit, type Inspection, type ItemId, type ProjectView } from './api';
  import Properties from './Properties.svelte';

  let { selected, project, onedit }: { selected: ItemId | null; project: ProjectView | null; onedit: (edit: Edit) => void } = $props();

  let shown = $state<Inspection | null>(null);
  let error = $state<string | null>(null);

  // Ask again whenever the selection or the project changes.
  $effect(() => {
    const item = selected;
    void project;
    if (!item) { shown = null; return; }
    let live = true;
    inspect(item).then((result) => { if (live) { shown = result; error = null; } })
      .catch((e) => { if (live) error = String(e); });
    return () => { live = false; };
  });

</script>

<aside class="inspector" aria-label="Inspector">
  <div class="bar"><strong>Inspector</strong>{#if shown}<span class="kind">{shown.kind}</span>{/if}</div>
  {#if shown}
    <div class="body">
      <h2 title={shown.title}>{shown.title}</h2>
      <Properties {shown} onset={(property, value) => selected && onedit({ op: 'set', item: selected, key: property.key, value })} />
    </div>
  {:else}
    <p class="empty">{error ?? (selected ? 'This item has no settings here yet.' : 'Select a clip, lyric, audio track or image on the timeline to see its settings.')}</p>
  {/if}
</aside>

<style>
  .inspector { width: 320px; flex: none; background: var(--panel); display: flex; flex-direction: column; min-height: 0; }
  .bar { height: 34px; flex: none; display: flex; align-items: center; justify-content: space-between; padding: 0 12px; border-bottom: 1px solid var(--hair); color: var(--muted); }
  .bar strong { color: var(--text); font-weight: 600; }
  .kind { font-size: 11px; padding: 1px 8px; border-radius: 9px; background: var(--wine-deep); color: var(--rose); }
  .body { overflow-y: auto; padding: 4px 12px 16px; }
  h2 { margin: 10px 0 4px; font-size: 13px; font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .empty { margin: 0; padding: 20px 16px; color: var(--muted); line-height: 1.5; }
</style>
