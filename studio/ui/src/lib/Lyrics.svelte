<script lang="ts">
  // The Lyrics page: the lines with their timings, and the online checker.
  // On open it guesses the song, searches, picks the likeliest match and
  // lines it up with the transcript, so usually the user only reviews.
  import { onMount } from 'svelte';
  import { lyricCheck, lyricGuess, lyricSearch, type Correction, type Edit, type ItemId, type LyricMatch, type ProjectView } from './api';
  import { shortTime } from './time';

  let { project, playhead = $bindable(0), selected = $bindable(null), onedit }: {
    project: ProjectView; playhead: number; selected: ItemId | null; onedit: (edit: Edit) => void;
  } = $props();

  let query = $state('');
  let title = $state('');
  let seconds = $state<number | null>(null);
  let found = $state<LyricMatch[]>([]);
  let chosen = $state<number | null>(null);
  let corrections = $state<(Correction & { on: boolean })[]>([]);
  let ratio = $state<number | null>(null);
  let busy = $state<string | null>(null);
  let message = $state<string | null>(null);

  const match = $derived(chosen === null ? null : found[chosen]);
  const picked = $derived(corrections.filter((c) => c.on));

  onMount(async () => {
    try {
      const guess = await lyricGuess();
      seconds = guess.seconds;
      title = guess.query.title;
      query = [guess.query.artist, guess.query.title].filter(Boolean).join(' ');
      if (query && project.lyrics.length) await search();
      else if (!project.lyrics.length) message = 'Transcribe the song in the current editor first, then I can check the words here.';
      else message = "I couldn't tell the song's name. Type it above and search.";
    } catch (error) {
      message = String(error);
    }
  });

  async function search() {
    if (!query.trim() || busy) return;
    busy = 'Searching the lyrics database…';
    message = null;
    corrections = [];
    ratio = null;
    try {
      const result = await lyricSearch(query, title || query, seconds);
      found = result.found;
      chosen = result.best;
      if (!found.length) message = 'No published lyrics found. Try the artist and title, spelled out.';
      else await check();
    } catch (error) {
      message = String(error);
    } finally {
      busy = null;
    }
  }

  async function check() {
    if (!match) return;
    busy = 'Lining the words up with your transcript…';
    try {
      const result = await lyricCheck(match);
      ratio = result.check.match_ratio;
      corrections = result.check.corrections.map((c) => ({ ...c, on: true }));
      if (ratio < 0.4) {
        message = "These lyrics don't look like the same song. Pick another match or search again.";
        corrections.forEach((c) => (c.on = false));
      } else if (!corrections.length) message = 'Your lyrics already match the published words.';
      else message = null;
    } finally {
      busy = null;
    }
  }

  function apply() {
    if (!picked.length) return;
    onedit({ op: 'texts', changes: picked.map((c) => [c.index, c.after]) });
    message = `Corrected ${picked.length} line${picked.length === 1 ? '' : 's'}. Timings are unchanged. Undo with Ctrl+Z.`;
    corrections = [];
  }

  function jump(index: number) {
    const line = project.lyrics[index];
    if (!line) return;
    playhead = line.start;
    selected = line.id;
  }
</script>

