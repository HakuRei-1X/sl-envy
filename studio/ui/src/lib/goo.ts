// The Sl-Envy blob, ported from Classic: a metaball core with four lobes that
// knead outward in an X and are pulled back in. Used by the startup splash
// and, looped, by the idle viewer.
export const GOO: [number, number, number] = [196, 74, 112]; // Studio's bright wine
export const NIGHT = '#0a0608';

const smooth = (e0: number, e1: number, x: number) => { const t = Math.min(1, Math.max(0, (x - e0) / (e1 - e0))); return t * t * (3 - 2 * t); };

/** Paints the blob into an n×n ImageData. `reach` 0..1 is how far the lobes
 *  are out, `twist` their angle, `core` the core radius (fraction of n). */
export function gooImage(n: number, reach: number, twist: number, core: number, brightness: number, glow = 0): ImageData {
  const balls: [number, number, number][] = [[0, 0, core * (1 - 0.18 * reach)]];
  for (let i = 0; i < 4; i++) {
    const a = twist + i * Math.PI / 2, d = 0.36 * reach;
    balls.push([Math.cos(a) * d, Math.sin(a) * d, 0.085 * (0.25 + 0.75 * reach)]);
  }
  const aa = 7 / n, img = new ImageData(n, n), px = img.data;
  const [r, g, b] = GOO;
  for (let py = 0; py < n; py++) {
    const y = (py + 0.5) / n - 0.5;
    for (let qx = 0; qx < n; qx++) {
      const x = (qx + 0.5) / n - 0.5;
      let field = 0;
      for (const [bx, by, br] of balls) field += br * br / ((x - bx) ** 2 + (y - by) ** 2 + 1e-5);
      const body = smooth(1 - aa, 1 + aa, field);
      // A faint light rim near the top-left gives the glass sheen.
      const rim = body * smooth(0.9, 2.4, field) * Math.max(0, -(x + y)) * 0.9;
      const halo = glow * smooth(0.25, 1, field) * (1 - body) * 0.35;
      const o = (py * n + qx) * 4;
      px[o] = r + (255 - r) * rim; px[o + 1] = g + (255 - g) * rim; px[o + 2] = b + (255 - b) * rim;
      px[o + 3] = Math.min(1, body + halo) * brightness * 255;
    }
  }
  return img;
}

export const reducedMotion = () => typeof matchMedia !== 'undefined' && matchMedia('(prefers-reduced-motion: reduce)').matches;
