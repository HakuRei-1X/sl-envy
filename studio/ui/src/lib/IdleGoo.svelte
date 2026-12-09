<script lang="ts">
  // Idle viewer loop from Classic: the startup blob kneading forever.
  import { onMount } from 'svelte';
  import { gooImage, reducedMotion } from './goo';
  let canvas = $state<HTMLCanvasElement>();
  const CYCLE = 3.2, N = 220;

  onMount(() => {
    const c = canvas!, ctx = c.getContext('2d')!;
    c.width = c.height = N;
    const start = performance.now();
    let frame = 0;
    const draw = () => {
      const t = reducedMotion() ? CYCLE * 0.35 : (performance.now() - start) / 1000;
      const u = (t / CYCLE) % 1;
      const reach = u < 0.72 ? Math.sin(u / 0.72 * Math.PI) ** 0.8 : 0;
      const twist = Math.PI / 4 + (t / CYCLE) * Math.PI / 2;
      const breathe = 1 + 0.05 * Math.sin(u * Math.PI * 2);
      ctx.putImageData(gooImage(N, reach, twist, 0.15 * breathe, 0.9, 0.3), 0, 0);
      if (!reducedMotion()) frame = requestAnimationFrame(draw);
    };
    draw();
    return () => cancelAnimationFrame(frame);
  });
</script>

<canvas class="goo" bind:this={canvas} aria-hidden="true"></canvas>

<style>
  .goo { width: min(36%, 36vh); aspect-ratio: 1; filter: drop-shadow(0 0 10px rgba(196, 74, 112, .18)); }
</style>
