<script lang="ts" module>
  export interface MenuItem { label: string; keys?: string; enabled?: boolean; run?: () => void; separator?: boolean }
</script>

<script lang="ts">
  // A right-click menu in the same glass as the rest of the app.
  import { liquid } from './liquid';
  let { x, y, items, onclose }: { x: number; y: number; items: MenuItem[]; onclose: () => void } = $props();
  let box = $state<HTMLElement>();
  let left = $state(0), top = $state(0);
  $effect(() => {
    const w = box?.offsetWidth ?? 220, h = box?.offsetHeight ?? 200;
    left = Math.max(6, Math.min(x, window.innerWidth - w - 6));
    top = Math.max(6, Math.min(y, window.innerHeight - h - 6));
  });
  const choose = (item: MenuItem) => { if (item.enabled === false || !item.run) return; onclose(); item.run(); };
</script>

<svelte:window onpointerdown={(e) => { if (!(e.target as HTMLElement).closest('.ctx')) onclose(); }} onkeydown={(e) => { if (e.key === 'Escape') onclose(); }} onblur={onclose} onresize={onclose} />

<div class="ctx" role="menu" tabindex="-1" bind:this={box} style:left="{left}px" style:top="{top}px" oncontextmenu={(e) => e.preventDefault()} use:liquid={{ radius: 10, strength: 30, blur: 8 }}>
  {#each items as item, i (i)}
    {#if item.separator}<hr />{:else}
      <button role="menuitem" disabled={item.enabled === false} onclick={() => choose(item)}>{item.label}{#if item.keys}<kbd>{item.keys}</kbd>{/if}</button>
    {/if}
  {/each}
</div>

<style>
  .ctx { position: fixed; z-index: 60; min-width: 220px; padding: 5px; display: flex; flex-direction: column;
    border-radius: 10px; background: rgba(40, 40, 46, .9); border: 1px solid rgba(255, 255, 255, .12);
    backdrop-filter: blur(30px) saturate(1.6); -webkit-backdrop-filter: blur(30px) saturate(1.6);
    box-shadow: 0 18px 50px rgba(0, 0, 0, .55), inset 0 1px 0 rgba(255, 255, 255, .08); animation: pop .16s var(--spring) both; transform-origin: top left; }
  @keyframes pop { from { opacity: 0; transform: scale(.96); } }
  button { display: flex; align-items: center; height: 28px; padding: 0 10px; border: 0; border-radius: 6px; background: transparent; color: var(--text); text-align: left; white-space: nowrap; }
  button:hover:not(:disabled) { background: var(--wine); color: #fff; }
  button:disabled { color: var(--muted); opacity: .6; }
  button:active:not(:disabled) { transform: none; }
  kbd { margin-left: auto; padding-left: 18px; font: inherit; font-size: 11px; color: var(--muted); }
  button:hover kbd { color: rgba(255, 255, 255, .75); }
  hr { width: 100%; margin: 4px 0; border: 0; border-top: 1px solid rgba(255, 255, 255, .1); }
</style>
