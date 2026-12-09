<script lang="ts">
  // The File menu: project commands, recent projects and autosaved drafts.
  import { ago, autosaves, recentProjects, type Draft, type RecentProject } from './api';
  import { liquid } from './liquid';

  let { canSave, onsrt, onnew, onopen, onopenpath, onautosave, onsave, onimport, onlibrary }: {
    canSave: boolean; onsrt: (out: boolean) => void; onnew: () => void; onopen: () => void; onopenpath: (path: string) => void;
    onautosave: (path: string) => void; onsave: (saveAs: boolean) => void; onimport: () => void; onlibrary: () => void;
  } = $props();
  let open = $state(false);
  let recent = $state<RecentProject[]>([]);
  let drafts = $state<Draft[]>([]);

  async function toggle() {
    open = !open;
    if (open) [recent, drafts] = await Promise.all([recentProjects(), autosaves()]);
  }
  const run = (f: () => void) => () => { open = false; f(); };
</script>

<svelte:window onclick={(e) => { if (open && !(e.target as HTMLElement).closest('.filemenu')) open = false; }} onkeydown={(e) => { if (e.key === 'Escape') open = false; }} />

<div class="filemenu">
  <button class="ib" class:on={open} aria-expanded={open} aria-haspopup="menu" onclick={toggle}>File</button>
  {#if open}
    <div class="menu" role="menu" use:liquid={{ radius: 10, strength: 36, blur: 8 }}>
      <button role="menuitem" onclick={run(onnew)}>New project<kbd>Ctrl N</kbd></button>
      <button role="menuitem" onclick={run(onopen)}>Open…<kbd>Ctrl O</kbd></button>
      <button role="menuitem" disabled={!canSave} onclick={run(() => onsave(false))}>Save<kbd>Ctrl S</kbd></button>
      <button role="menuitem" disabled={!canSave} onclick={run(() => onsave(true))}>Save as…<kbd>Ctrl Shift S</kbd></button>
      <hr />
      <button role="menuitem" onclick={run(onimport)}>Import media…<kbd>Ctrl I</kbd></button>
      <button role="menuitem" onclick={run(onlibrary)}>Medal clips and bookmarks</button>
      <button role="menuitem" disabled={!canSave} onclick={run(() => onsrt(false))}>Import lyrics (.srt)…</button>
      <button role="menuitem" disabled={!canSave} onclick={run(() => onsrt(true))}>Save lyrics (.srt)…</button>
      {#if recent.length}
        <hr /><p>Recent projects</p>
        {#each recent.slice(0, 6) as r (r.path)}
          <button role="menuitem" title={r.path} onclick={run(() => onopenpath(r.path))}>{r.name || r.path}</button>
        {/each}
      {/if}
      {#if drafts.length}
        <hr /><p>Autosaves</p>
        {#each drafts.slice(0, 6) as d (d.path)}
          <button role="menuitem" title={d.path} onclick={run(() => onautosave(d.path))}>{d.name}<kbd>{ago(d.modified)}</kbd></button>
        {/each}
      {/if}
    </div>
  {/if}
</div>

<style>
  .filemenu { position: relative; }
  .menu { position: absolute; top: 34px; left: 0; z-index: 50; width: 280px; padding: 5px; display: flex; flex-direction: column;
    border-radius: 10px; background: rgba(40, 40, 46, .82); border: 1px solid rgba(255, 255, 255, .12);
    backdrop-filter: blur(30px) saturate(1.6); -webkit-backdrop-filter: blur(30px) saturate(1.6);
    box-shadow: 0 18px 50px rgba(0, 0, 0, .5), inset 0 1px 0 rgba(255, 255, 255, .08); animation: pop .22s var(--spring) both; transform-origin: top left; }
  @keyframes pop { from { opacity: 0; transform: scale(.96) translateY(-4px); } }
  .menu button { display: flex; align-items: center; height: 28px; padding: 0 10px; border: 0; border-radius: 6px; background: transparent; color: var(--text); text-align: left; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .menu button:hover:not(:disabled) { background: var(--wine); color: #fff; }
  .menu button:active:not(:disabled) { transform: none; }
  kbd { margin-left: auto; padding-left: 12px; font: inherit; font-size: 11px; color: var(--muted); }
  .menu button:hover kbd { color: rgba(255, 255, 255, .75); }
  hr { width: 100%; margin: 4px 0; border: 0; border-top: 1px solid rgba(255, 255, 255, .1); }
  p { margin: 4px 10px 2px; font-size: 11px; font-weight: 600; color: var(--muted); }
</style>
