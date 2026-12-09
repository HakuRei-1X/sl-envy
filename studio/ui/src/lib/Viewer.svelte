<script lang="ts">
  import IdleGoo from './IdleGoo.svelte';
  import { onMount, untrack } from 'svelte';
  import { inTauri, mediaUrl, nativePlan, onFrame, requestFrame, streamUrl, type NativePlan, type ProjectView } from './api';
  import { frameFx } from './fastfx';

  let {
    project,
    playhead = $bindable(0),
    playing = false,
    scrubbing = false,
    fast = false,
    onend,
    refresh = 0,
    size = $bindable({ w: 0, h: 0 }),
  }: { project: ProjectView | null; playhead: number; playing?: boolean; scrubbing?: boolean; fast?: boolean; onend?: () => void; refresh?: number; size?: { w: number; h: number } } = $props();

  let boxWidth = $state(0);
  let boxHeight = $state(0);
  let canvas: HTMLCanvasElement | undefined = $state();
  let renderMs = $state<number | null>(null);
  let error = $state<string | null>(null);
  let waiting = $state(false);

  // ---- Fast playback: the WebView plays the source files itself ----
  // The <video> elements show the edit while it plays and while you scrub;
  // the exact FFmpeg still takes over once the picture settles.
  let plan = $state<NativePlan | null>(null);
  let native = $state(false);
  let scrub = $state(false);
  let videos = $state<HTMLVideoElement[]>([]);
  let shown = $state(0);
  let urls = $state<Record<string, string>>({});
  const sounds = new Map<string, HTMLAudioElement>();
  const loaded = ['', ''];
  let raf = 0;
  const live = $derived(native || scrub);
  const canNative = $derived(fast && (inTauri || !!(globalThis as { __demoPlan?: unknown }).__demoPlan));

  async function loadPlan() {
    const p = await nativePlan();
    if (!p) { plan = null; return null; }
    const missing = [...new Set([...p.segments.map((s) => s.path), ...p.sounds.map((s) => s.path), ...(p.images ?? []).map((i) => i.path)])].filter((x) => !(x in urls));
    if (missing.length) {
      const got = await Promise.all(missing.map(async (x) => [x, await mediaUrl(x)] as const));
      urls = { ...urls, ...Object.fromEntries(got) };
    }
    if (JSON.stringify(plan) !== JSON.stringify(p)) plan = p;
    return plan;
  }
  // Keep the plan current while paused so scrubbing can use the videos.
  $effect(() => {
    void refresh; void project;
    if (canNative && project?.clips.length) void loadPlan();
  });

  const segAt = (p: NativePlan, t: number) => p.segments.findIndex((s) => t >= s.start && t < s.end);
  const srcAt = (s: NativePlan['segments'][number], t: number) => s.source + (t - s.start) * s.speed;
  function load(v: HTMLVideoElement, k: number, path: string, at: number, force = false) {
    const src = urls[path];
    if (!src) return;
    if (loaded[k] !== src) { loaded[k] = src; v.src = src; v.currentTime = at; return; }
    if (Math.abs(v.currentTime - at) > (force ? 0.04 : 0.5)) v.currentTime = at;
  }

  async function startNative() {
    const p = plan && !scrub ? plan : await loadPlan();
    if (!p || !p.segments.length || !playing) return;
    cancelAnimationFrame(raf);
    native = true;
    let t = playhead, last = performance.now(), stall = 0, current = -1, lastSeek = 0, written = t, seen = plan;
    const now = () => performance.now();
    const player = (k: number) => videos[k];
    let tried = 0;
    const start = (v: HTMLVideoElement) => {
      // A broken file or a refused play() must not be retried every frame.
      if (!v.paused || v.error || now() - tried < 500) return;
      tried = now();
      void v.play().catch((e) => { if (e?.name === 'NotAllowedError') { v.muted = true; void v.play().catch(() => {}); } });
    };
    const tick = () => {
      if (!playing || !plan) return;
      const at = performance.now();
      const dt = Math.min(0.1, (at - last) / 1000);
      last = at;
      // Dragged the playhead (or the plan changed under us): jump there and keep playing.
      if (Math.abs(playhead - written) > 0.04 || plan !== seen) { if (Math.abs(playhead - written) > 0.04) t = Math.min(playhead, plan.duration); current = -1; seen = plan; }
      if (scrubbing) {
        // While the playhead is held, show that frame live and hold the clock.
        t = Math.min(playhead, plan.duration);
        const si = segAt(plan, t);
        const sg = plan.segments[si];
        if (sg && videos[0] && videos[1]) {
          const k = shown < 0 ? 0 : shown;
          videos[k].pause();
          for (const el of sounds.values()) el.pause();
          shown = k;
          if (loaded[k] !== urls[sg.path] && loaded[1 - k] === urls[sg.path]) shown = 1 - k;
          load(videos[shown], shown, sg.path, srcAt(sg, t), true);
        } else shown = -1;
        written = t; last = at; raf = requestAnimationFrame(tick);
        return;
      }
      const i = segAt(plan, t);
      const seg = plan.segments[i];
      let advanced = false;
      if (seg && videos[0] && videos[1]) {
        if (i !== current) {
          // A new piece: keep going if it continues the same file, swap to
          // the preloaded player, or seek once.
          const prev = plan.segments[current];
          const k = shown < 0 ? 0 : shown;
          const contiguous = prev && prev.path === seg.path && Math.abs(srcAt(prev, seg.start) - seg.source) < 0.08 && loaded[k] === urls[seg.path];
          if (!contiguous) {
            const o = 1 - k;
            if (loaded[o] === urls[seg.path] && Math.abs(player(o).currentTime - srcAt(seg, t)) < 0.15) { player(k).pause(); shown = o; }
            else { shown = k; load(player(k), k, seg.path, srcAt(seg, t), true); }
          } else shown = k;
          current = i;
        }
        const cur = player(shown);
        cur.playbackRate = Math.min(16, Math.max(0.0625, seg.speed)); if (!plan.video_sound) cur.muted = true;
        start(cur);
        // The video is the clock while it plays smoothly.
        if (!cur.seeking && !cur.paused && cur.readyState >= 2) {
          const vt = seg.start + (cur.currentTime - seg.source) / seg.speed;
          if (vt >= t - 0.02 && vt <= seg.end + 0.1) { t = vt; advanced = true; }
          else if (vt < t - 0.5 && at - lastSeek > 1000) { lastSeek = at; cur.currentTime = srcAt(seg, t); }
        }
        // Preload the next piece of another file in the idle player.
        const next = plan.segments[i + 1];
        const o = 1 - shown;
        if (next && next.start - t < 2 && !(next.path === seg.path && Math.abs(srcAt(seg, next.start) - next.source) < 0.08)) {
          if (loaded[o] !== urls[next.path] || Math.abs(player(o).currentTime - next.source) > 0.3) { load(player(o), o, next.path, next.source, true); }
          player(o).pause();
        }
      } else {
        videos[0]?.pause(); videos[1]?.pause(); shown = -1; current = -1;
        t += dt; advanced = true;
      }
      // Never freeze: if the video can't keep up for a moment, the clock goes on.
      stall = advanced ? 0 : stall + dt;
      if (!advanced && stall > 0.4) t += dt;
      if (t >= plan.duration) { playhead = plan.duration; stopNative(); onend?.(); return; }
      playhead = t; written = t;
      for (const snd of plan.sounds) {
        let el = sounds.get(snd.path + snd.start);
        if (!el) { el = new Audio(urls[snd.path]); el.preload = 'auto'; sounds.set(snd.path + snd.start, el); }
        const on = t >= snd.start && t < snd.start + snd.length;
        if (on) {
          const at = snd.source + (t - snd.start) * snd.speed;
          el.volume = Math.min(1, Math.max(0, snd.volume)); el.playbackRate = snd.speed;
          if (Math.abs(el.currentTime - at) > 0.3) el.currentTime = at;
          if (el.paused) void el.play().catch(() => {});
        } else if (!el.paused) el.pause();
      }
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
  }
  function stopNative() {
    cancelAnimationFrame(raf);
    for (const v of videos) v?.pause();
    for (const el of sounds.values()) el.pause();
    // Keep the video picture up until the exact still for this spot arrives.
    if (native) scrub = true;
    native = false;
  }
  $effect(() => {
    // untrack: startNative reads the playhead, which must not restart playback.
    if (playing && canNative) untrack(() => void startNative());
    else if (!playing && native) stopNative();
  });
  // Scrubbing: seek the video straight to the spot for an instant, sharp picture.
  $effect(() => {
    const t = playhead;
    if (!canNative) { scrub = false; return; }
    if (playing || !plan || !videos[0]) return;
    const i = segAt(plan, t);
    if (i < 0) { scrub = false; return; }
    const seg = plan.segments[i];
    shown = 0;
    load(videos[0], 0, seg.path, srcAt(seg, t), true);
    scrub = true;
  });
  const caption = $derived.by(() => {
    if (!plan || !live) return '';
    const t = playhead;
    const line = plan.captions.find((c) => t >= c.start && t < c.end);
    return line ? (plan.look.uppercase ? line.text.toUpperCase() : line.text) : '';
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

  const fx = $derived(plan && live ? frameFx(plan, playhead, fit.w, fit.h, project?.fps || 30) : null);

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
    const quick = now - lastChange < 140;
    lastChange = now;
    waiting = true;
    clearTimeout(settle);
    if (canNative && plan) {
      settle = setTimeout(() => requestFrame(at, w, h), quick ? 140 : 0);
    } else if (quick) {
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
      if (event.error) { scrub = false; return; }
      if (scrub && !playing && Math.abs(event.at - playhead) < 1e-4) scrub = false;
      if (!inTauri) draw(null, event.at);
    });
    return () => { stop.then((f) => f()); };
  });
