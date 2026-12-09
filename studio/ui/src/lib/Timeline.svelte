<script lang="ts">
  import type { Item, ProjectView } from './api';
  import { shortTime } from './time';

  let { project, playhead = $bindable(0) }: { project: ProjectView | null; playhead: number } = $props();

  const RULER = 24;
  type Lane = { id: string; name: string; height: number; items: Item[]; fill: string; text: string };
  const lanes = $derived.by<Lane[]>(() => {
    if (!project) return [];
    const list: Lane[] = [{ id: 'V1', name: 'Video', height: 50, items: project.clips, fill: '#2b5f8f', text: '#eaf2fa' }];
    if (project.images.length) list.push({ id: 'I1', name: 'Images', height: 30, items: project.images, fill: '#5a4a86', text: '#efeaff' });
    list.push({ id: 'T1', name: 'Lyrics', height: 34, items: project.lyrics, fill: '#6e263d', text: '#fbe9ef' });
    list.push({ id: 'A1', name: 'Music', height: 56, items: project.audio, fill: '#2f7a53', text: '#e6f7ec' });
    return list;
  });

  let width = $state(0);
  let height = $state(0);
  let canvas: HTMLCanvasElement | undefined = $state();
  let zoom = $state(0); // pixels per second, 0 = fit
  let scroll = $state(0); // seconds at the left edge

  const duration = $derived(Math.max(project?.duration ?? 0, 1));
  const fitZoom = $derived(width > 0 ? (width - 16) / duration : 10);
  const pps = $derived(zoom > 0 ? zoom : fitZoom);
  const maxScroll = $derived(Math.max(0, duration - (width - 16) / pps));

  const x = (t: number) => (t - scroll) * pps;
  const timeAt = (px: number) => Math.min(duration, Math.max(0, px / pps + scroll));

  function tickStep(): number {
    for (const step of [0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300]) if (step * pps >= 70) return step;
    return 600;
  }

  function roundRect(g: CanvasRenderingContext2D, x0: number, y0: number, w: number, h: number, r: number) {
    g.beginPath();
    g.roundRect(x0, y0, Math.max(w, 1), h, Math.min(r, w / 2));
  }

  $effect(() => {
    if (!canvas || width === 0 || height === 0) return;
    const dpr = window.devicePixelRatio || 1;
    canvas.width = Math.round(width * dpr);
    canvas.height = Math.round(height * dpr);
    const g = canvas.getContext('2d')!;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, width, height);
    if (!project) return;
    void scroll; void pps; void playhead;

    // Lane backgrounds
    let y = RULER;
    for (const lane of lanes) {
      g.fillStyle = '#1c1c1f';
      g.fillRect(0, y, width, lane.height);
      g.fillStyle = '#111113';
      g.fillRect(0, y + lane.height - 1, width, 1);
      y += lane.height;
    }
    const bottom = y;

    // Beat grid: every fourth beat (a bar) is stronger.
    project.beats.forEach((beat, i) => {
      const bx = x(beat);
      if (bx < -1 || bx > width + 1) return;
      g.fillStyle = i % 4 === 0 ? 'rgba(233,162,187,.22)' : 'rgba(233,162,187,.08)';
      g.fillRect(Math.round(bx), RULER, 1, bottom - RULER);
    });

    // Items
    y = RULER;
    g.font = '11px "Segoe UI", sans-serif';
    g.textBaseline = 'top';
    for (const lane of lanes) {
      for (const item of lane.items) {
        const x0 = x(item.start);
        const x1 = x(item.end);
        if (x1 < 0 || x0 > width) continue;
        const top = y + 4;
        const h = lane.height - 8;
        roundRect(g, x0 + 1, top, x1 - x0 - 2, h, 4);
        g.fillStyle = lane.fill;
        g.fill();
        if (x1 - x0 > 24) {
          g.save();
          g.beginPath();
          g.rect(x0 + 1, top, x1 - x0 - 2, h);
          g.clip();
          g.fillStyle = lane.text;
          g.fillText(item.name, Math.max(x0, 0) + 7, top + 5);
          g.restore();
        }
      }
      y += lane.height;
    }

    // Ruler
    g.fillStyle = '#19191b';
    g.fillRect(0, 0, width, RULER);
    g.fillStyle = '#111113';
    g.fillRect(0, RULER - 1, width, 1);
    const step = tickStep();
    g.font = '10px "Cascadia Mono", Consolas, monospace';
    g.textBaseline = 'middle';
    for (let t = Math.floor(scroll / step) * step; t <= duration; t += step) {
      const tx = x(t);
      if (tx > width) break;
      g.fillStyle = '#2f2f34';
      g.fillRect(Math.round(tx), 0, 1, RULER);
      g.fillStyle = '#a7a4ab';
      g.fillText(shortTime(t), tx + 4, RULER / 2);
    }

    // Playhead
    const px = Math.round(x(playhead));
    g.save();
    g.shadowColor = 'rgba(233,162,187,.8)';
    g.shadowBlur = 8;
    g.fillStyle = '#e9a2bb';
    g.fillRect(px - 1, 0, 2, bottom);
    g.beginPath();
    g.moveTo(px - 6, 0);
    g.lineTo(px + 6, 0);
    g.lineTo(px, 8);
    g.fill();
    g.restore();
  });

  let dragging = false;
  function scrubTo(event: PointerEvent) {
    const rect = canvas!.getBoundingClientRect();
    playhead = timeAt(event.clientX - rect.left);
  }
  function down(event: PointerEvent) {
    if (event.button !== 0 || !project) return;
    dragging = true;
    canvas!.setPointerCapture(event.pointerId);
    scrubTo(event);
  }
  function move(event: PointerEvent) {
    if (dragging) scrubTo(event);
  }
  function up() { dragging = false; }

  function wheel(event: WheelEvent) {
    if (!project) return;
    event.preventDefault();
    if (event.ctrlKey || event.metaKey) {
      const rect = canvas!.getBoundingClientRect();
      const at = timeAt(event.clientX - rect.left);
      const next = Math.min(400, Math.max(fitZoom, pps * Math.exp(-event.deltaY * 0.0015)));
      zoom = next <= fitZoom * 1.001 ? 0 : next;
      scroll = Math.min(Math.max(0, at - (event.clientX - rect.left) / next), Math.max(0, duration - (width - 16) / next));
    } else {
      const delta = (Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY) / pps;
      scroll = Math.min(maxScroll, Math.max(0, scroll + delta));
    }
  }

  export function stepFrames(frames: number) {
    if (!project) return;
    playhead = Math.min(duration, Math.max(0, playhead + frames / (project.fps || 30)));
  }
