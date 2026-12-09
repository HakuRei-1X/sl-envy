<script lang="ts">
  import Splash from './lib/Splash.svelte';
  import Library from './lib/Library.svelte';
  import FileMenu from './lib/FileMenu.svelte';
  import { thumbUrl, popOutCeline, emitAll, listenAll, onDropFiles, importSrt, exportSrt, importPaths, openAutosave, recentProjects, autosaves as listAutosaves, ago, type RecentProject, type Draft } from './lib/api';
  let splash = $state(true);
  // Title bar colour: light (default) stands out from the dark panels; dark is the old look.
  let topbar = $state(localStorage.getItem('topbar2') ?? 'dark');
  $effect(() => localStorage.setItem('topbar2', topbar));
  import { onMount } from 'svelte';
  import { windowAction, edit as applyEdit, importMedia, newProject, onFrame, onNotice, onStopped, openProject, pause as pausePlayback, play as startPlayback, save as saveProject, startupProject, type Edit, type ItemId, type ProjectView, type Update } from './lib/api';
  import Viewer from './lib/Viewer.svelte';
  import Timeline from './lib/Timeline.svelte';
  import Celine from './lib/Celine.svelte';
  import Inspector from './lib/Inspector.svelte';
  import Lyrics from './lib/Lyrics.svelte';
  import Deliver from './lib/Deliver.svelte';
  import Look from './lib/Look.svelte';
  import Palette, { type Action } from './lib/Palette.svelte';
  import ToolsMenu from './lib/ToolsMenu.svelte';
  import ContextMenu, { type MenuItem } from './lib/ContextMenu.svelte';
  import Preferences from './lib/Preferences.svelte';
  import { detectBeats, generateCaptions, cancelCaptions, toggleFullscreen } from './lib/api';
  import { timecode } from './lib/time';

  let current = $state<Update | null>(null);
  const project = $derived<ProjectView | null>(current?.project ?? null);
  let playhead = $state(0);
  let selected = $state<ItemId | null>(null);
  let tool = $state<'select' | 'blade'>('select');
  let snap = $state(true);
  let snapBeats = $state(false);
  let playing = $state(false);
  let viewerSize = $state({ w: 0, h: 0 });

  // Fast playback (the WebView decodes the clips itself) unless the person
  // asks for the exact rendered picture while playing.
  let exactPlayback = $state(localStorage.getItem('exactPlayback') === '1');
  $effect(() => localStorage.setItem('exactPlayback', exactPlayback ? '1' : '0'));
  async function play() {
    if (!project || playing) return;
    if (!exactPlayback && project.clips.length) { playing = true; return; }
    try {
      const started = await startPlayback(playhead, viewerSize.w || 960, viewerSize.h || 540);
      playing = true;
      if (started.note) say(started.note);
    } catch (error) {
      say(String(error));
    }
  }

  async function stop() {
    if (!playing) return;
    playing = false;
    if (!exactPlayback) return;
    const at = await pausePlayback();
    if (at !== null && project) playhead = Math.min(at, project.duration);
  }

  const toggle = () => (playing ? stop() : play());
  let notice = $state<string | null>(null);
  // The right-hand panel: the inspector or Céline, like tabs.
  let side = $state<'inspector' | 'celine' | null>('celine');
  let celineOut = $state(false);
  const showSide = (panel: 'inspector' | 'celine') => {
    if (panel === 'celine' && celineOut) { void popOutCeline(() => (celineOut = false)); return; }
    side = side === panel ? null : panel;
  };
  async function popOut() {
    if (await popOutCeline(() => { celineOut = false; side = 'celine'; })) { celineOut = true; if (side === 'celine') side = null; }
  }
  // Keep a popped-out Céline in step with this window.
  let playheadTimer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => { const t = playhead; if (!celineOut) return; clearTimeout(playheadTimer); playheadTimer = setTimeout(() => emitAll('playhead', t), 120); });
  let searching = $state(false);
  // Classic's long jobs and view modes.
  let busy = $state('');
  let scrubbing = $state(false);
  let ctx = $state<{ x: number; y: number; items: MenuItem[] } | null>(null);
  function timelineMenu(info: { x: number; y: number; at: number; item: ItemId | null }) {
    const clip = info.item?.kind === 'clip';
    const tool = (name: string, value?: unknown, at = info.at) => () => change({ op: 'tool', name, at, value });
    ctx = { x: info.x, y: info.y, items: [
      { label: 'Cut here', keys: 'S', enabled: !!project?.clips.length, run: () => change({ op: 'split', at: info.at, snap_beats: snapBeats }) },
      { label: 'Cut at playhead', enabled: !!project?.clips.length, run: () => change({ op: 'split', at: playhead, snap_beats: snapBeats }) },
      { label: 'Join with next clip', enabled: clip, run: tool('join', undefined, info.at) },
      { label: 'Delete', keys: 'Del', enabled: !!info.item, run: () => info.item && change({ op: 'delete', item: info.item }) },
      { separator: true, label: '' },
      { label: 'Move playhead here', run: () => (playhead = info.at) },
      { label: 'Add cinematic bars here', run: tool('bars') },
      { label: 'Close gaps', enabled: !!project?.clips.length, run: tool('close_gaps') },
      { separator: true, label: '' },
      { label: 'Detect beats', enabled: !busy, run: findBeats },
      { label: 'Cut on every beat from here', enabled: !!project?.beats.length, run: tool('cut_beats', 1) },
      { label: 'Snap cuts to beats', enabled: !!project?.beats.length, run: tool('snap_cuts') },
      { separator: true, label: '' },
      { label: 'Generate captions', enabled: !busy, run: makeCaptions },
      { label: 'Import media here…', run: () => { playhead = info.at; void addMedia(); } },
      { label: 'Undo', keys: 'Ctrl+Z', enabled: !!current?.can_undo, run: () => change({ op: 'undo' }) },
      { label: 'Redo', keys: 'Ctrl+Y', enabled: !!current?.can_redo, run: () => change({ op: 'redo' }) },
    ] };
  }
  let prefsOpen = $state(false);
  let focusView = $state(false);
  async function job(label: string, work: () => Promise<Update>, done: (u: Update) => string) {
    if (busy || !current) return;
    if (playing) await stop();
    busy = label; say(`${label}…`);
    try { const u = await work(); current = u; refresh++; say(done(u)); }
    catch (error) { say(String(error)); }
    finally { busy = ''; }
  }
  const findBeats = () => job('Finding beats', detectBeats, (u) => `Found ${u.project.beats.length} beats`);
  const makeCaptions = () => job('Generating captions', generateCaptions, (u) => `Made ${u.project.lyrics.length} captions. Ctrl+Z to undo.`);
  const fullscreen = () => toggleFullscreen().catch((e) => say(String(e)));
  let refresh = $state(0);
  let page = $state('Edit');
  const pages = ['Media', 'Edit', 'Lyrics', 'Look', 'Deliver'];
  let noticeTimer: ReturnType<typeof setTimeout> | undefined;

  function say(text: string) {
    notice = text;
    clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => (notice = null), 4000);
  }

  async function fresh() {
    await stop();
    current = await newProject();
    playhead = 0;
    selected = null;
  }

  async function addMedia() {
    if (!current) await fresh();
    try {
      const result = await importMedia(playhead);
      if (!result) return;
      current = result.update;
      if (result.errors.length) say(`Couldn't add ${result.errors.join('; ')}`);
      else say(`Added ${result.added} file${result.added === 1 ? '' : 's'}`);
    } catch (error) {
      say(String(error));
    }
  }

  async function addPaths(paths: string[], at = playhead) {
    try {
      const result = await importPaths(paths, at);
      current = result.update;
      if (result.errors.length) say(`Couldn't add ${result.errors.join('; ')}`);
      else say(`Added ${result.added} clip${result.added === 1 ? '' : 's'} to the timeline`);
    } catch (error) {
      say(String(error));
    }
  }

  async function srt(out: boolean) {
    try {
      if (out) { const path = await exportSrt(); if (path) say(`Saved lyrics to ${path}`); }
      else { const next = await importSrt(); if (next) { current = next; refresh++; say('Lyrics imported. Undo brings the old ones back.'); } }
    } catch (error) {
      say(String(error));
    }
  }

  async function restore(path: string) {
    try {
      await stop();
      current = await openAutosave(path);
      playhead = 0;
      selected = null;
      say('Autosave reopened. Save it to keep it as a project.');
    } catch (error) {
      say(String(error));
    }
  }

  let recent = $state<RecentProject[]>([]);
  let drafts = $state<Draft[]>([]);
  $effect(() => { if (!project) { void recentProjects().then((r) => (recent = r)); void listAutosaves().then((d) => (drafts = d)); } });

  async function open(path?: string) {
    try {
      await stop();
      const opened = await openProject(path);
      if (opened) {
        current = opened;
        playhead = 0;
        selected = null;
      }
    } catch (error) {
      say(String(error));
    }
  }

  async function change(edit: Edit) {
    if (!current) return;
    // Fast playback keeps running through an edit; only the exact player has to stop.
    if (playing && exactPlayback) await stop();
    try {
      const next = await applyEdit(edit);
      if (!next) return;
      current = next;
      playhead = Math.min(playhead, next.project.duration);
      if (edit.op === 'delete' || edit.op === 'undo' || edit.op === 'redo') selected = null;
    } catch (error) {
      say(String(error));
    }
  }

  async function save(saveAs = false) {
    if (!current) return;
    try {
      const next = await saveProject(saveAs);
      if (next) { current = next; say('Project saved'); }
    } catch (error) {
      say(`Save failed: ${error}`);
    }
  }

  function pick(name: string) {
    if (name === 'Edit' || name === 'Lyrics' || name === 'Deliver' || name === 'Look' || name === 'Media') { page = name; return; }
    say(`The ${name} page moves over in a later phase. Use the current editor for it for now.`);
  }

  function step(seconds: number) {
    if (!project) return;
    playhead = Math.min(project.duration, Math.max(0, playhead + seconds));
  }

  function key(event: KeyboardEvent) {
    const tag = (event.target as HTMLElement).tagName;
    if (tag === 'INPUT' || tag === 'TEXTAREA' || searching) return;
    const frame = 1 / (project?.fps || 30);
    const k = event.key.toLowerCase();
    if (event.ctrlKey && k === 'k') { event.preventDefault(); searching = true; return; }
    if (event.key === 'F11') { event.preventDefault(); fullscreen(); return; }
    if (event.altKey && k === 'p') { event.preventDefault(); focusView = !focusView; return; }
    if (event.key === 'Escape' && focusView) { focusView = false; return; }
    if (event.ctrlKey && k === ',') { event.preventDefault(); prefsOpen = true; return; }
    if (!event.ctrlKey && k === 'j') { event.preventDefault(); stop().then(() => step(-10 * frame)); return; }
    if (k === ',' || k === '.') { event.preventDefault(); stop().then(() => step(k === ',' ? -frame : frame)); return; }
    if (k === ' ' || k === 'k' || (k === 'l' && !event.ctrlKey)) {
      event.preventDefault();
      if (k === ' ') toggle(); else if (k === 'k') stop(); else play();
      return;
    }
    if (event.ctrlKey && k === 'o') { event.preventDefault(); open(); }
    else if (event.ctrlKey && k === 'n') { event.preventDefault(); fresh(); }
    else if (event.ctrlKey && k === 'i') { event.preventDefault(); addMedia(); }
    else if (event.ctrlKey && k === 's') { event.preventDefault(); save(event.shiftKey); }
    else if (event.ctrlKey && (k === 'y' || (k === 'z' && event.shiftKey))) { event.preventDefault(); change({ op: 'redo' }); }
    else if (event.ctrlKey && k === 'z') { event.preventDefault(); change({ op: 'undo' }); }
    else if ((event.ctrlKey && k === 'b') || (!event.ctrlKey && k === 's')) { event.preventDefault(); change({ op: 'split', at: playhead, snap_beats: snapBeats }); }
    else if ((k === 'delete' || k === 'backspace') && selected) { event.preventDefault(); change({ op: 'delete', item: selected }); }
    else if (!event.ctrlKey && k === 'b') { tool = 'blade'; }
    else if (!event.ctrlKey && k === 'a') { tool = 'select'; }
    else if (!event.ctrlKey && k === 'n') { snap = !snap; }
    else if (!event.ctrlKey && k === 'i') { showSide('inspector'); }
    else if (event.key === 'ArrowLeft') { event.preventDefault(); step(event.shiftKey ? -1 : -frame); }
    else if (event.key === 'ArrowRight') { event.preventDefault(); step(event.shiftKey ? 1 : frame); }
    else if (event.key === 'Home') { playhead = 0; }
    else if (event.key === 'End' && project) { playhead = project.duration; }
  }

  onMount(async () => {
    listenAll<Update>('celine-kept', (u) => { current = u; refresh++; });
    listenAll('celine-undo', () => change({ op: 'undo' }));
    listenAll('celine-redo', () => change({ op: 'redo' }));
    listenAll<string>('celine-action', (name) => runAction(name));
    listenAll('celine-preview', () => refresh++);
    listenAll('celine-hello', () => emitAll('playhead', playhead));
    onDropFiles((paths) => {
      const projects = paths.filter((p) => /\.(json|lyricsproj)$/i.test(p));
      if (projects.length) open(projects[0]); else addPaths(paths);
    });
    onFrame((e) => { if (playing && !e.error) playhead = e.at; });
    onStopped((e) => {
      playing = false;
      if (project) playhead = Math.min(e.at, project.duration);
      if (e.error) say(e.error);
    });
    onNotice(say);
    try {
      current = await startupProject();
    } catch (error) {
      say(String(error));
    }
  });

  // Céline presses the app's own buttons by their action-search names.
  function runAction(name: string) {
    const a = actions.find((x) => x.name === name && x.enabled !== false);
    if (a) a.run(); else say(`${name} isn't available right now`);
  }

  const actions = $derived<Action[]>([
    { name: 'New project', detail: 'Start an empty project', run: fresh },
    { name: exactPlayback ? 'Fast playback' : 'Exact playback', detail: exactPlayback ? 'Play with the video decoder: smooth and sharp' : 'Play the rendered picture with every effect (slower)', run: () => (exactPlayback = !exactPlayback) },
    { name: topbar === 'light' ? 'Dark title bar' : 'Light title bar', detail: 'Switch the colour of the bar at the top', run: () => (topbar = topbar === 'light' ? 'dark' : 'light') },
    { name: 'Open project', detail: 'Load a saved project', keys: 'Ctrl+O', run: () => open() },
    { name: 'Import media', detail: 'Add videos, sounds or pictures', keys: 'Ctrl+I', run: addMedia },
    { name: 'Save project', detail: 'Save the current edit', keys: 'Ctrl+S', enabled: !!project, run: () => save() },
    { name: 'Save as', detail: 'Save to a new file', keys: 'Ctrl+Shift+S', enabled: !!project, run: () => save(true) },
    { name: 'Undo edit', detail: 'Restore the previous state', keys: 'Ctrl+Z', enabled: !!current?.can_undo, run: () => change({ op: 'undo' }) },
    { name: 'Redo edit', detail: 'Reapply the last change', keys: 'Ctrl+Y', enabled: !!current?.can_redo, run: () => change({ op: 'redo' }) },
    { name: 'Split at playhead', detail: 'Cut the clip under the playhead', keys: 'S', enabled: !!project?.clips.length, run: () => change({ op: 'split', at: playhead, snap_beats: snapBeats }) },
    { name: 'Delete selected', detail: 'Remove the selected item', keys: 'Del', enabled: !!selected, run: () => selected && change({ op: 'delete', item: selected }) },
    { name: playing ? 'Pause' : 'Play', detail: 'Playback with sound', keys: 'Space', enabled: !!project, run: toggle },
    { name: 'Go to start', detail: 'Move the playhead to 0', keys: 'Home', enabled: !!project, run: () => (playhead = 0) },
    { name: 'Go to end', detail: 'Move the playhead to the end', keys: 'End', enabled: !!project, run: () => project && (playhead = project.duration) },
    { name: 'Select tool', detail: 'Move and trim items', keys: 'A', run: () => (tool = 'select') },
    { name: 'Blade tool', detail: 'Click a clip to cut it', keys: 'B', run: () => (tool = 'blade') },
    { name: snap ? 'Turn snapping off' : 'Turn snapping on', detail: 'Snap to edges and the playhead', keys: 'N', run: () => (snap = !snap) },
    { name: snapBeats ? 'Stop snapping to beats' : 'Snap to beats', detail: 'Use the detected beats', enabled: !!project?.beats.length, run: () => (snapBeats = !snapBeats) },
    { name: 'Inspector', detail: 'Settings for the selected item', keys: 'I', run: () => (side = 'inspector') },
    { name: 'Generate captions', detail: 'Transcribe the song with Whisper', enabled: !!project && !busy, run: makeCaptions },
    ...(busy === 'Generating captions' ? [{ name: 'Stop generating captions', detail: 'Cancel Whisper', run: () => cancelCaptions() }] : []),
    { name: 'Detect beats', detail: 'Find the beats of the song', enabled: !!project && !busy, run: findBeats },
    { name: 'Cut on beats', detail: 'Split the video on every beat from the playhead', enabled: !!project?.beats.length, run: () => change({ op: 'tool', name: 'cut_beats', at: playhead, value: 1 }) },
    { name: 'Snap cuts to beats', detail: 'Move each cut onto the nearest beat', enabled: !!project?.beats.length, run: () => change({ op: 'tool', name: 'snap_cuts' }) },
    { name: 'Join clips', detail: 'Join the clip at the playhead with the next one', enabled: !!project?.clips.length, run: () => change({ op: 'tool', name: 'join', at: playhead }) },
    { name: 'Close gaps', detail: 'Remove empty space between video clips', enabled: !!project?.clips.length, run: () => change({ op: 'tool', name: 'close_gaps' }) },
    { name: 'Cinematic bars', detail: 'Add letterbox bars at the playhead', enabled: !!project, run: () => change({ op: 'tool', name: 'bars', at: playhead }) },
    ...([['show_video', 'video track'], ['mute_video', 'video sound'], ['show_audio', 'audio tracks'], ['mute_audio', 'audio sound'], ['show_lyrics', 'captions'], ['lock_lyrics', 'caption lock'], ['show_images', 'images'], ['mix_game_audio', 'game audio mix']] as const)
      .map(([key, what]) => ({ name: `Toggle ${what}`, detail: project?.tracks?.[key] ? 'Currently on' : 'Currently off', enabled: !!project, run: () => change({ op: 'tool', name: key }) })),
    { name: 'Preferences', detail: 'Whisper, captions, autosave, title bar', keys: 'Ctrl+,', run: () => (prefsOpen = true) },
    { name: focusView ? 'Leave focus viewer' : 'Focus viewer', detail: 'Give the viewer the whole window', keys: 'Alt+P', run: () => { focusView = !focusView; if (page === 'Media') page = 'Edit'; } },
    { name: 'Fullscreen', detail: 'Toggle fullscreen', keys: 'F11', run: fullscreen },
    { name: 'Céline', detail: 'Ask the editing assistant', run: () => (side = 'celine') },
    ...pages.filter((name) => name !== page).map((name) => ({ name: `${name} page`, detail: 'Switch page', run: () => pick(name) })),
  ]);

  const kinds = { video: '#2a3340', audio: '#263a36', image: '#3a2640' } as const;
