<script lang="ts">
  import { untrack } from 'svelte';
  import { drag as dragTo, waveform, type Edit, type Handle, type Item, type ItemId, type ProjectView, type Wave } from './api';
  import { shortTime, timecode } from './time';

  let {
    project,
    playhead = $bindable(0),
    selected = $bindable(null),
    scrubbing = $bindable(false),
    tool = 'select',
    snap = true,
    snapBeats = false,
    onedit,
    ondropfiles,
    oncontext,
  }: {
    project: ProjectView | null;
    playhead: number;
    selected: ItemId | null;
    scrubbing?: boolean;
    tool?: 'select' | 'blade';
    snap?: boolean;
    snapBeats?: boolean;
    onedit: (edit: Edit) => void;
    ondropfiles?: (paths: string[], at: number) => void;
    oncontext?: (info: { x: number; y: number; at: number; item: ItemId | null }) => void;
  } = $props();
  let dropAt = $state<number | null>(null);
  const dragged = (e: DragEvent) => e.dataTransfer?.types.includes('application/x-slenvy-paths');

  const RULER = 24;
  type Placed = { item: Item; row: number };
  type Lane = { id: string; name: string; top: number; height: number; rowHeight: number; placed: Placed[]; fill: string; text: string };

  /// Rows: clips use their track; other items take the first free row.
  function pack(items: Item[], byTrack: boolean): { placed: Placed[]; rows: number } {
    if (byTrack) {
      const rows = Math.min(8, Math.max(1, ...items.map((i) => i.track + 1)));
      return { placed: items.map((item) => ({ item, row: Math.min(item.track, 7) })), rows };
    }
    const ends: number[] = [];
    const placed = [...items].sort((a, b) => a.start - b.start).map((item) => {
      let row = ends.findIndex((end) => end <= item.start + 1e-6);
      if (row < 0) { row = ends.length; ends.push(item.end); } else ends[row] = item.end;
      return { item, row };
    });
    return { placed, rows: Math.max(1, ends.length) };
  }

  const lanes = $derived.by<Lane[]>(() => {
    if (!project) return [];
    type Spec = [string, string, Item[], boolean, number, string, string];
    const spec: Spec[] = [
      ['V1', 'Video', project.clips, true, 44, '#2b5f8f', '#eaf2fa'],
      ...(project.effects.length ? [['FX', 'Impacts', project.effects, false, 22, '#8a5a1e', '#fff1dc'] as Spec] : []),
      ...(project.images.length ? [['I1', 'Images', project.images, false, 26, '#5a4a86', '#efeaff'] as [string, string, Item[], boolean, number, string, string]] : []),
      ['T1', 'Lyrics', project.lyrics, false, 28, '#6e263d', '#fbe9ef'],
      ['A1', 'Music', project.audio, false, 44, '#2f7a53', '#e6f7ec'],
    ];
    let top = RULER;
    return spec.map(([id, name, items, byTrack, rowHeight, fill, text]) => {
      const { placed, rows } = pack(items, byTrack);
      const height = rows * rowHeight + 6;
      const lane = { id, name, top, height, rowHeight, placed, fill, text };
      top += height;
      return lane;
    });
  });

  // Waveform peaks by source path, fetched once per file.
  // Raw state: peaks are read in tight loops and must not go through proxies.
  let waves = $state.raw<Record<string, Wave | null>>({});
  $effect(() => {
    if (!project) return;
    const paths = new Set([...project.clips, ...project.audio].flatMap((i) => (i.wave ? [i.wave.path] : [])));
    untrack(() => {
      for (const path of paths) {
        if (path in waves) continue;
        waves = { ...waves, [path]: null };
        waveform(path).then((wave) => (waves = { ...waves, [path]: wave })).catch(() => {});
      }
    });
  });

  /// Draws an item's waveform inside its box, like the current editor:
  /// one bar per pixel column, the loudest peak in that column.
  function paintWave(g: CanvasRenderingContext2D, item: Item, start: number, end: number, x0: number, x1: number, top: number, h: number, color: string) {
    const ref = item.wave;
    const wave = ref ? waves[ref.path] : null;
    if (!ref || !wave || end <= start) return;
    // A left trim moves the source window with the edge; a move keeps it.
    const resized = Math.abs((end - start) - (item.end - item.start)) > 1e-6;
    const from = resized ? Math.max(0, ref.from + (start - item.start) * ref.rate) : ref.from;
    const mid = top + h / 2;
    const span = h * 0.46;
    g.fillStyle = color;
    for (let px = Math.max(Math.floor(x0) + 1, 0); px < Math.min(Math.ceil(x1) - 1, width); px++) {
      const t0 = from + (timeAt(px) - start) * ref.rate;
      const t1 = from + (timeAt(px + 1) - start) * ref.rate;
      const a = Math.max(0, Math.floor(t0 * wave.pps));
      const b = Math.min(wave.peaks.length, Math.max(a + 1, Math.floor(t1 * wave.pps)));
      let peak = 0;
      for (let i = a; i < b; i++) if (wave.peaks[i] > peak) peak = wave.peaks[i];
      const level = Math.max(0.5, Math.sqrt(peak / 100) * span);
      g.fillRect(px, mid - level, 1, level * 2);
    }
  }

  let width = $state(0);
  let height = $state(0);
  let canvas: HTMLCanvasElement | undefined = $state();
  let zoom = $state(0); // pixels per second, 0 = fit
  let scroll = $state(0); // seconds at the left edge
  let override = $state<{ id: ItemId; start: number; end: number; snapped: [number, string] | null } | null>(null);
  let tipX = $state(0);
  let hoverCursor = $state('default');

  const duration = $derived(Math.max(project?.duration ?? 0, 1));
  const fitZoom = $derived(width > 0 ? (width - 16) / duration : 10);
  const pps = $derived(zoom > 0 ? zoom : fitZoom);
  const maxScroll = $derived(Math.max(0, duration + 10 - (width - 16) / pps));

  const x = (t: number) => (t - scroll) * pps;
  const timeAt = (px: number) => Math.max(0, px / pps + scroll);
  const same = (a: ItemId | null, b: ItemId | null) => !!a && !!b && a.kind === b.kind && a.index === b.index;

  function tickStep(): number {
    for (const step of [0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300]) if (step * pps >= 70) return step;
    return 600;
  }

  function box(lane: Lane, placed: Placed) {
    const moving = override && same(override.id, placed.item.id) ? override : null;
    const start = moving ? moving.start : placed.item.start;
    const end = moving ? moving.end : placed.item.end;
    const top = lane.top + 3 + placed.row * lane.rowHeight;
    return { x0: x(start), x1: x(end), top, h: lane.rowHeight - 4 };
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
    // The playhead is a separate layer, so playback doesn't repaint the lanes.
    void scroll; void pps; void override; void selected; void waves;

    // The timeline's own floor, then each lane in its colour.
    g.fillStyle = '#121215';
    g.fillRect(0, RULER, width, height - RULER);
    for (const lane of lanes) {
      g.fillStyle = lane.fill + '1f';
      g.fillRect(0, lane.top, width, lane.height);
      g.fillStyle = lane.fill + '66';
      g.fillRect(0, lane.top, width, 1);
      g.fillStyle = 'rgba(0, 0, 0, .45)';
      g.fillRect(0, lane.top + lane.height - 1, width, 1);
    }
    // Gaps between video clips: hatched, so empty space reads as empty.
    const video = lanes.find((l) => l.id === 'V1');
    if (video && project.clips.length) {
      const spans = project.clips.map((c) => [c.start, c.end]).sort((a, b) => a[0] - b[0]);
      let tail = 0;
      const hole = (a: number, b: number) => {
        const x0 = Math.max(0, x(a)), x1 = Math.min(width, x(b));
        if (x1 - x0 < 2) return;
        g.save();
        g.beginPath(); g.rect(x0, video.top + 2, x1 - x0, video.height - 4); g.clip();
        g.fillStyle = 'rgba(0, 0, 0, .35)'; g.fillRect(x0, video.top + 2, x1 - x0, video.height - 4);
        g.strokeStyle = 'rgba(255, 255, 255, .09)'; g.lineWidth = 1;
        for (let hx = x0 - video.height; hx < x1; hx += 8) { g.beginPath(); g.moveTo(hx, video.top + video.height); g.lineTo(hx + video.height, video.top); g.stroke(); }
        g.restore();
      };
      for (const [a, b] of spans) { if (a - tail > 0.02) hole(tail, a); tail = Math.max(tail, b); }
    }
    const bottom = lanes.length ? lanes[lanes.length - 1].top + lanes[lanes.length - 1].height : RULER;

    // Beat grid: every fourth beat (a bar) is stronger.
    project.beats.forEach((beat, i) => {
      const bx = x(beat);
      if (bx < -1 || bx > width + 1) return;
      g.fillStyle = i % 4 === 0 ? 'rgba(233,162,187,.22)' : 'rgba(233,162,187,.08)';
      g.fillRect(Math.round(bx), RULER, 1, bottom - RULER);
    });

    g.font = '11px "Segoe UI", sans-serif';
    g.textBaseline = 'top';
    for (const lane of lanes) {
      for (const placed of lane.placed) {
        const { x0, x1, top, h } = box(lane, placed);
        if (x1 < 0 || x0 > width) continue;
        const w = Math.max(x1 - x0 - 2, 1);
        g.beginPath();
        g.roundRect(x0 + 1, top, w, h, Math.min(4, w / 2));
        g.fillStyle = lane.fill;
        g.globalAlpha = placed.item.id ? 1 : 0.75;
        g.fill();
        g.globalAlpha = 1;
        if (placed.item.wave) {
          const moving = override && same(override.id, placed.item.id) ? override : null;
          const start = moving ? moving.start : placed.item.start;
          const end = moving ? moving.end : placed.item.end;
          const music = lane.id === 'A1';
          const waveTop = music ? top + 2 : top + h * 0.45;
          g.save();
          g.beginPath();
          g.rect(x0 + 1, top, w, h);
          g.clip();
          paintWave(g, placed.item, start, end, x0, x1, waveTop, music ? h - 4 : h * 0.55, music ? 'rgba(143,214,172,.42)' : 'rgba(234,242,250,.32)');
          g.restore();
        }
        if (same(selected, placed.item.id)) {
          g.lineWidth = 2;
          g.strokeStyle = '#f2d6e0';
          g.stroke();
        }
        if (x1 - x0 > 24) {
          g.save();
          g.beginPath();
          g.rect(x0 + 1, top, w, h);
          g.clip();
          g.fillStyle = lane.text;
          g.fillText(placed.item.name, Math.max(x0, 0) + 7, top + 5);
          g.restore();
        }
      }
    }

    // Snap guide while dragging
    if (override?.snapped) {
      const sx = Math.round(x(override.snapped[0]));
      g.fillStyle = '#f6d36b';
      g.fillRect(sx, RULER, 1, bottom - RULER);
      g.font = '10px "Segoe UI", sans-serif';
      g.textBaseline = 'top';
      const label = override.snapped[1];
      const tw = g.measureText(label).width + 10;
      g.fillStyle = 'rgba(20,20,22,.9)';
      g.fillRect(Math.min(sx + 4, width - tw), RULER + 2, tw, 16);
      g.fillStyle = '#f6d36b';
      g.fillText(label, Math.min(sx + 4, width - tw) + 5, RULER + 5);
    }

    // Ruler
    g.fillStyle = 'rgba(20, 12, 16, .55)';
    g.fillRect(0, 0, width, RULER);
    g.fillStyle = 'rgba(255, 255, 255, .06)';
    g.fillRect(0, RULER - 1, width, 1);
    const step = tickStep();
    g.font = '10px "Cascadia Mono", Consolas, monospace';
    g.textBaseline = 'middle';
    for (let t = Math.floor(scroll / step) * step; t <= duration + 10; t += step) {
      const tx = x(t);
      if (tx > width) break;
      g.fillStyle = '#2f2f34';
      g.fillRect(Math.round(tx), 0, 1, RULER);
      g.fillStyle = '#a7a4ab';
      g.fillText(step < 1 ? `${shortTime(t)}.${Math.round((t % 1) * 10)}` : shortTime(t), tx + 4, RULER / 2);
    }

  });

  function hit(px: number, py: number): { item: Item; handle: Handle } | null {
    if (py < RULER) return null;
    for (const lane of lanes) {
      if (py < lane.top || py >= lane.top + lane.height) continue;
      for (const placed of lane.placed) {
        const b = box(lane, placed);
        if (py < b.top || py > b.top + b.h || px < b.x0 || px > b.x1) continue;
        const grip = Math.min(9, (b.x1 - b.x0) / 3);
        const handle: Handle = px <= b.x0 + grip ? 'left' : px >= b.x1 - grip ? 'right' : 'body';
        return { item: placed.item, handle };
      }
    }
    return null;
  }

  type Gesture =
    | { kind: 'scrub' }
    | { kind: 'drag'; id: ItemId; handle: Handle; originX: number; moved: boolean; seq: number };
  let gesture: Gesture | null = null;
  let seq = 0;

  function local(event: PointerEvent | WheelEvent) {
    const rect = canvas!.getBoundingClientRect();
    return { px: event.clientX - rect.left, py: event.clientY - rect.top };
  }

  function down(event: PointerEvent) {
    if (event.button !== 0 || !project) return;
    const { px, py } = local(event);
    canvas!.setPointerCapture(event.pointerId);
    const found = hit(px, py);
    if (found && tool === 'blade' && found.item.id && (found.item.id.kind === 'clip')) {
      onedit({ op: 'split', at: timeAt(px), snap_beats: false });
      return;
    }
    if (found?.item.id) {
      selected = found.item.id;
      gesture = { kind: 'drag', id: found.item.id, handle: found.handle, originX: px, moved: false, seq: 0 };
      return;
    }
    if (found) return;
    selected = null;
    gesture = { kind: 'scrub' };
    scrubbing = true; tipX = px;
    playhead = Math.min(duration, timeAt(px));
  }

  async function move(event: PointerEvent) {
    if (!project) return;
    const { px, py } = local(event);
    if (!gesture) {
      const found = hit(px, py);
      hoverCursor = tool === 'blade' && found ? 'crosshair' : !found?.item.id ? 'default' : found.handle === 'body' ? 'grab' : 'ew-resize';
      return;
    }
    if (gesture.kind === 'scrub') { tipX = px; playhead = Math.min(duration, timeAt(px)); return; }
    if (!gesture.moved && Math.abs(px - gesture.originX) < 3) return;
    gesture.moved = true;
    const mine = (gesture.seq = ++seq);
    const g = gesture;
    try {
      const result = await dragTo({ item: g.id, handle: g.handle, delta: (px - g.originX) / pps, scale: pps,
        snap, snap_beats: snapBeats, playhead, bypass: event.altKey });
      if (gesture === g && g.seq === mine) override = { id: g.id, start: result.start, end: result.end, snapped: result.snapped };
    } catch { /* the item went away; the release ignores it */ }
  }

  function up() {
    const g = gesture;
    gesture = null;
    scrubbing = false;
    if (g?.kind === 'drag' && g.moved && override && same(override.id, g.id)) {
      onedit({ op: 'times', item: g.id, start: override.start, end: override.end });
    }
    override = null;
  }

  function context(event: MouseEvent) {
    event.preventDefault();
    if (!project) return;
    const rect = canvas!.getBoundingClientRect();
    const px = event.clientX - rect.left, py = event.clientY - rect.top;
    const found = hit(px, py);
    if (found?.item.id) selected = found.item.id;
    oncontext?.({ x: event.clientX, y: event.clientY, at: timeAt(px), item: found?.item.id ?? null });
  }

  function wheel(event: WheelEvent) {
    if (!project) return;
    event.preventDefault();
    if (event.ctrlKey || event.metaKey) {
      const { px } = local(event);
      const at = timeAt(px);
      const next = Math.min(400, Math.max(fitZoom, pps * Math.exp(-event.deltaY * 0.0015)));
      zoom = next <= fitZoom * 1.001 ? 0 : next;
      scroll = Math.min(Math.max(0, at - px / next), Math.max(0, duration + 10 - (width - 16) / next));
    } else {
      const delta = (Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY) / pps;
      scroll = Math.min(maxScroll, Math.max(0, scroll + delta));
    }
  }

  // Keep the playhead in view when it moves off screen (arrow keys, edits).
  $effect(() => {
    if (!project || width === 0 || gesture) return;
    const visible = (width - 16) / pps;
    if (playhead < scroll) scroll = Math.max(0, playhead - visible * 0.1);
    else if (playhead > scroll + visible) scroll = Math.min(maxScroll, playhead - visible * 0.9);
  });
