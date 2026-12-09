<script lang="ts">
  // Media page library: Medal clips grouped by game, plus the user's
  // bookmarked folders. Double-click or "Add" puts clips on the timeline.
  import { onMount } from 'svelte';
  import { mediaUrl, addBookmark, ago, chooseMedalFolder, listFolder, places, removeBookmark, thumbUrl, type LibraryClip, type Places } from './api';

  let { onimport }: { onimport: (paths: string[]) => Promise<void> } = $props();
  let where = $state<Places | null>(null);
  let folder = $state<string | null>(null);
  let clips = $state<LibraryClip[]>([]);
  let loading = $state(false);
  let query = $state('');
  let game = $state('');
  let chosen = $state<string[]>([]);
  let adding = $state(false);
  // The preview always shows something: the hovered clip, else the last
  // selected one, else the newest.
  let hovered = $state<LibraryClip | null>(null);
  let src = $state('');
  let muted = $state(true);
  let failed = $state(false);
  let hoverTimer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => {
    const clip = focus;
    failed = false;
    if (!clip) { src = ''; return; }
    void mediaUrl(clip.path).then((url) => { if (focus === clip) src = url; });
  });
  const hover = (c: LibraryClip | null) => { clearTimeout(hoverTimer); hoverTimer = setTimeout(() => (hovered = c), c ? 140 : 250); };

  const games = $derived([...new Set(clips.map((c) => c.game).filter(Boolean))]);
  const shown = $derived(clips.filter((c) => (!game || c.game === game) && (!query || c.name.toLowerCase().includes(query.toLowerCase()))));
  const focus = $derived(hovered ?? clips.find((c) => c.path === chosen[chosen.length - 1]) ?? shown[0] ?? null);
  const size = (b: number) => (b > 1e9 ? `${(b / 1e9).toFixed(1)} GB` : `${Math.round(b / 1e6)} MB`);

  onMount(async () => {
    where = await places();
    const first = where.medal ?? where.bookmarks[0]?.path;
    if (first) await show(first);
  });

  async function show(path: string) {
    folder = path; game = ''; chosen = []; loading = true;
    try { clips = await listFolder(path); } finally { loading = false; }
  }
  async function bookmark() { const next = await addBookmark(); if (next) { where = next; const added = next.bookmarks[next.bookmarks.length - 1]; if (added) await show(added.path); } }
  async function unbookmark(path: string) { where = await removeBookmark(path); if (folder === path) { folder = null; clips = []; } }
  async function findMedal() { const next = await chooseMedalFolder(); if (next) { where = next; if (next.medal) await show(next.medal); } }
  function toggle(path: string, event: MouseEvent) {
    if (event.ctrlKey || event.shiftKey) chosen = chosen.includes(path) ? chosen.filter((p) => p !== path) : [...chosen, path];
    else chosen = [path];
  }
  async function add(paths: string[]) {
    if (!paths.length || adding) return;
    adding = true;
    try { await onimport(paths); chosen = []; } finally { adding = false; }
  }
</script>