</script>

<svelte:window onkeydown={key} />

{#if splash}<Splash ondone={() => (splash = false)} />{/if}
<div class="app" class:focus={focusView}>
  <header class="top glass" class:light={topbar === 'light'} data-tauri-drag-region>
    <FileMenu canSave={!!project} onsrt={srt} onnew={fresh} onopen={() => open()} onopenpath={(p) => open(p)} onautosave={restore} onsave={save} onimport={addMedia} onlibrary={() => pick('Media')} />
    <button class="ib" onclick={addMedia}>Import…</button>
    <button class="ib" onclick={() => save()} disabled={!project}>Save</button>
    <button class="ib" aria-label="Undo" title="Undo (Ctrl+Z)" onclick={() => change({ op: 'undo' })} disabled={!current?.can_undo}>↶</button>
    <button class="ib" aria-label="Redo" title="Redo (Ctrl+Y)" onclick={() => change({ op: 'redo' })} disabled={!current?.can_redo}>↷</button>
    <span class="status" data-tauri-drag-region>{current?.status ?? ''}</span>
    <div class="title" data-tauri-drag-region>{project?.name ?? 'Sl-Envy Studio'}</div>
    <span class="badge" title="Sl-Envy Studio">Studio 0.9.16</span>
    <button class="ib" title="Search actions (Ctrl+K)" onclick={() => (searching = true)}>Search</button>
    <button class="ib" class:on={side === 'inspector'} aria-pressed={side === 'inspector'} title="Inspector (I)" onclick={() => showSide('inspector')}>Inspector</button>
    <button class="celine-toggle" class:on={side === 'celine'} onclick={() => showSide('celine')} aria-pressed={side === 'celine'}>
      <span aria-hidden="true"></span>Céline
    </button>
    <div class="win" role="group" aria-label="Window">
      <button aria-label="Minimize" onclick={() => windowAction('minimize')}><svg viewBox="0 0 10 10" aria-hidden="true"><path d="M1 5h8" /></svg></button>
      <button aria-label="Maximize" onclick={() => windowAction('maximize')}><svg viewBox="0 0 10 10" aria-hidden="true"><rect x="1.5" y="1.5" width="7" height="7" /></svg></button>
      <button class="close" aria-label="Close" onclick={() => windowAction('close')}><svg viewBox="0 0 10 10" aria-hidden="true"><path d="M1.5 1.5l7 7M8.5 1.5l-7 7" /></svg></button>
    </div>
  </header>

  <div class="upper">
    {#if page === 'Lyrics' && project}
    <Lyrics {project} bind:playhead bind:selected onedit={change} />
    {:else if page === 'Look' && project}
    <Look {project} onedit={change} />
    {:else if page === 'Deliver' && project}
    <Deliver {project} />
    {:else}
    {#if page === 'Media'}
    <Library onimport={addPaths} />
    {:else}
    <section class="pool glass enter" aria-label="Media pool">
      <div class="bar"><span>Media</span><span class="poolbar">{project ? `${project.media.length} items` : ''}{#if project}<button class="ib" onclick={addMedia} title="Import videos, sounds or pictures (Ctrl+I)">+ Import</button>{/if}</span></div>
      {#if project && !project.media.length}
        <div class="welcome">
          <p>Add videos, a song or pictures to start. Sounds and pictures land at the playhead.</p>
          <button class="primary" onclick={addMedia}>Import media…</button>
        </div>
      {:else if project}
        <div class="grid">
          {#each project.media as item, i (i)}
            <div class="thumb" role="listitem" draggable={!!item.path} title={item.path ? 'Drag onto the timeline' : item.name}
              ondragstart={(e) => { if (item.path) { e.dataTransfer!.setData('application/x-slenvy-paths', JSON.stringify([item.path])); e.dataTransfer!.effectAllowed = 'copy'; } }}>
              <div class="swatch" style:background={kinds[item.kind]} style:box-shadow={item.color ? `inset 0 -3px 0 ${item.color}` : 'none'}>
                {#if item.path && item.kind !== 'audio' && thumbUrl(item.path)}<img src={thumbUrl(item.path)} alt="" loading="lazy" onerror={(e) => ((e.currentTarget as HTMLImageElement).style.display = 'none')} />{/if}
                <span>{item.kind}</span>
              </div>
              <span class="name" title={item.name}>{item.name}</span>
            </div>
          {/each}
        </div>
      {:else}
        <div class="welcome">
          <p>Start a new project, or open one you saved. Studio and Classic use the same project files.</p>
          <div class="starts">
            <button class="primary" onclick={fresh}>New project</button>
            <button class="secondary" onclick={() => open()}>Open project…</button>
          </div>
          {#if recent.length}
            <p class="list-head">Recent projects</p>
            {#each recent.slice(0, 5) as r (r.path)}<button class="row" title={r.path} onclick={() => open(r.path)}>{r.name || r.path}</button>{/each}
          {/if}
          {#if drafts.length}
            <p class="list-head">Autosaves</p>
            {#each drafts.slice(0, 4) as d (d.path)}<button class="row" title={d.path} onclick={() => restore(d.path)}>{d.name}<span>{ago(d.modified)}</span></button>{/each}
          {/if}
        </div>
      {/if}
    </section>
    {/if}
    {/if}

    {#if page !== 'Media'}
    <section class="monitor glass" aria-label="Viewer">
      <div class="bar"><strong>{project ? `Timeline · ${project.name}` : 'Viewer'}</strong><span class="mono tc">{timecode(playhead, project?.fps ?? 30)}</span></div>
      <Viewer {project} bind:playhead {playing} {scrubbing} fast={!exactPlayback} onend={() => (playing = false)} {refresh} bind:size={viewerSize} />
      <div class="transport">
        <button class="ib" aria-label="Back one second" onclick={() => step(-1)} disabled={!project}>⏮</button>
        <button class="play" class:live={playing} aria-label={playing ? 'Pause' : 'Play'} title="Play or pause (Space). J back, K stop, L play" onclick={toggle} disabled={!project}>{playing ? '❚❚' : '▶'}</button>
        <button class="ib" aria-label="Forward one second" onclick={() => step(1)} disabled={!project}>⏭</button>
        <button class="ib mode" class:on={exactPlayback} disabled={playing} title={exactPlayback ? 'Exact: plays the rendered picture with every effect (slower)' : 'Fast: smooth playback with the video decoder; effects show when paused'} onclick={() => (exactPlayback = !exactPlayback)}>{exactPlayback ? 'Exact' : 'Fast'}</button>
      </div>
    </section>
    {/if}

    {#if side === 'celine'}<Celine {playhead} onredo={() => change({ op: 'redo' })} onaction={runAction} onpopout={popOut} onkept={(u) => { current = u; refresh++; }} onundo={() => change({ op: 'undo' })} onpreview={() => refresh++} />{:else if side === 'inspector'}<Inspector {selected} {project} onedit={change} />{/if}
  </div>

  <section class="lower glass">
    <div class="tools">
      <button class="ib" class:on={tool === 'select'} aria-pressed={tool === 'select'} title="Select, move and trim (A)" onclick={() => (tool = 'select')}>Select</button>
      <button class="ib" class:on={tool === 'blade'} aria-pressed={tool === 'blade'} title="Click a video clip to cut it (B). S cuts at the playhead." onclick={() => (tool = 'blade')}>Blade</button>
      <span class="sep"></span>
      <button class="ib" class:on={snap} aria-pressed={snap} title="Snap to edges, the playhead and 30-second marks (N). Hold Alt to drag freely." onclick={() => (snap = !snap)}>Snap</button>
      <button class="ib" class:on={snapBeats} aria-pressed={snapBeats} disabled={!project?.beats.length} title={project?.beats.length ? 'Snap to beats' : 'Detect beats first (Tools, Detect beats)'} onclick={() => (snapBeats = !snapBeats)}>Beats</button>
      <span class="sep"></span>
      <button class="ib" disabled={!selected} title="Delete the selected item (Delete)" onclick={() => selected && change({ op: 'delete', item: selected })}>Delete</button>
      <span class="sep"></span>
      <ToolsMenu {project} {playhead} {busy} onedit={change} onbeats={findBeats} oncaptions={makeCaptions} onprefs={() => (prefsOpen = true)} />
      <span class="beats">{project?.beats.length ? `${project.beats.length} beats` : ''}</span>
    </div>
    <Timeline {project} bind:playhead bind:selected bind:scrubbing oncontext={timelineMenu} {tool} {snap} {snapBeats} onedit={change} ondropfiles={(paths, at) => addPaths(paths, at)} />
    <nav class="pages" aria-label="Pages">
      <div class="seg" style:--i={pages.indexOf(page)} style:--n={pages.length}>
      <span class="thumb-slide" aria-hidden="true"></span>
      {#each pages as name}
        <button class:on={page === name} onclick={() => pick(name)}>{name}</button>
      {/each}
      </div>
    </nav>
  </section>

  {#if searching}<Palette {actions} onclose={() => (searching = false)} />{/if}
  {#if ctx}<ContextMenu x={ctx.x} y={ctx.y} items={ctx.items} onclose={() => (ctx = null)} />{/if}
  {#if prefsOpen}<Preferences bind:topbar onclose={() => (prefsOpen = false)} />{/if}
  {#if focusView}<button class="unfocus ib" onclick={() => (focusView = false)} title="Leave focus viewer (Esc)">Exit focus</button>{/if}
  {#if notice}<div class="notice" role="status">{notice}</div>{/if}
</div>

<style>
  .list-head { margin: 10px 0 0; font-size: 11px; font-weight: 600; color: var(--muted); }
  .row { display: flex; align-items: center; height: 30px; padding: 0 10px; border: 0; border-radius: 6px; background: rgba(255, 255, 255, .04); color: var(--soft); text-align: left; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .row:hover { background: rgba(255, 255, 255, .09); color: #fff; }
  .row span { margin-left: auto; padding-left: 10px; color: var(--muted); font-size: 11px; }
  .mode { position: absolute; right: 10px; font-size: 11px; height: 24px; }
  .win { display: flex; align-self: stretch; margin: -1px -10px -1px 8px; }
  .win button { width: 46px; border: 0; background: transparent; color: #b5b2b8; display: grid; place-items: center; }
  .win button:hover { background: rgba(255, 255, 255, .08); color: #fff; }
  .win .close { border-radius: 0 var(--radius) var(--radius) 0; }
  .win .close:hover { background: #c42b3c; }
  .win svg { width: 10px; height: 10px; fill: none; stroke: currentColor; stroke-width: 1; }
  .app { height: 100%; display: flex; flex-direction: column; gap: 8px; padding: 8px; }
  .top.light { background: #ededf0; color: #1d1d1f; border-color: rgba(0, 0, 0, .12); box-shadow: 0 1px 0 rgba(255, 255, 255, .9) inset, 0 8px 22px rgba(0, 0, 0, .55); }
  .top.light :global(.ib) { color: #3a3a3c; }
  .top.light :global(.ib:hover:not(:disabled)), .top.light :global(.ib.on) { background: rgba(0, 0, 0, .07); color: #000; box-shadow: none; }
  .top.light .status { color: #6e6e73; }
  .top.light .badge { background: rgba(0, 0, 0, .06); color: #55555a; }
  .top.light .celine-toggle { color: var(--wine); }
  .top.light .celine-toggle.on { background: var(--wine); color: #fff; }
  .top.light .celine-toggle span { background: #c4466e; }
  .top.light .celine-toggle.on span { background: #fff; }
  .top.light .win button { color: #3a3a3c; }
  .top.light .win button:hover { background: rgba(0, 0, 0, .07); color: #000; }
  .top.light .win .close:hover { background: #c42b3c; color: #fff; }
  .top { background: #2a2a2f; height: 44px; flex: none; display: flex; align-items: center; gap: 4px; padding: 0 10px; overflow: visible; }
  .title { flex: 1; text-align: center; font-weight: 600; font-size: 13px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .status { margin-left: 6px; color: var(--muted); font-size: 11px; }
  .sep { width: 1px; height: 18px; margin: 0 4px; background: #2c2c31; }
  .badge { margin-right: 6px; padding: 2px 8px; border-radius: 6px; background: #26262b; color: var(--muted); font-size: 11px; }
  .celine-toggle { height: 28px; padding: 0 12px; border-radius: 6px; border: 1px solid var(--wine); background: transparent; color: #f2d6e0; font-weight: 600; display: flex; align-items: center; gap: 6px; }
  .celine-toggle.on { background: var(--wine-deep); }
  .celine-toggle span { animation: orbPulse 2.6s ease-in-out infinite; }
  @keyframes orbPulse { 50% { box-shadow: 0 0 0 4px rgba(233, 162, 187, .18); } }
  .celine-toggle span { width: 8px; height: 8px; border-radius: 50%; background: var(--rose); }

  .upper { height: 60%; min-height: 300px; display: flex; gap: 8px; }
  .app.focus .top, .app.focus .lower, .app.focus .upper > :global(:not(.monitor)) { display: none; }
  .app.focus .upper { height: 100%; }
  .unfocus { position: fixed; top: 14px; right: 16px; z-index: 25; background: rgba(30, 30, 34, .8); }
  .bar { height: 34px; flex: none; display: flex; align-items: center; justify-content: space-between; padding: 0 12px; border-bottom: 1px solid var(--hair); color: var(--muted); }
  .bar strong { color: var(--text); font-weight: 600; }
  .tc { color: var(--soft); }

  .pool { width: 360px; flex: none; transition: width .3s cubic-bezier(.2,.8,.2,1); display: flex; flex-direction: column; min-height: 0; }
  .grid { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 12px; padding: 12px; overflow-y: auto; align-content: start; }
  .thumb { display: flex; flex-direction: column; gap: 5px; min-width: 0; }
  .thumb { transition: transform .18s ease; }
  .thumb:hover { transform: translateY(-2px); }
  .swatch img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; border-radius: inherit; }
  .swatch span { position: relative; text-shadow: 0 1px 2px #000; }
  .swatch { position: relative; overflow: hidden; aspect-ratio: 16 / 9; border-radius: 6px; border: 1px solid rgba(255, 255, 255, .06); display: flex; align-items: flex-end; padding: 4px 6px; }
  .swatch span { font-size: 10px; color: rgba(255, 255, 255, .45); text-transform: uppercase; letter-spacing: .06em; }
  .name { font-size: 11px; color: #bdbac0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .welcome { padding: 20px 16px; display: flex; flex-direction: column; gap: 12px; color: var(--muted); line-height: 1.5; }
  .welcome p { margin: 0; }
  .starts { display: flex; gap: 8px; }
  .secondary { height: 32px; padding: 0 14px; border-radius: 6px; border: 1px solid #3a3a40; background: transparent; color: var(--soft); }
  .poolbar { display: flex; align-items: center; gap: 8px; }
  .primary { align-self: flex-start; height: 34px; padding: 0 16px; border: 0; border-radius: 6px; background: var(--wine); color: #fff; font-weight: 600; }
  .primary:hover { background: #82304a; }

  .monitor { flex: 1; min-width: 0; display: flex; flex-direction: column; }
  .transport { position: relative; height: 52px; flex: none; display: flex; align-items: center; justify-content: center; gap: 6px; border-top: 1px solid var(--hair); }
  .transport .ib { width: 36px; height: 32px; padding: 0; font-size: 14px; color: var(--soft); }
  .play { width: 48px; height: 34px; border: 0; border-radius: 6px; background: var(--wine); color: #fff; font-size: 14px; }
  .play:hover:not(:disabled) { background: #82304a; }
  .play.live { background: #8a3450; }
  @keyframes playGlow { 50% { box-shadow: 0 0 0 6px rgba(233, 162, 187, .12), 0 4px 26px rgba(233, 162, 187, .45); } }

  .lower { flex: 1; min-height: 0; display: flex; flex-direction: column; }
  .tools { height: 38px; flex: none; display: flex; align-items: center; gap: 4px; padding: 0 10px; border-bottom: 1px solid var(--hair); }
  .tools .ib { color: var(--soft); }
  .beats { margin-left: auto; color: var(--muted); }
  /* A segmented control with a thumb that springs between pages. */
  .pages { height: 48px; flex: none; display: flex; align-items: center; justify-content: center; background: var(--panel-2); border-top: 1px solid var(--line); }
  .seg { position: relative; display: grid; grid-template-columns: repeat(var(--n), 96px); padding: 2px; border-radius: 8px; background: rgba(118, 118, 128, .24); }
  .thumb-slide { position: absolute; top: 2px; bottom: 2px; left: 2px; width: 96px; border-radius: 6px; background: #636366;
    box-shadow: 0 3px 8px rgba(0, 0, 0, .25), 0 0 0 .5px rgba(0, 0, 0, .1); transform: translateX(calc(var(--i) * 96px)); transition: transform .42s cubic-bezier(.34, 1.36, .64, 1); }
  .seg button { position: relative; height: 28px; border: 0; border-radius: 6px; background: transparent; color: #c7c7cc; font-weight: 500; }
  .seg button.on { color: #fff; font-weight: 600; }
  .seg button:active:not(:disabled) { transform: none; }
  .seg button:hover { color: #fff; }

  .notice { animation: enter .3s ease both; position: fixed; left: 50%; bottom: 60px; transform: translateX(-50%); max-width: 520px; padding: 10px 14px; border-radius: 6px; background: #232227; border: 1px solid rgba(255, 255, 255, .12); box-shadow: 0 8px 30px rgba(0, 0, 0, .4); }
</style>