</script>

<div class="timeline">
  <div class="heads">
    <div style:height="{RULER}px"></div>
    {#each lanes as lane (lane.id)}
      <div class="head" style:height="{lane.height}px" style:--lane={lane.fill}><b>{lane.id}</b><span>{lane.name}</span></div>
    {/each}
  </div>
  <div class="area" role="region" aria-label="Timeline drop area" bind:clientWidth={width} bind:clientHeight={height}
    ondragover={(e) => { if (!dragged(e)) return; e.preventDefault(); e.dataTransfer!.dropEffect = 'copy'; dropAt = timeAt(e.offsetX); }}
    ondragleave={() => (dropAt = null)}
    ondrop={(e) => { if (!dragged(e)) return; e.preventDefault(); const paths = JSON.parse(e.dataTransfer!.getData('application/x-slenvy-paths') || '[]'); const at = timeAt(e.offsetX); dropAt = null; if (paths.length) ondropfiles?.(paths, at); }}>
    <canvas
      bind:this={canvas}
      style:cursor={hoverCursor}
      aria-label="Timeline. Drag items to move or trim them, drag empty space to move the playhead, Ctrl and wheel to zoom."
      onpointerdown={down}
      onpointermove={move}
      onpointerup={up}
      onpointercancel={up}
      onwheel={wheel}
      oncontextmenu={context}
    ></canvas>
    {#if scrubbing && project}<div class="tip mono" style:left="{Math.min(Math.max(tipX, 48), Math.max(48, width - 48))}px">{timecode(playhead, project.fps)}</div>{/if}
    {#if project}<div class="playhead" style:transform="translateX({Math.round(x(playhead))}px)"></div>{/if}
    {#if dropAt !== null}<div class="drop" style:left="{(dropAt - scroll) * pps}px"></div>{/if}
    {#if !project}<p class="empty">{dropAt !== null ? 'Drop to start a project with this clip' : 'No project open'}</p>{/if}
  </div>
</div>

<style>
  .tip { position: absolute; top: 2px; transform: translateX(-50%); z-index: 3; padding: 2px 8px; border-radius: 6px; background: #f2d6e0; color: #2a1018; font-size: 11px; font-weight: 600; pointer-events: none; box-shadow: 0 4px 12px rgba(0, 0, 0, .5); }
  .playhead { position: absolute; top: 0; bottom: 0; left: -1px; width: 2px; background: #e9a2bb; box-shadow: 0 0 8px rgba(233, 162, 187, .8); pointer-events: none; will-change: transform; }
  .playhead::before { content: ''; position: absolute; top: 0; left: -5px; border: 6px solid transparent; border-top: 8px solid #e9a2bb; border-bottom: 0; }
  .drop { position: absolute; top: 0; bottom: 0; width: 2px; margin-left: -1px; background: var(--rose); box-shadow: 0 0 0 3px rgba(233, 162, 187, .25); pointer-events: none; }
  .timeline { flex: 1; min-height: 0; display: flex; overflow: hidden; }
  .heads { width: 110px; flex: none; background: var(--panel-2); border-right: 1px solid var(--hair); }
  .head { display: flex; align-items: center; gap: 8px; padding: 0 10px; border-bottom: 1px solid var(--hair); border-left: 3px solid var(--lane); background: color-mix(in srgb, var(--lane) 16%, #18181b); }
  .head b { font-size: 11px; min-width: 22px; padding: 1px 5px; border-radius: 4px; background: var(--lane); color: #fff; text-align: center; }
  .head span { color: var(--muted); }
  .area { flex: 1; min-width: 0; position: relative; overflow: hidden; background: #121215; }
  canvas { position: absolute; inset: 0; width: 100%; height: 100%; touch-action: none; }
  .empty { position: absolute; inset: 0; display: grid; place-items: center; margin: 0; color: var(--muted); pointer-events: none; }
</style>