</script>

<div class="viewer" bind:clientWidth={boxWidth} bind:clientHeight={boxHeight}>
  {#if project}
    <div class="frame" style:width="{fit.w}px" style:height="{fit.h}px">
      <div class="layer" style:filter={fx?.filter || null} style:transform={fx?.transform ?? null}>
        <!-- svelte-ignore a11y_media_has_caption -->
        <video class="native" class:on={live && shown === 0} bind:this={videos[0]} playsinline preload="auto"></video>
        <!-- svelte-ignore a11y_media_has_caption -->
        <video class="native" class:on={live && shown === 1} bind:this={videos[1]} playsinline preload="auto"></video>
      </div>
      {#if fx}
        {#if fx.tone}<div class="wash" style:background={fx.tone}></div>{/if}
        {#if fx.vignette > 0.005}<div class="wash" style:background="radial-gradient(ellipse at center, transparent {Math.round(70 - 40 * fx.vignette)}%, rgba(0,0,0,{(0.9 * fx.vignette).toFixed(2)}) 100%)"></div>{/if}
        {#each fx.images as im, i (i)}{#if urls[im.path]}<img class="overlay" src={urls[im.path]} alt="" style={im.style} />{/if}{/each}
        {#if fx.flash > 0.003}<div class="wash" style:background="#fff" style:opacity={fx.flash}></div>{/if}
        {#each fx.bars as b, i (i)}<div class="bar top" style:height="{b.top}px"></div><div class="bar bottom" style:height="{b.bottom}px"></div>{/each}
      {/if}
      {#if live && caption}<div class="cap" style={captionStyle}>{caption}</div>{/if}
      {#if stream}<img class="live" class:hidden={live} src={stream} alt="Program monitor" draggable="false" />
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
  .layer { position: absolute; inset: 0; transform-origin: 50% 50%; }
  .wash, .bar { position: absolute; left: 0; right: 0; pointer-events: none; }
  .wash { inset: 0; }
  .bar { background: #000; }
  .bar.top { top: 0; }
  .bar.bottom { bottom: 0; }
  .overlay { position: absolute; height: auto; pointer-events: none; }
  .native { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; background: #000; visibility: hidden; }
  .native.on { visibility: visible; }
  .cap { position: absolute; left: 4%; right: 4%; text-align: center; line-height: 1.15; text-shadow: 0 2px 6px rgba(0, 0, 0, .45); white-space: pre-wrap; pointer-events: none; font-family: 'Inter Variable', 'Segoe UI', sans-serif; }
  .error { position: absolute; inset: auto 8px 8px; margin: 0; padding: 8px 10px; border-radius: 4px; background: rgba(40, 10, 18, .9); color: #f6c9d6; white-space: pre-wrap; max-height: 50%; overflow: auto; user-select: text; }
  .idle { position: absolute; inset: 0; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 10px; }
  .empty { color: var(--muted); margin: 0; }
  .stat { position: absolute; right: 10px; bottom: 6px; font-size: 10px; color: #6f6c73; }
  .stat.busy { color: var(--rose); }
</style>
