<script lang="ts">
  // Classic's timeline tools: track switches, join, close gaps, bars, beats
  // and captions, in one menu above the timeline.
  import type { Edit, ProjectView } from './api';
  import { liquid } from './liquid';

  let { project, playhead, busy, onedit, onbeats, oncaptions, onprefs }: {
    project: ProjectView | null; playhead: number; busy: string;
    onedit: (edit: Edit) => void; onbeats: () => void; oncaptions: () => void; onprefs: () => void;
  } = $props();
  let open = $state(false);
  const tracks = $derived(project?.tracks ?? {});
  const run = (f: () => void) => () => { open = false; f(); };
  const tool = (name: string, value?: unknown) => run(() => onedit({ op: 'tool', name, at: playhead, value }));
  const flags: [string, string][] = [
    ['show_video', 'Show video'], ['mute_video', 'Mute video'], ['show_audio', 'Show audio'], ['mute_audio', 'Mute audio'],
    ['show_lyrics', 'Show captions'], ['lock_lyrics', 'Lock captions'], ['show_images', 'Show images'],
    ['show_adjustments', 'Show adjustments'], ['mix_game_audio', 'Mix game audio under the song'],
  ];
</script>

<svelte:window onclick={(e) => { if (open && !(e.target as HTMLElement).closest('.toolsmenu')) open = false; }} onkeydown={(e) => { if (e.key === 'Escape') open = false; }} />

<div class="toolsmenu">
  <button class="ib" class:on={open} aria-expanded={open} aria-haspopup="menu" disabled={!project} onclick={() => (open = !open)}>Tools{busy ? ' …' : ''}</button>
  {#if open && project}
    <div class="menu" role="menu" use:liquid={{ radius: 10, strength: 36, blur: 8 }}>
      <p>Clips</p>
      <button role="menuitem" onclick={tool('join')}>Join with the next clip<kbd>at playhead</kbd></button>
      <button role="menuitem" onclick={tool('close_gaps')}>Close gaps</button>
      <button role="menuitem" onclick={tool('bars')}>Add cinematic bars<kbd>at playhead</kbd></button>
      <hr /><p>Beats</p>
      <button role="menuitem" disabled={!!busy} onclick={run(onbeats)}>Detect beats in the song</button>
      <button role="menuitem" disabled={!project.beats.length} onclick={tool('cut_beats', 1)}>Cut on every beat<kbd>from playhead</kbd></button>
      <button role="menuitem" disabled={!project.beats.length} onclick={tool('cut_beats', 2)}>Cut on every 2nd beat</button>
      <button role="menuitem" disabled={!project.beats.length} onclick={tool('cut_beats', 4)}>Cut on every 4th beat</button>
      <button role="menuitem" disabled={!project.beats.length} onclick={tool('snap_cuts')}>Snap cuts to beats</button>
      <hr /><p>Captions</p>
      <button role="menuitem" disabled={!!busy} onclick={run(oncaptions)}>Generate captions with Whisper</button>
      <button role="menuitem" onclick={run(onprefs)}>Caption and app preferences…</button>
      <hr /><p>Tracks</p>
      {#each flags as [key, label] (key)}
        <button role="menuitemcheckbox" aria-checked={!!tracks[key]} onclick={() => onedit({ op: 'tool', name: key, value: !tracks[key] })}>
          <span class="check">{tracks[key] ? '✓' : ''}</span>{label}
        </button>
      {/each}
    </div>
  {/if}
</div>

<style>
  .toolsmenu { position: relative; }
  .menu { position: absolute; bottom: 34px; left: 0; z-index: 50; width: 290px; max-height: min(560px, 70vh); overflow-y: auto; padding: 5px; display: flex; flex-direction: column;
    border-radius: 10px; background: rgba(40, 40, 46, .86); border: 1px solid rgba(255, 255, 255, .12);
    backdrop-filter: blur(30px) saturate(1.6); -webkit-backdrop-filter: blur(30px) saturate(1.6);
    box-shadow: 0 18px 50px rgba(0, 0, 0, .5), inset 0 1px 0 rgba(255, 255, 255, .08); animation: pop .22s var(--spring) both; transform-origin: bottom left; }
  @keyframes pop { from { opacity: 0; transform: scale(.96) translateY(4px); } }
  .menu button { display: flex; align-items: center; flex: none; height: 28px; padding: 0 10px; border: 0; border-radius: 6px; background: transparent; color: var(--text); text-align: left; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .menu button:hover:not(:disabled) { background: var(--wine); color: #fff; }
  .menu button:disabled { color: var(--muted); }
  .menu button:active:not(:disabled) { transform: none; }
  .check { width: 18px; flex: none; color: #e9a2bb; }
  .menu button:hover .check { color: #fff; }
  kbd { margin-left: auto; padding-left: 12px; font: inherit; font-size: 11px; color: var(--muted); }
  .menu button:hover kbd { color: rgba(255, 255, 255, .75); }
  hr { width: 100%; margin: 4px 0; border: 0; border-top: 1px solid rgba(255, 255, 255, .1); }
  p { margin: 4px 10px 2px; font-size: 11px; font-weight: 600; color: var(--muted); }
</style>
