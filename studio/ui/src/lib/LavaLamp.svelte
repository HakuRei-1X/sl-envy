<script lang="ts">
  // Lava lamp behind Céline: metaballs that rise, sink, stretch and merge.
  // A field is summed from every blob and cut at a threshold, so blobs that
  // meet flow into one another instead of overlapping as circles. Rendered
  // small and scaled up, which keeps it cheap and the edges soft.
  import { onMount } from 'svelte';
  import { reducedMotion } from './goo';

  let { busy = false }: { busy?: boolean } = $props();
  let canvas = $state<HTMLCanvasElement>();
  const SCALE = 0.3;
  // Each blob: home x (0..1), radius (fraction of width), colour, speeds and phases.
  const blobs = [
    { x: 0.25, r: 0.26, c: [178, 52, 96], sx: 0.11, sy: 0.07, p: 0.0 },
    { x: 0.72, r: 0.30, c: [86, 58, 170], sx: 0.08, sy: 0.05, p: 1.7 },
    { x: 0.45, r: 0.22, c: [214, 96, 120], sx: 0.13, sy: 0.09, p: 3.1 },
    { x: 0.15, r: 0.18, c: [120, 50, 150], sx: 0.09, sy: 0.11, p: 4.4 },
    { x: 0.85, r: 0.20, c: [196, 70, 110], sx: 0.12, sy: 0.06, p: 5.2 },
    { x: 0.55, r: 0.16, c: [150, 80, 200], sx: 0.10, sy: 0.13, p: 2.4 },
  ];

  onMount(() => {
    const c = canvas!, g = c.getContext('2d')!;
    let frame = 0, img: ImageData | null = null;
    const start = performance.now();
    let speed = 1, clock = 0, last = start;
    const draw = (now: number) => {
      const W = Math.max(8, Math.round(c.clientWidth * SCALE)), H = Math.max(8, Math.round(c.clientHeight * SCALE));
      if (c.width !== W || c.height !== H) { c.width = W; c.height = H; img = null; }
      img ??= g.createImageData(W, H);
      speed += ((busy ? 2.6 : 1) - speed) * 0.05;
      clock += ((now - last) / 1000) * speed; last = now;
      const t = reducedMotion() ? 8 : clock;
      // Positions: a slow rise and fall (heat and cooling), with sideways sway.
      const pos = blobs.map((b, i) => {
        const y = 0.5 + 0.42 * Math.sin(t * b.sy + b.p) + 0.06 * Math.sin(t * 0.9 * b.sx + i);
        const x = b.x + 0.12 * Math.sin(t * b.sx + b.p * 1.3);
        // Blobs stretch vertically while moving fastest, like warm wax.
        const stretch = 1 + 0.35 * Math.abs(Math.cos(t * b.sy + b.p));
        return { x: x * W, y: y * H, r: b.r * W * 0.68, s: stretch, c: b.c };
      });
      const px = img.data;
      for (let j = 0; j < H; j++) for (let i = 0; i < W; i++) {
        let f = 0, cr = 0, cg = 0, cb = 0;
        for (const b of pos) {
          const dx = i - b.x, dy = (j - b.y) / b.s;
          const v = (b.r * b.r) / (dx * dx + dy * dy + 1);
          f += v; cr += b.c[0] * v; cg += b.c[1] * v; cb += b.c[2] * v;
        }
        const o = (j * W + i) * 4;
        // Soft threshold: a thin smooth edge, no glow halo.
        const a = Math.min(1, Math.max(0, (f - 0.85) / 0.3));
        const shade = Math.min(1.15, 0.8 + f * 0.12); // brighter in the thick of the wax
        px[o] = (cr / f) * shade; px[o + 1] = (cg / f) * shade; px[o + 2] = (cb / f) * shade; px[o + 3] = a * 235;
      }
      g.putImageData(img, 0, 0);
      if (!reducedMotion()) frame = requestAnimationFrame(draw);
    };
    frame = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(frame);
  });
</script>

<canvas class="lava" bind:this={canvas} aria-hidden="true"></canvas>

<style>
  .lava { position: absolute; inset: 0; width: 100%; height: 100%; image-rendering: auto; }
</style>