<section class="lyrics" aria-label="Lyrics">
  <div class="bar"><span>Lyrics</span><span>{project.lyrics.length} lines</span></div>
  <div class="checker">
    <form onsubmit={(e) => { e.preventDefault(); title = query; search(); }}>
      <input bind:value={query} placeholder="Song title and artist" aria-label="Song to check against" />
      <button class="primary" disabled={!!busy || !query.trim()}>Search</button>
    </form>
    {#if found.length}
      <label class="pick">
        <span>Match</span>
        <select value={chosen ?? 0} onchange={(e) => { chosen = Number(e.currentTarget.value); check(); }}>
          {#each found as f, i (f.id)}
            <option value={i}>{f.title} · {f.artist}{f.duration ? ` · ${shortTime(f.duration)}` : ''}</option>
          {/each}
        </select>
        {#if ratio !== null}<span class="ratio" class:low={ratio < 0.4}>{Math.round(ratio * 100)}% match</span>{/if}
      </label>
    {/if}
    {#if busy}<p class="busy"><i></i>{busy}</p>{/if}
    {#if message}<p class="note">{message}</p>{/if}
    {#if corrections.length}
      <ul class="fixes">
        {#each corrections as c (c.index)}
          <li>
            <label>
              <input type="checkbox" bind:checked={c.on} />
              <span class="line">
                <button type="button" class="at" onclick={() => jump(c.index)}>{shortTime(project.lyrics[c.index]?.start ?? 0)}</button>
                <s>{c.before}</s>
                <b>{c.after}</b>
              </span>
            </label>
          </li>
        {/each}
      </ul>
      <button class="primary apply" onclick={apply} disabled={!picked.length}>Apply {picked.length} correction{picked.length === 1 ? '' : 's'}</button>
    {/if}
    <p class="credit">Lyrics from LRCLIB. Only the song name is sent.</p>
  </div>
  <ol class="lines">
    {#each project.lyrics as line, i (i)}
      <li class:on={selected?.kind === 'lyric' && selected.index === i}>
        <button onclick={() => jump(i)}><span class="at">{shortTime(line.start)}</span>{line.name}</button>
      </li>
    {/each}
  </ol>
</section>

<style>
  .lyrics { width: 460px; flex: none; background: var(--panel); display: flex; flex-direction: column; min-height: 0; }
  .bar { height: 34px; flex: none; display: flex; align-items: center; justify-content: space-between; padding: 0 12px; border-bottom: 1px solid var(--hair); color: var(--muted); }
  .checker { padding: 12px; display: flex; flex-direction: column; gap: 10px; border-bottom: 1px solid var(--hair); max-height: 60%; overflow-y: auto; }
  form { display: flex; gap: 6px; }
  form input, select { flex: 1; min-width: 0; height: 30px; padding: 0 10px; border-radius: 7px; border: 1px solid #2c2c31; background: #141416; color: var(--text); font: inherit; }
  form input:focus { outline: none; border-color: var(--wine); }
  .primary { height: 30px; padding: 0 14px; border: 0; border-radius: 7px; background: var(--wine); color: #fff; font-weight: 600; }
  .primary:disabled { opacity: .5; }
  .pick { display: flex; align-items: center; gap: 8px; color: var(--muted); }
  .ratio { color: #8fd6ac; white-space: nowrap; }
  .ratio.low { color: var(--rose); }
  .busy { margin: 0; display: flex; align-items: center; gap: 8px; color: var(--soft); }
  .busy i { width: 8px; height: 8px; border-radius: 50%; background: var(--rose); animation: pulse 1s ease-in-out infinite; }
  @keyframes pulse { 50% { opacity: .3; transform: scale(.7) } }
  .note { margin: 0; color: var(--soft); line-height: 1.45; }
  .fixes { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 6px; }
  .fixes label { display: flex; gap: 8px; align-items: flex-start; }
  .fixes input { margin-top: 3px; accent-color: var(--wine); }
  .line { display: flex; flex-wrap: wrap; gap: 4px 8px; align-items: baseline; }
  s { color: var(--muted); }
  b { color: #f2d6e0; font-weight: 600; }
  .at { border: 0; padding: 0; background: none; color: var(--rose); font: inherit; font-size: 11px; font-variant-numeric: tabular-nums; }
  .apply { align-self: flex-start; }
  .credit { margin: 0; font-size: 11px; color: var(--muted); }
  .lines { list-style: none; margin: 0; padding: 6px; overflow-y: auto; flex: 1; }
  .lines button { width: 100%; display: flex; gap: 10px; padding: 6px 8px; border: 0; border-radius: 6px; background: transparent; color: var(--soft); text-align: left; }
  .lines button:hover { background: #26262b; }
  .lines li.on button { background: rgba(110, 38, 61, .45); color: #fff; }
  .lines .at { flex: none; width: 44px; }
</style>
