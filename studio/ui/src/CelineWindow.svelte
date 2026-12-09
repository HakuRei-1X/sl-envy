<script lang="ts">
  // Céline popped out into her own window. Edits she keeps go to the main
  // window through app events; the main window sends the playhead back.
  import { onMount } from 'svelte';
  import Celine from './lib/Celine.svelte';
  import { emitAll, listenAll, windowAction } from './lib/api';
  let playhead = $state(0);
  onMount(() => { const stop = listenAll<number>('playhead', (t) => (playhead = t)); void emitAll('celine-hello'); return () => void stop.then((f) => f()); });
</script>

<div class="solo">
  <Celine {playhead} popped onkept={(u) => emitAll('celine-kept', u)} onundo={() => emitAll('celine-undo')} onredo={() => emitAll('celine-redo')} onaction={(n) => emitAll('celine-action', n)} onpreview={() => emitAll('celine-preview')}
    onclose={() => windowAction('close')} />
</div>

<style>
  .solo { height: 100%; display: flex; padding: 6px; background: #0a0a0b; }
  .solo :global(.celine) { width: auto; flex: 1; }
</style>