</script>

<div class="timeline">
  <div class="heads">
    <div style:height="{RULER}px"></div>
    {#each lanes as lane (lane.id)}
      <div class="head" style:height="{lane.height}px"><b>{lane.id}</b><span>{lane.name}</span></div>
    {/each}
  </div>
  <div class="area" bind:clientWidth={width} bind:clientHeight={height}>
    <canvas
      bind:this={canvas}
      aria-label="Timeline. Drag to move the playhead, Ctrl and wheel to zoom."
      onpointerdown={down}
      onpointermove={move}
      onpointerup={up}
      onpointercancel={up}
      onwheel={wheel}
    ></canvas>
    {#if !project}<p class="empty">No project open</p>{/if}
  </div>
</div>

<style>
  .timeline { flex: 1; min-height: 0; display: flex; }
  .heads { width: 110px; flex: none; background: var(--panel-2); border-right: 1px solid var(--hair); }
  .head { display: flex; align-items: center; gap: 8px; padding: 0 10px; border-bottom: 1px solid var(--hair); }
  .head b { font-size: 11px; }
  .head span { color: var(--muted); }
  .area { flex: 1; min-width: 0; position: relative; overflow: hidden; }
  canvas { position: absolute; inset: 0; width: 100%; height: 100%; cursor: text; touch-action: none; }
  .empty { position: absolute; inset: 0; display: grid; place-items: center; margin: 0; color: var(--muted); pointer-events: none; }
</style>