<section class="library glass enter" aria-label="Clip library">
  <nav class="side" aria-label="Places">
    <p class="head">Library</p>
    {#if where?.medal}
      <button class="place" class:on={folder === where.medal} onclick={() => show(where!.medal!)}>
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M3 3h10v10H3z M6 6l4 2-4 2z" /></svg>Medal clips
      </button>
    {:else}
      <button class="place find" onclick={findMedal}>Find Medal folder…</button>
    {/if}
    <p class="head">Bookmarks</p>
    {#each where?.bookmarks ?? [] as b (b.path)}
      <div class="mark">
        <button class="place" class:on={folder === b.path} title={b.path} onclick={() => show(b.path)}>
          <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M4 2h8v12l-4-3-4 3z" /></svg>{b.name}
        </button>
        <button class="x" aria-label="Remove bookmark {b.name}" onclick={() => unbookmark(b.path)}>×</button>
      </div>
    {/each}
    <button class="place add" onclick={bookmark}>+ Bookmark a folder</button>
    {#if where?.medal}<button class="place subtle" onclick={findMedal}>Change Medal folder…</button>{/if}
  </nav>
  <div class="main">
    <div class="bar">
      <input class="search" placeholder="Search clips" bind:value={query} aria-label="Search clips" />
      {#if games.length > 1}
        <div class="games" onwheel={(e) => { if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) { (e.currentTarget as HTMLElement).scrollLeft += e.deltaY; e.preventDefault(); } }}>
          <button class:on={!game} onclick={() => (game = '')}>All</button>
          {#each games as g}<button class:on={game === g} onclick={() => (game = g)}>{g}</button>{/each}
        </div>
      {/if}
      <span class="count">{loading ? 'Loading…' : `${shown.length} clips`}</span>
      <button class="add-btn" disabled={!chosen.length || adding} onclick={() => add(chosen)}>{adding ? 'Adding…' : chosen.length > 1 ? `Add ${chosen.length} to timeline` : 'Add to timeline'}</button>
    </div>
    {#if focus}
      <div class="preview">
        <div class="screen">
          {#if focus.kind === 'image' && src}<img src={src} alt="" />
          {:else if src && !failed}<!-- svelte-ignore a11y_media_has_caption --><video {src} autoplay loop {muted} playsinline onerror={() => (failed = true)}></video>
          {:else if thumbUrl(focus.path)}<img src={thumbUrl(focus.path)} alt="" />
          {:else}<div class="blank">{focus.kind}</div>{/if}
        </div>
        <div class="info">
          <strong title={focus.name}>{focus.name}</strong>
          <span>{focus.game || focus.kind}</span>
          <span>{ago(focus.modified)} · {size(focus.bytes)}</span>
          <div class="acts">
            <button class="add-btn" disabled={adding} onclick={() => add([focus!.path])}>Add to timeline</button>
            {#if focus.kind !== 'image'}<button class="sound" onclick={() => (muted = !muted)}>{muted ? 'Sound on' : 'Mute'}</button>{/if}
          </div>
        </div>
      </div>
    {/if}
    {#if !folder}
      <p class="empty">Pick Medal clips or bookmark a folder to browse your recordings.</p>
    {:else if !loading && !shown.length}
      <p class="empty">No videos, sounds or pictures here.</p>
    {:else}
      <div class="grid">
        {#each shown as c (c.path)}
          <button class="card" class:on={chosen.includes(c.path)} title={c.path} onclick={(e) => toggle(c.path, e)} ondblclick={() => add([c.path])} draggable="true" ondragstart={(e) => { const paths = chosen.includes(c.path) ? chosen : [c.path]; e.dataTransfer!.setData('application/x-slenvy-paths', JSON.stringify(paths)); e.dataTransfer!.effectAllowed = 'copy'; }} onmouseenter={() => hover(c)} onmouseleave={() => hover(null)}>
            <div class="poster">
              {#if thumbUrl(c.path)}<img src={thumbUrl(c.path)} alt="" loading="lazy" onerror={(e) => ((e.currentTarget as HTMLImageElement).style.display = 'none')} />{/if}
              <span class="kind">{c.kind}</span>
            </div>
            <span class="name">{c.name}</span>
            <span class="meta">{c.game ? `${c.game} · ` : ''}{ago(c.modified)} · {size(c.bytes)}</span>
          </button>
        {/each}
      </div>
    {/if}
  </div>
</section>

<style>
  .library { flex: 1.5; min-width: 0; display: flex; }
  .side { width: 200px; flex: none; display: flex; flex-direction: column; gap: 2px; padding: 10px 8px; background: var(--panel-2); border-right: 1px solid var(--line); overflow-y: auto; }
  .head { margin: 8px 8px 4px; font-size: 11px; font-weight: 600; color: var(--muted); }
  .place { display: flex; align-items: center; gap: 8px; width: 100%; height: 30px; padding: 0 8px; border: 0; border-radius: 6px; background: transparent; color: var(--soft); text-align: left; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .place:hover { background: rgba(255, 255, 255, .06); }
  .place.on { background: rgba(255, 255, 255, .12); color: #fff; }
  .place svg { width: 14px; height: 14px; flex: none; fill: none; stroke: currentColor; stroke-width: 1.3; }
  .place.add, .place.find { color: var(--rose); }
  .place.subtle { color: var(--muted); font-size: 11px; }
  .mark { display: flex; align-items: center; }
  .mark .x { width: 24px; height: 24px; border: 0; border-radius: 6px; background: transparent; color: var(--muted); opacity: 0; }
  .mark:hover .x { opacity: 1; }
  .mark .x:hover { background: rgba(255, 255, 255, .08); color: #fff; }
  .main { flex: 1; min-width: 0; display: flex; flex-direction: column; }
  .bar { display: flex; align-items: center; gap: 8px; padding: 8px 10px; border-bottom: 1px solid var(--line); flex-wrap: wrap; }
  .search { width: 200px; height: 28px; padding: 0 10px; border-radius: 6px; border: 1px solid rgba(255, 255, 255, .08); background: rgba(255, 255, 255, .05); color: var(--text); font: inherit; }
  .games { order: 5; flex: 1 0 100%; min-width: 0; display: flex; gap: 2px; padding: 2px; border-radius: 7px; background: rgba(118, 118, 128, .2); overflow-x: auto; scrollbar-width: thin; }
  .games::-webkit-scrollbar { height: 4px; }
  .games button { flex: none; white-space: nowrap; height: 24px; padding: 0 10px; border: 0; border-radius: 5px; background: transparent; color: #c7c7cc; }
  .games button.on { background: #636366; color: #fff; }
  .count { margin-left: auto; color: var(--muted); white-space: nowrap; }
  .add-btn { white-space: nowrap; }
  .add-btn { height: 28px; padding: 0 12px; border: 0; border-radius: 6px; background: var(--wine); color: #fff; font-weight: 600; }
  .empty { margin: auto; color: var(--muted); }
  .preview { display: flex; gap: 14px; padding: 12px; border-bottom: 1px solid var(--line); background: var(--panel-2); }
  .screen { height: 220px; aspect-ratio: 16 / 9; max-width: 60%; flex: none; border-radius: 8px; overflow: hidden; background: #000; box-shadow: 0 6px 18px rgba(0, 0, 0, .45), 0 0 0 1px rgba(255, 255, 255, .06); }
  .screen video, .screen img { width: 100%; height: 100%; object-fit: contain; display: block; }
  .blank { height: 100%; display: grid; place-items: center; color: var(--muted); text-transform: uppercase; font-size: 11px; letter-spacing: .08em; }
  .info { min-width: 0; display: flex; flex-direction: column; gap: 4px; padding-top: 2px; color: var(--muted); }
  .info strong { color: var(--text); font-size: 14px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .acts { margin-top: auto; display: flex; gap: 6px; flex-wrap: wrap; }
  .sound { height: 28px; padding: 0 12px; border-radius: 6px; border: 1px solid #3a3a40; background: transparent; color: var(--soft); }
  .grid { flex: 1; overflow-y: auto; display: grid; grid-template-columns: repeat(auto-fill, minmax(168px, 1fr)); gap: 12px; padding: 12px; align-content: start; }
  .card { display: flex; flex-direction: column; gap: 4px; padding: 6px; border: 1px solid transparent; border-radius: 8px; background: transparent; text-align: left; color: inherit; }
  .card:hover { background: rgba(255, 255, 255, .05); }
  .card.on { background: rgba(110, 38, 61, .35); border-color: rgba(233, 162, 187, .5); }
  .poster { position: relative; aspect-ratio: 16 / 9; border-radius: 6px; overflow: hidden; background: #24262c; }
  .poster img { width: 100%; height: 100%; object-fit: cover; display: block; }
  .kind { position: absolute; left: 6px; bottom: 5px; font-size: 9px; letter-spacing: .06em; text-transform: uppercase; color: rgba(255, 255, 255, .75); text-shadow: 0 1px 2px #000; }
  .name { font-weight: 500; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .meta { font-size: 11px; color: var(--muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
</style>
