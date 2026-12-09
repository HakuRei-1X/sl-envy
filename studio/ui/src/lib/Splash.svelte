<script lang="ts">
  // Startup, ported from Classic: a dot pops in, kneads twice, floods the
  // window, then breaks into a halftone grid that shrinks away over Studio.
  import { onMount } from 'svelte';
  import { gooImage, GOO, NIGHT, reducedMotion } from './goo';

  let { ondone }: { ondone: () => void } = $props();
  let canvas = $state<HTMLCanvasElement>();
  const POP = 0.45, GOO_END = 2.35, FLOOD = 2.9, END = 3.7;
  const ease = (v: number) => { v = Math.min(1, Math.max(0, v)); return v * v * (3 - 2 * v); };
  const phase = (t: number, a: number, b: number) => Math.min(1, Math.max(0, (t - a) / (b - a)));
  const pop = (x: number) => { x = Math.min(1, Math.max(0, x)) - 1; return 1 + 2.7 * x ** 3 + 1.7 * x ** 2; };
  const accent = `rgb(${GOO.join(',')})`;

  onMount(() => {
    if (reducedMotion() || !canvas) { ondone(); return; }
    const c = canvas, ctx = c.getContext('2d')!;
    const scratch = document.createElement('canvas'), sctx = scratch.getContext('2d')!;
    const start = performance.now();
    let skipped: number | null = null, frame = 0;
    const skip = () => { const t = (performance.now() - start) / 1000; if (skipped === null && t > 0.2 && t < GOO_END) skipped = t; };
    addEventListener('pointerdown', skip); addEventListener('keydown', skip);
    const draw = () => {
      const dpr = devicePixelRatio || 1, w = innerWidth, h = innerHeight;
      if (c.width !== Math.round(w * dpr)) { c.width = Math.round(w * dpr); c.height = Math.round(h * dpr); }
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      let t = (performance.now() - start) / 1000;
      if (skipped !== null) t = GOO_END + Math.max(0, t - skipped);
      if (t >= END) { ondone(); return; }
      ctx.clearRect(0, 0, w, h);
      const cx = w / 2, cy = h / 2, unit = Math.min(w, h) * 0.42, diag = Math.hypot(w, h) / 2;
      const cell = Math.max(24, Math.max(w, h) / 18);
      const cols = Math.ceil(w / cell) + 1, rows = Math.ceil(h / cell) + 1;
      const dot = (x: number, y: number, r: number, fill: string) => { ctx.beginPath(); ctx.arc(x, y, r, 0, Math.PI * 2); ctx.fillStyle = fill; ctx.fill(); };
      if (t < FLOOD) { ctx.fillStyle = NIGHT; ctx.fillRect(0, 0, w, h); }
      if (t < GOO_END) {
        const k = phase(t, POP, GOO_END), cycle = (k * 2) % 1;
        const reach = k >= 1 ? 0 : Math.sin(cycle * Math.PI) ** 0.8;
        const twist = Math.PI / 4 + ease(k) * Math.PI;
        const core = 0.16 * Math.max(0, pop(phase(t, 0, POP))) * (1 + 0.06 * Math.sin(t * 9) * (1 - k));
        const n = Math.min(360, Math.max(96, Math.round(unit * Math.min(dpr, 1.5) * 0.6)));
        scratch.width = scratch.height = n;
        sctx.putImageData(gooImage(n, reach, twist, core, 1, 1), 0, 0);
        ctx.imageSmoothingQuality = 'high';
        ctx.drawImage(scratch, cx - unit / 2, cy - unit / 2, unit, unit);
      } else if (t < FLOOD) {
        const f = phase(t, GOO_END, FLOOD) ** 3, radius = unit * 0.16 + (diag * 1.05 - unit * 0.16) * f;
        dot(cx, cy, radius, accent);
        for (let row = 0; row < rows; row++) for (let col = 0; col < cols; col++) {
          const x = col * cell + (row % 2 ? cell / 2 : 0), y = row * cell, d = Math.hypot(x - cx, y - cy);
          if (d > radius - cell * 0.4) continue;
          dot(x, y, cell * 0.16 * ease((radius - d) / (cell * 3)), NIGHT);
        }
      } else {
        const r = phase(t, FLOOD, END);
        for (let row = 0; row < rows; row++) for (let col = 0; col < cols; col++) {
          const x = col * cell + (row % 2 ? cell / 2 : 0), y = row * cell;
          const local = Math.min(1, Math.max(0, (r - Math.hypot(x - cx, y - cy) / diag * 0.45) / 0.55));
          const size = cell * 0.78 * (1 - ease(local));
          if (size > 0.3) { dot(x, y, size, accent); dot(x, y, Math.min(cell * 0.16, size * 0.5) * (1 - local), NIGHT); }
        }
      }
      frame = requestAnimationFrame(draw);
    };
    frame = requestAnimationFrame(draw);
    return () => { cancelAnimationFrame(frame); removeEventListener('pointerdown', skip); removeEventListener('keydown', skip); };
  });
</script>

<canvas class="splash" bind:this={canvas} aria-hidden="true"></canvas>

<style>
  .splash { position: fixed; inset: 0; width: 100vw; height: 100vh; z-index: 1000; pointer-events: none; }
</style>
