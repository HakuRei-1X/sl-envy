<script lang="ts">
  import IdleGoo from './IdleGoo.svelte';
  import { onMount } from 'svelte';
  import { inTauri, onFrame, requestFrame, streamUrl, type ProjectView } from './api';

  let {
    project,
    playhead,
    playing = false,
    refresh = 0,
    size = $bindable({ w: 0, h: 0 }),
  }: { project: ProjectView | null; playhead: number; playing?: boolean; refresh?: number; size?: { w: number; h: number } } = $props();

  let boxWidth = $state(0);
  let boxHeight = $state(0);
  let canvas: HTMLCanvasElement | undefined = $state();
  let renderMs = $state<number | null>(null);
  let error = $state<string | null>(null);
  let waiting = $state(false);
  // In the app, pictures arrive as an MJPEG stream the browser paints itself.
  let stream = $state('');
  // While the playhead moves fast (scrubbing), ask for a quicker half-size
  // draft; the full-size picture follows once it settles.
  let lastChange = 0;
  let settle: ReturnType<typeof setTimeout> | undefined;

  const aspect = $derived(project && project.width > 0 && project.height > 0 ? project.width / project.height : 16 / 9);
  const fit = $derived.by(() => {
    const w = Math.max(0, boxWidth - 24);
    const h = Math.max(0, boxHeight - 24);
    return w / h > aspect ? { w: h * aspect, h } : { w, h: w / aspect };
  });

  // Ask for a new picture whenever the time, the project or the viewer size changes.
  $effect(() => {
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    size = { w: fit.w * dpr, h: fit.h * dpr };
  });

  $effect(() => {
    void refresh;
    if (!project || fit.w < 8 || playing) return;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const at = playhead, w = fit.w * dpr, h = fit.h * dpr;
    const now = performance.now();
    const fast = now - lastChange < 140;
    lastChange = now;
    waiting = true;
    clearTimeout(settle);
    if (fast) {
      requestFrame(at, w / 2, h / 2);
      settle = setTimeout(() => requestFrame(at, w, h), 160);
    } else {
      requestFrame(at, w, h);
    }
  });

  function draw(image: CanvasImageSource | null, at: number) {
    if (!canvas) return;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    canvas.width = Math.round(fit.w * dpr);
    canvas.height = Math.round(fit.h * dpr);
    const g = canvas.getContext('2d')!;
    if (image) {
      g.drawImage(image, 0, 0, canvas.width, canvas.height);
      return;
    }
    // Demo picture for checking the layout in a browser.
    const grad = g.createLinearGradient(0, 0, 0, canvas.height);
    grad.addColorStop(0, '#2d1b24');
    grad.addColorStop(1, '#1a1016');
    g.fillStyle = grad;
    g.fillRect(0, 0, canvas.width, canvas.height);
    const line = project?.lyrics.find((l) => at >= l.start && at < l.end);
    if (line) {
      g.fillStyle = '#fff';
      g.font = `800 ${Math.round(canvas.height * 0.075)}px 'Segoe UI', sans-serif`;
      g.textAlign = 'center';
      g.fillText(line.name, canvas.width / 2, canvas.height * 0.82);
    }
  }

  onMount(() => {
    void streamUrl().then((url) => (stream = url));
    let latest = 0;
    const stop = onFrame((event) => {
      if (event.id < latest) return;
      latest = event.id;
      waiting = false;
      if (event.ms > 0) renderMs = event.ms;
      error = event.error;
      if (event.error) return;
      if (!inTauri) draw(null, event.at);
    });
    return () => { stop.then((f) => f()); };
  });
</script>

<div class="viewer" bind:clientWidth={boxWidth} bind:clientHeight={boxHeight}>
  {#if project}
    <div class="frame" style:width="{fit.w}px" style:height="{fit.h}px">
      {#if stream}<img class="live" src={stream} alt="Program monitor" draggable="false" />
      {:else}<canvas bind:this={canvas} aria-label="Program monitor"></canvas>{/if}
      {#if error}<p class="error">{error}</p>{/if}
    </div>
    {#if !playing}<span class="stat mono" class:busy={waiting}>{renderMs === null ? 'Rendering…' : `${renderMs} ms`}</span>{/if}
  {:else}
    <div class="idle"><IdleGoo /><p class="empty">Open a project to see it here.</p></div>
  {/if}
</div>

<style>
  .viewer { flex: 1; min-height: 0; position: relative; display: flex; align-items: center; justify-content: center; background: #050506; }
  .frame { position: relative; background: #000; border-radius: 2px; overflow: hidden; box-shadow: 0 0 0 1px #0c0c0d; }
  canvas, .live { display: block; width: 100%; height: 100%; }
  .live { object-fit: contain; }
  .error { position: absolute; inset: auto 8px 8px; margin: 0; padding: 8px 10px; border-radius: 4px; background: rgba(40, 10, 18, .9); color: #f6c9d6; white-space: pre-wrap; max-height: 50%; overflow: auto; user-select: text; }
  .idle { position: absolute; inset: 0; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 10px; }
  .empty { color: var(--muted); margin: 0; }
  .stat { position: absolute; right: 10px; bottom: 6px; font-size: 10px; color: #6f6c73; }
  .stat.busy { color: var(--rose); }
</style>
