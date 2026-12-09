<script lang="ts">
  import IdleGoo from './IdleGoo.svelte';
  import { onMount } from 'svelte';
  import { inTauri, mediaUrl, nativePlan, onFrame, requestFrame, streamUrl, type NativePlan, type ProjectView } from './api';

  let {
    project,
    playhead = $bindable(0),
    playing = false,
    fast = false,
    onend,
    refresh = 0,
    size = $bindable({ w: 0, h: 0 }),
  }: { project: ProjectView | null; playhead: number; playing?: boolean; fast?: boolean; onend?: () => void; refresh?: number; size?: { w: number; h: number } } = $props();

  let boxWidth = $state(0);
  let boxHeight = $state(0);
  let canvas: HTMLCanvasElement | undefined = $state();
  let renderMs = $state<number | null>(null);
  let error = $state<string | null>(null);
  let waiting = $state(false);

  // ---- Fast playback: the WebView plays the source files itself ----
  let plan = $state<NativePlan | null>(null);
  let native = $state(false);
  let videos = $state<HTMLVideoElement[]>([]);
  let shown = $state(0);
  let caption = $state('');
  const urls = new Map<string, string>();
  const sounds = new Map<string, HTMLAudioElement>();
  let raf = 0;
  const url = async (path: string) => { if (!urls.has(path)) urls.set(path, await mediaUrl(path)); return urls.get(path)!; };

  async function startNative() {
    const p = await nativePlan();
    if (!p || !p.segments.length || !playing) return;
    plan = p;
    for (const path of new Set([...p.segments.map((s) => s.path), ...p.sounds.map((s) => s.path)])) await url(path);
    native = true;
    const t0 = playhead, began = performance.now();
    const loaded = ['', ''];
    const load = (v: HTMLVideoElement, k: number, path: string, at: number) => {
      const src = urls.get(path)!;
      if (loaded[k] !== src) { loaded[k] = src; v.src = src; }
      if (Math.abs(v.currentTime - at) > 0.25) v.currentTime = at;
    };
    const tick = () => {
      if (!playing || !plan) return;
      const t = t0 + (performance.now() - began) / 1000;
      if (t >= plan.duration) { playhead = plan.duration; stopNative(); onend?.(); return; }
      playhead = t;
      const i = plan.segments.findIndex((s) => t >= s.start && t < s.end);
      const seg = plan.segments[i];
      const [a, b] = videos;
      if (seg && a && b) {
        const cur = shown === 0 ? a : b, other = shown === 0 ? b : a, k = shown, ok = 1 - shown;
        const target = seg.source + (t - seg.start) * seg.speed;
        if (loaded[k] !== urls.get(seg.path) && loaded[ok] === urls.get(seg.path)) {
          // The next piece was preloaded in the other player: swap.
          shown = ok; cur.pause();
          if (Math.abs(other.currentTime - target) > 0.25) other.currentTime = target;
          other.playbackRate = seg.speed; other.muted = !plan.video_sound; void other.play().catch(() => {});
        } else {
          load(cur, k, seg.path, target);
          cur.playbackRate = seg.speed; cur.muted = !plan.video_sound;
          if (cur.paused) void cur.play().catch(() => {});
          const next = plan.segments[i + 1];
          if (next && next.path !== seg.path && next.start - t < 1.5) { load(other, ok, next.path, next.source); other.pause(); }
        }
      } else {
        a?.pause(); b?.pause(); shown = -1;
      }
      if (seg && shown === -1) shown = 0;
      for (const snd of plan.sounds) {
        let el = sounds.get(snd.path + snd.start);
        if (!el) { el = new Audio(urls.get(snd.path)); sounds.set(snd.path + snd.start, el); }
        const on = t >= snd.start && t < snd.start + snd.length;
        if (on) {
          const at = snd.source + (t - snd.start) * snd.speed;
          el.volume = Math.min(1, Math.max(0, snd.volume)); el.playbackRate = snd.speed;
          if (Math.abs(el.currentTime - at) > 0.25) el.currentTime = at;
          if (el.paused) void el.play().catch(() => {});
        } else if (!el.paused) el.pause();
      }
      const line = plan.captions.find((c) => t >= c.start && t < c.end);
      caption = line ? (plan.look.uppercase ? line.text.toUpperCase() : line.text) : '';
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
  }
  function stopNative() {
    cancelAnimationFrame(raf);
    for (const v of videos) v?.pause();
    for (const el of sounds.values()) el.pause();
    native = false; caption = '';
  }
  $effect(() => {
    if (playing && fast && (inTauri || (globalThis as { __demoPlan?: unknown }).__demoPlan)) void startNative();
    else if (!playing && native) stopNative();
  });
  const captionStyle = $derived.by(() => {
    if (!plan) return '';
    const L = plan.look, k = fit.h / Math.max(1, L.height);
    const pos = L.vertical === 'top' ? `top:${L.margin * k}px` : L.vertical === 'middle' ? 'top:50%;transform:translateY(-50%)' : `bottom:${L.margin * k}px`;
    const stroke = L.outline > 0 ? `-webkit-text-stroke:${L.outline * k}px ${L.outline_color};paint-order:stroke fill;` : '';
    return `font-size:${L.size * k}px;font-weight:${L.bold ? 800 : 500};font-style:${L.italic ? 'italic' : 'normal'};color:${L.color};${stroke}${pos}`;
  });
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
      <!-- svelte-ignore a11y_media_has_caption -->
      <video class="native" class:on={native && shown === 0} bind:this={videos[0]} playsinline preload="auto"></video>
      <!-- svelte-ignore a11y_media_has_caption -->
      <video class="native" class:on={native && shown === 1} bind:this={videos[1]} playsinline preload="auto"></video>
      {#if native && caption}<div class="cap" style={captionStyle}>{caption}</div>{/if}
      {#if stream}<img class="live" class:hidden={native} src={stream} alt="Program monitor" draggable="false" />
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
  .hidden { visibility: hidden; }
  .native { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; background: #000; visibility: hidden; }
  .native.on { visibility: visible; }
  .cap { position: absolute; left: 4%; right: 4%; text-align: center; line-height: 1.15; text-shadow: 0 2px 6px rgba(0, 0, 0, .45); white-space: pre-wrap; pointer-events: none; font-family: 'Inter Variable', 'Segoe UI', sans-serif; }
  .error { position: absolute; inset: auto 8px 8px; margin: 0; padding: 8px 10px; border-radius: 4px; background: rgba(40, 10, 18, .9); color: #f6c9d6; white-space: pre-wrap; max-height: 50%; overflow: auto; user-select: text; }
  .idle { position: absolute; inset: 0; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 10px; }
  .empty { color: var(--muted); margin: 0; }
  .stat { position: absolute; right: 10px; bottom: 6px; font-size: 10px; color: #6f6c73; }
  .stat.busy { color: var(--rose); }
</style>
